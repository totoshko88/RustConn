//! Picker plumbing for [`MonitorMode`], in one place.
//!
//! The mode reaches the user through four widgets — the global default combo in
//! Preferences ▸ Monitoring, the per-connection override combo in the connection
//! editor, and the load/collect halves of each. Every one of them used to carry its
//! own hand-written index map:
//!
//! ```text
//! let mode = match combo.selected() { 1 => Activity, 2 => Silence, _ => Off };
//! ```
//!
//! Seven copies across four files, which is why adding a variant is a bug rather
//! than an edit: a copy that is missed silently maps the new mode onto `Off`, and
//! nothing fails until a user notices their setting will not stick. The list of
//! modes now comes from [`MonitorMode::all`] and the mapping from
//! [`index_of`]/[`from_index`], so a future variant is one line in `rustconn-core`.

use rustconn_core::activity_monitor::MonitorMode;

use crate::i18n::i18n;

/// Translated labels for the mode picker, in [`MonitorMode::all`] order.
#[must_use]
pub fn labels() -> Vec<String> {
    MonitorMode::all()
        .iter()
        .map(|mode| i18n(mode.display_name()))
        .collect()
}

/// The picker index showing `mode`.
///
/// Falls back to 0 (`Off`) for a mode that is somehow absent from
/// [`MonitorMode::all`], which is the safe direction: showing "Off" for something
/// unrecognised is better than showing the wrong mode as if it were selected.
#[must_use]
pub fn index_of(mode: MonitorMode) -> u32 {
    let position = MonitorMode::all().iter().position(|m| *m == mode);
    u32::try_from(position.unwrap_or(0)).unwrap_or(0)
}

/// The mode at picker index `index`, or `Off` if the index is out of range.
#[must_use]
pub fn from_index(index: u32) -> MonitorMode {
    usize::try_from(index)
        .ok()
        .and_then(|i| MonitorMode::all().get(i).copied())
        .unwrap_or_default()
}

/// Lines for `~/.bashrc` or `~/.zshrc` on a server that make Command mode work
/// there.
///
/// VTE reports a finished command through its `vte.shell.postexec` termprop,
/// which only VTE's own sequence sets (`OSC 666 ; vte.shell.postexec=<status>`),
/// not the OSC 133 marks other shell integrations emit. VTE's `vte.sh` sends it,
/// but only when `VTE_VERSION` is set, which SSH does not pass on, so over SSH it
/// never runs. These lines send the same sequence after each command, and only
/// after a command: an empty Enter reports nothing. In bash the `PS0` array
/// subscript is evaluated for its side effect, marking that a command started,
/// and prints nothing. The hook hands the command's status on (`return $s`) to
/// the prompt hooks after it, and stays quiet where `vte.sh` is active
/// (`__vte_precmd` defined), which already reports, so nothing fires twice.
/// Every expansion has a default (`${x:-}`), so the lines also work in a shell
/// that runs with `set -u` (nounset).
pub const SHELL_SETUP: &str = r#"# RustConn: report each finished command (Activity Monitor > Command finished)
if [ -n "${ZSH_VERSION:-}" ]; then
  __rustconn_ran=
  __rustconn_preexec() { __rustconn_ran=1; }
  __rustconn_precmd() { local s=$?; [ -n "${__rustconn_ran:-}" ] && ! typeset -f __vte_precmd >/dev/null && printf '\033]666;vte.shell.postexec=%s\033\\' "$s"; __rustconn_ran=; return $s; }
  preexec_functions+=(__rustconn_preexec)
  precmd_functions=(__rustconn_precmd ${precmd_functions:-})
elif [ -n "${BASH_VERSION:-}" ]; then
  __rustconn_precmd() { local s=$?; [ -n "${__rustconn_ran:-}" ] && ! typeset -f __vte_precmd >/dev/null && printf '\033]666;vte.shell.postexec=%s\033\\' "$s"; __rustconn_ran=; return $s; }
  PS0='${__rustconn_a[__rustconn_ran=1]:-}'"${PS0:-}"
  PROMPT_COMMAND="__rustconn_precmd${PROMPT_COMMAND:+;$PROMPT_COMMAND}"
fi
"#;

/// Puts [`SHELL_SETUP`] on the clipboard of `widget`'s display.
pub fn copy_shell_setup(widget: &impl gtk4::prelude::IsA<gtk4::Widget>) {
    use gtk4::prelude::WidgetExt;
    widget.as_ref().clipboard().set_text(SHELL_SETUP);
}

/// A row offering [`SHELL_SETUP`] to copy, shown while `combo` is on Command.
#[must_use]
pub fn shell_setup_row(combo: &libadwaita::ComboRow) -> libadwaita::ActionRow {
    use gtk4::prelude::*;
    use libadwaita::prelude::*;

    let row = libadwaita::ActionRow::builder()
        .title(i18n("Server Setup"))
        .subtitle(i18n(
            "Command finished needs these lines in ~/.bashrc or ~/.zshrc on each server",
        ))
        .build();
    let button = gtk4::Button::builder()
        .label(i18n("Copy"))
        .valign(gtk4::Align::Center)
        .tooltip_text(i18n("Copy the lines for ~/.bashrc or ~/.zshrc"))
        .build();
    button.connect_clicked(|button| {
        copy_shell_setup(button);
        button.set_label(&i18n("Copied"));
        // Back to **Copy** after a moment, so the button can be used again
        // with its label telling the truth.
        let button = button.clone();
        gtk4::glib::timeout_add_local_once(std::time::Duration::from_secs(2), move || {
            button.set_label(&i18n("Copy"));
        });
    });
    row.add_suffix(&button);
    row.set_activatable_widget(Some(&button));

    let command = index_of(MonitorMode::Command);
    row.set_visible(combo.selected() == command);
    let row_clone = row.clone();
    combo.connect_selected_notify(move |combo| {
        row_clone.set_visible(combo.selected() == command);
    });
    row
}

/// One sentence for the mode row's subtitle, naming what Command mode needs.
///
/// Command mode is the only one that depends on the far end: VTE learns a command
/// finished because the *remote* shell said so through VTE's postexec termprop,
/// which means `vte.sh` or [`SHELL_SETUP`] has to run there. Saying so in the
/// row is the difference between a setting that looks broken and one the user can
/// act on.
#[must_use]
pub fn mode_row_subtitle() -> String {
    i18n("Command finished needs shell integration on the remote host")
}

#[cfg(test)]
mod tests {
    use rustconn_core::activity_monitor::MonitorMode;

    use super::{SHELL_SETUP, from_index, index_of};

    #[test]
    fn every_mode_round_trips_through_its_index() {
        for mode in MonitorMode::all() {
            assert_eq!(
                from_index(index_of(*mode)),
                *mode,
                "{mode:?} does not survive the picker"
            );
        }
    }

    #[test]
    fn off_is_first_so_an_unset_picker_means_off() {
        // Several call sites build a combo with `.selected(0)` before loading a
        // value; that default has to be the harmless mode.
        assert_eq!(from_index(0), MonitorMode::Off);
        assert_eq!(index_of(MonitorMode::Off), 0);
    }

    #[test]
    fn an_out_of_range_index_falls_back_to_off() {
        assert_eq!(from_index(u32::MAX), MonitorMode::Off);
        let past_the_end = u32::try_from(MonitorMode::all().len()).expect("small");
        assert_eq!(from_index(past_the_end), MonitorMode::Off);
    }

    #[test]
    fn shell_setup_sends_the_termprop_vte_reads() {
        // The termprop `termprops::connect_command_finished` listens to, set
        // through VTE's own sequence, in both shells.
        assert_eq!(
            SHELL_SETUP
                .matches(r#"printf '\033]666;vte.shell.postexec=%s\033\\' "$s"; __rustconn_ran=; return $s;"#)
                .count(),
            2
        );
        assert!(SHELL_SETUP.contains("ZSH_VERSION"));
        assert!(SHELL_SETUP.contains("BASH_VERSION"));
    }

    #[test]
    fn shell_setup_is_valid_bash() {
        // `bash -n` parses without running; skip where there is no bash.
        let Ok(output) = std::process::Command::new("bash")
            .args(["-n", "-c", SHELL_SETUP])
            .output()
        else {
            return;
        };
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// What the lines send for `true`, `false`, an empty Enter and `(exit 7)`.
    const EXPECTED_REPORTS: &str = "\x1b]666;vte.shell.postexec=0\x1b\\\x1b]666;vte.shell.postexec=1\x1b\\\x1b]666;vte.shell.postexec=7\x1b\\";

    /// Runs `script` with `shell` and `args`, or `None` where the shell is absent.
    fn run_shell(shell: &str, args: &[&str], script: &str) -> Option<std::process::Output> {
        std::process::Command::new(shell)
            .args(args)
            .arg(script)
            .stdin(std::process::Stdio::null())
            .output()
            .ok()
    }

    #[test]
    fn shell_setup_reports_under_nounset_in_bash() {
        // A non-interactive bash cannot show a prompt, so the prompt cycle is
        // played by hand: `${PS0@P}` expands PS0 as bash does before a command
        // (its subscript marks that a command ran), then the prompt hook runs.
        // PS0 and `@P` need bash 4.4; macOS's /bin/bash is 3.2.
        let script = format!(
            "set -u\n\
             ((BASH_VERSINFO[0] * 100 + BASH_VERSINFO[1] >= 404)) || {{ echo skip; exit 0; }}\n\
             {SHELL_SETUP}\n\
             __rustconn_precmd\n\
             p=${{PS0@P}}; true; __rustconn_precmd\n\
             p=${{PS0@P}}; false; __rustconn_precmd\n\
             __rustconn_precmd\n\
             p=${{PS0@P}}; (exit 7); __rustconn_precmd\n\
             exit 0\n"
        );
        let Some(output) = run_shell("bash", &["--noprofile", "--norc", "-c"], &script) else {
            return;
        };
        let stdout = String::from_utf8_lossy(&output.stdout);
        if stdout == "skip\n" {
            return;
        }
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(stdout, EXPECTED_REPORTS);
        assert_eq!(String::from_utf8_lossy(&output.stderr), "");
    }

    #[test]
    fn shell_setup_is_nounset_safe_in_zsh() {
        // Skipped where zsh is not installed. `-f` skips the user's startup
        // files, `-u` is nounset; the hook arrays start unset.
        let script = format!(
            "{SHELL_SETUP}\n\
             __rustconn_precmd\n\
             __rustconn_preexec; true; __rustconn_precmd\n\
             __rustconn_preexec; false; __rustconn_precmd\n\
             __rustconn_precmd\n\
             __rustconn_preexec; (exit 7); __rustconn_precmd\n\
             [[ ${{precmd_functions[1]}} == __rustconn_precmd ]] || exit 3\n\
             exit 0\n"
        );
        let Some(output) = run_shell("zsh", &["-f", "-u", "-c"], &script) else {
            return;
        };
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&output.stdout), EXPECTED_REPORTS);
        assert_eq!(String::from_utf8_lossy(&output.stderr), "");
    }
}
