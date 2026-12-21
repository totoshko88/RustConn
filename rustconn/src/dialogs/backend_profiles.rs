//! Credential backends: the default backend plus any number of named profiles.
//!
//! A profile is a complete second configuration of the Secrets page, its own
//! backend type, account, options and stored secrets, so a user can keep, say,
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

/// Where a backend keeps its passwords, when its settings name a place a
/// user can tell apart: a KeePass database file, a Bitwarden server.
fn storage_detail(settings: &SecretSettings) -> Option<String> {
    match settings.preferred_backend {
        SecretBackendType::KeePassXc | SecretBackendType::KdbxFile => settings
            .kdbx_path
            .as_ref()
            .and_then(|path| path.file_name())
            .map(|name| name.to_string_lossy().into_owned()),
        SecretBackendType::Bitwarden => settings
            .bitwarden_server_url
            .as_deref()
            .map(str::trim)
            .filter(|url| !url.is_empty())
            .map(|url| i18n_f("Server: {}", &[url])),
        _ => None,
    }
}

/// Which backend an editor changes.
#[derive(Clone)]
enum EditTarget {
    Profile(Uuid),
    New(Box<SecretBackendProfile>),
}

/// Fills `group`, on Settings → Secrets, with a "Backends…" row.
///
/// The row opens the list of backends. Settings looks as it always did until a backend
/// other than the default exists (one is made from a connection's or a
/// group's dialog): the group stays hidden until then.
///
/// `page_settings` is the Settings dialog's copy of the settings, which it
/// saves when it closes; see [`fill_list_group`].
pub fn fill_profiles_group(
    group: &adw::PreferencesGroup,
    state: &SharedAppState,
    page_settings: &Rc<RefCell<AppSettings>>,
) {
    let row = adw::ActionRow::builder()
        .title(i18n("Backends…"))
        .activatable(true)
        .build();
    row.add_suffix(&gtk4::Image::from_icon_name("go-next-symbolic"));
    group.add(&row);
    let update: Rc<dyn Fn()> = {
        let group = group.clone();
        let row = row.clone();
        let state = state.clone();
        Rc::new(move || {
            let secrets = state.borrow().settings().secrets.clone();
            let count = u32::try_from(secrets.backend_profiles.len()).unwrap_or(u32::MAX);
            group.set_visible(count > 0);
            row.set_subtitle(&glib_escape(&ni18n_f(
                "The default backend, {}, and {} other",
                "The default backend, {}, and {} others",
                count,
                &[&default_backend_label(&secrets), &count.to_string()],
            )));
        })
    };
    update();
    let state = state.clone();
    let page_settings = page_settings.clone();
    row.connect_activated(move |row| {
        let dialog = adw::Dialog::builder()
            .title(i18n("Backends"))
            .content_width(560)
            .content_height(520)
            .build();
        let list = adw::PreferencesGroup::builder()
            .description(i18n(
                "Each connection or group can take its passwords from one of these instead of the default backend.",
            ))
            .build();
        let page = adw::PreferencesPage::new();
        page.add(&list);
        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&adw::HeaderBar::new());
        toolbar.set_content(Some(&page));
        dialog.set_child(Some(&toolbar));
        fill_list_group(&list, &state, &page_settings, update.clone());
        {
            let update = update.clone();
            dialog.connect_closed(move |_| update());
        }
        dialog.present(Some(row));
    });
}

/// Fills `group` with the backends: a row to name the default backend, then
/// one row per profile to edit or remove it, and a button to add one.
/// `changed` runs after each change.
///
/// Profile changes are saved at once, like the Secrets page's own keyring
/// writes. `page_settings` is the Settings dialog's copy of the settings,
/// which it saves when it closes: it is kept in step here, so closing the
/// dialog never brings back a removed profile or drops a new one.
fn fill_list_group(
    group: &adw::PreferencesGroup,
    state: &SharedAppState,
    page_settings: &Rc<RefCell<AppSettings>>,
    changed: Rc<dyn Fn()>,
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
            changed();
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
            let default_type = state.borrow().settings().secrets.preferred_backend;
            let profile = SecretBackendProfile::new(i18n("New Backend"), default_type, &data_root);
            show_editor(
                &parent,
                &state,
                EditTarget::New(Box::new(profile)),
                Some(refresh.clone()),
                None,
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

/// Markup-safe row text: `ActionRow` titles and subtitles are Pango markup.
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
        show_editor(&parent, &state, target.clone(), refresh.clone(), None);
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
            i18n_f(
                "Used by {}. Saved passwords stay in this backend. Future password operations will use the default backend until you choose another one.",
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
        .filter(|g| !g.secret_backend_off && g.secret_backend == Some(id))
        .map(|g| i18n_f("group “{}”", &[&g.name]))
        .collect();
    let mut connections: Vec<String> = s
        .list_connections()
        .iter()
        .filter(|c| !c.secret_backend_off && c.secret_backend == Some(id))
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

/// Puts `group` first on `page`, where libadwaita can; older releases append
/// it.
fn put_first(page: &adw::PreferencesPage, group: &adw::PreferencesGroup) {
    #[cfg(feature = "adw-1-8")]
    page.insert(group, 0);
    #[cfg(not(feature = "adw-1-8"))]
    page.add(group);
}

/// A navigation page with a header bar and `content`.
fn wizard_page(
    title: &str,
    header: &adw::HeaderBar,
    content: &impl IsA<gtk4::Widget>,
) -> adw::NavigationPage {
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(header);
    toolbar.set_content(Some(content));
    adw::NavigationPage::builder()
        .title(title)
        .child(&toolbar)
        .build()
}

/// The name a new backend of `choice` starts with.
fn suggested_name(choice: u32) -> String {
    backend_choices()
        .get(choice as usize)
        .map_or_else(|| i18n("New Backend"), |c| c.label.clone())
}

/// Opens the editor for one backend.
///
/// An existing backend opens as one page: its name above the Secrets page's
/// backend selector and the group of the chosen type, the same widgets and
/// code as the default backend's. A new backend is made step by step, in the
/// order the questions come up: its type and name, that type's settings, then
/// the sign-in command and the status check, with "Create" on the last page.
fn show_editor(
    parent: &gtk4::Widget,
    state: &SharedAppState,
    target: EditTarget,
    refresh: Option<Rc<dyn Fn()>>,
    on_done: Option<Rc<dyn Fn(Option<Uuid>)>>,
) {
    let current = state.borrow().settings().clone();
    let wizard = matches!(target, EditTarget::New(_));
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
        .title(if wizard {
            i18n("New Backend")
        } else {
            i18n("Edit Backend")
        })
        .content_width(if wizard { 520 } else { 600 })
        .content_height(if wizard { 560 } else { 600 })
        .build();

    let cancel = gtk4::Button::with_label(&i18n("Cancel"));
    let save = gtk4::Button::builder()
        .label(if wizard { i18n("Create") } else { i18n("Save") })
        .css_classes(["suggested-action"])
        .build();

    let name_row = adw::EntryRow::builder().title(i18n("Name")).build();
    name_row.set_text(&name);
    let server_row = adw::EntryRow::builder()
        .title(i18n("Bitwarden Server (optional)"))
        .build();
    server_row.set_text(secrets.bitwarden_server_url.as_deref().unwrap_or_default());
    // The command is the row's subtitle: it wraps at the dialog's width and
    // can be selected, and a long path is never cut off. Not markup, since the
    // command holds `&`.
    let login_row = adw::ActionRow::builder()
        .title(i18n("Sign In Command"))
        .use_markup(false)
        .subtitle_selectable(true)
        .build();
    let copy = icon_button("edit-copy-symbolic", &i18n("Copy"));
    login_row.add_suffix(&copy);
    let data_dir = secrets.bitwarden_data_dir.clone();
    let refresh_command = {
        let login_row = login_row.clone();
        let data_dir = data_dir.clone();
        move |server: &str| {
            if let Some(dir) = data_dir.as_ref() {
                login_row.set_subtitle(&sign_in_command(dir, server));
            }
        }
    };
    refresh_command(&server_row.text());
    {
        let login_row = login_row.clone();
        copy.connect_clicked(move |button| {
            button
                .clipboard()
                .set_text(&login_row.subtitle().unwrap_or_default());
        });
    }

    let widgets = create_secrets_page();
    load_secret_settings(&widgets, &secrets);
    if wizard {
        // A backend made here is the chosen type, so there is nothing to turn
        // on: the Settings switch is hidden and the status page words its hints
        // for a dialog without it.
        widgets.in_wizard.set(true);
        widgets.kdbx_enabled_row.set_visible(false);
        widgets.kdbx_enabled_row.set_active(true);
    }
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
    // Only the default backend is unlocked at startup.
    crate::dialogs::settings::secrets_tab::remove_unlock_at_startup(&widgets.unlock_combo);
    // The encrypted-file fallback is the default backend's: a profile is one
    // backend, so its dialog is its name, its type and that type's group.
    widgets.enable_fallback.set_visible(false);

    // The group that holds the server row: with the name when editing, on its
    // own page when creating.
    let profile_group = adw::PreferencesGroup::new();
    let server_group = if wizard {
        adw::PreferencesGroup::new()
    } else {
        profile_group.clone()
    };

    let no_settings_group = adw::PreferencesGroup::builder()
        .description(i18n(
            "This backend has no settings. Continue to check that it is ready.",
        ))
        .visible(false)
        .build();
    // The Bitwarden rows only for a Bitwarden profile.
    let sync_bitwarden_rows = {
        let server_row = server_row.clone();
        let login_row = login_row.clone();
        let server_group = server_group.clone();
        let status_row = widgets.bitwarden_status_row.clone();
        let no_settings_group = no_settings_group.clone();
        move |dropdown: &adw::ComboRow| {
            let bitwarden = dropdown.selected() == backend_to_index(SecretBackendType::Bitwarden);
            // The system keyring has nothing to set up: say so, instead of
            // leaving the page empty.
            no_settings_group
                .set_visible(dropdown.selected() == backend_to_index(SecretBackendType::LibSecret));
            // Help sits in the group, not in a tooltip: a tooltip is not
            // reachable by keyboard or touch.
            server_group.set_description(bitwarden.then(|| {
                i18n("Leave the server empty for bitwarden.com. For Vaultwarden, a self-hosted or an EU server enter its address, e.g. https://vault.bitwarden.eu.")
            }).as_deref());
            server_row.set_visible(bitwarden);
            login_row.set_visible(bitwarden);
            status_row.set_visible(bitwarden);
        }
    };

    let toolbar = adw::ToolbarView::new();
    if wizard {
        // Page 1: type and name.
        let backends = backend_choices();
        let labels: Vec<&str> = backends.iter().map(|c| c.label.as_str()).collect();
        let type_row = adw::ComboRow::builder()
            .title(i18n("Backend"))
            .model(&gtk4::StringList::new(&labels))
            .build();
        let describe = {
            let descriptions: Vec<String> =
                backends.iter().map(|c| c.description.clone()).collect();
            move |row: &adw::ComboRow| {
                row.set_subtitle(
                    descriptions
                        .get(row.selected() as usize)
                        .map_or("", String::as_str),
                );
            }
        };
        let name_group = adw::PreferencesGroup::builder()
            .description(i18n(
                "Choose where this backend keeps passwords. The next steps ask for its settings.",
            ))
            .build();
        name_group.add(&type_row);
        name_group.add(&name_row);
        let first_choice = widgets.secret_backend_dropdown.selected();
        type_row.set_selected(first_choice);
        describe(&type_row);
        name_row.set_text(&suggested_name(first_choice));
        // The name follows the type until the user writes their own.
        let auto_name = Rc::new(RefCell::new(suggested_name(first_choice)));
        {
            let dropdown = widgets.secret_backend_dropdown.clone();
            let name_row = name_row.clone();
            type_row.connect_selected_notify(move |row| {
                describe(row);
                dropdown.set_selected(row.selected());
                let mut auto = auto_name.borrow_mut();
                if name_row.text().trim().is_empty() || name_row.text() == *auto {
                    *auto = suggested_name(row.selected());
                    name_row.set_text(&auto);
                }
            });
        }
        let page1_content = adw::PreferencesPage::new();
        page1_content.add(&name_group);

        let next1 = gtk4::Button::builder()
            .label(i18n("Next"))
            .css_classes(["suggested-action"])
            .build();
        {
            let next1 = next1.clone();
            name_row.connect_changed(move |row| next1.set_sensitive(!row.text().trim().is_empty()));
        }
        let header1 = adw::HeaderBar::builder()
            .show_start_title_buttons(false)
            .show_end_title_buttons(false)
            .build();
        header1.pack_start(&cancel);
        header1.pack_end(&next1);
        let page1 = wizard_page(&i18n("New Backend"), &header1, &page1_content);

        // Page 2: the settings of the chosen type. The selector moved to
        // page 1, and the status rows go to page 3.
        let server_page_group = server_group.clone();
        server_page_group.add(&server_row);
        put_first(&widgets.page, &server_page_group);
        widgets.page.add(&no_settings_group);
        widgets.backend_group.remove(&widgets.version_row);
        widgets.backend_group.remove(&widgets.availability_row);
        let bitwarden_group = widgets.bitwarden_group.clone();
        bitwarden_group.remove(&widgets.bitwarden_status_row);
        widgets.backend_group.set_visible(false);
        let next2 = gtk4::Button::builder()
            .label(i18n("Next"))
            .css_classes(["suggested-action"])
            .build();
        let header2 = adw::HeaderBar::builder()
            .show_end_title_buttons(false)
            .build();
        header2.pack_end(&next2);
        let page2 = wizard_page(&i18n("Settings"), &header2, &widgets.page);

        // Page 3: sign in, check, create.
        let check_group = adw::PreferencesGroup::builder()
            .title(i18n("Status"))
            .description(i18n("Check that the backend is ready, then create it."))
            .build();
        check_group.add(&widgets.version_row);
        check_group.add(&widgets.availability_row);
        check_group.add(&widgets.bitwarden_status_row);
        let sign_in_group = adw::PreferencesGroup::builder()
            .description(i18n("Run once in a terminal to sign this account in"))
            .build();
        sign_in_group.add(&login_row);
        let page3_content = adw::PreferencesPage::new();
        page3_content.add(&sign_in_group);
        page3_content.add(&check_group);
        {
            let sign_in_group = sign_in_group.clone();
            let login_row = login_row.clone();
            login_row
                .connect_visible_notify(move |row| sign_in_group.set_visible(row.is_visible()));
        }
        let header3 = adw::HeaderBar::builder()
            .show_end_title_buttons(false)
            .build();
        header3.pack_end(&save);
        let page3 = wizard_page(&i18n("Sign In and Check"), &header3, &page3_content);

        let nav = adw::NavigationView::new();
        nav.add(&page1);
        {
            let nav = nav.clone();
            let page2 = page2.clone();
            next1.connect_clicked(move |_| nav.push(&page2));
        }
        {
            let nav = nav.clone();
            let page3 = page3.clone();
            next2.connect_clicked(move |_| nav.push(&page3));
        }
        dialog.set_child(Some(&nav));
    } else {
        let header = adw::HeaderBar::builder()
            .show_start_title_buttons(false)
            .show_end_title_buttons(false)
            .build();
        header.pack_start(&cancel);
        header.pack_end(&save);
        profile_group.add(&name_row);
        profile_group.add(&server_row);
        profile_group.add(&login_row);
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
    }
    sync_bitwarden_rows(&widgets.secret_backend_dropdown);
    widgets
        .secret_backend_dropdown
        .connect_selected_notify(sync_bitwarden_rows);

    {
        let dialog = dialog.clone();
        cancel.connect_clicked(move |_| {
            dialog.close();
        });
    }

    let widgets = Rc::new(widgets);
    // The profile saved, for `on_done` when the dialog closes.
    let saved: Rc<std::cell::Cell<Option<Uuid>>> = Rc::default();
    if let Some(on_done) = on_done {
        let saved = saved.clone();
        dialog.connect_closed(move |_| on_done(saved.get()));
    }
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
            let keepass = matches!(
                collected.preferred_backend,
                SecretBackendType::KeePassXc | SecretBackendType::KdbxFile
            );
            if wizard {
                // Without a file the profile could not read or write anything
                // and every lookup would fall back to the global settings.
                if keepass && collected.kdbx_path.is_none() {
                    crate::alert::show_validation_error(
                        &dialog,
                        &i18n("Choose a KeePass database file in the previous step"),
                    );
                    return;
                }
                collected.kdbx_enabled = keepass;
            }
            let mut settings = state.borrow().settings().clone();
            // A profile is one backend: it never holds profiles of its own.
            collected.backend_profiles.clear();
            collected.default_profile_name = None;
            let saved_id = match &target {
                EditTarget::Profile(id) => *id,
                EditTarget::New(profile) => profile.id,
            };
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
            saved.set(Some(saved_id));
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

/// One row of the backend choice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Choice {
    /// No backend of its own: what the group chain or Settings gives.
    Default,
    /// A backend profile.
    Profile(Uuid),
    /// A profile the connection names that this computer does not have.
    Missing(Uuid),
    /// "New Backend…".
    New,
}

/// The longest database path the subtitle shows before it is shortened in
/// the middle.
const PATH_SHOWN: usize = 44;

/// `text` cut to at most `max` characters with an ellipsis in the middle,
/// keeping more of the end: the file name is what tells databases apart.
fn ellipsize_middle(text: &str, max: usize) -> String {
    let count = text.chars().count();
    if count <= max || max < 3 {
        return text.to_string();
    }
    let keep = max - 1;
    let head = keep / 3;
    let tail = keep - head;
    let start: String = text.chars().take(head).collect();
    let end: String = text.chars().skip(count - tail).collect();
    format!("{start}…{end}")
}

/// Whether the settings keep their passwords in a KeePass database.
fn is_keepass(settings: &SecretSettings) -> bool {
    matches!(
        settings.preferred_backend,
        SecretBackendType::KeePassXc | SecretBackendType::KdbxFile
    )
}

/// The KeePass database the backend in use reads, when it is a KeePass one.
///
/// `selected` is the profile in use (from the choice or from a group), `None`
/// for the default backend. A profile has its own database. The default
/// backend reads the connection's own choice, else the nearest group's, else
/// the one in Settings.
fn in_use_database(
    secrets: &SecretSettings,
    groups: &[rustconn_core::models::ConnectionGroup],
    parent_group: Option<Uuid>,
    profile: Option<Uuid>,
    own: Option<&std::path::Path>,
) -> Option<std::path::PathBuf> {
    if !is_keepass(secrets.for_profile(profile)) {
        return None;
    }
    let group = rustconn_core::secret::resolve_group_kdbx_path_override(parent_group, groups);
    secrets
        .database_for(profile, own.or(group.as_deref()))
        .map(std::path::Path::to_owned)
}

/// The backend choice of the connection and group dialogs.
///
/// A switch, "Use a different backend": off, the connection (or group) takes
/// the backend of its group chain, else the default one, which is what every
/// connection does for someone with one backend. On, a "Backend" row lists
/// the default backend (preselected), the profiles and, last, "New
/// Backend…", which creates one in place. With the default KeePass backend
/// chosen the row also offers another database file for this connection or
/// group. The switch's subtitle says which backend is in use, where it comes
/// from and, for KeePass, the database. Turning the switch off hides the
/// choice but keeps it, so turning it on again brings it back; it is saved as
/// `secret_backend_off`.
#[derive(Clone)]
pub struct BackendPicker {
    pub switch_row: adw::SwitchRow,
    pub row: adw::ComboRow,
    /// Picks another KeePass database for the default backend.
    change_database: gtk4::Button,
    /// Goes back to the database the group or Settings names.
    reset_database: gtk4::Button,
    /// One entry per row of `row`.
    ids: Rc<RefCell<Vec<Choice>>>,
    /// The stored choice, kept while the switch is off.
    wanted: Rc<std::cell::Cell<Option<Uuid>>>,
    /// The KeePass database chosen for this connection or group.
    database: Rc<RefCell<Option<std::path::PathBuf>>>,
    /// The row selected before "New Backend…", restored if the new one is
    /// not saved.
    previous: Rc<std::cell::Cell<u32>>,
    /// Set while the model is being replaced, so the selection changes it
    /// causes are not taken for the user's.
    filling: Rc<std::cell::Cell<bool>>,
    secrets: Rc<RefCell<SecretSettings>>,
    groups: Rc<RefCell<Vec<rustconn_core::models::ConnectionGroup>>>,
    /// The group the choice would otherwise come from.
    parent_group: Rc<std::cell::Cell<Option<Uuid>>>,
    /// Whether the dialog shows the choice at all (the Vault source).
    shown: Rc<std::cell::Cell<bool>>,
    /// Called whenever the backend in use may have changed.
    on_change: Rc<RefCell<Vec<Rc<dyn Fn()>>>>,
}

impl BackendPicker {
    #[must_use]
    pub fn new() -> Self {
        let switch_row = adw::SwitchRow::builder()
            .title(i18n("Use a different backend"))
            .build();
        let row = adw::ComboRow::builder()
            .title(i18n("Backend"))
            .visible(false)
            .build();
        let change_database =
            icon_button("document-open-symbolic", &i18n("Choose Another Database…"));
        let reset_database = icon_button("edit-clear-symbolic", &i18n("Use the Default Database"));
        row.add_suffix(&change_database);
        row.add_suffix(&reset_database);
        let picker = Self {
            switch_row,
            row,
            change_database,
            reset_database,
            ids: Rc::default(),
            wanted: Rc::default(),
            database: Rc::default(),
            previous: Rc::default(),
            filling: Rc::default(),
            secrets: Rc::default(),
            groups: Rc::default(),
            parent_group: Rc::default(),
            shown: Rc::new(std::cell::Cell::new(true)),
            on_change: Rc::default(),
        };
        {
            let picker = picker.clone();
            picker.switch_row.clone().connect_active_notify(move |_| {
                picker.sync();
            });
        }
        {
            let picker = picker.clone();
            picker.row.clone().connect_selected_notify(move |row| {
                if picker.filling.get() {
                    return;
                }
                let index = row.selected();
                let choice = picker.ids.borrow().get(index as usize).copied();
                match choice {
                    Some(Choice::Default) => {
                        picker.wanted.set(None);
                        picker.previous.set(index);
                    }
                    Some(Choice::Profile(id) | Choice::Missing(id)) => {
                        picker.wanted.set(Some(id));
                        picker.previous.set(index);
                        // Another backend has a database of its own.
                        *picker.database.borrow_mut() = None;
                    }
                    // "New Backend…" is handled by `connect_new_backend`.
                    Some(Choice::New) | None => {}
                }
                picker.sync();
            });
        }
        {
            let picker = picker.clone();
            picker
                .change_database
                .clone()
                .connect_clicked(move |button| {
                    let picker = picker.clone();
                    crate::dialogs::widgets::choose_kdbx_file(button, move |path| {
                        *picker.database.borrow_mut() = Some(path);
                        picker.sync();
                    });
                });
        }
        {
            let picker = picker.clone();
            picker.reset_database.clone().connect_clicked(move |_| {
                *picker.database.borrow_mut() = None;
                picker.sync();
            });
        }
        picker
    }

    /// Lists the default backend, the profiles of `secrets`, then "New
    /// Backend…".
    pub fn fill(&self, secrets: &SecretSettings) {
        *self.secrets.borrow_mut() = secrets.clone();
        self.refill();
    }

    /// The groups, for the subtitle that names the group a backend is
    /// inherited from.
    pub fn set_groups(&self, groups: &[rustconn_core::models::ConnectionGroup]) {
        *self.groups.borrow_mut() = groups.to_vec();
        self.sync();
    }

    fn refill(&self) {
        let secrets = self.secrets.borrow().clone();
        let mut labels = vec![format!(
            "{} ({})",
            default_backend_label(&secrets),
            type_label(&secrets)
        )];
        let mut ids = vec![Choice::Default];
        let wanted = self.wanted.get();
        if let Some(id) = wanted.filter(|id| !secrets.has_profile(Some(*id))) {
            labels.push(i18n("Not Set Up on This Computer"));
            ids.push(Choice::Missing(id));
        }
        for profile in &secrets.backend_profiles {
            labels.push(format!(
                "{}: {}",
                profile.name,
                type_label(&profile.settings)
            ));
            ids.push(Choice::Profile(profile.id));
        }
        labels.push(i18n("New Backend…"));
        ids.push(Choice::New);
        let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
        self.filling.set(true);
        self.row.set_model(Some(&gtk4::StringList::new(&refs)));
        let index = wanted
            .and_then(|id| {
                ids.iter()
                    .position(|c| matches!(c, Choice::Profile(p) | Choice::Missing(p) if *p == id))
            })
            .unwrap_or(0);
        *self.ids.borrow_mut() = ids;
        let index = u32::try_from(index).unwrap_or(0);
        self.row.set_selected(index);
        self.previous.set(index);
        self.filling.set(false);
        self.sync();
    }

    /// Puts the stored choice in the dialog: the profile `id`, whether the
    /// switch is `off` with the choice kept, and the KeePass database chosen
    /// for the default backend. A database chosen before the choice moved
    /// here switches the choice on.
    pub fn set(&self, id: Option<Uuid>, off: bool, database: Option<std::path::PathBuf>) {
        self.wanted.set(id);
        let on = (id.is_some() && !off) || database.is_some();
        *self.database.borrow_mut() = database;
        self.refill();
        self.switch_row.set_active(on);
        self.sync();
    }

    /// The group the backend is inherited from when the switch is off: the
    /// connection's group, or a group's parent.
    pub fn set_parent_group(&self, group: Option<Uuid>) {
        self.parent_group.set(group);
        self.sync();
    }

    /// Shows or hides the rows with the source that uses them.
    pub fn set_shown(&self, shown: bool) {
        self.shown.set(shown);
        self.sync();
    }

    /// The choice to save: the profile, and whether the switch is off. With
    /// the switch off a choice made before is kept, switched off; with none
    /// there is nothing to keep.
    #[must_use]
    pub fn choice(&self) -> (Option<Uuid>, bool) {
        let id = self.wanted.get();
        (id, id.is_some() && !self.switch_row.is_active())
    }

    /// The KeePass database chosen for the default backend, to save. It
    /// counts only while the switch is on and the default backend is the one
    /// in use.
    #[must_use]
    pub fn database(&self) -> Option<std::path::PathBuf> {
        self.database
            .borrow()
            .clone()
            .filter(|_| self.switch_row.is_active() && self.in_use().is_none())
    }

    /// The profile in use, as the resolver will see it once saved: `None`
    /// while the switch is off, the backend then coming from the group.
    #[must_use]
    pub fn selected(&self) -> Option<Uuid> {
        let (id, off) = self.choice();
        id.filter(|_| !off)
    }

    /// Whether the chosen profile is one this computer does not have.
    #[must_use]
    pub fn chose_missing_profile(&self) -> bool {
        self.selected()
            .is_some_and(|id| !self.secrets.borrow().has_profile(Some(id)))
    }

    /// The KeePass database the connection or group would read, as the
    /// dialog now stands; `None` for any other backend.
    #[must_use]
    pub fn database_in_use(&self) -> Option<std::path::PathBuf> {
        in_use_database(
            &self.secrets.borrow(),
            &self.groups.borrow(),
            self.parent_group.get(),
            self.in_use(),
            self.database().as_deref(),
        )
    }

    /// Shows the rows and the subtitle as the switch and the choice are now.
    fn sync(&self) {
        let shown = self.shown.get();
        let on = self.switch_row.is_active();
        self.switch_row.set_visible(shown);
        self.row.set_visible(shown && on);
        let default_keepass = {
            let secrets = self.secrets.borrow();
            secrets.kdbx_enabled && is_keepass(&secrets)
        };
        let own_default = self.in_use().is_none() && default_keepass;
        self.change_database.set_visible(own_default);
        self.reset_database
            .set_visible(own_default && self.database.borrow().is_some());
        let missing = self.chose_missing_profile();
        if missing {
            self.row.add_css_class("warning");
            self.row.set_subtitle(&i18n(
                "This backend is not set up on this computer. The default backend is used instead.",
            ));
        } else {
            self.row.remove_css_class("warning");
            // Which vault the chosen backend uses, so the choice is readable
            // without opening Settings.
            let detail = self
                .selected()
                .and_then(|id| {
                    let secrets = self.secrets.borrow();
                    secrets
                        .backend_profiles
                        .iter()
                        .find(|p| p.id == id)
                        .and_then(|p| storage_detail(&p.settings))
                })
                .unwrap_or_default();
            self.row.set_subtitle(&glib_escape(&detail));
        }
        let full = self.in_use_text(true);
        // Escaped after shortening, so the ellipsis never splits an entity.
        self.switch_row
            .set_subtitle(&glib_escape(&self.in_use_text(false)));
        // The subtitle shortens a long path; a screen reader gets all of it.
        self.switch_row
            .upcast_ref::<gtk4::Widget>()
            .update_property(&[gtk4::accessible::Property::Description(&full)]);
        let callbacks = self.on_change.borrow().clone();
        for callback in callbacks {
            callback();
        }
    }

    /// Runs `f` whenever the backend in use may have changed: the switch,
    /// the chosen backend or the group it would come from.
    pub fn connect_changed(&self, f: impl Fn() + 'static) {
        self.on_change.borrow_mut().push(Rc::new(f));
    }

    /// The backend in use, as the resolver will see it once saved: the
    /// chosen one, else the first one set up the group chain, else `None`
    /// for the default backend.
    #[must_use]
    pub fn in_use(&self) -> Option<Uuid> {
        self.selected()
            .or_else(|| self.inherited().map(|(profile, _)| profile))
    }

    /// The backend the group chain supplies, and the group it comes from.
    fn inherited(&self) -> Option<(Uuid, String)> {
        let groups = self.groups.borrow();
        let mut current = self.parent_group.get();
        let mut seen = std::collections::HashSet::new();
        while let Some(id) = current {
            if !seen.insert(id) {
                break;
            }
            let group = groups.iter().find(|g| g.id == id)?;
            if let Some(profile) = group.secret_backend.filter(|_| !group.secret_backend_off) {
                return Some((profile, group.name.clone()));
            }
            current = group.parent_id;
        }
        None
    }

    /// "Using: …", naming the backend in use and, for an inherited one, the
    /// group it comes from, then the KeePass database when there is one.
    /// `whole` keeps a long path whole; the subtitle shortens it in the middle.
    fn in_use_text(&self, whole: bool) -> String {
        let text = {
            let secrets = self.secrets.borrow();
            let name_of = |id: Uuid| {
                secrets
                    .backend_profiles
                    .iter()
                    .find(|p| p.id == id)
                    .map(|p| p.name.clone())
            };
            if let Some(id) = self.selected() {
                name_of(id).map_or_else(
                    || i18n("Using: a backend not set up on this computer"),
                    |name| i18n_f("Using: {}", &[&name]),
                )
            } else if let Some((profile, group)) = self.inherited() {
                name_of(profile).map_or_else(
                    || {
                        i18n_f(
                            "Using: a backend not set up on this computer, from group {}",
                            &[&group],
                        )
                    },
                    |name| i18n_f("Using: {}, from group {}", &[&name, &group]),
                )
            } else {
                i18n_f(
                    "Using: {} ({})",
                    &[&default_backend_label(&secrets), &type_label(&secrets)],
                )
            }
        };
        match self.database_in_use() {
            Some(path) => {
                let path = path.display().to_string();
                let path = if whole {
                    path
                } else {
                    ellipsize_middle(&path, PATH_SHOWN)
                };
                format!("{text} · {path}")
            }
            None => text,
        }
    }

    /// Makes "New Backend…" open the backend wizard; a backend created there
    /// is selected, and closing the wizard without creating one goes back to
    /// the row that was selected before.
    pub fn connect_new_backend(&self, state: &SharedAppState) {
        let open: Rc<dyn Fn()> = {
            let picker = self.clone();
            let state = state.clone();
            Rc::new(move || {
                let data_root = state.borrow().config_dir();
                let default_type = state.borrow().settings().secrets.preferred_backend;
                let profile =
                    SecretBackendProfile::new(i18n("New Backend"), default_type, &data_root);
                let done = {
                    let picker = picker.clone();
                    let state = state.clone();
                    Rc::new(move |saved: Option<Uuid>| {
                        if let Some(id) = saved {
                            picker.wanted.set(Some(id));
                            *picker.database.borrow_mut() = None;
                            let secrets = state.borrow().settings().secrets.clone();
                            *picker.secrets.borrow_mut() = secrets;
                            picker.refill();
                        } else {
                            picker.filling.set(true);
                            picker.row.set_selected(picker.previous.get());
                            picker.filling.set(false);
                            picker.sync();
                        }
                    }) as Rc<dyn Fn(Option<Uuid>)>
                };
                show_editor(
                    picker.switch_row.upcast_ref::<gtk4::Widget>(),
                    &state,
                    EditTarget::New(Box::new(profile)),
                    None,
                    Some(done),
                );
            })
        };
        let picker = self.clone();
        self.row.connect_selected_notify(move |row| {
            if picker.filling.get() {
                return;
            }
            if matches!(
                picker.ids.borrow().get(row.selected() as usize),
                Some(Choice::New)
            ) {
                open();
            }
        });
    }
}

impl Default for BackendPicker {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ellipsize_middle, glib_escape, in_use_database, sign_in_command, storage_detail,
        suggested_name,
    };
    use rustconn_core::config::{SecretBackendProfile, SecretBackendType, SecretSettings};
    use rustconn_core::models::ConnectionGroup;
    use std::path::{Path, PathBuf};

    fn keepass(path: &str) -> SecretSettings {
        SecretSettings {
            preferred_backend: SecretBackendType::KeePassXc,
            kdbx_path: Some(path.into()),
            ..Default::default()
        }
    }

    #[test]
    fn a_database_path_with_markup_characters_survives_as_a_subtitle() {
        let detail = storage_detail(&keepass("/home/x/a&b <team>.kdbx")).unwrap_or_default();
        // Raw, the text is not valid Pango markup: the row would show nothing.
        assert!(gtk4::pango::parse_markup(&detail, '\0').is_err());
        let escaped = glib_escape(&detail);
        let (_, shown, _) = gtk4::pango::parse_markup(&escaped, '\0').unwrap();
        assert_eq!(shown, detail);
    }
    #[test]
    fn a_new_backend_is_named_after_its_type() {
        let bitwarden =
            crate::dialogs::settings::secrets_tab::backend_to_index(SecretBackendType::Bitwarden);
        assert_eq!(suggested_name(bitwarden), "Bitwarden");
        assert!(!suggested_name(999).is_empty());
    }

    #[test]
    fn a_long_path_is_shortened_in_the_middle_and_keeps_the_file_name() {
        let path = "/home/someone/Documents/Passwords/Work/team-vault.kdbx";
        let short = ellipsize_middle(path, 30);
        assert_eq!(short.chars().count(), 30);
        assert!(short.starts_with("/home/"));
        assert!(short.ends_with("team-vault.kdbx"));
        assert!(short.contains('…'));
        assert_eq!(ellipsize_middle("/a/b.kdbx", 30), "/a/b.kdbx");
        // Never splits a multi-byte character.
        assert_eq!(
            ellipsize_middle("Паролі/Робота/сховище.kdbx", 12)
                .chars()
                .count(),
            12
        );
    }

    #[test]
    fn the_default_keepass_backend_reads_its_own_group_or_global_database() {
        let secrets = keepass("/global.kdbx");
        let mut parent = ConnectionGroup::new("Corporate".into());
        assert_eq!(
            in_use_database(&secrets, &[], None, None, None),
            Some(PathBuf::from("/global.kdbx"))
        );
        parent.kdbx_path_override = Some("/corp.kdbx".into());
        let groups = [parent.clone()];
        assert_eq!(
            in_use_database(&secrets, &groups, Some(parent.id), None, None),
            Some(PathBuf::from("/corp.kdbx"))
        );
        assert_eq!(
            in_use_database(
                &secrets,
                &groups,
                Some(parent.id),
                None,
                Some(Path::new("/own.kdbx"))
            ),
            Some(PathBuf::from("/own.kdbx"))
        );
    }

    #[test]
    fn a_profile_has_its_own_database_and_other_backends_have_none() {
        let mut secrets = keepass("/global.kdbx");
        let mut profile =
            SecretBackendProfile::new("Work".into(), SecretBackendType::KdbxFile, Path::new("/d"));
        profile.settings.kdbx_path = Some("/work.kdbx".into());
        let bitwarden =
            SecretBackendProfile::new("Bw".into(), SecretBackendType::Bitwarden, Path::new("/d"));
        secrets.backend_profiles = vec![profile.clone(), bitwarden.clone()];
        assert_eq!(
            in_use_database(
                &secrets,
                &[],
                None,
                Some(profile.id),
                Some(Path::new("/own.kdbx"))
            ),
            Some(PathBuf::from("/work.kdbx"))
        );
        assert_eq!(
            in_use_database(&secrets, &[], None, Some(bitwarden.id), None),
            None
        );
        secrets.preferred_backend = SecretBackendType::LibSecret;
        assert_eq!(in_use_database(&secrets, &[], None, None, None), None);
    }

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

    #[test]
    fn a_keepass_backend_shows_its_database_file() {
        let mut settings = SecretSettings {
            preferred_backend: SecretBackendType::KdbxFile,
            ..Default::default()
        };
        assert_eq!(storage_detail(&settings), None);
        settings.kdbx_path = Some("/home/me/Work.kdbx".into());
        assert_eq!(storage_detail(&settings).as_deref(), Some("Work.kdbx"));
        settings.preferred_backend = SecretBackendType::LibSecret;
        assert_eq!(storage_detail(&settings), None);
    }
}
