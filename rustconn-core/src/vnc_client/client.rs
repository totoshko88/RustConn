//! VNC client implementation using vnc-rs
//!
//! This module provides the async VNC client that connects to VNC servers
//! and produces framebuffer events for the GUI to render.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tokio::sync::mpsc;
use vnc::{
    ClientKeyEvent, ClientMouseEvent, PixelFormat, VncConnector, VncEncoding, VncEvent, X11Event,
};

use super::{VncClientCommand, VncClientConfig, VncClientError, VncClientEvent, VncRect};

/// Sender for commands to the VNC client (thread-safe, non-async)
pub type VncCommandSender = mpsc::Sender<VncClientCommand>;

/// Receiver for events from the VNC client (thread-safe, non-async)
pub type VncEventReceiver = std::sync::mpsc::Receiver<VncClientEvent>;

/// VNC client handle for managing connections
///
/// This struct provides the interface for connecting to VNC servers
/// and receiving framebuffer updates. It runs the VNC protocol in
/// a background thread with its own Tokio runtime and communicates
/// via channels for cross-runtime compatibility.
pub struct VncClient {
    /// Channel for sending commands to the VNC task
    command_tx: Option<mpsc::Sender<VncClientCommand>>,
    /// Channel for receiving events from the VNC task (`std::sync` for cross-runtime)
    event_rx: Option<std::sync::mpsc::Receiver<VncClientEvent>>,
    /// Connection state (atomic for cross-thread access)
    connected: Arc<AtomicBool>,
    /// Configuration
    config: VncClientConfig,
}

impl VncClient {
    /// Creates a new VNC client with the given configuration
    #[must_use]
    pub fn new(config: VncClientConfig) -> Self {
        Self {
            command_tx: None,
            event_rx: None,
            connected: Arc::new(AtomicBool::new(false)),
            config,
        }
    }

    /// Connects to the VNC server and spawns the client task in a background thread
    ///
    /// This method spawns a new thread with its own Tokio runtime to handle the
    /// VNC protocol. Communication happens via `std::sync::mpsc` channels which
    /// work across different async runtimes (Tokio and `GLib`).
    ///
    /// Use `try_recv_event()` to poll for events from the `GLib` main loop.
    ///
    /// # Errors
    ///
    /// Returns error if client is already connected.
    pub fn connect(&mut self) -> Result<(), VncClientError> {
        if self.connected.load(Ordering::SeqCst) {
            return Err(VncClientError::AlreadyConnected);
        }

        // Use std::sync::mpsc for events (cross-runtime compatibility)
        let (event_tx, event_rx) = std::sync::mpsc::channel();
        // Use tokio::sync::mpsc for commands (async select compatibility)
        let (command_tx, command_rx) = mpsc::channel(32);

        self.event_rx = Some(event_rx);
        self.command_tx = Some(command_tx);

        let config = self.config.clone();
        let connected = Arc::clone(&self.connected);

        self.connected.store(true, Ordering::SeqCst);

        // Spawn the VNC client in a separate thread with its own Tokio runtime
        std::thread::spawn(move || {
            let rt = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    let _ = event_tx.send(VncClientEvent::Error(format!(
                        "Failed to create Tokio runtime: {e}"
                    )));
                    connected.store(false, Ordering::SeqCst);
                    return;
                }
            };

            rt.block_on(async move {
                let result = run_vnc_client(config, event_tx.clone(), command_rx).await;
                connected.store(false, Ordering::SeqCst);

                if let Err(e) = result {
                    let _ = event_tx.send(VncClientEvent::Error(e.to_string()));
                }
                let _ = event_tx.send(VncClientEvent::Disconnected);
            });
        });

        Ok(())
    }

    /// Tries to receive the next event from the VNC client (non-blocking)
    ///
    /// This method is safe to call from any thread or async runtime (including `GLib`).
    /// Returns `None` if no event is available or the channel is closed.
    #[must_use]
    pub fn try_recv_event(&self) -> Option<VncClientEvent> {
        self.event_rx.as_ref()?.try_recv().ok()
    }

    /// Sends a command to the VNC client (non-blocking)
    ///
    /// This method is safe to call from any thread or async runtime.
    ///
    /// # Errors
    ///
    /// Returns error if not connected or channel is closed.
    pub fn send_command(&self, command: VncClientCommand) -> Result<(), VncClientError> {
        let tx = self
            .command_tx
            .as_ref()
            .ok_or(VncClientError::NotConnected)?;

        // Non-blocking: this runs on the GTK main thread. `blocking_send` here
        // would stall the UI (and panics inside a Tokio worker). The command
        // channel has ample capacity (32); input events that momentarily
        // overflow are safe to drop rather than freeze the UI.
        tx.try_send(command)
            .map_err(|e| VncClientError::ChannelError(e.to_string()))
    }

    /// Sends a key event
    ///
    /// # Errors
    ///
    /// Returns error if not connected or channel is closed.
    pub fn send_key(&self, keysym: u32, pressed: bool) -> Result<(), VncClientError> {
        if self.config.view_only {
            return Ok(());
        }
        self.send_command(VncClientCommand::KeyEvent { keysym, pressed })
    }

    /// Sends a pointer/mouse event
    ///
    /// # Errors
    ///
    /// Returns error if not connected or channel is closed.
    pub fn send_pointer(&self, x: u16, y: u16, buttons: u8) -> Result<(), VncClientError> {
        if self.config.view_only {
            return Ok(());
        }
        self.send_command(VncClientCommand::PointerEvent { x, y, buttons })
    }

    /// Requests a desktop size change
    ///
    /// Note: This requires server support for the `ExtendedDesktopSize` extension.
    /// Not all VNC servers support dynamic resolution changes.
    ///
    /// # Errors
    ///
    /// Returns error if not connected or channel is closed.
    pub fn set_desktop_size(&self, width: u16, height: u16) -> Result<(), VncClientError> {
        self.send_command(VncClientCommand::SetDesktopSize { width, height })
    }

    /// Sends Ctrl+Alt+Del key sequence
    ///
    /// This is commonly used to unlock Windows login screens or access
    /// the security options menu.
    ///
    /// # Errors
    ///
    /// Returns error if not connected or channel is closed.
    pub fn send_ctrl_alt_del(&self) -> Result<(), VncClientError> {
        self.send_command(VncClientCommand::SendCtrlAltDel)
    }

    /// Disconnects from the VNC server
    pub fn disconnect(&mut self) {
        if let Some(tx) = &self.command_tx {
            let _ = tx.try_send(VncClientCommand::Disconnect);
        }
        self.command_tx = None;
        self.event_rx = None;
        self.connected.store(false, Ordering::SeqCst);
    }

    /// Returns whether the client is connected
    #[must_use]
    pub fn is_connected(&self) -> bool {
        self.connected.load(Ordering::SeqCst)
    }

    /// Returns the configuration
    #[must_use]
    pub const fn config(&self) -> &VncClientConfig {
        &self.config
    }

    /// Returns the event receiver for external polling
    ///
    /// This allows the caller to set up their own event polling mechanism.
    #[must_use]
    pub const fn event_receiver(&self) -> Option<&std::sync::mpsc::Receiver<VncClientEvent>> {
        self.event_rx.as_ref()
    }

    /// Returns the command sender for external use
    ///
    /// This allows the caller to send commands from multiple places.
    #[must_use]
    pub fn command_sender(&self) -> Option<mpsc::Sender<VncClientCommand>> {
        self.command_tx.clone()
    }
}

/// Runs the VNC client protocol loop
#[expect(
    clippy::too_many_lines,
    reason = "long match/dispatch over many enum variants; splitting per variant only relocates the boilerplate"
)]
async fn run_vnc_client(
    config: VncClientConfig,
    event_tx: std::sync::mpsc::Sender<VncClientEvent>,
    mut command_rx: mpsc::Receiver<VncClientCommand>,
) -> Result<(), VncClientError> {
    // Connect to the server with timeout
    tracing::warn!(
        host = %config.host,
        port = %config.port,
        "VNC connection is unencrypted. Consider using SSH tunnel for security."
    );
    let connect_timeout = std::time::Duration::from_secs(config.timeout_secs);
    let dial = crate::connection::connect_tcp(&config.host, config.port, config.mptcp);
    let tcp = tokio::time::timeout(connect_timeout, dial)
        .await
        .map_err(|_| {
            VncClientError::ConnectionFailed(format!(
                "Connection timed out after {}s",
                config.timeout_secs
            ))
        })?
        .map_err(|e| VncClientError::ConnectionFailed(e.to_string()))?;

    // Same rationale as RDP: a suspended machine leaves this socket half-open,
    // and the frame loop would otherwise wait on it forever, showing a frozen
    // desktop with no error (issue #248).
    crate::connection::set_interactive_keepalive(&tcp, "vnc");

    // Build the VNC connector
    //
    // The vnc connector's auth setter consumes an owned plain `String`; the
    // copy's lifetime (and zeroization) is owned by the connector, so wrapping
    // the intermediate in `Zeroizing` would not protect the stored copy — same
    // rationale as the SPICE client. Re-check on vnc crate bumps for a
    // secrecy-aware setter.
    let password = config
        .password
        .as_ref()
        .map(|p| secrecy::ExposeSecret::expose_secret(p).to_string());
    let mut connector = VncConnector::new(tcp)
        .set_auth_method(async move {
            if let Some(p) = password {
                Ok(p)
            } else {
                tracing::warn!("VNC connection attempted without password configured");
                Ok(String::new())
            }
        })
        .allow_shared(config.shared)
        .set_pixel_format(PixelFormat::bgra());

    // Add encodings (data encodings first, then pseudo-encodings per RFB convention)
    for encoding in &config.encodings {
        connector = match encoding {
            super::config::VncEncoding::Tight => connector.add_encoding(VncEncoding::Tight),
            super::config::VncEncoding::Zrle => connector.add_encoding(VncEncoding::Zrle),
            super::config::VncEncoding::CopyRect => connector.add_encoding(VncEncoding::CopyRect),
            super::config::VncEncoding::Raw => connector.add_encoding(VncEncoding::Raw),
            super::config::VncEncoding::CursorPseudo => {
                connector.add_encoding(VncEncoding::CursorPseudo)
            }
            super::config::VncEncoding::DesktopSizePseudo => {
                connector.add_encoding(VncEncoding::DesktopSizePseudo)
            }
            super::config::VncEncoding::ExtendedDesktopSizePseudo => {
                connector.add_encoding(VncEncoding::ExtendedDesktopSizePseudo)
            }
        };
    }

    // Start the connection
    let vnc = connector
        .build()
        .map_err(|e| VncClientError::ConnectionFailed(e.to_string()))?
        .try_start()
        .await
        .map_err(|e| {
            let msg = e.to_string();
            if msg.contains("Unknown VNC security type") || msg.contains("unknown security type") {
                VncClientError::UnsupportedSecurityType(msg)
            } else {
                VncClientError::ConnectionFailed(msg)
            }
        })?
        .finish()
        .map_err(|e| {
            let msg = e.to_string();
            if msg.contains("Unknown VNC security type") || msg.contains("unknown security type") {
                VncClientError::UnsupportedSecurityType(msg)
            } else {
                VncClientError::AuthenticationFailed(msg)
            }
        })?;

    // Notify connected
    let _ = event_tx.send(VncClientEvent::Connected);

    // See `DesktopResize`. `resize_desktop` waits up to 5 s for the server's
    // answer, and that answer only arrives while this loop keeps draining
    // events, so each request runs as its own task and reports back here.
    let mut resize = DesktopResize::default();
    let (resize_done_tx, mut resize_done_rx) = mpsc::channel::<ResizeOutcome>(1);
    // The task of the request on the wire, aborted when the loop ends so that
    // `close()` below is not followed by a task that waits out its 5 s deadline.
    let mut resize_task: Option<tokio::task::JoinHandle<()>> = None;

    // Main event loop
    let mut last_refresh = std::time::Instant::now();
    let refresh_interval = std::time::Duration::from_millis(16); // ~60 FPS
    // A full (non-incremental) framebuffer request must go out uncontested:
    // some servers — UltraVNC in particular — treat an incremental request
    // that arrives while a full update is pending as superseding it, and the
    // whole framebuffer is then never sent, leaving the viewer on damage
    // updates only. After a full request the incremental poll keeps quiet
    // briefly, so the full update is generated and on the wire first.
    let mut full_refresh_at: Option<std::time::Instant> = None;

    loop {
        // Calculate time until next refresh
        let now = std::time::Instant::now();
        let time_since_refresh = now.duration_since(last_refresh);
        // While a full request is fresh (see `full_refresh_at`), the
        // incremental poll holds back so the server's full update is not
        // superseded.
        let full_refresh_pending =
            full_refresh_at.is_some_and(|at| now.duration_since(at) < FULL_REFRESH_QUIET);
        let sleep_duration = if full_refresh_pending {
            FULL_REFRESH_QUIET
                .checked_sub(now.duration_since(full_refresh_at.unwrap_or(now)))
                .unwrap_or(refresh_interval)
        } else if time_since_refresh >= refresh_interval {
            // Time to refresh
            let _ = vnc.input(X11Event::Refresh).await;
            last_refresh = now;
            refresh_interval
        } else {
            refresh_interval
                .checked_sub(time_since_refresh)
                .unwrap_or(refresh_interval)
        };

        tokio::select! {
            cmd = command_rx.recv() => {
                match cmd {
                    Some(VncClientCommand::Disconnect) | None => break,
                    Some(cmd) => {
                        match cmd {
                            VncClientCommand::KeyEvent { keysym, pressed } => {
                                let event = X11Event::KeyEvent(ClientKeyEvent {
                                    keycode: keysym,
                                    down: pressed,
                                });
                                let _ = vnc.input(event).await;
                            }
                            VncClientCommand::PointerEvent { x, y, buttons } => {
                                let event = X11Event::PointerEvent(ClientMouseEvent {
                                    position_x: x,
                                    position_y: y,
                                    bottons: buttons, // Note: typo in vnc-rs library
                                });
                                let _ = vnc.input(event).await;
                            }
                            VncClientCommand::ClipboardText(text) => {
                                let event = X11Event::CopyText(text);
                                let _ = vnc.input(event).await;
                            }
                            VncClientCommand::RefreshScreen => {
                                // Non-incremental: the server sends the whole
                                // framebuffer. The library's `Refresh` asks
                                // only for damage, which is not what "refresh
                                // the screen" means to a caller that just
                                // resized it and is looking at blank pixels.
                                let _ = vnc.input(X11Event::FullRefresh).await;
                                full_refresh_at = Some(std::time::Instant::now());
                            }
                            VncClientCommand::SetDesktopSize { width, height } => {
                                resize.want(width, height);
                                request_desktop_size(
                                    &mut resize,
                                    &vnc,
                                    &resize_done_tx,
                                    &mut resize_task,
                                );
                            }
                            VncClientCommand::SendCtrlAltDel => {
                                const CTRL_L: u32 = 0xffe3;
                                const ALT_L: u32 = 0xffe9;
                                const DELETE: u32 = 0xffff;
                                let _ = vnc.input(X11Event::KeyEvent(ClientKeyEvent { keycode: CTRL_L, down: true })).await;
                                let _ = vnc.input(X11Event::KeyEvent(ClientKeyEvent { keycode: ALT_L, down: true })).await;
                                let _ = vnc.input(X11Event::KeyEvent(ClientKeyEvent { keycode: DELETE, down: true })).await;
                                let _ = vnc.input(X11Event::KeyEvent(ClientKeyEvent { keycode: DELETE, down: false })).await;
                                let _ = vnc.input(X11Event::KeyEvent(ClientKeyEvent { keycode: ALT_L, down: false })).await;
                                let _ = vnc.input(X11Event::KeyEvent(ClientKeyEvent { keycode: CTRL_L, down: false })).await;
                                tracing::debug!("[VNC] Sent Ctrl+Alt+Del");
                            }
                            VncClientCommand::TypeText(text) => {
                                for ch in text.chars() {
                                    let keysym = if ch.is_ascii() {
                                        u32::from(ch as u8)
                                    } else {
                                        0x0100_0000 | u32::from(ch)
                                    };
                                    let _ = vnc.input(X11Event::KeyEvent(ClientKeyEvent { keycode: keysym, down: true })).await;
                                    let _ = vnc.input(X11Event::KeyEvent(ClientKeyEvent { keycode: keysym, down: false })).await;
                                }
                                tracing::debug!("[VNC] Typed {} characters", text.len());
                            }
                            VncClientCommand::Authenticate(_) | VncClientCommand::Disconnect => {}
                        }
                    }
                }
            }
            event = vnc.poll_event() => {
                match event {
                    Ok(Some(event)) => {
                        let layout_changed = matches!(event, VncEvent::DesktopUpdate(_));
                        if let Some(client_event) = convert_vnc_event(event)
                            && event_tx.send(client_event).is_err()
                        {
                            break;
                        }
                        if layout_changed {
                            // A wish held back until the server announced its
                            // layout (or after a transient failure) goes out now.
                            resize.layout_changed();
                            request_desktop_size(
                                &mut resize,
                                &vnc,
                                &resize_done_tx,
                                &mut resize_task,
                            );
                        }
                    }
                    Ok(None) => {
                        // No event, sleep briefly to prevent busy loop
                        tokio::time::sleep(std::time::Duration::from_millis(1)).await;
                    }
                    Err(e) => {
                        let _ = event_tx.send(VncClientEvent::Error(e.to_string()));
                        break;
                    }
                }
            }
            Some((requested, outcome)) = resize_done_rx.recv() => {
                log_resize_outcome(requested, &outcome);
                resize.finished(requested, &outcome);
                // The server has resized (or confirmed) its framebuffer and
                // paints only what changes from here: ask once for the whole
                // screen, the way TigerVNC does after resizing. This rides the
                // answer, not the announced size — a fit-to-window request
                // that matches the size the server already has is answered
                // with that same layout, and gating the refresh on a changed
                // announcement leaves the framebuffer blank until damage.
                // It cannot loop: the answer to this full request carries no
                // resize outcome.
                if outcome.is_ok() {
                    let _ = vnc.input(X11Event::FullRefresh).await;
                    full_refresh_at = Some(std::time::Instant::now());
                }
                request_desktop_size(&mut resize, &vnc, &resize_done_tx, &mut resize_task);
            }
            () = tokio::time::sleep(sleep_duration) => {
                // Just wake up to check refresh logic at top of loop
            }
        }
    }

    if let Some(task) = resize_task.take() {
        task.abort();
    }
    let _ = vnc.close().await;
    Ok(())
}

/// Result of one `resize_desktop` call: the size asked for and the answer.
type ResizeOutcome = ((u16, u16), Result<vnc::DesktopLayout, vnc::ResizeError>);

/// How long the incremental framebuffer poll keeps quiet after a full
/// (non-incremental) request, so the server's full update is not superseded
/// by the next damage poll (see `full_refresh_at`).
const FULL_REFRESH_QUIET: std::time::Duration = std::time::Duration::from_millis(500);

/// Bookkeeping for `SetDesktopSize`: the newest wish replaces older ones, one
/// request is on the wire at a time, and nothing is sent before the server has
/// reported a layout, which is how it advertises ExtendedDesktopSize.
#[derive(Debug, Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent flags of one small state machine; an enum would multiply their combinations"
)]
struct DesktopResize {
    wanted: Option<(u16, u16)>,
    in_flight: bool,
    /// A transient failure parked the wish; it is retried when the server
    /// announces a layout or a newer wish arrives, never in a tight loop.
    held: bool,
    /// The request in flight (or just refused) was the standard-size fallback,
    /// so a second refusal ends resizing.
    fallback_tried: bool,
    /// The server refused for good, or vnc-rs can no longer resize this
    /// connection; later wishes are dropped and the viewer scales instead.
    stopped: bool,
}

impl DesktopResize {
    fn want(&mut self, width: u16, height: u16) {
        self.wanted = Some((width, height));
        self.held = false;
        self.fallback_tried = false;
    }

    fn layout_changed(&mut self) {
        self.held = false;
    }

    /// The size to request now, given the size of the server's current layout.
    fn next(&mut self, layout: Option<(u16, u16)>) -> Option<(u16, u16)> {
        if self.stopped || self.in_flight || self.held {
            return None;
        }
        let current = layout?;
        let wanted = self.wanted.take()?;
        if wanted == current {
            return None;
        }
        self.in_flight = true;
        Some(wanted)
    }

    fn finished(
        &mut self,
        requested: (u16, u16),
        outcome: &Result<vnc::DesktopLayout, vnc::ResizeError>,
    ) {
        use vnc::{DesktopStatus, ResizeError};

        self.in_flight = false;
        let Err(error) = outcome else {
            self.fallback_tried = false;
            return;
        };
        // A newer wish made while this request was out wins over any retry.
        let newer = self.wanted.is_some();
        match error {
            // The server will never allow it, or vnc-rs refuses every later
            // request on this connection until a reconnect.
            ResizeError::Denied(DesktopStatus::Prohibited | DesktopStatus::Unknown(_))
            | ResizeError::UnsupportedLayout
            | ResizeError::Timeout
            | ResizeError::Uncertain
            | ResizeError::Disconnected => self.stop(),
            // The server rejects this size (many accept only known-good ones):
            // one retry with the largest standard size that fits, then stop.
            ResizeError::Denied(DesktopStatus::InvalidLayout | DesktopStatus::OutOfResources) => {
                if newer {
                    self.fallback_tried = false;
                    return;
                }
                let (width, height) = crate::rdp_client::input::find_best_standard_resolution(
                    u32::from(requested.0),
                    u32::from(requested.1),
                );
                let standard = (
                    u16::try_from(width).unwrap_or(requested.0),
                    u16::try_from(height).unwrap_or(requested.1),
                );
                if self.fallback_tried || standard == requested {
                    self.stop();
                } else {
                    self.fallback_tried = true;
                    self.wanted = Some(standard);
                }
            }
            // Another viewer's problem, or a size outside the vnc-rs limits:
            // drop this wish, a later size may be fine.
            ResizeError::Denied(DesktopStatus::Forwarded | DesktopStatus::Success)
            | ResizeError::InvalidDimensions => {}
            // Not ready yet or momentarily busy: keep the wish and wait for
            // the next layout announcement or newer wish.
            ResizeError::Unsupported | ResizeError::Busy | ResizeError::DispatchTimeout => {
                if !newer {
                    self.wanted = Some(requested);
                    self.held = true;
                }
            }
        }
    }

    fn stop(&mut self) {
        self.stopped = true;
        self.wanted = None;
    }
}

/// Starts the pending `SetDesktopSize` request, if one is due.
fn request_desktop_size(
    resize: &mut DesktopResize,
    vnc: &vnc::VncClient,
    done: &mpsc::Sender<ResizeOutcome>,
    task: &mut Option<tokio::task::JoinHandle<()>>,
) {
    let layout = vnc
        .desktop_layout()
        .map(|layout| (layout.width, layout.height));
    let Some((width, height)) = resize.next(layout) else {
        return;
    };
    tracing::debug!(protocol = "vnc", width, height, "Requesting desktop size");
    // `VncClient` clones share one connection (`Arc` inside).
    let vnc = vnc.clone();
    let done = done.clone();
    *task = Some(tokio::spawn(async move {
        let outcome = vnc.resize_desktop(width, height).await;
        let _ = done.send(((width, height), outcome)).await;
    }));
}

fn log_resize_outcome(
    requested: (u16, u16),
    outcome: &Result<vnc::DesktopLayout, vnc::ResizeError>,
) {
    let (width, height) = requested;
    match outcome {
        Ok(layout) => tracing::info!(
            protocol = "vnc",
            width = layout.width,
            height = layout.height,
            "Server resized the desktop"
        ),
        Err(vnc::ResizeError::Denied(status)) => tracing::info!(
            protocol = "vnc",
            width,
            height,
            ?status,
            "Server refused the desktop size; scaling locally"
        ),
        Err(error) => tracing::info!(
            protocol = "vnc",
            width,
            height,
            %error,
            "Desktop size request failed"
        ),
    }
}

/// Converts vnc-rs events to our event type.
///
/// Returns `None` for events that carry no update to forward (e.g. a JPEG
/// sub-rectangle that failed to decode), so the caller simply skips them
/// instead of tearing down the session.
fn convert_vnc_event(event: VncEvent) -> Option<VncClientEvent> {
    let mapped = match event {
        VncEvent::SetResolution(screen) => VncClientEvent::ResolutionChanged {
            width: u32::from(screen.width),
            height: u32::from(screen.height),
        },
        VncEvent::RawImage(rect, data) => VncClientEvent::FrameUpdate {
            rect: VncRect::new(rect.x, rect.y, rect.width, rect.height),
            data,
        },
        VncEvent::Copy(dst, src) => VncClientEvent::CopyRect {
            dst: VncRect::new(dst.x, dst.y, dst.width, dst.height),
            src: VncRect::new(src.x, src.y, src.width, src.height),
        },
        VncEvent::SetCursor(rect, data) => VncClientEvent::CursorUpdate {
            rect: VncRect::new(rect.x, rect.y, rect.width, rect.height),
            data,
        },
        VncEvent::Bell => VncClientEvent::Bell,
        VncEvent::Text(text) => VncClientEvent::ClipboardText(text),
        VncEvent::JpegImage(rect, data) => {
            // Tight/JPEG sub-rectangle: decode to BGRA before forwarding,
            // otherwise the GUI would blit compressed JPEG bytes as raw pixels.
            let bgra = decode_jpeg_to_bgra(&data)?;
            VncClientEvent::FrameUpdate {
                rect: VncRect::new(rect.x, rect.y, rect.width, rect.height),
                data: bgra,
            }
        }
        // Server-confirmed geometry: the first announcement, the answer to our
        // own SetDesktopSize, or another viewer's resize. A layout of the
        // current size reaches `CairoBackedBuffer::resize`, which keeps the
        // pixels when nothing changed. A refused or forwarded request carries
        // no layout; its outcome is the `resize_desktop` result, which the
        // resize task reports.
        VncEvent::DesktopUpdate(update) => {
            let layout = update.layout?;
            VncClientEvent::ResolutionChanged {
                width: u32::from(layout.width),
                height: u32::from(layout.height),
            }
        }
        VncEvent::Error(message) => VncClientEvent::Error(message),
        _ => {
            // `VncEvent` is non-exhaustive. An unknown event used to become an
            // error, which closed the session.
            tracing::debug!(
                protocol = "vnc",
                "Ignoring a VNC event this client does not handle"
            );
            return None;
        }
    };
    Some(mapped)
}

/// Decodes a JPEG sub-rectangle (VNC Tight encoding) into BGRA pixels.
///
/// The embedded renderer expects BGRA at 4 bytes per pixel (stride
/// `width * 4`); zune-jpeg outputs RGB (or Luma for grayscale), so the
/// channels are reordered and an opaque alpha byte is appended.
///
/// Returns `None` (and logs a warning) if decoding fails or the colorspace
/// is unsupported, so a single bad rectangle is skipped rather than crashing
/// the session.
fn decode_jpeg_to_bgra(jpeg: &[u8]) -> Option<Vec<u8>> {
    use zune_jpeg::JpegDecoder;
    use zune_jpeg::zune_core::bytestream::ZCursor;

    let mut decoder = JpegDecoder::new(ZCursor::new(jpeg));
    let pixels = match decoder.decode() {
        Ok(p) => p,
        Err(e) => {
            tracing::warn!(error = %e, "VNC: failed to decode Tight JPEG rectangle");
            return None;
        }
    };
    let info = decoder.info()?;
    let pixel_count = usize::from(info.width) * usize::from(info.height);
    let mut bgra = Vec::with_capacity(pixel_count * 4);

    match usize::from(info.components) {
        3 => {
            for px in pixels.as_chunks::<3>().0 {
                bgra.extend_from_slice(&[px[2], px[1], px[0], 0xFF]);
            }
        }
        1 => {
            for &gray in &pixels {
                bgra.extend_from_slice(&[gray, gray, gray, 0xFF]);
            }
        }
        other => {
            tracing::warn!(components = other, "VNC: unsupported JPEG colorspace");
            return None;
        }
    }
    Some(bgra)
}

impl Drop for VncClient {
    fn drop(&mut self) {
        // Signal disconnect on drop
        if let Some(tx) = &self.command_tx {
            let _ = tx.try_send(VncClientCommand::Disconnect);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_vnc_client_new() {
        let config = VncClientConfig::new("localhost").with_port(5900);
        let client = VncClient::new(config);
        assert_eq!(client.config().host, "localhost");
        assert_eq!(client.config().port, 5900);
    }

    #[test]
    fn test_vnc_client_not_connected() {
        let config = VncClientConfig::new("localhost");
        let client = VncClient::new(config);
        assert!(!client.is_connected());
    }

    #[test]
    fn test_convert_resolution_event() {
        // Create a mock screen struct similar to vnc-rs
        let event = VncClientEvent::ResolutionChanged {
            width: 1920,
            height: 1080,
        };
        if let VncClientEvent::ResolutionChanged { width, height } = event {
            assert_eq!(width, 1920);
            assert_eq!(height, 1080);
        }
    }

    fn layout(width: u16, height: u16) -> vnc::DesktopLayout {
        vnc::DesktopLayout {
            width,
            height,
            screens: Vec::new(),
        }
    }

    fn update(layout: Option<vnc::DesktopLayout>) -> VncEvent {
        VncEvent::DesktopUpdate(vnc::DesktopUpdate {
            reason: vnc::DesktopReason::Server,
            status: vnc::DesktopStatus::Success,
            layout,
        })
    }

    fn denied(status: vnc::DesktopStatus) -> Result<vnc::DesktopLayout, vnc::ResizeError> {
        Err(vnc::ResizeError::Denied(status))
    }

    #[test]
    fn desktop_update_with_a_layout_becomes_a_resolution_change() {
        let event = convert_vnc_event(update(Some(layout(1280, 720))));
        assert!(matches!(
            event,
            Some(VncClientEvent::ResolutionChanged {
                width: 1280,
                height: 720
            })
        ));
    }

    #[test]
    fn desktop_update_without_a_layout_is_skipped() {
        assert!(convert_vnc_event(update(None)).is_none());
    }

    #[test]
    fn a_decoder_error_keeps_its_own_message() {
        let event = convert_vnc_event(VncEvent::Error("bad rectangle".to_string()));
        assert!(matches!(event, Some(VncClientEvent::Error(m)) if m == "bad rectangle"));
    }

    #[test]
    fn nothing_is_requested_before_the_server_reports_a_layout() {
        let mut resize = DesktopResize::default();
        resize.want(1280, 720);
        assert_eq!(resize.next(None), None);
        assert_eq!(resize.next(Some((800, 600))), Some((1280, 720)));
    }

    #[test]
    fn the_newest_wish_wins_and_only_one_request_is_in_flight() {
        let mut resize = DesktopResize::default();
        resize.want(1000, 700);
        assert_eq!(resize.next(Some((800, 600))), Some((1000, 700)));
        resize.want(1100, 700);
        resize.want(1200, 700);
        assert_eq!(resize.next(Some((800, 600))), None);
        resize.finished((1000, 700), &Ok(layout(1000, 700)));
        assert_eq!(resize.next(Some((1000, 700))), Some((1200, 700)));
    }

    #[test]
    fn a_wish_for_the_current_size_requests_nothing() {
        let mut resize = DesktopResize::default();
        resize.want(800, 600);
        assert_eq!(resize.next(Some((800, 600))), None);
    }

    #[test]
    fn a_prohibited_resize_stops_resizing_for_the_connection() {
        let mut resize = DesktopResize::default();
        resize.want(1000, 700);
        assert!(resize.next(Some((800, 600))).is_some());
        resize.finished((1000, 700), &denied(vnc::DesktopStatus::Prohibited));
        resize.want(1100, 700);
        assert_eq!(resize.next(Some((800, 600))), None);
    }

    #[test]
    fn an_unconfirmed_resize_stops_resizing_for_the_connection() {
        for error in [vnc::ResizeError::Timeout, vnc::ResizeError::Uncertain] {
            let mut resize = DesktopResize::default();
            resize.want(1000, 700);
            assert!(resize.next(Some((800, 600))).is_some());
            resize.finished((1000, 700), &Err(error));
            resize.want(1100, 700);
            assert_eq!(resize.next(Some((800, 600))), None);
        }
    }

    #[test]
    fn an_invalid_layout_retries_once_with_a_standard_size_then_stops() {
        for status in [
            vnc::DesktopStatus::InvalidLayout,
            vnc::DesktopStatus::OutOfResources,
        ] {
            let mut resize = DesktopResize::default();
            resize.want(1366, 700);
            assert_eq!(resize.next(Some((800, 600))), Some((1366, 700)));
            resize.finished((1366, 700), &denied(status));
            // The largest standard size that fits 1366x700 is 800x600.
            assert_eq!(resize.next(Some((1024, 768))), Some((800, 600)));
            resize.finished((800, 600), &denied(status));
            resize.want(1000, 700);
            assert_eq!(resize.next(Some((1024, 768))), None, "second refusal stops");
        }
    }

    #[test]
    fn a_newer_wish_replaces_the_standard_size_retry() {
        let mut resize = DesktopResize::default();
        resize.want(1366, 700);
        assert!(resize.next(Some((800, 600))).is_some());
        resize.want(1400, 800);
        resize.finished((1366, 700), &denied(vnc::DesktopStatus::InvalidLayout));
        assert_eq!(resize.next(Some((800, 600))), Some((1400, 800)));
    }

    #[test]
    fn a_dispatch_timeout_keeps_the_wish_until_the_next_layout() {
        let mut resize = DesktopResize::default();
        resize.want(1000, 700);
        assert!(resize.next(Some((800, 600))).is_some());
        resize.finished((1000, 700), &Err(vnc::ResizeError::DispatchTimeout));
        assert_eq!(resize.next(Some((800, 600))), None, "no tight retry loop");
        resize.layout_changed();
        assert_eq!(resize.next(Some((800, 600))), Some((1000, 700)));
    }

    // ---- fake-server loopback test -------------------------------------

    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::atomic::AtomicBool;
    use std::time::{Duration, Instant};

    /// What the fake server saw from the client.
    #[derive(Debug, Default)]
    struct Seen {
        encodings: Vec<i32>,
        /// `SetDesktopSize` requests (type 251) as (width, height).
        sizes: Vec<(u16, u16)>,
        size_before_layout: bool,
        /// A full (non-incremental) framebuffer update request arrived after
        /// a `SetDesktopSize` was answered.
        full_fbur_after_resize: bool,
    }

    fn read_exact_or_stop(stream: &mut TcpStream, buf: &mut [u8], stop: &AtomicBool) -> bool {
        let mut done = 0;
        while done < buf.len() {
            match stream.read(&mut buf[done..]) {
                Ok(0) => return false,
                Ok(n) => done += n,
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    if stop.load(Ordering::SeqCst) {
                        return false;
                    }
                }
                Err(_) => return false,
            }
        }
        true
    }

    /// A minimal RFB 3.8 server (security "None"). With `advertise` it sends an
    /// ExtendedDesktopSize layout `delay` after the first update request, and
    /// acknowledges every `SetDesktopSize`.
    fn fake_server(
        listener: &TcpListener,
        advertise: bool,
        delay: Duration,
        stop: &AtomicBool,
    ) -> Seen {
        fn extended(reason: u16, w: u16, h: u16) -> Vec<u8> {
            let mut m = vec![0, 0, 0, 1];
            for v in [reason, 0, w, h] {
                m.extend(v.to_be_bytes());
            }
            m.extend((-308_i32).to_be_bytes());
            m.extend([1, 0, 0, 0]);
            m.extend(42_u32.to_be_bytes());
            for v in [0, 0, w, h] {
                m.extend(u16::to_be_bytes(v));
            }
            m.extend(0x8000_0001_u32.to_be_bytes());
            m
        }

        let mut seen = Seen::default();
        let (mut s, _) = listener.accept().expect("accept");
        s.set_read_timeout(Some(Duration::from_millis(50))).unwrap();
        s.write_all(b"RFB 003.008\n").unwrap();
        let mut buf = [0_u8; 12];
        assert!(read_exact_or_stop(&mut s, &mut buf, stop));
        s.write_all(&[1, 1]).unwrap();
        let mut b1 = [0_u8; 1];
        assert!(read_exact_or_stop(&mut s, &mut b1, stop));
        s.write_all(&0_u32.to_be_bytes()).unwrap();
        assert!(read_exact_or_stop(&mut s, &mut b1, stop));
        let mut init = Vec::new();
        init.extend(800_u16.to_be_bytes());
        init.extend(600_u16.to_be_bytes());
        init.extend([32, 24, 0, 1, 0, 255, 0, 255, 0, 255, 16, 8, 0, 0, 0, 0]);
        init.extend(4_u32.to_be_bytes());
        init.extend(b"fake");
        s.write_all(&init).unwrap();

        let mut layout_at: Option<Instant> = None;
        let mut layout_sent = false;
        // Set once a `SetDesktopSize` has been answered with a layout.
        let mut answered_resize = false;
        loop {
            if let Some(at) = layout_at
                && !layout_sent
                && at.elapsed() >= delay
            {
                s.write_all(&extended(0, 800, 600)).unwrap();
                layout_sent = true;
            }
            let mut kind = [0_u8; 1];
            if !read_exact_or_stop(&mut s, &mut kind, stop) {
                return seen;
            }
            let mut rest = |n: usize| {
                let mut v = vec![0_u8; n];
                read_exact_or_stop(&mut s, &mut v, stop).then_some(v)
            };
            match kind[0] {
                0 => {
                    if rest(19).is_none() {
                        return seen;
                    }
                }
                2 => {
                    let Some(head) = rest(3) else { return seen };
                    let count = usize::from(u16::from_be_bytes([head[1], head[2]]));
                    let Some(list) = rest(count * 4) else {
                        return seen;
                    };
                    seen.encodings = list
                        .chunks(4)
                        .map(|c| i32::from_be_bytes([c[0], c[1], c[2], c[3]]))
                        .collect();
                }
                3 => {
                    let Some(head) = rest(9) else { return seen };
                    if advertise && layout_at.is_none() {
                        layout_at = Some(Instant::now());
                    }
                    // vnc-rs writes the incremental flag as the second byte
                    // (right after the type), before the rectangle: 0 asks
                    // for the whole framebuffer. A full request after a
                    // resize was answered is the repaint the resize path owes
                    // the framebuffer.
                    if head[0] == 0 && answered_resize {
                        seen.full_fbur_after_resize = true;
                    }
                }
                251 => {
                    let Some(head) = rest(7) else { return seen };
                    let (w, h) = (
                        u16::from_be_bytes([head[1], head[2]]),
                        u16::from_be_bytes([head[3], head[4]]),
                    );
                    if rest(usize::from(head[5]) * 16).is_none() {
                        return seen;
                    }
                    seen.size_before_layout |= !layout_sent;
                    seen.sizes.push((w, h));
                    if layout_sent {
                        s.write_all(&extended(1, w, h)).unwrap();
                        answered_resize = true;
                    }
                }
                other => panic!("unexpected client message type {other}"),
            }
        }
    }

    fn wait_for(
        client: &VncClient,
        timeout: Duration,
        mut found: impl FnMut(&VncClientEvent) -> bool,
    ) -> bool {
        let rx = client.event_receiver().expect("connected");
        let deadline = Instant::now() + timeout;
        while let Some(left) = deadline.checked_duration_since(Instant::now()) {
            match rx.recv_timeout(left) {
                Ok(event) if found(&event) => return true,
                Ok(_) => {}
                Err(_) => return false,
            }
        }
        false
    }

    fn run_against_fake_server(
        advertise: bool,
    ) -> (VncClient, std::thread::JoinHandle<Seen>, Arc<AtomicBool>) {
        let listener = TcpListener::bind("127.0.0.1:0")
            .expect("loopback sockets must be available for this test");
        let port = listener.local_addr().unwrap().port();
        let stop = Arc::new(AtomicBool::new(false));
        let server_stop = Arc::clone(&stop);
        let server = std::thread::spawn(move || {
            fake_server(
                &listener,
                advertise,
                Duration::from_millis(300),
                &server_stop,
            )
        });
        let mut client = VncClient::new(VncClientConfig::new("127.0.0.1").with_port(port));
        client.connect().unwrap();
        assert!(
            wait_for(&client, Duration::from_secs(5), |e| matches!(
                e,
                VncClientEvent::Connected
            )),
            "client did not connect"
        );
        (client, server, stop)
    }

    #[test]
    fn set_desktop_size_reaches_an_extended_desktop_size_server() {
        let (mut client, server, stop) = run_against_fake_server(true);
        // The wish is made before the server has announced its layout.
        client.set_desktop_size(1280, 720).unwrap();
        assert!(
            wait_for(&client, Duration::from_secs(5), |e| matches!(
                e,
                VncClientEvent::ResolutionChanged {
                    width: 1280,
                    height: 720
                }
            )),
            "the server's confirmation did not become a ResolutionChanged event"
        );
        client.disconnect();
        stop.store(true, Ordering::SeqCst);
        let seen = server.join().unwrap();
        assert!(seen.encodings.contains(&-308), "{:?}", seen.encodings);
        assert!(!seen.size_before_layout, "asked before the layout");
        assert_eq!(seen.sizes, vec![(1280, 720)]);
    }

    #[test]
    fn a_resize_answer_requests_a_full_refresh() {
        let (mut client, server, stop) = run_against_fake_server(true);
        client.set_desktop_size(1280, 720).unwrap();
        assert!(
            wait_for(&client, Duration::from_secs(5), |e| matches!(
                e,
                VncClientEvent::ResolutionChanged {
                    width: 1280,
                    height: 720
                }
            )),
            "the server's confirmation did not become a ResolutionChanged event"
        );
        // Give the answer's full-refresh request time to reach the server
        // before the connection closes under it.
        std::thread::sleep(Duration::from_millis(300));
        client.disconnect();
        stop.store(true, Ordering::SeqCst);
        let seen = server.join().unwrap();
        assert!(
            seen.full_fbur_after_resize,
            "no full framebuffer request after the resize was answered: the \
             viewer would sit on a blank framebuffer until damage"
        );
    }

    #[test]
    fn a_server_without_the_extension_is_never_asked() {
        let (mut client, server, stop) = run_against_fake_server(false);
        client.set_desktop_size(1280, 720).unwrap();
        // The session stays up: no error or disconnect arrives.
        let ended = wait_for(&client, Duration::from_millis(700), |e| {
            matches!(e, VncClientEvent::Error(_) | VncClientEvent::Disconnected)
        });
        assert!(!ended, "the session ended");
        client.disconnect();
        stop.store(true, Ordering::SeqCst);
        let seen = server.join().unwrap();
        assert!(seen.sizes.is_empty(), "{:?}", seen.sizes);
    }
}
