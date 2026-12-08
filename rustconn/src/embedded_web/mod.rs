//! Embedded web browser widget using WebKitGTK 6.0
//!
//! This module provides the `EmbeddedWebWidget` struct that embeds a WebKitGTK
//! WebView inside a RustConn tab for Web protocol connections. It implements the
//! `EmbeddedWidget` trait for polymorphic handling alongside RDP and VNC sessions.
//!
//! The widget manages:
//! - Per-connection persistent `NetworkSession` (cookies, local storage)
//! - State machine: Disconnected → Connecting → Connected / Error
//! - 60-second load timeout
//! - Auto-hide navigation toolbar (back/forward/reload/home/zoom) with reveal zone
//! - Credential autofill via JavaScript injection and HTTP Basic Auth
//!
//! # Feature Gate
//!
//! This entire module is gated behind `#[cfg(feature = "web-embedded")]`.

mod autofill;
mod navigation;
mod settings;

use std::cell::RefCell;
use std::rc::Rc;

pub use autofill::AutofillManager;
use gtk4::glib;
use gtk4::prelude::*;
pub use navigation::NavigationToolbar;
use rustconn_core::models::WebConfig;
use secrecy::SecretString;
pub use settings::apply_settings;
use uuid::Uuid;
use webkit6::prelude::*;

use crate::embedded_toolbar_overflow::ToolbarAutoHide;
use crate::embedded_trait::{
    EmbeddedConnectionState, EmbeddedError, EmbeddedWidget, ErrorCallback, ReconnectCallback,
    StateCallback,
};

/// Embedded web browser widget using WebKitGTK 6.0.
///
/// Implements `EmbeddedWidget` for polymorphic handling alongside
/// RDP and VNC sessions in the terminal notebook.
pub struct EmbeddedWebWidget {
    /// Vertical container: overlay (webview + floating toolbar)
    container: gtk4::Box,
    /// Overlay container for floating toolbar over webview.
    /// Stored to prevent GTK from dropping the widget (it has no other owning reference).
    #[expect(
        dead_code,
        reason = "field keeps the GTK widget alive; removing it destroys the overlay"
    )]
    overlay: gtk4::Overlay,
    /// Navigation toolbar (back/forward/reload/home/zoom)
    toolbar: NavigationToolbar,
    /// Revealer wrapping the toolbar for show/hide animation.
    /// Stored to prevent GTK from dropping the widget (it has no other owning reference).
    #[expect(
        dead_code,
        reason = "field keeps the GTK widget alive; removing it destroys the revealer"
    )]
    toolbar_revealer: gtk4::Revealer,
    /// Auto-hide controller for the floating toolbar
    toolbar_auto_hide: Rc<ToolbarAutoHide>,
    /// WebKitGTK WebView instance
    web_view: webkit6::WebView,
    /// Per-connection network session (persistent cookies/storage).
    network_session: webkit6::NetworkSession,
    /// Current connection state
    state: Rc<RefCell<EmbeddedConnectionState>>,
    /// Original configured URL (for Home button / reconnect)
    home_url: Rc<RefCell<String>>,
    /// Connection UUID (for storage path resolution)
    connection_uuid: Uuid,
    /// State change callback
    on_state_changed: Rc<RefCell<Option<StateCallback>>>,
    /// Error callback
    on_error: Rc<RefCell<Option<ErrorCallback>>>,
    /// Fires when the *first* load fails before any content was committed —
    /// i.e. the tab never showed a page (bad host, unreachable, DNS failure,
    /// or a SOCKS-tunnel `Name or service not known`). The window layer uses
    /// this to close the blank tab and show a toast instead of leaving an empty
    /// browser behind. A failure after the page has painted (a broken link the
    /// user clicked) does NOT fire it — that keeps the working tab and its
    /// reconnect banner.
    on_initial_load_failed: Rc<RefCell<Option<Box<dyn Fn(String) + 'static>>>>,
    /// Set once the WebView commits a response (`LoadEvent::Committed`), i.e.
    /// content has begun painting. Distinguishes an initial load that never
    /// rendered from a later navigation failure. Reset on a fresh load/reconnect.
    committed_once: Rc<std::cell::Cell<bool>>,
    /// Fired at every `LoadEvent::Committed` (see `connect_committed`).
    on_committed: Rc<RefCell<Option<Box<dyn Fn() + 'static>>>>,
    /// The "Connecting to …" card, up until the page is committed
    connecting: Rc<crate::connecting_overlay::ConnectingOverlay>,
    /// Reconnect callback
    on_reconnect: Rc<RefCell<Option<ReconnectCallback>>>,
    /// Load timeout source ID
    load_timeout: Rc<RefCell<Option<glib::SourceId>>>,
    /// Autofill manager
    autofill: AutofillManager,
    /// Reconnect banner (shown on disconnect/error).
    /// Appended to the container widget tree; visibility toggled on state changes.
    reconnect_banner: gtk4::Box,
    /// Status label inside the reconnect banner (updated with error description).
    banner_label: gtk4::Label,
    /// Thin progress bar shown during page load (between toolbar and content).
    progress_bar: gtk4::ProgressBar,
    /// Debounce timer for zoom persistence (2 seconds after last change).
    zoom_persist_timer: Rc<RefCell<Option<glib::SourceId>>>,
    /// Callback invoked when zoom level changes (debounced). Receives the new
    /// zoom level for persistence to connection config.
    on_zoom_changed: Rc<RefCell<Option<Box<dyn Fn(f64) + 'static>>>>,
    /// SSH SOCKS tunnel this session browses through, if any.
    ///
    /// Held only to keep the `ssh -N -D` process alive for the widget's
    /// lifetime; dropping the widget drops the tunnel, which closes the proxy.
    #[expect(
        dead_code,
        reason = "field owns the tunnel process; dropping it kills the ssh -D proxy"
    )]
    socks_tunnel: Option<rustconn_core::ssh_tunnel::SshTunnel>,
    /// Relay logging in to a SOCKS proxy for this session, if it needs one.
    #[expect(
        dead_code,
        reason = "field owns the relay; dropping it stops the relay"
    )]
    socks_relay: Option<rustconn_core::socks_relay::SocksRelay>,
}

/// Validates that a URL has a supported scheme for the embedded web browser.
///
/// Accepts `http://`, `https://`, and `file://` schemes.
/// Rejects empty strings and unsupported schemes without initiating a network request.
///
/// # Errors
///
/// Returns `EmbeddedError::ConfigurationError` if the URL is empty or has
/// an unsupported scheme.
pub fn validate_url(url: &str) -> Result<(), EmbeddedError> {
    if url.is_empty() {
        return Err(EmbeddedError::ConfigurationError(
            "URL is empty".to_string(),
        ));
    }

    let lower = url.to_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("file://")
    {
        Ok(())
    } else {
        Err(EmbeddedError::ConfigurationError(format!(
            "Unsupported URL scheme: URL must start with http://, https://, or file:// (got: {})",
            url.chars().take(50).collect::<String>()
        )))
    }
}

/// Creates a persistent `NetworkSession` for the given connection UUID.
///
/// Data is stored at `~/.local/share/rustconn/webkit/<uuid>/` and cache at
/// `~/.cache/rustconn/webkit/<uuid>/`. Falls back to an ephemeral session
/// if the directories cannot be created.
///
/// When `accept_invalid_certs` is true, the session's TLS errors policy is set
/// to `Ignore`, allowing self-signed or expired certificates (common for local
/// services like Cockpit, Proxmox, or dev environments).
pub fn create_network_session(
    uuid: &Uuid,
    accept_invalid_certs: bool,
    socks_proxy: Option<&str>,
) -> webkit6::NetworkSession {
    let uuid_str = uuid.to_string();

    let data_dir = dirs::data_dir()
        .unwrap_or_else(|| std::path::PathBuf::from(".local/share"))
        .join("rustconn")
        .join("webkit")
        .join(&uuid_str);

    let cache_dir = dirs::cache_dir()
        .unwrap_or_else(|| std::path::PathBuf::from(".cache"))
        .join("rustconn")
        .join("webkit")
        .join(&uuid_str);

    // Points the session at a SOCKS5 proxy (the SSH tunnel's port or a proxy the
    // user named) when one is configured, so every request the WebView makes
    // exits through it. Applied to every session variant, including the ephemeral
    // fallbacks below, so a directory failure never silently drops the tunnel.
    let apply_proxy = |session: &webkit6::NetworkSession| {
        if let Some(proxy_uri) = socks_proxy {
            let settings = webkit6::NetworkProxySettings::new(Some(proxy_uri), &[]);
            session.set_proxy_settings(webkit6::NetworkProxyMode::Custom, Some(&settings));
        }
    };

    // Attempt to create directories
    if let Err(e) = std::fs::create_dir_all(&data_dir) {
        tracing::warn!(
            path = %data_dir.display(),
            error = %e,
            "Failed to create webkit data directory, using ephemeral session"
        );
        let session = webkit6::NetworkSession::new_ephemeral();
        apply_proxy(&session);
        return session;
    }

    if let Err(e) = std::fs::create_dir_all(&cache_dir) {
        tracing::warn!(
            path = %cache_dir.display(),
            error = %e,
            "Failed to create webkit cache directory, using ephemeral session"
        );
        let session = webkit6::NetworkSession::new_ephemeral();
        apply_proxy(&session);
        return session;
    }

    let data_str = data_dir.to_string_lossy().to_string();
    let cache_str = cache_dir.to_string_lossy().to_string();

    let session = webkit6::NetworkSession::new(Some(&data_str), Some(&cache_str));

    // Persist cookies across restarts (issue #294 was terminal size; this is
    // issue #309). Passing a data directory to `NetworkSession::new` makes the
    // website data manager persistent, but WebKitGTK's cookie manager is a
    // separate subsystem that keeps cookies in memory only until
    // `set_persistent_storage` is called. Without this, a user of an embedded
    // Web connection is logged out every time RustConn restarts, while the
    // System-browser mode — which has its own on-disk profile — stays logged
    // in. The upstream docs frame `set_persistent_storage` as being about
    // "non-session" cookies, but session-login cookies are exactly what most
    // sites set as non-session, so calling it is what makes the login survive.
    // SQLite over the flat-text format because it is the format WebKitGTK's own
    // browsers use and is robust to a crash mid-write.
    if let Some(cookie_manager) = session.cookie_manager() {
        let cookies_path = data_dir.join("cookies.sqlite");
        cookie_manager.set_persistent_storage(
            &cookies_path.to_string_lossy(),
            webkit6::CookiePersistentStorage::Sqlite,
        );
    }

    if accept_invalid_certs {
        session.set_tls_errors_policy(webkit6::TLSErrorsPolicy::Ignore);
    }

    apply_proxy(&session);

    session
}

/// Returns the data directory path for a connection's webkit session.
///
/// Useful for cleanup when a connection is deleted.
#[must_use]
pub fn session_data_dir(uuid: &Uuid) -> std::path::PathBuf {
    dirs::data_dir()
        .unwrap_or_else(|| std::path::PathBuf::from(".local/share"))
        .join("rustconn")
        .join("webkit")
        .join(uuid.to_string())
}

/// Returns the cache directory path for a connection's webkit session.
///
/// Useful for cleanup when a connection is deleted.
#[must_use]
pub fn session_cache_dir(uuid: &Uuid) -> std::path::PathBuf {
    dirs::cache_dir()
        .unwrap_or_else(|| std::path::PathBuf::from(".cache"))
        .join("rustconn")
        .join("webkit")
        .join(uuid.to_string())
}

/// What the page-load timeout needs, as handles.
///
/// The timeout runs in a closure that owns clones rather than the widget (see
/// [`EmbeddedWebWidget::apply_state_presentation`]), and the Reload button in
/// the banner has no widget at all, so both build one of these.
#[derive(Clone)]
struct LoadTimeout {
    state: Rc<RefCell<EmbeddedConnectionState>>,
    on_state_changed: Rc<RefCell<Option<StateCallback>>>,
    on_error: Rc<RefCell<Option<ErrorCallback>>>,
    banner: gtk4::Box,
    banner_label: gtk4::Label,
    toolbar_auto_hide: Rc<ToolbarAutoHide>,
    committed_once: Rc<std::cell::Cell<bool>>,
    on_initial_load_failed: Rc<RefCell<Option<Box<dyn Fn(String) + 'static>>>>,
    connecting: Rc<crate::connecting_overlay::ConnectingOverlay>,
    load_timeout: Rc<RefCell<Option<glib::SourceId>>>,
    home_url: Rc<RefCell<String>>,
}

impl LoadTimeout {
    /// Restarts the 60-second timer, resets the committed flag and arms the
    /// Connecting card. Every load path (first open, Reload, reconnect) goes
    /// through here.
    fn start(&self) {
        if let Some(source_id) = self.load_timeout.borrow_mut().take() {
            source_id.remove();
        }
        // A fresh load starts uncommitted, so the next failure is judged as an
        // initial one until content paints. Reset here because every load path
        // (first open, Reload, reconnect) goes through this.
        self.committed_once.set(false);

        let state = Rc::clone(&self.state);
        let on_state_changed = Rc::clone(&self.on_state_changed);
        let on_error = Rc::clone(&self.on_error);
        let banner = self.banner.clone();
        let banner_label = self.banner_label.clone();
        let toolbar_auto_hide = Rc::clone(&self.toolbar_auto_hide);
        let committed_for_timeout = Rc::clone(&self.committed_once);
        let on_initial_timeout = Rc::clone(&self.on_initial_load_failed);
        let connecting = Rc::clone(&self.connecting);

        // 60-second timeout for page load
        let source_id = glib::timeout_add_seconds_local_once(60, move || {
            connecting.dismiss();
            // Only trigger timeout if still in Connecting state
            if *state.borrow() == EmbeddedConnectionState::Connecting {
                *state.borrow_mut() = EmbeddedConnectionState::Error;

                let timeout_message =
                    crate::i18n::i18n("Connection timed out. Check that the host is reachable.");

                // A timeout before any content painted is an initial failure —
                // close the blank tab and toast, same as a load-failed does.
                if !committed_for_timeout.get()
                    && let Some(ref callback) = *on_initial_timeout.borrow()
                {
                    callback(timeout_message);
                    return;
                }

                // Say so in the banner, the same way a load failure does.
                // Before this the timeout only fired the callbacks, so a page
                // that never finished loading left the user with no explanation
                // and no Reload button.
                banner_label.set_text(&timeout_message);
                EmbeddedWebWidget::apply_state_presentation(
                    EmbeddedConnectionState::Error,
                    &banner,
                    &banner_label,
                    &toolbar_auto_hide,
                );

                if let Some(ref callback) = *on_state_changed.borrow() {
                    callback(EmbeddedConnectionState::Error);
                }

                let error = EmbeddedError::ConnectionFailed(
                    "Page load timed out after 60 seconds".to_string(),
                );
                if let Some(ref callback) = *on_error.borrow() {
                    callback(&error);
                }
            }
        });

        *self.load_timeout.borrow_mut() = Some(source_id);

        // Every load path (first open, reconnect) goes through here.
        self.connecting.arm(crate::connecting_overlay::url_target(
            &self.home_url.borrow(),
        ));
    }
}

impl EmbeddedWebWidget {
    /// Creates a new embedded web widget.
    ///
    /// Validates the URL, creates a persistent network session, configures
    /// WebView settings, connects signals, and begins loading the page.
    ///
    /// # Errors
    ///
    /// Returns `EmbeddedError::ConfigurationError` if the URL is invalid.
    pub fn new(
        connection_uuid: Uuid,
        url: &str,
        config: &WebConfig,
        credentials: Option<(String, SecretString)>,
        socks_tunnel: Option<rustconn_core::ssh_tunnel::SshTunnel>,
        socks_relay: Option<rustconn_core::socks_relay::SocksRelay>,
    ) -> Result<Self, EmbeddedError> {
        // Validate URL before proceeding
        validate_url(url)?;

        // When browsing through an SSH host, the tunnel's local SOCKS port is
        // wired into the network session so every request exits via SSH. The
        // tunnel handle is kept on the widget so the `ssh -N -D` process lives
        // exactly as long as this browsing session.
        let socks_proxy = socks_tunnel
            .as_ref()
            .map(|t| format!("socks5://127.0.0.1:{}", t.local_port()))
            .or_else(|| config.socks_proxy.clone());

        // Create persistent network session for this connection
        let network_session = create_network_session(
            &connection_uuid,
            config.accept_invalid_certs,
            socks_proxy.as_deref(),
        );

        // Create WebView with the network session
        let web_view = webkit6::WebView::builder()
            .network_session(&network_session)
            .build();

        // Ensure WebView can receive keyboard focus (required for split view)
        web_view.set_can_focus(true);
        web_view.set_focusable(true);

        // Take keyboard focus when the page is clicked.
        //
        // The zoom shortcuts are an `EventControllerKey` on this panel's
        // container in the capture phase, so they only see a key press that GTK
        // routes into this container — which means something inside it has to
        // hold the focus. Clicking a toolbar button put the focus there as a side
        // effect of the button press, which is why the shortcuts came alive only
        // after using the toolbar, and why in a split view they kept reaching
        // whichever panel had been clicked last. A click on the page itself was
        // not moving the focus at all, so this does it explicitly.
        //
        // Capture phase and `Denied`: this only observes. WebKit still receives
        // the press for links, form fields and selection.
        let focus_click = gtk4::GestureClick::new();
        focus_click.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let web_view_for_focus = web_view.clone();
        focus_click.connect_pressed(move |gesture, _, _, _| {
            if !web_view_for_focus.has_focus() {
                web_view_for_focus.grab_focus();
            }
            gesture.set_state(gtk4::EventSequenceState::Denied);
        });
        web_view.add_controller(focus_click);

        // Apply settings (JS, user-agent, hardened defaults)
        settings::apply_settings(&web_view, config);

        // Apply persisted zoom level
        if (config.zoom_level - 1.0).abs() > 0.01 {
            web_view.set_zoom_level(config.zoom_level);
        }

        // Create autofill manager
        let autofill = AutofillManager::new(credentials);

        // Create navigation toolbar
        let toolbar = NavigationToolbar::new();
        // A saved 100 % means no zoom was chosen: the panel starts in Fit.
        toolbar
            .zoom_mode()
            .set(crate::web_zoom::WebZoom::from_saved(config.zoom_level));
        // Add overlay styling for floating toolbar
        toolbar.widget().add_css_class("web-toolbar-overlay");

        // Create reconnect banner (hidden by default): [⚠ icon] [status label] [Reload button]
        let reconnect_banner = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        reconnect_banner.set_visible(false);
        reconnect_banner.add_css_class("toolbar");
        reconnect_banner.set_margin_start(6);
        reconnect_banner.set_margin_end(6);
        reconnect_banner.set_margin_top(4);
        reconnect_banner.set_margin_bottom(4);

        let banner_icon = gtk4::Image::from_icon_name("dialog-warning-symbolic");
        banner_icon.add_css_class("warning");
        reconnect_banner.append(&banner_icon);

        let banner_label = gtk4::Label::new(Some(&crate::i18n::i18n("Disconnected")));
        banner_label.set_hexpand(true);
        banner_label.set_halign(gtk4::Align::Start);
        banner_label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        reconnect_banner.append(&banner_label);

        let reload_button = gtk4::Button::with_label(&crate::i18n::i18n("Reload"));
        reload_button.add_css_class("suggested-action");
        reconnect_banner.append(&reload_button);

        // Thin progress bar (Firefox/Chrome style)
        let progress_bar = gtk4::ProgressBar::new();
        progress_bar.set_visible(false);
        progress_bar.set_margin_start(0);
        progress_bar.set_margin_end(0);
        progress_bar.add_css_class("osd");

        // --- Floating toolbar setup (like RDP/VNC) ---
        // Toolbar is wrapped in a Revealer for show/hide animation
        let toolbar_revealer = gtk4::Revealer::new();
        // Crossfade avoids geometry changes during the transition
        toolbar_revealer.set_transition_type(gtk4::RevealerTransitionType::Crossfade);
        toolbar_revealer.set_transition_duration(150);
        toolbar_revealer.set_reveal_child(false);
        // Start non-targetable: the revealer is an overlay child and must not
        // capture input when the toolbar is hidden. ToolbarAutoHide flips this
        // to true when revealing and back to false when hiding.
        toolbar_revealer.set_can_target(false);
        toolbar_revealer.set_valign(gtk4::Align::Start);
        // Hug the navigation toolbar instead of stretching: an expanding
        // revealer made the revealed bar span the full viewer width, and its
        // background swallowed clicks over the whole strip. It sits on the
        // side the reveal handle does (the "Session toolbar position" setting,
        // top centre by default), like the RDP and VNC toolbars.
        toolbar_revealer.set_hexpand(false);
        toolbar_revealer.set_halign(crate::embedded_toolbar_overflow::toolbar_halign(
            crate::app::session_toolbar_handle_position(),
        ));
        toolbar_revealer.set_child(Some(toolbar.widget()));

        // Make web_view expand to fill available space
        web_view.set_vexpand(true);
        web_view.set_hexpand(true);

        // Overlay: webview fills the space, toolbar floats on top
        let overlay = gtk4::Overlay::new();
        overlay.set_child(Some(&web_view));
        // Before the toolbar revealer, so a revealed toolbar stays above it.
        let connecting = crate::connecting_overlay::ConnectingOverlay::attach(&overlay);
        overlay.add_overlay(&toolbar_revealer);
        overlay.set_hexpand(true);
        overlay.set_vexpand(true);

        // Fold the secondary actions into a "⋯" popover when the panel is too
        // narrow for the full toolbar, the same way RDP and VNC do it. Without
        // this the box overflows its allocation in a narrow split panel and the
        // menu button — the last child, and the only route to Copy URL, Open in
        // System Browser, Zoom Reset and Clear Session Data — is what gets
        // clipped away.
        //
        // Skipped when the connection asked for no toolbar (issue #260): this
        // variant of the controller reads the allocated width from a tick
        // callback, so it would run once per frame for a toolbar that is never
        // shown. The RDP and VNC variants watch a resize signal instead and are
        // left alone.
        if !config.hide_floating_toolbar {
            crate::embedded_toolbar_overflow::ToolbarOverflow::new(
                toolbar.widget(),
                toolbar.overflow_actions(),
            )
            .attach_to_widget(&overlay);
        }

        // Attach ToolbarAutoHide controller to the overlay. The reveal handle
        // sits at the top centre, like RDP's and VNC's — the trailing corner it
        // used to take is where the split view puts its own panel arrow, which
        // covered this one completely in a split pane.
        let toolbar_auto_hide =
            ToolbarAutoHide::attach(&overlay, toolbar.widget(), &toolbar_revealer);
        // Unlike RDP and VNC, this viewer has its `WebConfig` while it is being
        // built, so the choice is applied here rather than through a setter.
        toolbar_auto_hide.set_enabled(!config.hide_floating_toolbar);

        // Build main container: progress bar + reconnect banner + overlay (webview + toolbar)
        let container = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        container.append(&progress_bar);
        container.append(&reconnect_banner);
        container.append(&overlay);

        // No `set_focus_child` chain here on purpose. A pair of those calls used
        // to sit at this spot, justified as making `container.grab_focus()` reach
        // the WebView so the zoom shortcuts would work in a split panel. Nothing
        // calls `grab_focus()` on this container, `gtk_widget_set_focus_child` is
        // documented as an API for widget *implementations*, and GTK overwrites
        // the value during focus navigation — so the pair was inert. What makes
        // the shortcuts land in the right panel is the `GestureClick` above,
        // which takes the focus on a press exactly as the RDP drawing area
        // (`embedded_rdp::input`) and the VNC one already do.
        let state = Rc::new(RefCell::new(EmbeddedConnectionState::Disconnected));
        let committed_once = Rc::new(std::cell::Cell::new(false));
        let on_initial_load_failed: Rc<RefCell<Option<Box<dyn Fn(String) + 'static>>>> =
            Rc::new(RefCell::new(None));
        let home_url = Rc::new(RefCell::new(url.to_string()));
        let on_state_changed: Rc<RefCell<Option<StateCallback>>> = Rc::new(RefCell::new(None));
        let on_error: Rc<RefCell<Option<ErrorCallback>>> = Rc::new(RefCell::new(None));
        let on_reconnect: Rc<RefCell<Option<ReconnectCallback>>> = Rc::new(RefCell::new(None));
        let load_timeout: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));

        let widget = Self {
            container,
            overlay,
            toolbar,
            toolbar_revealer,
            toolbar_auto_hide,
            web_view,
            network_session,
            state,
            home_url,
            connection_uuid,
            on_state_changed,
            on_error,
            on_initial_load_failed,
            committed_once,
            on_committed: Rc::new(RefCell::new(None)),
            connecting,
            on_reconnect,
            load_timeout,
            autofill,
            reconnect_banner,
            banner_label,
            progress_bar,
            zoom_persist_timer: Rc::new(RefCell::new(None)),
            on_zoom_changed: Rc::new(RefCell::new(None)),
            socks_tunnel,
            socks_relay,
        };

        // Connect Reload button in the reconnect banner
        {
            let home_url = Rc::clone(&widget.home_url);
            let wv = widget.web_view.clone();
            let banner = widget.reconnect_banner.clone();
            let state_ref = Rc::clone(&widget.state);
            let on_state_changed_ref = Rc::clone(&widget.on_state_changed);
            // The Reload button starts the load timeout again, as the first open
            // and a reconnect do: without it a server that accepts the
            // connection and never answers leaves the Connecting card up with
            // nothing to end it.
            let load_timeout_reload = widget.load_timeout_handles();
            reload_button.connect_clicked(move |_| {
                let url = home_url.borrow().clone();
                if validate_url(&url).is_ok() {
                    *state_ref.borrow_mut() = EmbeddedConnectionState::Connecting;
                    if let Some(ref cb) = *on_state_changed_ref.borrow() {
                        cb(EmbeddedConnectionState::Connecting);
                    }
                    banner.set_visible(false);
                    // `start` judges the next failure as an initial one, which
                    // closes the tab. A Reload after a page that was shown keeps
                    // that page's banner instead, as before.
                    let was_committed = load_timeout_reload.committed_once.get();
                    load_timeout_reload.start();
                    load_timeout_reload.committed_once.set(was_committed);
                    wv.load_uri(&url);
                }
            });
        }

        // Bind navigation toolbar to the web view
        widget
            .toolbar
            .bind_to_webview(&widget.web_view, &widget.home_url, &widget.container);

        // Disable autofill button if no credentials available; otherwise
        // connect the click handler to inject credentials into the page.
        if widget.autofill.is_available() {
            widget.connect_autofill_button();
        } else {
            widget.toolbar.autofill_button().set_sensitive(false);
            widget
                .toolbar
                .autofill_button()
                .set_tooltip_text(Some(&crate::i18n::i18n(
                    "No credentials configured for this connection",
                )));
        }

        // Connect load-changed signal
        widget.connect_load_changed_signal();

        // Honour pages that ask for a second web view (target="_blank",
        // window.open, "Open Link in New Window")
        widget.connect_create_signal();

        // Connect TLS certificate error signal for self-signed cert handling
        widget.connect_tls_error_signal();

        // Connect authenticate signal for HTTP Basic/Digest Auth
        widget.connect_authenticate_signal();

        // Connect download signal for file downloads
        widget.connect_download_signal();

        // Connect progress bar to estimated-load-progress
        widget.connect_progress_signal();

        // Connect zoom persistence (debounced 2s)
        widget.connect_zoom_persist_signal();

        // Connect auto-fit zoom for small containers (enabled by default)
        widget.connect_autofit_zoom();

        // Set initial state and begin loading
        widget.set_state(EmbeddedConnectionState::Connecting);
        widget.start_load_timeout();
        widget.web_view.load_uri(url);

        Ok(widget)
    }

    /// Applies the banner and toolbar presentation that belongs to a state.
    ///
    /// Not a method, because [`set_state`](Self::set_state) is not the only path
    /// that changes the state: the `load-failed` signal handler and the load
    /// timeout both run in closures that own a few `Rc` clones rather than the
    /// widget, and both used to write the state field directly — which left the
    /// toolbar untouched on the two transitions that matter most. Every writer
    /// calls this, so the presentation cannot drift from the state again.
    fn apply_state_presentation(
        new_state: EmbeddedConnectionState,
        reconnect_banner: &gtk4::Box,
        banner_label: &gtk4::Label,
        toolbar_auto_hide: &Rc<ToolbarAutoHide>,
    ) {
        match new_state {
            EmbeddedConnectionState::Error => {
                // The label is left alone: the caller has already put the reason
                // in it, and only the caller knows what went wrong.
                reconnect_banner.set_visible(true);
                // Deliberately not `hide()`, which is what an RDP or VNC session
                // does here. An error page is something the user navigates away
                // from, and Back, the URL bar and the menu are the way out — so
                // the toolbar has to stay reachable.
                toolbar_auto_hide.show_briefly();
            }
            EmbeddedConnectionState::Disconnected => {
                banner_label.set_text(&crate::i18n::i18n("Disconnected"));
                reconnect_banner.set_visible(true);
                // Nothing to navigate once the session is over; the banner's
                // Reload button is the way back in.
                toolbar_auto_hide.hide();
            }
            EmbeddedConnectionState::Connecting | EmbeddedConnectionState::Connected => {
                reconnect_banner.set_visible(false);
                // Show the toolbar briefly, then let it auto-hide.
                toolbar_auto_hide.show_briefly();
            }
        }
    }

    /// Sets the connection state, notifies the callback, and updates banner visibility.
    fn set_state(&self, new_state: EmbeddedConnectionState) {
        *self.state.borrow_mut() = new_state;

        Self::apply_state_presentation(
            new_state,
            &self.reconnect_banner,
            &self.banner_label,
            &self.toolbar_auto_hide,
        );

        if let Some(ref callback) = *self.on_state_changed.borrow() {
            callback(new_state);
        }
    }

    /// Starts a 60-second load timeout timer.
    ///
    /// If the page does not finish loading within 60 seconds, the widget
    /// transitions to Error state with a timeout indication.
    fn start_load_timeout(&self) {
        self.load_timeout_handles().start();
    }

    /// The handles [`LoadTimeout::start`] works on. The Reload button in the
    /// banner has no widget to call a method on, so it holds these instead.
    fn load_timeout_handles(&self) -> LoadTimeout {
        LoadTimeout {
            state: Rc::clone(&self.state),
            on_state_changed: Rc::clone(&self.on_state_changed),
            on_error: Rc::clone(&self.on_error),
            banner: self.reconnect_banner.clone(),
            banner_label: self.banner_label.clone(),
            toolbar_auto_hide: Rc::clone(&self.toolbar_auto_hide),
            committed_once: Rc::clone(&self.committed_once),
            on_initial_load_failed: Rc::clone(&self.on_initial_load_failed),
            connecting: Rc::clone(&self.connecting),
            load_timeout: Rc::clone(&self.load_timeout),
            home_url: Rc::clone(&self.home_url),
        }
    }

    /// Cancels any running load timeout timer.
    fn cancel_load_timeout(&self) {
        if let Some(source_id) = self.load_timeout.borrow_mut().take() {
            source_id.remove();
        }
    }

    /// Follows links the page wants to open in a second web view.
    ///
    /// WebKit emits `create` whenever a page asks for another web view:
    /// `target="_blank"`, `window.open()`, or the context menu's "Open Link in
    /// New Window". The handler is expected to return the view that should take
    /// the load; returning nothing — which is what happens with no handler
    /// connected at all — makes WebKit drop the request without a word. The
    /// link then simply does nothing, and neither does "Open Link in New
    /// Window", which is what this connection type looked like until now.
    ///
    /// The requested URI is loaded in this same view instead of a new one. The
    /// session lives in the view's `NetworkSession`, so sending it to a fresh
    /// view — or to the system browser — would arrive unauthenticated at a site
    /// the user is already logged into. Back returns to the previous page,
    /// since the load goes through the normal history.
    fn connect_create_signal(&self) {
        self.web_view
            .connect_create(move |web_view, navigation_action| {
                let uri = navigation_action
                    .request()
                    .and_then(|request| request.uri())
                    .map(|uri| uri.to_string());

                match uri {
                    // `window.open()` with no argument asks for an empty view for
                    // scripts to write into. Nothing to load, and nowhere to write.
                    None => tracing::debug!("Ignoring a new-view request that carries no URI"),
                    Some(uri) => {
                        tracing::debug!(%uri, "Loading a new-view request in the current view");
                        web_view.load_uri(&uri);
                    }
                }

                // No second view is handed back: the load was taken over above.
                None
            });
    }

    /// Connects the WebView `load-changed` signal to update connection state.
    ///
    /// Maps WebKitGTK `LoadEvent` variants to `EmbeddedConnectionState`:
    /// - `Started` / `Redirected` → `Connecting`
    /// - `Finished` → `Connected`
    fn connect_load_changed_signal(&self) {
        let state = Rc::clone(&self.state);
        let on_state_changed = Rc::clone(&self.on_state_changed);
        let load_timeout = Rc::clone(&self.load_timeout);
        let banner_for_load = self.reconnect_banner.clone();
        let committed_for_load = Rc::clone(&self.committed_once);
        let connecting_for_load = Rc::clone(&self.connecting);
        let on_committed = Rc::clone(&self.on_committed);

        self.web_view.connect_load_changed(move |_web_view, event| {
            use webkit6::LoadEvent;

            let new_state = match event {
                LoadEvent::Started | LoadEvent::Redirected => {
                    Some(EmbeddedConnectionState::Connecting)
                }
                LoadEvent::Committed => {
                    // The response has begun painting — from here on a failure is
                    // a *later* navigation error, not a blank initial load.
                    committed_for_load.set(true);
                    // The page has something to show.
                    connecting_for_load.dismiss();
                    if let Some(callback) = on_committed.borrow().as_ref() {
                        callback();
                    }
                    None // Intermediate, no state change
                }
                LoadEvent::Finished => {
                    connecting_for_load.dismiss();
                    // Cancel timeout on successful load
                    if let Some(source_id) = load_timeout.borrow_mut().take() {
                        source_id.remove();
                    }
                    Some(EmbeddedConnectionState::Connected)
                }
                _ => None,
            };

            if let Some(new_state) = new_state {
                *state.borrow_mut() = new_state;
                // Hide banner on successful navigation
                match new_state {
                    EmbeddedConnectionState::Connecting | EmbeddedConnectionState::Connected => {
                        banner_for_load.set_visible(false);
                    }
                    _ => {}
                }
                if let Some(ref callback) = *on_state_changed.borrow() {
                    callback(new_state);
                }
            }
        });

        // Connect load-failed signal for error handling
        let state_err = Rc::clone(&self.state);
        let on_state_changed_err = Rc::clone(&self.on_state_changed);
        let on_error = Rc::clone(&self.on_error);
        let load_timeout_err = Rc::clone(&self.load_timeout);
        let banner_for_error = self.reconnect_banner.clone();
        let banner_label_for_error = self.banner_label.clone();
        let toolbar_auto_hide_for_error = Rc::clone(&self.toolbar_auto_hide);
        let committed_for_error = Rc::clone(&self.committed_once);
        let on_initial_load_failed = Rc::clone(&self.on_initial_load_failed);
        let connecting_for_error = Rc::clone(&self.connecting);

        self.web_view
            .connect_load_failed(move |_web_view, _event, _uri, error| {
                connecting_for_error.dismiss();
                // Cancel timeout on failure
                if let Some(source_id) = load_timeout_err.borrow_mut().take() {
                    source_id.remove();
                }

                *state_err.borrow_mut() = EmbeddedConnectionState::Error;

                // Truncate error description to 200 characters (UTF-8 safe)
                let description = error.message().to_string();
                let truncated = if description.len() > 200 {
                    let boundary = description.floor_char_boundary(197);
                    format!("{}…", &description[..boundary])
                } else {
                    description
                };

                // The first load never painted: there is nothing to keep. Hand
                // the reason to the initial-load-failed callback (the window
                // closes the blank tab and shows a toast) instead of dressing up
                // an empty page with a banner. Only when the callback is absent
                // do we fall through to the banner presentation, so a build that
                // does not wire it still shows *something*.
                if !committed_for_error.get()
                    && let Some(ref callback) = *on_initial_load_failed.borrow()
                {
                    callback(truncated);
                    // The tab is going away; do not also paint the banner.
                    return true;
                }

                // Update banner label with error, then apply the presentation
                // that belongs to Error — this is what keeps the toolbar
                // reachable so the user can navigate away from the error page.
                banner_label_for_error.set_text(&truncated);
                Self::apply_state_presentation(
                    EmbeddedConnectionState::Error,
                    &banner_for_error,
                    &banner_label_for_error,
                    &toolbar_auto_hide_for_error,
                );

                if let Some(ref callback) = *on_state_changed_err.borrow() {
                    callback(EmbeddedConnectionState::Error);
                }

                let embedded_error = EmbeddedError::ConnectionFailed(truncated);
                if let Some(ref callback) = *on_error.borrow() {
                    callback(&embedded_error);
                }

                // Return true to indicate we handled the error
                true
            });
    }

    /// Connects the `load-failed-with-tls-errors` signal for TOFU certificate handling.
    ///
    /// When WebKitGTK encounters a TLS certificate error (self-signed, expired,
    /// wrong host), this handler applies the "Trust On First Use" pattern:
    /// sets the TLS policy to Ignore and reloads the page automatically.
    /// A toast is shown to inform the user that the certificate was accepted.
    fn connect_tls_error_signal(&self) {
        let network_session = self.network_session.clone();
        let home_url = Rc::clone(&self.home_url);
        let load_timeout = Rc::clone(&self.load_timeout);

        self.web_view.connect_load_failed_with_tls_errors(
            move |web_view, failing_uri, _certificate, _errors| {
                // Cancel timeout — we are about to retry
                if let Some(source_id) = load_timeout.borrow_mut().take() {
                    source_id.remove();
                }

                tracing::info!(
                    uri = %failing_uri,
                    "TLS certificate error — accepting and reloading (TOFU)"
                );

                // Switch policy to ignore TLS errors and reload
                network_session.set_tls_errors_policy(webkit6::TLSErrorsPolicy::Ignore);

                // Reload using the original URL (failing_uri may differ due to redirects)
                let url = home_url.borrow().clone();
                web_view.load_uri(&url);

                // Show informational toast
                crate::toast::show_info_toast_on_active_window(&crate::i18n::i18n(
                    "TLS certificate accepted (self-signed or untrusted)",
                ));

                // Return true — we handled the error, suppress default behavior
                true
            },
        );
    }

    /// Connects the `authenticate` signal for HTTP Basic/Digest auth handling.
    ///
    /// When the WebView encounters an HTTP Basic/Digest authentication challenge,
    /// the stored credentials are used to respond automatically. If no credentials
    /// are configured, the signal is not connected and WebKitGTK shows its
    /// default authentication dialog.
    fn connect_authenticate_signal(&self) {
        if !self.autofill.is_available() {
            return;
        }

        // Clone credentials for the signal closure. The closure needs owned
        // copies since it outlives this function call.
        let username = self.autofill.username().map(String::from);
        let password = self.autofill.password().cloned();

        self.web_view
            .connect_authenticate(move |_web_view, request| {
                use secrecy::ExposeSecret;
                use zeroize::Zeroizing;

                let (Some(user), Some(pwd)) = (&username, &password) else {
                    return false;
                };

                // Wrap the exposed password in Zeroizing to ensure cleanup.
                let password_plain = Zeroizing::new(pwd.expose_secret().to_string());

                // Create a WebKitGTK Credential and authenticate the request.
                // ForSession persistence — valid for the network session lifetime.
                let credential = webkit6::Credential::new(
                    user,
                    &password_plain,
                    webkit6::CredentialPersistence::ForSession,
                );

                request.authenticate(Some(&credential));

                tracing::debug!(
                    host = ?request.host(),
                    scheme = ?request.scheme(),
                    "HTTP authenticate handled with stored credentials"
                );

                // password_plain is zeroized on drop here.
                true
            });
    }

    /// Connects the WebView download signal to handle file downloads.
    ///
    /// When a page initiates a download, the file is saved to the user's
    /// Downloads directory (`~/Downloads/`). A tracing message logs the
    /// download destination.
    fn connect_download_signal(&self) {
        let network_session = self.web_view.network_session().unwrap_or_else(|| {
            // Should never happen — we always create with a network session
            webkit6::NetworkSession::new_ephemeral()
        });

        network_session.connect_download_started(|_session, download| {
            // Set download destination to ~/Downloads/<filename>
            let downloads_dir = dirs::download_dir()
                .unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join("Downloads"));

            // Extract filename from the download response or URI
            let filename = download
                .response()
                .and_then(|r| r.suggested_filename().map(|f| f.to_string()))
                .unwrap_or_else(|| {
                    download
                        .request()
                        .and_then(|req| req.uri().map(|u| u.to_string()))
                        .and_then(|uri| {
                            uri.rsplit('/')
                                .next()
                                .and_then(|seg| seg.split('?').next())
                                .map(String::from)
                        })
                        .unwrap_or_else(|| "download".to_string())
                });

            let dest_path = downloads_dir.join(&filename);
            let dest_uri = format!("file://{}", dest_path.display());
            download.set_destination(&dest_uri);

            tracing::info!(
                destination = %dest_path.display(),
                "Download started"
            );

            // Show toast when download finishes
            let filename_for_toast = filename.clone();
            download.connect_finished(move |_| {
                crate::toast::show_info_toast_on_active_window(&crate::i18n::i18n_f(
                    "Downloaded: {}",
                    &[&filename_for_toast],
                ));
            });
        });
    }

    /// Connects the Autofill toolbar button to inject credentials into the page.
    ///
    /// On click, runs `AutofillManager::inject_credentials` which fills
    /// username/email and password fields via JavaScript. If no form fields
    /// are detected after 3 seconds, shows an informational toast.
    fn connect_autofill_button(&self) {
        let web_view = self.web_view.clone();
        let autofill = AutofillManager::new(self.autofill.username().map(|u| {
            (
                u.to_string(),
                self.autofill
                    .password()
                    .expect("password must be Some when is_available() is true")
                    .clone(),
            )
        }));

        self.toolbar.autofill_button().connect_clicked(move |_| {
            autofill.inject_credentials(&web_view, || {
                crate::toast::show_info_toast_on_active_window(&crate::i18n::i18n(
                    "No login form fields found on this page",
                ));
            });
        });
    }

    /// Connects `notify::estimated-load-progress` to show a thin progress bar
    /// during page loads.
    ///
    /// The progress bar is shown when loading starts (progress > 0) and hidden
    /// when loading completes (progress reaches 1.0 or load finishes).
    fn connect_progress_signal(&self) {
        let progress_bar = self.progress_bar.clone();

        self.web_view
            .connect_notify_local(Some("estimated-load-progress"), move |web_view, _| {
                let progress = web_view.estimated_load_progress();
                if progress > 0.0 && progress < 1.0 {
                    progress_bar.set_visible(true);
                    progress_bar.set_fraction(progress);
                } else {
                    // Loading complete or not started — hide the bar
                    progress_bar.set_visible(false);
                    progress_bar.set_fraction(0.0);
                }
            });
    }

    /// Connects `notify::zoom-level` with a 2-second debounce to persist the
    /// zoom level when the user changes it.
    ///
    /// Each zoom change resets the 2-second timer. When the timer fires, the
    /// `on_zoom_changed` callback is invoked with the current zoom level.
    fn connect_zoom_persist_signal(&self) {
        let zoom_timer = Rc::clone(&self.zoom_persist_timer);
        let on_zoom_changed = Rc::clone(&self.on_zoom_changed);

        // What is saved is the mode's level: a zoom the user chose, or 1.0 for
        // Fit. Never the level Fit computed for this panel's width.
        let zoom_mode = self.toolbar.zoom_mode();
        self.web_view
            .connect_notify_local(Some("zoom-level"), move |_, _| {
                let new_zoom = zoom_mode.get().saved();

                // Cancel any pending timer (debounce reset)
                if let Some(source_id) = zoom_timer.borrow_mut().take() {
                    source_id.remove();
                }

                // Schedule persistence after 2 seconds of no further changes
                let on_zoom_cb = Rc::clone(&on_zoom_changed);
                let timer_ref = Rc::clone(&zoom_timer);
                let source_id = glib::timeout_add_seconds_local_once(2, move || {
                    // Clear the timer reference
                    timer_ref.borrow_mut().take();
                    // Invoke the persistence callback
                    if let Some(ref callback) = *on_zoom_cb.borrow() {
                        callback(new_zoom);
                    }
                });

                *zoom_timer.borrow_mut() = Some(source_id);
            });
    }

    /// Registers a callback invoked when the zoom level changes (debounced 2s).
    ///
    /// The callback receives the new zoom level (f64, range 0.3–3.0) and should
    /// persist it to the connection's `WebConfig.zoom_level` field.
    pub fn connect_zoom_changed<F>(&self, callback: F)
    where
        F: Fn(f64) + 'static,
    {
        *self.on_zoom_changed.borrow_mut() = Some(Box::new(callback));
    }

    /// Keeps Fit mode in step with the panel width.
    ///
    /// A WebView has no resize signal, so a tick callback watches the width and
    /// applies the Fit level only when it changed, and only in Fit: a level the
    /// user chose is never touched, which the old per-frame check did not
    /// respect (it undid a Zoom In in a narrow panel on the next frame).
    fn connect_autofit_zoom(&self) {
        let zoom_mode = self.toolbar.zoom_mode();
        let last_width = Rc::new(std::cell::Cell::new(0));
        self.web_view.add_tick_callback(move |web_view, _| {
            let width = web_view.width();
            if width > 0
                && width != last_width.replace(width)
                && matches!(zoom_mode.get(), crate::web_zoom::WebZoom::Fit)
            {
                let target = crate::web_zoom::fit_level(f64::from(width));
                if (web_view.zoom_level() - target).abs() > 0.05 {
                    web_view.set_zoom_level(target);
                }
            }
            glib::ControlFlow::Continue
        });
    }

    /// Connects a state change callback.
    pub fn connect_state_changed<F>(&self, callback: F)
    where
        F: Fn(EmbeddedConnectionState) + 'static,
    {
        *self.on_state_changed.borrow_mut() = Some(Box::new(callback));
    }

    /// Connects a callback for the first sign of a loaded page: the WebView
    /// committed a response. The host uses it to tell a tab that connected from
    /// one still loading (issue #505). Fires at every commit, so it must be
    /// cheap and idempotent.
    ///
    /// A separate slot because `connect_state_changed` has one, which the
    /// window layer owns, and `Finished` comes too late: a page that never
    /// finishes loading is still a page the user is looking at.
    pub fn connect_committed<F>(&self, callback: F)
    where
        F: Fn() + 'static,
    {
        *self.on_committed.borrow_mut() = Some(Box::new(callback));
    }

    /// Reports each start and end of the "Connecting to …" attempt, for the
    /// tab's loading spinner (see [`crate::connecting_overlay`]).
    pub fn connect_connecting_changed<F: Fn(bool) + 'static>(&self, callback: F) {
        self.connecting.connect_armed_changed(callback);
    }

    /// Connects an error callback.
    pub fn connect_error<F>(&self, callback: F)
    where
        F: Fn(&EmbeddedError) + 'static,
    {
        *self.on_error.borrow_mut() = Some(Box::new(callback));
    }

    /// Connects a callback for a *first* load that failed before any content
    /// painted (bad host, unreachable, DNS/SOCKS `Name or service not known`).
    ///
    /// The window layer uses this to close the blank tab and show a toast
    /// carrying the error message, rather than leaving an empty browser behind.
    /// A failure after the page has already rendered does not fire it.
    pub fn connect_initial_load_failed<F>(&self, callback: F)
    where
        F: Fn(String) + 'static,
    {
        *self.on_initial_load_failed.borrow_mut() = Some(Box::new(callback));
    }

    /// Connects a reconnect callback.
    pub fn connect_reconnect<F>(&self, callback: F)
    where
        F: Fn() + 'static,
    {
        *self.on_reconnect.borrow_mut() = Some(Box::new(callback));
    }

    /// Returns the main container widget.
    #[must_use]
    pub fn widget(&self) -> &gtk4::Box {
        &self.container
    }

    /// Disconnects the embedded web session.
    ///
    /// Cancels the load timeout, stops loading, navigates to `about:blank`,
    /// and transitions to Disconnected state.
    ///
    /// # Errors
    ///
    /// Currently infallible but returns `Result` for `EmbeddedWidget` trait
    /// contract compatibility.
    pub fn disconnect(&self) -> Result<(), EmbeddedError> {
        self.cancel_load_timeout();
        self.connecting.dismiss();
        self.web_view.stop_loading();
        self.web_view.load_uri("about:blank");
        self.set_state(EmbeddedConnectionState::Disconnected);
        Ok(())
    }

    /// Reconnects by reloading the original (home) URL.
    ///
    /// # Errors
    ///
    /// Returns `EmbeddedError::ConfigurationError` if the home URL is no
    /// longer valid.
    pub fn reconnect(&self) -> Result<(), EmbeddedError> {
        let url = self.home_url.borrow().clone();
        validate_url(&url)?;
        self.set_state(EmbeddedConnectionState::Connecting);
        self.start_load_timeout();
        self.web_view.load_uri(&url);
        Ok(())
    }

    /// Returns a reference to the WebView.
    #[must_use]
    pub fn web_view(&self) -> &webkit6::WebView {
        &self.web_view
    }

    /// Returns a reference to the navigation toolbar.
    #[must_use]
    pub fn toolbar(&self) -> &NavigationToolbar {
        &self.toolbar
    }

    /// Returns a reference to the autofill manager.
    #[must_use]
    pub fn autofill_manager(&self) -> &AutofillManager {
        &self.autofill
    }

    /// Returns the connection UUID.
    #[must_use]
    pub fn connection_uuid(&self) -> Uuid {
        self.connection_uuid
    }
}

impl EmbeddedWidget for EmbeddedWebWidget {
    fn widget(&self) -> &gtk4::Box {
        &self.container
    }

    fn state(&self) -> EmbeddedConnectionState {
        *self.state.borrow()
    }

    fn is_embedded(&self) -> bool {
        true
    }

    fn disconnect(&self) -> Result<(), EmbeddedError> {
        self.cancel_load_timeout();
        self.connecting.dismiss();
        self.web_view.stop_loading();
        self.web_view.load_uri("about:blank");
        self.set_state(EmbeddedConnectionState::Disconnected);
        Ok(())
    }

    fn reconnect(&self) -> Result<(), EmbeddedError> {
        let url = self.home_url.borrow().clone();
        validate_url(&url)?;
        self.set_state(EmbeddedConnectionState::Connecting);
        self.start_load_timeout();
        self.web_view.load_uri(&url);
        Ok(())
    }

    fn send_ctrl_alt_del(&self) {
        // No-op: Web protocol does not support remote key injection.
    }

    fn protocol_name(&self) -> &'static str {
        "Web"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_validate_url_accepts_http() {
        assert!(validate_url("http://example.com").is_ok());
    }

    #[test]
    fn test_validate_url_accepts_https() {
        assert!(validate_url("https://example.com").is_ok());
    }

    #[test]
    fn test_validate_url_accepts_file() {
        assert!(validate_url("file:///path/to/file.html").is_ok());
    }

    #[test]
    fn test_validate_url_rejects_empty() {
        let result = validate_url("");
        assert!(result.is_err());
        match result.unwrap_err() {
            EmbeddedError::ConfigurationError(msg) => {
                assert!(msg.contains("empty"));
            }
            _ => panic!("Expected ConfigurationError"),
        }
    }

    #[test]
    fn test_validate_url_rejects_unsupported_scheme() {
        assert!(validate_url("ftp://example.com").is_err());
        assert!(validate_url("ssh://example.com").is_err());
        assert!(validate_url("example.com").is_err());
        assert!(validate_url("javascript:alert(1)").is_err());
    }

    #[test]
    fn test_validate_url_case_insensitive() {
        assert!(validate_url("HTTP://example.com").is_ok());
        assert!(validate_url("HTTPS://example.com").is_ok());
        assert!(validate_url("FILE:///path").is_ok());
    }

    #[test]
    fn test_session_data_dir_uses_uuid() {
        let uuid = Uuid::parse_str("12345678-1234-1234-1234-123456789abc").unwrap();
        let path = session_data_dir(&uuid);
        assert!(
            path.to_string_lossy()
                .contains("12345678-1234-1234-1234-123456789abc")
        );
        assert!(path.to_string_lossy().contains("webkit"));
    }

    #[test]
    fn test_session_cache_dir_uses_uuid() {
        let uuid = Uuid::parse_str("12345678-1234-1234-1234-123456789abc").unwrap();
        let path = session_cache_dir(&uuid);
        assert!(
            path.to_string_lossy()
                .contains("12345678-1234-1234-1234-123456789abc")
        );
        assert!(path.to_string_lossy().contains("webkit"));
    }

    #[test]
    fn test_session_dirs_are_isolated() {
        let uuid1 = Uuid::parse_str("11111111-1111-1111-1111-111111111111").unwrap();
        let uuid2 = Uuid::parse_str("22222222-2222-2222-2222-222222222222").unwrap();

        let data1 = session_data_dir(&uuid1);
        let data2 = session_data_dir(&uuid2);
        assert_ne!(data1, data2);

        let cache1 = session_cache_dir(&uuid1);
        let cache2 = session_cache_dir(&uuid2);
        assert_ne!(cache1, cache2);

        // Ensure no path is a prefix of the other
        assert!(!data1.starts_with(&data2));
        assert!(!data2.starts_with(&data1));
    }

    // Feature: embedded-web-browser, Property 1: URL Validation Round-Trip
    mod property_tests {
        use proptest::prelude::*;

        use super::*;

        /// Supported URL schemes for the embedded web browser.
        const SUPPORTED_SCHEMES: &[&str] = &["http://", "https://", "file://"];

        /// Strategy generating valid URLs with supported schemes and arbitrary suffixes.
        fn arb_valid_url() -> impl Strategy<Value = String> {
            let scheme = prop_oneof![
                Just("http://".to_string()),
                Just("https://".to_string()),
                Just("file://".to_string()),
                Just("HTTP://".to_string()),
                Just("HTTPS://".to_string()),
                Just("FILE://".to_string()),
                Just("Http://".to_string()),
                Just("Https://".to_string()),
                Just("File://".to_string()),
            ];
            let suffix = "[a-z0-9./]{0,50}";
            (scheme, suffix).prop_map(|(s, rest)| format!("{s}{rest}"))
        }

        /// Strategy generating URLs with random schemes (likely unsupported).
        fn arb_scheme_url() -> impl Strategy<Value = String> {
            let scheme = "[a-z]{0,10}://";
            let suffix = "[a-z0-9./]{0,50}";
            (scheme, suffix).prop_map(|(s, rest)| format!("{s}{rest}"))
        }

        /// Strategy generating completely arbitrary strings (most will be invalid URLs).
        fn arb_arbitrary_string() -> impl Strategy<Value = String> {
            ".*"
        }

        proptest! {
            #![proptest_config(ProptestConfig::with_cases(100))]

            /// **Feature: embedded-web-browser, Property 1: URL Validation Round-Trip**
            ///
            /// For any string accepted by validate_url(), it starts with a supported
            /// scheme (http://, https://, file://) and is non-empty.
            #[test]
            fn accepted_urls_start_with_supported_scheme(url in arb_valid_url()) {
                let result = validate_url(&url);
                // All generated valid URLs should be accepted
                prop_assert!(
                    result.is_ok(),
                    "URL with supported scheme should be accepted: {:?}",
                    url
                );
                // Double-check: accepted URL must be non-empty and start with a supported scheme
                prop_assert!(!url.is_empty(), "Accepted URL must not be empty");
                let lower = url.to_lowercase();
                prop_assert!(
                    SUPPORTED_SCHEMES.iter().any(|s| lower.starts_with(s)),
                    "Accepted URL must start with a supported scheme, got: {:?}",
                    url
                );
            }

            /// **Feature: embedded-web-browser, Property 1: URL Validation Round-Trip**
            ///
            /// For any string without a supported scheme or that is empty,
            /// validate_url() returns an error.
            #[test]
            fn urls_without_supported_scheme_are_rejected(url in arb_scheme_url()) {
                let lower = url.to_lowercase();
                let has_supported_scheme = SUPPORTED_SCHEMES.iter().any(|s| lower.starts_with(s));

                if !has_supported_scheme {
                    let result = validate_url(&url);
                    prop_assert!(
                        result.is_err(),
                        "URL without supported scheme should be rejected: {:?}",
                        url
                    );
                }
            }

            /// **Feature: embedded-web-browser, Property 1: URL Validation Round-Trip**
            ///
            /// For any arbitrary string, if validate_url() accepts it, then it must
            /// start with a supported scheme and be non-empty. If it does not start
            /// with a supported scheme or is empty, it must be rejected.
            #[test]
            fn validation_round_trip_arbitrary_strings(url in arb_arbitrary_string()) {
                let result = validate_url(&url);
                let lower = url.to_lowercase();
                let has_supported_scheme = SUPPORTED_SCHEMES.iter().any(|s| lower.starts_with(s));

                if url.is_empty() || !has_supported_scheme {
                    prop_assert!(
                        result.is_err(),
                        "URL that is empty or lacks supported scheme should be rejected: {:?}",
                        url
                    );
                } else {
                    prop_assert!(
                        result.is_ok(),
                        "URL with supported scheme should be accepted: {:?}",
                        url
                    );
                }
            }

            // ========== Property 3: Session Isolation ==========

            /// **Feature: embedded-web-browser, Property 3: Session Isolation**
            ///
            /// For any two distinct UUIDs, session_data_dir produces non-overlapping
            /// directory paths (neither is a prefix of the other), ensuring cookies and
            /// local storage written by one connection are never readable by the other.
            // Feature: embedded-web-browser, Property 3: Session Isolation
            #[test]
            fn session_data_dirs_are_non_overlapping(
                bytes_a in proptest::array::uniform16(any::<u8>()),
                bytes_b in proptest::array::uniform16(any::<u8>()),
            ) {
                let uuid_a = uuid::Builder::from_bytes(bytes_a)
                    .with_version(uuid::Version::Random)
                    .into_uuid();
                let uuid_b = uuid::Builder::from_bytes(bytes_b)
                    .with_version(uuid::Version::Random)
                    .into_uuid();

                prop_assume!(uuid_a != uuid_b);

                let path_a = session_data_dir(&uuid_a);
                let path_b = session_data_dir(&uuid_b);

                // Paths must be different
                prop_assert_ne!(
                    &path_a, &path_b,
                    "Distinct UUIDs must produce different data directories"
                );

                // Neither path is a prefix of the other (non-overlapping)
                prop_assert!(
                    !path_a.starts_with(&path_b),
                    "Data dir for {:?} should not be a subdirectory of {:?}",
                    uuid_a, uuid_b
                );
                prop_assert!(
                    !path_b.starts_with(&path_a),
                    "Data dir for {:?} should not be a subdirectory of {:?}",
                    uuid_b, uuid_a
                );
            }

            /// **Feature: embedded-web-browser, Property 3: Session Isolation**
            ///
            /// For any two distinct UUIDs, session_cache_dir produces non-overlapping
            /// directory paths, ensuring HTTP disk cache written by one connection is
            /// never accessible to the other.
            // Feature: embedded-web-browser, Property 3: Session Isolation
            #[test]
            fn session_cache_dirs_are_non_overlapping(
                bytes_a in proptest::array::uniform16(any::<u8>()),
                bytes_b in proptest::array::uniform16(any::<u8>()),
            ) {
                let uuid_a = uuid::Builder::from_bytes(bytes_a)
                    .with_version(uuid::Version::Random)
                    .into_uuid();
                let uuid_b = uuid::Builder::from_bytes(bytes_b)
                    .with_version(uuid::Version::Random)
                    .into_uuid();

                prop_assume!(uuid_a != uuid_b);

                let path_a = session_cache_dir(&uuid_a);
                let path_b = session_cache_dir(&uuid_b);

                // Paths must be different
                prop_assert_ne!(
                    &path_a, &path_b,
                    "Distinct UUIDs must produce different cache directories"
                );

                // Neither path is a prefix of the other (non-overlapping)
                prop_assert!(
                    !path_a.starts_with(&path_b),
                    "Cache dir for {:?} should not be a subdirectory of {:?}",
                    uuid_a, uuid_b
                );
                prop_assert!(
                    !path_b.starts_with(&path_a),
                    "Cache dir for {:?} should not be a subdirectory of {:?}",
                    uuid_b, uuid_a
                );
            }
        }
    }
}
