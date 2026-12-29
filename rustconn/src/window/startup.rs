//! Startup actions, session restore and `.rdp` file open

use super::*;

impl MainWindow {
    /// Reopens the sessions that were open when RustConn last closed (issue #243).
    ///
    /// Called from `build_ui` after the startup action, so an explicit startup
    /// connection lands first and the restored set follows. A no-op when
    /// "Restore sessions on startup" is off or no usable snapshot exists.
    pub fn restore_previous_sessions(&self) {
        session_restore::restore_previous_sessions(
            session_restore::RestoreContext {
                state: self.state.clone(),
                notebook: self.terminal_notebook.clone(),
                split_view: self.split_view.clone(),
                sidebar: Rc::clone(&self.sidebar),
                monitoring: Rc::clone(&self.monitoring),
                activity: self.activity_coordinator.clone(),
            },
            self.window.upcast_ref::<gtk4::Window>(),
        );
    }

    /// Opens what a launch asked for (issue #64): the first launch's
    /// arguments, from `build_ui`, and those of every later `rustconn …` or
    /// clicked link, which GApplication forwards to this instance while it
    /// runs.
    pub fn open_launch_requests(&self, requests: Vec<crate::launch::LaunchRequest>) {
        use crate::launch::LaunchRequest;
        use rustconn_core::config::StartupAction;

        for request in requests {
            let action = match request {
                LaunchRequest::LocalShell => StartupAction::LocalShell,
                LaunchRequest::Connect(target) => {
                    let Some(id) = self.connection_for_target(&target) else {
                        tracing::warn!(connection = %target, "--connect: no connection by that name");
                        self.toast_overlay
                            .show_warning(&crate::i18n::i18n("Startup connection not found"));
                        continue;
                    };
                    StartupAction::Connection(id)
                }
                LaunchRequest::QuickConnect => {
                    edit_dialogs::show_quick_connect_dialog_with_state(
                        self.window.upcast_ref(),
                        self.terminal_notebook.clone(),
                        self.split_view.clone(),
                        Rc::clone(&self.sidebar),
                        Some(&self.state),
                        self.quick_connect_history.clone(),
                        None,
                    );
                    continue;
                }
                LaunchRequest::Minimize => {
                    self.window.minimize();
                    continue;
                }
                LaunchRequest::RdpFile(path) => StartupAction::RdpFile(path),
                LaunchRequest::VvFile(path) => StartupAction::VvFile(path),
                LaunchRequest::Link(link) => {
                    self.open_link(&link);
                    continue;
                }
                LaunchRequest::BadLink(error) => {
                    self.show_link_error(&error);
                    continue;
                }
            };
            self.execute_startup_action(&action);
        }
    }

    /// Opens a `telnet://`, `vnc://` or `rdp://` link (issue #487).
    ///
    /// A session already open on the link's protocol, host and port gets the
    /// focus: a second client on a lab's serial console would type into the
    /// same line. A saved connection on that endpoint that runs only in an
    /// external viewer gets the notice a double-click on it gets, because the
    /// viewer's window cannot be raised from here. Otherwise Quick Connect
    /// opens, filled in from the link, and nothing connects until the user
    /// presses Connect, because any web page can hand out a link. The log gets
    /// the protocol, host and port, never the user name or the link itself.
    fn open_link(&self, link: &rustconn_core::connection_link::ConnectionLink) {
        let route = open_route(self.session_for_link(link), || {
            self.link_runs_in_external_viewer(link)
        });
        match route {
            OpenRoute::Focus(session_id)
                if Self::focus_embedded_session(
                    &self.terminal_notebook,
                    &self.session_split_bridges,
                    session_id,
                ) =>
            {
                tracing::info!(
                    protocol = %link.protocol(),
                    host = link.host(),
                    port = link.port(),
                    "Link: switched to the session already open"
                );
            }
            OpenRoute::AlreadyExternal => {
                tracing::info!(
                    protocol = %link.protocol(),
                    host = link.host(),
                    port = link.port(),
                    "Link: the connection already runs in an external viewer"
                );
                self.toast_overlay.show_toast_with_type(
                    &crate::i18n::i18n("Already running in an external window"),
                    crate::toast::ToastType::Info,
                );
            }
            // A session that closed before it could be focused (R7.6) is
            // treated as none, as for a double-click.
            OpenRoute::Focus(_) | OpenRoute::Launch => {
                tracing::info!(
                    protocol = %link.protocol(),
                    host = link.host(),
                    port = link.port(),
                    "Link: opening Quick Connect"
                );
                edit_dialogs::show_quick_connect_dialog_with_state(
                    self.window.upcast_ref(),
                    self.terminal_notebook.clone(),
                    self.split_view.clone(),
                    Rc::clone(&self.sidebar),
                    Some(&self.state),
                    self.quick_connect_history.clone(),
                    Some(link),
                );
            }
        }
    }

    /// Whether a saved connection on the link's protocol, host and port runs
    /// in an external viewer.
    ///
    /// Only viewers RustConn owns count, as for a double-click: the entry of a
    /// detaching viewer outlives its window (issue #242). Quick Connect
    /// sessions always have a tab, so [`Self::session_for_link`] covers them.
    fn link_runs_in_external_viewer(
        &self,
        link: &rustconn_core::connection_link::ConnectionLink,
    ) -> bool {
        let Some(registry) = external_session_registry() else {
            return false;
        };
        let Ok(state) = self.state.try_borrow() else {
            return false;
        };
        link_names_external_session(link, state.list_connections(), |id| {
            registry.has_verifiable_active_session(id)
        })
    }

    /// The newest live session a link names: a saved connection's or a Quick
    /// Connect session on the same protocol, host and port.
    ///
    /// Live as for a double-click on a connection (issue #242): a tab whose
    /// connection has ended keeps its transcript and Reconnect button, and is
    /// not a session to send the user to.
    fn session_for_link(
        &self,
        link: &rustconn_core::connection_link::ConnectionLink,
    ) -> Option<Uuid> {
        let notebook = &self.terminal_notebook;
        types::forget_closed_quick_sessions(|id| notebook.get_session_info(id).is_some());
        let state = self.state.try_borrow().ok()?;
        notebook
            .live_sessions()
            .into_iter()
            .filter(
                |session| match state.get_connection(session.connection_id) {
                    Some(connection) => link.is_for(
                        connection.protocol_config.protocol_type(),
                        &connection.host,
                        connection.port,
                    ),
                    None => types::quick_session_is_for(session.id, link),
                },
            )
            .max_by_key(|session| session.connected_at)
            .map(|session| session.id)
    }

    /// Tells the user why a link was not opened.
    ///
    /// A dialog rather than a toast: the click was the user's own and nothing
    /// else happens, so a message that fades could be missed (gnome-hig.md).
    /// The log gets the reason, which holds nothing of the link but its scheme.
    fn show_link_error(&self, error: &rustconn_core::connection_link::LinkError) {
        use rustconn_core::connection_link::LinkError;

        tracing::warn!(%error, "Link not opened");
        let body = match error {
            LinkError::UnsupportedScheme(scheme) => crate::i18n::i18n_f(
                "RustConn cannot open “{}” links. It opens telnet://, vnc:// and rdp:// links.",
                &[&format!("{scheme}://")],
            ),
            _ => crate::i18n::i18n(
                "The host, port or user name in this link is not valid, so RustConn did not open it.",
            ),
        };
        crate::alert::show_error(&self.window, &crate::i18n::i18n("Cannot Open Link"), &body);
    }

    /// The connection `--connect` names: a UUID as given, or else the first
    /// connection with that name, compared without regard to case.
    fn connection_for_target(&self, target: &str) -> Option<Uuid> {
        if let Ok(id) = Uuid::parse_str(target) {
            return Some(id);
        }
        self.state
            .try_borrow()
            .ok()?
            .find_connection_by_name(target)
            .map(|connection| connection.id)
    }

    /// Executes a startup action (open local shell or connect to a saved connection)
    ///
    /// Called from `build_ui` for the startup action in Settings, and from
    /// [`Self::open_launch_requests`] for what a launch asked for, which
    /// overrides the setting.
    pub fn execute_startup_action(&self, action: &rustconn_core::config::StartupAction) {
        use rustconn_core::config::StartupAction;
        match action {
            StartupAction::None => {}
            StartupAction::LocalShell => {
                tracing::info!("Startup action: opening local shell");
                Self::open_local_shell_with_split(
                    &self.terminal_notebook,
                    &self.split_view,
                    Some(&self.state),
                    None,
                    None,
                );
            }
            StartupAction::Connection(id) => {
                // Verify the connection exists before attempting to connect
                let exists = self
                    .state
                    .try_borrow()
                    .ok()
                    .and_then(|s| s.get_connection(*id).cloned())
                    .is_some();
                if exists {
                    tracing::info!(%id, "Startup action: connecting to saved connection");
                    // Through credential resolution: the launch reads the
                    // password from the session cache only, which is cold here.
                    Self::start_connection_with_credential_resolution(
                        self.state.clone(),
                        self.terminal_notebook.clone(),
                        self.split_view.clone(),
                        self.sidebar.clone(),
                        self.monitoring.clone(),
                        *id,
                        Some(self.activity_coordinator.clone()),
                    );
                } else {
                    tracing::warn!(%id, "Startup action: connection not found, skipping");
                    self.toast_overlay
                        .show_warning(&crate::i18n::i18n("Startup connection not found"));
                }
            }
            StartupAction::RdpFile(path) => {
                tracing::info!(path = %path.display(), "Startup action: opening .rdp file");
                match rustconn_core::import::RdpFileImporter::open_rdp_file(path) {
                    Ok(file) => {
                        // Opening a file again connects with the connection an
                        // earlier open saved, given the settings of this file,
                        // so the question below lists the devices of the
                        // connection that connects.
                        let connection = rdp_file_connection(&self.state, file);
                        let devices = rdp_file_requested_devices(&connection);
                        let host = connection.host.clone();
                        let state = self.state.clone();
                        let notebook = self.terminal_notebook.clone();
                        let split_view = self.split_view.clone();
                        let sidebar = Rc::clone(&self.sidebar);
                        let monitoring = Rc::clone(&self.monitoring);
                        let activity = self.activity_coordinator.clone();
                        let toast_overlay = Rc::clone(&self.toast_overlay);
                        let connect = move |connection: rustconn_core::models::Connection| {
                            // Saved only here, after the question, so a
                            // declined one changes nothing.
                            let Some(conn_id) = save_rdp_file_connection(&state, connection) else {
                                toast_overlay
                                    .show_warning(&crate::i18n::i18n("Failed to open .rdp file"));
                                return;
                            };
                            Self::start_connection_with_split(
                                &state,
                                &notebook,
                                &split_view,
                                &sidebar,
                                &monitoring,
                                conn_id,
                                Some(&activity),
                            );
                            let state_clone = state.clone();
                            let sidebar_clone = Rc::clone(&sidebar);
                            glib::idle_add_local_once(move || {
                                Self::reload_sidebar_preserving_state(&state_clone, &sidebar_clone);
                            });
                        };
                        if devices.is_empty() {
                            connect(connection);
                        } else {
                            // A double-clicked .rdp file is untrusted input: one
                            // that turns on device redirection is the shape of
                            // rogue-RDP phishing, so ask first, as mstsc does for
                            // unsigned files. The import dialog needs no prompt —
                            // the user reviews the result there.
                            let file_name = path.file_name().map_or_else(
                                || path.display().to_string(),
                                |name| name.to_string_lossy().into_owned(),
                            );
                            let dialog = rdp_file_devices_dialog(&file_name, &host, &devices);
                            let pending = std::cell::Cell::new(Some(connection));
                            dialog.connect_response(None, move |_, response| {
                                if response != "connect" {
                                    tracing::info!(
                                        "Startup .rdp file declined: device redirection not confirmed"
                                    );
                                    return;
                                }
                                if let Some(connection) = pending.take() {
                                    connect(connection);
                                }
                            });
                            dialog.present(Some(&self.window));
                        }
                    }
                    Err(e) => {
                        tracing::error!(
                            ?e,
                            path = %path.display(),
                            "Failed to parse .rdp file"
                        );
                        self.toast_overlay
                            .show_warning(&crate::i18n::i18n("Failed to open .rdp file"));
                    }
                }
            }
            StartupAction::VvFile(path) => {
                tracing::info!(path = %path.display(), "Startup action: opening .vv file");
                match rustconn_core::import::VirtViewerImporter::parse_vv_file(path) {
                    Ok(connection) => {
                        let conn_id = connection.id;
                        if let Ok(mut state_mut) = self.state.try_borrow_mut()
                            && let Err(e) = state_mut.create_connection(connection)
                        {
                            tracing::error!(%e, "Failed to add imported .vv connection");
                        }
                        Self::start_connection_with_split(
                            &self.state,
                            &self.terminal_notebook,
                            &self.split_view,
                            &self.sidebar,
                            &self.monitoring,
                            conn_id,
                            Some(&self.activity_coordinator),
                        );
                        let state_clone = self.state.clone();
                        let sidebar_clone = Rc::clone(&self.sidebar);
                        glib::idle_add_local_once(move || {
                            Self::reload_sidebar_preserving_state(&state_clone, &sidebar_clone);
                        });
                    }
                    Err(e) => {
                        tracing::error!(
                            ?e,
                            path = %path.display(),
                            "Failed to parse .vv file"
                        );
                        self.toast_overlay
                            .show_warning(&crate::i18n::i18n("Failed to open .vv file"));
                    }
                }
            }
        }
    }

    /// Starts the standalone tunnels set to start on their own, and the health
    /// check that reconnects them.
    ///
    /// Once per window, from `build_ui` after the startup action. It used to be
    /// the tail of [`Self::execute_startup_action`], which now also runs for
    /// every later launch and must not start the tunnels or the timer again.
    pub fn start_standalone_tunnels(&self) {
        // Auto-start standalone tunnels (runs regardless of startup action)
        Self::auto_start_tunnels(&self.state, &self.tunnel_manager);

        // Health check polling for standalone tunnels (every 5 seconds)
        {
            let tm = self.tunnel_manager.clone();
            let state_c = self.state.clone();
            let toast_c = self.toast_overlay.clone();
            glib::timeout_add_local(std::time::Duration::from_secs(5), move || {
                let failed = tm.borrow_mut().health_check();
                if !failed.is_empty() {
                    // Auto-reconnect failed tunnels
                    let tunnels = state_c.borrow().settings().standalone_tunnels.clone();
                    for failure in &failed {
                        let id = &failure.id;
                        let Some(tunnel) = tunnels.iter().find(|t| t.id == *id) else {
                            continue;
                        };

                        // A tunnel that dies is a background failure the user can
                        // retry, so it gets a toast (gnome-hig.md). Until now the
                        // only trace was a log line: the row simply left the
                        // Active group, which looks the same as stopping it.
                        if !tunnel.auto_reconnect || !tunnel.enabled {
                            toast_c.show_error(&crate::i18n::i18n_f(
                                "Tunnel “{}” stopped: {}",
                                &[&tunnel.name, &failure.reason],
                            ));
                            continue;
                        }

                        // Check if tunnel exceeded max reconnect attempts
                        if tm.borrow().exceeded_max_reconnects(*id) {
                            tracing::warn!(
                                tunnel = %tunnel.name,
                                tunnel_id = %id,
                                "Tunnel exceeded max reconnect attempts, giving up"
                            );
                            // Giving up is the end of the retry loop, so this is
                            // the last chance to tell the user anything.
                            toast_c.show_error(&crate::i18n::i18n_f(
                                "Gave up reconnecting tunnel “{}”: {}",
                                &[&tunnel.name, &failure.reason],
                            ));
                            continue;
                        }

                        // Clone only the one connection the tunnel uses, not the list.
                        let conn = state_c
                            .borrow()
                            .get_connection(tunnel.connection_id)
                            .cloned();
                        if let Some(conn) = conn.as_ref() {
                            tracing::info!(tunnel = %tunnel.name, "Auto-reconnecting failed tunnel");
                            // Resolve cached password for reconnection
                            let cached_pw: Option<secrecy::SecretString> = state_c
                                .try_borrow()
                                .ok()
                                .and_then(|s| s.get_cached_credentials(tunnel.connection_id))
                                .and_then(|c| {
                                    use secrecy::ExposeSecret;
                                    if c.password.expose_secret().is_empty() {
                                        None
                                    } else {
                                        Some(c.password.clone())
                                    }
                                });
                            // The reconnect result used to be discarded, so a
                            // reconnect that could never work — `ssh` missing, the
                            // connection no longer SSH — retried in silence until
                            // the attempt counter ran out.
                            if let Err(e) =
                                tm.borrow_mut().start(tunnel, conn, cached_pw.as_ref(), &[])
                            {
                                tracing::warn!(
                                    tunnel = %tunnel.name,
                                    tunnel_id = %id,
                                    %e,
                                    "Auto-reconnect failed"
                                );
                            }
                        }
                    }

                    // Redraw the tunnel manager if the user has it open. Without
                    // this, the row of a tunnel that just died kept saying
                    // "Running" in the Active group until something else happened
                    // to refresh the list — so the warning icon and the Last Error
                    // row this release added were invisible in the one window
                    // built to show them. A no-op when no dialog is open, which
                    // is why it is safe on a five-second timer.
                    crate::dialogs::tunnel::refresh_open_manager();
                }
                glib::ControlFlow::Continue
            });
        }
    }

    /// Auto-starts standalone tunnels that have `auto_start` and `enabled` set
    pub(super) fn auto_start_tunnels(state: &SharedAppState, tunnel_manager: &SharedTunnelManager) {
        let tunnels = state.borrow().settings().standalone_tunnels.clone();
        let auto_tunnels: Vec<_> = tunnels
            .iter()
            .filter(|t| t.auto_start && t.enabled)
            .collect();

        if auto_tunnels.is_empty() {
            return;
        }

        tracing::info!(
            count = auto_tunnels.len(),
            "Auto-starting standalone tunnels"
        );

        let connections: Vec<_> = state
            .borrow()
            .list_connections()
            .into_iter()
            .cloned()
            .collect();

        for tunnel in auto_tunnels {
            let conn = connections.iter().find(|c| c.id == tunnel.connection_id);
            if let Some(conn) = conn {
                // Resolve cached password for the connection
                let cached_pw: Option<secrecy::SecretString> = state
                    .try_borrow()
                    .ok()
                    .and_then(|s| s.get_cached_credentials(tunnel.connection_id))
                    .and_then(|c| {
                        use secrecy::ExposeSecret;
                        if c.password.expose_secret().is_empty() {
                            None
                        } else {
                            Some(c.password.clone())
                        }
                    });
                if let Err(e) =
                    tunnel_manager
                        .borrow_mut()
                        .start(tunnel, conn, cached_pw.as_ref(), &[])
                {
                    tracing::warn!(tunnel = %tunnel.name, %e, "Failed to auto-start tunnel");
                }
            } else {
                tracing::warn!(
                    tunnel = %tunnel.name,
                    connection_id = %tunnel.connection_id,
                    "SSH connection not found for auto-start tunnel"
                );
            }
        }
    }

    /// Saves the current expanded groups state to settings
    ///
    /// Note: Part of tree state persistence API.
    #[expect(
        dead_code,
        reason = "kept alive for GTK widget lifecycle / future API exposure"
    )]
    pub fn save_expanded_groups(&self) {
        let expanded = self.sidebar.get_expanded_groups();
        if let Some(Err(e)) =
            try_with_state_mut(&self.state, |state| state.update_expanded_groups(expanded))
        {
            tracing::warn!(?e, "Failed to update expanded groups");
        }
    }
}

/// Whether one of `connections` is on the protocol, host and port `link`
/// names and, as `runs_externally` answers for its id, runs in an external
/// viewer.
///
/// The lookup behind `MainWindow::link_runs_in_external_viewer`, kept apart
/// from the registry so a test can reach it without GTK.
pub(super) fn link_names_external_session<'a>(
    link: &rustconn_core::connection_link::ConnectionLink,
    connections: impl IntoIterator<Item = &'a rustconn_core::models::Connection>,
    runs_externally: impl Fn(Uuid) -> bool,
) -> bool {
    connections.into_iter().any(|connection| {
        link.is_for(
            connection.protocol_config.protocol_type(),
            &connection.host,
            connection.port,
        ) && runs_externally(connection.id)
    })
}

/// The connection an opened `.rdp` file connects with: the one an earlier
/// open saved for the same endpoint, given the settings the file names, or
/// else the file's own (`RdpFileImporter::connection_to_open`).
fn rdp_file_connection(
    state: &SharedAppState,
    file: rustconn_core::import::OpenedRdpFile,
) -> rustconn_core::models::Connection {
    let Ok(state_ref) = state.try_borrow() else {
        tracing::warn!("Startup .rdp file: connection list busy, not looking for an earlier open");
        return file.into_connection();
    };
    rustconn_core::import::RdpFileImporter::connection_to_open(file, state_ref.list_connections())
}

/// Saves the connection an opened `.rdp` file connects with and returns its
/// id. A first open's connection is added and a reopened one is updated when
/// the file changed it. One the file did not change is left alone, so nothing
/// is written and a password cached for it is kept.
///
/// `None` when it could not be saved. The caller must not connect then: the
/// saved record may still share devices the question before connecting did
/// not list.
fn save_rdp_file_connection(
    state: &SharedAppState,
    connection: rustconn_core::models::Connection,
) -> Option<Uuid> {
    let Ok(mut state_mut) = state.try_borrow_mut() else {
        tracing::error!("Startup .rdp file: connection list busy, not connecting");
        return None;
    };
    let id = connection.id;
    let unchanged = state_mut
        .get_connection(id)
        .map(|saved| *saved == connection);
    let result = match unchanged {
        None => state_mut.create_connection(connection),
        Some(true) => {
            tracing::info!(%id, "Startup .rdp file: reusing the connection an earlier open saved");
            Ok(id)
        }
        Some(false) => {
            tracing::info!(
                %id,
                "Startup .rdp file: reusing the connection an earlier open saved, with the settings of the file"
            );
            state_mut.update_connection(id, connection).map(|()| id)
        }
    };
    drop(state_mut);
    result
        .inspect_err(
            |e| tracing::error!(%e, "Failed to save the connection of an opened .rdp file"),
        )
        .ok()
}

/// The local devices `connection` shares with the remote computer, as
/// translated labels for the question an opened `.rdp` file asks before it
/// connects. Empty when it shares none of them.
pub(super) fn rdp_file_requested_devices(
    connection: &rustconn_core::models::Connection,
) -> Vec<String> {
    let rustconn_core::ProtocolConfig::Rdp(rdp) = &connection.protocol_config else {
        return Vec::new();
    };
    // Literal `i18n()` calls, so `po/update-pot.sh` extracts each label.
    let mut devices = Vec::new();
    if rdp.microphone_enabled {
        devices.push(crate::i18n::i18n("Microphone"));
    }
    if rdp.smartcard_enabled {
        devices.push(crate::i18n::i18n("Smart Cards"));
    }
    if rdp.fido2_enabled {
        devices.push(crate::i18n::i18n("Security Key (FIDO2)"));
    }
    devices
}

/// Asks before connecting with an opened `.rdp` file that redirects local
/// devices. Cancel is both the default and the Escape response.
pub(super) fn rdp_file_devices_dialog(
    file_name: &str,
    host: &str,
    devices: &[String],
) -> adw::AlertDialog {
    let list = devices
        .iter()
        .map(|device| format!("• {device}"))
        .collect::<Vec<_>>()
        .join("\n");
    let dialog = adw::AlertDialog::new(
        Some(&crate::i18n::i18n("Share Local Devices?")),
        Some(&crate::i18n::i18n_f(
            "The file {} asks to share these devices with {}:\n\n{}\n\nConnect only if you trust where the file came from.",
            &[file_name, host, &list],
        )),
    );
    dialog.add_response("cancel", &crate::i18n::i18n("Cancel"));
    dialog.add_response("connect", &crate::i18n::i18n("Connect"));
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");
    dialog
}
