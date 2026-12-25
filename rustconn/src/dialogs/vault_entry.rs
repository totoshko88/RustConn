//! Choosing an entry the user already keeps in the vault for a connection.
//!
//! By default a connection's Vault password lives in an entry RustConn writes
//! itself. The "Use an existing vault entry" switch lets the user point the
//! connection at any login entry of the vault instead, one they keep for
//! that server anyway, which RustConn then only reads (see
//! `Connection::vault_entry`). Off, as it is for everyone who never needs it,
//! the editor looks as it always did.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk4::prelude::*;
use libadwaita as adw;
use rustconn_core::config::SecretSettings;
use rustconn_core::models::VaultEntryRef;
use rustconn_core::secret::VaultEntrySummary;

use crate::i18n::i18n;

type ChangeHandler = Box<dyn Fn()>;

/// The rows of the connection dialog that say where a Vault password is
/// kept: in an entry RustConn saves, or in one the user already has.
#[derive(Clone)]
pub struct VaultEntryRow {
    /// "Use an existing vault entry"; shown for a vault that lists entries.
    pub mode: adw::SwitchRow,
    /// The existing entry chosen, with "Choose…"; shown while the switch is on.
    pub row: adw::ActionRow,
    /// "Choose…": the dialog wires it once it knows the backend.
    pub choose: gtk4::Button,
    chosen: Rc<RefCell<Option<VaultEntryRef>>>,
    handlers: Rc<RefCell<Vec<ChangeHandler>>>,
}

impl VaultEntryRow {
    #[must_use]
    pub fn new() -> Self {
        let mode = adw::SwitchRow::builder()
            .title(i18n("Use an existing vault entry"))
            .subtitle(i18n(
                "Read the password from an entry you keep in the vault",
            ))
            .visible(false)
            .build();
        let row = adw::ActionRow::builder()
            .title(i18n("Entry"))
            .visible(false)
            .build();
        let choose = gtk4::Button::builder()
            .label(i18n("Choose…"))
            .valign(gtk4::Align::Center)
            .build();
        row.add_suffix(&choose);
        let this = Self {
            mode,
            row,
            choose,
            chosen: Rc::default(),
            handlers: Rc::default(),
        };
        {
            // Off hides the entry and keeps it, for when the switch is turned
            // on again.
            let this = this.clone();
            this.mode
                .clone()
                .connect_active_notify(move |_| this.changed());
        }
        this.show();
        this
    }

    /// Whether the switch is on.
    #[must_use]
    pub fn is_existing(&self) -> bool {
        self.mode.is_active()
    }

    /// The entry in use, `None` when RustConn keeps the password.
    #[must_use]
    pub fn get(&self) -> Option<VaultEntryRef> {
        if self.is_existing() {
            self.chosen.borrow().clone()
        } else {
            None
        }
    }

    /// The choice to save: the entry, kept while the switch is off, and
    /// whether it is off.
    #[must_use]
    pub fn choice(&self) -> (Option<VaultEntryRef>, bool) {
        let entry = self.chosen.borrow().clone();
        let off = entry.is_some() && !self.is_existing();
        (entry, off)
    }

    /// Shows `entry` and its switch, as a dialog is populated.
    pub fn set(&self, entry: Option<VaultEntryRef>, off: bool) {
        let on = entry.is_some() && !off;
        *self.chosen.borrow_mut() = entry;
        if self.mode.is_active() == on {
            self.changed();
        } else {
            // Its notify handler calls `changed`.
            self.mode.set_active(on);
        }
    }

    /// Records the entry the user picked from the list.
    pub fn choose_entry(&self, entry: VaultEntryRef) {
        *self.chosen.borrow_mut() = Some(entry);
        self.changed();
    }

    /// Forgets the entry but keeps the switch: after a change of backend the
    /// entry belonged to another account, while the user's wish to use an
    /// existing one still holds.
    pub fn forget_entry(&self) {
        if self.chosen.borrow_mut().take().is_some() {
            self.changed();
        }
    }

    /// Calls `handler` whenever the switch or the entry changes.
    pub fn connect_changed(&self, handler: impl Fn() + 'static) {
        self.handlers.borrow_mut().push(Box::new(handler));
    }

    fn changed(&self) {
        self.show();
        for handler in self.handlers.borrow().iter() {
            handler();
        }
    }

    fn show(&self) {
        match self.chosen.borrow().as_ref() {
            Some(entry) => self.row.set_subtitle(&glib_escape(&entry.name)),
            None => self.row.set_subtitle(&i18n("None chosen yet")),
        }
    }
}

impl Default for VaultEntryRow {
    fn default() -> Self {
        Self::new()
    }
}

fn glib_escape(text: &str) -> String {
    gtk4::glib::markup_escape_text(text).to_string()
}

/// The second line of an entry in the list: its username and host.
fn entry_subtitle(entry: &VaultEntrySummary) -> String {
    match (entry.username.as_deref(), entry.host.as_deref()) {
        (Some(user), Some(host)) => format!("{user} · {host}"),
        (Some(one), None) | (None, Some(one)) => one.to_owned(),
        (None, None) => String::new(),
    }
}

/// A choice of the chooser's origin filter.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Origin {
    All,
    Personal,
    Organization(String),
}

impl Origin {
    fn label(&self) -> String {
        match self {
            Self::All => i18n("All Entries"),
            Self::Personal => i18n("Personal"),
            Self::Organization(name) => name.clone(),
        }
    }

    fn admits(&self, entry: &VaultEntrySummary) -> bool {
        match self {
            Self::All => true,
            Self::Personal => entry.organization.is_none(),
            Self::Organization(name) => entry.organization.as_deref() == Some(name),
        }
    }
}

/// The filter's choices for `entries`: all, personal (when there are personal
/// entries), then each organization by name.
fn origins(entries: &[VaultEntrySummary]) -> Vec<Origin> {
    let mut names: Vec<&str> = entries
        .iter()
        .filter_map(|e| e.organization.as_deref())
        .collect();
    names.sort_unstable_by_key(|name| name.to_lowercase());
    names.dedup();
    let personal = entries.iter().any(|e| e.organization.is_none());
    std::iter::once(Origin::All)
        .chain(personal.then_some(Origin::Personal))
        .chain(
            names
                .into_iter()
                .map(|n| Origin::Organization(n.to_owned())),
        )
        .collect()
}

/// Whether `entry` matches what is typed in the search field.
fn matches(entry: &VaultEntrySummary, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    query.is_empty()
        || [
            Some(entry.name.as_str()),
            entry.username.as_deref(),
            entry.host.as_deref(),
        ]
        .into_iter()
        .flatten()
        .any(|field| field.to_lowercase().contains(&query))
}

/// The chooser's widgets and state, for loading (again, after an unlock).
#[derive(Clone)]
struct ChooserUi {
    list: gtk4::ListBox,
    /// "All / Personal / each organization"; shown when an entry belongs to
    /// an organization.
    origin_filter: gtk4::DropDown,
    origins: Rc<RefCell<Vec<Origin>>>,
    stack: gtk4::Stack,
    status: adw::StatusPage,
    search: gtk4::SearchEntry,
    entries: Rc<RefCell<Vec<VaultEntrySummary>>>,
    /// Applies the search and the filter again, and says when nothing is left.
    refilter: Rc<dyn Fn()>,
    secret_settings: Rc<SecretSettings>,
}

/// Reads the entries on a worker thread and shows them. A vault that cannot
/// be read is usually locked: the master password field is offered right
/// here, so the user does not have to leave the dialog to unlock it.
fn load_entries(ui: ChooserUi) {
    ui.status.set_icon_name(Some("dialog-password-symbolic"));
    ui.status.set_title(&i18n("Reading the vault…"));
    ui.status.set_description(None);
    ui.status.set_child(Some(&crate::spinner::sized(32, 32)));
    ui.stack.set_visible_child_name("status");
    let settings = (*ui.secret_settings).clone();
    gtk4::glib::spawn_future_local(async move {
        let result =
            gtk4::gio::spawn_blocking(move || crate::vault_ops::list_vault_entries(&settings))
                .await
                .unwrap_or_else(|_| Err(i18n("The vault reader stopped unexpectedly.")));
        match result {
            Ok(found) if found.is_empty() => {
                ui.status.set_child(None::<&gtk4::Widget>);
                ui.status.set_title(&i18n("No Login Entries"));
                ui.status
                    .set_description(Some(&i18n("This vault holds no login entries.")));
            }
            Ok(found) => {
                while let Some(row) = ui.list.first_child() {
                    ui.list.remove(&row);
                }
                let choices = origins(&found);
                // A label per row once any entry belongs to an organization;
                // a filter once there are two origins to choose between.
                let shared = found.iter().any(|e| e.organization.is_some());
                let several = choices.len() > 2;
                for entry in &found {
                    let row = adw::ActionRow::builder()
                        .title(glib_escape(&entry.name))
                        .subtitle(glib_escape(&entry_subtitle(entry)))
                        .activatable(true)
                        .build();
                    if shared {
                        let origin = gtk4::Label::builder()
                            .label(
                                entry
                                    .organization
                                    .clone()
                                    .unwrap_or_else(|| i18n("Personal")),
                            )
                            .css_classes(["dim-label", "caption"])
                            .valign(gtk4::Align::Center)
                            .build();
                        row.add_suffix(&origin);
                    }
                    ui.list.append(&row);
                }
                let labels: Vec<String> = choices.iter().map(Origin::label).collect();
                let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
                *ui.origins.borrow_mut() = choices;
                ui.origin_filter
                    .set_model(Some(&gtk4::StringList::new(&labels)));
                ui.origin_filter.set_selected(0);
                ui.origin_filter.set_visible(several);
                *ui.entries.borrow_mut() = found;
                // The rows were filtered as they were added, before the
                // entries were stored: a search typed while the vault was
                // being read applies only now.
                (ui.refilter)();
                ui.stack.set_visible_child_name("list");
                ui.search.grab_focus();
            }
            Err(e) => {
                tracing::warn!(error = %e, "Could not list the vault's entries");
                let has_session = rustconn_core::secret::has_session_key_in(
                    ui.secret_settings.bitwarden_data_dir.as_deref(),
                );
                if offers_unlock(ui.secret_settings.preferred_backend, has_session, &e) {
                    offer_unlock(&ui);
                } else {
                    // Other stores unlock outside RustConn (`op signin`, the
                    // GPG agent, the database password in Settings): say what
                    // failed instead of asking for a master password.
                    ui.status.set_child(None::<&gtk4::Widget>);
                    ui.status.set_icon_name(Some("dialog-warning-symbolic"));
                    ui.status.set_title(&i18n("Cannot Read the Vault"));
                    ui.status.set_description(Some(&glib_escape(&e)));
                }
            }
        }
    });
}

/// Whether a failed read of the vault asks for the master password: only a
/// Bitwarden account RustConn holds no session for, or one whose session `bw`
/// has since locked. Any other failure is shown as it is.
fn offers_unlock(
    backend: rustconn_core::config::SecretBackendType,
    has_session: bool,
    error: &str,
) -> bool {
    backend == rustconn_core::config::SecretBackendType::Bitwarden
        && (!has_session || error.contains("is locked"))
}

/// Shows the master password field in the chooser; unlocking loads the list.
fn offer_unlock(ui: &ChooserUi) {
    let reload = ui.clone();
    offer_unlock_in(
        &ui.status,
        ui.secret_settings.bitwarden_data_dir.clone(),
        &i18n("Enter the master password to list its entries."),
        move || load_entries(reload.clone()),
    );
}

/// Turns `status` into a "The Vault Is Locked" page with a master password field.
///
/// A chooser can then unlock the Bitwarden account in `dir` without the user
/// leaving it. `on_unlocked` runs once the session is stored; it is expected
/// to read the vault again.
pub fn offer_unlock_in(
    status: &adw::StatusPage,
    dir: Option<std::path::PathBuf>,
    description: &str,
    on_unlocked: impl Fn() + 'static,
) {
    status.set_icon_name(Some("system-lock-screen-symbolic"));
    status.set_title(&i18n("The Vault Is Locked"));
    status.set_description(Some(description));

    let password = adw::PasswordEntryRow::builder()
        .title(i18n("Master Password"))
        .build();
    let fields = gtk4::ListBox::builder()
        .selection_mode(gtk4::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    fields.append(&password);
    let unlock = gtk4::Button::builder()
        .label(i18n("Unlock"))
        .halign(gtk4::Align::Center)
        .css_classes(["suggested-action", "pill"])
        .build();
    let error = gtk4::Label::builder()
        .css_classes(["error"])
        .wrap(true)
        .visible(false)
        .build();
    let form = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(12)
        .width_request(280)
        .halign(gtk4::Align::Center)
        .build();
    form.append(&fields);
    form.append(&error);
    form.append(&unlock);
    status.set_child(Some(&form));

    let on_unlocked = Rc::new(on_unlocked);
    let submit = {
        let password = password.clone();
        let unlock = unlock.clone();
        let error = error.clone();
        move || {
            let typed = secrecy::SecretString::from(password.text().to_string());
            if secrecy::ExposeSecret::expose_secret(&typed).is_empty() {
                return;
            }
            // The widget would otherwise keep the master password after the
            // attempt, as the Bitwarden unlock dialog does not.
            password.set_text("");
            unlock.set_sensitive(false);
            error.set_visible(false);
            let dir = dir.clone();
            let unlock = unlock.clone();
            let error = error.clone();
            let on_unlocked = on_unlocked.clone();
            gtk4::glib::spawn_future_local(async move {
                let worker_dir = dir.clone();
                let result = gtk4::gio::spawn_blocking(move || {
                    rustconn_core::secret::unlock_vault_blocking_in(worker_dir.as_deref(), &typed)
                        .map_err(|e| e.to_string())
                })
                .await
                .unwrap_or_else(|_| Err(String::new()));
                match result {
                    Ok(session) => {
                        crate::dialogs::bitwarden_unlock::store_unlocked_session(
                            dir.as_deref(),
                            session,
                        );
                        on_unlocked();
                    }
                    Err(reason) => {
                        tracing::warn!(error = %reason, "Could not unlock the vault from a chooser");
                        error.set_text(&crate::dialogs::bitwarden_unlock::failure_text(&reason));
                        error.set_visible(true);
                        unlock.set_sensitive(true);
                    }
                }
            });
        }
    };
    let submit = Rc::new(submit);
    {
        let submit = submit.clone();
        unlock.connect_clicked(move |_| submit());
    }
    password.connect_entry_activated(move |_| submit());
    password.grab_focus();
}

/// Opens the list of the vault's login entries; `on_pick` gets the one the
/// user activates. The vault is unlocked and read on a worker thread.
pub fn present_chooser(
    parent: &impl IsA<gtk4::Widget>,
    secret_settings: SecretSettings,
    on_pick: impl Fn(&VaultEntrySummary) + 'static,
) {
    let dialog = adw::Dialog::builder()
        .title(i18n("Choose a Vault Entry"))
        .content_width(520)
        .content_height(600)
        .build();
    let header = adw::HeaderBar::new();
    let search = gtk4::SearchEntry::builder()
        .placeholder_text(i18n("Search by name, user or host"))
        .hexpand(true)
        .build();
    search.update_property(&[gtk4::accessible::Property::Label(&i18n(
        "Search by name, user or host",
    ))]);
    crate::dialogs::widgets::close_dialog_on_escape(&search);
    header.set_title_widget(Some(&search));

    let list = gtk4::ListBox::builder()
        .selection_mode(gtk4::SelectionMode::None)
        .css_classes(["boxed-list"])
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .valign(gtk4::Align::Start)
        .build();
    // Shown when the search or the filter hides every entry. Not the list's
    // placeholder: GTK shows that only for a list without rows, not for one
    // whose rows are all filtered out.
    let no_match = gtk4::Label::builder()
        .label(i18n("No matches found"))
        .css_classes(["dim-label"])
        .margin_top(24)
        .visible(false)
        .build();
    let content = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    content.append(&no_match);
    content.append(&list);
    let scrolled = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vexpand(true)
        .child(
            &adw::Clamp::builder()
                .maximum_size(600)
                .child(&content)
                .build(),
        )
        .build();
    let status = adw::StatusPage::builder()
        .icon_name("dialog-password-symbolic")
        .title(i18n("Reading the vault…"))
        .child(&crate::spinner::sized(32, 32))
        .build();
    let stack = gtk4::Stack::new();
    stack.add_named(&status, Some("status"));
    stack.add_named(&scrolled, Some("list"));
    stack.set_visible_child_name("status");

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&stack));
    dialog.set_child(Some(&toolbar));

    let origin_filter = gtk4::DropDown::builder()
        .tooltip_text(i18n("Show entries of"))
        .visible(false)
        .build();
    origin_filter.update_property(&[gtk4::accessible::Property::Label(&i18n("Show entries of"))]);
    header.pack_end(&origin_filter);
    let origins: Rc<RefCell<Vec<Origin>>> = Rc::default();

    let entries: Rc<RefCell<Vec<VaultEntrySummary>>> = Rc::default();
    {
        let entries = entries.clone();
        let search = search.clone();
        let origins = origins.clone();
        let origin_filter = origin_filter.clone();
        list.set_filter_func(move |row| {
            let index = usize::try_from(row.index()).unwrap_or(usize::MAX);
            let origin = origins
                .borrow()
                .get(origin_filter.selected() as usize)
                .cloned()
                .unwrap_or(Origin::All);
            entries
                .borrow()
                .get(index)
                .is_none_or(|entry| matches(entry, &search.text()) && origin.admits(entry))
        });
    }
    let refilter = {
        let list = list.clone();
        let entries = entries.clone();
        let search = search.clone();
        let origins = origins.clone();
        let origin_filter = origin_filter.clone();
        let no_match = no_match.clone();
        Rc::new(move || {
            list.invalidate_filter();
            let origin = origins
                .borrow()
                .get(origin_filter.selected() as usize)
                .cloned()
                .unwrap_or(Origin::All);
            let query = search.text();
            let entries = entries.borrow();
            let any = entries
                .iter()
                .any(|entry| matches(entry, &query) && origin.admits(entry));
            no_match.set_visible(!entries.is_empty() && !any);
        })
    };
    {
        let refilter = refilter.clone();
        search.connect_search_changed(move |_| refilter());
    }
    {
        let refilter = refilter.clone();
        origin_filter.connect_selected_notify(move |_| refilter());
    }
    {
        let entries = entries.clone();
        let dialog = dialog.clone();
        list.connect_row_activated(move |_, row| {
            let index = usize::try_from(row.index()).unwrap_or(usize::MAX);
            let picked = entries.borrow().get(index).cloned();
            if let Some(entry) = picked {
                on_pick(&entry);
                dialog.close();
            }
        });
    }

    load_entries(ChooserUi {
        list,
        origin_filter,
        origins,
        stack,
        status,
        search,
        entries,
        refilter,
        secret_settings: Rc::new(secret_settings),
    });

    dialog.present(Some(parent));
}

#[cfg(test)]
mod tests {
    use super::{Origin, entry_subtitle, matches, offers_unlock, origins};
    use rustconn_core::config::SecretBackendType;
    use rustconn_core::secret::VaultEntrySummary;

    #[test]
    fn only_a_locked_bitwarden_vault_asks_for_the_master_password() {
        let bw = SecretBackendType::Bitwarden;
        assert!(offers_unlock(bw, false, "anything"));
        assert!(offers_unlock(
            bw,
            true,
            "Bitwarden vault is locked. Please unlock with 'bw unlock'"
        ));
        // Unlocked, but the read failed for another reason: say so.
        assert!(!offers_unlock(bw, true, "network unreachable"));
        assert!(!offers_unlock(
            SecretBackendType::OnePassword,
            false,
            "anything"
        ));
    }

    fn entry(name: &str, user: Option<&str>, host: Option<&str>) -> VaultEntrySummary {
        VaultEntrySummary {
            organization: None,
            id: "1".to_owned(),
            name: name.to_owned(),
            username: user.map(str::to_owned),
            host: host.map(str::to_owned),
            url: None,
        }
    }

    #[test]
    fn search_looks_at_name_user_and_host_ignoring_case() {
        let e = entry("Web Server", Some("root"), Some("web.example.org"));
        assert!(matches(&e, ""));
        assert!(matches(&e, "web s"));
        assert!(matches(&e, "ROOT"));
        assert!(matches(&e, "example"));
        assert!(!matches(&e, "db"));
    }

    #[test]
    fn the_origin_filter_lists_each_organization_once() {
        let mut team = entry("t", None, None);
        team.organization = Some("Acme".to_owned());
        let mine = entry("m", None, None);
        let found = vec![team.clone(), mine.clone(), team.clone()];
        let choices = origins(&found);
        assert_eq!(
            choices,
            [
                Origin::All,
                Origin::Personal,
                Origin::Organization("Acme".to_owned())
            ]
        );
        assert!(Origin::Personal.admits(&mine));
        assert!(!Origin::Personal.admits(&team));
        assert!(choices[2].admits(&team));
        assert!(!choices[2].admits(&mine));
        assert!(Origin::All.admits(&team));
        // Only an organization's entries: nothing personal to offer.
        assert_eq!(
            origins(&[team.clone()]),
            [Origin::All, Origin::Organization("Acme".to_owned())]
        );
    }

    #[test]
    fn the_subtitle_shows_what_there_is() {
        assert_eq!(
            entry_subtitle(&entry("a", Some("root"), Some("h"))),
            "root · h"
        );
        assert_eq!(entry_subtitle(&entry("a", None, Some("h"))), "h");
        assert_eq!(entry_subtitle(&entry("a", None, None)), "");
    }
}
