//! Embedded VNC widget using Wayland subsurface
//!
//! This module provides the `EmbeddedVncWidget` struct that enables native VNC
//! session embedding within the GTK4 application using Wayland subsurfaces.
//!
//! # Architecture
//!
//! The embedded VNC widget uses a `DrawingArea` as the rendering target and
//! integrates with a VNC client library for the actual VNC protocol handling.
//! On Wayland, it uses `wl_subsurface` for native compositor integration.

// cast_possible_truncation, cast_precision_loss allowed at workspace level
#![allow(
    clippy::cast_sign_loss,
    reason = "module-wide override for legacy code; refactored case by case"
)]
#![allow(
    clippy::missing_panics_doc,
    reason = "module-wide override for legacy code; refactored case by case"
)]

// Re-export types for external use
pub(crate) use crate::embedded_vnc_types::input_allowed;
pub use crate::embedded_vnc_types::{
    EmbeddedVncError, ErrorCallback, FrameCallback, StateCallback, VncConfig, VncConnectionState,
};

mod ui;
use std::cell::RefCell;
use std::process::{Child, Command};
use std::rc::Rc;
#[cfg(feature = "vnc-embedded")]
use std::sync::{Arc, Mutex as StdMutex};

use gtk4::prelude::*;
use gtk4::{Box as GtkBox, Button, DrawingArea, Label, ToggleButton, glib};
use rustconn_core::vnc_client::is_embedded_vnc_available;
#[cfg(feature = "vnc-embedded")]
use rustconn_core::vnc_client::{
    VncClient, VncClientCommand, VncClientConfig, VncClientEvent, VncCommandSender, VncVisibility,
};
pub use ui::gtk_button_to_vnc_mask;

use crate::i18n::i18n;

/// Sends a desktop-size request without blocking the GTK thread and records it
/// in `last_requested`. When the command queue is full the request is lost, so
/// the record is cleared: the next resize then goes out instead of being
/// swallowed by the hysteresis as already requested.
#[cfg(feature = "vnc-embedded")]
fn try_send_desktop_size(
    sender: &VncCommandSender,
    last_requested: &std::cell::Cell<(u32, u32)>,
    width: u16,
    height: u16,
) {
    last_requested.set((u32::from(width), u32::from(height)));
    if sender
        .try_send(VncClientCommand::SetDesktopSize { width, height })
        .is_err()
    {
        last_requested.set((0, 0));
    }
}

/// Display scale of the viewer: Auto = logical (1.0x), Native follows the
/// display scale, explicit steps use a fixed factor.
#[cfg(feature = "vnc-embedded")]
fn viewer_scale(area: &DrawingArea, config: &VncConfig) -> f64 {
    config
        .scale_override
        .resolved_scale(f64::from(area.scale_factor()))
}

/// The desktop size this viewer asks the server for, or `None` when it must not
/// ask: `Server` mode, nothing allocated yet, or (for `Fixed`) a request after
/// the one made on connect.
///
/// `on_connect` is true for the request made when the session connects and false
/// for the ones that follow a viewer resize.
#[cfg(feature = "vnc-embedded")]
fn wanted_desktop_size(
    area: &DrawingArea,
    config: &VncConfig,
    on_connect: bool,
) -> Option<(u16, u16)> {
    let size = (
        area.width().max(0).unsigned_abs(),
        area.height().max(0).unsigned_abs(),
    );
    wanted_desktop_size_at(area, config, on_connect, size)
}

/// [`wanted_desktop_size`] for an area of `size` logical pixels, which the area
/// may not have reached yet: a window leaving fullscreen passes through larger
/// sizes on its way back.
#[cfg(feature = "vnc-embedded")]
fn wanted_desktop_size_at(
    area: &DrawingArea,
    config: &VncConfig,
    on_connect: bool,
    size: (u32, u32),
) -> Option<(u16, u16)> {
    use rustconn_core::display_geometry::vnc_desktop_request;
    use rustconn_core::models::VncDesktopSize;

    match config.desktop_size {
        VncDesktopSize::Server => None,
        // A fixed size is in device pixels already; scale 1.0 only applies the
        // vnc-rs limits.
        VncDesktopSize::Fixed => {
            on_connect.then(|| vnc_desktop_request(config.width, config.height, 1.0))
        }
        VncDesktopSize::FitWindow => {
            let (width, height) = size;
            if width == 0 || height == 0 {
                return None;
            }
            Some(vnc_desktop_request(
                width,
                height,
                viewer_scale(area, config),
            ))
        }
    }
}

/// Embedded VNC widget using Wayland subsurface
///
/// This widget provides native VNC session embedding within GTK4 applications.
/// It uses a `DrawingArea` for rendering and integrates with a VNC client
/// library for protocol handling.
///
/// # Features
///
/// - Native Wayland subsurface integration
/// - Frame buffer capture and rendering
/// - Keyboard and mouse input forwarding
/// - Dynamic resolution changes on resize
/// - Automatic fallback to external vncviewer
///
/// # Example
///
/// ```ignore
/// use crate::embedded_vnc::{EmbeddedVncWidget, VncConfig};
///
/// let widget = EmbeddedVncWidget::new();
///
/// // Configure connection
/// let config = VncConfig::new("192.168.1.100")
///     .with_password("secret")
///     .with_resolution(1920, 1080);
///
/// // Connect
/// widget.connect(&config)?;
/// ```
pub struct EmbeddedVncWidget {
    /// Main container widget
    container: GtkBox,
    /// Floating toolbar controller shared by pointer, touch, and keyboard paths
    toolbar_auto_hide: Rc<crate::embedded_toolbar_overflow::ToolbarAutoHide>,
    /// Status label for clipboard feedback
    status_label: Label,
    /// Copy button
    copy_button: Button,
    /// Paste button
    paste_button: Button,
    /// View Only toggle — mirrors and edits `VncConfig::view_only` for the live session
    view_only_button: ToggleButton,
    /// The floating session toolbar (bar, More menu, View Only sensitivity)
    session_toolbar: Rc<crate::embedded_session_toolbar::SessionToolbar>,
    /// Drawing area for rendering VNC frames
    drawing_area: DrawingArea,
    /// Fit / Actual Size placement and the panning scrollbars around the area
    viewport: Rc<crate::frame_viewport::FrameViewport>,
    /// The "Connecting to …" card, up until the first frame
    connecting: Rc<crate::connecting_overlay::ConnectingOverlay>,
    /// Persistent Cairo-backed pixel buffer for zero-copy rendering
    cairo_buffer: Rc<RefCell<crate::cairo_buffer::CairoBackedBuffer>>,
    /// Current connection state
    state: Rc<RefCell<VncConnectionState>>,
    /// Current configuration
    config: Rc<RefCell<Option<VncConfig>>>,
    /// VNC viewer child process (for external mode)
    process: Rc<RefCell<Option<Child>>>,
    /// The external viewer's `vncpasswd` file, kept as long as `process` and
    /// removed with it on disconnect
    password_file: Rc<RefCell<Option<rustconn_core::protocol::VncPasswordFile>>>,
    /// Whether using embedded mode or external mode
    is_embedded: Rc<RefCell<bool>>,
    /// Current widget width
    width: Rc<RefCell<u32>>,
    /// Current widget height
    height: Rc<RefCell<u32>>,
    /// VNC server framebuffer width (for coordinate transformation)
    vnc_width: Rc<RefCell<u32>>,
    /// VNC server framebuffer height (for coordinate transformation)
    vnc_height: Rc<RefCell<u32>>,
    /// State change callback
    on_state_changed: Rc<RefCell<Option<StateCallback>>>,
    /// Error callback
    on_error: Rc<RefCell<Option<ErrorCallback>>>,
    /// Frame update callback
    on_frame_update: Rc<RefCell<Option<FrameCallback>>>,
    /// Reconnect callback
    on_reconnect: Rc<RefCell<Option<Box<dyn Fn() + 'static>>>>,
    /// View Only callback — fired whenever the toggle changes the live session's
    /// read-only mode, so the host can mirror it (e.g. the tab's eye marker).
    on_view_only_changed: Rc<RefCell<Option<Box<dyn Fn(bool) + 'static>>>>,
    /// Fired for every `FrameUpdate` and `CopyRect` (see `connect_frame_arrived`).
    on_frame_arrived: Rc<RefCell<Option<Box<dyn Fn() + 'static>>>>,
    /// Reconnect banner (shown when disconnected, at bottom of container)
    reconnect_banner: GtkBox,
    /// Reconnect button inside the banner
    reconnect_button: Button,
    /// Last clipboard text pushed by the server via RFB `ServerCutText`.
    ///
    /// RFB clipboard transfer is push-only: there is no request the client can
    /// send to read the remote clipboard, so the only copy that exists locally
    /// is the one the server volunteered. Keeping it lets the Copy button
    /// re-assert it into the local clipboard after something else has
    /// overwritten it, which is the one thing that button can usefully do.
    remote_clipboard_text: Rc<RefCell<Option<String>>>,
    /// Native VNC client (when vnc-embedded feature is enabled)
    #[cfg(feature = "vnc-embedded")]
    vnc_client: Rc<RefCell<Option<Arc<StdMutex<VncClient>>>>>,
    /// Command sender for the VNC client (when vnc-embedded feature is enabled)
    #[cfg(feature = "vnc-embedded")]
    command_sender: Rc<RefCell<Option<VncCommandSender>>>,
    /// Whether the viewer is on screen, shared with the client loop: the
    /// newest state wins, so no hide/show can arrive out of order
    #[cfg(feature = "vnc-embedded")]
    visibility: Rc<RefCell<Option<VncVisibility>>>,
    /// Wake channel of the running connection. Closing it ends the future
    /// that drains client events, which releases the buffer and the closures
    /// it holds; neither a local `disconnect()` nor a reconnect wakes it.
    #[cfg(feature = "vnc-embedded")]
    wake_tx: Rc<RefCell<Option<async_channel::Sender<()>>>>,
    /// The desktop size last asked of the server (`(0, 0)` = never). The resize
    /// hysteresis is measured from it, not from the size the server reports, so
    /// a refused size is not requested again on every drag step.
    #[cfg(feature = "vnc-embedded")]
    last_requested_size: Rc<std::cell::Cell<(u32, u32)>>,
    /// Pending debounced resize request
    #[cfg(feature = "vnc-embedded")]
    resize_timer: Rc<RefCell<Option<glib::SourceId>>>,
}

impl EmbeddedVncWidget {
    /// Returns the main container widget
    #[must_use]
    pub const fn widget(&self) -> &GtkBox {
        &self.container
    }

    /// Returns the drawing area widget
    #[must_use]
    pub const fn drawing_area(&self) -> &DrawingArea {
        &self.drawing_area
    }

    /// Applies the connection's `hide_floating_toolbar` choice (issue #260).
    ///
    /// A setter rather than a constructor argument because the widget is built
    /// before its config exists: `session::vnc` calls
    /// [`EmbeddedVncWidget::new`] in its own constructor and only sees a
    /// `VncConfig` when a connection is attempted. Call this before `connect`,
    /// so no reveal path has run yet.
    ///
    /// Scoped to this viewer's own toolbar and reveal handle. The split view's
    /// panel corner buttons are not affected: they are the only discoverable way
    /// to close or detach a pane.
    pub fn set_toolbar_enabled(&self, enabled: bool) {
        self.toolbar_auto_hide.set_enabled(enabled);
    }

    /// Returns the current connection state
    #[must_use]
    pub fn state(&self) -> VncConnectionState {
        *self.state.borrow()
    }

    /// Returns whether the widget is using embedded mode
    #[must_use]
    pub fn is_embedded(&self) -> bool {
        *self.is_embedded.borrow()
    }

    /// Returns the current width
    #[must_use]
    pub fn width(&self) -> u32 {
        *self.width.borrow()
    }

    /// Returns the current height
    #[must_use]
    pub fn height(&self) -> u32 {
        *self.height.borrow()
    }

    /// Connects a callback for state changes
    pub fn connect_state_changed<F>(&self, callback: F)
    where
        F: Fn(VncConnectionState) + 'static,
    {
        let reconnect_banner = self.reconnect_banner.clone();
        let copy_button = self.copy_button.clone();
        let paste_button = self.paste_button.clone();
        let view_only_button = self.view_only_button.clone();
        let toolbar_auto_hide = self.toolbar_auto_hide.clone();
        let session_toolbar = self.session_toolbar.clone();
        let drawing_area = self.drawing_area.clone();

        *self.on_state_changed.borrow_mut() = Some(Box::new(move |state| {
            // Update button visibility based on state
            let show_reconnect = matches!(
                state,
                VncConnectionState::Disconnected | VncConnectionState::Error
            );
            let connected = matches!(state, VncConnectionState::Connected);

            // Show/hide reconnect banner at bottom
            reconnect_banner.set_visible(show_reconnect);

            // When disconnected, hide toolbar buttons
            copy_button.set_visible(!show_reconnect);
            paste_button.set_visible(!show_reconnect);
            view_only_button.set_visible(!show_reconnect);
            session_toolbar.set_connected(connected);

            // Hide toolbar overlay when disconnected; show briefly when connected.
            if show_reconnect {
                toolbar_auto_hide.hide();
                // Restore the local arrow pointer whenever the reconnect banner
                // is shown. The remote session may have left the cursor hidden
                // (an empty `CursorUpdate` bitmap sets it to "none") and nothing
                // else resets it once the session ends, so the banner would
                // otherwise be presented with an invisible pointer — the same
                // defect fixed for embedded RDP in issue #383. Centralised here
                // so every banner-showing transition (Disconnected, EOF-as-
                // disconnect, generic error, external-viewer fallback failure)
                // is covered by one invariant: banner visible ⇒ arrow visible.
                drawing_area.set_cursor_from_name(Some("default"));
            } else {
                toolbar_auto_hide.show_briefly();
            }
            // Call the user's callback
            callback(state);
        }));
    }

    /// Connects a callback for errors
    pub fn connect_error<F>(&self, callback: F)
    where
        F: Fn(&str) + 'static,
    {
        *self.on_error.borrow_mut() = Some(Box::new(callback));
    }

    /// Sets the connection state and notifies listeners
    fn set_state(&self, new_state: VncConnectionState) {
        *self.state.borrow_mut() = new_state;
        self.drawing_area.queue_draw();

        if let Some(ref callback) = *self.on_state_changed.borrow() {
            callback(new_state);
        }
    }

    /// Reports an error and notifies listeners
    fn report_error(&self, message: &str) {
        self.set_state(VncConnectionState::Error);

        if let Some(ref callback) = *self.on_error.borrow() {
            callback(message);
        }
    }
}

impl Default for EmbeddedVncWidget {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for EmbeddedVncWidget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EmbeddedVncWidget")
            .field("state", &self.state.borrow())
            .field("is_embedded", &self.is_embedded.borrow())
            .field("width", &self.width.borrow())
            .field("height", &self.height.borrow())
            .finish_non_exhaustive()
    }
}

// ============================================================================
// VNC Client Integration
// ============================================================================

impl EmbeddedVncWidget {
    /// Detects if a native VNC client library is available for embedded mode
    ///
    /// Returns true if the `vnc-embedded` feature is enabled in rustconn-core,
    /// which provides a pure Rust VNC client implementation.
    #[must_use]
    pub fn detect_native_vnc() -> bool {
        // Check if the vnc-embedded feature is available in rustconn-core
        is_embedded_vnc_available()
    }

    /// Detects available VNC viewer binaries for external mode.
    ///
    /// Delegates to [`rustconn_core::protocol::detect_vnc_viewer_name`] so the
    /// candidate list — and the macOS `.app`-bundle fallback — live in one place
    /// rather than being duplicated here.
    #[must_use]
    pub fn detect_vnc_viewer() -> Option<String> {
        rustconn_core::protocol::detect_vnc_viewer_name()
    }

    /// Connects to a VNC server
    ///
    /// This method attempts to use native VNC embedding first.
    /// If native embedding is not available, it falls back to an external VNC viewer.
    ///
    /// # Arguments
    ///
    /// * `config` - The VNC connection configuration
    ///
    /// # Errors
    ///
    /// Returns error if connection fails or no VNC client is available
    pub fn connect(&self, config: &VncConfig) -> Result<(), EmbeddedVncError> {
        // Store configuration
        *self.config.borrow_mut() = Some(config.clone());

        // The card stands in for the status text until the first frame, a
        // failure, or the hand-off to an external viewer.
        self.connecting.arm(&config.host);

        // Bring the toolbar toggle in step with the config's mode. `set_active`
        // emits "toggled" only on change, and the handler writes the same value
        // back into the config just stored, so the two stay consistent.
        self.view_only_button.set_active(config.view_only);

        // Update state
        self.set_state(VncConnectionState::Connecting);

        // Try embedded mode first (native VNC library)
        if Self::detect_native_vnc() {
            match self.connect_embedded(config) {
                Ok(()) => return Ok(()),
                Err(e) => {
                    // Log the error and fall back to external mode
                    tracing::warn!(%e, "Embedded VNC failed, falling back to external");
                }
            }
        }

        // Fall back to external mode (vncviewer)
        let result = self.connect_external(config);
        if result.is_err() {
            self.connecting.dismiss();
        }
        result
    }

    /// Connects using embedded mode (native VNC library)
    #[cfg(feature = "vnc-embedded")]
    fn connect_embedded(&self, config: &VncConfig) -> Result<(), EmbeddedVncError> {
        tracing::debug!(
            "[EmbeddedVNC] Attempting embedded connection to {}:{}",
            config.host,
            config.port
        );

        // A new connection starts without a size request on record.
        self.last_requested_size.set((0, 0));
        // A reconnect leaves the previous connection's event future behind.
        close_wake_channel(&self.wake_tx);

        // Create VNC client configuration
        let vnc_config = VncClientConfig::new(&config.host)
            .with_port(config.port)
            .with_shared(true)
            .with_view_only(config.view_only);

        let mut vnc_config = if let Some(ref password) = config.password {
            use secrecy::ExposeSecret;
            vnc_config.with_password(password.expose_secret())
        } else {
            vnc_config
        };

        // Enable MPTCP if the user toggled it — the client will attempt to
        // create an MPTCP socket and fall back to regular TCP transparently.
        vnc_config.mptcp = config.mptcp;
        vnc_config.transport = config.transport;

        // Honor the user's preferred encoding — the one performance knob the
        // embedded client can negotiate — by moving it to the front of the
        // offered list. Quality/compression are Tight/zlib sub-encoding
        // parameters the minimal embedded client does not implement; they apply
        // only to the external viewer, so note when they are set but unused.
        if let Some(name) = config.encoding.as_deref() {
            vnc_config.prefer_encoding(name);
        }
        if config.quality.is_some() || config.compression.is_some() {
            tracing::debug!(
                "[EmbeddedVNC] quality/compression apply only to the external viewer; ignored in embedded mode"
            );
        }

        // Create the VNC client and connect (spawns background thread)
        let mut client = VncClient::new(vnc_config);
        let (wake_tx, wake_rx) = async_channel::bounded::<()>(1);
        let waker_tx = wake_tx.clone();
        *self.wake_tx.borrow_mut() = Some(wake_tx.clone());
        client.set_event_waker(Arc::new(move || {
            let _ = waker_tx.try_send(());
        }));
        match client.connect() {
            Ok(()) => {
                tracing::debug!("[EmbeddedVNC] VNC client started successfully");
            }
            Err(e) => {
                tracing::error!("[EmbeddedVNC] VNC connection failed: {}", e);
                return Err(EmbeddedVncError::Connection(e.to_string()));
            }
        }

        // Store the command sender for input handling
        if let Some(sender) = client.command_sender() {
            *self.command_sender.borrow_mut() = Some(sender);
        }
        // A tab that connects in the background starts paused; its map
        // handler resumes it.
        let visibility = client.visibility();
        if !self.drawing_area.is_mapped() {
            visibility.set(false);
        }
        *self.visibility.borrow_mut() = Some(visibility);

        // Store the client
        let client = Arc::new(StdMutex::new(client));
        *self.vnc_client.borrow_mut() = Some(client.clone());
        *self.is_embedded.borrow_mut() = true;

        // Hide local cursor if configured (avoids double cursor with remote)
        if !config.show_local_cursor {
            self.drawing_area.set_cursor_from_name(Some("none"));
        }

        // Clone references for the event polling timer
        let cairo_buffer = self.cairo_buffer.clone();
        let state = self.state.clone();
        let drawing_area = self.drawing_area.clone();
        let toolbar_auto_hide = self.toolbar_auto_hide.clone();
        let status_label = self.status_label.clone();
        let on_state_changed = self.on_state_changed.clone();
        let on_error = self.on_error.clone();
        let on_frame_update = self.on_frame_update.clone();
        let on_frame_arrived = self.on_frame_arrived.clone();
        let vnc_width_ref = self.vnc_width.clone();
        let vnc_height_ref = self.vnc_height.clone();
        let is_embedded = self.is_embedded.clone();
        let command_sender_ref = self.command_sender.clone();
        let remote_clipboard_text = self.remote_clipboard_text.clone();
        let copy_button = self.copy_button.clone();
        let last_requested_size = self.last_requested_size.clone();
        // Whether MPTCP was requested for this connection (for status display)
        let mptcp_enabled = config.mptcp;
        // Capture config and process for auto-fallback to external viewer
        let fallback_config = self.config.clone();
        let fallback_process = self.process.clone();
        let fallback_password_file = self.password_file.clone();

        // The client thread wakes this loop after every queued event; bounded(1)
        // coalesces a burst into one drain.
        let rearm_tx = wake_tx.clone();
        let drain = move || -> glib::ControlFlow {
            // Check if we're still in embedded mode
            if !*is_embedded.borrow() {
                return glib::ControlFlow::Break;
            }
            // Try to get events from the VNC client
            let client_guard = match client.try_lock() {
                Ok(guard) => guard,
                Err(std::sync::TryLockError::WouldBlock) => {
                    // Whoever holds the lock may not wake us again: retry soon.
                    let retry_tx = rearm_tx.clone();
                    glib::timeout_add_local_once(std::time::Duration::from_millis(16), move || {
                        let _ = retry_tx.try_send(());
                    });
                    return glib::ControlFlow::Continue;
                }
                Err(std::sync::TryLockError::Poisoned(_)) => {
                    tracing::error!("[EmbeddedVNC] Client mutex poisoned");
                    return glib::ControlFlow::Break;
                }
            };

            // Poll all available events
            while let Some(event) = client_guard.try_recv_event() {
                match event {
                    VncClientEvent::Connected => {
                        tracing::debug!("[EmbeddedVNC] Connected!");
                        *state.borrow_mut() = VncConnectionState::Connected;
                        toolbar_auto_hide.show_briefly();
                        // Show MPTCP indicator in status label when enabled
                        if mptcp_enabled {
                            status_label.set_text("MPTCP");
                            status_label.set_visible(true);
                        }
                        if let Some(ref callback) = *on_state_changed.borrow() {
                            callback(VncConnectionState::Connected);
                        }
                        // The desktop follows the viewer from the start. The size
                        // in `VncConfig` is a placeholder the session layer never
                        // fills in, so the request comes from the drawing area,
                        // which GTK has allocated by the time the server answers.
                        // A tab connecting in the background has no allocation
                        // yet; its first resize requests the size instead.
                        if let Some((width, height)) = fallback_config
                            .borrow()
                            .as_ref()
                            .and_then(|config| wanted_desktop_size(&drawing_area, config, true))
                            && let Some(ref sender) = *command_sender_ref.borrow()
                        {
                            tracing::debug!(
                                "[VNC] Requesting initial desktop size {}x{}",
                                width,
                                height
                            );
                            try_send_desktop_size(sender, &last_requested_size, width, height);
                        }
                        drawing_area.queue_draw();
                    }
                    VncClientEvent::Disconnected => {
                        tracing::debug!("[EmbeddedVNC] Disconnected");
                        *state.borrow_mut() = VncConnectionState::Disconnected;
                        toolbar_auto_hide.hide();
                        if let Some(ref callback) = *on_state_changed.borrow() {
                            callback(VncConnectionState::Disconnected);
                        }
                        drawing_area.queue_draw();
                        return glib::ControlFlow::Break;
                    }
                    VncClientEvent::ResolutionChanged { width, height } => {
                        // A server answers every full (non-incremental) update
                        // request with its desktop layout again, so a layout of
                        // the current size is not a resize. Refreshing on it
                        // would request the whole screen, get the layout back
                        // and loop, about 60 full frames a second.
                        let resized =
                            *vnc_width_ref.borrow() != width || *vnc_height_ref.borrow() != height;
                        if resized {
                            tracing::debug!(
                                "[EmbeddedVNC] Resolution changed: {}x{}",
                                width,
                                height
                            );
                            // After a resize the server repaints only what
                            // changes, so the framebuffer reaches the viewer
                            // blank until something moves — the fit-to-window
                            // request is the common case. Ask for the whole
                            // screen once, the way TigerVNC does after resizing.
                            if let Some(ref sender) = *command_sender_ref.borrow() {
                                let _ = sender.try_send(VncClientCommand::RefreshScreen);
                            }
                        }
                        *vnc_width_ref.borrow_mut() = width;
                        *vnc_height_ref.borrow_mut() = height;
                        // The last frame stays, scaled, until the server has
                        // painted the whole new desktop, which it sends in pieces.
                        cairo_buffer
                            .borrow_mut()
                            .resize_keeping_content(width, height);
                        drawing_area.queue_draw();
                    }
                    VncClientEvent::FrameUpdate { rect, data } => {
                        if let Some(ref callback) = *on_frame_arrived.borrow() {
                            callback();
                        }
                        let stride = u32::from(rect.width) * 4;
                        cairo_buffer.borrow_mut().update_region(
                            u32::from(rect.x),
                            u32::from(rect.y),
                            u32::from(rect.width),
                            u32::from(rect.height),
                            &data,
                            stride,
                        );
                        if let Some(ref callback) = *on_frame_update.borrow() {
                            callback(
                                u32::from(rect.x),
                                u32::from(rect.y),
                                u32::from(rect.width),
                                u32::from(rect.height),
                            );
                        }
                        drawing_area.queue_draw();
                    }
                    VncClientEvent::CopyRect { dst, src } => {
                        if let Some(ref callback) = *on_frame_arrived.borrow() {
                            callback();
                        }
                        cairo_buffer.borrow_mut().copy_rect(
                            u32::from(src.x),
                            u32::from(src.y),
                            u32::from(dst.x),
                            u32::from(dst.y),
                            u32::from(src.width),
                            u32::from(src.height),
                        );
                        drawing_area.queue_draw();
                    }
                    VncClientEvent::Error(msg) => {
                        // Handle "unexpected end of file" as a disconnect rather than a hard error
                        // This often happens when the server closes the connection cleanly but abruptly.
                        // "isn't started. Or it is already closed" is the VNC client
                        // reporting a command sent after its connection ended, as on
                        // shutdown: a teardown, not a failure, so it must not mark the
                        // sidebar row failed, and is not logged as an error either.
                        let is_disconnect = msg.contains("unexpected end of file")
                            || msg.contains("already closed");
                        if is_disconnect {
                            tracing::debug!("[EmbeddedVNC] {msg}: treating it as a disconnect");
                        } else {
                            tracing::error!("[EmbeddedVNC] Error: {}", msg);
                        }
                        if is_disconnect {
                            *state.borrow_mut() = VncConnectionState::Disconnected;
                            toolbar_auto_hide.hide();
                            if let Some(ref callback) = *on_state_changed.borrow() {
                                callback(VncConnectionState::Disconnected);
                            }
                        } else if msg.contains("Unsupported security type")
                            || msg.contains("Unknown VNC security type")
                            || msg.contains("unknown security type")
                        {
                            // Unsupported security type (e.g. RSA-AES type 129)
                            // Auto-fallback to external VNC viewer which may support it
                            tracing::warn!(
                                "[EmbeddedVNC] {msg} — attempting fallback to external viewer"
                            );
                            *is_embedded.borrow_mut() = false;

                            let no_support_msg = i18n(
                                "VNC encryption not supported. Install TigerVNC and enable 'Accept Certificate'.",
                            );

                            // Try to launch external viewer with stored config
                            let fallback_ok = fallback_config
                                .borrow()
                                .as_ref()
                                .and_then(|cfg| {
                                    let viewer = rustconn_core::protocol::resolve_vnc_viewer(
                                        cfg.vnc_viewer_override.as_deref(),
                                    )?;
                                    let server = rustconn_core::protocol::vnc_display_address(
                                        &cfg.host, cfg.port,
                                    );
                                    let password_file =
                                        rustconn_core::protocol::VncPasswordFile::for_viewer(
                                            &viewer,
                                            cfg.password.as_ref(),
                                        );
                                    Some((viewer, server, cfg.accept_certificate, password_file))
                                })
                                .and_then(|(viewer, server, accept_cert, password_file)| {
                                    // Assemble the argument vector first so it
                                    // can be logged: this fallback is entered
                                    // only after an unsupported-encryption
                                    // error, and it forces VeNCrypt security
                                    // types the embedded client could not do —
                                    // exactly the kind of viewer-specific flag
                                    // an older viewer may reject, so it must be
                                    // visible in the log (issue #339). The
                                    // password is never on argv, only the
                                    // path of its `vncpasswd` file.
                                    let mut args: Vec<String> = Vec::new();
                                    if accept_cert
                                        && (viewer == "vncviewer" || viewer == "xvnc4viewer")
                                    {
                                        args.push("-SecurityTypes".to_string());
                                        args.push(
                                            "VeNCrypt,TLSVnc,X509Vnc,VncAuth,None".to_string(),
                                        );
                                    }
                                    args.extend(
                                        rustconn_core::protocol::VncProtocol::password_file_args(
                                            &viewer,
                                            password_file
                                                .as_ref()
                                                .map(rustconn_core::protocol::VncPasswordFile::path),
                                        ),
                                    );
                                    args.push(server.clone());
                                    tracing::debug!(
                                        protocol = "vnc",
                                        viewer = %viewer,
                                        server = %server,
                                        args = ?args,
                                        "[EmbeddedVNC] Launching external viewer (encryption fallback)"
                                    );
                                    let mut cmd = Command::new(&viewer);
                                    cmd.args(&args);
                                    match cmd.spawn() {
                                        Ok(child) => {
                                            tracing::info!(
                                                viewer = %viewer,
                                                "[EmbeddedVNC] Fallback to external viewer"
                                            );
                                            *fallback_process.borrow_mut() = Some(child);
                                            *fallback_password_file.borrow_mut() = password_file;
                                            Some(())
                                        }
                                        Err(e) => {
                                            tracing::error!(
                                                %e,
                                                "[EmbeddedVNC] External viewer fallback failed"
                                            );
                                            None
                                        }
                                    }
                                });

                            if fallback_ok.is_some() {
                                *state.borrow_mut() = VncConnectionState::Connected;
                                if let Some(ref cb) = *on_state_changed.borrow() {
                                    cb(VncConnectionState::Connected);
                                }
                                if let Some(ref cb) = *on_error.borrow() {
                                    cb(&i18n("Using external viewer (unsupported encryption)"));
                                }
                            } else {
                                *state.borrow_mut() = VncConnectionState::Error;
                                toolbar_auto_hide.hide();
                                if let Some(ref cb) = *on_error.borrow() {
                                    cb(&no_support_msg);
                                }
                            }
                        } else {
                            *state.borrow_mut() = VncConnectionState::Error;
                            toolbar_auto_hide.hide();
                            if let Some(ref callback) = *on_error.borrow() {
                                callback(&msg);
                            }
                        }

                        drawing_area.queue_draw();
                        return glib::ControlFlow::Break;
                    }
                    VncClientEvent::Bell => {
                        // Could play a sound or show notification
                    }
                    VncClientEvent::ClipboardText(text) => {
                        // Mirror the remote clipboard into the local system
                        // clipboard. RFB `ServerCutText` is push-only — the
                        // client cannot pull the remote clipboard on demand — so
                        // auto-syncing here is what actually makes a remote copy
                        // available to paste locally.
                        if !text.is_empty() {
                            drawing_area.display().clipboard().set_text(&text);
                            // Retain it so the Copy button can re-apply it later,
                            // and enable that button now that there is something
                            // for it to apply.
                            *remote_clipboard_text.borrow_mut() = Some(text);
                            copy_button.set_sensitive(true);
                            copy_button
                                .set_tooltip_text(Some(&i18n("Copy remote clipboard to local")));
                        }
                    }
                    VncClientEvent::CursorUpdate { rect, data } => {
                        use gtk4::gdk;

                        let w = usize::from(rect.width);
                        let h = usize::from(rect.height);
                        let expected = w * h * 4;
                        if data.len() < expected {
                            tracing::warn!(
                                expected,
                                actual = data.len(),
                                "VNC cursor bitmap too small, skipping"
                            );
                        } else if w == 0 || h == 0 {
                            // Empty cursor — hide pointer
                            drawing_area.set_cursor_from_name(Some("none"));
                        } else {
                            // ponytail: vnc-rs delivers BGRA matching the negotiated
                            // pixel format (32bpp little-endian). If vnc-rs ever changes
                            // its output to RGBA, the R↔B channels here will swap —
                            // verify after vnc-rs upgrades.
                            // GDK expects B8G8R8A8 premultiplied, so premultiply
                            // in-place.
                            let mut out = data;
                            out.truncate(expected);
                            for pixel in out.as_chunks_mut::<4>().0 {
                                let a = u16::from(pixel[3]);
                                if a == 0 {
                                    pixel[0] = 0;
                                    pixel[1] = 0;
                                    pixel[2] = 0;
                                } else if a < 255 {
                                    pixel[0] = (u16::from(pixel[0]) * a / 255) as u8;
                                    pixel[1] = (u16::from(pixel[1]) * a / 255) as u8;
                                    pixel[2] = (u16::from(pixel[2]) * a / 255) as u8;
                                }
                            }

                            let bytes = glib::Bytes::from(&out);
                            let texture = gdk::MemoryTexture::new(
                                w as i32,
                                h as i32,
                                gdk::MemoryFormat::B8g8r8a8Premultiplied,
                                &bytes,
                                w * 4,
                            );
                            let cursor = gdk::Cursor::from_texture(
                                &texture,
                                i32::from(rect.x),
                                i32::from(rect.y),
                                None,
                            );
                            drawing_area.set_cursor(Some(&cursor));
                        }
                    }
                    VncClientEvent::AuthRequired => {
                        // Authentication is handled during connection
                    }
                }
            }

            glib::ControlFlow::Continue
        };
        glib::spawn_future_local(async move {
            while wake_rx.recv().await.is_ok() {
                if drain().is_break() {
                    break;
                }
            }
        });

        // Set initial state
        self.set_state(VncConnectionState::Connecting);

        Ok(())
    }

    /// Connects using embedded mode (fallback when vnc-embedded feature is disabled)
    #[cfg(not(feature = "vnc-embedded"))]
    fn connect_embedded(&self, _config: &VncConfig) -> Result<(), EmbeddedVncError> {
        Err(EmbeddedVncError::NativeVncNotAvailable)
    }

    /// Connects using external mode (vncviewer)
    fn connect_external(&self, config: &VncConfig) -> Result<(), EmbeddedVncError> {
        let binary =
            rustconn_core::protocol::resolve_vnc_viewer(config.vnc_viewer_override.as_deref())
                .ok_or_else(|| {
                    EmbeddedVncError::VncClientInit(
                        "No VNC viewer found. Install vncviewer, gvncviewer, or remmina."
                            .to_string(),
                    )
                })?;

        let server = rustconn_core::protocol::vnc_display_address(&config.host, config.port);

        // Assemble the argument vector first so it can be logged. This used to
        // push straight onto `cmd`, which left no `args` vector to record; a
        // viewer that rejects an option (a stale `extra_args` entry, or a flag
        // an older viewer does not know, e.g. `-SecurityTypes`) would then die
        // with nothing in the log to explain it — the same undiagnosable
        // failure fixed for external RDP in issue #339. The password is never
        // placed on the command line, only the path of its `vncpasswd` file.
        let password_file =
            rustconn_core::protocol::VncPasswordFile::for_viewer(&binary, config.password.as_ref());
        let mut args: Vec<String> = Vec::new();
        match binary.as_str() {
            // Same viewer set as `VncProtocol::build_external_viewer_command`
            // and `viewer_reads_password_file`: a `tigervnc` binary outside
            // this arm would get a password file but no `-passwd`.
            "vncviewer" | "tigervnc" | "xvnc4viewer" => {
                // TigerVNC/TightVNC/RealVNC style arguments.
                if let Some(ref encoding) = config.encoding {
                    args.push("-PreferredEncoding".to_string());
                    args.push(encoding.clone());
                }
                if let Some(quality) = config.quality {
                    args.push("-QualityLevel".to_string());
                    args.push(quality.to_string());
                }
                if let Some(compression) = config.compression {
                    args.push("-CompressLevel".to_string());
                    args.push(compression.to_string());
                }
                if config.view_only {
                    args.push("-ViewOnly".to_string());
                }
                // Accept untrusted TLS certificates (VeNCrypt).
                if config.accept_certificate {
                    args.push("-SecurityTypes".to_string());
                    args.push("VeNCrypt,TLSVnc,X509Vnc,VncAuth,None".to_string());
                }
                args.extend(rustconn_core::protocol::VncProtocol::password_file_args(
                    &binary,
                    password_file
                        .as_ref()
                        .map(rustconn_core::protocol::VncPasswordFile::path),
                ));
                args.push(server);
            }
            "gvncviewer" => {
                // GTK-VNC viewer arguments.
                args.push(server);
            }
            "remmina" => {
                // Remmina uses a different connection format.
                args.push("-c".to_string());
                args.push(format!("vnc://{}", server.replace(':', "/")));
            }
            "krdc" => {
                // KDE Remote Desktop Client.
                args.push(format!("vnc://{}", config.host));
            }
            _ => {
                // Generic fallback.
                args.push(server);
            }
        }
        for arg in &config.extra_args {
            args.push(arg.clone());
        }

        tracing::debug!(
            protocol = "vnc",
            binary = %binary,
            host = %config.host,
            port = config.port,
            args = ?args,
            "[EmbeddedVNC] Launching external viewer"
        );

        let mut cmd = Command::new(&binary);
        cmd.args(&args);

        // Spawn the process
        match cmd.spawn() {
            Ok(child) => {
                *self.process.borrow_mut() = Some(child);
                *self.password_file.borrow_mut() = password_file;
                *self.is_embedded.borrow_mut() = false;
                self.set_state(VncConnectionState::Connected);
                Ok(())
            }
            Err(e) => {
                let msg = format!("Failed to start VNC viewer: {e}");
                self.report_error(&msg);
                Err(EmbeddedVncError::Connection(msg))
            }
        }
    }

    /// Disconnects from the VNC server
    #[cfg(feature = "vnc-embedded")]
    pub fn disconnect(&self) {
        // Clear command sender first to stop input forwarding
        *self.command_sender.borrow_mut() = None;
        *self.visibility.borrow_mut() = None;
        close_wake_channel(&self.wake_tx);

        // Disconnect native VNC client if running
        if let Some(client) = self.vnc_client.borrow_mut().take()
            && let Ok(mut client_guard) = client.lock()
        {
            client_guard.disconnect();
        }

        // Kill external process if running
        if let Some(mut child) = self.process.borrow_mut().take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        // The viewer is gone, so its password file goes too.
        self.password_file.borrow_mut().take();

        // Hide toolbar
        self.toolbar_auto_hide.hide();

        // Reset state (but keep config for potential reconnect)
        *self.is_embedded.borrow_mut() = false;
        self.set_state(VncConnectionState::Disconnected);
    }

    /// Disconnects from the VNC server (fallback when vnc-embedded is disabled)
    #[cfg(not(feature = "vnc-embedded"))]
    pub fn disconnect(&self) {
        // Kill external process if running
        if let Some(mut child) = self.process.borrow_mut().take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        // The viewer is gone, so its password file goes too.
        self.password_file.borrow_mut().take();

        // Hide toolbar
        self.toolbar_auto_hide.hide();

        // Reset state (but keep config for potential reconnect)
        *self.is_embedded.borrow_mut() = false;
        self.set_state(VncConnectionState::Disconnected);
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
    pub fn reconnect(&self) -> Result<(), EmbeddedVncError> {
        let config = self.config.borrow().clone();
        if let Some(config) = config {
            self.connect(&config)
        } else {
            Err(EmbeddedVncError::Connection(
                "No previous configuration to reconnect".to_string(),
            ))
        }
    }

    /// Sends a keyboard event to the VNC server
    ///
    /// # Arguments
    ///
    /// * `keysym` - X11 keysym value
    /// * `pressed` - Whether the key is pressed or released
    pub fn send_key(&self, keysym: u32, pressed: bool) {
        if !*self.is_embedded.borrow() {
            return;
        }

        if *self.state.borrow() != VncConnectionState::Connected {
            return;
        }

        if self.config.borrow().as_ref().is_some_and(|c| c.view_only) {
            return;
        }

        // In a real implementation, this would:
        // 1. Send KeyEvent message to VNC server
        // rfb_send_key_event(keysym, pressed)

        let _keysym = keysym;
        let _pressed = pressed;
    }

    /// Sends Ctrl+Alt+Del key sequence to the VNC server
    ///
    /// This is useful for Windows login screens that require this key combination.
    #[cfg(feature = "vnc-embedded")]
    pub fn send_ctrl_alt_del(&self) {
        if !*self.is_embedded.borrow() {
            return;
        }

        if *self.state.borrow() != VncConnectionState::Connected {
            return;
        }

        if self.config.borrow().as_ref().is_some_and(|c| c.view_only) {
            return;
        }

        if let Some(ref sender) = *self.command_sender.borrow() {
            // Use try_send to avoid blocking GTK main thread
            let _ = sender.try_send(VncClientCommand::SendCtrlAltDel);
        }
    }

    /// Sends Ctrl+Alt+Del key sequence (no-op when vnc-embedded is disabled)
    #[cfg(not(feature = "vnc-embedded"))]
    pub fn send_ctrl_alt_del(&self) {
        // No-op when vnc-embedded feature is disabled
    }

    /// Sends a mouse/pointer event to the VNC server
    ///
    /// # Arguments
    ///
    /// * `x` - X coordinate
    /// * `y` - Y coordinate
    /// * `button_mask` - Button mask (bit 0 = left, bit 1 = middle, bit 2 = right)
    pub fn send_pointer(&self, x: u16, y: u16, button_mask: u8) {
        if !*self.is_embedded.borrow() {
            return;
        }

        if *self.state.borrow() != VncConnectionState::Connected {
            return;
        }

        if self.config.borrow().as_ref().is_some_and(|c| c.view_only) {
            return;
        }

        // In a real implementation, this would:
        // 1. Send PointerEvent message to VNC server
        // rfb_send_pointer_event(x, y, button_mask)

        let _x = x;
        let _y = y;
        let _button_mask = button_mask;
    }

    /// Sends a clipboard/cut text to the VNC server
    ///
    /// # Arguments
    ///
    /// * `text` - Text to send to the server clipboard
    pub fn send_clipboard(&self, text: &str) {
        if !*self.is_embedded.borrow() {
            return;
        }

        if *self.state.borrow() != VncConnectionState::Connected {
            return;
        }

        if !self
            .config
            .borrow()
            .as_ref()
            .is_some_and(|c| c.clipboard_enabled)
        {
            return;
        }

        // In a real implementation, this would:
        // 1. Send ClientCutText message to VNC server
        // rfb_send_client_cut_text(text)

        let _text = text;
    }

    /// Requests a full frame buffer update from the server
    pub fn request_full_update(&self) {
        if !*self.is_embedded.borrow() {
            return;
        }

        if *self.state.borrow() == VncConnectionState::Connected {
            // In a real implementation, this would:
            // 1. Send FramebufferUpdateRequest for the entire screen
            // rfb_send_framebuffer_update_request(0, 0, width, height, false)
        }
    }

    /// Returns whether the VNC session is connected
    #[must_use]
    pub fn is_connected(&self) -> bool {
        *self.state.borrow() == VncConnectionState::Connected
    }

    /// Returns the current configuration
    #[must_use]
    pub fn config(&self) -> Option<VncConfig> {
        self.config.borrow().clone()
    }
}

impl Drop for EmbeddedVncWidget {
    fn drop(&mut self) {
        self.disconnect();
    }
}

impl crate::embedded_trait::EmbeddedWidget for EmbeddedVncWidget {
    fn widget(&self) -> &gtk4::Box {
        &self.container
    }

    fn state(&self) -> crate::embedded_trait::EmbeddedConnectionState {
        match *self.state.borrow() {
            VncConnectionState::Disconnected => {
                crate::embedded_trait::EmbeddedConnectionState::Disconnected
            }
            VncConnectionState::Connecting => {
                crate::embedded_trait::EmbeddedConnectionState::Connecting
            }
            VncConnectionState::Connected => {
                crate::embedded_trait::EmbeddedConnectionState::Connected
            }
            VncConnectionState::Error => crate::embedded_trait::EmbeddedConnectionState::Error,
        }
    }

    fn is_embedded(&self) -> bool {
        *self.is_embedded.borrow()
    }

    fn disconnect(&self) -> Result<(), crate::embedded_trait::EmbeddedError> {
        Self::disconnect(self);
        Ok(())
    }

    fn reconnect(&self) -> Result<(), crate::embedded_trait::EmbeddedError> {
        Self::reconnect(self)
            .map_err(|e| crate::embedded_trait::EmbeddedError::ConnectionFailed(e.to_string()))
    }

    fn send_ctrl_alt_del(&self) {
        Self::send_ctrl_alt_del(self);
    }

    fn protocol_name(&self) -> &'static str {
        "VNC"
    }
}

/// Closes and forgets the wake channel of the previous connection, if any.
#[cfg(feature = "vnc-embedded")]
fn close_wake_channel(slot: &RefCell<Option<async_channel::Sender<()>>>) {
    if let Some(tx) = slot.borrow_mut().take() {
        tx.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "vnc-embedded")]
    #[test]
    fn closing_the_wake_channel_ends_the_event_future() {
        let (tx, rx) = async_channel::bounded::<()>(1);
        // Other senders (the client's waker, the retry handle) stay alive.
        let _other = tx.clone();
        let slot = RefCell::new(Some(tx));
        let ended = Rc::new(std::cell::Cell::new(false));
        let flag = ended.clone();
        let ctx = glib::MainContext::new();
        ctx.block_on(async {
            let handle = ctx.spawn_local(async move {
                while rx.recv().await.is_ok() {}
                flag.set(true);
            });
            close_wake_channel(&slot);
            handle.await.unwrap();
        });
        assert!(
            ended.get(),
            "the future must end once the channel is closed"
        );
        assert!(slot.borrow().is_none());
        close_wake_channel(&slot); // closing twice is harmless
    }

    #[cfg(feature = "vnc-embedded")]
    #[test]
    fn full_command_queue_clears_last_requested() {
        let (tx, _rx) = tokio::sync::mpsc::channel(1);
        let last = std::cell::Cell::new((0, 0));
        try_send_desktop_size(&tx, &last, 800, 600);
        assert_eq!(last.get(), (800, 600));
        // The queue (capacity 1) is full now: the next request is lost.
        try_send_desktop_size(&tx, &last, 1024, 768);
        assert_eq!(last.get(), (0, 0));
    }

    #[test]
    fn test_vnc_config_builder() {
        let config = VncConfig::new("server.example.com")
            .with_port(5901)
            .with_password("secret")
            .with_resolution(1920, 1080)
            .with_encoding("tight")
            .with_quality(8)
            .with_compression(6)
            .with_clipboard(true)
            .with_view_only(false);

        assert_eq!(config.host, "server.example.com");
        assert_eq!(config.port, 5901);
        {
            use secrecy::ExposeSecret;
            assert_eq!(
                config
                    .password
                    .as_ref()
                    .map(|p| p.expose_secret().to_string()),
                Some("secret".to_string())
            );
        }
        assert_eq!(config.width, 1920);
        assert_eq!(config.height, 1080);
        assert_eq!(config.encoding, Some("tight".to_string()));
        assert_eq!(config.quality, Some(8));
        assert_eq!(config.compression, Some(6));
        assert!(config.clipboard_enabled);
        assert!(!config.view_only);
    }

    #[test]
    fn test_vnc_config_display_number() {
        let config = VncConfig::new("host").with_port(5900);
        assert_eq!(config.display_number(), 0);

        let config = VncConfig::new("host").with_port(5901);
        assert_eq!(config.display_number(), 1);

        let config = VncConfig::new("host").with_port(5910);
        assert_eq!(config.display_number(), 10);

        // Raw port (outside 5900-5999 range)
        let config = VncConfig::new("host").with_port(6000);
        assert_eq!(config.display_number(), -1);

        let config = VncConfig::new("host").with_port(5800);
        assert_eq!(config.display_number(), -1);
    }

    #[test]
    fn test_vnc_config_quality_clamping() {
        let config = VncConfig::new("host").with_quality(15);
        assert_eq!(config.quality, Some(9)); // Clamped to max 9

        let config = VncConfig::new("host").with_compression(20);
        assert_eq!(config.compression, Some(9)); // Clamped to max 9
    }

    #[test]
    fn test_vnc_connection_state_display() {
        assert_eq!(VncConnectionState::Disconnected.to_string(), "Disconnected");
        assert_eq!(VncConnectionState::Connecting.to_string(), "Connecting");
        assert_eq!(VncConnectionState::Connected.to_string(), "Connected");
        assert_eq!(VncConnectionState::Error.to_string(), "Error");
    }

    #[test]
    fn test_embedded_vnc_error_display() {
        let err = EmbeddedVncError::NativeVncNotAvailable;
        assert!(err.to_string().contains("Native VNC client not available"));

        let err = EmbeddedVncError::Connection("timeout".to_string());
        assert!(err.to_string().contains("timeout"));

        let err = EmbeddedVncError::AuthenticationFailed("wrong password".to_string());
        assert!(err.to_string().contains("wrong password"));
    }

    #[test]
    fn test_vnc_config_default() {
        let config = VncConfig::default();
        assert_eq!(config.host, "");
        assert_eq!(config.port, 0);
        assert!(config.password.is_none());
        assert_eq!(config.width, 0);
        assert_eq!(config.height, 0);
    }

    #[test]
    fn test_vnc_config_extra_args() {
        let config = VncConfig::new("host")
            .with_extra_args(vec!["-FullScreen".to_string(), "-Shared".to_string()]);

        assert_eq!(config.extra_args.len(), 2);
        assert_eq!(config.extra_args[0], "-FullScreen");
        assert_eq!(config.extra_args[1], "-Shared");
    }
}
