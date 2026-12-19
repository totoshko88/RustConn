//! Credential backends: the default backend plus any number of named profiles.
//!
//! A profile is a complete second configuration of the Secrets page — its own
//! backend type, account, options and stored secrets — so a user can keep, say,
//! a home and a work Bitwarden account side by side, or a KeePass database next
//! to the system keyring. A connection or group picks one in its dialog; without
//! a choice it uses the default backend.
//!
//! The list sits on Settings → Secrets, under the default backend's own
//! options. The editor reuses the Secrets page itself, so a profile offers
//! every option the default backend does, through the same code.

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
use crate::i18n::{i18n, i18n_f, ni18n_f};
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
    Profile(Uuid),
    New(Box<SecretBackendProfile>),
}

/// Fills `group`, on Settings → Secrets, with the named backend profiles:
/// a row to name the default backend, then one row per profile to edit or
/// remove it, and a button to add one.
///
/// Profile changes are saved at once, like the Secrets page's own keyring
/// writes. `page_settings` is the Settings dialog's copy of the settings,
/// which it saves when it closes: it is kept in step here, so closing the
/// dialog never brings back a removed profile or drops a new one.
pub fn fill_profiles_group(
    group: &adw::PreferencesGroup,
    state: &SharedAppState,
    page_settings: &Rc<RefCell<AppSettings>>,
) {
    let add_button = icon_button("list-add-symbolic", &i18n("Add Backend"));
    group.set_header_suffix(Some(&add_button));

    let name_row = adw::EntryRow::builder()
        .title(i18n("Name of the Default Backend"))
        .build();
    name_row.set_text(
        page_settings
            .borrow()
            .secrets
            .default_profile_name
            .as_deref()
            .unwrap_or_default(),
    );
    {
        let page_settings = page_settings.clone();
        name_row.connect_changed(move |row| {
            page_settings.borrow_mut().secrets.default_profile_name = non_empty(&row.text());
        });
    }
    group.add(&name_row);

    // The rows are rebuilt after every change; the slot lets each row's
    // buttons call the rebuild that created them.
    let rows: Rc<RefCell<Vec<adw::ActionRow>>> = Rc::default();
    let refresh: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::default();
    let parent = group.clone().upcast::<gtk4::Widget>();
    let refresh_fn: Rc<dyn Fn()> = {
        let group = group.clone();
        let rows = rows.clone();
        let state = state.clone();
        let parent = parent.clone();
        let refresh = refresh.clone();
        let page_settings = page_settings.clone();
        Rc::new(move || {
            for row in rows.borrow_mut().drain(..) {
                group.remove(&row);
            }
            let secrets = state.borrow().settings().secrets.clone();
            page_settings
                .borrow_mut()
                .secrets
                .backend_profiles
                .clone_from(&secrets.backend_profiles);
            let again = refresh.borrow().clone();
            for profile in &secrets.backend_profiles {
                let row = adw::ActionRow::builder()
                    .title(glib_escape(&profile.name))
                    .subtitle(type_label(&profile.settings))
                    .build();
                row.add_suffix(&edit_button(
                    &parent,
                    &state,
                    EditTarget::Profile(profile.id),
                    again.clone(),
                ));
                row.add_suffix(&remove_button(&parent, &state, profile, again.clone()));
                group.add(&row);
                rows.borrow_mut().push(row);
            }
        })
    };
    *refresh.borrow_mut() = Some(refresh_fn.clone());
    refresh_fn();

    {
        let state = state.clone();
        let refresh = refresh_fn;
        add_button.connect_clicked(move |_| {
            let data_root = state.borrow().config_dir();
            let profile = SecretBackendProfile::new(
                i18n("New Backend"),
                SecretBackendType::Bitwarden,
                &data_root,
            );
            show_editor(
                &parent,
                &state,
                EditTarget::New(Box::new(profile)),
                Some(refresh.clone()),
            );
        });
    }
}

/// A flat icon-only button, with `label` as its tooltip and as the name a
/// screen reader announces.
fn icon_button(icon: &str, label: &str) -> gtk4::Button {
    let button = gtk4::Button::builder()
        .icon_name(icon)
        .tooltip_text(label)
        .valign(gtk4::Align::Center)
        .css_classes(["flat"])
        .build();
    button.update_property(&[gtk4::accessible::Property::Label(label)]);
    button
}

/// Markup-safe row text: `ActionRow` titles are Pango markup.
fn glib_escape(text: &str) -> String {
    gtk4::glib::markup_escape_text(text).to_string()
}

fn edit_button(
    parent: &gtk4::Widget,
    state: &SharedAppState,
    target: EditTarget,
    refresh: Option<Rc<dyn Fn()>>,
) -> gtk4::Button {
    let button = icon_button("document-edit-symbolic", &i18n("Edit Backend"));
    let parent = parent.clone();
    let state = state.clone();
    button.connect_clicked(move |_| {
        show_editor(&parent, &state, target.clone(), refresh.clone());
    });
    button
}

fn remove_button(
    parent: &gtk4::Widget,
    state: &SharedAppState,
    profile: &SecretBackendProfile,
    refresh: Option<Rc<dyn Fn()>>,
) -> gtk4::Button {
    let button = icon_button("user-trash-symbolic", &i18n("Remove Backend"));
    let parent = parent.clone();
    let state = state.clone();
    let id = profile.id;
    let name = profile.name.clone();
    // A Bitwarden profile's account: signed out and its directory (login and
    // encrypted vault copy) removed with the profile.
    let bitwarden = profile.settings.preferred_backend == SecretBackendType::Bitwarden;
    button.connect_clicked(move |_| {
        let users = profile_users(&state, id);
        let mut body = if users.is_empty() {
            i18n("Its settings and the passwords it keeps in the system keyring for RustConn are removed. Passwords stored in the backend itself are not touched.")
        } else {
            let count = u32::try_from(users.len()).unwrap_or(u32::MAX);
            ni18n_f(
                "Used by {}. It will read its password from the default backend and save none until another backend is chosen for it. Passwords stored in the backend itself are not touched.",
                "Used by {}. They will read their passwords from the default backend and save none until another backend is chosen for them. Passwords stored in the backend itself are not touched.",
                count,
                &[&name_list(&users)],
            )
        };
        if bitwarden {
            body.push_str("\n\n");
            body.push_str(&i18n(
                "Its Bitwarden account is signed out on this computer and its local copy of the vault is deleted.",
            ));
        }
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
                if !apply(&parent_for_error, &state, settings) {
                    return;
                }
                if bitwarden {
                    forget_bitwarden_account(state.borrow().config_dir(), id);
                }
                if let Some(refresh) = &refresh {
                    refresh();
                }
            },
        );
    });
    button
}

/// The names of the connections and groups that choose profile `id`, groups
/// first, each in quotes.
fn profile_users(state: &SharedAppState, id: Uuid) -> Vec<String> {
    let s = state.borrow();
    let mut groups: Vec<String> = s
        .list_groups()
        .iter()
        .filter(|g| g.secret_backend == Some(id))
        .map(|g| i18n_f("group “{}”", &[&g.name]))
        .collect();
    let mut connections: Vec<String> = s
        .list_connections()
        .iter()
        .filter(|c| c.secret_backend == Some(id))
        .map(|c| format!("“{}”", c.name))
        .collect();
    groups.sort();
    connections.sort();
    groups.extend(connections);
    groups
}

/// `names` as one line: the first five, then how many more.
fn name_list(names: &[String]) -> String {
    const SHOWN: usize = 5;
    if names.len() <= SHOWN {
        return names.join(", ");
    }
    let more = u32::try_from(names.len() - SHOWN).unwrap_or(u32::MAX);
    ni18n_f(
        "{} and {} other",
        "{} and {} others",
        more,
        &[&names[..SHOWN].join(", "), &more.to_string()],
    )
}

/// Signs the Bitwarden account of profile `id` out and deletes its data
/// directory, on a worker thread.
///
/// The directory is worked out from `data_root` and the id, not read from the
/// settings, and `remove_profile_data_dir` checks it on disk before deleting:
/// only ever `<data_root>/bitwarden/<id>`, never `bw`'s default one or any
/// other directory a damaged config file might name.
fn forget_bitwarden_account(data_root: std::path::PathBuf, id: Uuid) {
    gtk4::glib::spawn_future_local(async move {
        let result = gtk4::gio::spawn_blocking(move || {
            let dir = SecretBackendProfile::data_dir(&data_root, id);
            crate::async_utils::with_runtime(|rt| {
                rt.block_on(async {
                    if let Err(e) = rustconn_core::secret::logout_in(Some(&dir)).await {
                        tracing::debug!(error = %e, "Bitwarden profile: sign-out before removal");
                    }
                });
            })?;
            rustconn_core::secret::clear_session_key_in(Some(&dir));
            rustconn_core::config::remove_profile_data_dir(&data_root, id)
                .map_err(|e| format!("{}: {e}", dir.display()))
        })
        .await;
        match result {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                tracing::warn!(error = %e, "Could not remove a Bitwarden profile's data directory");
            }
            Err(_) => tracing::warn!("Bitwarden profile removal task panicked"),
        }
    });
}

/// Opens the editor for one backend: its name above the full Secrets page.
fn show_editor(
    parent: &gtk4::Widget,
    state: &SharedAppState,
    target: EditTarget,
    refresh: Option<Rc<dyn Fn()>>,
) {
    let current = state.borrow().settings().clone();
    let (name, secrets) = match &target {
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
    let copy = icon_button("edit-copy-symbolic", &i18n("Copy"));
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

    let profile_group = adw::PreferencesGroup::new();
    profile_group.add(&name_row);
    profile_group.add(&server_row);
    profile_group.add(&login_row);
    profile_group.add(&command_row);

    let widgets = create_secrets_page();
    load_secret_settings(&widgets, &secrets);
    let keyring_target = widgets.keyring_target.clone();
    server_row.connect_changed(move |row| {
        refresh_command(&row.text());
        // The Unlock button signs in against what is typed here, saved or not.
        keyring_target.borrow_mut().bw_server = non_empty(&row.text());
    });
    // Moving passwords between backends is the default backend's tool, and
    // the profile list belongs to the default backend's page only.
    if let Some(row) = widgets
        .transfer_button
        .ancestor(adw::ActionRow::static_type())
    {
        row.set_visible(false);
    }
    widgets.profiles_group.set_visible(false);

    // The Bitwarden rows only for a Bitwarden profile.
    let sync_bitwarden_rows = {
        let server_row = server_row.clone();
        let login_row = login_row.clone();
        let command_row = command_row.clone();
        move |dropdown: &adw::ComboRow| {
            let bitwarden = dropdown.selected() == backend_to_index(SecretBackendType::Bitwarden);
            server_row.set_visible(bitwarden);
            login_row.set_visible(bitwarden);
            command_row.set_visible(bitwarden);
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
            let mut settings = state.borrow().settings().clone();
            // A profile is one backend: it never holds profiles of its own.
            collected.backend_profiles.clear();
            collected.default_profile_name = None;
            match &target {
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
            let server = non_empty(&server_row.text()).filter(|_| {
                widgets.secret_backend_dropdown.selected()
                    == backend_to_index(SecretBackendType::Bitwarden)
            });
            if !apply(&dialog, &state, settings) {
                return;
            }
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

fn non_empty(text: &str) -> Option<String> {
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

/// Saves `settings` as the Settings dialog does: through the state, then the
/// deferred keyring writes, then a fresh check of the backend.
/// Saves `settings` and writes the keyring entries that changed.
///
/// Returns `false`, after telling the user, when the settings could not be
/// saved; nothing else is done then.
fn apply(parent: &impl IsA<gtk4::Widget>, state: &SharedAppState, settings: AppSettings) -> bool {
    let previous = state.borrow().settings().secrets.clone();
    // Before `update_settings`: it turns secrets the keyring keeps into
    // runtime-only fields, and the keyring writes below need them.
    let current = settings.secrets.clone();
    if let Err(e) = state.borrow_mut().update_settings(settings) {
        crate::alert::show_error(parent, &i18n("Could Not Save Settings"), &e);
        return false;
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
    true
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
