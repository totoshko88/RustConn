//! Connection-related window actions (new, import, export, settings, quick connect)
//!
//! Extracted from `window/mod.rs` to reduce module complexity.

use super::*;

impl MainWindow {
    pub(crate) fn setup_connection_actions(
        &self,
        window: &adw::ApplicationWindow,
        state: &SharedAppState,
        sidebar: &SharedSidebar,
        notebook: &SharedNotebook,
    ) {
        // New connection action — opens Connection Wizard (Ctrl+N)
        let new_conn_action = gio::SimpleAction::new("new-connection", None);
        let window_weak = window.downgrade();
        let state_clone = state.clone();
        let sidebar_clone = sidebar.clone();
        let toast_clone = self.toast_overlay.clone();
        new_conn_action.connect_activate(move |_, _| {
            if let Some(win) = window_weak.upgrade() {
                Self::show_connection_wizard(
                    win.upcast_ref(),
                    state_clone.clone(),
                    sidebar_clone.clone(),
                    toast_clone.clone(),
                );
            }
        });
        window.add_action(&new_conn_action);

        // New connection advanced — opens full ConnectionDialog directly
        let new_conn_advanced_action = gio::SimpleAction::new("new-connection-advanced", None);
        let window_weak = window.downgrade();
        let state_clone = state.clone();
        let sidebar_clone = sidebar.clone();
        new_conn_advanced_action.connect_activate(move |_, _| {
            if let Some(win) = window_weak.upgrade() {
                Self::show_new_connection_dialog(&win, state_clone.clone(), sidebar_clone.clone());
            }
        });
        window.add_action(&new_conn_advanced_action);

        // New connection from a vault entry: the full dialog, filled in from
        // the entry the user picks (in the selected group, if one is).
        let new_conn_vault_action = gio::SimpleAction::new("new-connection-from-vault", None);
        let window_weak = window.downgrade();
        let state_clone = state.clone();
        let sidebar_clone = sidebar.clone();
        new_conn_vault_action.connect_activate(move |_, _| {
            if let Some(win) = window_weak.upgrade() {
                let group_id = sidebar_clone
                    .get_selected_item()
                    .and_then(|item| uuid::Uuid::parse_str(&item.id()).ok())
                    .filter(|id| state_clone.borrow().get_group(*id).is_some());
                connection_dialogs::show_new_connection_from_vault_entry(
                    win.upcast_ref(),
                    state_clone.clone(),
                    sidebar_clone.clone(),
                    group_id,
                );
            }
        });
        window.add_action(&new_conn_vault_action);
        // Hidden from the menus until a backend can list entries; kept up to
        // date by `win.recheck-secret-backend` after a settings save.
        crate::vault_ops::refresh_vault_entry_action(window, &state.borrow().settings().secrets);

        // New connection in group action (pre-selects the currently selected group)
        let new_conn_in_group_action = gio::SimpleAction::new("new-connection-in-group", None);
        let window_weak = window.downgrade();
        let state_clone = state.clone();
        let sidebar_clone = sidebar.clone();
        new_conn_in_group_action.connect_activate(move |_, _| {
            if let Some(win) = window_weak.upgrade() {
                if let Some(item) = sidebar_clone.get_selected_item()
                    && let Ok(group_id) = uuid::Uuid::parse_str(&item.id())
                {
                    connection_dialogs::show_new_connection_dialog_in_group(
                        win.upcast_ref(),
                        state_clone.clone(),
                        sidebar_clone.clone(),
                        group_id,
                    );
                    return;
                }
                // Fallback: open without group pre-selection
                connection_dialogs::show_new_connection_dialog(
                    win.upcast_ref(),
                    state_clone.clone(),
                    sidebar_clone.clone(),
                );
            }
        });
        window.add_action(&new_conn_in_group_action);

        // New subgroup: the new-group dialog with the selected group as parent
        let new_subgroup_action = gio::SimpleAction::new("new-subgroup", None);
        let window_weak = window.downgrade();
        let state_clone = state.clone();
        let sidebar_clone = sidebar.clone();
        new_subgroup_action.connect_activate(move |_, _| {
            let Some(win) = window_weak.upgrade() else {
                return;
            };
            // Not a group (or nothing selected): the dialog opens at root level.
            let parent_id = sidebar_clone
                .get_selected_item()
                .and_then(|item| uuid::Uuid::parse_str(&item.id()).ok());
            connection_dialogs::show_new_group_dialog_with_parent(
                win.upcast_ref(),
                state_clone.clone(),
                sidebar_clone.clone(),
                parent_id,
            );
        });
        window.add_action(&new_subgroup_action);

        // Connect all connections in a group (including nested subgroups)
        let connect_all_action = gio::SimpleAction::new("connect-all-in-group", None);
        let state_clone = state.clone();
        let sidebar_clone = sidebar.clone();
        let notebook_clone = self.terminal_notebook.clone();
        let split_view_clone = self.split_view.clone();
        let monitoring_clone = self.monitoring.clone();
        let activity_clone_all = self.activity_coordinator.clone();
        connect_all_action.connect_activate(move |_, _| {
            let Some(item) = sidebar_clone.get_selected_item() else {
                return;
            };
            if !item.is_group() {
                return;
            }
            let Ok(group_id) = uuid::Uuid::parse_str(&item.id()) else {
                return;
            };
            // Collect all descendant group IDs (including the selected group itself)
            let conn_ids: Vec<uuid::Uuid> = {
                let Ok(state_ref) = state_clone.try_borrow() else {
                    return;
                };
                let groups = state_ref.list_groups();
                let mut descendant_ids = std::collections::HashSet::new();
                descendant_ids.insert(group_id);
                let mut to_process = vec![group_id];
                while let Some(current) = to_process.pop() {
                    for g in &groups {
                        if g.parent_id == Some(current) && descendant_ids.insert(g.id) {
                            to_process.push(g.id);
                        }
                    }
                }
                state_ref
                    .list_connections()
                    .into_iter()
                    .filter(|c| c.group_id.is_some_and(|gid| descendant_ids.contains(&gid)))
                    .map(|c| c.id)
                    .collect()
            };
            for conn_id in conn_ids {
                Self::start_connection_with_credential_resolution(
                    state_clone.clone(),
                    notebook_clone.clone(),
                    split_view_clone.clone(),
                    sidebar_clone.clone(),
                    monitoring_clone.clone(),
                    conn_id,
                    Some(activity_clone_all.clone()),
                );
            }
        });
        window.add_action(&connect_all_action);

        // Refresh Credentials and Reconnect: drop every cached copy of the
        // connection's credentials, then connect through the normal credential
        // resolution (vault unlock flow included). The saved connection is not
        // changed. Target: the connection id as a string.
        let refresh_action = gio::SimpleAction::new(
            "refresh-credentials-reconnect",
            Some(glib::VariantTy::STRING),
        );
        let state_clone = state.clone();
        let notebook_clone = self.terminal_notebook.clone();
        let split_view_clone = self.split_view.clone();
        let sidebar_clone = sidebar.clone();
        let monitoring_clone = self.monitoring.clone();
        let activity_clone_refresh = self.activity_coordinator.clone();
        refresh_action.connect_activate(move |_, param| {
            if let Some(param) = param
                && let Some(id_str) = param.get::<String>()
                && let Ok(conn_id) = Uuid::parse_str(&id_str)
            {
                // Only the fact is logged: never a user name, secret or vault key.
                tracing::info!(%conn_id, "Refreshing credentials and reconnecting");
                crate::state::forget_cached_credentials(&state_clone, conn_id);
                sidebar_clone.update_connection_status(&conn_id.to_string(), "connecting");
                Self::start_connection_with_credential_resolution(
                    state_clone.clone(),
                    notebook_clone.clone(),
                    split_view_clone.clone(),
                    sidebar_clone.clone(),
                    monitoring_clone.clone(),
                    conn_id,
                    Some(activity_clone_refresh.clone()),
                );
            }
        });
        window.add_action(&refresh_action);

        // Diagnose Connection: opens the diagnostics dialog for a connection.
        // Every entry point (context menu, tab menu, Connection Details) runs
        // this one action with the connection id as a string.
        let diagnose_action =
            gio::SimpleAction::new("diagnose-connection", Some(glib::VariantTy::STRING));
        let window_weak = window.downgrade();
        let state_clone = state.clone();
        diagnose_action.connect_activate(move |_, param| {
            let Some(win) = window_weak.upgrade() else {
                return;
            };
            let Some(conn_id) = param
                .and_then(glib::Variant::get::<String>)
                .and_then(|s| Uuid::parse_str(&s).ok())
            else {
                return;
            };
            let handler: crate::dialogs::DiagnosticsActionHandler = {
                let win = win.downgrade();
                let state = state_clone.clone();
                Rc::new(move |action| {
                    let Some(win) = win.upgrade() else {
                        return;
                    };
                    match action {
                        rustconn_core::diagnostics::RecommendedAction::UnlockVault => {
                            crate::secret_lock::present_unlock(&win, &state, None);
                        }
                        rustconn_core::diagnostics::RecommendedAction::EditConnection(_) => {
                            let _ = gtk4::prelude::WidgetExt::activate_action(
                                &win,
                                "win.edit-connection-by-id",
                                Some(&conn_id.to_string().to_variant()),
                            );
                        }
                        _ => {}
                    }
                })
            };
            crate::dialogs::present_diagnostics(&win, &state_clone, conn_id, Some(handler));
        });
        window.add_action(&diagnose_action);

        // Sync Now action — exports Master groups, imports Import groups
        let sync_now_action = gio::SimpleAction::new("sync-now", None);
        let state_clone = state.clone();
        let sidebar_clone = sidebar.clone();
        let toast_clone = self.toast_overlay.clone();
        let sync_banner = self.sync_banner.clone();
        sync_now_action.connect_activate(move |_, _| {
            let Some(item) = sidebar_clone.get_selected_item() else {
                return;
            };
            if !item.is_group() {
                return;
            }
            let Ok(group_id) = uuid::Uuid::parse_str(&item.id()) else {
                return;
            };

            // Walk up to root group to find the sync-enabled ancestor. A cycle
            // of parents, which the sidebar shows (see `tree_order`), has no
            // root: the selected group is used, as when a parent is missing.
            let root_group_id = {
                let Ok(state_ref) = state_clone.try_borrow() else {
                    return;
                };
                let groups = state_ref.list_groups();
                let mut seen = std::collections::HashSet::new();
                let mut current_id = group_id;
                loop {
                    if !seen.insert(current_id) {
                        break group_id;
                    }
                    if let Some(group) = groups.iter().find(|g| g.id == current_id) {
                        if group.parent_id.is_none() {
                            break current_id;
                        }
                        if let Some(pid) = group.parent_id {
                            current_id = pid;
                        } else {
                            break current_id;
                        }
                    } else {
                        break group_id;
                    }
                }
            };

            match state_clone.try_borrow_mut() {
                Ok(mut state_mut) => {
                    match state_mut.sync_now_group(root_group_id) {
                        Ok(report) => {
                            let msg = crate::i18n::i18n_f(
                                "Synced '{}': +{} connections, ~{} updated, -{} removed",
                                &[
                                    &report.group_name,
                                    &report.connections_added.to_string(),
                                    &report.connections_updated.to_string(),
                                    &report.connections_removed.to_string(),
                                ],
                            );
                            toast_clone.show_success(&msg);
                            // Successful sync clears the persistent failure banner
                            sync_banner.set_revealed(false);
                            // Reload sidebar to reflect changes
                            drop(state_mut);
                            Self::reload_sidebar_preserving_state(&state_clone, &sidebar_clone);
                        }
                        Err(e) => {
                            let error_str = e.clone();
                            let msg = if error_str.contains("not configured")
                                && rustconn_core::flatpak::is_flatpak()
                            {
                                crate::i18n::i18n(
                                    "Sync directory is not configured. In Flatpak, grant filesystem access first: flatpak override --user --filesystem=/path/to/sync io.github.totoshko88.RustConn",
                                )
                            } else if error_str.contains("not writable")
                                && rustconn_core::flatpak::is_flatpak()
                            {
                                crate::i18n::i18n_f(
                                    "Sync directory is not accessible from Flatpak sandbox. Run: flatpak override --user --filesystem={} io.github.totoshko88.RustConn",
                                    &[&error_str],
                                )
                            } else {
                                crate::i18n::i18n_f("Sync failed: {}", &[&error_str])
                            };
                            // Persistent failure → banner (stays visible
                            // until dismissed or the next successful sync),
                            // not a transient toast (GNOME HIG)
                            sync_banner.set_title(&msg);
                            sync_banner.set_revealed(true);
                        }
                    }
                }
                Err(_) => {
                    toast_clone.show_error(&crate::i18n::i18n("Sync failed: state is busy"));
                }
            }
        });
        window.add_action(&sync_now_action);

        // Refresh Dynamic Folder action — executes the script and updates connections
        let refresh_dynamic_action = gio::SimpleAction::new("refresh-dynamic-folder", None);
        let state_clone = state.clone();
        let sidebar_clone = sidebar.clone();
        let toast_clone = self.toast_overlay.clone();
        refresh_dynamic_action.connect_activate(move |_, _| {
            let Some(item) = sidebar_clone.get_selected_item() else {
                return;
            };
            if !item.is_group() {
                return;
            }
            let Ok(group_id) = uuid::Uuid::parse_str(&item.id()) else {
                return;
            };

            Self::refresh_dynamic_folder(
                &state_clone,
                &sidebar_clone,
                &toast_clone,
                group_id,
                None,
            );
        });
        window.add_action(&refresh_dynamic_action);

        // New connection from connection context (pre-selects the group of the selected connection)
        let new_conn_from_ctx_action = gio::SimpleAction::new("new-connection-from-context", None);
        let window_weak = window.downgrade();
        let state_clone = state.clone();
        let sidebar_clone = sidebar.clone();
        new_conn_from_ctx_action.connect_activate(move |_, _| {
            if let Some(win) = window_weak.upgrade() {
                // Try to get group_id from the selected connection
                let selected = sidebar_clone.get_selected_item();
                let group_id = selected.as_ref().and_then(|item| {
                    let id_str = item.id();
                    let is_group = item.is_group();
                    tracing::debug!(
                        id = %id_str,
                        is_group,
                        "new-connection-from-context: selected item"
                    );
                    let conn_id = uuid::Uuid::parse_str(&id_str).ok()?;
                    if is_group {
                        // If user right-clicked a group, use the group ID directly
                        Some(conn_id)
                    } else {
                        // If user right-clicked a connection, get its group_id
                        state_clone.try_borrow().ok().and_then(|s| {
                            let conn = s.get_connection(conn_id);
                            tracing::debug!(
                                found = conn.is_some(),
                                group_id = ?conn.and_then(|c| c.group_id),
                                "new-connection-from-context: connection lookup"
                            );
                            conn.and_then(|c| c.group_id)
                        })
                    }
                });
                if let Some(gid) = group_id {
                    connection_dialogs::show_new_connection_dialog_in_group(
                        win.upcast_ref(),
                        state_clone.clone(),
                        sidebar_clone.clone(),
                        gid,
                    );
                } else {
                    connection_dialogs::show_new_connection_dialog(
                        win.upcast_ref(),
                        state_clone.clone(),
                        sidebar_clone.clone(),
                    );
                }
            }
        });
        window.add_action(&new_conn_from_ctx_action);

        // New group action
        let new_group_action = gio::SimpleAction::new("new-group", None);
        let window_weak = window.downgrade();
        let state_clone = state.clone();
        let sidebar_clone = sidebar.clone();
        new_group_action.connect_activate(move |_, _| {
            if let Some(win) = window_weak.upgrade() {
                Self::show_new_group_dialog(
                    win.upcast_ref(),
                    state_clone.clone(),
                    sidebar_clone.clone(),
                );
            }
        });
        window.add_action(&new_group_action);

        // Import action
        let import_action = gio::SimpleAction::new("import", None);
        let window_weak = window.downgrade();
        let state_clone = state.clone();
        let sidebar_clone = sidebar.clone();
        import_action.connect_activate(move |_, _| {
            if let Some(win) = window_weak.upgrade() {
                Self::show_import_dialog(
                    win.upcast_ref(),
                    state_clone.clone(),
                    sidebar_clone.clone(),
                );
            }
        });
        window.add_action(&import_action);

        // Settings action
        let settings_action = gio::SimpleAction::new("settings", None);
        let window_weak = window.downgrade();
        let state_clone = state.clone();
        let notebook_clone = notebook.clone();
        let monitoring_clone = self.monitoring.clone();
        let sidebar_clone = sidebar.clone();
        let overlay_split_view_clone = self.overlay_split_view.clone();
        let session_bridges_clone = self.session_split_bridges.clone();
        let header_title_clone = self.header_title.clone();
        settings_action.connect_activate(move |_, _| {
            if let Some(win) = window_weak.upgrade() {
                Self::show_settings_dialog(
                    win.upcast_ref(),
                    state_clone.clone(),
                    notebook_clone.clone(),
                    monitoring_clone.clone(),
                    sidebar_clone.clone(),
                    overlay_split_view_clone.clone(),
                    session_bridges_clone.clone(),
                    header_title_clone.clone(),
                    false,
                );
            }
        });
        window.add_action(&settings_action);
        // Settings opened on the Secrets page, for "could not read the password" dialogs
        let settings_secrets_action = gio::SimpleAction::new("settings-secrets", None);
        let window_weak = window.downgrade();
        let state_clone = state.clone();
        let notebook_clone = notebook.clone();
        let monitoring_clone = self.monitoring.clone();
        let sidebar_clone = sidebar.clone();
        let overlay_split_view_clone = self.overlay_split_view.clone();
        let session_bridges_clone = self.session_split_bridges.clone();
        let header_title_clone = self.header_title.clone();
        settings_secrets_action.connect_activate(move |_, _| {
            if let Some(win) = window_weak.upgrade() {
                Self::show_settings_dialog(
                    win.upcast_ref(),
                    state_clone.clone(),
                    notebook_clone.clone(),
                    monitoring_clone.clone(),
                    sidebar_clone.clone(),
                    overlay_split_view_clone.clone(),
                    session_bridges_clone.clone(),
                    header_title_clone.clone(),
                    true,
                );
            }
        });
        window.add_action(&settings_secrets_action);

        // Flatpak Components action - only functional in Flatpak environment
        let flatpak_components_action = gio::SimpleAction::new("flatpak-components", None);
        let window_weak = window.downgrade();
        flatpak_components_action.connect_activate(move |_, _| {
            if let Some(win) = window_weak.upgrade()
                && let Some(dialog) = crate::dialogs::FlatpakComponentsDialog::new(Some(&win))
            {
                dialog.present();
            }
        });
        // Only enable where managed installs are available: a sandbox (snap or
        // Flatpak) or native Linux (EC-3a).
        flatpak_components_action.set_enabled(rustconn_core::can_install_here());
        window.add_action(&flatpak_components_action);

        // SSH Tunnels action — opens the standalone tunnel manager window
        let ssh_tunnels_action = gio::SimpleAction::new("ssh-tunnels", None);
        let window_weak = window.downgrade();
        let state_clone = state.clone();
        let sidebar_clone = sidebar.clone();
        let tunnel_manager_clone = self.tunnel_manager.clone();
        ssh_tunnels_action.connect_activate(move |_, _| {
            if let Some(win) = window_weak.upgrade() {
                // Opener for the tunnel builder's "New SSH Connection" button.
                // Reuses the canonical new-connection dialog (which persists the
                // connection and reloads the sidebar) and forwards the wizard's
                // refresh callback so its connection list updates on success.
                let opener_state = state_clone.clone();
                let opener_sidebar = sidebar_clone.clone();
                let opener_win = win.downgrade();
                let on_new_connection: crate::dialogs::tunnel_builder::NewConnectionOpener =
                    std::rc::Rc::new(move |refresh: std::rc::Rc<dyn Fn()>| {
                        if let Some(w) = opener_win.upgrade() {
                            super::connection_dialogs::show_new_connection_dialog_internal(
                                w.upcast_ref(),
                                opener_state.clone(),
                                opener_sidebar.clone(),
                                None,
                                None,
                                Some(refresh),
                                false,
                            );
                        }
                    });
                let manager = crate::dialogs::TunnelManagerWindow::new(
                    Some(win.upcast_ref()),
                    state_clone.clone(),
                    tunnel_manager_clone.clone(),
                    on_new_connection,
                );
                manager.present(Some(win.upcast_ref()));
            }
        });
        window.add_action(&ssh_tunnels_action);

        // Click on the password vault button. What it does follows the lock
        // state the button shows: a locked backend opens its unlock dialog, one
        // that needs setup or is off opens Settings on the Secrets page, and
        // every other state opens the backend's own password manager.
        let open_keepass_action = gio::SimpleAction::new("open-keepass", None);
        let state_clone = state.clone();
        let window_weak = window.downgrade();
        let sidebar_for_popover = sidebar.clone();
        open_keepass_action.connect_activate(move |_, _| {
            use rustconn_core::secret::lock_state::BackendLockState as S;

            let Some(win) = window_weak.upgrade() else {
                return;
            };
            // With backend profiles configured the click lists them; a single
            // backend keeps the direct behaviour below.
            let with_profiles = state_clone
                .try_borrow()
                .is_ok_and(|s| crate::secret_popover::has_profiles(&s.settings().secrets));
            if with_profiles {
                crate::secret_popover::show(
                    sidebar_for_popover.secret_button(),
                    win.upcast_ref(),
                    &state_clone,
                );
                return;
            }
            let (lock, backend, passbolt_url) = {
                let Ok(state_ref) = state_clone.try_borrow() else {
                    return;
                };
                let secrets = &state_ref.settings().secrets;
                (
                    crate::secret_lock::state_of(
                        secrets,
                        state_ref.portable_store_unlocked(),
                        true,
                    ),
                    secrets.preferred_backend,
                    secrets.passbolt_server_url.clone(),
                )
            };
            match lock {
                S::Locked => {
                    crate::secret_lock::present_unlock(&win, &state_clone, None);
                }
                S::NeedsSetup | S::Unavailable | S::Disabled => {
                    let _ = gtk4::prelude::WidgetExt::activate_action(
                        &win,
                        "win.settings-secrets",
                        None,
                    );
                }
                S::Unlocking | S::Checking => {}
                S::Unlocked | S::Ready => {
                    crate::secret_popover::open_password_manager(
                        win.upcast_ref(),
                        backend,
                        passbolt_url.as_deref(),
                    );
                }
            }
        });
        window.add_action(&open_keepass_action);

        // The locked-backend banner's button: it names the default backend, so
        // it unlocks that one directly. `open-keepass` would open the profile
        // list instead, which needs the sidebar button mapped and does nothing
        // while the sidebar is hidden.
        let unlock_backend_action = gio::SimpleAction::new("unlock-default-backend", None);
        let state_clone = state.clone();
        let window_weak = window.downgrade();
        unlock_backend_action.connect_activate(move |_, _| {
            if let Some(win) = window_weak.upgrade() {
                crate::secret_lock::present_unlock(&win, &state_clone, None);
            }
        });
        window.add_action(&unlock_backend_action);

        // Export action
        let export_action = gio::SimpleAction::new("export", None);
        let window_weak = window.downgrade();
        let state_clone = state.clone();
        export_action.connect_activate(move |_, _| {
            if let Some(win) = window_weak.upgrade() {
                Self::show_export_dialog(win.upcast_ref(), state_clone.clone());
            }
        });
        window.add_action(&export_action);
    }

    /// Refreshes the dynamic folder `group_id` from its source: runs its
    /// script, or lists the guests of its Proxmox VE host with the folder's
    /// credentials, then replaces its generated connections.
    ///
    /// Shared by the folder's **Refresh** and the Proxmox folder a new
    /// connection creates. `password`, when given, is used for a Proxmox host
    /// instead of reading the folder's from the secret backend: the wizard
    /// passes the one just typed, whose vault write may not have finished.
    #[expect(
        clippy::too_many_lines,
        reason = "one refresh read top to bottom: gather the config, resolve the login, run off the GTK thread, apply the plan"
    )]
    pub(crate) fn refresh_dynamic_folder(
        state: &SharedAppState,
        sidebar: &SharedSidebar,
        toast: &SharedToastOverlay,
        group_id: uuid::Uuid,
        password: Option<secrecy::SecretString>,
    ) {
        let (config, group_name) = {
            let Ok(state_ref) = state.try_borrow() else {
                return;
            };
            let Some(group) = state_ref.get_group(group_id) else {
                return;
            };
            (group.dynamic_folder.clone(), group.name.clone())
        };

        let Some(config) = config else {
            return;
        };

        let state_for_task = state.clone();
        let sidebar_for_task = sidebar.clone();
        let toast_for_task = toast.clone();
        // A retry after a changed host key was removed uses the same password.
        let retry_password = password.clone();

        let proxmox_source = config.proxmox.clone();
        // Run the script, or the Proxmox discovery, off the GTK thread
        let start_refresh = move |login: rustconn_core::proxmox::SshLogin| {
            crate::utils::spawn_blocking_with_callback(
                move || {
                    crate::async_utils::with_runtime(|rt| {
                        rt.block_on(rustconn_core::dynamic_folder::execute(&config, &login))
                    })
                },
                move |result| {
                    let result = match result {
                        Ok(inner) => inner,
                        Err(rt_err) => {
                            let msg = crate::i18n::i18n_f(
                                "Dynamic folder '{}' failed: {}",
                                &[&group_name, &rt_err],
                            );
                            toast_for_task.show_error(&msg);
                            return;
                        }
                    };
                    match result {
                        Ok(folder_result) => {
                            let count = folder_result.entries.len();
                            let warnings = folder_result.warnings.clone();

                            // Convert entries to connections and update state
                            if let Ok(mut state_mut) = state_for_task.try_borrow_mut() {
                                // Remove old dynamic connections across the
                                // folder's whole subtree, a previous refresh may
                                // have placed entries in sub-groups (via their
                                // `group` path), not only directly under the base.
                                let subtree = rustconn_core::dynamic_folder::descendant_group_ids(
                                    group_id,
                                    &state_mut.list_groups_owned(),
                                );
                                let old_dynamic: Vec<rustconn_core::models::Connection> = state_mut
                                    .connection_manager()
                                    .list_connections()
                                    .into_iter()
                                    .filter(|c| {
                                        c.is_dynamic
                                            && c.group_id.is_some_and(|g| subtree.contains(&g))
                                    })
                                    .cloned()
                                    .collect();
                                for conn_id in old_dynamic.iter().map(|c| c.id) {
                                    // best-effort: failure to remove a stale dynamic
                                    // connection should not block the refresh; the
                                    // overall result is still surfaced via toast.
                                    if let Err(e) =
                                        state_mut.connection_manager().delete_connection(conn_id)
                                    {
                                        tracing::warn!(
                                            connection = %conn_id,
                                            error = %e,
                                            "failed to remove stale dynamic connection"
                                        );
                                    }
                                }

                                // Materialise the refresh: create any sub-groups
                                // the entries' `group` paths ask for (idempotent,
                                // stable ids, skip existing), then the connections,
                                // with the credentials the user set on the ones
                                // they replace.
                                let mut plan = rustconn_core::dynamic_folder::plan_dynamic_refresh(
                                    group_id,
                                    &folder_result.entries,
                                );
                                rustconn_core::dynamic_folder::keep_user_credentials(
                                    &mut plan,
                                    &folder_result.entries,
                                    &old_dynamic,
                                );
                                // A node of a Proxmox cluster is an ordinary
                                // connection: made once, then left as the user
                                // edits it, and removed when the node is gone.
                                let previous_standalone = state_mut
                                    .get_group(group_id)
                                    .and_then(|g| g.dynamic_folder.as_ref())
                                    .map(|df| df.standalone_connections.clone())
                                    .unwrap_or_default();
                                let standalone = rustconn_core::dynamic_folder::settle_standalone(
                                    &mut plan,
                                    &previous_standalone,
                                    &state_mut.connection_manager().list_connections_owned(),
                                    &subtree,
                                    folder_result.keep_unlisted_standalone,
                                );
                                for conn_id in &standalone.delete {
                                    if let Err(e) =
                                        state_mut.connection_manager().delete_connection(*conn_id)
                                    {
                                        tracing::warn!(
                                            connection = %conn_id,
                                            error = %e,
                                            "failed to remove a connection whose entry is gone"
                                        );
                                    }
                                }
                                let existing_group_ids: std::collections::HashSet<uuid::Uuid> =
                                    state_mut.list_groups().iter().map(|g| g.id).collect();
                                for subgroup in plan.subgroups {
                                    if !existing_group_ids.contains(&subgroup.id) {
                                        if let Err(e) = state_mut
                                            .connection_manager()
                                            .create_group_from(subgroup)
                                        {
                                            tracing::warn!(
                                                error = %e,
                                                "failed to create dynamic sub-group during refresh"
                                            );
                                        }
                                    } else if let Some(updated) =
                                        state_mut.get_group(subgroup.id).and_then(|existing| {
                                            rustconn_core::dynamic_folder::subgroup_icon_update(
                                                existing, &subgroup,
                                            )
                                        })
                                        && let Err(e) = state_mut
                                            .connection_manager()
                                            .update_group(updated.id, updated)
                                    {
                                        tracing::warn!(
                                            error = %e,
                                            "failed to set a dynamic sub-group's icon during refresh"
                                        );
                                    }
                                }
                                for conn in plan.connections {
                                    if let Err(e) = state_mut.create_connection(conn) {
                                        tracing::warn!(
                                            error = %e,
                                            "failed to create dynamic connection during refresh"
                                        );
                                    }
                                }

                                // Sweep sub-groups a previous refresh created that
                                // no entry lands in any more, so an upstream
                                // reorganisation does not leave dead folders in the
                                // sidebar. Only refresh-created folders qualify, a
                                // folder the user made by hand is left alone.
                                let stale_subgroups =
                                    rustconn_core::dynamic_folder::empty_dynamic_subgroup_ids(
                                        group_id,
                                        &state_mut.list_groups_owned(),
                                        &state_mut.connection_manager().list_connections_owned(),
                                    );
                                for subgroup_id in stale_subgroups {
                                    if let Err(e) =
                                        state_mut.connection_manager().delete_group(subgroup_id)
                                    {
                                        tracing::warn!(
                                            group = %subgroup_id,
                                            error = %e,
                                            "failed to remove empty dynamic sub-group"
                                        );
                                    }
                                }

                                // Update group's last_refreshed_at
                                if let Some(mut group) = state_mut.get_group(group_id).cloned()
                                    && let Some(ref mut df) = group.dynamic_folder
                                {
                                    df.last_refreshed_at = Some(chrono::Utc::now());
                                    df.last_error = None;
                                    df.standalone_connections = standalone.ids;
                                    if let Err(e) =
                                        state_mut.connection_manager().update_group(group_id, group)
                                    {
                                        tracing::warn!(
                                            group = %group_id,
                                            error = %e,
                                            "failed to record dynamic folder refresh timestamp"
                                        );
                                    }
                                }

                                drop(state_mut);
                                Self::reload_sidebar_preserving_state(
                                    &state_for_task,
                                    &sidebar_for_task,
                                );
                            }

                            // Show warnings if any
                            for warning in &warnings {
                                tracing::warn!(group = %group_name, %warning, "Dynamic folder warning");
                            }

                            let msg = crate::i18n::i18n_f(
                                "Refreshed '{}': {} connections generated",
                                &[&group_name, &count.to_string()],
                            );
                            toast_for_task.show_success(&msg);
                        }
                        Err(e) => {
                            let error_msg = e.to_string();
                            tracing::error!(group = %group_name, error = %error_msg, "Dynamic folder refresh failed");

                            // Update group's last_error
                            if let Ok(mut state_mut) = state_for_task.try_borrow_mut()
                                && let Some(mut group) = state_mut.get_group(group_id).cloned()
                                && let Some(ref mut df) = group.dynamic_folder
                            {
                                df.last_error = Some(error_msg.clone());
                                if let Err(e) =
                                    state_mut.connection_manager().update_group(group_id, group)
                                {
                                    tracing::warn!(
                                        group = %group_id,
                                        error = %e,
                                        "failed to record dynamic folder error state"
                                    );
                                }
                            }

                            let msg = crate::i18n::i18n_f(
                                "Dynamic folder '{}' failed: {}",
                                &[&group_name, &error_msg],
                            );
                            if let rustconn_core::dynamic_folder::DynamicFolderError::ProxmoxHostKeyChanged {
                                change,
                                ..
                            } = e
                            {
                                Self::confirm_changed_host_key(
                                    HostKeyRetry {
                                        state: state_for_task,
                                        sidebar: sidebar_for_task,
                                        toast: toast_for_task,
                                        group_id,
                                        password: retry_password,
                                    },
                                    *change,
                                    msg,
                                );
                            } else {
                                toast_for_task.show_error(&msg);
                            }
                        }
                    }
                },
            );
        };

        let Some(source) = proxmox_source else {
            start_refresh(rustconn_core::proxmox::SshLogin::default());
            return;
        };
        // A Proxmox folder logs in with the credentials its connections
        // inherit: the key, agent and jump host from the group chain now,
        // the folder's saved password from the secret backend.
        let Ok(state_ref) = state.try_borrow() else {
            return;
        };
        let probe = rustconn_core::proxmox::folder_probe(&source, group_id);
        let mut login = rustconn_core::proxmox::folder_login(
            &probe,
            &state_ref.list_groups_owned(),
            &state_ref.list_connections_owned(),
            &state_ref.settings().network,
        );
        if password.is_some() {
            login.password = password;
            drop(state_ref);
            start_refresh(login);
            return;
        }
        state_ref.spawn_credential_resolution_for(probe, move |result| {
            if let Ok(rustconn_core::sync::CredentialResolutionResult::Resolved(creds)) = result {
                use secrecy::ExposeSecret;
                login.password = creds.password.filter(|p| !p.expose_secret().is_empty());
            }
            start_refresh(login);
        });
    }

    /// Shows the "Host Key Changed" dialog for the changed host key `change`
    /// reported for a Proxmox VE folder refresh, as the RDP "Certificate
    /// changed" dialog does for a certificate.
    ///
    /// The new key is first fetched with `ssh-keyscan`, which trusts nothing.
    /// When that works the dialog shows its algorithm and fingerprint, and on
    /// confirm exactly that key replaces the old entry in the `known_hosts`
    /// file ssh read. When it cannot be fetched (a host behind a jump host, no
    /// `ssh-keyscan`, no answer) the dialog says why and offers only the
    /// removal of the old entry. Either way the refresh then runs again with
    /// the same strict host key checking. Cancel shows `failure` as the
    /// refresh would have and changes nothing.
    fn confirm_changed_host_key(
        retry: HostKeyRetry,
        change: rustconn_core::ssh_host_key::ChangedHostKey,
        failure: String,
    ) {
        use rustconn_core::ssh_host_key::HostKeyReview;
        let Some(window) = retry.toast.widget().root().and_downcast::<gtk4::Window>() else {
            tracing::warn!(host = %change.host(), "No window to host the host key dialog");
            retry.toast.show_error(&failure);
            return;
        };
        let lookup = change.clone();
        crate::utils::spawn_blocking_with_callback(
            move || rustconn_core::ssh_host_key::review_change(&lookup),
            move |review| match review {
                HostKeyReview::Replace {
                    key,
                    old_fingerprint,
                } => Self::offer_host_key_replace(
                    &window,
                    retry,
                    change,
                    key,
                    old_fingerprint,
                    failure,
                ),
                HostKeyReview::Unchanged { key } => {
                    crate::alert::show_alert(
                        &window,
                        &crate::i18n::i18n("Host Key Not Changed"),
                        &crate::i18n::i18n_f(
                            "The key {} sends to this computer ({} {}) is the one already in {}, so the key did not change and nothing was removed. ssh may reach the host another way, for example through a jump host in your ssh configuration.",
                            &[
                                change.host(),
                                key.algorithm(),
                                key.fingerprint(),
                                &change.known_hosts().display().to_string(),
                            ],
                        ),
                    );
                    retry.toast.show_error(&failure);
                }
                HostKeyReview::RemoveOnly {
                    reason,
                    old_fingerprint,
                } => Self::offer_host_key_removal(
                    &window,
                    retry,
                    change,
                    &reason,
                    old_fingerprint,
                    failure,
                ),
            },
        );
    }

    /// The dialog for a changed key whose new key was scanned: shows it and,
    /// on confirm, writes exactly that key in place of the old one.
    fn offer_host_key_replace(
        window: &gtk4::Window,
        retry: HostKeyRetry,
        change: rustconn_core::ssh_host_key::ChangedHostKey,
        key: rustconn_core::ssh_host_key::ScannedKey,
        old_fingerprint: Option<String>,
        failure: String,
    ) {
        let unknown = crate::i18n::i18n("unknown");
        let body = crate::i18n::i18n_f(
            "The host key of {} differs from the one on record. Someone may be intercepting the connection, or the server was reinstalled. Check the new fingerprint with the server's administrator before you continue.\n\nNew key: {} {}\nPreviously trusted: {}\nKnown hosts file: {}\n\nReplacing removes the old entry for {} from this file and adds only the key shown here. The refresh then runs again and accepts no other key.",
            &[
                change.host(),
                key.algorithm(),
                key.fingerprint(),
                old_fingerprint.as_deref().unwrap_or(&unknown),
                &change.known_hosts().display().to_string(),
                change.host(),
            ],
        );
        // The fingerprint the user is shown is the one the replace must match.
        let shown = key.fingerprint().to_owned();
        let retry = std::rc::Rc::new(std::cell::RefCell::new(Some(retry)));
        crate::alert::show_confirm(
            window,
            &crate::i18n::i18n("Host Key Changed"),
            &body,
            &crate::i18n::i18n("Replace Key and Retry"),
            true,
            move |accepted| {
                let Some(retry) = retry.borrow_mut().take() else {
                    return;
                };
                if !accepted {
                    retry.toast.show_error(&failure);
                    return;
                }
                let (target, key, shown) = (change.clone(), key.clone(), shown.clone());
                crate::utils::spawn_blocking_with_callback(
                    move || rustconn_core::ssh_host_key::replace_host_key(&target, &key, &shown),
                    move |replaced| match replaced {
                        Ok(_) => retry.run(),
                        Err(e) => {
                            tracing::error!(%e, "Could not replace the changed host key");
                            retry.toast.show_error(&crate::i18n::i18n_f(
                                "Could not replace the host key: {}",
                                &[&e.to_string()],
                            ));
                        }
                    },
                );
            },
        );
    }

    /// The dialog for a changed key whose new key could not be scanned:
    /// says why, and on confirm only removes the old entry.
    fn offer_host_key_removal(
        window: &gtk4::Window,
        retry: HostKeyRetry,
        change: rustconn_core::ssh_host_key::ChangedHostKey,
        reason: &rustconn_core::ssh_host_key::HostKeyScanError,
        old_fingerprint: Option<String>,
        failure: String,
    ) {
        let unknown = crate::i18n::i18n("unknown");
        let reported = match (change.new_fingerprint(), change.key_type()) {
            (Some(fp), Some(kind)) => format!("{fp} ({kind})"),
            (Some(fp), None) => fp.to_owned(),
            (None, _) => unknown.clone(),
        };
        let body = crate::i18n::i18n_f(
            "The host key of {} differs from the one on record. Someone may be intercepting the connection, or the server was reinstalled. Check the new fingerprint with the server's administrator before you continue.\n\nFingerprint ssh reported: {}\nPreviously trusted: {}\nKnown hosts file: {}\n\nThe new key could not be fetched to show it here: {}. Removing the old key does not trust the new one: connect to {} once over SSH and accept the new key, then refresh again.",
            &[
                change.host(),
                &reported,
                old_fingerprint.as_deref().unwrap_or(&unknown),
                &change.known_hosts().display().to_string(),
                &scan_failure_text(reason),
                change.host(),
            ],
        );
        let retry = std::rc::Rc::new(std::cell::RefCell::new(Some(retry)));
        crate::alert::show_confirm(
            window,
            &crate::i18n::i18n("Host Key Changed"),
            &body,
            &crate::i18n::i18n("Remove Old Key and Retry"),
            true,
            move |accepted| {
                let Some(retry) = retry.borrow_mut().take() else {
                    return;
                };
                if !accepted {
                    retry.toast.show_error(&failure);
                    return;
                }
                let target = change.clone();
                crate::utils::spawn_blocking_with_callback(
                    move || rustconn_core::ssh_host_key::remove_host_key(&target),
                    move |removed| match removed {
                        Ok(()) => retry.run(),
                        Err(e) => {
                            tracing::error!(%e, "Could not remove the changed host key");
                            retry.toast.show_error(&crate::i18n::i18n_f(
                                "Could not remove the old host key: {}",
                                &[&e.to_string()],
                            ));
                        }
                    },
                );
            },
        );
    }
}

/// Why the new host key could not be shown, for the dialog.
fn scan_failure_text(reason: &rustconn_core::ssh_host_key::HostKeyScanError) -> String {
    use crate::i18n::i18n;
    use rustconn_core::ssh_host_key::HostKeyScanError;
    match reason {
        HostKeyScanError::NotDirect => i18n("the host is reached through a jump host"),
        HostKeyScanError::Unscannable => i18n("the host name cannot be scanned"),
        HostKeyScanError::KeyscanMissing => i18n("ssh-keyscan is not installed"),
        HostKeyScanError::Spawn(_) => i18n("ssh-keyscan could not be started"),
        HostKeyScanError::TimedOut => i18n("the host did not answer in time"),
        HostKeyScanError::NoKey => i18n("the host sent no host key"),
        HostKeyScanError::Mismatch => {
            i18n("the key this computer received differs from the one ssh received")
        }
    }
}

/// What a dynamic folder refresh needs to run again after the user replaced
/// or removed a changed host key.
struct HostKeyRetry {
    state: SharedAppState,
    sidebar: SharedSidebar,
    toast: SharedToastOverlay,
    group_id: uuid::Uuid,
    password: Option<secrecy::SecretString>,
}

impl HostKeyRetry {
    /// Runs the refresh again, as strict about host keys as the first run.
    fn run(self) {
        MainWindow::refresh_dynamic_folder(
            &self.state,
            &self.sidebar,
            &self.toast,
            self.group_id,
            self.password,
        );
    }
}
