//! Edit dialogs for main window
//!
//! This module contains functions for editing connections and groups,
//! showing connection details, and quick connect dialog.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk4::prelude::*;
use gtk4::{Button, Label, Orientation, glib};
use libadwaita as adw;
use rustconn_core::models::PasswordSource;
use rustconn_core::sync::SyncMode;
use uuid::Uuid;

use super::MainWindow;
use super::edit_group::show_edit_group_dialog;
use crate::alert;
use crate::dialogs::ConnectionDialog;
use crate::embedded_rdp::{EmbeddedRdpWidget, RdpConfig as EmbeddedRdpConfig};
use crate::i18n::{i18n, i18n_f};
use crate::sidebar::ConnectionSidebar;
use crate::split_view::SplitViewBridge;
use crate::state::SharedAppState;
use crate::terminal::TerminalNotebook;

/// Type alias for shared sidebar reference
pub type SharedSidebar = Rc<ConnectionSidebar>;

/// Type alias for shared notebook reference
pub type SharedNotebook = Rc<TerminalNotebook>;

/// Type alias for shared split view reference
pub type SharedSplitView = Rc<SplitViewBridge>;

/// Edits the selected connection or group
pub fn edit_selected_connection(
    window: &gtk4::Window,
    state: &SharedAppState,
    sidebar: &SharedSidebar,
    notebook: &SharedNotebook,
    key_setup: &Rc<super::key_setup::KeySetupContext>,
) {
    // Get selected item using sidebar's method (works in both single and multi-selection modes)
    let Some(conn_item) = sidebar.get_selected_item() else {
        return;
    };

    let id_str = conn_item.id();
    let Ok(id) = Uuid::parse_str(&id_str) else {
        return;
    };

    if conn_item.is_group() {
        // Edit group - show simple rename dialog
        show_edit_group_dialog(window, state.clone(), sidebar.clone(), notebook.clone(), id);
    } else {
        edit_connection_by_id(window, state, sidebar, notebook, id, key_setup);
    }
}

/// Opens the connection editor for the connection with `id`.
///
/// Takes the id rather than reading the sidebar selection, so a session tab
/// can open the editor for its own connection whatever is selected in the
/// sidebar (issue #357). Does nothing when no connection has that id.
///
/// `key_setup` is the context "Set Up Key Authentication…" needs; it is only
/// used when the connection being edited is SSH (K4), via
/// [`super::key_setup::offers_editor_key_setup`].
pub fn edit_connection_by_id(
    window: &gtk4::Window,
    state: &SharedAppState,
    sidebar: &SharedSidebar,
    notebook: &SharedNotebook,
    id: Uuid,
    key_setup: &Rc<super::key_setup::KeySetupContext>,
) {
    let state_ref = state.borrow();
    let Some(conn) = state_ref.get_connection(id).cloned() else {
        return;
    };
    drop(state_ref);

    let dialog = ConnectionDialog::new(Some(&window.clone().upcast()), state.clone());
    dialog.setup_key_file_chooser(Some(&window.clone().upcast()));

    // Set available groups
    {
        let state_ref = state.borrow();
        let mut groups: Vec<_> = state_ref.list_groups_owned();
        groups.sort_by_key(|a| a.name.to_lowercase());
        dialog.set_groups(&groups);
    }

    // Set available connections for Jump Host (excluding self)
    {
        let state_ref = state.borrow();
        let connections: Vec<_> = state_ref
            .list_connections()
            .into_iter()
            .filter(|c| c.id != id)
            .cloned()
            .collect();
        dialog.set_connections(&connections);
        // The outermost bastion tier, so the ProxyJump row can name a
        // globally configured jump host rather than leaving it invisible
        // (issue #301).
        dialog.set_network_settings(state_ref.settings().network.clone());
    }

    // Populate variable dropdown with secret global variables
    // Must be before set_connection so variable selection works
    {
        let state_ref = state.borrow();
        let global_vars = state_ref.settings().global_variables.clone();
        dialog.set_global_variables(&global_vars);
    }

    dialog.set_connection(&conn);

    // "Set Up Key Authentication…" (K4): a second entry point to the same
    // flow the sidebar menu opens, for an already-saved SSH connection. Not
    // wired for any other protocol — the row stays disabled with its hint
    // subtitle.
    if super::key_setup::offers_editor_key_setup(&conn) {
        let ctx = Rc::clone(key_setup);
        dialog.connect_key_setup(move |apply| {
            super::key_setup::open_key_setup_for_editor(Rc::clone(&ctx), id, apply);
        });
    }

    // Check if connection belongs to an Import group → configure read-only synced fields
    {
        let state_ref = state.borrow();
        if let Some(group_id) = conn.group_id {
            // Walk up to root group to check sync_mode. A cycle of parents,
            // which the sidebar shows (see `tree_order`), has no root and ends
            // the walk at the first group seen twice.
            let mut seen = std::collections::HashSet::new();
            let mut current_id = Some(group_id);
            while let Some(gid) = current_id {
                if !seen.insert(gid) {
                    break;
                }
                if let Some(group) = state_ref.get_group(gid) {
                    if group.parent_id.is_none() {
                        // Root group found — check sync_mode
                        if group.sync_mode == SyncMode::Import {
                            dialog.configure_import_group_mode();
                        }
                        break;
                    }
                    current_id = group.parent_id;
                } else {
                    break;
                }
            }
        }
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
            groups.clone(),
            settings.secrets.clone(),
        );
        dialog.check_saved_password(&settings.secrets, &groups);
    }

    let state_clone = state.clone();
    let sidebar_clone = sidebar.clone();
    let window_clone = window.clone();
    // The pre-edit connection, needed to work out whether the edit moved the
    // credential's vault key.
    let old_conn = conn.clone();
    // Cloned so the `'static` save callback owns it, not the borrowed reference.
    let notebook = notebook.clone();
    dialog.run(move |result| {
        if let Some(dialog_result) = result {
            let updated_conn = dialog_result.connection;
            let password = dialog_result.password;

            let groups = state_clone.borrow().list_groups_owned();
            let cross_profile = updated_conn.password_source == PasswordSource::Vault
                && old_conn.chosen_vault_entry().is_none()
                && updated_conn.chosen_vault_entry().is_none()
                && rustconn_core::secret::resolve_secret_backend(&old_conn, &groups)
                    != rustconn_core::secret::resolve_secret_backend(&updated_conn, &groups);
            let transfer = cross_profile.then(|| {
                (
                    state_clone.borrow().settings().clone(),
                    old_conn.clone(),
                    updated_conn.clone(),
                    password.clone(),
                )
            });
            let state_clone = state_clone.clone();
            let old_conn = old_conn.clone();
            let window_clone = window_clone.clone();
            let sidebar_clone = sidebar_clone.clone();
            let notebook = notebook.clone();
            let commit = move |result: Result<Option<crate::vault_ops::PasswordCopy>, String>| {
                let receipt = match result {
                    Ok(receipt) => receipt,
                    Err(message) => {
                        alert::show_error(&window_clone, &i18n("Passwords Not Moved"), &message);
                        return;
                    }
                };
                let report_retained =
                    |message: &str, copy: Option<&crate::vault_ops::PasswordCopy>| {
                        let detail = copy.map_or_else(
                            || message.to_owned(),
                            |r| format!("{message}\n\n{}", r.retained_message()),
                        );
                        alert::show_error(
                            &window_clone,
                            &i18n("Error Updating Connection"),
                            &detail,
                        );
                    };
                let Ok(mut state_mut) = state_clone.try_borrow_mut() else {
                    report_retained(&i18n("Error Updating Connection"), receipt.as_ref());
                    return;
                };
                // Only a change to where the password lives voids the copy:
                // a connect stamping `last_connected` meanwhile does not.
                let groups_now = state_mut.list_groups_owned();
                if cross_profile
                    && !state_mut.get_connection(id).is_some_and(|current| {
                        crate::vault_ops::same_password_address(
                            state_mut.settings(),
                            &groups_now,
                            current,
                            &old_conn,
                        )
                    })
                {
                    drop(state_mut);
                    report_retained(&i18n("Passwords Not Moved"), receipt.as_ref());
                    return;
                }
                let password_source = updated_conn.password_source.clone();
                let new_conn = updated_conn.clone();

                // A route change this edit causes (the connection's own host or
                // jump host, or a bastion's host) is the user's own: record it
                // as the known route instead of asking at the next connect
                // (issue #515).
                let route_before = state_mut.remembered_route_snapshot();
                match state_mut.update_connection(id, updated_conn) {
                    Ok(()) => {
                        state_mut.absorb_local_route_change(&route_before);
                        crate::vault_ops::schedule_spa_key_move(&state_clone);
                        // SPA switched off: its vault entries are no longer used.
                        crate::vault_ops::remove_orphaned_spa_keys(
                            state_mut.settings(),
                            &old_conn,
                            &new_conn,
                        );
                        // Save password to vault if needed
                        if let Some(receipt) = receipt {
                            let exclusive = receipt.exclusive_after_edit(&state_mut);
                            crate::utils::spawn_blocking_with_callback(
                                move || receipt.finish(exclusive),
                                |warning| {
                                    if let Some(message) = warning {
                                        crate::toast::show_warning_toast_on_active_window(&message);
                                    }
                                },
                            );
                        } else if !cross_profile
                            && password_source == PasswordSource::Vault
                            && let Some(pwd) = password
                        {
                            crate::vault_ops::save_edited_password(
                                state_mut.settings(),
                                &state_mut.list_groups_owned(),
                                &old_conn,
                                &new_conn,
                                &pwd,
                                &state_mut.list_connections_owned(),
                            );
                        } else if !cross_profile && password_source == PasswordSource::Vault {
                            // No new password typed, so the existing entry has
                            // to follow the connection. The dialog can change
                            // the name, the group and the protocol in one save,
                            // and every one of those is part of the vault key
                            // (issue #263). When a password *was* typed the
                            // branch above already wrote it under the new key,
                            // so migrating on top of that would be redundant.
                            let settings = state_mut.settings().clone();
                            let groups: Vec<_> = state_mut.list_groups_owned();
                            let live = state_mut.list_connections_owned();
                            let old_conn = old_conn.clone();

                            crate::utils::spawn_blocking_with_callback(
                                move || {
                                    crate::state::migrate_vault_credential_for_edit(
                                        &settings, &groups, &groups, &old_conn, &new_conn, &live,
                                    )
                                },
                                |result: Result<(), String>| {
                                    if let Err(e) = result {
                                        tracing::warn!(
                                            error = %e,
                                            "Failed to migrate vault entry after edit"
                                        );
                                        crate::toast::show_error_toast_on_active_window(&i18n_f(
                                            "Failed to update vault entry: {}",
                                            &[&e],
                                        ));
                                    }
                                },
                            );
                        }

                        drop(state_mut);
                        // Defer sidebar reload to prevent UI freeze
                        let state = state_clone.clone();
                        let sidebar = sidebar_clone.clone();
                        let notebook = notebook.clone();
                        glib::idle_add_local_once(move || {
                            MainWindow::reload_sidebar_preserving_state(&state, &sidebar);
                            // The sidebar row re-resolves the icon, but an open tab applied
                            // it at creation — an edited icon would wait for a rebuild.
                            let _ = notebook.refresh_connection_icon(id);
                        });
                    }
                    Err(e) => {
                        drop(state_mut);
                        report_retained(&e, receipt.as_ref());
                    }
                }
            };
            if let Some((settings, old, new, password)) = transfer {
                crate::utils::spawn_blocking_with_callback(
                    move || {
                        crate::vault_ops::copy_connection_password(
                            &settings,
                            &groups,
                            &groups,
                            &old,
                            &new,
                            password.as_ref(),
                        )
                    },
                    commit,
                );
            } else {
                commit(Ok(None));
            }
        }
    });
}

/// Renames the selected connection or group with a simple inline dialog
pub fn rename_selected_item(
    window: &gtk4::Window,
    state: &SharedAppState,
    sidebar: &SharedSidebar,
    notebook: &SharedNotebook,
) {
    // Get selected item
    let Some(conn_item) = sidebar.get_selected_item() else {
        return;
    };

    let id_str = conn_item.id();
    let Ok(id) = Uuid::parse_str(&id_str) else {
        return;
    };

    let is_group = conn_item.is_group();
    let current_name = conn_item.name();

    // Create rename dialog with Adwaita
    let rename_dialog = adw::Dialog::builder()
        .title(if is_group {
            i18n("Rename Group")
        } else {
            i18n("Rename Connection")
        })
        .content_width(450)
        .build();

    let header = adw::HeaderBar::new();
    let save_btn = gtk4::Button::builder()
        .label(i18n("Rename"))
        .css_classes(["suggested-action"])
        .build();
    crate::dialogs::widgets::dialog_pack_action(&header, &save_btn);

    let content = gtk4::Box::new(Orientation::Vertical, 12);
    content.set_margin_top(12);
    content.set_margin_bottom(12);
    content.set_margin_start(12);
    content.set_margin_end(12);

    // Name entry using PreferencesGroup with EntryRow
    let name_group = adw::PreferencesGroup::new();
    let name_row = adw::EntryRow::builder()
        .title(i18n("Name"))
        .text(&current_name)
        .build();
    name_group.add(&name_row);
    content.append(&name_group);

    // Use ToolbarView for proper adw::Window layout
    let toolbar_view = adw::ToolbarView::new();
    toolbar_view.add_top_bar(&header);
    toolbar_view.set_content(Some(&content));
    rename_dialog.set_child(Some(&toolbar_view));

    // Save button
    let state_clone = state.clone();
    let sidebar_clone = sidebar.clone();
    let notebook_clone = Rc::clone(notebook);
    let window_clone = rename_dialog.clone();
    let name_row_clone = name_row.clone();
    save_btn.connect_clicked(move |_| {
        let new_name = name_row_clone.text().trim().to_string();
        if new_name.is_empty() {
            alert::show_validation_error(&window_clone, &i18n("Name cannot be empty"));
            return;
        }

        if new_name == current_name {
            window_clone.close();
            return;
        }

        if is_group {
            // Rename group — only check siblings under the same parent
            let state_ref = state_clone.borrow();
            let parent_id = state_ref.get_group(id).and_then(|g| g.parent_id);
            if state_ref.sibling_group_exists(&new_name, parent_id, Some(id)) {
                drop(state_ref);
                alert::show_validation_error(
                    &window_clone,
                    &i18n_f("Group with name '{}' already exists", &[&new_name]),
                );
                return;
            }
            drop(state_ref);

            if let Ok(mut state_mut) = state_clone.try_borrow_mut() {
                if let Some(existing) = state_mut.get_group(id).cloned() {
                    let old_name_val = existing.name.clone();
                    let mut updated = existing;
                    updated.name = new_name.clone();

                    // Capture old groups snapshot before update for vault migration
                    let old_groups_snapshot: Vec<rustconn_core::models::ConnectionGroup> =
                        if old_name_val == new_name {
                            Vec::new()
                        } else {
                            state_mut.list_groups_owned()
                        };

                    if let Err(e) = state_mut.update_group(id, updated) {
                        alert::show_error(&window_clone, &i18n("Error"), &e.clone());
                        return;
                    }

                    // Migrate vault entries if name changed (KeePass paths affected)
                    if old_name_val != new_name {
                        let new_groups: Vec<_> = state_mut.list_groups_owned();
                        let connections: Vec<_> = state_mut.list_connections_owned();
                        let settings = state_mut.settings().clone();
                        crate::state::migrate_vault_entries_on_group_change(
                            &settings,
                            &old_groups_snapshot,
                            &new_groups,
                            &connections,
                            id,
                        );
                    }
                }
                drop(state_mut);
                // Defer sidebar reload to prevent UI freeze
                let state = state_clone.clone();
                let sidebar = sidebar_clone.clone();
                let window = window_clone.clone();
                glib::idle_add_local_once(move || {
                    MainWindow::reload_sidebar_preserving_state(&state, &sidebar);
                    window.close();
                });
            }
        } else {
            // Rename connection
            if let Ok(mut state_mut) = state_clone.try_borrow_mut()
                && let Some(existing) = state_mut.get_connection(id).cloned()
            {
                let old_name = existing.name.clone();
                let mut updated = existing.clone();
                updated.name = new_name.clone();

                // Get data needed for credential rename before updating
                let password_source = updated.password_source.clone();
                let protocol = updated.protocol_config.protocol_type();
                let groups: Vec<rustconn_core::models::ConnectionGroup> =
                    state_mut.list_groups().iter().cloned().cloned().collect();
                let settings = state_mut.settings().clone();

                match state_mut.update_connection(id, updated.clone()) {
                    Ok(()) => {
                        let live = state_mut.list_connections_owned();
                        drop(state_mut);

                        // Open sessions of this connection keep their own copy of
                        // the name: a tab title and tooltip, and the title bar of
                        // a detached window (issue #236).
                        super::detach_actions::rename_open_sessions(&notebook_clone, id, &new_name);

                        // Rename credentials in secret backend if needed
                        match password_source {
                            rustconn_core::models::PasswordSource::Vault => {
                                // Vault — rename in configured backend
                                let updated_conn = updated;
                                let groups_clone = groups;
                                let settings_clone = settings;
                                let protocol_str = protocol.as_str().to_lowercase();

                                crate::utils::spawn_blocking_with_callback(
                                    move || {
                                        crate::state::rename_vault_credential(
                                            &settings_clone,
                                            &groups_clone,
                                            &updated_conn,
                                            &old_name,
                                            &protocol_str,
                                            &live,
                                        )
                                    },
                                    |result: Result<(), String>| {
                                        if let Err(e) = result {
                                            tracing::warn!("Failed to rename vault entry: {}", e);
                                            crate::toast::show_error_toast_on_active_window(
                                                &crate::i18n::i18n_f(
                                                    "Failed to rename vault entry: {}",
                                                    &[&e],
                                                ),
                                            );
                                        }
                                    },
                                );
                            }
                            rustconn_core::models::PasswordSource::Variable(_)
                            | rustconn_core::models::PasswordSource::Script(_)
                            | rustconn_core::models::PasswordSource::Prompt
                            | rustconn_core::models::PasswordSource::Inherit
                            | rustconn_core::models::PasswordSource::None => {
                                // No credentials stored
                            }
                        }

                        // Defer sidebar reload to prevent UI freeze
                        let state = state_clone.clone();
                        let sidebar = sidebar_clone.clone();
                        let window = window_clone.clone();
                        glib::idle_add_local_once(move || {
                            MainWindow::reload_sidebar_preserving_state(&state, &sidebar);
                            window.close();
                        });
                    }
                    Err(e) => {
                        alert::show_error(&window_clone, &i18n("Error"), &e);
                    }
                }
            }
        }
    });

    // Enter key triggers save
    let save_btn_clone = save_btn.clone();
    name_row.connect_entry_activated(move |_| {
        save_btn_clone.emit_clicked();
    });

    rename_dialog.present(Some(window));
    name_row.grab_focus();
}

/// Shows the quick connect dialog with protocol selection and template support
pub fn show_quick_connect_dialog(
    window: &gtk4::Window,
    notebook: SharedNotebook,
    split_view: SharedSplitView,
    sidebar: SharedSidebar,
    state: &SharedAppState,
    history: super::types::SharedQuickConnectHistory,
) {
    show_quick_connect_dialog_with_state(
        window,
        notebook,
        split_view,
        sidebar,
        Some(state),
        history,
        None,
    );
}

/// The protocols of Quick Connect's protocol dropdown, in its order.
const QUICK_CONNECT_PROTOCOLS: [rustconn_core::models::ProtocolType; 4] = [
    rustconn_core::models::ProtocolType::Ssh,
    rustconn_core::models::ProtocolType::Rdp,
    rustconn_core::models::ProtocolType::Vnc,
    rustconn_core::models::ProtocolType::Telnet,
];

/// Parameters for a quick connect session
struct QuickConnectParams {
    host: String,
    port: u16,
    username: Option<String>,
    password: Option<secrecy::SecretString>,
}

/// Starts a quick Telnet connection, returning its session unless the client
/// is missing and the user was sent to install it.
fn start_quick_telnet(
    notebook: &SharedNotebook,
    state: Option<&SharedAppState>,
    params: &QuickConnectParams,
    terminal_settings: &rustconn_core::config::TerminalSettings,
) -> Option<Uuid> {
    // A quick connection has no sidebar row or history record. If telnet is
    // missing, show the same prompt as the saved-connection path before
    // creating a tab that would only carry the spawn failure. The dialog is
    // parented to the main window, not the quick-connect dialog, which closes
    // right after this returns. No dialog means the old spawn failure.
    if !rustconn_core::which::is_available("telnet")
        && crate::dialogs::present_missing_client(notebook.widget(), "telnet")
    {
        return None;
    }

    let session_id = notebook.create_terminal_tab_with_settings(
        Uuid::nil(),
        &format!("Quick: {}", params.host),
        "telnet",
        None,
        terminal_settings,
        None,
        &[],
    );
    // A quick connection has no rules of its own, but the built-in and global
    // rules apply to it like to any other connection (issue #343).
    if let Some(state) = state {
        super::protocols::apply_highlight_rules(state, notebook, session_id, &[]);
    }
    notebook.spawn_telnet(
        session_id,
        &params.host,
        params.port,
        &[],
        rustconn_core::models::BackspaceSends::Automatic,
        rustconn_core::models::DeleteSends::Automatic,
    );
    Some(session_id)
}

/// Starts a quick SSH connection
fn start_quick_ssh(
    notebook: &SharedNotebook,
    state: Option<&SharedAppState>,
    params: &QuickConnectParams,
    terminal_settings: &rustconn_core::config::TerminalSettings,
) -> Option<Uuid> {
    let session_id = notebook.create_terminal_tab_with_settings(
        Uuid::nil(),
        &format!("Quick: {}", params.host),
        "ssh",
        None,
        terminal_settings,
        None,
        &[],
    );
    // Built-in and global highlight rules, as for any connection (issue #343).
    if let Some(state) = state {
        super::protocols::apply_highlight_rules(state, notebook, session_id, &[]);
    }
    notebook.spawn_ssh(
        session_id,
        &params.host,
        params.port,
        params.username.as_deref(),
        None,
        &[],
        false,
        None,
        None,
        None,
        false,
    );
    Some(session_id)
}

/// Starts a quick RDP connection
fn start_quick_rdp(
    notebook: &SharedNotebook,
    split_view: &SharedSplitView,
    sidebar: &SharedSidebar,
    params: &QuickConnectParams,
) -> Option<Uuid> {
    let embedded_widget = EmbeddedRdpWidget::new();

    let mut embedded_config = EmbeddedRdpConfig::new(&params.host)
        .with_port(params.port)
        .with_resolution(1920, 1080)
        .with_clipboard(true);

    if let Some(ref user) = params.username {
        embedded_config = embedded_config.with_username(user);
    }

    if let Some(ref pass) = params.password {
        use secrecy::ExposeSecret;
        embedded_config = embedded_config.with_password(pass.expose_secret());
    }

    let embedded_widget = Rc::new(embedded_widget);
    let session_id = Uuid::new_v4();

    // Connect state change callback
    let notebook_for_state = notebook.clone();
    let sidebar_for_state = sidebar.clone();
    let connection_id = Uuid::nil();
    embedded_widget.connect_state_changed(move |rdp_state| match rdp_state {
        // The quit ended the session: leave the tab and the sidebar row alone.
        crate::embedded_rdp::RdpConnectionState::Disconnected
        | crate::embedded_rdp::RdpConnectionState::Error
            if crate::shutdown::ignores_session_ends() =>
        {
            notebook_for_state.stop_recording(session_id);
        }
        crate::embedded_rdp::RdpConnectionState::Disconnected => {
            notebook_for_state.stop_recording(session_id);
            notebook_for_state.mark_tab_disconnected(session_id);
            sidebar_for_state.decrement_session_count(
                &connection_id.to_string(),
                session_id,
                false,
            );
        }
        crate::embedded_rdp::RdpConnectionState::Connected => {
            notebook_for_state.mark_tab_connected(session_id);
        }
        // A quick connection keeps its tab when it fails: mark it, as an
        // ended one is.
        crate::embedded_rdp::RdpConnectionState::Error => {
            notebook_for_state.mark_tab_disconnected(session_id);
        }
        crate::embedded_rdp::RdpConnectionState::Connecting => {}
    });

    // Connect reconnect callback
    let widget_for_reconnect = embedded_widget.clone();
    embedded_widget.connect_reconnect(move || {
        if let Err(e) = widget_for_reconnect.reconnect() {
            tracing::error!("RDP reconnect failed: {}", e);
        }
    });

    // Start connection
    let connect_failed = embedded_widget.connect(&embedded_config).is_err_and(|e| {
        tracing::error!("RDP connection failed for '{}': {}", params.host, e);
        true
    });

    notebook.add_embedded_rdp_tab(
        session_id,
        Uuid::nil(),
        &format!("Quick: {}", params.host),
        embedded_widget,
    );
    if connect_failed {
        // The tab stays: mark it failed, as every ended session is.
        notebook.mark_tab_disconnected(session_id);
    }

    // Show notebook for RDP session
    split_view.widget().set_visible(false);
    split_view.widget().set_vexpand(false);
    notebook.widget().set_vexpand(true);
    notebook.show_tab_view_content();
    Some(session_id)
}

/// Starts a quick VNC connection
fn start_quick_vnc(
    notebook: &SharedNotebook,
    split_view: &SharedSplitView,
    sidebar: &SharedSidebar,
    params: &QuickConnectParams,
) -> Option<Uuid> {
    let session_id = notebook.create_vnc_session_tab_with_host(
        Uuid::nil(),
        &format!("Quick: {}", params.host),
        &params.host,
    );

    // Get the VNC widget and initiate connection
    if let Some(vnc_widget) = notebook.get_vnc_widget(session_id) {
        let vnc_config = rustconn_core::models::VncConfig::default();

        // Connect state change callback
        let notebook_for_state = notebook.clone();
        let sidebar_for_state = sidebar.clone();
        let connection_id = Uuid::nil();
        vnc_widget.connect_state_changed(move |vnc_state| {
            // The quit ended the session: leave the tab and the sidebar row alone.
            if matches!(
                vnc_state,
                crate::session::SessionState::Disconnected | crate::session::SessionState::Error(_)
            ) && crate::shutdown::ignores_session_ends()
            {
                notebook_for_state.stop_recording(session_id);
            } else if vnc_state == crate::session::SessionState::Disconnected {
                notebook_for_state.stop_recording(session_id);
                notebook_for_state.mark_tab_disconnected(session_id);
                sidebar_for_state.decrement_session_count(
                    &connection_id.to_string(),
                    session_id,
                    false,
                );
            } else if vnc_state == crate::session::SessionState::Connected {
                notebook_for_state.mark_tab_connected(session_id);
            } else if matches!(vnc_state, crate::session::SessionState::Error(_)) {
                // A quick connection keeps its tab when it fails: mark it, as
                // an ended one is.
                notebook_for_state.mark_tab_disconnected(session_id);
            }
        });

        // Connect reconnect callback
        let widget_for_reconnect = vnc_widget.clone();
        vnc_widget.connect_reconnect(move || {
            if let Err(e) = widget_for_reconnect.reconnect() {
                tracing::error!("VNC reconnect failed: {}", e);
            }
        });

        // Initiate connection with password if provided
        let pw_exposed = params.password.as_ref().map(|s| {
            use secrecy::ExposeSecret;
            zeroize::Zeroizing::new(s.expose_secret().to_string())
        });
        if let Err(e) = vnc_widget.connect_with_config(
            &params.host,
            params.port,
            pw_exposed.as_ref().map(|z| z.as_str()),
            &vnc_config,
            rustconn_core::vnc_client::VncTransport::Direct,
        ) {
            tracing::error!("Failed to connect VNC session '{}': {}", params.host, e);
            // The tab stays: mark it failed, as every ended session is.
            notebook.mark_tab_disconnected(session_id);
        }
    }

    // Show notebook for VNC session
    split_view.widget().set_visible(false);
    split_view.widget().set_vexpand(false);
    notebook.widget().set_vexpand(true);
    notebook.show_tab_view_content();
    Some(session_id)
}

/// Shows the quick connect dialog with optional state for template access.
///
/// `prefill` is a link the dialog is filled in from (issue #487); the user
/// still has to press Connect.
pub fn show_quick_connect_dialog_with_state(
    window: &gtk4::Window,
    notebook: SharedNotebook,
    split_view: SharedSplitView,
    sidebar: SharedSidebar,
    state: Option<&SharedAppState>,
    history: super::types::SharedQuickConnectHistory,
    prefill: Option<&rustconn_core::connection_link::ConnectionLink>,
) {
    // Collect templates if state is available
    let templates: Vec<rustconn_core::models::ConnectionTemplate> = state
        .map(|s| {
            let state_ref = s.borrow();
            state_ref.get_all_templates()
        })
        .unwrap_or_default();

    // Create a quick connect window with Adwaita
    let quick_dialog = adw::Dialog::builder()
        .title(i18n("Quick Connect"))
        .content_width(450)
        .build();

    // Header bar with Connect icon and standard window buttons (GNOME HIG)
    let header = adw::HeaderBar::new();
    let connect_btn = Button::from_icon_name("go-next-symbolic");
    connect_btn.set_tooltip_text(Some(&i18n("Connect")));
    connect_btn.update_property(&[gtk4::accessible::Property::Label(&i18n("Connect"))]);
    connect_btn.add_css_class("suggested-action");
    crate::dialogs::widgets::dialog_pack_action(&header, &connect_btn);

    // Main content
    let content = gtk4::Box::new(Orientation::Vertical, 12);
    content.set_margin_top(12);
    content.set_margin_bottom(12);
    content.set_margin_start(12);
    content.set_margin_end(12);

    // Info label
    let info_label = Label::new(Some(&i18n("⚠ This connection will not be saved")));
    info_label.add_css_class("dim-label");
    content.append(&info_label);

    // Connection settings group
    let settings_group = adw::PreferencesGroup::new();

    // Template row (if templates available)
    let template_dropdown: Option<gtk4::DropDown> = if templates.is_empty() {
        None
    } else {
        let mut template_names: Vec<String> = vec![i18n("(None)")];
        template_names.extend(templates.iter().map(|t| t.name.clone()));
        let template_strings: Vec<&str> = template_names.iter().map(String::as_str).collect();
        let template_list = gtk4::StringList::new(&template_strings);

        let dropdown = gtk4::DropDown::builder()
            .model(&template_list)
            .valign(gtk4::Align::Center)
            .build();
        dropdown.set_selected(0);

        let template_row = adw::ActionRow::builder().title(i18n("Template")).build();
        template_row.add_suffix(&dropdown);
        settings_group.add(&template_row);

        Some(dropdown)
    };

    // Protocol dropdown
    let protocol_list = gtk4::StringList::new(&["SSH", "RDP", "VNC", "Telnet"]);
    let protocol_dropdown = gtk4::DropDown::builder()
        .model(&protocol_list)
        .valign(gtk4::Align::Center)
        .build();
    protocol_dropdown.set_selected(0);
    let protocol_row = adw::ActionRow::builder().title(i18n("Protocol")).build();
    protocol_row.add_suffix(&protocol_dropdown);
    settings_group.add(&protocol_row);

    // Host entry — AdwEntryRow so the title is the floating label, matching the
    // connection editor and name dialog (HIG), instead of a bare GtkEntry stuck
    // in an ActionRow suffix.
    let host_entry = adw::EntryRow::builder()
        .title(i18n("Host"))
        .activates_default(true)
        .build();
    settings_group.add(&host_entry);
    // Focus the Host field on open so keyboard and AT users land on the first
    // editable field instead of nothing (the name dialog does the same).
    let host_entry_for_focus = host_entry.clone();

    // Port — AdwSpinRow (title + inline spinner).
    let port_adj = gtk4::Adjustment::new(22.0, 1.0, 65535.0, 1.0, 10.0, 0.0);
    let port_spin = adw::SpinRow::builder()
        .title(i18n("Port"))
        .adjustment(&port_adj)
        .climb_rate(1.0)
        .digits(0)
        .build();
    settings_group.add(&port_spin);

    // Username — AdwEntryRow.
    let user_entry = adw::EntryRow::builder()
        .title(i18n("Username"))
        .activates_default(true)
        .build();
    settings_group.add(&user_entry);

    // Password — AdwPasswordEntryRow (floating title + reveal icon built in).
    let password_entry = adw::PasswordEntryRow::builder()
        .title(i18n("Password"))
        .activates_default(true)
        .build();
    settings_group.add(&password_entry);

    content.append(&settings_group);

    // --- History section (runtime only, shown if history is non-empty) ---
    let history_group = adw::PreferencesGroup::builder()
        .title(i18n("Recent"))
        .build();
    let history_listbox = gtk4::ListBox::builder()
        .selection_mode(gtk4::SelectionMode::Single)
        .css_classes(vec!["boxed-list".to_string()])
        .build();
    history_group.add(&history_listbox);
    content.append(&history_group);

    // Populate history list
    {
        let hist = history.borrow();
        if hist.is_empty() {
            history_group.set_visible(false);
        } else {
            for entry in hist.iter() {
                let row = adw::ActionRow::builder()
                    .title(glib::markup_escape_text(&entry.display_string()))
                    .activatable(true)
                    .build();
                row.add_prefix(&gtk4::Image::from_icon_name("go-jump-symbolic"));
                history_listbox.append(&row);
            }
        }
    }

    // Connect history row activation to fill fields
    let history_for_activate = history.clone();
    let host_entry_for_hist = host_entry.clone();
    let port_spin_for_hist = port_spin.clone();
    let user_entry_for_hist = user_entry.clone();
    let protocol_dd_for_hist = protocol_dropdown.clone();
    history_listbox.connect_row_activated(move |_, row| {
        let index = row.index();
        if index < 0 {
            return;
        }
        let hist = history_for_activate.borrow();
        if let Some(entry) = hist.get(index as usize) {
            protocol_dd_for_hist.set_selected(entry.protocol_index);
            host_entry_for_hist.set_text(&entry.host);
            port_spin_for_hist.set_value(f64::from(entry.port));
            if let Some(ref user) = entry.username {
                user_entry_for_hist.set_text(user);
            } else {
                user_entry_for_hist.set_text("");
            }
        }
    });

    // Filter history when host entry text changes
    let history_for_filter = history.clone();
    let history_listbox_for_filter = history_listbox.clone();
    let history_group_for_filter = history_group.clone();
    host_entry.connect_changed(move |entry| {
        let filter_text = entry.text().to_string().to_lowercase();
        let hist = history_for_filter.borrow();
        if hist.is_empty() {
            history_group_for_filter.set_visible(false);
            return;
        }
        let mut any_visible = false;
        let mut idx = 0i32;
        while let Some(row) = history_listbox_for_filter.row_at_index(idx) {
            if let Some(entry) = hist.get(idx as usize) {
                let visible = filter_text.is_empty()
                    || entry.host.to_lowercase().contains(&filter_text)
                    || entry
                        .username
                        .as_ref()
                        .is_some_and(|u| u.to_lowercase().contains(&filter_text));
                row.set_visible(visible);
                if visible {
                    any_visible = true;
                }
            }
            idx += 1;
        }
        history_group_for_filter.set_visible(any_visible);
    });

    // Use ToolbarView for proper adw::Window layout
    let toolbar_view = adw::ToolbarView::new();
    toolbar_view.add_top_bar(&header);
    toolbar_view.set_content(Some(&content));
    quick_dialog.set_child(Some(&toolbar_view));

    // Track if port was manually changed
    let port_manually_changed = Rc::new(RefCell::new(false));

    // Connect port spin value-changed to track manual changes
    let port_manually_changed_clone = port_manually_changed.clone();
    port_spin.connect_value_notify(move |_| {
        *port_manually_changed_clone.borrow_mut() = true;
    });

    // Connect template selection to fill fields
    if let Some(ref template_dd) = template_dropdown {
        let templates_clone = templates.clone();
        let protocol_dd = protocol_dropdown.clone();
        let host_entry_clone = host_entry.clone();
        let port_spin_clone = port_spin.clone();
        let user_entry_clone = user_entry.clone();
        let port_manually_changed_for_template = Rc::new(RefCell::new(false));

        template_dd.connect_selected_notify(move |dropdown| {
            let selected = dropdown.selected();
            if selected == 0 {
                // "None" selected - clear fields
                return;
            }

            // Get template (index - 1 because of "None" option)
            if let Some(template) = templates_clone.get(selected as usize - 1) {
                // Set protocol
                let protocol_idx = match template.protocol {
                    rustconn_core::models::ProtocolType::Ssh => 0,
                    rustconn_core::models::ProtocolType::Rdp => 1,
                    rustconn_core::models::ProtocolType::Vnc => 2,
                    rustconn_core::models::ProtocolType::Telnet => 3,
                    _ => 0,
                };
                protocol_dd.set_selected(protocol_idx);

                // Set host if not empty
                if !template.host.is_empty() {
                    host_entry_clone.set_text(&template.host);
                }

                // Set port
                *port_manually_changed_for_template.borrow_mut() = false;
                port_spin_clone.set_value(f64::from(template.port));

                // Set username if present
                if let Some(username) = &template.username {
                    user_entry_clone.set_text(username);
                }
            }
        });
    }

    // Connect protocol change to port update
    let port_spin_clone = port_spin.clone();
    let port_manually_changed_clone = port_manually_changed;
    protocol_dropdown.connect_selected_notify(move |dropdown| {
        // Only update port if it wasn't manually changed
        if !*port_manually_changed_clone.borrow() {
            let default_port = match dropdown.selected() {
                1 => 3389.0, // RDP
                2 => 5900.0, // VNC
                3 => 23.0,   // Telnet
                _ => 22.0,   // SSH (0) and any other value
            };
            port_spin_clone.set_value(default_port);
        }
        // Reset the flag after protocol change so next protocol change updates port
        *port_manually_changed_clone.borrow_mut() = false;
    });

    // A link (issue #487) fills the form in for the user to check, and nothing
    // connects until Connect is pressed. After the protocol handler above, so
    // the link's port replaces the default that picking the protocol sets. A
    // password is never in a link: the field stays empty.
    if let Some(link) = prefill {
        let index = QUICK_CONNECT_PROTOCOLS
            .iter()
            .position(|protocol| *protocol == link.protocol())
            .unwrap_or_default();
        protocol_dropdown.set_selected(index as u32);
        host_entry.set_text(link.host());
        port_spin.set_value(f64::from(link.port()));
        user_entry.set_text(link.username().unwrap_or_default());
    }

    // Connect quick connect button
    let window_clone = quick_dialog.clone();
    let host_clone = host_entry;
    let port_clone = port_spin;
    let user_clone = user_entry;
    let password_clone = password_entry;
    let protocol_clone = protocol_dropdown;
    // Clone state for use in closure
    let state_for_connect = state.cloned();
    let history_for_connect = history;
    connect_btn.connect_clicked(move |_| {
        let host = host_clone.text().to_string();
        if host.trim().is_empty() {
            return;
        }

        // Get terminal settings from state if available
        let terminal_settings = state_for_connect
            .as_ref()
            .and_then(|s| s.try_borrow().ok())
            .map(|s| s.settings().terminal.clone())
            .unwrap_or_default();

        #[expect(
            clippy::cast_sign_loss,
            reason = "value is non-negative by construction in this code path"
        )]
        let port = port_clone.value() as u16;
        let username = {
            let text = user_clone.text();
            if text.trim().is_empty() {
                None
            } else {
                Some(text.to_string())
            }
        };
        let password = {
            let text = password_clone.text();
            if text.trim().is_empty() {
                None
            } else {
                Some(secrecy::SecretString::from(text.to_string()))
            }
        };

        // Save to runtime history (and persist to settings if state is available)
        let protocol_idx = protocol_clone.selected();
        let history_entry = super::types::QuickConnectHistoryEntry::new(
            protocol_idx,
            host.clone(),
            port,
            username.clone(),
        );
        super::types::add_to_quick_connect_history(&history_for_connect, history_entry);
        if let Some(state) = state_for_connect.as_ref() {
            super::types::persist_quick_connect_history(&history_for_connect, state);
        }

        let params = QuickConnectParams {
            host,
            port,
            username,
            password,
        };

        let state = state_for_connect.as_ref();
        let session = match protocol_idx {
            0 => start_quick_ssh(&notebook, state, &params, &terminal_settings),
            1 => start_quick_rdp(&notebook, &split_view, &sidebar, &params),
            2 => start_quick_vnc(&notebook, &split_view, &sidebar, &params),
            3 => start_quick_telnet(&notebook, state, &params, &terminal_settings),
            _ => start_quick_ssh(&notebook, state, &params, &terminal_settings),
        };
        // So a link to the same endpoint focuses this tab (issue #487).
        if let Some(session_id) = session {
            let protocol = QUICK_CONNECT_PROTOCOLS
                .get(protocol_idx as usize)
                .copied()
                .unwrap_or(rustconn_core::models::ProtocolType::Ssh);
            super::types::record_quick_session(session_id, protocol, &params.host, params.port);
        }

        window_clone.close();
    });

    // Enter in any of the text fields activates the default (Connect), the
    // standard dialog behaviour; the Connect handler already no-ops on an empty
    // host, so Enter with nothing typed does nothing.
    quick_dialog.set_default_widget(Some(&connect_btn));

    quick_dialog.present(Some(window));
    host_entry_for_focus.grab_focus();
}
