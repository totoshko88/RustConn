//! Connection wizard and duplicate-via-wizard flow

use super::*;

impl MainWindow {
    /// Runs the window's `import` action once the wizard has closed, so the
    /// Import dialog is not opened under a dialog that is closing.
    fn open_import_after_wizard(window: &glib::WeakRef<adw::ApplicationWindow>) {
        let window = window.clone();
        glib::idle_add_local_once(move || {
            if let Some(win) = window.upgrade() {
                gio::prelude::ActionGroupExt::activate_action(&win, "import", None);
            }
        });
    }

    /// Shows the Connection Wizard (simplified step-by-step flow)
    pub(super) fn show_connection_wizard(
        window: &adw::ApplicationWindow,
        state: SharedAppState,
        sidebar: SharedSidebar,
        toast_overlay: SharedToastOverlay,
    ) {
        use crate::dialogs::connection_wizard::{ConnectionWizard, WizardResult};

        let wizard = ConnectionWizard::new(state.clone());
        // The Group row starts on the sidebar's selection: a group, the
        // group of a connection, or the root.
        if let Ok(state_ref) = state.try_borrow() {
            let selected = sidebar
                .get_selected_item()
                .and_then(|item| uuid::Uuid::parse_str(&item.id()).ok());
            wizard.set_group(crate::dialogs::connection_wizard::default_group(
                selected,
                &state_ref.list_groups_owned(),
                &state_ref.list_connections_owned(),
            ));
        }

        let state_for_cb = state.clone();
        let sidebar_for_cb = sidebar.clone();
        let window_weak = window.downgrade();
        let toast_for_cb = toast_overlay;
        wizard.connect_complete(move |result| {
            match result {
                WizardResult::Save(conn, password) => {
                    let conn_name = conn.name.clone();
                    let conn_host = conn.host.clone();
                    let conn_username = conn.username.clone();
                    let password_source = conn.password_source.clone();
                    let protocol = conn.protocol;
                    let created = match state_for_cb.try_borrow_mut() {
                        Ok(mut state_mut) => state_mut.create_connection(conn).map(|conn_id| {
                            Self::persist_wizard_password(
                                &state_mut,
                                conn_id,
                                &password_source,
                                password.as_ref(),
                                &conn_name,
                                &conn_host,
                                conn_username.as_deref().unwrap_or(""),
                                protocol,
                            );
                        }),
                        Err(_) => Err(crate::i18n::i18n("the application is busy")),
                    };
                    created?;
                    let state_c = state_for_cb.clone();
                    let sidebar_c = sidebar_for_cb.clone();
                    let toast_c = toast_for_cb.clone();
                    let name = conn_name;
                    glib::idle_add_local_once(move || {
                        Self::reload_sidebar_preserving_state(&state_c, &sidebar_c);
                        toast_c.show_success(&crate::i18n::i18n_f(
                            "Connection “{}” created",
                            &[&name],
                        ));
                    });
                    Ok(())
                }
                WizardResult::SaveAndConnect(conn, password) => {
                    let conn_id_outer = conn.id;
                    let conn_name = conn.name.clone();
                    let conn_host = conn.host.clone();
                    let conn_username = conn.username.clone();
                    let conn_domain = conn.domain.clone();
                    let password_source = conn.password_source.clone();
                    let protocol = conn.protocol;
                    let created = match state_for_cb.try_borrow_mut() {
                        Ok(mut state_mut) => state_mut.create_connection(conn).map(|conn_id| {
                            Self::persist_wizard_password(
                                &state_mut,
                                conn_id,
                                &password_source,
                                password.as_ref(),
                                &conn_name,
                                &conn_host,
                                conn_username.as_deref().unwrap_or(""),
                                protocol,
                            );
                            Self::cache_wizard_password(
                                &mut state_mut,
                                conn_id,
                                conn_username.as_deref().unwrap_or(""),
                                conn_domain.as_deref().unwrap_or(""),
                                password.as_ref(),
                            );
                        }),
                        Err(_) => Err(crate::i18n::i18n("the application is busy")),
                    };
                    created?;
                    let state_c = state_for_cb.clone();
                    let sidebar_c = sidebar_for_cb.clone();
                    let window_w = window_weak.clone();
                    glib::idle_add_local_once(move || {
                        Self::reload_sidebar_preserving_state(&state_c, &sidebar_c);
                        // Connect after sidebar refresh
                        if let Some(win) = window_w.upgrade() {
                            let variant = conn_id_outer.to_string().to_variant();
                            gio::prelude::ActionGroupExt::activate_action(
                                &win,
                                "connect-to",
                                Some(&variant),
                            );
                        }
                    });
                    Ok(())
                }
                WizardResult::ProxmoxFolder(request) => Self::create_proxmox_folder(
                    &state_for_cb,
                    &sidebar_for_cb,
                    &toast_for_cb,
                    request,
                ),
                WizardResult::Import => {
                    Self::open_import_after_wizard(&window_weak);
                    Ok(())
                }
                WizardResult::OpenAdvanced(partial) => {
                    // Open full dialog pre-filled with wizard data
                    if let Some(win) = window_weak.upgrade() {
                        let password = partial.storable_password();
                        let conn = partial.to_connection();
                        connection_dialogs::show_new_connection_dialog_prefilled(
                            win.upcast_ref(),
                            state_for_cb.clone(),
                            sidebar_for_cb.clone(),
                            conn,
                            password,
                        );
                    }
                    Ok(())
                }
            }
        });

        wizard.present(window);
    }

    /// Keeps a wizard-typed password for the connect that follows Save & Connect.
    ///
    /// The vault write runs on a worker thread, and the connect path reads the
    /// vault at once, so it could miss the entry and prompt for a password the
    /// user had just typed. The session cache is what that path checks first.
    pub(super) fn cache_wizard_password(
        state_mut: &mut crate::state::AppState,
        conn_id: uuid::Uuid,
        username: &str,
        domain: &str,
        password: Option<&secrecy::SecretString>,
    ) {
        use secrecy::ExposeSecret;
        if let Some(pwd) = password {
            state_mut.cache_credentials(conn_id, username, pwd.expose_secret(), domain);
        }
    }

    /// Persists a wizard-entered password to the configured vault.
    ///
    /// No-op unless `password_source` is `Vault` and a password is present.
    /// Mirrors the full connection dialog so connections created via the
    /// wizard resolve their credentials correctly (issue #188).
    #[expect(
        clippy::too_many_arguments,
        reason = "mirrors save_password_to_vault parameters 1:1; a struct would only restate them"
    )]
    pub(super) fn persist_wizard_password(
        state_mut: &crate::state::AppState,
        conn_id: uuid::Uuid,
        password_source: &rustconn_core::models::PasswordSource,
        password: Option<&secrecy::SecretString>,
        conn_name: &str,
        conn_host: &str,
        username: &str,
        protocol: rustconn_core::models::ProtocolType,
    ) {
        if *password_source != rustconn_core::models::PasswordSource::Vault {
            return;
        }
        let Some(pwd) = password else {
            return;
        };
        let settings = state_mut.settings().clone();
        let groups: Vec<_> = state_mut.list_groups_owned();
        let conn_for_path = state_mut.get_connection(conn_id).cloned();
        crate::state::save_password_to_vault(
            &settings,
            &groups,
            conn_for_path.as_ref(),
            conn_name,
            conn_host,
            protocol,
            username,
            pwd,
            conn_id,
        );
    }

    /// Opens the Connection Wizard pre-filled with data from the selected connection.
    ///
    /// Used for "Duplicate via Wizard…" — allows modifying fields before saving as new.
    pub(super) fn duplicate_via_wizard(
        window: &adw::ApplicationWindow,
        state: &SharedAppState,
        sidebar: &SharedSidebar,
        toast_overlay: &SharedToastOverlay,
    ) {
        let Some(selected) = sidebar.get_selected_item() else {
            return;
        };
        if selected.is_group() {
            return;
        }
        let Ok(id) = uuid::Uuid::parse_str(&selected.id()) else {
            return;
        };
        Self::duplicate_via_wizard_by_id(window, state, sidebar, toast_overlay, id);
    }

    /// Same as [`Self::duplicate_via_wizard`] for a known connection id, so a tab
    /// can offer it without depending on the sidebar selection.
    pub(super) fn duplicate_via_wizard_by_id(
        window: &adw::ApplicationWindow,
        state: &SharedAppState,
        sidebar: &SharedSidebar,
        toast_overlay: &SharedToastOverlay,
        id: uuid::Uuid,
    ) {
        use crate::dialogs::connection_wizard::{
            ConnectionWizard, PartialConnection, WizardResult,
        };

        let conn = {
            let Ok(state_ref) = state.try_borrow() else {
                return;
            };
            let Some(c) = state_ref.get_connection(id).cloned() else {
                return;
            };
            c
        };

        let mut partial = PartialConnection::from_connection(&conn);
        // A new name up front, so the wizard shows what will be saved instead of
        // the source's name (which the store would silently suffix).
        if let Ok(state_ref) = state.try_borrow() {
            partial.name =
                Some(state_ref.generate_unique_connection_name(
                    &format!("{} (copy)", conn.name),
                    conn.protocol,
                ));
        }
        // The copy starts beside its source (`from_connection` carries the
        // group); the wizard's Group row can move it.
        let wizard = ConnectionWizard::new(state.clone());
        wizard.set_partial(&partial);

        let state_for_cb = state.clone();
        let sidebar_for_cb = sidebar.clone();
        let window_weak = window.downgrade();
        let toast_for_cb = toast_overlay.clone();
        wizard.connect_complete(move |result| match result {
            WizardResult::Save(new_conn, password) => {
                let conn_name = new_conn.name.clone();
                let conn_host = new_conn.host.clone();
                let conn_username = new_conn.username.clone();
                let password_source = new_conn.password_source.clone();
                let protocol = new_conn.protocol;
                let created = match state_for_cb.try_borrow_mut() {
                    Ok(mut state_mut) => state_mut.create_connection(new_conn).map(|conn_id| {
                        Self::persist_wizard_password(
                            &state_mut,
                            conn_id,
                            &password_source,
                            password.as_ref(),
                            &conn_name,
                            &conn_host,
                            conn_username.as_deref().unwrap_or(""),
                            protocol,
                        );
                    }),
                    Err(_) => Err(crate::i18n::i18n("the application is busy")),
                };
                created?;
                let state_c = state_for_cb.clone();
                let sidebar_c = sidebar_for_cb.clone();
                let toast_c = toast_for_cb.clone();
                glib::idle_add_local_once(move || {
                    Self::reload_sidebar_preserving_state(&state_c, &sidebar_c);
                    toast_c.show_success(&crate::i18n::i18n_f(
                        "Connection “{}” created",
                        &[&conn_name],
                    ));
                });
                Ok(())
            }
            WizardResult::SaveAndConnect(new_conn, password) => {
                let conn_id_outer = new_conn.id;
                let conn_name = new_conn.name.clone();
                let conn_host = new_conn.host.clone();
                let conn_username = new_conn.username.clone();
                let conn_domain = new_conn.domain.clone();
                let password_source = new_conn.password_source.clone();
                let protocol = new_conn.protocol;
                let created = match state_for_cb.try_borrow_mut() {
                    Ok(mut state_mut) => state_mut.create_connection(new_conn).map(|conn_id| {
                        Self::persist_wizard_password(
                            &state_mut,
                            conn_id,
                            &password_source,
                            password.as_ref(),
                            &conn_name,
                            &conn_host,
                            conn_username.as_deref().unwrap_or(""),
                            protocol,
                        );
                        Self::cache_wizard_password(
                            &mut state_mut,
                            conn_id,
                            conn_username.as_deref().unwrap_or(""),
                            conn_domain.as_deref().unwrap_or(""),
                            password.as_ref(),
                        );
                    }),
                    Err(_) => Err(crate::i18n::i18n("the application is busy")),
                };
                created?;
                let state_c = state_for_cb.clone();
                let sidebar_c = sidebar_for_cb.clone();
                let window_w = window_weak.clone();
                glib::idle_add_local_once(move || {
                    Self::reload_sidebar_preserving_state(&state_c, &sidebar_c);
                    if let Some(win) = window_w.upgrade() {
                        let variant = conn_id_outer.to_string().to_variant();
                        gio::prelude::ActionGroupExt::activate_action(
                            &win,
                            "connect-to",
                            Some(&variant),
                        );
                    }
                });
                Ok(())
            }
            WizardResult::ProxmoxFolder(request) => {
                Self::create_proxmox_folder(&state_for_cb, &sidebar_for_cb, &toast_for_cb, request)
            }
            WizardResult::Import => {
                Self::open_import_after_wizard(&window_weak);
                Ok(())
            }
            WizardResult::OpenAdvanced(new_partial) => {
                if let Some(win) = window_weak.upgrade() {
                    let password = new_partial.storable_password();
                    let new_conn = new_partial.to_connection();
                    connection_dialogs::show_new_connection_dialog_prefilled(
                        win.upcast_ref(),
                        state_for_cb.clone(),
                        sidebar_for_cb.clone(),
                        new_conn,
                        password,
                    );
                }
                Ok(())
            }
        });

        wizard.present(window);
    }

    /// Creates the dynamic folder the wizard's Proxmox VE page asked for and
    /// refreshes it, so the guests appear at once.
    ///
    /// The key and the password go on the folder, where the guest connections
    /// inherit them; the password is saved to the secret backend like a
    /// group's password typed in the group dialog.
    fn create_proxmox_folder(
        state: &SharedAppState,
        sidebar: &SharedSidebar,
        toast: &SharedToastOverlay,
        request: crate::dialogs::connection_wizard::ProxmoxFolderRequest,
    ) -> Result<(), String> {
        use rustconn_core::models::{PasswordSource, SshAuthMethod};

        let Ok(mut state_mut) = state.try_borrow_mut() else {
            return Err(crate::i18n::i18n("the application is busy"));
        };
        let group_id = state_mut.create_group(request.name.clone())?;
        let Some(mut group) = state_mut.get_group(group_id).cloned() else {
            discard_empty_group(&mut state_mut, group_id);
            return Err(crate::i18n::i18n("the application is busy"));
        };
        let username = request.source.username.clone().unwrap_or_default();
        // The Proxmox mark, from the app's icon resource; the generic
        // computer when this build has no resource.
        let has_mark = gtk4::gdk::Display::default().is_some_and(|display| {
            gtk4::IconTheme::for_display(&display).has_icon("rustconn-proxmox-symbolic")
        });
        group.icon = Some(
            if has_mark {
                "rustconn-proxmox-symbolic"
            } else {
                "computer-symbolic"
            }
            .to_string(),
        );
        group.username.clone_from(&request.source.username);
        if let Some(ref key) = request.key_path {
            group.ssh_key_path = Some(key.clone());
            group.ssh_auth_method = Some(SshAuthMethod::PublicKey);
        }
        if request.password.is_some() {
            group.password_source = Some(PasswordSource::Vault);
        }
        let mut config = rustconn_core::DynamicFolderConfig::new(String::new());
        config.proxmox = Some(request.source);
        group.dynamic_folder = Some(config);
        if let Err(e) = state_mut.update_group(group_id, group) {
            discard_empty_group(&mut state_mut, group_id);
            return Err(e);
        }

        if let Some(ref password) = request.password {
            let groups = state_mut.list_groups_owned();
            if let Some(grp) = state_mut.get_group(group_id) {
                let group_path =
                    rustconn_core::secret::KeePassHierarchy::build_group_entry_path(grp, &groups);
                crate::state::save_group_password_to_vault(
                    state_mut.settings(),
                    &groups,
                    group_id,
                    &group_path,
                    &group_id.to_string(),
                    &username,
                    password,
                );
            }
        }
        drop(state_mut);

        let state = state.clone();
        let sidebar = sidebar.clone();
        let toast = toast.clone();
        let password = request.password;
        glib::idle_add_local_once(move || {
            Self::reload_sidebar_preserving_state(&state, &sidebar);
            Self::refresh_dynamic_folder(&state, &sidebar, &toast, group_id, password);
        });
        Ok(())
    }
}

/// Removes the folder `create_proxmox_folder` made when a later step failed,
/// so a failed wizard does not leave an empty, ordinary folder in the tree.
fn discard_empty_group(state: &mut crate::state::AppState, group_id: uuid::Uuid) {
    if let Err(e) = state.delete_group(group_id) {
        tracing::warn!(%e, "Could not remove the folder a failed Proxmox VE wizard created");
    }
}
