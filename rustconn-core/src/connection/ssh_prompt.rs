//! Pure SSH password-prompt detection (GUI-free).
//!
//! The matching logic lives here so it can be unit/property-tested without
//! gtk/vte. The GUI layer (`rustconn`) extracts the relevant line (cursor line
//! or last grid line) and delegates the decision to [`looks_like_password_prompt`].

/// Fragments of a password-*change* prompt, lowercase, in every language whose
/// account-password prompt [`looks_like_password_prompt`] accepts.
///
/// `passwd` and a forced change at login ask for the current, the new and the
/// repeated password; answering any of them with the stored login password is
/// wrong (issue #254). Each language accepts `<word>:` as a login prompt, so its
/// "new"/"current"/"old" forms end the same way and have to be refused by name.
/// The forms are Linux-PAM's own translations (`pam_get_authtok.c`) plus the
/// usual `passwd` wording.
///
/// Cyrillic entries leave out their first letter (`овий пароль` for `Новий
/// пароль`): the askpass helper folds case with `tr`, which leaves non-ASCII
/// capitals alone, so only the tail matches there in both cases. Rejecting a
/// little more than needed (`цифровий пароль`) only means no auto-fill.
///
/// The askpass shell helper (`crate::ssh_askpass::script_contents`) builds its
/// exclusion from this same list, so the two matchers cannot drift apart. No
/// entry may contain a shell-special character; a test checks.
///
/// ponytail: PAM's `%s` forms put a service name inside the phrase (`Nouveau
/// UNIX mot de passe`) and are not covered; add them if a report shows one.
pub(crate) const PASSWORD_CHANGE_FRAGMENTS: &[&str] = &[
    // English
    "(current)",
    "old password",
    "current password",
    "new password",
    "retype password",
    "confirm password",
    "verify password",
    "repeat password",
    // German
    "neues passwort",
    "altes passwort",
    "aktuelles passwort",
    "neues kennwort",
    "altes kennwort",
    "aktuelles kennwort",
    // French
    "nouveau mot de passe",
    "ancien mot de passe",
    "mot de passe actuel",
    // Spanish
    "nueva contraseña",
    "contraseña actual",
    "contraseña anterior",
    // Portuguese
    "nova senha",
    "senha atual",
    "atual senha",
    // Dutch
    "nieuw wachtwoord",
    "huidig wachtwoord",
    "oud wachtwoord",
    // Polish
    "nowe hasło",
    "stare hasło",
    "obecne hasło",
    "bieżące hasło",
    // Czech / Slovak
    "nové heslo",
    "staré heslo",
    "stávající heslo",
    "současné heslo",
    "aktuálne heslo",
    // Swedish / Danish
    "nytt lösenord",
    "gammalt lösenord",
    "nuvarande lösenord",
    "ny adgangskode",
    "gammel adgangskode",
    "nuværende adgangskode",
    // Cyrillic, first letter left out (see above): new, old, current
    "овий пароль",
    "овы пароль",
    "овый пароль",
    "тарий пароль",
    "тары пароль",
    "тарый пароль",
    "оточний пароль",
    "ягучы пароль",
    // Chinese (simplified, traditional)
    "新密码",
    "新的密码",
    "新的 密码",
    "当前密码",
    "当前的密码",
    "当前的 密码",
    "旧密码",
    "新密碼",
    "新 密碼",
    "新的密碼",
    "新的 密碼",
    "目前密碼",
    "目前的密碼",
    "目前的 密碼",
    "舊密碼",
    // Japanese
    "新しいパスワード",
    "現在のパスワード",
    "古いパスワード",
    // Korean
    "새 비밀번호",
    "신규 비밀번호",
    "현재 비밀번호",
    "이전 비밀번호",
];

/// Whether an already lowercased prompt line asks for a password *change*.
fn is_password_change_prompt(lowercased: &str) -> bool {
    PASSWORD_CHANGE_FRAGMENTS
        .iter()
        .any(|fragment| lowercased.contains(fragment))
}

/// Returns `true` if `line` looks like an SSH password prompt, in any supported UI language.
///
/// The line is trimmed and lowercased before matching, so leading/trailing
/// whitespace (common in terminal grid padding) does not affect the result.
/// Both trailing-space (`"Password: "`) and no-trailing-space (`"Password:"`)
/// forms are recognized.
///
/// Returns `false` for key-passphrase prompts (`passphrase for key`): those
/// require the key passphrase, not the account password.
#[must_use]
pub fn looks_like_password_prompt(line: &str) -> bool {
    let l = line.trim().to_lowercase();

    // Reject passphrase prompts — these need a key passphrase, not the password.
    if l.contains("passphrase for") {
        return false;
    }

    // Reject password-change prompts — these ask the user to type a *new* or
    // *current* password as part of `passwd` or a RADIUS challenge, and answering
    // them with the stored login password is always wrong (issue #254).
    if is_password_change_prompt(&l) {
        return false;
    }

    l.ends_with("password:")
        || l.contains("'s password:")
        // German
        || l.ends_with("passwort:")
        || l.ends_with("kennwort:")
        // French
        || l.ends_with("mot de passe:")
        || l.ends_with("mot de passe :")
        // Spanish
        || l.ends_with("contraseña:")
        // Portuguese
        || l.ends_with("senha:")
        // Ukrainian / Belarusian
        || l.ends_with("пароль:")
        // Polish
        || l.ends_with("hasło:")
        // Czech/Slovak
        || l.ends_with("heslo:")
        // Dutch
        || l.ends_with("wachtwoord:")
        // Swedish/Danish/Norwegian
        || l.ends_with("lösenord:")
        || l.ends_with("adgangskode:")
        // Chinese (half- and full-width colon)
        || l.ends_with("密码:")
        || l.ends_with("密码：")
        || l.ends_with("密碼:")
        || l.ends_with("密碼：")
        // Japanese
        || l.ends_with("パスワード:")
        || l.ends_with("パスワード：")
        // Korean
        || l.ends_with("비밀번호:")
        || l.ends_with("비밀번호：")
        // Generic colon-terminated prompt (catch-all for PAM)
        || l.ends_with("pass:")
}

#[cfg(test)]
mod tests {
    use super::looks_like_password_prompt;

    #[test]
    fn matches_english_prompt_with_and_without_trailing_space() {
        assert!(looks_like_password_prompt("Password:"));
        assert!(looks_like_password_prompt("Password: "));
        assert!(looks_like_password_prompt("user@host's password: "));
    }

    #[test]
    fn matches_pam_generic_pass_prompt() {
        assert!(looks_like_password_prompt("pass:"));
        assert!(looks_like_password_prompt("PASS: "));
    }

    /// Keyboard-interactive prompts come from the server's PAM stack, not from
    /// OpenSSH, so they lack the `user@host's password:` shape. ESXi (issue #364)
    /// is the canonical case: `(root@host) Password:`. These must still match —
    /// the askpass shell helper in `crate::ssh_askpass` mirrors exactly this behavior.
    #[test]
    fn matches_pam_keyboard_interactive_prompts() {
        assert!(looks_like_password_prompt(
            "(root@esxi.example.com) Password:"
        ));
        assert!(looks_like_password_prompt(
            "(root@esxi.example.com) Password: "
        ));
        assert!(looks_like_password_prompt("Password:"));
        assert!(looks_like_password_prompt("Password: "));
    }

    #[test]
    fn matches_localized_prompts() {
        assert!(looks_like_password_prompt("Пароль:"));
        assert!(looks_like_password_prompt("密码："));
        assert!(looks_like_password_prompt("Passwort:"));
    }

    #[test]
    fn rejects_key_passphrase_prompt() {
        assert!(!looks_like_password_prompt(
            "Enter passphrase for key '/home/u/.ssh/id_ed25519':"
        ));
        assert!(!looks_like_password_prompt("Enter passphrase for key:"));
    }

    #[test]
    fn rejects_unrelated_text() {
        assert!(!looks_like_password_prompt(""));
        assert!(!looks_like_password_prompt("Last login: Mon"));
    }

    /// Every localized suffix the implementation supports, with and without a
    /// trailing space. Verifies each branch of the matcher individually so a
    /// dropped language is caught immediately.
    #[test]
    fn matches_all_supported_localizations() {
        let suffixes = [
            "Password:",      // English
            "Passwort:",      // German
            "Kennwort:",      // German (alt)
            "Mot de passe:",  // French (no space)
            "Mot de passe :", // French (space before colon)
            "Contraseña:",    // Spanish
            "Senha:",         // Portuguese
            "Пароль:",        // Ukrainian / Belarusian
            "Hasło:",         // Polish
            "Heslo:",         // Czech / Slovak
            "Wachtwoord:",    // Dutch
            "Lösenord:",      // Swedish
            "Adgangskode:",   // Danish
            "密码:",          // Chinese simplified, half-width colon
            "密码：",         // Chinese simplified, full-width colon
            "密碼:",          // Chinese traditional, half-width colon
            "密碼：",         // Chinese traditional, full-width colon
            "パスワード:",    // Japanese, half-width colon
            "パスワード：",   // Japanese, full-width colon
            "비밀번호:",      // Korean, half-width colon
            "비밀번호：",     // Korean, full-width colon
            "pass:",          // Generic PAM catch-all
        ];
        for suffix in suffixes {
            assert!(
                looks_like_password_prompt(suffix),
                "no trailing space: {suffix:?} should match"
            );
            assert!(
                looks_like_password_prompt(&format!("{suffix} ")),
                "trailing space: {suffix:?} should match"
            );
            assert!(
                looks_like_password_prompt(&format!("host {suffix}")),
                "with leading text: {suffix:?} should match"
            );
        }
    }

    /// Trailing-whitespace padding from terminal grids must not defeat the match.
    #[test]
    fn matches_with_trailing_whitespace_padding() {
        assert!(looks_like_password_prompt("Password:   "));
        assert!(looks_like_password_prompt("Password:\t"));
        assert!(looks_like_password_prompt("  Пароль:  "));
    }

    /// Passphrase prompts stay rejected even when they end in a password suffix.
    #[test]
    fn rejects_passphrase_even_with_password_suffix() {
        assert!(!looks_like_password_prompt(
            "Enter passphrase for key '/home/u/.ssh/id_ed25519': Password:"
        ));
    }

    /// Password-change prompts are rejected so auto-login does not answer them
    /// with the stored login password (which is always wrong for these).
    #[test]
    fn rejects_password_change_prompts() {
        assert!(!looks_like_password_prompt("(current) UNIX password:"));
        assert!(!looks_like_password_prompt("Old Password:"));
        assert!(!looks_like_password_prompt("Current password:"));
        assert!(!looks_like_password_prompt("New password:"));
        assert!(!looks_like_password_prompt("Retype new password:"));
        assert!(!looks_like_password_prompt("Confirm password:"));
        assert!(!looks_like_password_prompt("Verify password:"));
        assert!(!looks_like_password_prompt("Repeat password:"));
        // Ukrainian
        assert!(!looks_like_password_prompt("Старий пароль:"));
        assert!(!looks_like_password_prompt("Новий пароль:"));
        // Belarusian
        assert!(!looks_like_password_prompt("Стары пароль:"));
        assert!(!looks_like_password_prompt("Новы пароль:"));
    }

    /// Linux-PAM's own `Current password:` / `New password:` / `Retype new
    /// password:` in each language whose login prompt is accepted
    /// (`po/*.po`, `pam_get_authtok.c`). Several end in the same word as the
    /// login prompt (`Nouveau mot de passe :`, `Nova senha:`), so without a
    /// rule of their own they received the stored login password.
    #[test]
    fn rejects_localised_pam_password_change_prompts() {
        for line in [
            "Nouveau mot de passe : ",
            "Retapez le nouveau mot de passe : ",
            "Mot de passe actuel : ",
            "Nueva contraseña: ",
            "Contraseña actual: ",
            "Vuelva a escribir la nueva contraseña: ",
            "Nova senha: ",
            "Atual senha: ",
            "Redigite a nova senha: ",
            "Nieuw wachtwoord: ",
            "Huidig wachtwoord: ",
            "Nowe hasło: ",
            "Obecne hasło: ",
            "Proszę ponownie wpisać nowe hasło: ",
            "Nové heslo: ",
            "Stávající heslo: ",
            "Zopakujte nové heslo: ",
            "Aktuálne heslo: ",
            "Nytt lösenord: ",
            "Nuvarande lösenord: ",
            "Ny adgangskode: ",
            "Nuværende adgangskode: ",
            "Genindtast ny adgangskode: ",
            "Neues Passwort: ",
            "Поточний пароль: ",
            "Новий пароль: ",
            "Повторіть новий пароль: ",
            "Новый пароль: ",
            "Старый пароль: ",
            "新的密码： ",
            "当前的密码： ",
            "新 密碼： ",
            "目前密碼： ",
            "新しいパスワード: ",
            "現在のパスワード: ",
            "신규 비밀번호: ",
            "현재 비밀번호: ",
        ] {
            assert!(
                !looks_like_password_prompt(line),
                "password-change prompt {line:?} must not get the login password"
            );
        }
    }

    /// The login prompts of the same languages still match: the change rules
    /// must not swallow them.
    #[test]
    fn localised_login_prompts_still_match_next_to_the_change_rules() {
        for line in [
            "Mot de passe : ",
            "Contraseña: ",
            "Senha: ",
            "Wachtwoord: ",
            "Hasło: ",
            "Heslo: ",
            "Lösenord: ",
            "Adgangskode: ",
            "Пароль: ",
            "密码： ",
            "パスワード: ",
            "비밀번호: ",
            "root@nova.example.com's password: ",
        ] {
            assert!(looks_like_password_prompt(line), "{line:?} should match");
        }
    }

    /// The askpass helper pastes the fragments into a shell `case` inside double
    /// quotes; none may break out of them or act as a glob.
    #[test]
    fn change_fragments_are_lowercase_and_shell_safe() {
        for fragment in super::PASSWORD_CHANGE_FRAGMENTS {
            assert_eq!(*fragment, fragment.to_lowercase(), "{fragment:?}");
            assert!(
                !fragment.contains(['"', '$', '`', '\\', '*', '?', '[', '\n']),
                "{fragment:?} is not safe inside a quoted shell pattern"
            );
        }
    }
}
