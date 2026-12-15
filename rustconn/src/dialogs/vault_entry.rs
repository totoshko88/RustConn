//! Choosing an entry the user already keeps in the vault for a connection.
//!
//! By default a connection's Vault password lives in an entry RustConn writes
//! itself. The "Vault Entry" row lets the user point the connection at any
//! login entry of the vault instead — one they keep for that server anyway —
//! which RustConn then only reads (see `Connection::vault_entry`).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk4::prelude::*;
use libadwaita as adw;
use rustconn_core::config::SecretSettings;
use rustconn_core::models::VaultEntryRef;
use rustconn_core::secret::VaultEntrySummary;

use crate::i18n::i18n;

type ChangeHandler = Box<dyn Fn()>;

/// "Password" choices: where the Vault password is kept.
const KEPT_BY_RUSTCONN: u32 = 0;
const EXISTING_ENTRY: u32 = 1;

/// The rows of the connection dialog that say where a Vault password is
/// kept: in an entry RustConn saves, or in one the user already has.
#[derive(Clone)]
pub struct VaultEntryRow {
    /// "Password": saved by RustConn, or an existing vault entry.
    pub mode: adw::ComboRow,
    /// The existing entry chosen, with "Choose…"; shown in that mode only.
    pub row: adw::ActionRow,
    /// "Choose…": the dialog wires it once it knows the backend.
    pub choose: gtk4::Button,
    chosen: Rc<RefCell<Option<VaultEntryRef>>>,
    handlers: Rc<RefCell<Vec<ChangeHandler>>>,
}

impl VaultEntryRow {
    #[must_use]
    pub fn new() -> Self {
        let mode = adw::ComboRow::builder()
            .title(i18n("Password"))
            .model(&gtk4::StringList::new(&[
                &i18n("Saved by RustConn"),
                &i18n("Existing vault entry"),
            ]))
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
            let this = this.clone();
            this.mode.clone().connect_selected_notify(move |mode| {
                if mode.selected() == KEPT_BY_RUSTCONN {
                    this.chosen.borrow_mut().take();
                }
                this.changed();
            });
        }
        this.show();
        this
    }

    /// Whether "Existing vault entry" is selected.
    #[must_use]
    pub fn is_existing(&self) -> bool {
        self.mode.selected() == EXISTING_ENTRY
    }

    /// The entry chosen, `None` when RustConn keeps the password.
    #[must_use]
    pub fn get(&self) -> Option<VaultEntryRef> {
        if self.is_existing() {
            self.chosen.borrow().clone()
        } else {
            None
        }
    }

    /// Shows `entry` (`None`: kept by RustConn), as a dialog is populated.
    pub fn set(&self, entry: Option<VaultEntryRef>) {
        let existing = entry.is_some();
        *self.chosen.borrow_mut() = entry;
        let wanted = if existing {
            EXISTING_ENTRY
        } else {
            KEPT_BY_RUSTCONN
        };
        if self.mode.selected() == wanted {
            self.changed();
        } else {
            // Its notify handler calls `changed`.
            self.mode.set_selected(wanted);
        }
    }

    /// Records the entry the user picked from the list.
    pub fn choose_entry(&self, entry: VaultEntryRef) {
        *self.chosen.borrow_mut() = Some(entry);
        self.changed();
    }

    /// Forgets the entry but keeps the mode: after a change of backend the
    /// entry belonged to another account, while the user's wish to use an
    /// existing one still holds.
    pub fn forget_entry(&self) {
        if self.chosen.borrow_mut().take().is_some() {
            self.changed();
        }
    }

    /// Calls `handler` whenever the mode or the entry changes.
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

/// The filter's choices for `entries`: all, personal, then each organization
/// by name.
fn origins(entries: &[VaultEntrySummary]) -> Vec<Origin> {
    let mut names: Vec<&str> = entries
        .iter()
        .filter_map(|e| e.organization.as_deref())
        .collect();
    names.sort_unstable_by_key(|name| name.to_lowercase());
    names.dedup();
    [Origin::All, Origin::Personal]
        .into_iter()
        .chain(
            names
                .into_iter()
                .map(|n| Origin::Organization(n.to_owned())),
        )
        .collect()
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
    secret_settings: Rc<SecretSettings>,
    /// Bumped by every search: an answer to an older one is dropped.
    generation: Rc<Cell<u64>>,
}

/// Fewest characters a search is run for: one letter matches most of a large
/// vault, which is what searching is meant to avoid.
const MIN_SEARCH_CHARS: usize = 2;

/// Most rows shown for one search; past it the user narrows the search.
const MAX_ROWS: usize = 200;

/// The term to search the vault for, or `None` while too little is typed.
fn search_term(text: &str) -> Option<&str> {
    let term = text.trim();
    (term.chars().count() >= MIN_SEARCH_CHARS).then_some(term)
}

/// Shows the invitation to type, the state before any search.
fn show_search_hint(ui: &ChooserUi) {
    ui.generation.set(ui.generation.get() + 1);
    ui.status.set_icon_name(Some("system-search-symbolic"));
    ui.status.set_title(&i18n("Search the Vault"));
    ui.status.set_description(Some(&i18n(
        "Type part of a name, user name or address to find the entry.",
    )));
    ui.status.set_child(None::<&gtk4::Widget>);
    ui.stack.set_visible_child_name("status");
}

/// Runs the search the field holds, or shows the hint while it is too short.
fn search_or_hint(ui: &ChooserUi) {
    let text = ui.search.text();
    match search_term(&text) {
        Some(term) => search_entries(ui.clone(), term.to_owned()),
        None => show_search_hint(ui),
    }
}

/// Searches the vault for `term` on a worker thread and shows what it finds.
/// A vault that cannot be read is usually locked: the master password field
/// is offered right here, so the user does not have to leave the dialog.
fn search_entries(ui: ChooserUi, term: String) {
    let generation = ui.generation.get() + 1;
    ui.generation.set(generation);
    ui.status.set_icon_name(Some("system-search-symbolic"));
    ui.status.set_title(&i18n("Searching the vault…"));
    ui.status.set_description(None);
    ui.status.set_child(Some(&crate::spinner::sized(32, 32)));
    ui.stack.set_visible_child_name("status");
    let settings = (*ui.secret_settings).clone();
    gtk4::glib::spawn_future_local(async move {
        let result = gtk4::gio::spawn_blocking(move || {
            crate::vault_ops::list_vault_entries(&settings, &term)
        })
        .await
        .unwrap_or_else(|_| Err("the vault reader stopped unexpectedly".to_owned()));
        if ui.generation.get() != generation {
            return; // the user typed on: a newer search owns the dialog
        }
        match result {
            Ok(found) if found.is_empty() => {
                ui.status.set_child(None::<&gtk4::Widget>);
                ui.status.set_title(&i18n("No Matching Entries"));
                ui.status.set_description(Some(&i18n(
                    "No login entry of this vault matches the search.",
                )));
            }
            Ok(mut found) => {
                let more = found.len() > MAX_ROWS;
                found.truncate(MAX_ROWS);
                while let Some(row) = ui.list.first_child() {
                    ui.list.remove(&row);
                }
                let choices = origins(&found);
                // Only worth a filter, and a label per row, when there is
                // more than the personal vault to tell apart.
                let shared = choices.len() > 2;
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
                ui.origin_filter.set_visible(shared);
                if more {
                    let note = adw::ActionRow::builder()
                        .title(i18n("More entries match: type more to narrow the search."))
                        .css_classes(["dim-label"])
                        .activatable(false)
                        .build();
                    ui.list.append(&note);
                }
                *ui.entries.borrow_mut() = found;
                ui.list.invalidate_filter();
                ui.stack.set_visible_child_name("list");
            }
            Err(e) => {
                tracing::warn!(error = %e, "Could not list the vault's entries");
                offer_unlock(&ui);
            }
        }
    });
}

/// Shows the master password field in the chooser; unlocking loads the list.
fn offer_unlock(ui: &ChooserUi) {
    ui.status.set_icon_name(Some("system-lock-screen-symbolic"));
    ui.status.set_title(&i18n("The Vault Is Locked"));
    ui.status.set_description(Some(&i18n(
        "Enter the master password to list its entries.",
    )));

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
        .width_request(320)
        .halign(gtk4::Align::Center)
        .build();
    form.append(&fields);
    form.append(&error);
    form.append(&unlock);
    ui.status.set_child(Some(&form));

    let submit = {
        let ui = ui.clone();
        let password = password.clone();
        let unlock = unlock.clone();
        let error = error.clone();
        move || {
            let typed = secrecy::SecretString::from(password.text().to_string());
            if secrecy::ExposeSecret::expose_secret(&typed).is_empty() {
                return;
            }
            unlock.set_sensitive(false);
            error.set_visible(false);
            let dir = ui.secret_settings.bitwarden_data_dir.clone();
            let ui = ui.clone();
            let unlock = unlock.clone();
            let error = error.clone();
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
                        rustconn_core::secret::set_session_key_in(dir.as_deref(), session);
                        search_or_hint(&ui);
                        ui.search.grab_focus();
                    }
                    Err(reason) => {
                        tracing::warn!(error = %reason, "Could not unlock the vault from the entry chooser");
                        error.set_text(&if reason.contains("Invalid master password") {
                            i18n("Invalid password")
                        } else if reason.contains("not logged in") {
                            i18n("This account is not signed in. Sign it in from Credential Backends first.")
                        } else {
                            i18n("Unlock failed")
                        });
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
    let scrolled = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vexpand(true)
        .child(&adw::Clamp::builder().maximum_size(600).child(&list).build())
        .build();
    let status = adw::StatusPage::new();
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
                .is_none_or(|entry| origin.admits(entry))
        });
    }
    // The vault is searched once the user pauses typing, not on every key.
    search.set_search_delay(400);
    {
        let list = list.clone();
        origin_filter.connect_selected_notify(move |_| list.invalidate_filter());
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

    let ui = ChooserUi {
        list,
        origin_filter,
        origins,
        stack,
        status,
        search: search.clone(),
        entries,
        secret_settings: Rc::new(secret_settings),
        generation: Rc::default(),
    };
    show_search_hint(&ui);
    search.connect_search_changed(move |_| search_or_hint(&ui));

    dialog.present(Some(parent));
    search.grab_focus();
}

#[cfg(test)]
mod tests {
    use super::{Origin, entry_subtitle, origins, search_term};
    use rustconn_core::secret::VaultEntrySummary;

    fn entry(name: &str, user: Option<&str>, host: Option<&str>) -> VaultEntrySummary {
        VaultEntrySummary {
            organization: None,
            id: "1".to_owned(),
            name: name.to_owned(),
            username: user.map(str::to_owned),
            host: host.map(str::to_owned),
        }
    }

    #[test]
    fn a_search_needs_a_few_characters() {
        assert_eq!(search_term(""), None);
        assert_eq!(search_term("  a "), None);
        assert_eq!(search_term(" web "), Some("web"));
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
