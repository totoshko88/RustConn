//! Credential backends: the default backend plus any number of named profiles.
//!
//! A profile is a complete second configuration of the Secrets page — its own
//! backend type, account, options and stored secrets — so a user can keep, say,
//! a home and a work Bitwarden account side by side, or a KeePass database next
//! to the system keyring. A connection or group picks one in its dialog; without
//! a choice it uses the default backend.
//!
//! The editor reuses the Secrets page itself, so a profile offers every option
//! the default backend does, through the same code.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk4::prelude::*;
use libadwaita as adw;
use rustconn_core::config::{AppSettings, SecretBackendProfile, SecretBackendType, SecretSettings};
use uuid::Uuid;

use crate::dialogs::settings::secrets_tab::{
    backend_choices, backend_to_index, collect_secret_settings, create_secrets_page,
    load_secret_settings,
};
use crate::i18n::{i18n, i18n_f};
use crate::state::SharedAppState;

/// The name shown for the default backend when the user has not named it.
#[must_use]
pub fn default_backend_label(secrets: &SecretSettings) -> String {
    secrets
        .default_profile_name
        .clone()
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| i18n("Default"))
}

/// The backend type's name, as the Secrets page lists it.
fn type_label(settings: &SecretSettings) -> String {
    let choices = backend_choices();
    let index = backend_to_index(settings.preferred_backend) as usize;
    choices
        .get(index)
        .map_or_else(String::new, |choice| choice.label.clone())
}

/// Which backend an editor changes.
#[derive(Clone)]
enum EditTarget {
    Default,
    Profile(Uuid),
    New(Box<SecretBackendProfile>),
}

/// Shows the list of credential backends, where profiles are added, edited,
/// renamed and removed.
pub fn show_backend_profiles_dialog(parent: &impl IsA<gtk4::Widget>, state: SharedAppState) {
    let dialog = adw::Dialog::builder()
        .title(i18n("Credential Backends"))
        .content_width(560)
        .content_height(520)
        .build();

    let header = adw::HeaderBar::new();
    let add_button = gtk4::Button::builder()
        .icon_name("list-add-symbolic")
        .tooltip_text(i18n("Add Backend"))
        .build();
    header.pack_start(&add_button);

    let group = adw::PreferencesGroup::builder()
        .title(i18n("Backends"))
        .description(i18n(
            "Each connection or group can take its passwords from any of these. Those that do not choose one use the default backend.",
        ))
        .build();
    let page = adw::PreferencesPage::new();
    page.add(&group);

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&page));
    dialog.set_child(Some(&toolbar));

    // The rows are rebuilt after every change; the slot lets each row's
    // buttons call the rebuild that created them.
    let rows: Rc<RefCell<Vec<adw::ActionRow>>> = Rc::default();
    let refresh: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::default();
    let refresh_fn: Rc<dyn Fn()> = {
        let group = group.clone();
        let rows = rows.clone();
        let state = state.clone();
        let dialog = dialog.clone();
        let refresh = refresh.clone();
        Rc::new(move || {
            for row in rows.borrow_mut().drain(..) {
                group.remove(&row);
            }
            let secrets = state.borrow().settings().secrets.clone();
            let again = refresh.borrow().clone();

            let default_row = adw::ActionRow::builder()
                .title(glib_escape(&default_backend_label(&secrets)))
                .subtitle(i18n_f("Default · {}", &[&type_label(&secrets)]))
                .build();
            default_row.add_suffix(&edit_button(
                &dialog,
                &state,
                EditTarget::Default,
                again.clone(),
            ));
            group.add(&default_row);
            rows.borrow_mut().push(default_row);

            for profile in &secrets.backend_profiles {
                let row = adw::ActionRow::builder()
                    .title(glib_escape(&profile.name))
                    .subtitle(type_label(&profile.settings))
                    .build();
                row.add_suffix(&edit_button(
                    &dialog,
                    &state,
                    EditTarget::Profile(profile.id),
                    again.clone(),
                ));
                row.add_suffix(&remove_button(
                    &dialog,
                    &state,
                    profile.id,
                    profile.name.clone(),
                    again.clone(),
                ));
                group.add(&row);
                rows.borrow_mut().push(row);
            }
        })
    };
    *refresh.borrow_mut() = Some(refresh_fn.clone());
    refresh_fn();

    {
        let dialog = dialog.clone();
        let state = state.clone();
        let refresh = refresh_fn.clone();
        add_button.connect_clicked(move |_| {
            let data_root = state.borrow().config_dir();
            let profile = SecretBackendProfile::new(
                i18n("New Backend"),
                SecretBackendType::Bitwarden,
                &data_root,
            );
            show_editor(
                &dialog,
                &state,
                EditTarget::New(Box::new(profile)),
                Some(refresh.clone()),
            );
        });
    }

    dialog.present(Some(parent));
}

/// Markup-safe row text: `ActionRow` titles are Pango markup.
fn glib_escape(text: &str) -> String {
    gtk4::glib::markup_escape_text(text).to_string()
}

fn edit_button(
    parent: &adw::Dialog,
    state: &SharedAppState,
    target: EditTarget,
    refresh: Option<Rc<dyn Fn()>>,
) -> gtk4::Button {
    let button = gtk4::Button::builder()
        .icon_name("document-edit-symbolic")
        .tooltip_text(i18n("Edit Backend"))
        .valign(gtk4::Align::Center)
        .css_classes(["flat"])
        .build();
    let parent = parent.clone();
    let state = state.clone();
    button.connect_clicked(move |_| {
        show_editor(&parent, &state, target.clone(), refresh.clone());
    });
    button
}

fn remove_button(
    parent: &adw::Dialog,
    state: &SharedAppState,
    id: Uuid,
    name: String,
    refresh: Option<Rc<dyn Fn()>>,
) -> gtk4::Button {
    let button = gtk4::Button::builder()
        .icon_name("user-trash-symbolic")
        .tooltip_text(i18n("Remove Backend"))
        .valign(gtk4::Align::Center)
        .css_classes(["flat"])
        .build();
    let parent = parent.clone();
    let state = state.clone();
    button.connect_clicked(move |_| {
        let users = {
            let s = state.borrow();
            s.list_connections()
                .iter()
                .filter(|c| c.secret_backend == Some(id))
                .count()
                + s.list_groups()
                    .iter()
                    .filter(|g| g.secret_backend == Some(id))
                    .count()
        };
        let body = if users == 0 {
            i18n("Its settings and the passwords it keeps in the system keyring for RustConn are removed. Passwords stored in the backend itself are not touched.")
        } else {
            i18n_f(
                "{} connections or groups use it; they will use the default backend instead. Passwords stored in the backend itself are not touched.",
                &[&users.to_string()],
            )
        };
        let state = state.clone();
        let refresh = refresh.clone();
        let parent_for_error = parent.clone();
        crate::alert::show_confirm(
            &parent,
            &i18n_f("Remove “{}”?", &[&name]),
            &body,
            &i18n("Remove"),
            true,
            move |confirmed| {
                if !confirmed {
                    return;
                }
                let mut settings = state.borrow().settings().clone();
                settings.secrets.backend_profiles.retain(|p| p.id != id);
                apply(&parent_for_error, &state, settings);
                if let Some(refresh) = &refresh {
                    refresh();
                }
            },
        );
    });
    button
}

/// Opens the editor for one backend: its name above the full Secrets page.
fn show_editor(
    parent: &adw::Dialog,
    state: &SharedAppState,
    target: EditTarget,
    refresh: Option<Rc<dyn Fn()>>,
) {
    let current = state.borrow().settings().clone();
    let (name, secrets) = match &target {
        EditTarget::Default => (
            default_backend_label(&current.secrets),
            current.secrets.clone(),
        ),
        EditTarget::Profile(id) => {
            let Some(profile) = current
                .secrets
                .backend_profiles
                .iter()
                .find(|p| p.id == *id)
            else {
                return;
            };
            (profile.name.clone(), profile.settings.clone())
        }
        EditTarget::New(profile) => (profile.name.clone(), profile.settings.clone()),
    };
    let is_profile = !matches!(target, EditTarget::Default);

    // `collect_secret_settings` reads the fields the page does not show from
    // this base: the default backend's own, or the profile's.
    let base = Rc::new(RefCell::new(AppSettings {
        secrets: secrets.clone(),
        ..current
    }));

    let dialog = adw::Dialog::builder()
        .title(if matches!(target, EditTarget::New(_)) {
            i18n("New Backend")
        } else {
            i18n("Edit Backend")
        })
        .content_width(640)
        .content_height(720)
        .build();

    let header = adw::HeaderBar::builder()
        .show_start_title_buttons(false)
        .show_end_title_buttons(false)
        .build();
    let cancel = gtk4::Button::with_label(&i18n("Cancel"));
    let save = gtk4::Button::builder()
        .label(i18n("Save"))
        .css_classes(["suggested-action"])
        .build();
    header.pack_start(&cancel);
    header.pack_end(&save);

    let name_row = adw::EntryRow::builder().title(i18n("Name")).build();
    name_row.set_text(&name);
    let server_row = adw::EntryRow::builder()
        .title(i18n("Bitwarden Server (optional)"))
        .tooltip_text(i18n(
            "Leave empty for bitwarden.com. For Vaultwarden, a self-hosted or an EU server enter its address, e.g. https://vault.bitwarden.eu.",
        ))
        .build();
    server_row.set_text(secrets.bitwarden_server_url.as_deref().unwrap_or_default());
    let login_row = adw::ActionRow::builder()
        .title(i18n("Sign In Command"))
        .subtitle(i18n("Run once in a terminal to sign this account in"))
        .build();
    let command_label = gtk4::Label::builder()
        .xalign(0.0)
        .wrap(true)
        .wrap_mode(gtk4::pango::WrapMode::WordChar)
        .selectable(true)
        .css_classes(["monospace", "dim-label", "caption"])
        .margin_bottom(10)
        .margin_start(12)
        .margin_end(12)
        .build();
    let copy = gtk4::Button::builder()
        .icon_name("edit-copy-symbolic")
        .tooltip_text(i18n("Copy"))
        .valign(gtk4::Align::Center)
        .css_classes(["flat"])
        .build();
    login_row.add_suffix(&copy);
    let data_dir = secrets.bitwarden_data_dir.clone();
    let refresh_command = {
        let command_label = command_label.clone();
        let data_dir = data_dir.clone();
        move |server: &str| {
            if let Some(dir) = data_dir.as_ref() {
                command_label.set_text(&sign_in_command(dir, server));
            }
        }
    };
    refresh_command(&server_row.text());
    {
        let command_label = command_label.clone();
        copy.connect_clicked(move |button| {
            button.clipboard().set_text(&command_label.text());
        });
    }
    let command_row = gtk4::ListBoxRow::builder()
        .activatable(false)
        .child(&command_label)
        .build();

    // Where RustConn creates its entries in a Bitwarden account: the
    // personal vault, or an organization collection the team shares.
    let save_in = Rc::new(RefCell::new(SaveIn::of(&secrets)));
    let save_in_row = adw::ActionRow::builder()
        .title(i18n("Save In"))
        .subtitle(glib_escape(&save_in.borrow().label()))
        .build();
    let save_in_choose = gtk4::Button::builder()
        .label(i18n("Choose…"))
        .valign(gtk4::Align::Center)
        .build();
    save_in_row.add_suffix(&save_in_choose);

    let profile_group = adw::PreferencesGroup::new();
    profile_group.add(&name_row);
    profile_group.add(&server_row);
    profile_group.add(&login_row);
    profile_group.add(&command_row);
    profile_group.add(&save_in_row);

    let widgets = create_secrets_page();
    load_secret_settings(&widgets, &secrets);
    let keyring_target = widgets.keyring_target.clone();
    server_row.connect_changed(move |row| {
        refresh_command(&row.text());
        // The Unlock button signs in against what is typed here, saved or not.
        keyring_target.borrow_mut().bw_server = non_empty(&row.text());
    });
    // Moving passwords between backends is the default backend's tool.
    widgets.transfer_button.set_visible(!is_profile);

    // The Bitwarden rows only for a Bitwarden profile: the default account
    // keeps the server and login `bw` already has.
    let sync_bitwarden_rows = {
        let server_row = server_row.clone();
        let login_row = login_row.clone();
        let command_row = command_row.clone();
        let save_in_row = save_in_row.clone();
        move |dropdown: &adw::ComboRow| {
            let bitwarden = dropdown.selected() == backend_to_index(SecretBackendType::Bitwarden);
            server_row.set_visible(is_profile && bitwarden);
            login_row.set_visible(is_profile && bitwarden);
            command_row.set_visible(is_profile && bitwarden);
            // The default account can share into an organization too.
            save_in_row.set_visible(bitwarden);
        }
    };
    sync_bitwarden_rows(&widgets.secret_backend_dropdown);
    widgets
        .secret_backend_dropdown
        .connect_selected_notify(sync_bitwarden_rows);

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    // The name scrolls with the rest of the page where libadwaita can put a
    // group first; older releases keep it pinned above the page.
    #[cfg(feature = "adw-1-8")]
    widgets.page.insert(&profile_group, 0);
    #[cfg(not(feature = "adw-1-8"))]
    {
        let clamp = adw::Clamp::builder()
            .maximum_size(600)
            .margin_top(12)
            .margin_bottom(6)
            .margin_start(12)
            .margin_end(12)
            .child(&profile_group)
            .build();
        toolbar.add_top_bar(&clamp);
    }
    toolbar.set_content(Some(&widgets.page));
    dialog.set_child(Some(&toolbar));

    {
        let dialog = dialog.clone();
        cancel.connect_clicked(move |_| {
            dialog.close();
        });
    }

    {
        let save_in = save_in.clone();
        let save_in_row = save_in_row.clone();
        let base = base.clone();
        let dialog = dialog.clone();
        save_in_choose.connect_clicked(move |_| {
            // The account as saved, with this page's session: the listing
            // needs it signed in and unlocked (the Unlock button above).
            let secrets = base.borrow().secrets.clone();
            let save_in = save_in.clone();
            let save_in_row = save_in_row.clone();
            present_save_in_chooser(&dialog, secrets, move |chosen| {
                save_in_row.set_subtitle(&glib_escape(&chosen.label()));
                *save_in.borrow_mut() = chosen;
            });
        });
    }

    let widgets = Rc::new(widgets);
    {
        let dialog = dialog.clone();
        let state = state.clone();
        save.connect_clicked(move |_| {
            let name = name_row.text().trim().to_string();
            if name.is_empty() {
                crate::alert::show_validation_error(&dialog, &i18n("Enter a name for the backend"));
                return;
            }
            let mut collected = collect_secret_settings(&widgets, &base);
            save_in.borrow().apply(&mut collected);
            let mut settings = state.borrow().settings().clone();
            match &target {
                EditTarget::Default => {
                    // Profiles are edited here, not on the default's page: keep
                    // the current list rather than the one the page started with.
                    collected
                        .backend_profiles
                        .clone_from(&settings.secrets.backend_profiles);
                    collected.default_profile_name = (name != i18n("Default")).then_some(name);
                    settings.secrets = collected;
                }
                EditTarget::Profile(id) => {
                    collected.bitwarden_server_url = non_empty(&server_row.text());
                    let Some(profile) = settings
                        .secrets
                        .backend_profiles
                        .iter_mut()
                        .find(|p| p.id == *id)
                    else {
                        dialog.close();
                        return;
                    };
                    profile.name = name;
                    profile.settings = collected;
                }
                EditTarget::New(profile) => {
                    collected.bitwarden_server_url = non_empty(&server_row.text());
                    let mut profile = (**profile).clone();
                    profile.name = name;
                    profile.settings = collected;
                    settings.secrets.backend_profiles.push(profile);
                }
            }
            let server = matches!(target, EditTarget::Profile(_) | EditTarget::New(_))
                .then(|| non_empty(&server_row.text()))
                .flatten()
                .filter(|_| {
                    widgets.secret_backend_dropdown.selected()
                        == backend_to_index(SecretBackendType::Bitwarden)
                });
            apply(&dialog, &state, settings);
            if let (Some(server), Some(dir)) = (server, data_dir.clone()) {
                point_account_at_server(dir, server);
            }
            if let Some(refresh) = &refresh {
                refresh();
            }
            dialog.close();
        });
    }

    dialog.present(Some(parent));
}

/// The shell command that signs a profile's Bitwarden account in, pointing it
/// at `server` first when one is set. It runs in a subshell so the data
/// directory does not stay set in the user's terminal.
fn sign_in_command(dir: &std::path::Path, server: &str) -> String {
    let dir = shell_quote(&dir.display().to_string());
    let server = server.trim();
    if server.is_empty() {
        format!("BITWARDENCLI_APPDATA_DIR={dir} bw login")
    } else {
        format!(
            "(export BITWARDENCLI_APPDATA_DIR={dir}; bw config server {} && bw login)",
            shell_quote(server)
        )
    }
}

/// `text` in single quotes, safe to paste into a POSIX shell.
fn shell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// Points the profile's `bw` account at its server, so the app and the sign-in
/// command agree. `bw` refuses while an account of another server is signed
/// in there; that is only logged, since the command shown says what to run.
fn point_account_at_server(dir: std::path::PathBuf, server: String) {
    gtk4::glib::spawn_future_local(async move {
        let result = gtk4::gio::spawn_blocking(move || {
            crate::async_utils::with_runtime(|rt| {
                rt.block_on(rustconn_core::secret::configure_server_in(
                    Some(&dir),
                    &server,
                ))
            })
        })
        .await;
        match result {
            Ok(Ok(Ok(()))) => {}
            Ok(Ok(Err(e))) => tracing::warn!(error = %e, "Could not set the Bitwarden server"),
            Ok(Err(e)) => tracing::warn!(error = %e, "No runtime to set the Bitwarden server"),
            Err(_) => tracing::warn!("Setting the Bitwarden server panicked"),
        }
    });
}

/// Where a Bitwarden backend creates RustConn's entries.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct SaveIn {
    /// Organization and collection ids, with "Organization / Collection";
    /// `None` is the personal vault.
    collection: Option<(String, String, String)>,
}

impl SaveIn {
    fn of(secrets: &SecretSettings) -> Self {
        let collection = match (
            secrets.bitwarden_organization_id.clone(),
            secrets.bitwarden_collection_id.clone(),
        ) {
            (Some(org), Some(collection)) => Some((
                org,
                collection,
                secrets
                    .bitwarden_save_location
                    .clone()
                    .unwrap_or_else(|| i18n("Organization collection")),
            )),
            _ => None,
        };
        Self { collection }
    }

    fn from_location(location: &rustconn_core::secret::SaveLocation) -> Self {
        let collection = match (
            &location.organization,
            &location.collection,
            location.label(),
        ) {
            (Some((org, _)), Some((collection, _)), Some(label)) => {
                Some((org.clone(), collection.clone(), label))
            }
            _ => None,
        };
        Self { collection }
    }

    fn label(&self) -> String {
        self.collection
            .as_ref()
            .map_or_else(|| i18n("Personal vault"), |(_, _, label)| label.clone())
    }

    fn apply(&self, secrets: &mut SecretSettings) {
        let (org, collection, label) = self
            .collection
            .clone()
            .map_or((None, None, None), |(o, c, l)| (Some(o), Some(c), Some(l)));
        secrets.bitwarden_organization_id = org;
        secrets.bitwarden_collection_id = collection;
        secrets.bitwarden_save_location = label;
    }
}

/// Lists the personal vault and the account's organization collections;
/// `on_pick` gets the one the user activates.
fn present_save_in_chooser(
    parent: &impl IsA<gtk4::Widget>,
    secrets: SecretSettings,
    on_pick: impl Fn(SaveIn) + 'static,
) {
    let dialog = adw::Dialog::builder()
        .title(i18n("Save In"))
        .content_width(460)
        .content_height(480)
        .build();
    let list = gtk4::ListBox::builder()
        .selection_mode(gtk4::SelectionMode::None)
        .css_classes(["boxed-list"])
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .valign(gtk4::Align::Start)
        .build();
    let status = adw::StatusPage::builder()
        .icon_name("dialog-password-symbolic")
        .title(i18n("Reading the vault…"))
        .child(&crate::spinner::sized(32, 32))
        .build();
    let stack = gtk4::Stack::new();
    stack.add_named(&status, Some("status"));
    stack.add_named(
        &gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .vexpand(true)
            .child(&list)
            .build(),
        Some("list"),
    );
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());
    toolbar.set_content(Some(&stack));
    dialog.set_child(Some(&toolbar));

    let choices: Rc<RefCell<Vec<SaveIn>>> = Rc::default();
    {
        let choices = choices.clone();
        let dialog = dialog.clone();
        list.connect_row_activated(move |_, row| {
            let index = usize::try_from(row.index()).unwrap_or(usize::MAX);
            let picked = choices.borrow().get(index).cloned();
            if let Some(choice) = picked {
                on_pick(choice);
                dialog.close();
            }
        });
    }

    gtk4::glib::spawn_future_local(async move {
        let result =
            gtk4::gio::spawn_blocking(move || crate::vault_ops::list_save_locations(&secrets))
                .await
                .unwrap_or_else(|_| Err("the vault reader stopped unexpectedly".to_owned()));
        match result {
            Ok(locations) => {
                let mut all = vec![SaveIn::default()];
                all.extend(locations.iter().map(SaveIn::from_location));
                for choice in &all {
                    let row = adw::ActionRow::builder()
                        .title(glib_escape(&choice.label()))
                        .activatable(true)
                        .build();
                    if choice.collection.is_none() {
                        row.set_subtitle(&i18n("Only you see the entries"));
                    }
                    list.append(&row);
                }
                *choices.borrow_mut() = all;
                stack.set_visible_child_name("list");
            }
            Err(e) => {
                tracing::warn!(error = %e, "Could not list the Bitwarden collections");
                status.set_child(None::<&gtk4::Widget>);
                status.set_icon_name(Some("dialog-warning-symbolic"));
                status.set_title(&i18n("Could Not Read the Vault"));
                status.set_description(Some(&i18n(
                    "Sign the account in and unlock it on this page, then try again.",
                )));
            }
        }
    });

    dialog.present(Some(parent));
}

fn non_empty(text: &str) -> Option<String> {
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

/// Saves `settings` as the Settings dialog does: through the state, then the
/// deferred keyring writes, then a fresh check of the backend.
fn apply(parent: &impl IsA<gtk4::Widget>, state: &SharedAppState, settings: AppSettings) {
    let previous = state.borrow().settings().secrets.clone();
    // Before `update_settings`: it turns secrets the keyring keeps into
    // runtime-only fields, and the keyring writes below need them.
    let current = settings.secrets.clone();
    if let Err(e) = state.borrow_mut().update_settings(settings) {
        crate::alert::show_error(parent, &i18n("Could Not Save Settings"), &e);
        return;
    }
    let failures = state.borrow_mut().take_persistence_failures();
    if !failures.is_empty() {
        tracing::warn!(backends = ?failures, "Could not write the local encrypted copy of a secret");
    }
    let parent = parent.clone().upcast::<gtk4::Widget>();
    gtk4::glib::spawn_future_local(async move {
        let outcome = gtk4::gio::spawn_blocking(move || {
            crate::dialogs::settings::save_pending_keyring_credentials(&previous, &current)
        })
        .await
        .unwrap_or_default();
        if outcome.write_failures > 0 {
            crate::alert::show_error(
                &parent,
                &i18n("Credentials Not Saved to Keyring"),
                &i18n(
                    "The system keyring did not accept the credentials, so they are kept for this session only and will be gone after a restart. Check that your keyring service is running and unlocked, then save the settings again.",
                ),
            );
        }
        if let Some(root) = parent.root() {
            let _ = root.activate_action("win.recheck-secret-backend", None);
        }
    });
}

/// The "Password Backend" row of the connection and group dialogs.
///
/// Its first choice is "no choice": the enclosing group's backend, else the
/// default. The others are the profiles. Hidden while there are none, since
/// there is then nothing to choose.
#[derive(Clone)]
pub struct BackendPicker {
    pub row: adw::ComboRow,
    ids: Rc<RefCell<Vec<Option<Uuid>>>>,
    /// The choice to select once the row is filled, when a dialog is
    /// populated first.
    wanted: Rc<std::cell::Cell<Option<Uuid>>>,
}

impl BackendPicker {
    #[must_use]
    pub fn new() -> Self {
        let row = adw::ComboRow::builder()
            .title(i18n("Password Backend"))
            .subtitle(i18n("Where the password is read from and saved to"))
            .visible(false)
            .build();
        Self {
            row,
            ids: Rc::default(),
            wanted: Rc::default(),
        }
    }

    /// Lists the default backend and the profiles of `secrets`.
    pub fn fill(&self, secrets: &SecretSettings) {
        let mut labels = vec![i18n_f("Inherited ({})", &[&default_backend_label(secrets)])];
        let mut ids = vec![None];
        for profile in &secrets.backend_profiles {
            labels.push(format!(
                "{} — {}",
                profile.name,
                type_label(&profile.settings)
            ));
            ids.push(Some(profile.id));
        }
        let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
        self.row.set_model(Some(&gtk4::StringList::new(&refs)));
        *self.ids.borrow_mut() = ids;
        self.select(self.wanted.get());
    }

    /// Whether there is anything to choose.
    #[must_use]
    pub fn has_profiles(&self) -> bool {
        self.ids.borrow().len() > 1
    }

    /// Selects the profile `id` (`None`: inherited). A profile that no longer
    /// exists selects "inherited", which is what the resolver falls back to.
    pub fn select(&self, id: Option<Uuid>) {
        self.wanted.set(id);
        let index = self
            .ids
            .borrow()
            .iter()
            .position(|candidate| *candidate == id)
            .unwrap_or(0);
        self.row.set_selected(u32::try_from(index).unwrap_or(0));
    }

    /// The chosen profile; `None` when inherited.
    #[must_use]
    pub fn selected(&self) -> Option<Uuid> {
        let index = self.row.selected() as usize;
        self.ids.borrow().get(index).copied().flatten()
    }
}

impl Default for BackendPicker {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::sign_in_command;
    use std::path::Path;

    #[test]
    fn the_sign_in_command_names_the_account_directory() {
        assert_eq!(
            sign_in_command(
                Path::new("/Users/me/Library/Application Support/rustconn/bitwarden/x"),
                ""
            ),
            "BITWARDENCLI_APPDATA_DIR='/Users/me/Library/Application Support/rustconn/bitwarden/x' bw login"
        );
    }

    #[test]
    fn the_sign_in_command_sets_the_server_first() {
        assert_eq!(
            sign_in_command(Path::new("/d"), " https://vw.example.org "),
            "(export BITWARDENCLI_APPDATA_DIR='/d'; bw config server 'https://vw.example.org' && bw login)"
        );
        assert_eq!(
            sign_in_command(Path::new("/it's"), ""),
            r"BITWARDENCLI_APPDATA_DIR='/it'\''s' bw login"
        );
    }
}
