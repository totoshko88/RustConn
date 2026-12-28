//! Credential resolution for connection startup
//!
//! Extracted from `window/mod.rs` — handles vault lookups, caching,
//! and password prompts before handing off to protocol-specific starters.

use super::*;

/// Whether a sidebar that an activation closed (`shown_before`, `shown_now`)
/// is to be closed once the session starts.
const fn closes_on_start(shown_before: bool, shown_now: bool) -> bool {
    shown_before && !shown_now
}

/// Finds out whether this activation is one that closes the fullscreen
/// sidebar ([`fullscreen_header::close_sidebar_for_session`] decides: it
/// closes only for a click or key press over a fullscreen window), and puts
/// the sidebar back as it was. Returns its split view when it is to be closed
/// later, when the session has started.
fn sidebar_close_on_start(widget: &impl IsA<gtk4::Widget>) -> Option<adw::OverlaySplitView> {
    let split_view = widget
        .ancestor(adw::OverlaySplitView::static_type())
        .and_downcast::<adw::OverlaySplitView>()?;
    let shown_before = split_view.shows_sidebar();
    fullscreen_header::close_sidebar_for_session(widget);
    let closes = closes_on_start(shown_before, split_view.shows_sidebar());
    split_view.set_show_sidebar(shown_before);
    closes.then_some(split_view)
}

impl MainWindow {
    /// Starts a connection with credential resolution
    ///
    /// This method implements the credential resolution flow:
    /// 1. Check the connection's `password_source` setting
    /// 2. Try to resolve credentials from configured backends (`KeePass`, Keyring)
    /// 3. Fall back to cached credentials if available
    /// 4. Prompt user if no credentials found and required
    ///
    /// Uses async credential resolution to avoid blocking the GTK main thread.
    pub(crate) fn start_connection_with_credential_resolution(
        state: SharedAppState,
        notebook: SharedNotebook,
        split_view: SharedSplitView,
        sidebar: SharedSidebar,
        monitoring: types::SharedMonitoring,
        connection_id: Uuid,
        activity: Option<types::SharedActivityCoordinator>,
    ) {
        // A prompt may still be cancelled, so the sidebar closes when the
        // session starts, not now.
        let close_on_start = sidebar_close_on_start(sidebar.widget());
        let launches_unobserved = state.try_borrow().ok().and_then(|s| {
            s.get_connection(connection_id)
                .map(|c| c.protocol_config.protocol_type())
        }) == Some(rustconn_core::models::ProtocolType::Sftp);
        let observer = close_on_start.map(|split_view| {
            if launches_unobserved {
                // The SFTP start asks nothing and reports no session.
                split_view.set_show_sidebar(false);
            }
            let split_view = split_view.downgrade();
            types::SessionStartObserver::new(move |_| {
                if let Some(split_view) = split_view.upgrade() {
                    split_view.set_show_sidebar(false);
                }
            })
        });
        Self::start_connection_with_credential_resolution_observed(
            state,
            notebook,
            split_view,
            sidebar,
            monitoring,
            connection_id,
            activity,
            observer,
        );
    }

    /// Starts a connection and observes the exact session UUID it creates.
    #[expect(
        clippy::too_many_arguments,
        reason = "extends the stable start wrapper with one optional observer"
    )]
    pub(crate) fn start_connection_with_credential_resolution_observed(
        state: SharedAppState,
        notebook: SharedNotebook,
        split_view: SharedSplitView,
        sidebar: SharedSidebar,
        monitoring: types::SharedMonitoring,
        connection_id: Uuid,
        activity: Option<types::SharedActivityCoordinator>,
        observer: Option<types::SessionStartObserver>,
    ) {
        // Jump host failover comes first: RDP and SFTP never reach
        // `start_connection_inner`, and the credentials to unlock depend on the
        // gateway that gets chosen.
        let retry = {
            let state = state.clone();
            let notebook = notebook.clone();
            let split_view = split_view.clone();
            let sidebar = sidebar.clone();
            let monitoring = Rc::clone(&monitoring);
            let activity = activity.clone();
            let observer = observer.clone();
            move || {
                Self::start_connection_with_credential_resolution_observed(
                    state,
                    notebook,
                    split_view,
                    sidebar,
                    monitoring,
                    connection_id,
                    activity,
                    observer,
                );
            }
        };
        if super::protocols::start_gateway_probe(&state, connection_id, retry) {
            return;
        }

        // Acquire busy guard — spinner shows while connection is in progress.
        // The guard is moved into closures so it stays alive until the
        // connection completes (or the credential dialog is dismissed).
        let busy_guard = acquire_busy_guard();

        // Get connection info and cached credentials (fast, non-blocking)
        let (protocol_type, cached_credentials, wait_startup) = {
            let Ok(state_ref) = state.try_borrow() else {
                tracing::warn!("Could not borrow state for credential resolution");
                drop(busy_guard);
                return;
            };

            let conn = match state_ref.get_connection(connection_id) {
                Some(c) => c,
                None => return,
            };

            let protocol_type = conn.protocol_config.protocol_type();

            let cached = state_ref.get_cached_credentials(connection_id).map(|c| {
                use secrecy::ExposeSecret;
                use zeroize::Zeroizing;
                (
                    c.username.clone(),
                    Zeroizing::new(c.password.expose_secret().to_string()),
                    c.domain.clone(),
                )
            });

            // A jump host's password is looked up on the GTK thread at launch,
            // so the startup keyring reads must be done by then.
            let wait_startup = state_ref.connect_waits_for_startup_keyring(conn);

            (protocol_type, cached, wait_startup)
        };

        // SFTP via mc uses SSH key in agent — skip vault credential
        // resolution entirely to avoid ~12s of sequential Bitwarden
        // CLI calls that mc never uses.
        if protocol_type == rustconn_core::models::ProtocolType::Sftp {
            crate::state::run_after_startup_keyring(&state.clone(), wait_startup, move || {
                drop(busy_guard);
                Self::handle_sftp_connect(
                    &state,
                    &notebook,
                    Some(&sidebar),
                    Some(&split_view),
                    connection_id,
                );
            });
            return;
        }

        // Web bookmarks: If credentials are configured (Vault/Variable), resolve
        // them first so they are cached for autofill. Otherwise skip resolution.
        if protocol_type == rustconn_core::models::ProtocolType::Web {
            let needs_web_credentials = {
                let Ok(state_ref) = state.try_borrow() else {
                    drop(busy_guard);
                    return;
                };
                state_ref.get_connection(connection_id).is_some_and(|c| {
                    matches!(
                        c.password_source,
                        rustconn_core::models::PasswordSource::Vault
                            | rustconn_core::models::PasswordSource::Variable(_)
                            | rustconn_core::models::PasswordSource::Script(_)
                    )
                })
            };

            if !needs_web_credentials || cached_credentials.is_some() {
                // No vault credentials needed, or already cached — launch immediately
                drop(busy_guard);
                Self::handle_web_connect_observed(
                    &state,
                    &notebook,
                    &sidebar,
                    connection_id,
                    observer.clone(),
                );
                return;
            }
            // Fall through to async vault resolution below — after resolution
            // completes, handle_resolved_credentials will be called which routes
            // to handle_web_connect for Web protocol.
        }

        // Skip async credential resolution for connections that don't use
        // vault passwords (None = SSH key / no password, Prompt = ask user).
        // This avoids ~12s of sequential Bitwarden CLI calls for connections
        // that never need vault credentials.
        let needs_vault_resolution = {
            let Ok(state_ref) = state.try_borrow() else {
                drop(busy_guard);
                return;
            };
            let preferred_backend = state_ref.settings().secrets.preferred_backend;
            state_ref
                .get_connection(connection_id)
                .map(|c| {
                    // Skip vault lookup for connections that don't need it
                    if matches!(
                        c.password_source,
                        rustconn_core::models::PasswordSource::None
                            | rustconn_core::models::PasswordSource::Prompt
                    ) {
                        return false;
                    }
                    // Already asked this backend and it had nothing. Repeating
                    // the question is what made issue #307's reporter wait
                    // several seconds before every connection, and the answer
                    // cannot have changed without passing through one of the
                    // invalidation hooks — or through the TTL.
                    //
                    // Restricted to `Vault` because that is the only source a
                    // record can be made for: `VaultEntryMissing` is produced by
                    // the vault branch alone. Consulting it for `Variable`,
                    // `Inherit` or `Script` would let a record made while the
                    // connection was on `Vault` suppress a resolution that reads
                    // somewhere else entirely, and switching the source writes no
                    // credential and moves no key, so nothing would invalidate it.
                    //
                    // Note also where this sits: after the source checks and
                    // before anything expensive. It caches the lookup, not the
                    // decision of whether a password is needed, so a stale record
                    // can only cost a connection the password it would have
                    // found, never hand it the wrong one.
                    if c.password_source == rustconn_core::models::PasswordSource::Vault
                        && crate::vault_miss_cache::known_missing(connection_id, preferred_backend)
                    {
                        tracing::debug!(
                            %connection_id,
                            ?preferred_backend,
                            "Vault already known to have no entry for this connection — skipping lookup"
                        );
                        return false;
                    }
                    // Zero Trust providers other than Custom Command authenticate
                    // through their own CLI (SSO, device code, cloud profile), so a
                    // vault lookup would only add latency. Custom Command is the
                    // exception: its template may reference `${password}`, which
                    // resolves from the stored password (issue #151).
                    if let rustconn_core::ProtocolConfig::ZeroTrust(ref zt) = c.protocol_config {
                        return matches!(
                            zt.provider,
                            rustconn_core::models::ZeroTrustProvider::Generic
                        );
                    }
                    true
                })
                .unwrap_or(false)
        };

        if !needs_vault_resolution {
            let observer = observer.clone();
            crate::state::run_after_startup_keyring(&state.clone(), wait_startup, move || {
                drop(busy_guard);
                Self::handle_resolved_credentials(
                    state,
                    notebook,
                    split_view,
                    sidebar,
                    monitoring,
                    connection_id,
                    protocol_type,
                    None,
                    None,
                    activity,
                    observer,
                );
            });
            return;
        }

        // If we have cached credentials, use them immediately (no async needed)
        if let Some((username, password, domain)) = cached_credentials {
            let observer = observer.clone();
            crate::state::run_after_startup_keyring(&state.clone(), wait_startup, move || {
                let _busy_guard = busy_guard;
                Self::handle_resolved_credentials(
                    state,
                    notebook,
                    split_view,
                    sidebar,
                    monitoring,
                    connection_id,
                    protocol_type,
                    Some(rustconn_core::Credentials::with_password(
                        &username,
                        password.as_str(),
                    )),
                    Some((username, password, domain)),
                    activity,
                    observer,
                );
            });
            return;
        }

        // Resolve credentials asynchronously to avoid blocking GTK main thread
        let state_clone = state.clone();
        let notebook_clone = notebook.clone();
        let split_view_clone = split_view.clone();
        let sidebar_clone = sidebar.clone();
        let monitoring_clone = monitoring.clone();
        let activity_clone = activity;
        let observer_clone = observer;

        {
            let Ok(state_ref) = state.try_borrow() else {
                tracing::warn!("Could not borrow state for async credential resolution");
                return;
            };

            // Captured here, not read again in the callback. The resolver works
            // from a settings snapshot taken at this point, so a backend read
            // later would name the wrong vault if the user changed it while the
            // lookup was in flight — and could attribute a miss to a KeePass
            // backend, which never produces one, leaving a record the gate would
            // then honour (#307).
            let resolved_against = state_ref.settings().secrets.preferred_backend;

            // Handle CredentialResolutionResult variants with appropriate dialogs
            crate::state::resolve_credentials_gtk(&state, connection_id, move |result| {
                // Keep busy guard alive until the callback completes
                use rustconn_core::sync::CredentialResolutionResult;
                let _busy_guard = busy_guard;

                let resolution = match result {
                    Ok(r) => r,
                    Err(e) => {
                        tracing::warn!("Failed to resolve credentials: {e}");
                        // Fall through with no credentials — protocol handler will prompt if needed
                        CredentialResolutionResult::NotNeeded
                    }
                };

                match resolution {
                    CredentialResolutionResult::Resolved(creds) => {
                        Self::handle_resolved_credentials(
                            state_clone,
                            notebook_clone,
                            split_view_clone,
                            sidebar_clone,
                            monitoring_clone,
                            connection_id,
                            protocol_type,
                            Some(creds),
                            None,
                            activity_clone,
                            observer_clone.clone(),
                        );
                    }
                    CredentialResolutionResult::NotNeeded => {
                        Self::handle_resolved_credentials(
                            state_clone,
                            notebook_clone,
                            split_view_clone,
                            sidebar_clone,
                            monitoring_clone,
                            connection_id,
                            protocol_type,
                            None,
                            None,
                            activity_clone,
                            observer_clone.clone(),
                        );
                    }
                    CredentialResolutionResult::VariableMissing {
                        variable_name,
                        description,
                        ..
                    } => {
                        // Show variable setup dialog so the user can enter the value
                        let conn_name = state_clone
                            .try_borrow()
                            .ok()
                            .and_then(|s| s.get_connection(connection_id).map(|c| c.name.clone()))
                            .unwrap_or_default();
                        // Build dynamic backend list: configured preferred backend + LibSecret fallback.
                        let (backend_names_owned, backend_types) = {
                            let preferred = state_clone
                                .try_borrow()
                                .ok()
                                .map(|s| s.settings().secrets.preferred_backend)
                                .unwrap_or_default();

                            let mut names: Vec<String> = Vec::new();
                            let mut types: Vec<rustconn_core::config::SecretBackendType> =
                                Vec::new();

                            // Add preferred backend first (if it's not LibSecret)
                            match preferred {
                                rustconn_core::config::SecretBackendType::KeePassXc
                                | rustconn_core::config::SecretBackendType::KdbxFile => {
                                    names.push("KeePassXC".to_string());
                                    types.push(preferred);
                                }
                                rustconn_core::config::SecretBackendType::Bitwarden => {
                                    names.push("Bitwarden".to_string());
                                    types.push(preferred);
                                }
                                rustconn_core::config::SecretBackendType::OnePassword => {
                                    names.push("1Password".to_string());
                                    types.push(preferred);
                                }
                                rustconn_core::config::SecretBackendType::Passbolt => {
                                    names.push("Passbolt".to_string());
                                    types.push(preferred);
                                }
                                rustconn_core::config::SecretBackendType::Pass => {
                                    names.push("Pass".to_string());
                                    types.push(preferred);
                                }
                                rustconn_core::config::SecretBackendType::ProtonPass => {
                                    names.push("Proton Pass".to_string());
                                    types.push(preferred);
                                }
                                rustconn_core::config::SecretBackendType::MacOsKeychain => {
                                    names.push("macOS Keychain".to_string());
                                    types.push(preferred);
                                }
                                rustconn_core::config::SecretBackendType::LibSecret => {}
                                rustconn_core::config::SecretBackendType::EncryptedFile => {
                                    // App-managed encrypted file: a real,
                                    // selectable storage target (unlike LibSecret,
                                    // which is only offered as the fallback below).
                                    // Descriptive label → i18n (not a brand name).
                                    names.push(crate::i18n::i18n("Encrypted file"));
                                    types.push(preferred);
                                }
                                rustconn_core::config::SecretBackendType::PortableEncryptedFile => {
                                    names.push(crate::i18n::i18n("Portable encrypted file"));
                                    types.push(preferred);
                                }
                            }

                            // Always add LibSecret as fallback option
                            names.push("LibSecret".to_string());
                            types.push(rustconn_core::config::SecretBackendType::LibSecret);

                            (names, types)
                        };

                        let backend_refs: Vec<&str> =
                            backend_names_owned.iter().map(|s| s.as_str()).collect();

                        {
                            let state_var = state_clone.clone();
                            let notebook_var = notebook_clone.clone();
                            let split_var = split_view_clone.clone();
                            let sidebar_var = sidebar_clone.clone();
                            let monitoring_var = monitoring_clone.clone();
                            let activity_var = activity_clone.clone();
                            let observer_var = observer_clone.clone();
                            let variable_name_owned = variable_name.clone();

                            crate::dialogs::show_variable_setup_dialog(
                                notebook_clone.widget(),
                                &conn_name,
                                &variable_name,
                                description.as_deref(),
                                &backend_refs,
                                move |response| {
                                    if let crate::dialogs::VariableSetupResponse::Save {
                                        value,
                                        backend_index,
                                    } = response
                                    {
                                        // Map dialog backend index to SecretBackendType using the dynamic list
                                        let selected_backend = backend_types
                                            .get(backend_index as usize)
                                            .copied()
                                            .unwrap_or(
                                                rustconn_core::config::SecretBackendType::LibSecret,
                                            );

                                        // Save the variable value using the user-selected backend
                                        let save_ok = if let Ok(state_ref) = state_var.try_borrow()
                                        {
                                            let mut settings = state_ref.settings().secrets.clone();
                                            // Override preferred_backend to match user's choice
                                            settings.preferred_backend = selected_backend;
                                            match crate::state::save_variable_to_vault(
                                                &settings,
                                                &variable_name_owned,
                                                &value,
                                            ) {
                                                Ok(()) => true,
                                                Err(e) => {
                                                    tracing::error!(
                                                        var_name = %variable_name_owned,
                                                        error = %e,
                                                        "Failed to save variable to vault"
                                                    );
                                                    // The value just typed is gone and the
                                                    // connection did not start: a dialog,
                                                    // not a toast (gnome-hig.md).
                                                    if let Some(root) = notebook_var.widget().root()
                                                        && let Some(window) =
                                                            root.downcast_ref::<gtk4::Window>()
                                                    {
                                                        crate::alert::show_error(
                                                            window,
                                                            &crate::i18n::i18n(
                                                                "Variable Not Saved",
                                                            ),
                                                            &crate::i18n::i18n_f(
                                                                "The value of variable “{}” could not be saved, so the connection was not started: {}. Check the secret backend in Settings, then connect again.",
                                                                &[&variable_name_owned, &e],
                                                            ),
                                                        );
                                                    }
                                                    false
                                                }
                                            }
                                        } else {
                                            false
                                        };
                                        if save_ok {
                                            // Retry with the newly saved variable
                                            Self::handle_resolved_credentials(
                                                state_var.clone(),
                                                notebook_var.clone(),
                                                split_var.clone(),
                                                sidebar_var.clone(),
                                                monitoring_var.clone(),
                                                connection_id,
                                                protocol_type,
                                                None,
                                                None,
                                                activity_var.clone(),
                                                observer_var.clone(),
                                            );
                                        }
                                    }
                                    // Cancel — do nothing, connection is not started
                                },
                            );
                        }
                    }
                    CredentialResolutionResult::BackendNotConfigured { required_backend } => {
                        // Show backend missing dialog
                        {
                            let state_be = state_clone.clone();
                            let notebook_be = notebook_clone.clone();
                            let split_be = split_view_clone.clone();
                            let sidebar_be = sidebar_clone.clone();
                            let monitoring_be = monitoring_clone.clone();
                            let activity_be = activity_clone.clone();
                            let observer_be = observer_clone.clone();

                            crate::dialogs::show_backend_missing_dialog(
                                notebook_clone.widget(),
                                required_backend,
                                move |response| {
                                    match response {
                                        crate::dialogs::BackendMissingResponse::EnterManually => {
                                            // Proceed without credentials — protocol handler will prompt
                                            Self::handle_resolved_credentials(
                                                state_be.clone(),
                                                notebook_be.clone(),
                                                split_be.clone(),
                                                sidebar_be.clone(),
                                                monitoring_be.clone(),
                                                connection_id,
                                                protocol_type,
                                                None,
                                                None,
                                                activity_be.clone(),
                                                observer_be.clone(),
                                            );
                                        }
                                        crate::dialogs::BackendMissingResponse::OpenSettings => {
                                            // Connection not started — open settings so user can configure backend
                                            tracing::info!(
                                                "User chose to open settings to configure secret backend"
                                            );
                                            // No session starts, so nothing else
                                            // clears the row's "connecting" icon.
                                            sidebar_be.update_connection_status(
                                                &connection_id.to_string(),
                                                "",
                                            );
                                            if let Some(root) = notebook_be.widget().root()
                                                && let Some(win) =
                                                    root.downcast_ref::<gtk4::Window>()
                                            {
                                                gtk4::prelude::WidgetExt::activate_action(
                                                    win,
                                                    "win.settings-secrets",
                                                    None,
                                                )
                                                .ok();
                                            }
                                        }
                                    }
                                },
                            );
                        }
                    }
                    CredentialResolutionResult::VaultEntryMissing {
                        connection_name,
                        lookup_key,
                    } => {
                        // Vault entry not found — proceed without credentials; the
                        // protocol handler prompts for a password if it needs one.
                        tracing::info!(
                            %connection_name,
                            %lookup_key,
                            "Vault entry not found — user will be prompted for password"
                        );

                        // Remember the answer so the next connection to this host
                        // does not pay for it again, and decide whether the notice
                        // is worth showing at all (#307).
                        crate::vault_miss_cache::note_missing(connection_id, resolved_against);
                        let announce = match state_clone.try_borrow() {
                            Ok(state_ref) => state_ref
                                .get_connection(connection_id)
                                .is_none_or(rustconn_core::Connection::expects_password_prompt),
                            // Cannot read the connection, so cannot judge. Show it.
                            Err(_) => true,
                        };

                        // The toast said "You will be prompted for a password",
                        // which is untrue for a key-authenticated connection: it
                        // has no password to be missing and nothing will prompt
                        // for one. Issue #307's reporter saw that warning before
                        // every connection and reasonably read it as a fault.
                        if announce
                            && let Some(root) = notebook_clone.widget().root()
                            && let Some(window) = root.downcast_ref::<gtk4::Window>()
                        {
                            crate::toast::show_toast_on_window(
                                window,
                                &crate::i18n::i18n_f(
                                    "Vault entry not found for '{}'. You will be prompted for a password.",
                                    &[&connection_name],
                                ),
                                crate::toast::ToastType::Warning,
                            );
                        }
                        Self::handle_resolved_credentials(
                            state_clone,
                            notebook_clone,
                            split_view_clone,
                            sidebar_clone,
                            monitoring_clone,
                            connection_id,
                            protocol_type,
                            None,
                            None,
                            activity_clone,
                            observer_clone.clone(),
                        );
                    }
                    CredentialResolutionResult::KdbxLocked {
                        profile,
                        kdbx_path,
                        connection_id: conn_id,
                    } => {
                        // KDBX database needs unlocking — show on-demand unlock
                        // dialog (#273). On success, store the password in memory
                        // and retry credential resolution for the connection.
                        let Some((key_file, yubikey_slot)) =
                            state_clone.try_borrow().ok().and_then(|s| {
                                let all = &s.settings().secrets;
                                let secrets =
                                    all.has_profile(profile).then(|| all.for_profile(profile))?;
                                Some((
                                    secrets.kdbx_key_file.clone(),
                                    secrets.kdbx_yubikey_slot.clone(),
                                ))
                            })
                        else {
                            return;
                        };

                        {
                            let state_unlock = state_clone.clone();
                            let notebook_unlock = notebook_clone.clone();
                            let split_unlock = split_view_clone.clone();
                            let sidebar_unlock = sidebar_clone.clone();
                            let monitoring_unlock = monitoring_clone.clone();
                            let activity_unlock = activity_clone.clone();
                            let observer_unlock = observer_clone.clone();

                            crate::dialogs::show_kdbx_unlock_dialog(
                                notebook_clone.widget(),
                                &kdbx_path,
                                key_file.as_deref(),
                                yubikey_slot.as_deref(),
                                true,
                                move |response| {
                                    match response {
                                        crate::dialogs::KdbxUnlockResponse::Unlocked {
                                            password,
                                        } => {
                                            // Store the verified password in AppState for
                                            // the remainder of the session (never persisted).
                                            if !state_unlock.try_borrow_mut().is_ok_and(|mut s| {
                                                s.unlock_kdbx_profile(profile, password)
                                            }) {
                                                return;
                                            }
                                            // Secret global variables the locked
                                            // database could not answer are asked again.

                                            // Retry credential resolution — now kdbx_password
                                            // is available and the lookup will succeed.
                                            Self::start_connection_with_credential_resolution_observed(
                                                state_unlock.clone(),
                                                notebook_unlock.clone(),
                                                split_unlock.clone(),
                                                sidebar_unlock.clone(),
                                                monitoring_unlock.clone(),
                                                conn_id,
                                                activity_unlock.clone(),
                                                observer_unlock.clone(),
                                            );
                                        }
                                        crate::dialogs::KdbxUnlockResponse::Cancel => {
                                            // User cancelled — connection is not started
                                        }
                                    }
                                },
                            );
                        }
                    }
                    CredentialResolutionResult::BitwardenLocked {
                        data_dir,
                        connection_id: conn_id,
                    } => {
                        // The vault is locked and its master password is not
                        // stored: ask for it here, in the context of this
                        // connection. Cancel and "Enter Password Instead" are
                        // remembered for the session, so the next connection to
                        // this account asks for its own password at once.
                        let (label, connection_name) = state_clone
                            .try_borrow()
                            .ok()
                            .map(|s| {
                                let secrets = &s.settings().secrets;
                                let profile = s.get_connection(conn_id).and_then(|c| {
                                    rustconn_core::secret::password_route(c, &s.list_groups_owned())
                                        .0
                                });
                                let label = profile
                                    .and_then(|id| {
                                        secrets.backend_profiles.iter().find(|p| p.id == id)
                                    })
                                    .map_or_else(
                                        || {
                                            crate::vault_ops::backend_display_name(
                                                rustconn_core::config::SecretBackendType::Bitwarden,
                                            )
                                        },
                                        |p| p.name.clone(),
                                    );
                                let name = s
                                    .get_connection(conn_id)
                                    .map(|c| c.name.clone())
                                    .unwrap_or_default();
                                (label, name)
                            })
                            .unwrap_or_default();

                        let state_unlock = state_clone.clone();
                        let notebook_unlock = notebook_clone.clone();
                        let split_unlock = split_view_clone.clone();
                        let sidebar_unlock = sidebar_clone.clone();
                        let monitoring_unlock = monitoring_clone.clone();
                        let activity_unlock = activity_clone.clone();
                        let observer_unlock = observer_clone.clone();
                        let dir_answer = data_dir.clone();

                        crate::dialogs::show_bitwarden_unlock_dialog(
                            notebook_clone.widget(),
                            &label,
                            data_dir,
                            &crate::dialogs::BitwardenUnlockContext::Connection(connection_name),
                            move |response| {
                                use crate::dialogs::BitwardenUnlockResponse as R;
                                match response {
                                    R::Unlocked => {
                                        // Retry: the session is held now, so the
                                        // lookup goes through.
                                        Self::start_connection_with_credential_resolution_observed(
                                            state_unlock.clone(),
                                            notebook_unlock.clone(),
                                            split_unlock.clone(),
                                            sidebar_unlock.clone(),
                                            monitoring_unlock.clone(),
                                            conn_id,
                                            activity_unlock.clone(),
                                            observer_unlock.clone(),
                                        );
                                    }
                                    R::EnterPasswordInstead => {
                                        crate::secret_lock::remember_dismissal(
                                            dir_answer.as_deref(),
                                        );
                                        // No credentials: the protocol handler
                                        // asks for the password itself.
                                        Self::handle_resolved_credentials(
                                            state_unlock.clone(),
                                            notebook_unlock.clone(),
                                            split_unlock.clone(),
                                            sidebar_unlock.clone(),
                                            monitoring_unlock.clone(),
                                            conn_id,
                                            protocol_type,
                                            None,
                                            None,
                                            activity_unlock.clone(),
                                            observer_unlock.clone(),
                                        );
                                    }
                                    R::Cancel => {
                                        crate::secret_lock::remember_dismissal(
                                            dir_answer.as_deref(),
                                        );
                                        // The connection is not started; clear the
                                        // row's "connecting" icon.
                                        sidebar_unlock
                                            .update_connection_status(&conn_id.to_string(), "");
                                    }
                                }
                            },
                        );
                    }
                    CredentialResolutionResult::PortableFileLocked {
                        profile,
                        file_path,
                        connection_id: conn_id,
                    } => {
                        // Portable credential file needs unlocking — show passphrase
                        // dialog. On success, store the passphrase in settings and
                        // retry credential resolution.
                        {
                            let state_unlock = state_clone.clone();
                            let notebook_unlock = notebook_clone.clone();
                            let split_unlock = split_view_clone.clone();
                            let sidebar_unlock = sidebar_clone.clone();
                            let monitoring_unlock = monitoring_clone.clone();
                            let activity_unlock = activity_clone.clone();
                            let observer_unlock = observer_clone.clone();

                            crate::dialogs::show_portable_unlock_dialog(
                                notebook_clone.widget(),
                                &file_path,
                                true,
                                move |response| {
                                    match response {
                                        crate::dialogs::PortableUnlockResponse::Unlocked {
                                            passphrase,
                                        } => {
                                            // Store the verified passphrase for the rest of
                                            // the session, in both places that need it: the
                                            // settings field the GUI paths read, and the
                                            // manager's backend, which no settings change
                                            // will rebuild (the runtime passphrase is
                                            // excluded from SecretSettings equality).
                                            if !state_unlock.try_borrow_mut().is_ok_and(|mut s| {
                                                s.unlock_portable_profile(profile, passphrase)
                                            }) {
                                                return;
                                            }

                                            // Retry credential resolution — now portable_passphrase
                                            // is available and the backend can decrypt.
                                            Self::start_connection_with_credential_resolution_observed(
                                                state_unlock.clone(),
                                                notebook_unlock.clone(),
                                                split_unlock.clone(),
                                                sidebar_unlock.clone(),
                                                monitoring_unlock.clone(),
                                                conn_id,
                                                activity_unlock.clone(),
                                                observer_unlock.clone(),
                                            );
                                        }
                                        crate::dialogs::PortableUnlockResponse::Cancel => {
                                            // User cancelled — connection is not started
                                        }
                                    }
                                },
                            );
                        }
                    }
                }
            });
        }
    }

    /// Handles resolved credentials, prompting for interactive `@ask:` variables
    /// first, then starting the appropriate connection.
    ///
    /// This is called either immediately (if cached credentials exist) or from
    /// the async callback (after credential resolution completes). It is the one
    /// convergence point every protocol passes through before substitution, so
    /// the ASK prompt is gathered here: if the connection references any
    /// interactive variable not already answered, a dialog collects the values,
    /// stores them on the state (session-only), and re-enters — otherwise the
    /// launch proceeds straight to [`Self::handle_resolved_credentials_after_ask`].
    /// Cancelling the dialog aborts the connection and clears the "connecting"
    /// status.
    #[expect(
        clippy::too_many_arguments,
        reason = "function parameters mirror upstream API or struct fields 1:1; bundling into a struct only restates the field list"
    )]
    fn handle_resolved_credentials(
        state: SharedAppState,
        notebook: SharedNotebook,
        split_view: SharedSplitView,
        sidebar: SharedSidebar,
        monitoring: types::SharedMonitoring,
        connection_id: Uuid,
        protocol_type: rustconn_core::ProtocolType,
        resolved_credentials: Option<rustconn_core::Credentials>,
        cached_credentials: Option<(String, zeroize::Zeroizing<String>, String)>,
        activity: Option<types::SharedActivityCoordinator>,
        observer: Option<types::SessionStartObserver>,
    ) {
        // Gather the interactive prompts this connection still needs. Answers
        // already stored (this connect's earlier round) are excluded because
        // they are seeded as connection variables, so a resolved `@ask:` is no
        // longer a directive and re-entry does not loop.
        let ask_requests = {
            let Ok(state_ref) = state.try_borrow() else {
                return;
            };
            let Some(conn) = state_ref.get_connection(connection_id) else {
                return;
            };
            let conn = conn.clone();
            drop(state_ref);
            // The scan looks for prompts only; no secret is read for it (issue #516).
            let globals = super::protocols::globals_for_ask_scan(&state, connection_id);
            super::protocols::collect_connection_ask_requests(&conn, &globals)
        };

        if !ask_requests.is_empty() {
            let conn_name = state
                .try_borrow()
                .ok()
                .and_then(|s| s.get_connection(connection_id).map(|c| c.name.clone()))
                .unwrap_or_default();

            let state_cb = state.clone();
            let notebook_cb = notebook.clone();
            let split_cb = split_view.clone();
            let sidebar_cb = sidebar.clone();
            let monitoring_cb = monitoring.clone();
            let observer_cb = observer.clone();
            let resolved_cb = resolved_credentials.clone();
            let cached_cb = cached_credentials.clone();
            let activity_cb = activity.clone();

            crate::dialogs::show_ask_dialog(
                notebook.widget(),
                &conn_name,
                &ask_requests,
                move |answers| match answers {
                    Some(answers) => {
                        // Store the answers, then re-enter. On re-entry the
                        // stored answers shadow the `@ask:` directives, so
                        // collection returns empty and the launch proceeds.
                        if let Ok(mut state_mut) = state_cb.try_borrow_mut() {
                            state_mut.set_ask_answers(connection_id, answers);
                        }
                        Self::handle_resolved_credentials(
                            state_cb.clone(),
                            notebook_cb.clone(),
                            split_cb.clone(),
                            sidebar_cb.clone(),
                            monitoring_cb.clone(),
                            connection_id,
                            protocol_type,
                            resolved_cb.clone(),
                            cached_cb.clone(),
                            activity_cb.clone(),
                            observer_cb.clone(),
                        );
                    }
                    None => {
                        // Cancelled — do not connect; clear the spinner.
                        sidebar_cb
                            .update_connection_status(&connection_id.to_string(), "disconnected");
                    }
                },
            );
            return;
        }

        Self::handle_resolved_credentials_after_ask(
            state,
            notebook,
            split_view,
            sidebar,
            monitoring,
            connection_id,
            protocol_type,
            resolved_credentials,
            cached_credentials,
            activity,
            observer,
        );
    }

    /// Starts the appropriate connection once interactive variables (if any)
    /// have been answered. See [`Self::handle_resolved_credentials`].
    ///
    /// First warms the session cache with the passwords of the jump hosts the
    /// launch routes through, on a worker thread (D2-03): the launch code reads
    /// them from the cache only and never asks the vault on the GTK thread. With
    /// nothing to read (no jump host, or all cached) it runs at once.
    #[expect(
        clippy::too_many_arguments,
        reason = "function parameters mirror upstream API or struct fields 1:1; bundling into a struct only restates the field list"
    )]
    fn handle_resolved_credentials_after_ask(
        state: SharedAppState,
        notebook: SharedNotebook,
        split_view: SharedSplitView,
        sidebar: SharedSidebar,
        monitoring: types::SharedMonitoring,
        connection_id: Uuid,
        protocol_type: rustconn_core::ProtocolType,
        resolved_credentials: Option<rustconn_core::Credentials>,
        cached_credentials: Option<(String, zeroize::Zeroizing<String>, String)>,
        activity: Option<types::SharedActivityCoordinator>,
        observer: Option<types::SessionStartObserver>,
    ) {
        let ids = state
            .try_borrow()
            .map(|s| s.jump_password_ids(connection_id))
            .unwrap_or_default();
        let warm_state = state.clone();
        crate::state::warm_connection_passwords(&warm_state, &ids, move || {
            Self::launch_with_credentials(
                state,
                notebook,
                split_view,
                sidebar,
                monitoring,
                connection_id,
                protocol_type,
                resolved_credentials,
                cached_credentials,
                activity,
                observer,
            );
        });
    }

    /// The launch itself, once the passwords it reads are cached. See
    /// [`Self::handle_resolved_credentials_after_ask`].
    #[expect(
        clippy::too_many_arguments,
        reason = "function parameters mirror upstream API or struct fields 1:1; bundling into a struct only restates the field list"
    )]
    fn launch_with_credentials(
        state: SharedAppState,
        notebook: SharedNotebook,
        split_view: SharedSplitView,
        sidebar: SharedSidebar,
        monitoring: types::SharedMonitoring,
        connection_id: Uuid,
        protocol_type: rustconn_core::ProtocolType,
        resolved_credentials: Option<rustconn_core::Credentials>,
        cached_credentials: Option<(String, zeroize::Zeroizing<String>, String)>,
        activity: Option<types::SharedActivityCoordinator>,
        observer: Option<types::SessionStartObserver>,
    ) {
        use rustconn_core::models::ProtocolType;

        match protocol_type {
            ProtocolType::Rdp => {
                Self::handle_rdp_credentials(
                    state,
                    notebook,
                    split_view,
                    sidebar,
                    connection_id,
                    resolved_credentials,
                    cached_credentials,
                    observer,
                );
            }
            ProtocolType::Vnc => {
                Self::handle_vnc_credentials(
                    state,
                    notebook,
                    split_view,
                    sidebar,
                    monitoring,
                    connection_id,
                    resolved_credentials,
                    cached_credentials,
                    observer,
                );
            }
            ProtocolType::Ssh
            | ProtocolType::Spice
            | ProtocolType::ZeroTrust
            | ProtocolType::Telnet
            | ProtocolType::WinRm
            | ProtocolType::Serial
            | ProtocolType::Kubernetes
            | ProtocolType::Mosh => {
                // For SSH/SPICE, cache credentials if available and start connection.
                // A missing username is not a reason to skip caching: a
                // password-only connection (a Custom Command resolving
                // `${password}`, or a VNC-style login) still needs the resolved
                // secret in the cache, and the empty username is what the
                // connection actually has (issue #151).
                if let Some(ref creds) = resolved_credentials
                    && let Some(password) = creds.expose_password()
                    && let Ok(mut state_mut) = state.try_borrow_mut()
                {
                    let username = creds.username.as_deref().unwrap_or_default();
                    let domain = creds.domain.as_deref().unwrap_or_default();
                    state_mut.cache_credentials(connection_id, username, password, domain);
                }
                Self::start_connection_with_split_observed(
                    &state,
                    &notebook,
                    &split_view,
                    &sidebar,
                    &monitoring,
                    connection_id,
                    activity.as_ref(),
                    observer,
                );
            }
            ProtocolType::Sftp => {
                // SFTP connections open the file manager directly
                Self::handle_sftp_connect(
                    &state,
                    &notebook,
                    Some(&sidebar),
                    Some(&split_view),
                    connection_id,
                );
            }
            ProtocolType::Web => {
                // Web: Embedded mode opens in-tab, System/Custom open externally
                // Cache credentials if available (for autofill / Copy Password)
                if let Some(ref creds) = resolved_credentials
                    && let (Some(username), Some(password)) =
                        (&creds.username, creds.expose_password())
                    && let Ok(mut state_mut) = state.try_borrow_mut()
                {
                    state_mut.cache_credentials(connection_id, username, password, "");
                }
                Self::handle_web_connect_observed(
                    &state,
                    &notebook,
                    &sidebar,
                    connection_id,
                    observer.clone(),
                );
            }
        }
    }

    /// Handles RDP credential resolution and connection start
    #[expect(
        clippy::too_many_arguments,
        reason = "the credential flow carries four UI owners, connection identity, resolved and cached credentials, and observer state"
    )]
    fn handle_rdp_credentials(
        state: SharedAppState,
        notebook: SharedNotebook,
        split_view: SharedSplitView,
        sidebar: SharedSidebar,
        connection_id: Uuid,
        resolved_credentials: Option<rustconn_core::Credentials>,
        cached_credentials: Option<(String, zeroize::Zeroizing<String>, String)>,
        observer: Option<types::SessionStartObserver>,
    ) {
        // Check if port check is needed BEFORE prompting for credentials
        let (should_check, host, port, timeout) = {
            let state_ref = state.borrow();
            let settings = state_ref.settings();
            let conn = state_ref.get_connection(connection_id);
            if let Some(conn) = conn {
                // Centralized probe-bypass logic handles jump host, RDP Gateway, etc.
                let should = conn.should_pre_connect_check(&settings.connection);
                if conn.bypasses_direct_probe() {
                    tracing::debug!(
                        protocol = "rdp",
                        host = %conn.host,
                        "Skipping port check — connection bypasses direct probe"
                    );
                }
                (
                    should,
                    conn.host.clone(),
                    conn.port,
                    settings.connection.port_check_timeout_secs,
                )
            } else {
                return;
            }
        };

        if should_check {
            // Run port check in background thread BEFORE showing password dialog
            let state_clone = state.clone();
            let notebook_clone = notebook.clone();
            let split_view_clone = split_view.clone();
            let sidebar_clone = sidebar.clone();

            crate::utils::spawn_blocking_with_callback(
                move || rustconn_core::check_port(&host, port, timeout),
                move |result| {
                    match result {
                        Ok(_) => {
                            // Port is open, proceed with credential handling
                            Self::handle_rdp_credentials_internal(
                                state_clone,
                                notebook_clone,
                                split_view_clone,
                                sidebar_clone,
                                connection_id,
                                resolved_credentials,
                                cached_credentials,
                                observer.clone(),
                            );
                        }
                        Err(e) => {
                            // Port check failed, show error with retry and update sidebar
                            tracing::warn!("Port check failed for RDP connection: {e}");
                            sidebar_clone
                                .update_connection_status(&connection_id.to_string(), "failed");
                            // Record the failed attempt in history (no session is
                            // created on a port-check failure).
                            if let Ok(mut state_mut) = state_clone.try_borrow_mut()
                                && let Some(conn) = state_mut.get_connection(connection_id).cloned()
                            {
                                let username = conn.username.clone();
                                state_mut.record_connection_attempt_failed(
                                    &conn,
                                    username.as_deref(),
                                    &e.to_string(),
                                );
                            }
                            // The port check's own text: which port, which host,
                            // and refused or timed out.
                            super::session_start::report_connection_failure(
                                &state_clone,
                                &notebook_clone,
                                connection_id,
                                Some(&e.to_string()),
                            );
                        }
                    }
                },
            );
        } else {
            // Port check disabled, proceed directly
            Self::handle_rdp_credentials_internal(
                state,
                notebook,
                split_view,
                sidebar,
                connection_id,
                resolved_credentials,
                cached_credentials,
                observer,
            );
        }
    }

    /// Internal RDP credential handling (after port check)
    #[expect(
        clippy::too_many_arguments,
        reason = "the credential flow carries four UI owners, connection identity, resolved and cached credentials, and observer state"
    )]
    fn handle_rdp_credentials_internal(
        state: SharedAppState,
        notebook: SharedNotebook,
        split_view: SharedSplitView,
        sidebar: SharedSidebar,
        connection_id: Uuid,
        resolved_credentials: Option<rustconn_core::Credentials>,
        cached_credentials: Option<(String, zeroize::Zeroizing<String>, String)>,
        observer: Option<types::SessionStartObserver>,
    ) {
        // Use resolved credentials if available
        if let Some(ref creds) = resolved_credentials
            && let (Some(username), Some(password)) = (&creds.username, creds.expose_password())
        {
            // The vault stores only username + password (domain is saved as
            // None — see save_password_to_vault), so the domain must come from
            // the connection config. Without it, NLA/CredSSP logs in as the
            // bare user instead of DOMAIN\user and the server rejects it with
            // STATUS_LOGON_FAILURE (0xC000006D). The manual/prompt path already
            // forwards conn.domain, so this keeps the vault path consistent.
            let domain = creds
                .domain
                .clone()
                .or_else(|| {
                    if let Ok(s) = state.try_borrow() {
                        s.get_connection(connection_id)
                            .and_then(|c| c.domain.clone())
                    } else {
                        tracing::warn!(
                            "Cannot borrow state for domain lookup; \
                             NLA may fail if the connection requires DOMAIN\\user"
                        );
                        None
                    }
                })
                .unwrap_or_default();
            // Warm the session cache with what the vault just returned. The SSH,
            // VNC and Web branches all do this; RDP did not, so every rapid
            // successive connect re-hit the backend instead of the warm cache —
            // which is what pushed the concurrent-lookup race (a busy backend
            // timing out into a spurious password prompt). Now the second launch
            // takes the cache fast path before any vault call is even attempted.
            if let Ok(mut state_mut) = state.try_borrow_mut() {
                state_mut.cache_credentials(connection_id, username, password, &domain);
            }
            Self::start_rdp_session_with_credentials(
                &state,
                &notebook,
                &split_view,
                &sidebar,
                connection_id,
                username,
                password,
                &domain,
                observer.clone(),
            );
            return;
        }

        // Use cached credentials if available
        if let Some((username, password, domain)) = cached_credentials {
            Self::start_rdp_session_with_credentials(
                &state,
                &notebook,
                &split_view,
                &sidebar,
                connection_id,
                &username,
                &password,
                &domain,
                observer.clone(),
            );
            return;
        }

        // Need to prompt for credentials
        // When password_source is None, try with empty password first —
        // the password dialog will be shown on retry if authentication fails.
        {
            let try_empty = state
                .try_borrow()
                .ok()
                .and_then(|s| s.get_connection(connection_id).cloned())
                .is_some_and(|c| c.password_source == rustconn_core::models::PasswordSource::None);

            if try_empty {
                let username = state
                    .try_borrow()
                    .ok()
                    .and_then(|s| {
                        s.get_connection(connection_id)
                            .and_then(|c| c.username.clone())
                    })
                    .unwrap_or_default();
                Self::start_rdp_session_with_credentials(
                    &state,
                    &notebook,
                    &split_view,
                    &sidebar,
                    connection_id,
                    &username,
                    "",
                    "",
                    observer.clone(),
                );
                return;
            }
        }

        if let Some(window) = notebook
            .widget()
            .ancestor(adw::ApplicationWindow::static_type())
            && let Some(app_window) = window.downcast_ref::<adw::ApplicationWindow>()
        {
            Self::start_rdp_with_password_dialog(
                state,
                notebook,
                split_view,
                sidebar,
                connection_id,
                app_window,
                observer,
            );
        }
    }

    /// Handles VNC credential resolution and connection start
    #[expect(
        clippy::too_many_arguments,
        reason = "function parameters mirror upstream API or struct fields 1:1; bundling into a struct only restates the field list"
    )]
    fn handle_vnc_credentials(
        state: SharedAppState,
        notebook: SharedNotebook,
        split_view: SharedSplitView,
        sidebar: SharedSidebar,
        monitoring: types::SharedMonitoring,
        connection_id: Uuid,
        resolved_credentials: Option<rustconn_core::Credentials>,
        cached_credentials: Option<(String, zeroize::Zeroizing<String>, String)>,
        observer: Option<types::SessionStartObserver>,
    ) {
        // Check if port check is needed BEFORE prompting for credentials
        let (should_check, host, port, timeout) = {
            let state_ref = state.borrow();
            let settings = state_ref.settings();
            let conn = state_ref.get_connection(connection_id);
            if let Some(conn) = conn {
                let should = conn.should_pre_connect_check(&settings.connection);
                (
                    should,
                    conn.host.clone(),
                    conn.port,
                    settings.connection.port_check_timeout_secs,
                )
            } else {
                return;
            }
        };

        if should_check {
            // Run port check in background thread BEFORE showing password dialog
            let state_clone = state.clone();
            let notebook_clone = notebook.clone();
            let split_view_clone = split_view.clone();
            let sidebar_clone = sidebar.clone();
            let monitoring_clone = monitoring.clone();

            crate::utils::spawn_blocking_with_callback(
                move || rustconn_core::check_port(&host, port, timeout),
                move |result| {
                    match result {
                        Ok(_) => {
                            // Port is open, proceed with credential handling
                            Self::handle_vnc_credentials_internal(
                                state_clone,
                                notebook_clone,
                                split_view_clone,
                                sidebar_clone,
                                monitoring_clone,
                                connection_id,
                                resolved_credentials,
                                cached_credentials,
                                observer.clone(),
                            );
                        }
                        Err(e) => {
                            // Port check failed, show error with retry and update sidebar
                            tracing::warn!("Port check failed for VNC connection: {e}");
                            sidebar_clone
                                .update_connection_status(&connection_id.to_string(), "failed");
                            // Record the failed attempt in history (no session is
                            // created on a port-check failure).
                            if let Ok(mut state_mut) = state_clone.try_borrow_mut()
                                && let Some(conn) = state_mut.get_connection(connection_id).cloned()
                            {
                                let username = conn.username.clone();
                                state_mut.record_connection_attempt_failed(
                                    &conn,
                                    username.as_deref(),
                                    &e.to_string(),
                                );
                            }
                            // The port check's own text: which port, which host,
                            // and refused or timed out.
                            super::session_start::report_connection_failure(
                                &state_clone,
                                &notebook_clone,
                                connection_id,
                                Some(&e.to_string()),
                            );
                        }
                    }
                },
            );
        } else {
            // Port check disabled, proceed directly
            Self::handle_vnc_credentials_internal(
                state,
                notebook,
                split_view,
                sidebar,
                monitoring,
                connection_id,
                resolved_credentials,
                cached_credentials,
                observer,
            );
        }
    }

    /// Internal VNC credential handling (after port check)
    #[expect(
        clippy::too_many_arguments,
        reason = "function parameters mirror upstream API or struct fields 1:1; bundling into a struct only restates the field list"
    )]
    fn handle_vnc_credentials_internal(
        state: SharedAppState,
        notebook: SharedNotebook,
        split_view: SharedSplitView,
        sidebar: SharedSidebar,
        monitoring: types::SharedMonitoring,
        connection_id: Uuid,
        resolved_credentials: Option<rustconn_core::Credentials>,
        cached_credentials: Option<(String, zeroize::Zeroizing<String>, String)>,
        observer: Option<types::SessionStartObserver>,
    ) {
        // Use resolved credentials if available (VNC only needs password)
        if let Some(ref creds) = resolved_credentials
            && let Some(password) = creds.expose_password()
        {
            if let Ok(mut state_mut) = state.try_borrow_mut() {
                state_mut.cache_credentials(connection_id, "", password, "");
            }
            Self::start_connection_with_split_observed(
                &state,
                &notebook,
                &split_view,
                &sidebar,
                &monitoring,
                connection_id,
                None,
                observer.clone(),
            );
            return;
        }

        // Use cached credentials if available
        if cached_credentials.is_some() {
            Self::start_connection_with_split_observed(
                &state,
                &notebook,
                &split_view,
                &sidebar,
                &monitoring,
                connection_id,
                None,
                observer.clone(),
            );
            return;
        }

        // Need to prompt for VNC password
        // When password_source is None, try with empty password first —
        // many VNC servers don't require authentication.  The password
        // dialog will be shown on retry if the empty password fails.
        {
            let try_empty = state
                .try_borrow()
                .ok()
                .and_then(|s| s.get_connection(connection_id).cloned())
                .is_some_and(|c| c.password_source == rustconn_core::models::PasswordSource::None);

            if try_empty {
                // Use start_vnc_session_with_password (not start_connection_with_split)
                // because it handles SSH tunnel creation for jump host connections.
                rdp_vnc::start_vnc_session_with_password_observed(
                    &state,
                    &notebook,
                    &split_view,
                    &sidebar,
                    connection_id,
                    "",
                    observer.clone(),
                );
                return;
            }
        }

        if let Some(window) = notebook
            .widget()
            .ancestor(adw::ApplicationWindow::static_type())
            && let Some(app_window) = window.downcast_ref::<adw::ApplicationWindow>()
        {
            Self::start_vnc_with_password_dialog(
                state,
                notebook,
                split_view,
                sidebar,
                connection_id,
                app_window,
                observer,
            );
        }
    }

    /// Starts an RDP connection with password dialog
    fn start_rdp_with_password_dialog(
        state: SharedAppState,
        notebook: SharedNotebook,
        split_view: SharedSplitView,
        sidebar: SharedSidebar,
        connection_id: Uuid,
        window: &adw::ApplicationWindow,
        observer: Option<types::SessionStartObserver>,
    ) {
        rdp_vnc::start_rdp_with_password_dialog_observed(
            state,
            notebook,
            split_view,
            sidebar,
            connection_id,
            window.upcast_ref(),
            observer,
        );
    }

    /// Starts RDP session with provided credentials
    #[expect(
        clippy::too_many_arguments,
        reason = "function parameters mirror upstream API or struct fields 1:1; bundling into a struct only restates the field list"
    )]
    fn start_rdp_session_with_credentials(
        state: &SharedAppState,
        notebook: &SharedNotebook,
        split_view: &SharedSplitView,
        sidebar: &SharedSidebar,
        connection_id: Uuid,
        username: &str,
        password: &str,
        domain: &str,
        observer: Option<types::SessionStartObserver>,
    ) {
        rdp_vnc::start_rdp_session_with_credentials_observed(
            state,
            notebook,
            split_view,
            sidebar,
            connection_id,
            username,
            password,
            domain,
            observer,
        );
    }

    /// Starts a VNC connection with password dialog
    fn start_vnc_with_password_dialog(
        state: SharedAppState,
        notebook: SharedNotebook,
        split_view: SharedSplitView,
        sidebar: SharedSidebar,
        connection_id: Uuid,
        window: &adw::ApplicationWindow,
        observer: Option<types::SessionStartObserver>,
    ) {
        rdp_vnc::start_vnc_with_password_dialog_observed(
            state,
            notebook,
            split_view,
            sidebar,
            connection_id,
            window.upcast_ref(),
            observer,
        );
    }
}

#[cfg(test)]
mod close_on_start_tests {
    use super::closes_on_start;

    #[test]
    fn closes_only_when_the_activation_hid_a_shown_sidebar() {
        assert!(closes_on_start(true, false));
        assert!(!closes_on_start(true, true));
        assert!(!closes_on_start(false, false));
    }
}
