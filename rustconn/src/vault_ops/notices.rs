//! User-facing notices and the encrypted-file fallback helpers.

use super::*;

/// Returns the name to show a user for `backend`, translated.
///
/// One helper rather than `i18n(backend.display_name())` at each call site,
/// because the reason it is safe needs saying once: `po/update-pot.sh` extracts
/// translatable strings by matching `i18n("…")` on a *literal*, so this call
/// contributes nothing to the catalogue. It does not need to — the only two
/// backend names that are words rather than product names, "Encrypted file" and
/// "Portable encrypted file", are extracted from the literals in
/// `secrets_tab::backend_choices`, and gettext looks up whatever string it is
/// handed at runtime. A name added to `display_name()` and nowhere else would
/// appear untranslated; the test in `secrets_tab` is what keeps the two in step.
pub fn backend_display_name(backend: rustconn_core::config::SecretBackendType) -> String {
    crate::i18n::i18n(backend.display_name())
}

/// Reports that the portable credential file could not be written because it is
/// locked, or because the passphrase in force does not open it.
///
/// `wrong_passphrase` picks between the two: they need different next steps, and
/// telling someone to "enter the passphrase" when they already have one entered
/// and wrong is the kind of advice that gets a bug report.
///
/// The suggested action opens Settings ▸ Secrets rather than the unlock dialog
/// directly. The unlock dialog hands its result to `AppState::unlock_portable_store`,
/// and this function is reached from `spawn_blocking_with_callback` on paths that
/// hold no state handle — routing through Settings keeps one place responsible
/// for recording a verified passphrase instead of adding a second.
pub(super) fn show_portable_locked_error(wrong_passphrase: bool) {
    use gtk4::prelude::*;
    use libadwaita as adw;
    use libadwaita::prelude::*;

    gtk4::glib::idle_add_local_once(move || {
        let Some(window) = gtk4::gio::Application::default()
            .and_then(|app| app.downcast_ref::<gtk4::Application>().cloned())
            .and_then(|app| app.active_window())
        else {
            tracing::warn!("Could not show portable store lock dialog: no active window");
            return;
        };

        let (heading, body) = if wrong_passphrase {
            (
                crate::i18n::i18n("Passphrase Does Not Open the Portable File"),
                crate::i18n::i18n(
                    "The password was not saved. The passphrase in use does not decrypt the portable credential file. Open Settings, then Secrets, and enter the passphrase the file was created with.",
                ),
            )
        } else {
            (
                crate::i18n::i18n("Portable File Is Locked"),
                crate::i18n::i18n(
                    "The password was not saved because the portable credential file has not been unlocked in this session. Open Settings, then Secrets, and enter its passphrase.",
                ),
            )
        };

        let dialog = adw::AlertDialog::new(Some(&heading), Some(&body));
        dialog.add_response("close", &crate::i18n::i18n("Close"));
        dialog.add_response("settings", &crate::i18n::i18n("Open Settings"));
        dialog.set_response_appearance("settings", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("settings"));
        dialog.set_close_response("close");

        let window_for_action = window.clone();
        dialog.connect_response(None, move |_, response| {
            if response == "settings" {
                let _ = gtk4::prelude::WidgetExt::activate_action(
                    &window_for_action,
                    "win.settings",
                    None,
                );
            }
        });

        dialog.present(Some(&window));
    });
}

/// Confirms that a credential went to `destination` after the user chose it there.
///
/// This is a result notification for an action the user just approved, so it is a
/// toast rather than a dialog, and `Info` rather than `Warning` — nothing is
/// degraded or unexpected at this point.
///
/// It replaces a toast that fired after a *silent* relocation and read
/// "Saved to the encrypted file store because the system keyring was
/// unavailable." Two things were wrong with it. It said "system keyring"
/// whatever the failing backend was, so a locked Bitwarden produced a sentence
/// about a keyring the user had not selected; and it reported a decision the
/// user was never asked about, at which point the password was in a store the
/// connect path does not read — `resolve_credentials_blocking` queries the
/// selected backend alone. Naming the destination is now the *smaller* half of
/// the fix; the larger half is that there is a choice to name.
pub(super) fn show_saved_to_fallback_toast(destination: rustconn_core::config::SecretBackendType) {
    use gtk4::prelude::*;

    gtk4::glib::idle_add_local_once(move || {
        let Some(window) = gtk4::gio::Application::default()
            .and_then(|app| app.downcast_ref::<gtk4::Application>().cloned())
            .and_then(|app| app.active_window())
        else {
            tracing::warn!("Could not show vault fallback toast: no active window");
            return;
        };

        let message = crate::i18n::i18n_f(
            "Password saved to {}.",
            &[&backend_display_name(destination)],
        );
        crate::toast::show_toast_on_window(&window, &message, crate::toast::ToastType::Info);
    });
}

/// Whether the encrypted file takes part as the fallback store.
///
/// One predicate for both directions, and that is the point rather than a
/// convenience: the destination a refused write is *offered* has to be a store the
/// connect path will actually *look in*, and the two answering differently is the
/// exact shape of the bug this release is about. So the offer in
/// [`show_vault_store_failed_dialog`] and the read in
/// [`retrieve_from_encrypted_file_fallback`] are governed from here.
///
/// Two conditions. The user has to have left **Also read from the encrypted
/// file** on, or a credential written there would not be found again; and the
/// encrypted file must not already *be* the selected backend, which on the write
/// side would offer to retry the failure and on the read side would query one
/// store twice.
///
/// Both conditions are the same test `SecretManager::build_from_settings` applies
/// before appending `EncryptedFileBackend` to its chain, which is deliberate: the
/// paths that go through the manager and the paths that go through
/// [`dispatch_vault_op_for`] have to reach the same store or the setting means two
/// things depending on the password source.
pub fn encrypted_file_fallback_enabled(
    secret_settings: &rustconn_core::config::SecretSettings,
) -> bool {
    secret_settings.enable_fallback
        && !matches!(
            secret_settings.preferred_backend,
            rustconn_core::config::SecretBackendType::EncryptedFile
        )
}

/// Reads a credential out of the encrypted file after the selected backend missed.
///
/// The read half of what the **Also read from the encrypted file** switch
/// promises, and what makes the "Save to This Computer" destination in
/// [`show_vault_store_failed_dialog`] reachable at all: that write goes to the
/// encrypted file under the *selected backend's* lookup key, so the read has to
/// use the same keys. They are passed in rather than derived here for that
/// reason — a key computed independently is a key that can disagree, and a
/// password saved to a store nothing queries is what the dialog was added to stop
/// happening silently.
///
/// Call this after a miss and never after an error. A backend that could not be
/// read has not said the password is absent, so answering it with a password from
/// somewhere else is the defect fixed on the KeePass resolve path in this same
/// release. An empty password is not a hit, matching the selected-backend loop:
/// older releases left such entries behind and accepting one ends the search
/// before the key holding the secret is tried.
///
/// A failure to read the fallback is logged and treated as a miss. The caller is
/// already on its way to a password prompt, and a broken store the user did not
/// choose must not turn that into an error dialog about it.
pub fn retrieve_from_encrypted_file_fallback(
    secret_settings: &rustconn_core::config::SecretSettings,
    lookup_keys: &[String],
) -> Option<rustconn_core::models::Credentials> {
    use secrecy::ExposeSecret;

    if !encrypted_file_fallback_enabled(secret_settings) {
        return None;
    }

    for lookup_key in lookup_keys {
        match dispatch_vault_op_for(
            secret_settings,
            rustconn_core::config::SecretBackendType::EncryptedFile,
            lookup_key,
            VaultOp::Retrieve,
        ) {
            Ok(Some(creds))
                if creds
                    .password
                    .as_ref()
                    .is_some_and(|password| !password.expose_secret().is_empty()) =>
            {
                tracing::warn!(
                    %lookup_key,
                    preferred = ?secret_settings.preferred_backend,
                    "credential read from the encrypted-file fallback, not the selected backend"
                );
                return Some(creds);
            }
            Ok(_) => {}
            Err(e) => {
                tracing::warn!(
                    %lookup_key,
                    error = %e,
                    "encrypted-file fallback could not be read; treating it as a miss"
                );
            }
        }
    }

    None
}

/// Asks where a credential should go after the chosen backend refused it.
///
/// The chosen backend is named, and so is the reason it gave. `on_fallback`, when
/// present, writes the credential to the encrypted file on this computer; it is
/// `None` when [`encrypted_file_fallback_enabled`] says that is not on offer, and
/// then the dialog is a plain report with no destination to choose.
///
/// This is a dialog and not a toast because the project's HIG notes put a failed
/// save — where an unfinished user action is at stake — in the dialog column, and
/// because the thing being decided is *where a password lives*. It replaces a
/// silent relocation: the write used to walk the backend chain on any primary
/// error and report the result in a toast, which meant a locked vault quietly
/// moved the password into a store the connect path never queries. The password
/// was then simultaneously saved and, from the connection's point of view,
/// missing — the reported symptom being "Vault entry not found. You will be
/// prompted for a password" for a password that was on disk the whole time.
///
/// The credential is captured in `on_fallback` and therefore stays in memory for
/// as long as the dialog is open. That is deliberate and it is the narrow cost of
/// asking: the alternative is to decide for the user, which is what this replaces.
pub(super) fn show_vault_store_failed_dialog(
    backend: rustconn_core::config::SecretBackendType,
    err: &rustconn_core::error::SecretError,
    on_fallback: Option<Box<dyn FnOnce()>>,
) {
    use gtk4::prelude::*;
    use libadwaita as adw;
    use libadwaita::prelude::*;

    // A locked portable store needs its own advice — "pick another backend" is
    // the wrong next step when the store is fine and merely closed.
    if matches!(
        err,
        rustconn_core::error::SecretError::PassphraseRequired
            | rustconn_core::error::SecretError::IncorrectPassphrase
    ) {
        show_portable_locked_error(matches!(
            err,
            rustconn_core::error::SecretError::IncorrectPassphrase
        ));
        return;
    }

    // The SecretError Display string carries operation context and backend
    // diagnostics only — never a secret value — so it is safe to show verbatim.
    let cause = err.to_string();
    let backend_name = backend_display_name(backend);

    gtk4::glib::idle_add_local_once(move || {
        let Some(window) = gtk4::gio::Application::default()
            .and_then(|app| app.downcast_ref::<gtk4::Application>().cloned())
            .and_then(|app| app.active_window())
        else {
            tracing::warn!("Could not show vault store failure dialog: no active window");
            return;
        };

        let heading = crate::i18n::i18n_f("{} did not accept this password", &[&backend_name]);

        // What to do next depends on which backend refused. The keyring cases
        // keep the advice the old `show_vault_save_error` carried, including the
        // snap interface hint (#249) — that text was right, it was just applied
        // to every backend, so a locked Bitwarden was answered with instructions
        // about a keyring the user had not selected.
        let recovery = match backend {
            rustconn_core::config::SecretBackendType::LibSecret
            | rustconn_core::config::SecretBackendType::MacOsKeychain => {
                if rustconn_core::snap::is_snap() {
                    crate::i18n::i18n(
                        "The system keyring is not accessible. Run: sudo snap connect rustconn:password-manager-service — or open Settings, then Secrets, and choose another backend.",
                    )
                } else {
                    crate::i18n::i18n(
                        "No system keyring is responding. Open Settings, then Secrets, and choose another backend such as Encrypted file or KeePassXC.",
                    )
                }
            }
            _ => crate::i18n::i18n_f(
                "Fix {} and save again, or choose a different backend in Settings, then Secrets.",
                &[&backend_name],
            ),
        };

        let body = if on_fallback.is_some() {
            let offer = crate::i18n::i18n(
                "You can also save it to this computer's encrypted file instead — it will still be found when you connect.",
            );
            crate::i18n::i18n_f(
                "{}\n\nThe password has not been saved. {}\n\n{}",
                &[&cause, &recovery, &offer],
            )
        } else {
            crate::i18n::i18n_f(
                "{}\n\nThe password has not been saved. {}",
                &[&cause, &recovery],
            )
        };

        let dialog = adw::AlertDialog::new(Some(&heading), Some(&body));
        dialog.add_response("close", &crate::i18n::i18n("Cancel"));
        dialog.add_response("settings", &crate::i18n::i18n("Open Settings"));
        if on_fallback.is_some() {
            dialog.add_response("fallback", &crate::i18n::i18n("Save to This Computer"));
        }
        // Unconditional, and deliberately the *only* suggested response: saving
        // somewhere the user did not originally choose is a real decision, so it
        // is offered without being pushed. The safe next step is to go and fix
        // the backend they did choose, whether or not there is another
        // destination on the dialog.
        dialog.set_response_appearance("settings", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("settings"));
        dialog.set_close_response("close");

        let window_for_action = window.clone();
        // `connect_response` wants an `Fn`, and running the action consumes it, so
        // the `FnOnce` lives in a `Cell` and is taken out on use. `Cell` rather
        // than `RefCell` because `Cell::take` is exactly this operation and cannot
        // panic; a second response cannot fire for one dialog, but neither type
        // system nor reviewer should have to take that on trust.
        let on_fallback = std::cell::Cell::new(on_fallback);
        dialog.connect_response(None, move |_, response| match response {
            "settings" => {
                let _ = gtk4::prelude::WidgetExt::activate_action(
                    &window_for_action,
                    "win.settings",
                    None,
                );
            }
            "fallback" => {
                if let Some(action) = on_fallback.take() {
                    action();
                }
            }
            _ => {}
        });

        dialog.present(Some(&window));
    });
}
