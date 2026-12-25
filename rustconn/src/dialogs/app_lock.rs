//! Setting up, changing and turning off App Lock.
//!
//! One dialog holds every App Lock setting, because each of them can weaken the
//! lock: once it is on, nothing here is saved without the current password.

use std::rc::Rc;

use adw::prelude::*;
use gtk4::prelude::*;
use gtk4::{gio, glib};
use libadwaita as adw;
use rustconn_core::config::{AppLock, ConfigManager, SavedAppLock};
use secrecy::SecretString;

use crate::i18n::{i18n, i18n_f};

/// The App Lock group of the Settings dialog.
pub fn settings_group() -> adw::PreferencesGroup {
    let button = gtk4::Button::builder()
        .valign(gtk4::Align::Center)
        .css_classes(["flat"])
        .build();
    let row = adw::ActionRow::builder()
        .title(i18n("App Lock"))
        .activatable_widget(&button)
        .build();
    row.add_suffix(&button);
    let group = adw::PreferencesGroup::new();
    group.add(&row);

    let refresh = {
        let row = row.downgrade();
        let button = button.downgrade();
        move || {
            let (Some(row), Some(button)) = (row.upgrade(), button.upgrade()) else {
                return;
            };
            if crate::app_lock::config().is_some() {
                row.set_subtitle(&i18n(
                    "A password is needed to start and to unlock RustConn",
                ));
                button.set_label(&i18n("Change…"));
            } else {
                row.set_subtitle(&i18n("Ask for a password before RustConn can be used"));
                button.set_label(&i18n("Set Up…"));
            }
        }
    };
    refresh();
    let refresh: Rc<dyn Fn()> = Rc::new(refresh);
    button.connect_clicked(move |button| show_dialog(button, Rc::clone(&refresh)));
    group
}

/// What the dialog asks the worker to do.
struct Change {
    /// The lock in force and the password typed for it; `None` on first setup.
    current: Option<(AppLock, SecretString)>,
    action: Action,
}

enum Action {
    TurnOff,
    Save {
        /// `None` keeps the current password.
        password: Option<SecretString>,
        idle_minutes: u32,
        lock_with_screen: bool,
        encrypt: bool,
    },
}

enum ChangeError {
    WrongPassword,
    Failed(String),
}

impl From<rustconn_core::error::ConfigError> for ChangeError {
    fn from(e: rustconn_core::error::ConfigError) -> Self {
        Self::Failed(e.to_string())
    }
}

/// Checks the current password and writes the change. Runs Argon2id up to twice
/// and may rewrite every configuration file, so never on the GTK thread.
fn apply(change: Change) -> Result<Option<SavedAppLock>, ChangeError> {
    let manager = ConfigManager::new()?;
    if let Some((lock, typed)) = &change.current
        && !manager.unlock_app(lock, typed)?
    {
        return Err(ChangeError::WrongPassword);
    }
    match change.action {
        Action::TurnOff => {
            manager.remove_app_lock()?;
            Ok(None)
        }
        Action::Save {
            password,
            idle_minutes,
            lock_with_screen,
            encrypt,
        } => {
            // Neither on first setup leaves an empty password, which is refused.
            let password = password
                .or_else(|| change.current.map(|(_, typed)| typed))
                .unwrap_or_default();
            Ok(Some(manager.set_app_lock(
                &password,
                idle_minutes,
                lock_with_screen,
                encrypt,
            )?))
        }
    }
}

/// The Save button's label while a change is written.
fn busy_label(turning_off: bool) -> String {
    if turning_off {
        i18n("Turning Off…")
    } else {
        i18n("Saving…")
    }
}

/// The dialog's rows, for the handlers that read them.
#[derive(Clone)]
struct Form {
    dialog: adw::Dialog,
    page: adw::PreferencesPage,
    cancel_button: gtk4::Button,
    save_button: gtk4::Button,
    spinner: gtk4::Spinner,
    current_row: adw::PasswordEntryRow,
    new_row: adw::PasswordEntryRow,
    confirm_row: adw::PasswordEntryRow,
    idle_row: adw::SpinRow,
    screen_row: adw::SwitchRow,
    encrypt_row: adw::SwitchRow,
    banner: adw::Banner,
    /// Whether the files were encrypted when the dialog opened.
    was_encrypted: bool,
}

impl Form {
    fn fail(&self, text: &str, row: &adw::PasswordEntryRow) {
        self.banner.set_title(text);
        self.banner.set_revealed(true);
        // The banner is not a live region (libadwaita rows lack the Accessible binding), so
        // the focused row announces the error.
        row.upcast_ref::<gtk4::Widget>()
            .announce(text, gtk4::AccessibleAnnouncementPriority::High);
        row.grab_focus();
    }

    /// Pairs the lock in force with the password typed for it; `None` on first
    /// setup. `Err` when the password is missing, which the form then says.
    fn current(&self, lock: Option<&AppLock>) -> Result<Option<(AppLock, SecretString)>, ()> {
        let Some(lock) = lock else {
            return Ok(None);
        };
        let typed = self.current_row.text();
        if typed.is_empty() {
            self.fail(&i18n("Enter the current password"), &self.current_row);
            return Err(());
        }
        Ok(Some((lock.clone(), SecretString::from(typed.to_string()))))
    }

    fn save(&self, lock: Option<&AppLock>, on_changed: &Rc<dyn Fn()>) {
        let Ok(current) = self.current(lock) else {
            return;
        };
        let new = self.new_row.text();
        if new.is_empty() && current.is_none() {
            self.fail(&i18n("Enter a new password"), &self.new_row);
            return;
        }
        if !new.is_empty() && new.chars().count() < AppLock::MIN_PASSWORD_CHARS {
            self.fail(
                &i18n_f(
                    "Use at least {} characters",
                    &[&AppLock::MIN_PASSWORD_CHARS.to_string()],
                ),
                &self.new_row,
            );
            return;
        }
        // Asked for twice because there is no way back in after a typo.
        if new != self.confirm_row.text() {
            self.fail(&i18n("The passwords do not match"), &self.confirm_row);
            return;
        }
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "the row's adjustment keeps the value between 0 and 1440"
        )]
        let idle_minutes = self.idle_row.value() as u32;
        let action = Action::Save {
            password: (!new.is_empty()).then(|| SecretString::from(new.to_string())),
            idle_minutes,
            lock_with_screen: self.screen_row.is_active(),
            encrypt: self.encrypt_row.is_active(),
        };
        self.run(Change { current, action }, Rc::clone(on_changed));
    }

    fn turn_off(&self, lock: Option<&AppLock>, on_changed: &Rc<dyn Fn()>) {
        if let Ok(current) = self.current(lock) {
            let action = Action::TurnOff;
            self.run(Change { current, action }, Rc::clone(on_changed));
        }
    }

    fn set_busy(&self, busy: bool, turning_off: bool) {
        self.page.set_sensitive(!busy);
        self.cancel_button.set_sensitive(!busy);
        self.save_button.set_sensitive(!busy);
        // Argon2id and the rewrite of every file take a while; say so.
        self.spinner.set_visible(busy);
        self.spinner.set_spinning(busy);
        self.save_button.set_label(&if busy {
            busy_label(turning_off)
        } else {
            i18n("Save")
        });
        // The write cannot be taken back once it runs, so the dialog stays to
        // report it.
        self.dialog.set_can_close(!busy);
    }

    fn run(&self, change: Change, on_changed: Rc<dyn Fn()>) {
        self.banner.set_revealed(false);
        let turning_off = matches!(change.action, Action::TurnOff);
        self.set_busy(true, turning_off);
        let form = self.clone();
        glib::spawn_future_local(async move {
            let outcome = gio::spawn_blocking(move || apply(change)).await;
            form.set_busy(false, turning_off);
            match outcome {
                Ok(Ok(saved)) => {
                    let (lock, unfinished) =
                        saved.map_or((None, None), |s| (Some(s.lock), s.unfinished));
                    tracing::info!(on = lock.is_some(), "App Lock settings changed");
                    crate::app_lock::set_config(lock);
                    // GTK keeps an entry's text until the widget is gone.
                    for row in [&form.current_row, &form.new_row, &form.confirm_row] {
                        row.set_text("");
                    }
                    on_changed();
                    let window = form.dialog.root();
                    let newly_encrypted = !form.was_encrypted
                        && crate::app_lock::config().is_some_and(|c| c.encrypts());
                    form.dialog.close();
                    if let (true, None, Some(window)) = (newly_encrypted, &unfinished, &window) {
                        crate::alert::show_alert(
                            window,
                            &i18n("Make a Settings Backup Now"),
                            &i18n(
                                "The key to the encrypted files is in app_lock.toml, and a settings backup keeps a copy of it. Make one with Backup Settings in Settings > Interface, and keep it away from this computer.",
                            ),
                        );
                    }
                    if let (Some(reason), Some(window)) = (unfinished, window) {
                        tracing::error!(%reason, "Some files are not encrypted yet");
                        crate::alert::show_error(
                            &window,
                            &i18n("Some Files Are Not Encrypted Yet"),
                            &i18n_f(
                                "App Lock is on. RustConn tries these files again the next time it is unlocked. The first problem was: {}",
                                &[&reason.to_string()],
                            ),
                        );
                    }
                }
                Ok(Err(ChangeError::WrongPassword)) => {
                    form.fail(&i18n("Incorrect password"), &form.current_row);
                }
                Ok(Err(ChangeError::Failed(reason))) => {
                    tracing::error!(%reason, "App Lock settings were not saved");
                    form.fail(
                        &i18n_f("Could not save the App Lock settings: {}", &[&reason]),
                        &form.new_row,
                    );
                }
                Err(_panic) => form.fail(&i18n("Verification failed"), &form.new_row),
            }
        });
    }
}

fn show_dialog(parent: &impl IsA<gtk4::Widget>, on_changed: Rc<dyn Fn()>) {
    let lock = crate::app_lock::config();
    let is_on = lock.is_some();

    // Enter in a password row presses Save, the dialog's default widget.
    let password_row = |title: String| {
        adw::PasswordEntryRow::builder()
            .title(title)
            .activates_default(true)
            .build()
    };
    let current_row = password_row(i18n("Current password"));
    let new_row = password_row(i18n("New password"));
    let confirm_row = password_row(i18n("Confirm new password"));

    // The hint sits in the description, which wraps: a row title is cut off
    // with an ellipsis on a 360 px window.
    let mut description = i18n(
        "A forgotten password cannot be recovered. App Lock protects the RustConn windows and rustconn-cli, but not external viewers.",
    );
    if is_on {
        description.push_str("\n\n");
        description.push_str(&i18n(
            "Leave the new password empty to keep the current one.",
        ));
        if lock.as_ref().is_some_and(AppLock::encrypts) {
            // The data key survives a password change; see SECURITY.md.
            description.push('\n');
            description.push_str(&i18n(
                "A new password does not change the key of the files. If the old password has leaked, turn encryption off and on again.",
            ));
        }
    }
    let password_group = adw::PreferencesGroup::builder()
        .description(description)
        .build();
    if is_on {
        password_group.add(&current_row);
    }
    password_group.add(&new_row);
    password_group.add(&confirm_row);

    let idle_row = adw::SpinRow::builder()
        .title(i18n("Lock after inactivity"))
        .subtitle(i18n("Minutes without input in RustConn; 0 never locks"))
        .adjustment(&gtk4::Adjustment::new(
            f64::from(lock.as_ref().map_or(0, |l| l.idle_minutes)),
            0.0,
            1440.0,
            1.0,
            10.0,
            0.0,
        ))
        .build();
    let screen_row = adw::SwitchRow::builder()
        .title(i18n("Lock with the screen"))
        .subtitle(if rustconn_core::is_sandboxed() {
            // The sandbox may hide the screen lock and the suspend from RustConn;
            // the row cannot tell whether an override was given.
            i18n("Also when the computer suspends. This sandbox may not report either; see the User Guide")
        } else {
            i18n("Also when the computer suspends")
        })
        .active(lock.as_ref().is_none_or(|l| l.lock_with_screen))
        .build();
    let auto_group = adw::PreferencesGroup::new();
    auto_group.add(&idle_row);
    auto_group.add(&screen_row);
    let encrypt_row = adw::SwitchRow::builder()
        .title(i18n("Encrypt connections and settings"))
        .subtitle(i18n(
            "The files on disk can only be read with the password. If you forget it, your connections are lost.",
        ))
        .active(lock.as_ref().is_some_and(AppLock::encrypts))
        .build();
    let encrypt_group = adw::PreferencesGroup::new();
    encrypt_group.add(&encrypt_row);

    let page = adw::PreferencesPage::new();
    page.add(&password_group);
    page.add(&auto_group);
    page.add(&encrypt_group);

    let save_button = gtk4::Button::with_label(&i18n("Save"));
    save_button.add_css_class("suggested-action");
    let cancel_button = gtk4::Button::with_label(&i18n("Cancel"));
    let header = adw::HeaderBar::builder()
        .show_end_title_buttons(false)
        .show_start_title_buttons(false)
        .build();
    header.pack_start(&cancel_button);
    header.pack_end(&save_button);
    let spinner = gtk4::Spinner::builder().visible(false).build();
    header.pack_end(&spinner);

    let banner = crate::toast::plain_banner("");

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.add_top_bar(&banner);
    toolbar.set_content(Some(&page));

    let dialog = adw::Dialog::builder()
        .title(i18n("App Lock"))
        .content_width(480)
        .child(&toolbar)
        .default_widget(&save_button)
        .build();

    // Without this the first Tab stop is Cancel; start in the field the user
    // fills in first: the current password, or the new one on first setup.
    dialog.set_focus(Some(if is_on { &current_row } else { &new_row }));

    let form = Form {
        dialog: dialog.clone(),
        page: page.clone(),
        cancel_button: cancel_button.clone(),
        save_button: save_button.clone(),
        spinner,
        current_row,
        new_row,
        confirm_row,
        idle_row,
        screen_row,
        encrypt_row,
        banner,
        was_encrypted: lock.as_ref().is_some_and(AppLock::encrypts),
    };

    if is_on {
        let off_button = gtk4::Button::builder()
            .label(i18n("Turn Off App Lock"))
            .halign(gtk4::Align::Center)
            .css_classes(["pill"])
            .build();
        let off_group = adw::PreferencesGroup::new();
        off_group.add(&off_button);
        page.add(&off_group);
        let form = form.clone();
        let lock = lock.clone();
        let on_changed = Rc::clone(&on_changed);
        off_button.connect_clicked(move |_| form.turn_off(lock.as_ref(), &on_changed));
    }

    {
        let dialog = dialog.clone();
        cancel_button.connect_clicked(move |_| {
            dialog.close();
        });
    }
    save_button.connect_clicked(move |_| form.save(lock.as_ref(), &on_changed));

    dialog.present(Some(parent));
}

#[cfg(test)]
mod tests {
    use super::busy_label;

    #[test]
    fn busy_label_names_the_running_change() {
        assert_eq!(busy_label(false), "Saving…");
        assert_eq!(busy_label(true), "Turning Off…");
    }
}
