//! VNC session widget for native embedding
//!
//! `VncSessionWidget` wraps the native Rust VNC client (`EmbeddedVncWidget`,
//! backed by the `vnc-rs` crate) with overlay controls and state management,
//! and falls back to an external VNC viewer when embedding is unavailable or
//! the connection requests `VncClientMode::External`.

use std::cell::RefCell;
use std::process::{Child, Command, Stdio};
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{Align, Box as GtkBox, Label, Orientation, Overlay};
use rustconn_core::models::{VncClientMode, VncConfig};
use rustconn_core::protocol::{HostInfo, VncProtocol, detect_vnc_viewer_name, install_plan};

use super::{SessionError, SessionState};
use crate::embedded_vnc::{EmbeddedVncWidget, VncConfig as EmbeddedVncConfig, VncConnectionState};
use crate::i18n::{i18n, i18n_f};

/// Callback type for state change notifications
type StateCallback = Box<dyn Fn(SessionState) + 'static>;

/// VNC session widget with overlay controls
///
/// This widget wraps the native embedded VNC client and provides:
/// - Connection lifecycle management
/// - State tracking and error reporting
/// - Overlay controls for session management
/// - External VNC viewer process management
///
/// # Example
///
/// ```ignore
/// use crate::session::vnc::VncSessionWidget;
///
/// let widget = VncSessionWidget::new();
///
/// // Connect to VNC server
/// widget.connect_with_config("192.168.1.100", 5900, None, &config, VncTransport::Direct);
/// ```
#[expect(dead_code, reason = "status_container kept for GTK widget lifecycle")]
pub struct VncSessionWidget {
    /// The GTK overlay container
    overlay: Overlay,
    /// The embedded VNC widget (native Rust VNC client)
    embedded_widget: Rc<EmbeddedVncWidget>,
    /// Current session state
    state: Rc<RefCell<SessionState>>,
    /// Status label for connection feedback
    status_label: Label,
    /// Spinner for connection progress
    spinner: crate::spinner::Spinner,
    /// Status container (kept for preventing premature deallocation and future floating controls)
    status_container: GtkBox,
    /// State change callback
    state_callback: Rc<RefCell<Option<StateCallback>>>,
    /// External VNC viewer process (when using external mode)
    external_process: Rc<RefCell<Option<Child>>>,
    /// The external viewer's `vncpasswd` file; removed on disconnect, on the
    /// next launch, or when the widget drops (the tab closes)
    external_password_file: RefCell<Option<rustconn_core::protocol::VncPasswordFile>>,
    /// Whether using external viewer mode
    is_external: Rc<RefCell<bool>>,
    /// Whether using embedded native VNC mode
    is_embedded_native: Rc<RefCell<bool>>,
}

impl VncSessionWidget {
    /// Creates a new VNC session widget
    ///
    /// The widget is created in a disconnected state and ready for connection.
    #[must_use]
    pub fn new() -> Self {
        let embedded_widget = Rc::new(EmbeddedVncWidget::new());
        let state = Rc::new(RefCell::new(SessionState::Disconnected));
        let state_callback: Rc<RefCell<Option<StateCallback>>> = Rc::new(RefCell::new(None));
        let external_process: Rc<RefCell<Option<Child>>> = Rc::new(RefCell::new(None));
        let is_external = Rc::new(RefCell::new(false));
        let is_embedded_native = Rc::new(RefCell::new(false));

        // Create the overlay container
        let overlay = Overlay::new();

        // Use the embedded VNC widget as the main display
        let embedded_container = embedded_widget.widget().clone();
        embedded_container.set_hexpand(true);
        embedded_container.set_vexpand(true);
        embedded_container.add_css_class("vnc-display");

        // Create status container for connection feedback
        let status_container = GtkBox::new(Orientation::Vertical, 12);
        status_container.set_halign(Align::Center);
        status_container.set_valign(Align::Center);

        let spinner = {
            let s = crate::spinner::new();
            s.set_visible(false);
            s
        };

        let status_label = Label::new(Some(&i18n("Disconnected")));
        status_label.add_css_class("dim-label");
        // Start hidden: the embedded widget draws its own status (and the
        // external path shows the box once a viewer launches), so the wrapper
        // box is not the default presentation.
        status_label.set_visible(false);

        status_container.append(&spinner);
        status_container.append(&status_label);

        // Set up the overlay with embedded widget as child
        overlay.set_child(Some(&embedded_container));
        overlay.add_overlay(&status_container);

        let widget = Self {
            overlay,
            embedded_widget,
            state,
            status_label,
            spinner,
            status_container,
            state_callback,
            external_process,
            external_password_file: RefCell::new(None),
            is_external,
            is_embedded_native,
        };

        // Set up embedded widget state callbacks
        widget.setup_embedded_callbacks();

        widget
    }

    /// Detects if a VNC viewer is installed on the system
    ///
    /// Returns the name of the detected VNC viewer, or None if no viewer is found.
    ///
    /// # Returns
    /// `Some(String)` with the viewer name, or `None` if no viewer is installed
    #[must_use]
    pub fn detect_vnc_viewer() -> Option<String> {
        detect_vnc_viewer_name()
    }

    /// Sets up callbacks for the embedded VNC widget
    fn setup_embedded_callbacks(&self) {
        let state = self.state.clone();
        let status_label = self.status_label.clone();
        let spinner = self.spinner.clone();
        let state_callback = self.state_callback.clone();

        // State change callback
        self.embedded_widget
            .connect_state_changed(move |vnc_state| {
                let session_state = match vnc_state {
                    VncConnectionState::Disconnected => SessionState::Disconnected,
                    VncConnectionState::Connecting => SessionState::Connecting,
                    VncConnectionState::Connected => SessionState::Connected,
                    VncConnectionState::Error => {
                        SessionState::Error(SessionError::connection_failed("VNC connection error"))
                    }
                };

                *state.borrow_mut() = session_state.clone();

                // The embedded widget already draws the connection status —
                // the protocol disc, the host and a state line, the same
                // composition RDP presents (see
                // `embedded_rdp::ui::draw_status_overlay`). Showing the
                // wrapper's own spinner + label on top of it stacked two
                // status presentations at different centers, so for the
                // embedded path the wrapper box stays hidden and the embedded
                // status is the single one. The external viewer has no such
                // overlay and sets the label itself.
                status_label.set_visible(false);
                spinner.set_visible(false);

                if let Some(ref callback) = *state_callback.borrow() {
                    callback(session_state);
                }
            });

        // Error callback
        let state = self.state.clone();
        let status_label = self.status_label.clone();
        let state_callback = self.state_callback.clone();

        self.embedded_widget.connect_error(move |msg| {
            let error = SessionError::connection_failed(msg);
            *state.borrow_mut() = SessionState::Error(error.clone());
            status_label.set_text(&i18n("Connection error"));

            if let Some(ref callback) = *state_callback.borrow() {
                callback(SessionState::Error(error));
            }
        });
    }

    /// Connects to a VNC server using protocol configuration
    ///
    /// This method respects the `client_mode` setting in `VncConfig`:
    /// - `Embedded`: Uses native VNC embedding with dynamic resolution
    /// - `External`: Always uses external VNC viewer application
    ///
    /// # Arguments
    ///
    /// * `host` - The hostname or IP address of the VNC server
    /// * `port` - The port number (typically 5900 + display number)
    /// * `password` - Optional password for authentication
    /// * `config` - VNC protocol configuration with client mode and other settings
    /// * `transport` - `SshTunnel` when `host:port` is the local end of
    ///   RustConn's SSH tunnel (jump host), so the connection is not sent in
    ///   the clear
    ///
    /// # Errors
    ///
    /// Returns a `SessionError` if connection fails
    pub fn connect_with_config(
        &self,
        host: &str,
        port: u16,
        password: Option<&str>,
        config: &VncConfig,
        transport: rustconn_core::vnc_client::VncTransport,
    ) -> Result<(), SessionError> {
        // Check current state
        let current_state = self.state.borrow().clone();
        if !current_state.can_transition_to(&SessionState::Connecting) {
            return Err(SessionError::connection_failed(format!(
                "Cannot connect from state: {current_state}"
            )));
        }

        // Update state to connecting
        *self.state.borrow_mut() = SessionState::Connecting;
        self.status_label.set_text(&i18n("Connecting…"));
        self.spinner.set_visible(true);

        // Notify state change
        if let Some(ref callback) = *self.state_callback.borrow() {
            callback(SessionState::Connecting);
        }

        // Check client mode - if External, use external viewer directly
        if config.client_mode == VncClientMode::External {
            return self.connect_external_with_config(host, port, password, config);
        }

        // Embedded mode requested - try native embedded VNC using EmbeddedVncWidget
        if rustconn_core::is_embedded_vnc_available() {
            // Create embedded VNC config from protocol config
            let mut embedded_config = EmbeddedVncConfig::new(host)
                .with_port(port)
                .with_view_only(config.view_only)
                .with_clipboard(config.clipboard_enabled);
            embedded_config.scale_override = config.scale_override;
            embedded_config.show_local_cursor = config.show_local_cursor;
            embedded_config.accept_certificate = config.accept_certificate;
            // These two were dropped here until now, though the dialog offers
            // them for the embedded client.
            embedded_config.mptcp = config.mptcp;
            embedded_config.transport = transport;
            embedded_config.encoding.clone_from(&config.encoding);
            // A fixed size without a stored resolution has nothing to ask for;
            // the desktop then follows the window like a profile that predates
            // the setting.
            match (&config.desktop_size, &config.resolution) {
                (rustconn_core::models::VncDesktopSize::Fixed, Some(resolution)) => {
                    embedded_config.desktop_size = config.desktop_size;
                    embedded_config =
                        embedded_config.with_resolution(resolution.width, resolution.height);
                }
                (rustconn_core::models::VncDesktopSize::Fixed, None) => {}
                (mode, _) => embedded_config.desktop_size = *mode,
            }
            embedded_config
                .vnc_viewer_override
                .clone_from(&config.vnc_viewer_override);
            // A connection can opt out of the floating toolbar entirely
            // (issue #260). Applied before `connect`, which is what first
            // reveals it, and before the split view can wrap this session in
            // its own corner buttons.
            self.embedded_widget
                .set_toolbar_enabled(!config.hide_floating_toolbar);

            let embedded_config = if let Some(pwd) = password {
                embedded_config.with_password(pwd)
            } else {
                embedded_config
            };

            // Try to connect using embedded widget
            match self.embedded_widget.connect(&embedded_config) {
                Ok(()) => {
                    *self.is_external.borrow_mut() = false;
                    *self.is_embedded_native.borrow_mut() = true;
                    // Connection state will be handled by embedded widget callbacks
                    return Ok(());
                }
                Err(e) => {
                    tracing::warn!(%e, "Native VNC embedding failed, falling back to external viewer");
                }
            }
        } else {
            // Native VNC not available - for Embedded mode, fall back to external
            tracing::info!(
                "Native VNC embedding not available (vnc-embedded feature not enabled), \
                 using external viewer"
            );
        }

        // Fall back to external VNC viewer (for both failed embedded and unavailable native)
        self.connect_external_with_config(host, port, password, config)
    }

    /// Connects using external VNC viewer with configuration options
    fn connect_external_with_config(
        &self,
        host: &str,
        port: u16,
        password: Option<&str>,
        config: &VncConfig,
    ) -> Result<(), SessionError> {
        let launched = if let Some(viewer) =
            rustconn_core::protocol::resolve_vnc_viewer(config.vnc_viewer_override.as_deref())
        {
            self.spawn_external_viewer_with_config(&viewer, host, port, password, config)
        } else {
            // The callers only log the error, so the advice also goes out as a
            // toast. It comes from the component registry, which knows this
            // host's package manager.
            let message = missing_viewer_message(HostInfo::detect());
            crate::toast::show_error_toast_on_active_window(&message);
            Err(SessionError::connection_failed(message))
        };

        match launched {
            Ok(()) => {
                *self.is_external.borrow_mut() = true;
                *self.state.borrow_mut() = SessionState::Connected;
                self.status_label
                    .set_text(&i18n("Session running in external window"));
                // The label starts hidden (the embedded widget has its own
                // overlay); an external viewer has none, so show it here.
                self.status_label.set_visible(true);
                self.spinner.set_visible(false);

                // Notify state change
                if let Some(ref callback) = *self.state_callback.borrow() {
                    callback(SessionState::Connected);
                }

                Ok(())
            }
            Err(e) => {
                *self.state.borrow_mut() = SessionState::Disconnected;
                self.status_label.set_text(&i18n("Connection failed"));
                self.status_label.set_visible(true);
                self.spinner.set_visible(false);
                Err(e)
            }
        }
    }

    /// Spawns an external VNC viewer process with configuration options
    ///
    /// Argument construction is delegated to
    /// [`rustconn_core::protocol::VncProtocol::build_external_viewer_command`]
    /// (single source of truth); this method only builds and spawns the
    /// process. The password never goes on the command line: a viewer that
    /// reads a `vncpasswd` file gets one, kept until disconnect.
    fn spawn_external_viewer_with_config(
        &self,
        viewer: &str,
        host: &str,
        port: u16,
        password: Option<&str>,
        config: &VncConfig,
    ) -> Result<(), SessionError> {
        let secret = password.map(|p| secrecy::SecretString::from(p.to_owned()));
        let password_file =
            rustconn_core::protocol::VncPasswordFile::for_viewer(viewer, secret.as_ref());
        drop(secret);
        let (program, args) = VncProtocol::build_external_viewer_command(
            viewer,
            host,
            port,
            config,
            password_file
                .as_ref()
                .map(rustconn_core::protocol::VncPasswordFile::path),
        );

        // Log the program and its full argument vector. The password is in a
        // file whose path alone is on the command line, so this is safe to
        // log — and with stdout/stderr nulled below it is the only record of
        // what the viewer was asked to do. Without it, a viewer that rejects an
        // option (a stale `custom_args` entry, or a flag an older viewer does
        // not know, e.g. `-SecurityTypes`) flashes and dies with nothing in the
        // log to explain it — the same undiagnosable failure fixed for external
        // RDP in issue #339.
        tracing::debug!(
            protocol = "vnc",
            program = %program,
            host,
            port,
            args = ?args,
            "[VNC] Launching external viewer"
        );

        let mut cmd = Command::new(&program);
        cmd.args(&args);

        // Don't capture stdout/stderr so the viewer can run independently
        cmd.stdout(Stdio::null());
        cmd.stderr(Stdio::null());

        // Spawn the process
        match cmd.spawn() {
            Ok(child) => {
                *self.external_process.borrow_mut() = Some(child);
                // Replaces (and so removes) a previous launch's file.
                *self.external_password_file.borrow_mut() = password_file;
                Ok(())
            }
            Err(e) => Err(SessionError::connection_failed(format!(
                "Failed to start VNC viewer '{viewer}': {e}"
            ))),
        }
    }

    /// Disconnects from the VNC server
    ///
    /// This terminates any external VNC viewer process and cleans up resources.
    pub fn disconnect(&self) {
        // Disconnect embedded widget if using native mode
        if *self.is_embedded_native.borrow() {
            self.embedded_widget.disconnect();
        }

        // Kill external process if running
        if let Some(mut child) = self.external_process.borrow_mut().take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        // The viewer is gone, so its password file goes too.
        self.external_password_file.borrow_mut().take();

        // Reset state
        *self.is_external.borrow_mut() = false;
        *self.is_embedded_native.borrow_mut() = false;
        *self.state.borrow_mut() = SessionState::Disconnected;
        self.status_label.set_text(&i18n("Disconnected"));
        self.spinner.set_visible(false);

        if let Some(ref callback) = *self.state_callback.borrow() {
            callback(SessionState::Disconnected);
        }
    }

    /// Reconnects using the stored configuration
    ///
    /// This method attempts to reconnect to the VNC server using the
    /// configuration from the previous connection.
    ///
    /// # Errors
    ///
    /// Returns an error if no previous configuration exists or if
    /// the connection fails.
    pub fn reconnect(&self) -> Result<(), SessionError> {
        // Try to reconnect using embedded widget
        self.embedded_widget
            .reconnect()
            .map_err(|e| SessionError::connection_failed(e.to_string()))
    }

    /// Connects a callback for reconnect button clicks
    ///
    /// The callback is invoked when the user clicks the Reconnect button
    /// after a session has disconnected or encountered an error.
    pub fn connect_reconnect<F>(&self, callback: F)
    where
        F: Fn() + 'static,
    {
        self.embedded_widget.connect_reconnect(callback);
    }

    /// Returns whether the session is using an external viewer
    #[must_use]
    pub fn is_external(&self) -> bool {
        *self.is_external.borrow()
    }

    /// Returns the GTK widget for embedding in containers
    #[must_use]
    pub fn widget(&self) -> &gtk4::Widget {
        self.overlay.upcast_ref()
    }

    /// Returns the drawing area the remote desktop is painted on
    #[must_use]
    pub fn drawing_area(&self) -> &gtk4::DrawingArea {
        self.embedded_widget.drawing_area()
    }

    /// Returns the current session state
    #[must_use]
    pub fn state(&self) -> SessionState {
        self.state.borrow().clone()
    }

    /// Returns whether the session is connected
    #[must_use]
    pub fn is_connected(&self) -> bool {
        self.state.borrow().is_connected()
    }

    /// Connects a callback for state changes
    ///
    /// This callback is invoked whenever the session state changes.
    pub fn connect_state_changed<F>(&self, callback: F)
    where
        F: Fn(SessionState) + 'static,
    {
        *self.state_callback.borrow_mut() = Some(Box::new(callback));
    }

    /// Connects a callback for View Only toggle changes (forwards to the
    /// embedded widget), so the host can mirror the read-only state — e.g. the
    /// tab's eye marker — without reaching into the widget's config.
    pub fn connect_view_only_changed<F>(&self, callback: F)
    where
        F: Fn(bool) + 'static,
    {
        self.embedded_widget.connect_view_only_changed(callback);
    }
}

impl VncSessionWidget {
    /// Connects a callback for every frame the server delivers (forwards to the
    /// embedded widget). Fires from the event stream, not from drawing.
    pub fn connect_frame_arrived<F>(&self, callback: F)
    where
        F: Fn() + 'static,
    {
        self.embedded_widget.connect_frame_arrived(callback);
    }
}

impl VncSessionWidget {
    /// Reports each start and end of the "Connecting to …" attempt (forwards to
    /// the embedded widget), for the tab's loading spinner.
    pub fn connect_connecting_changed<F: Fn(bool) + 'static>(&self, callback: F) {
        self.embedded_widget.connect_connecting_changed(callback);
    }
}

impl Default for VncSessionWidget {
    fn default() -> Self {
        Self::new()
    }
}

// Manual Debug implementation since we can't derive it for callback types
impl std::fmt::Debug for VncSessionWidget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VncSessionWidget")
            .field("state", &self.state.borrow())
            .finish_non_exhaustive()
    }
}

/// Registry id of the viewers `resolve_vnc_viewer` picks from.
const VNC_VIEWER_COMPONENT: &str = "vnc-viewer";

/// What a session that has no external VNC viewer to fall back to tells the
/// user, in the interface language.
///
/// The advice is the component registry's install plan for `host`: the command
/// for its package manager, or the plan's note where there is none (macOS, an
/// unknown distribution, a sandbox, a RHEL-family host).
fn missing_viewer_message(host: HostInfo) -> String {
    let Some(plan) = install_plan(VNC_VIEWER_COMPONENT, &host) else {
        return i18n("No VNC viewer found. Install TigerVNC or Remmina.");
    };
    let commands: Vec<&str> = plan
        .commands
        .iter()
        .map(|command| command.command)
        .collect();
    if commands.is_empty() {
        let note = plan.note.as_deref().map(i18n).unwrap_or_default();
        i18n_f("No VNC viewer found. {}", &[&note])
    } else {
        i18n_f(
            "No VNC viewer found. Install one with: {}",
            &[&commands.join("; ")],
        )
    }
}

/// Never called: makes the registry notes [`missing_viewer_message`] passes to
/// `i18n()` visible to `xgettext`. These are the notes a native host gets; the
/// ones the registry composes for a sandbox or a RHEL-family host have no msgid
/// and are shown in English.
fn _install_note_markers() {
    i18n("Install tigervnc-viewer (tigervnc) package. Alternatives: gvncviewer, remmina, krdc");
    i18n("Install a VNC viewer (RealVNC or TigerVNC), or use macOS Screen Sharing");
}

#[cfg(test)]
mod tests {
    use super::*;

    // Note: These tests require GTK to be initialized, which may not be available
    // in all test environments. The property tests in rustconn-core handle
    // the core logic testing without GTK dependencies.

    #[test]
    fn test_session_state_transitions() {
        // Test that state transitions are properly validated
        let disconnected = SessionState::Disconnected;
        assert!(disconnected.can_transition_to(&SessionState::Connecting));
        assert!(!disconnected.can_transition_to(&SessionState::Connected));

        let connecting = SessionState::Connecting;
        assert!(connecting.can_transition_to(&SessionState::Connected));
        assert!(connecting.can_transition_to(&SessionState::Authenticating));
        assert!(connecting.can_transition_to(&SessionState::Disconnected));

        let connected = SessionState::Connected;
        assert!(connected.can_transition_to(&SessionState::Disconnected));
        assert!(!connected.can_transition_to(&SessionState::Connecting));
    }

    /// The advice follows the host: it used to be one English hint per
    /// platform, with no install command, and it went only to the log. The two
    /// notes are the strings `_install_note_markers` gives a msgid.
    #[test]
    fn missing_viewer_message_follows_the_host() {
        use rustconn_core::protocol::{HostArch, HostOs, PackageManager, SandboxKind};

        let host = |os, package_manager, sandbox| HostInfo {
            os,
            package_manager,
            sandbox,
            rhel_family: false,
            arch: HostArch::X86_64,
        };
        let native = SandboxKind::None;

        assert_eq!(
            missing_viewer_message(host(HostOs::Linux, Some(PackageManager::Apt), native)),
            "No VNC viewer found. Install one with: sudo apt install tigervnc-viewer"
        );
        assert_eq!(
            missing_viewer_message(host(HostOs::Linux, Some(PackageManager::Dnf), native)),
            "No VNC viewer found. Install one with: sudo dnf install tigervnc"
        );
        assert_eq!(
            missing_viewer_message(host(HostOs::Linux, None, native)),
            "No VNC viewer found. Install tigervnc-viewer (tigervnc) package. Alternatives: gvncviewer, remmina, krdc"
        );
        assert_eq!(
            missing_viewer_message(host(HostOs::MacOs, Some(PackageManager::Brew), native)),
            "No VNC viewer found. Install a VNC viewer (RealVNC or TigerVNC), or use macOS Screen Sharing"
        );
        let flatpak = missing_viewer_message(host(HostOs::Linux, None, SandboxKind::Flatpak));
        assert!(flatpak.starts_with("No VNC viewer found. "), "{flatpak}");
        assert!(!flatpak.contains("sudo"), "{flatpak}");
    }
}
