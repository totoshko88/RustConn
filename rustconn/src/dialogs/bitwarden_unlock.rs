//! Unlock dialog for a locked Bitwarden vault.
//!
//! Shown from two places: when a connection needs a saved password and the
//! vault is locked (with "Enter Password Instead" as a way round it), and when
//! the user clicks the lock indicator on the sidebar. The master password is
//! handed to `bw` through the environment and never stored; what stays is the
//! session key, in memory, until RustConn closes.
//!
//! GNOME HIG: `AdwAlertDialog` with an `AdwPasswordEntryRow`. `can-close` is
//! switched off for the same reason as in the portable unlock dialog: a
//! mistyped password must leave the dialog open with the error next to it.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use adw::prelude::*;
use gtk4::prelude::*;
use libadwaita as adw;
use secrecy::SecretString;

use crate::i18n::{i18n, i18n_f};

/// Why the dialog was opened.
#[derive(Debug, Clone)]
pub enum BitwardenUnlockContext {
    /// A connection is waiting for the vault; carries its name.
    Connection(String),
    /// The user asked to unlock from the indicator.
    Indicator,
}

/// How the dialog ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BitwardenUnlockResponse {
    /// The user gave up. For a connection this means the connection is not
    /// started.
    Cancel,
    /// The user chose to type the connection's own password instead.
    EnterPasswordInstead,
    /// The vault is unlocked and its session key is stored.
    Unlocked,
}

type Waiter = Box<dyn Fn(BitwardenUnlockResponse)>;

thread_local! {
    /// Accounts with a dialog on screen, and the connections that asked for the
    /// same account meanwhile. Two connections started together share one
    /// dialog and get its answer, instead of stacking two prompts.
    static OPEN: RefCell<Vec<(Option<PathBuf>, Vec<Waiter>)>> = const { RefCell::new(Vec::new()) };
}

/// Hands the answer to every connection that queued behind the dialog.
fn finish(dir: Option<&std::path::Path>, response: BitwardenUnlockResponse) {
    let waiters = OPEN.with(|open| {
        let mut open = open.borrow_mut();
        open.iter()
            .position(|(d, _)| d.as_deref() == dir)
            .map(|i| open.remove(i).1)
            .unwrap_or_default()
    });
    for waiter in waiters {
        waiter(response);
    }
}

/// Maps the text of an unlock failure to what the user is told.
///
/// The master password never appears in `reason`; `bw` reports the failure
/// class only.
pub(crate) fn failure_text(reason: &str) -> String {
    if reason.contains("Invalid master password") {
        i18n("Invalid master password")
    } else if reason.contains("not logged in") {
        i18n("This account is not signed in. Sign it in from Settings, Secrets first.")
    } else {
        i18n("Could not unlock the vault. Check your connection and try again.")
    }
}

/// Stores `session` for the Bitwarden account in `dir` and refreshes what
/// waits on an unlock: the lock indicator, the banner and the cached misses
/// of secret global variables. Every place that unlocks the account calls it.
pub(crate) fn store_unlocked_session(dir: Option<&std::path::Path>, session: SecretString) {
    rustconn_core::secret::set_session_key_in(dir, session);
    crate::dialogs::settings::secrets_tab::detection::note_bitwarden_unlocked();
    crate::secret_lock::forget_dismissal(dir);
    crate::vault_ops::forget_global_secret_misses();
    crate::app::recheck_secret_backend_on_active_window();
}

/// Shows the dialog for the Bitwarden account whose `bw` data directory is
/// `dir` (`None` is the default account). `label` names it for the user.
///
/// On success the session key is already stored and the lock indicator is
/// refreshed before `callback` runs.
pub fn show_bitwarden_unlock_dialog<F>(
    parent: &impl IsA<gtk4::Widget>,
    label: &str,
    dir: Option<PathBuf>,
    context: &BitwardenUnlockContext,
    callback: F,
) where
    F: Fn(BitwardenUnlockResponse) + 'static,
{
    // A dialog for this account is already up: wait for its answer.
    let mut callback = Some(callback);
    OPEN.with(|open| {
        let mut open = open.borrow_mut();
        if let Some((_, waiters)) = open.iter_mut().find(|(d, _)| *d == dir) {
            if let Some(cb) = callback.take() {
                waiters.push(Box::new(cb));
            }
        } else {
            open.push((dir.clone(), Vec::new()));
        }
    });
    let Some(callback) = callback else {
        return;
    };

    let heading = i18n_f("Unlock {}", &[label]);
    let body = match context {
        BitwardenUnlockContext::Connection(name) => i18n_f(
            "Enter your master password to use the saved password for “{}”. The password is not stored. The vault stays unlocked until you close RustConn.",
            &[name],
        ),
        BitwardenUnlockContext::Indicator => i18n(
            "Enter your master password. The password is not stored. The vault stays unlocked until you close RustConn.",
        ),
    };
    let for_connection = matches!(context, BitwardenUnlockContext::Connection(_));

    let dialog = adw::AlertDialog::new(Some(&heading), Some(&body));

    let extra = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
    let group = adw::PreferencesGroup::new();
    let password_row = adw::PasswordEntryRow::new();
    password_row.set_title(&i18n("Master password"));
    password_row.set_activates_default(true);
    group.add(&password_row);
    extra.append(&group);

    let status = gtk4::Label::builder()
        .wrap(true)
        .xalign(0.0)
        .visible(false)
        .build();
    extra.append(&status);
    dialog.set_extra_child(Some(&extra));

    dialog.add_response("cancel", &i18n("Cancel"));
    if for_connection {
        dialog.add_response("manual", &i18n("Enter Password Instead"));
        dialog.add_response("unlock", &i18n("Unlock & Connect"));
    } else {
        dialog.add_response("unlock", &i18n("Unlock"));
    }
    dialog.set_default_response(Some("unlock"));
    dialog.set_close_response("cancel");
    dialog.set_response_appearance("unlock", adw::ResponseAppearance::Suggested);
    dialog.set_can_close(false);

    dialog.set_response_enabled("unlock", false);
    {
        let dialog = dialog.clone();
        password_row.connect_changed(move |row| {
            dialog.set_response_enabled("unlock", !row.text().is_empty());
        });
    }

    let focus_row = password_row.clone();
    let callback = Rc::new(RefCell::new(Some(callback)));
    let close_callback = callback.clone();
    // Set while an unlock runs, so the close-attempt handler does not read the
    // click on "Unlock" as a way out (see the portable unlock dialog).
    let busy = Rc::new(Cell::new(false));
    let busy_close = busy.clone();
    let dir_close = dir.clone();

    dialog.connect_response(None, move |dialog, response| {
        match response {
            "unlock" => {
                let typed = password_row.text().to_string();
                if typed.is_empty() {
                    return;
                }
                let password = SecretString::from(typed);
                // The entry keeps its own copy of the text until it is cleared.
                password_row.set_text("");
                busy.set(true);

                status.set_text(&i18n("Unlocking…"));
                status.remove_css_class("error");
                status.add_css_class("dim-label");
                status.set_visible(true);
                dialog.set_response_enabled("unlock", false);
                dialog.set_response_enabled("cancel", false);
                if dialog.has_response("manual") {
                    dialog.set_response_enabled("manual", false);
                }
                password_row.set_sensitive(false);

                let worker_dir = dir.clone();
                let dir = dir.clone();
                let dialog = dialog.clone();
                let status = status.clone();
                let password_row = password_row.clone();
                let busy = busy.clone();
                let callback = callback.clone();
                gtk4::glib::spawn_future_local(async move {
                    let result = gtk4::gio::spawn_blocking(move || {
                        rustconn_core::secret::unlock_vault_blocking_in(
                            worker_dir.as_deref(),
                            &password,
                        )
                        .map_err(|e| e.to_string())
                    })
                    .await
                    .unwrap_or_else(|_| Err(String::new()));
                    match result {
                        Ok(session) => {
                            store_unlocked_session(dir.as_deref(), session);
                            let cb = callback.borrow_mut().take();
                            dialog.force_close();
                            if let Some(cb) = cb {
                                cb(BitwardenUnlockResponse::Unlocked);
                            }
                            finish(dir.as_deref(), BitwardenUnlockResponse::Unlocked);
                        }
                        Err(reason) => {
                            // The reason is `bw`'s failure class, never the
                            // password.
                            tracing::warn!(error = %reason, "Bitwarden unlock from the dialog failed");
                            status.set_text(&failure_text(&reason));
                            status.remove_css_class("dim-label");
                            status.add_css_class("error");
                            dialog.set_response_enabled("cancel", true);
                            if dialog.has_response("manual") {
                                dialog.set_response_enabled("manual", true);
                            }
                            password_row.set_sensitive(true);
                            password_row.grab_focus();
                            busy.set(false);
                        }
                    }
                });
            }
            other => {
                // `can-close` is off, so closing is ours to do.
                dialog.force_close();
                let answer = if other == "manual" {
                    BitwardenUnlockResponse::EnterPasswordInstead
                } else {
                    BitwardenUnlockResponse::Cancel
                };
                if let Some(cb) = callback.borrow_mut().take() {
                    cb(answer);
                }
                finish(dir.as_deref(), answer);
            }
        }
    });

    // Escape and the close button arrive here, not as a response. Deferred to
    // idle so a response emitted by the same click runs first.
    dialog.connect_close_attempt(move |dialog| {
        let dialog = dialog.clone();
        let close_callback = close_callback.clone();
        let busy = busy_close.clone();
        let dir = dir_close.clone();
        gtk4::glib::idle_add_local_once(move || {
            if busy.get() {
                return;
            }
            let Some(cb) = close_callback.borrow_mut().take() else {
                return;
            };
            dialog.force_close();
            cb(BitwardenUnlockResponse::Cancel);
            finish(dir.as_deref(), BitwardenUnlockResponse::Cancel);
        });
    });

    dialog.present(Some(parent));
    focus_row.grab_focus();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failure_text_distinguishes_the_known_failures() {
        assert_ne!(
            failure_text("Invalid master password"),
            failure_text("anything else")
        );
        assert_ne!(
            failure_text("You are not logged in"),
            failure_text("anything else")
        );
    }
}
