//! Connection and group creation dialogs for main window
//!
//! This module contains dialog functions for creating new connections and groups,
//! including template picker and parent group selection.

use std::rc::Rc;

use adw::prelude::*;
use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use rustconn_core::models::PasswordSource;
use uuid::Uuid;

use super::MainWindow;
use crate::alert;
use crate::dialogs::{ConnectionDialog, ImportDialog};
use crate::i18n::{i18n, i18n_f, ni18n_f};
use crate::sidebar::ConnectionSidebar;
use crate::state::{IMPORT_UPDATE_BACKUP_FILE, ImportBackup, ImportUpdateReport, SharedAppState};

/// Type alias for shared sidebar reference
pub type SharedSidebar = Rc<ConnectionSidebar>;

/// Shows the new connection dialog (always creates blank connection)
pub fn show_new_connection_dialog(
    window: &gtk4::Window,
    state: SharedAppState,
    sidebar: SharedSidebar,
) {
    // Always show regular connection dialog (no template picker)
    show_new_connection_dialog_internal(window, state, sidebar, None, None, None, false);
}

/// Shows the new connection dialog with the vault entry chooser over it, for
/// "New Connection from Vault Entry…": the picked entry fills the dialog in.
/// The group selected in the sidebar, if any, is preselected, so the entries
/// are those of the backend the connection will use.
pub fn show_new_connection_from_vault_entry(
    window: &gtk4::Window,
    state: SharedAppState,
    sidebar: SharedSidebar,
    group_id: Option<Uuid>,
) {
    show_new_connection_dialog_internal(window, state, sidebar, None, group_id, None, true);
}

/// Shows the new connection dialog with a pre-selected group
pub fn show_new_connection_dialog_in_group(
    window: &gtk4::Window,
    state: SharedAppState,
    sidebar: SharedSidebar,
    group_id: Uuid,
) {
    show_new_connection_dialog_internal(window, state, sidebar, None, Some(group_id), None, false);
}

/// Shows the new connection dialog pre-filled with data from a `Connection`.
///
/// Used by the Connection Wizard "Advanced..." button to transfer partial data
/// into the full editor.
pub fn show_new_connection_dialog_prefilled(
    window: &gtk4::Window,
    state: SharedAppState,
    sidebar: SharedSidebar,
    connection: rustconn_core::models::Connection,
    password: Option<secrecy::SecretString>,
) {
    show_new_connection_dialog_internal_prefilled(window, state, sidebar, connection, password);
}

/// Internal function to show the new connection dialog with optional template
#[expect(
    clippy::too_many_lines,
    reason = "long match/dispatch over many enum variants; splitting per variant only relocates the boilerplate"
)]
pub fn show_new_connection_dialog_internal(
    window: &gtk4::Window,
    state: SharedAppState,
    sidebar: SharedSidebar,
    template: Option<rustconn_core::models::ConnectionTemplate>,
    group_id: Option<Uuid>,
    on_created: Option<Rc<dyn Fn()>>,
    from_vault_entry: bool,
) {
    let dialog = ConnectionDialog::new(Some(&window.clone().upcast()), state.clone());
    dialog.setup_key_file_chooser(Some(&window.clone().upcast()));

    // Set available groups
    {
        let state_ref = state.borrow();
        let mut groups: Vec<_> = state_ref.list_groups_owned();
        groups.sort_by_key(|a| a.name.to_lowercase());
        dialog.set_groups(&groups);
        let connections: Vec<_> = state_ref.list_connections_owned();
        dialog.set_connections(&connections);
        // The outermost bastion tier, so the ProxyJump row can name a globally
        // configured jump host instead of leaving it invisible (issue #301).
        dialog.set_network_settings(state_ref.settings().network.clone());
    }

    // Set preferred backend based on settings (filters password source dropdown)
    {
        let state_ref = state.borrow();
        let preferred_backend = state_ref.settings().secrets.preferred_backend;
        dialog.set_preferred_backend(preferred_backend);
    }

    // Populate variable dropdown with secret global variables
    {
        let state_ref = state.borrow();
        let global_vars = state_ref.settings().global_variables.clone();
        dialog.set_global_variables(&global_vars);
    }

    // Set up password visibility toggle and source visibility
    dialog.connect_password_source_visibility();
    dialog.update_password_row_visibility();

    // Set up password load button with KeePass settings
    {
        let state_ref = state.borrow();
        let settings = state_ref.settings();
        let groups: Vec<rustconn_core::models::ConnectionGroup> =
            state_ref.list_groups().iter().cloned().cloned().collect();
        dialog.connect_password_load_button_with_groups(
            settings.secrets.kdbx_enabled,
            settings.secrets.kdbx_path.clone(),
            settings.secrets.kdbx_password.as_ref(),
            settings.secrets.kdbx_key_file.clone(),
            groups.clone(),
            settings.secrets.clone(),
        );
        dialog.connect_vault_test_button(
            settings.secrets.kdbx_enabled,
            settings.secrets.kdbx_path.clone(),
            settings.secrets.kdbx_password.as_ref(),
            settings.secrets.kdbx_key_file.clone(),
            groups,
            settings.secrets.clone(),
        );
    }

    // If template provided, pre-populate the dialog
    if let Some(ref tmpl) = template {
        let connection = tmpl.apply(None);
        dialog.set_connection(&connection);
        dialog
            .dialog()
            .set_title(&i18n("New Connection from Template"));
    }

    // Pre-select group if specified (e.g. from "New Connection in Group" context menu)
    if let Some(gid) = group_id {
        dialog.set_selected_group(gid);
    }

    let window_clone = window.clone();
    dialog.run(move |result| {
        if let Some(dialog_result) = result {
            let conn = dialog_result.connection;
            let password = dialog_result.password;

            if let Ok(mut state_mut) = state.try_borrow_mut() {
                // Clone values needed for password saving before creating connection
                let conn_name = conn.name.clone();
                let conn_host = conn.host.clone();
                let conn_username = conn.username.clone();
                let password_source = conn.password_source.clone();
                let protocol = conn.protocol;

                match state_mut.create_connection(conn) {
                    Ok(conn_id) => {
                        crate::vault_ops::schedule_spa_key_move(&state);
                        // Save password to vault if password source is Vault
                        // and password was provided
                        if password_source == PasswordSource::Vault
                            && let Some(pwd) = password
                        {
                            let settings = state_mut.settings().clone();
                            let groups: Vec<_> = state_mut.list_groups_owned();
                            let conn_for_path = state_mut.get_connection(conn_id).cloned();
                            let username = conn_username.unwrap_or_default();

                            crate::state::save_password_to_vault(
                                &settings,
                                &groups,
                                conn_for_path.as_ref(),
                                &conn_name,
                                &conn_host,
                                protocol,
                                &username,
                                &pwd,
                                conn_id,
                            );
                        }

                        // Release borrow before scheduling reload
                        drop(state_mut);
                        // Defer sidebar reload to next main loop iteration
                        // This prevents UI freeze during save operation
                        let state_clone = state.clone();
                        let sidebar_clone = sidebar.clone();
                        let on_created_cb = on_created.clone();
                        glib::idle_add_local_once(move || {
                            MainWindow::reload_sidebar_preserving_state(
                                &state_clone,
                                &sidebar_clone,
                            );
                            // Notify the caller (e.g. the tunnel builder) so it can
                            // refresh its own connection list now the new one exists.
                            if let Some(cb) = on_created_cb {
                                cb();
                            }
                        });
                    }
                    Err(e) => {
                        // Show error in UI dialog with proper transient parent
                        alert::show_error(&window_clone, &i18n("Error Creating Connection"), &e);
                    }
                }
            }
        }
    });
    if from_vault_entry {
        dialog.start_vault_import();
    }
}

/// Internal: shows the new connection dialog pre-filled with an existing Connection object.
///
/// Similar to `show_new_connection_dialog_internal` but uses `set_connection` directly
/// instead of applying a template.
#[expect(
    clippy::too_many_lines,
    reason = "long match/dispatch over many enum variants; splitting per variant only relocates the boilerplate"
)]
fn show_new_connection_dialog_internal_prefilled(
    window: &gtk4::Window,
    state: SharedAppState,
    sidebar: SharedSidebar,
    connection: rustconn_core::models::Connection,
    password: Option<secrecy::SecretString>,
) {
    let dialog = ConnectionDialog::new(Some(&window.clone().upcast()), state.clone());
    dialog.setup_key_file_chooser(Some(&window.clone().upcast()));

    // Set available groups
    {
        let state_ref = state.borrow();
        let mut groups: Vec<_> = state_ref.list_groups_owned();
        groups.sort_by_key(|a| a.name.to_lowercase());
        dialog.set_groups(&groups);
        let connections: Vec<_> = state_ref.list_connections_owned();
        dialog.set_connections(&connections);
        // The outermost bastion tier, so the ProxyJump row can name a globally
        // configured jump host instead of leaving it invisible (issue #301).
        dialog.set_network_settings(state_ref.settings().network.clone());
    }

    // Set preferred backend based on settings
    {
        let state_ref = state.borrow();
        let preferred_backend = state_ref.settings().secrets.preferred_backend;
        dialog.set_preferred_backend(preferred_backend);
    }

    // Populate variable dropdown with secret global variables
    {
        let state_ref = state.borrow();
        let global_vars = state_ref.settings().global_variables.clone();
        dialog.set_global_variables(&global_vars);
    }

    // Set up password visibility toggle and source visibility
    dialog.connect_password_source_visibility();
    dialog.update_password_row_visibility();

    // Set up password load button with KeePass settings
    {
        let state_ref = state.borrow();
        let settings = state_ref.settings();
        let groups: Vec<rustconn_core::models::ConnectionGroup> =
            state_ref.list_groups().iter().cloned().cloned().collect();
        dialog.connect_password_load_button_with_groups(
            settings.secrets.kdbx_enabled,
            settings.secrets.kdbx_path.clone(),
            settings.secrets.kdbx_password.as_ref(),
            settings.secrets.kdbx_key_file.clone(),
            groups.clone(),
            settings.secrets.clone(),
        );
        dialog.connect_vault_test_button(
            settings.secrets.kdbx_enabled,
            settings.secrets.kdbx_path.clone(),
            settings.secrets.kdbx_password.as_ref(),
            settings.secrets.kdbx_key_file.clone(),
            groups,
            settings.secrets.clone(),
        );
    }

    // Pre-fill dialog with the connection data from wizard
    dialog.set_connection(&connection);
    // Restore the password typed in the wizard (set_connection only restores
    // the source, not the secret value).
    if let Some(ref pwd) = password {
        dialog.set_password(pwd);
    }
    // set_connection() titled this "Edit Connection"; this is a new connection
    // handed off from the wizard, so use the Advanced editor's own title rather
    // than the plain "New Connection" of the simplified wizard.
    dialog
        .dialog()
        .set_title(&i18n("New Connection (Advanced)"));

    let window_clone = window.clone();
    dialog.run(move |result| {
        if let Some(dialog_result) = result {
            let conn = dialog_result.connection;
            let password = dialog_result.password;

            if let Ok(mut state_mut) = state.try_borrow_mut() {
                // Clone values needed for password saving before creating connection
                let conn_name = conn.name.clone();
                let conn_host = conn.host.clone();
                let conn_username = conn.username.clone();
                let password_source = conn.password_source.clone();
                let protocol = conn.protocol;

                match state_mut.create_connection(conn) {
                    Ok(conn_id) => {
                        crate::vault_ops::schedule_spa_key_move(&state);
                        // Save password to vault if password source is Vault
                        if password_source == rustconn_core::models::PasswordSource::Vault
                            && let Some(pwd) = password
                        {
                            let settings = state_mut.settings().clone();
                            let groups: Vec<_> = state_mut.list_groups_owned();
                            let conn_for_path = state_mut.get_connection(conn_id).cloned();
                            let username = conn_username.unwrap_or_default();

                            crate::state::save_password_to_vault(
                                &settings,
                                &groups,
                                conn_for_path.as_ref(),
                                &conn_name,
                                &conn_host,
                                protocol,
                                &username,
                                &pwd,
                                conn_id,
                            );
                        }

                        // Release borrow before scheduling reload
                        drop(state_mut);
                        let state_clone = state.clone();
                        let sidebar_clone = sidebar.clone();
                        glib::idle_add_local_once(move || {
                            MainWindow::reload_sidebar_preserving_state(
                                &state_clone,
                                &sidebar_clone,
                            );
                        });
                    }
                    Err(e) => {
                        alert::show_error(&window_clone, &i18n("Error Creating Connection"), &e);
                    }
                }
            }
        }
    });
}

/// Shows the new group dialog with optional parent selection
pub fn show_new_group_dialog(window: &gtk4::Window, state: SharedAppState, sidebar: SharedSidebar) {
    show_new_group_dialog_with_parent(window, state, sidebar, None);
}

/// Shows the new group dialog with parent group selection
#[expect(
    clippy::needless_pass_by_value,
    clippy::too_many_lines,
    reason = "value is consumed by trait/API contract and the body dispatches over many variants; restructuring would scatter related logic"
)]
pub fn show_new_group_dialog_with_parent(
    window: &gtk4::Window,
    state: SharedAppState,
    sidebar: SharedSidebar,
    preselected_parent: Option<Uuid>,
) {
    let group_dialog = adw::Dialog::builder()
        .title(if preselected_parent.is_some() {
            i18n("New Subgroup")
        } else {
            i18n("New Group")
        })
        .content_width(450)
        .build();

    // Header bar with Create icon button (GNOME HIG)
    let header = adw::HeaderBar::new();
    let create_btn = gtk4::Button::from_icon_name("list-add-symbolic");
    create_btn.set_tooltip_text(Some(&i18n("Create")));
    create_btn.update_property(&[gtk4::accessible::Property::Label(&i18n("Create"))]);
    create_btn.add_css_class("suggested-action");
    crate::dialogs::widgets::dialog_pack_action(&header, &create_btn);

    // Scrollable content with clamp
    let clamp = adw::Clamp::builder()
        .maximum_size(600)
        .tightening_threshold(400)
        .build();

    let content = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
    content.set_margin_top(12);
    content.set_margin_bottom(12);
    content.set_margin_start(12);
    content.set_margin_end(12);

    clamp.set_child(Some(&content));

    // Use ToolbarView for proper adw::Dialog layout. The overlay is the dialog's
    // own: a toast on the main window would sit under the open dialog.
    let toast_overlay = adw::ToastOverlay::new();
    toast_overlay.set_child(Some(&clamp));
    let toolbar_view = adw::ToolbarView::new();
    toolbar_view.add_top_bar(&header);
    toolbar_view.set_content(Some(&toast_overlay));
    group_dialog.set_child(Some(&toolbar_view));

    // === Group Details ===
    let details_group = adw::PreferencesGroup::builder()
        .title(i18n("Group Details"))
        .build();

    // Group name using EntryRow
    let name_row = adw::EntryRow::builder().title(i18n("Name")).build();
    details_group.add(&name_row);

    // Group icon using EntryRow
    let icon_row = adw::EntryRow::builder()
        .title(i18n("Icon"))
        .text("")
        .build();
    icon_row.set_tooltip_text(Some(&i18n(
        "Enter an emoji (e.g. 🇺🇦) or GTK icon name (e.g. starred-symbolic)",
    )));
    icon_row.add_suffix(&crate::dialogs::icon_picker::button(&icon_row));
    details_group.add(&icon_row);

    // Parent group dropdown
    let state_ref = state.borrow();

    // Sort by full path (displayed string)
    let mut groups: Vec<(Uuid, String)> = state_ref
        .list_groups()
        .iter()
        .map(|g| {
            let path = state_ref
                .get_group_path(g.id)
                .unwrap_or_else(|| g.name.clone());
            (g.id, path)
        })
        .collect();
    groups.sort_by_key(|a| a.1.to_lowercase());
    drop(state_ref);

    let mut group_ids: Vec<Option<Uuid>> = vec![None];
    let mut strings: Vec<String> = vec![i18n("(None - Root Level)")];
    let mut preselected_index = 0u32;

    for (id, path) in groups {
        strings.push(path);
        group_ids.push(Some(id));

        if preselected_parent == Some(id) {
            preselected_index = (group_ids.len() - 1) as u32;
        }
    }

    let string_list = gtk4::StringList::new(
        &strings
            .iter()
            .map(std::string::String::as_str)
            .collect::<Vec<_>>(),
    );
    let parent_dropdown = gtk4::DropDown::builder()
        .model(&string_list)
        .selected(preselected_index)
        .valign(gtk4::Align::Center)
        .build();
    crate::dialogs::widgets::enable_string_search(&parent_dropdown);

    let parent_row = adw::ActionRow::builder()
        .title(i18n("Parent"))
        .subtitle(i18n("Optional - leave empty for root level"))
        .build();
    parent_row.add_suffix(&parent_dropdown);
    details_group.add(&parent_row);

    // Several groups in a row: keep the dialog (and its parent, credentials and
    // description) open and clear the name, instead of closing after each.
    let create_another_row = adw::SwitchRow::builder()
        .title(i18n("Create Another"))
        .build();
    details_group.add(&create_another_row);

    content.append(&details_group);

    // === Inheritable Credentials ===
    let credentials_group = adw::PreferencesGroup::builder()
        .title(i18n("Default Credentials"))
        .description(i18n("Credentials inherited by connections in this group"))
        .build();

    let username_row = adw::EntryRow::builder().title(i18n("Username")).build();
    credentials_group.add(&username_row);

    // Password Source dropdown
    let password_source_list = gtk4::StringList::new(&[
        &i18n("Prompt"),
        &i18n("Vault"),
        &i18n("Variable"),
        &i18n("Inherit"),
        &i18n("None"),
    ]);
    let password_source_dropdown = gtk4::DropDown::builder()
        .model(&password_source_list)
        .valign(gtk4::Align::Center)
        .build();

    // Set default to Vault (index 1) — uses whichever backend is configured
    password_source_dropdown.set_selected(1);

    let password_source_row = adw::ActionRow::builder().title(i18n("Password")).build();
    password_source_row.add_suffix(&password_source_dropdown);
    credentials_group.add(&password_source_row);

    // Password Value entry with visibility toggle and load button
    let password_entry = gtk4::Entry::builder()
        .placeholder_text(i18n("Password value"))
        .visibility(false)
        .hexpand(true)
        .build();
    let password_visibility_btn = gtk4::Button::builder()
        .icon_name("view-reveal-symbolic")
        .tooltip_text(i18n("Show/hide password"))
        .valign(gtk4::Align::Center)
        .build();
    password_visibility_btn.update_property(&[gtk4::accessible::Property::Label(&i18n(
        "Toggle password visibility",
    ))]);
    password_visibility_btn.update_state(&[gtk4::accessible::State::Pressed(
        gtk4::AccessibleTristate::False,
    )]);
    let password_load_btn = gtk4::Button::builder()
        .icon_name("folder-symbolic")
        .tooltip_text(i18n("Load password from vault"))
        .valign(gtk4::Align::Center)
        .build();
    password_load_btn.update_property(&[gtk4::accessible::Property::Label(&i18n(
        "Load password from vault",
    ))]);

    let password_value_row = adw::ActionRow::builder().title(i18n("Value")).build();
    password_value_row.add_suffix(&password_entry);
    password_value_row.add_suffix(&password_visibility_btn);
    password_value_row.add_suffix(&password_load_btn);
    credentials_group.add(&password_value_row);

    // Show value row based on default selection (Vault = index 1)
    let show_value = password_source_dropdown.selected() == 1;
    password_value_row.set_visible(show_value);

    // Connect password source dropdown to show/hide value row
    let value_row_clone = password_value_row.clone();
    password_source_dropdown.connect_selected_notify(move |dropdown| {
        let selected = dropdown.selected();
        // Show for Vault(1) only
        let show = selected == 1;
        value_row_clone.set_visible(show);
    });

    // Connect password visibility toggle
    let password_entry_clone = password_entry.clone();
    let is_visible = std::rc::Rc::new(std::cell::Cell::new(false));
    password_visibility_btn.connect_clicked(move |btn| {
        let currently_visible = is_visible.get();
        let new_visible = !currently_visible;
        is_visible.set(new_visible);
        password_entry_clone.set_visibility(new_visible);
        // Announce the toggle state to screen readers (icon change alone is invisible to them)
        btn.update_state(&[gtk4::accessible::State::Pressed(if new_visible {
            gtk4::AccessibleTristate::True
        } else {
            gtk4::AccessibleTristate::False
        })]);
        if new_visible {
            btn.set_icon_name("view-conceal-symbolic");
        } else {
            btn.set_icon_name("view-reveal-symbolic");
        }
    });

    // Connect password load button - loads password from configured vault
    let password_entry_for_load = password_entry.clone();
    let password_source_for_load = password_source_dropdown.clone();
    let name_row_for_load = name_row.clone();
    let state_for_load = state.clone();
    let window_for_load = group_dialog.clone();
    password_load_btn.connect_clicked(move |btn| {
        let group_name = name_row_for_load.text().to_string();
        if group_name.trim().is_empty() {
            alert::show_validation_error(&window_for_load, &i18n("Enter group name first"));
            return;
        }

        let password_source_idx = password_source_for_load.selected();
        let lookup_key = format!("group:{}", group_name.replace('/', "-"));

        // Get settings for vault access
        let settings = state_for_load.borrow().settings().clone();

        let password_entry_clone = password_entry_for_load.clone();
        let window_clone = window_for_load.clone();
        let btn_clone = btn.clone();

        btn.set_sensitive(false);
        btn.set_icon_name("content-loading-symbolic");

        if password_source_idx == 1 {
            // Vault — load from configured backend
            if settings.secrets.kdbx_enabled
                && matches!(
                    settings.secrets.preferred_backend,
                    rustconn_core::config::SecretBackendType::KeePassXc
                        | rustconn_core::config::SecretBackendType::KdbxFile
                )
            {
                // KeePass backend
                let Some(kdbx_path) = settings.secrets.kdbx_path.clone() else {
                    alert::show_validation_error(&window_clone, &i18n("Vault not configured"));
                    btn_clone.set_sensitive(true);
                    btn_clone.set_icon_name("folder-symbolic");
                    return;
                };
                let db_password = settings.secrets.kdbx_password.clone();
                let key_file = settings.secrets.kdbx_key_file.clone();
                let yubikey_slot = settings.secrets.kdbx_yubikey_slot.clone();
                // Entry NAME without the `RustConn/` root — the read helper adds
                // it back. A leading `RustConn/` here produced the doubled
                // `RustConn/RustConn/Groups/…` lookup of issue #327.
                let entry_name = format!("Groups/{group_name}");
                let root_search = settings.secrets.kdbx_root_search;

                crate::utils::spawn_blocking_with_callback(
                    move || {
                        let key_file_path = key_file.as_ref().map(std::path::Path::new);
                        // Root search included, as the Inherit connect path
                        // does for a group (issue #353).
                        rustconn_core::secret::KeePassStatus::get_password_from_kdbx_scoped_then_root(
                            std::path::Path::new(&kdbx_path),
                            db_password.as_ref(),
                            key_file_path,
                            &entry_name,
                            &[group_name.as_str()],
                            root_search,
                            yubikey_slot.as_deref(),
                        )
                    },
                    move |result: rustconn_core::error::SecretResult<
                        Option<secrecy::SecretString>,
                    >| {
                        btn_clone.set_sensitive(true);
                        btn_clone.set_icon_name("folder-symbolic");
                        match result {
                            Ok(Some(pwd)) => {
                                use secrecy::ExposeSecret;
                                password_entry_clone.set_text(pwd.expose_secret());
                            }
                            Ok(None) => {
                                alert::show_validation_error(
                                    &window_clone,
                                    &i18n("No password found for this group"),
                                );
                            }
                            Err(e) => {
                                let msg = e.to_string();
                                tracing::error!("Failed to load password: {msg}");
                                alert::show_error(&window_clone, &i18n("Load Error"), &msg);
                            }
                        }
                    },
                );
            } else {
                // Every other backend through the shared dispatcher, as the
                // group editor already did. This used to build each backend
                // inline with a plain `retrieve`, so root search had nothing
                // to match but `group:{name}` — a key nothing writes — and a
                // Bitwarden unlock ran outside the vault lock (issue #353).
                let secret_settings = settings.secrets.clone();
                crate::utils::spawn_blocking_with_callback(
                    move || {
                        crate::state::dispatch_vault_op(
                            &secret_settings,
                            &lookup_key,
                            crate::state::VaultOp::RetrieveFor {
                                name: &group_name,
                                host: "",
                            },
                        )
                    },
                    move |result: Result<Option<rustconn_core::models::Credentials>, String>| {
                        btn_clone.set_sensitive(true);
                        btn_clone.set_icon_name("folder-symbolic");
                        match result {
                            Ok(Some(creds)) => {
                                if let Some(pwd) = creds.expose_password() {
                                    password_entry_clone.set_text(pwd);
                                } else {
                                    alert::show_validation_error(
                                        &window_clone,
                                        &i18n("No password found for this group"),
                                    );
                                }
                            }
                            Ok(None) => {
                                alert::show_validation_error(
                                    &window_clone,
                                    &i18n("No password found for this group"),
                                );
                            }
                            Err(e) => {
                                tracing::error!("Failed to load password: {e}");
                                alert::show_error(&window_clone, &i18n("Load Error"), &e);
                            }
                        }
                    },
                );
            }
        } else {
            btn.set_sensitive(true);
            btn.set_icon_name("folder-symbolic");
            alert::show_validation_error(&window_clone, &i18n("Select Vault to load password"));
        }
    });

    let domain_row = adw::EntryRow::builder().title(i18n("Domain")).build();
    credentials_group.add(&domain_row);

    content.append(&credentials_group);

    // === Description Section ===
    let description_group = adw::PreferencesGroup::builder()
        .title(i18n("Description"))
        .description(i18n("Notes, contacts, project info"))
        .build();

    let description_view = gtk4::TextView::builder()
        .wrap_mode(gtk4::WrapMode::Word)
        .accepts_tab(false)
        .top_margin(8)
        .bottom_margin(8)
        .left_margin(8)
        .right_margin(8)
        .build();

    let description_scroll = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vscrollbar_policy(gtk4::PolicyType::Automatic)
        .min_content_height(144)
        .hexpand(true)
        .child(&description_view)
        .build();
    description_scroll.add_css_class("card");

    description_group.add(&description_scroll);
    content.append(&description_group);

    // Connect create button
    let state_clone = state.clone();
    let sidebar_clone = sidebar;
    let window_clone = group_dialog.clone();
    let name_row_clone = name_row;
    let create_another_clone = create_another_row;
    let toast_overlay_clone = toast_overlay;
    let icon_row_clone = icon_row;
    let dropdown_clone = parent_dropdown;
    let username_row_clone = username_row;
    let password_entry_clone2 = password_entry.clone();
    let password_source_clone = password_source_dropdown.clone();
    let domain_row_clone = domain_row;
    let description_buffer = description_view.buffer();

    create_btn.connect_clicked(move |_| {
        let name = name_row_clone.text().to_string();
        if name.trim().is_empty() {
            alert::show_validation_error(&window_clone, &i18n("Group name cannot be empty"));
            return;
        }

        let selected_idx = dropdown_clone.selected() as usize;
        let parent_id = if selected_idx < group_ids.len() {
            group_ids[selected_idx]
        } else {
            None
        };

        // Capture credential values
        let username = username_row_clone.text().to_string();
        // Capture password directly into SecretString — never let it live as
        // a plain String in this closure (M-PUBLIC-DEBUG / SecretString rules).
        let password = secrecy::SecretString::from(password_entry_clone2.text().to_string());
        let domain = domain_row_clone.text().to_string();

        // Capture description
        let description = {
            let start = description_buffer.start_iter();
            let end = description_buffer.end_iter();
            description_buffer.text(&start, &end, false).to_string()
        };
        let has_description = !description.trim().is_empty();

        // Get selected password source
        let password_source_idx = password_source_clone.selected();
        let new_password_source = match password_source_idx {
            0 => PasswordSource::Prompt,
            1 => PasswordSource::Vault,
            2 => PasswordSource::Variable(String::new()),
            3 => PasswordSource::Inherit,
            _ => PasswordSource::None,
        };

        let has_username = !username.trim().is_empty();
        // Password is relevant for Vault only
        let has_password =
            !secrecy::ExposeSecret::expose_secret(&password).is_empty() && password_source_idx == 1;
        let has_domain = !domain.trim().is_empty();

        // Capture icon
        let icon_text = icon_row_clone.text().trim().to_string();
        let has_icon = !icon_text.is_empty();

        // Validate icon
        if has_icon && let Err(e) = rustconn_core::dialog_utils::validate_icon(&icon_text) {
            alert::show_validation_error(&window_clone, &i18n(&e.to_string()));
            return;
        }

        // `name` is consumed by the create call; the toast for "Create Another"
        // needs it afterwards.
        let created_name = name.clone();
        if let Ok(mut state_mut) = state_clone.try_borrow_mut() {
            let result = if let Some(pid) = parent_id {
                state_mut.create_group_with_parent(name, pid)
            } else {
                state_mut.create_group(name)
            };

            match result {
                Ok(group_id) => {
                    // Update group with credentials/description/icon if provided
                    if (has_username
                        || has_domain
                        || has_password
                        || has_description
                        || has_icon
                        || !matches!(new_password_source, PasswordSource::None))
                        && let Some(existing) = state_mut.get_group(group_id).cloned()
                    {
                        let mut updated = existing;
                        if has_username {
                            updated.username = Some(username.clone());
                        }
                        if has_domain {
                            updated.domain = Some(domain.clone());
                        }
                        if has_description {
                            updated.description = Some(description.clone());
                        }
                        if has_icon {
                            updated.icon = Some(icon_text.clone());
                        }
                        // Set the selected password source
                        updated.password_source = Some(new_password_source.clone());

                        if let Err(e) = state_mut.update_group(group_id, updated) {
                            alert::show_error(
                                &window_clone,
                                &i18n("Error Updating Group"),
                                &e.clone(),
                            );
                            // Don't return, allow closing window since group was created
                        }
                    }

                    // Save password if provided - use appropriate backend
                    if has_password {
                        // Get group path for hierarchical storage
                        let groups: Vec<_> = state_mut.list_groups_owned();
                        let group = state_mut.get_group(group_id).cloned();
                        let settings = state_mut.settings().clone();

                        if let Some(grp) = group {
                            let group_path =
                                rustconn_core::secret::KeePassHierarchy::build_group_entry_path(
                                    &grp, &groups,
                                );
                            let lookup_key = grp.id.to_string();

                            if new_password_source == PasswordSource::Vault {
                                // Save to vault using configured backend
                                crate::state::save_group_password_to_vault(
                                    &settings,
                                    &groups,
                                    grp.id,
                                    &group_path,
                                    &lookup_key,
                                    &username,
                                    &password,
                                );
                            }
                        }
                    }

                    drop(state_mut);
                    // Defer sidebar reload to prevent UI freeze
                    let state = state_clone.clone();
                    let sidebar = sidebar_clone.clone();
                    let window = window_clone.clone();
                    let keep_open = create_another_clone.is_active();
                    let name_row = name_row_clone.clone();
                    let toast_overlay = toast_overlay_clone.clone();
                    glib::idle_add_local_once(move || {
                        MainWindow::reload_sidebar_preserving_state(&state, &sidebar);
                        // A subgroup made under a collapsed folder would
                        // otherwise appear to have gone nowhere.
                        if let Some(pid) = parent_id {
                            sidebar.apply_expanded_groups(&std::collections::HashSet::from([pid]));
                        }
                        if keep_open {
                            // Plain text: a group name may hold `&` or `<`.
                            toast_overlay.add_toast(crate::toast::plain_toast(&i18n_f(
                                "Group ‘{}’ created",
                                &[&created_name],
                            )));
                            name_row.set_text("");
                            name_row.grab_focus();
                        } else {
                            window.close();
                        }
                    });
                }
                Err(e) => {
                    alert::show_error(&window_clone, &i18n("Error"), &e);
                }
            }
        }
    });

    group_dialog.present(Some(window));
}

/// Shows the import dialog
pub fn show_import_dialog(window: &gtk4::Window, state: SharedAppState, sidebar: SharedSidebar) {
    let dialog = ImportDialog::new(Some(&window.clone().upcast()));
    if let Ok(s) = state.try_borrow() {
        dialog.set_existing_connections(s.list_connections_owned());
    }

    let window_clone = window.clone();
    dialog.run_with_source(move |result, source_name, updates| {
        let Some(import_result) = result else {
            return;
        };

        // The dialog's review step already let the user pick which entries
        // to add, duplicates included, so the result is applied as it is.
        apply_import_result(
            &window_clone,
            &state,
            &sidebar,
            import_result,
            &source_name,
            updates,
        );
    });
}

/// Applies an import result to the app state and reports the outcome.
fn apply_import_result(
    window: &gtk4::Window,
    state: &SharedAppState,
    sidebar: &SharedSidebar,
    mut import_result: rustconn_core::import::ImportResult,
    source_name: &str,
    updates: Vec<crate::dialogs::ImportUpdate>,
) {
    let Ok(mut state_mut) = state.try_borrow_mut() else {
        // The user already confirmed the review; do not drop it silently.
        // Reuses the existing "Import Failed" texts (no new msgid).
        alert::show_error(
            window,
            &i18n("Import Failed"),
            &i18n_f(
                "Import failed with {} error(s). No connections were imported.",
                &["1"],
            ),
        );
        return;
    };
    // Saved connections the user ticked in the review's update mode.
    let updates_report = match state_mut.apply_import_updates(updates) {
        Ok(report) => report,
        Err(e) => {
            drop(state_mut);
            alert::show_error(window, &i18n("Import Failed"), &e);
            return;
        }
    };
    if import_result.connections.is_empty()
        && import_result.groups.is_empty()
        && import_result.snippets.is_empty()
        && import_result.smart_folders.is_empty()
    {
        // Only updates: no empty "<source> Import" group is made for them.
        drop(state_mut);
        let state_clone = state.clone();
        let sidebar_clone = sidebar.clone();
        let window = window.clone();
        glib::idle_add_local_once(move || {
            MainWindow::reload_sidebar_preserving_state(&state_clone, &sidebar_clone);
            let (msg, kind) = import_toast(None, updates_report);
            crate::toast::show_toast_on_window(&window, &msg, kind);
        });
        return;
    }
    let connection_count = import_result.connections.len();
    tracing::info!(count = connection_count, "Importing connections");

    match state_mut.import_connections_with_source(&mut import_result, source_name) {
        Ok(outcome) => {
            let count = outcome.connections;
            // Merge snippets if present (native format). One that is still
            // saved under its id is not replaced by its old copy.
            let mut snippet_count = 0_usize;
            for snippet in import_result.snippets {
                if state_mut.get_snippet(snippet.id).is_some() {
                    continue;
                }
                match state_mut.create_snippet(snippet) {
                    Ok(_) => snippet_count += 1,
                    Err(e) => tracing::warn!("Failed to import snippet: {e}"),
                }
            }
            let settings = state_mut.settings().clone();
            drop(state_mut);

            // Store the imported credentials in the chosen secret backend off
            // the main thread. For a CLI-backed backend (Bitwarden) this is
            // several seconds per credential, so doing it inline froze the UI
            // for the whole batch; a background task with start/finish toasts
            // keeps the window responsive (W4, FC §6a).
            store_imported_credentials_in_background(window, settings, outcome.credential_entries);
            // Defer sidebar reload to prevent UI freeze
            let state_clone = state.clone();
            let sidebar_clone = sidebar.clone();
            let window = window.clone();
            let source = source_name.to_string();
            glib::idle_add_local_once(move || {
                MainWindow::reload_sidebar_preserving_state(&state_clone, &sidebar_clone);
                let base = if snippet_count > 0 {
                    i18n_f(
                        "Imported {} connections and {} snippets to '{}' group",
                        &[&count.to_string(), &snippet_count.to_string(), &source],
                    )
                } else {
                    i18n_f(
                        "Imported {} connections to '{}' group",
                        &[&count.to_string(), &source],
                    )
                };
                // Non-blocking feedback (GNOME HIG: toast, not dialog).
                let (msg, kind) = import_toast(Some(base), updates_report);
                crate::toast::show_toast_on_window(&window, &msg, kind);
            });
        }
        Err(e) => {
            // The updates were written before the import failed; say so.
            let e = if updates_report.applied > 0 {
                format!("{e}\n\n{}", updated_text(updates_report.applied))
            } else {
                e
            };
            alert::show_error(window, &i18n("Import Failed"), &e);
        }
    }
}

/// "Updated N saved connection(s)".
fn updated_text(applied: usize) -> String {
    ni18n_f(
        "Updated {} saved connection",
        "Updated {} saved connections",
        u32::try_from(applied).unwrap_or(u32::MAX),
        &[&applied.to_string()],
    )
}

/// The result toast: the import part (if any), the updates that were written
/// and the ones that were skipped. A skipped update makes it a warning.
fn import_toast(
    base: Option<String>,
    report: ImportUpdateReport,
) -> (String, crate::toast::ToastType) {
    let has_base = base.is_some();
    let mut parts: Vec<String> = base.into_iter().collect();
    if report.applied > 0 || (!has_base && report.skipped == 0) {
        parts.push(updated_text(report.applied));
    }
    if report.skipped > 0 {
        parts.push(ni18n_f(
            "{} update skipped because the saved connection changed",
            "{} updates skipped because the saved connection changed",
            u32::try_from(report.skipped).unwrap_or(u32::MAX),
            &[&report.skipped.to_string()],
        ));
    }
    // Where to go back to: the CLI prints this, the window said nothing.
    if report.applied > 0 {
        match report.backup {
            ImportBackup::Created => parts.push(i18n_f(
                "The connections from before the update are in {}",
                &[IMPORT_UPDATE_BACKUP_FILE],
            )),
            ImportBackup::KeptOlder => parts.push(i18n_f(
                "{} still holds the connections from before an earlier update",
                &[IMPORT_UPDATE_BACKUP_FILE],
            )),
            ImportBackup::None => {}
        }
    }
    let kind = if report.skipped > 0 {
        crate::toast::ToastType::Warning
    } else {
        crate::toast::ToastType::Success
    };
    (parts.join(". "), kind)
}

/// Stores imported credentials in the chosen secret backend off the main thread.
///
/// Connection creation already finished on the main thread; this is the slow,
/// backend-bound step (several seconds per credential for Bitwarden). It runs on
/// a background task so the window stays responsive, with a toast when it starts
/// and another reporting how many were stored. A no-op when the import carried
/// no passwords (W4, FC §6a).
fn store_imported_credentials_in_background(
    window: &gtk4::Window,
    settings: rustconn_core::config::AppSettings,
    entries: Vec<(String, rustconn_core::models::Credentials)>,
) {
    let total = entries.len();
    if total == 0 {
        return;
    }

    crate::toast::show_toast_on_window(
        window,
        &i18n_f("Storing {} imported credentials…", &[&total.to_string()]),
        crate::toast::ToastType::Info,
    );

    let window = window.clone();
    crate::utils::spawn_blocking_with_callback(
        move || crate::vault_ops::store_imported_credentials(&settings, &entries),
        move |result| match result {
            Ok((stored, total)) if stored == total => {
                crate::toast::show_toast_on_window(
                    &window,
                    &i18n_f("Stored {} imported credentials", &[&stored.to_string()]),
                    crate::toast::ToastType::Success,
                );
            }
            Ok((stored, total)) => {
                // Partial success: name the shortfall, which is actionable
                // (usually a locked or misconfigured backend). The backend error
                // itself was already logged per credential inside the store.
                crate::toast::show_toast_on_window(
                    &window,
                    &i18n_f(
                        "Stored {} of {} imported credentials — check the secret backend",
                        &[&stored.to_string(), &total.to_string()],
                    ),
                    crate::toast::ToastType::Warning,
                );
            }
            Err(e) => {
                tracing::warn!(error = %e, "Could not store imported credentials");
                // Data-loss risk: the passwords now exist only in the import
                // file, so this is a dialog the user acknowledges, not a toast
                // that can be missed (gnome-hig.md, error feedback).
                alert::show_error(
                    &window,
                    &i18n("Passwords Not Saved"),
                    &i18n_f(
                        "The connections were imported, but their passwords could not be stored in the secret backend: {}. Check the backend in Settings, then delete the imported connections and import the file again.",
                        &[&e],
                    ),
                );
            }
        },
    );
}

#[cfg(test)]
mod import_toast_tests {
    use super::{ImportBackup, ImportUpdateReport, import_toast};
    use crate::toast::ToastType;

    fn r(applied: usize, skipped: usize) -> ImportUpdateReport {
        ImportUpdateReport {
            applied,
            skipped,
            backup: ImportBackup::None,
        }
    }

    #[test]
    fn the_toast_names_the_copy_taken_before_the_update() {
        let made = ImportUpdateReport {
            backup: ImportBackup::Created,
            ..r(1, 0)
        };
        let (msg, _) = import_toast(None, made);
        assert_eq!(
            msg,
            "Updated 1 saved connection. The connections from before the update are in connections.toml.pre-import-update.bak"
        );
        let kept = ImportUpdateReport {
            backup: ImportBackup::KeptOlder,
            ..r(2, 0)
        };
        let (msg, _) = import_toast(None, kept);
        assert!(msg.ends_with(
            "connections.toml.pre-import-update.bak still holds the connections from before an earlier update"
        ));
        // Nothing written, nothing to point at.
        let none_written = ImportUpdateReport {
            backup: ImportBackup::Created,
            ..r(0, 1)
        };
        let (msg, _) = import_toast(None, none_written);
        assert!(!msg.contains("pre-import-update"));
    }

    #[test]
    fn counts_in_the_toast_equal_what_was_written_and_skipped() {
        let (msg, kind) = import_toast(None, r(2, 0));
        assert_eq!(msg, "Updated 2 saved connections");
        assert_eq!(kind, ToastType::Success);
        let (msg, _) = import_toast(None, r(1, 0));
        assert_eq!(msg, "Updated 1 saved connection");
    }

    #[test]
    fn a_skipped_update_is_a_warning_and_is_counted() {
        let (msg, kind) = import_toast(None, r(0, 3));
        assert_eq!(
            msg,
            "3 updates skipped because the saved connection changed"
        );
        assert_eq!(kind, ToastType::Warning);
        let (msg, kind) = import_toast(Some("Imported 4 connections".into()), r(1, 1));
        assert_eq!(
            msg,
            "Imported 4 connections. Updated 1 saved connection. 1 update skipped because the saved connection changed"
        );
        assert_eq!(kind, ToastType::Warning);
    }

    #[test]
    fn an_import_without_updates_keeps_its_own_message() {
        let (msg, kind) = import_toast(Some("Imported 4 connections".into()), r(0, 0));
        assert_eq!(msg, "Imported 4 connections");
        assert_eq!(kind, ToastType::Success);
    }
}
