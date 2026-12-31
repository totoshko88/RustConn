//! VNC client implementation using vnc-rs
//!
//! This module provides the async VNC client that connects to VNC servers
//! and produces framebuffer events for the GUI to render.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tokio::sync::{mpsc, watch};
use vnc::{
    ClientKeyEvent, ClientMouseEvent, PixelFormat, VncConnector, VncEncoding, VncEvent, X11Event,
};

use super::{VncClientCommand, VncClientConfig, VncClientError, VncClientEvent, VncRect};

/// Sender for commands to the VNC client (thread-safe, non-async)
pub type VncCommandSender = mpsc::Sender<VncClientCommand>;

/// Receiver for events from the VNC client (thread-safe, non-async)
pub type VncEventReceiver = std::sync::mpsc::Receiver<VncClientEvent>;

/// Whether the viewer is on screen, shared with the client loop.
///
/// A value, not a command: the loop always reads the newest state, so a
/// `hide` followed quickly by a `show` can only end visible. Setting never
/// blocks and never fails, whatever the command channel holds. While hidden
/// no incremental update is requested, so the server stops sending frames
/// nobody sees; showing again requests the whole framebuffer once. Input,
/// resizes and disconnects work in both states.
#[derive(Debug, Clone)]
pub struct VncVisibility(Arc<watch::Sender<bool>>);

impl VncVisibility {
    fn new() -> Self {
        Self(Arc::new(watch::channel(true).0))
    }

    /// Records whether the viewer is on screen; the newest call wins.
    pub fn set(&self, visible: bool) {
        // An unchanged value must not wake the loop: showing a tab that never
        // went hidden would otherwise cost a full refresh.
        self.0.send_if_modified(|v| {
            let changed = *v != visible;
            *v = visible;
            changed
        });
    }

    /// The state last recorded.
    #[must_use]
    pub fn is_visible(&self) -> bool {
        *self.0.borrow()
    }

    fn subscribe(&self) -> watch::Receiver<bool> {
        self.0.subscribe()
    }
}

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
    /// Called from the client thread after every event is queued
    event_waker: Option<EventWaker>,
    /// Whether the viewer is on screen; read by the client loop
    visibility: VncVisibility,
}

/// Callback run on the client thread after each event is queued.
type EventWaker = Arc<dyn Fn() + Send + Sync>;

/// Event queue end of the client thread: sends, then wakes the consumer.
#[derive(Clone)]
struct EventSink {
    tx: std::sync::mpsc::Sender<VncClientEvent>,
    waker: Option<EventWaker>,
}

impl EventSink {
    fn send(&self, event: VncClientEvent) -> Result<(), ()> {
        self.tx.send(event).map_err(|_| ())?;
        if let Some(waker) = &self.waker {
            waker();
        }
        Ok(())
    }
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
            event_waker: None,
            visibility: VncVisibility::new(),
        }
    }

    /// Handle for telling the client whether the viewer is on screen.
    ///
    /// The handle stays valid across `connect()`; a state set before the
    /// connection exists applies from its first request.
    #[must_use]
    pub fn visibility(&self) -> VncVisibility {
        self.visibility.clone()
    }

    /// Sets a callback that runs on the client thread after every event is
    /// queued, so the consumer can sleep until there is something to drain
    /// instead of polling `try_recv_event`. It must be quick and must not
    /// block. Call it before `connect()`.
    pub fn set_event_waker(&mut self, waker: Arc<dyn Fn() + Send + Sync>) {
        self.event_waker = Some(waker);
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
        let (tx, event_rx) = std::sync::mpsc::channel();
        let event_tx = EventSink {
            tx,
            waker: self.event_waker.clone(),
        };
        // Use tokio::sync::mpsc for commands (async select compatibility)
        let (command_tx, command_rx) = mpsc::channel(32);
        let visible_rx = self.visibility.subscribe();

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
                let result = run_vnc_client(config, event_tx.clone(), command_rx, visible_rx).await;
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
    event_tx: EventSink,
    mut command_rx: mpsc::Receiver<VncClientCommand>,
    mut visible_rx: watch::Receiver<bool>,
) -> Result<(), VncClientError> {
    // Connect to the server with timeout
    if config.is_sent_in_the_clear() {
        tracing::warn!(
            host = %config.host,
            port = %config.port,
            "VNC connection is unencrypted. Consider using SSH tunnel for security."
        );
    }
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

    // Main event loop. Server events arrive through `recv_event()` in the
    // select below (never in a spawned task: it holds vnc-rs's inner lock
    // while it waits, and `input` needs that lock). An incremental update
    // request goes out after each event and as a 1 s safety net, not on a
    // fixed 16 ms timer.
    let mut full_refresh = FullRefresh::default();
    let mut requests = UpdateRequests::default();
    // A state set before the connection existed applies from the first request.
    requests.set_visible(*visible_rx.borrow_and_update());
    let mut visibility_open = true;

    loop {
        let now = std::time::Instant::now();
        // A full request that was held back for rate limiting goes out as soon
        // as the interval allows.
        if full_refresh.due(now) {
            let _ = vnc.input(X11Event::FullRefresh).await;
            requests.sent(now);
        }
        // The incremental request keeps quiet during the full-refresh window
        // (see `FullRefresh`).
        let quiet = full_refresh.quiet_left(now);
        if quiet.is_none() && requests.due(now) {
            let _ = vnc.input(X11Event::Refresh).await;
        }
        let wait = loop_wait(quiet, full_refresh.wanted, requests.wait(now));

        tokio::select! {
            changed = visible_rx.changed(), if visibility_open => {
                // Only the newest state matters, however many changes were
                // coalesced. A closed channel means the handle is gone; the
                // last state stays and the arm is disabled.
                if changed.is_err() {
                    visibility_open = false;
                } else {
                    apply_visibility(
                        *visible_rx.borrow_and_update(),
                        &mut requests,
                        &mut full_refresh,
                    );
                }
            }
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
                                full_refresh.request();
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
            event = vnc.recv_event() => {
                match event {
                    Ok(event) => {
                        requests.on_update();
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
                    Err(e) => {
                        let _ = event_tx.send(VncClientEvent::Error(e.to_string()));
                        break;
                    }
                }
            }
            Some((requested, outcome)) = resize_done_rx.recv() => {
                log_resize_outcome(requested, &outcome);
                resize.finished(requested, &outcome);
                // The server paints only what changes from here, and a server
                // that never confirms the resize (UltraVNC) leaves the viewer
                // on a blank framebuffer, so ask once for the whole screen
                // whatever the outcome. Rate limited like every full request.
                // It cannot loop: this branch runs once per resize request.
                full_refresh.request();
                request_desktop_size(&mut resize, &vnc, &resize_done_tx, &mut resize_task);
            }
            () = async {
                match wait {
                    Some(left) => tokio::time::sleep(left).await,
                    None => std::future::pending().await,
                }
            } => {
                // Wake up to run the request logic at the top of the loop.
            }
        }
    }

    if let Some(task) = resize_task.take() {
        task.abort();
    }
    let _ = vnc.close().await;
    Ok(())
}

/// Paces full (non-incremental) framebuffer requests.
///
/// Some servers answer every full request with their desktop layout again, and
/// a viewer that repaints on each layout would then loop at network speed (one
/// test bed logged over 10,000 layouts in four minutes). Every full request,
/// whoever asks for it, therefore waits at least `FULL_REFRESH_QUIET` after the
/// previous one; a request made sooner is held and sent once the window has
/// passed, so none is lost and the rate stays under two a second. The same
/// window keeps the incremental poll quiet: UltraVNC treats an incremental
/// request that arrives while a full update is pending as superseding it, and
/// then never sends the whole framebuffer.
#[derive(Debug, Default)]
struct FullRefresh {
    last: Option<std::time::Instant>,
    wanted: bool,
}

impl FullRefresh {
    fn request(&mut self) {
        self.wanted = true;
    }

    /// True when a wanted full request may go out now; marks it as sent.
    fn due(&mut self, now: std::time::Instant) -> bool {
        let ready = self
            .last
            .is_none_or(|at| now.duration_since(at) >= FULL_REFRESH_QUIET);
        if self.wanted && ready {
            self.wanted = false;
            self.last = Some(now);
            return true;
        }
        false
    }

    /// How long the incremental poll must still hold back, or the time until a
    /// held full request may be sent.
    fn quiet_left(&self, now: std::time::Instant) -> Option<std::time::Duration> {
        let at = self.last?;
        FULL_REFRESH_QUIET.checked_sub(now.duration_since(at))
    }
}

/// How long the client loop may sleep. Inside the full-refresh quiet window the
/// incremental poll is held back, so a due-now `incremental` wait must not end
/// the sleep early (it would spin until the window ends); the loop sleeps to
/// the later of the two. A held full request is sent when the window ends, so
/// then the window alone decides.
fn loop_wait(
    quiet: Option<std::time::Duration>,
    full_wanted: bool,
    incremental: Option<std::time::Duration>,
) -> Option<std::time::Duration> {
    match (quiet, incremental) {
        (Some(q), Some(w)) if !full_wanted => Some(q.max(w)),
        (Some(q), _) => Some(q),
        (None, w) => w,
    }
}

/// Applies the newest visibility state to the request pacing.
fn apply_visibility(visible: bool, requests: &mut UpdateRequests, full_refresh: &mut FullRefresh) {
    requests.set_visible(visible);
    if visible {
        // Frames were skipped while hidden.
        full_refresh.request();
    }
}

/// Paces incremental framebuffer update requests.
///
/// RFB is request driven: the server sends an update only after a request.
/// One request follows each server event (at most one per `UPDATE_REQUEST_MIN`),
/// and a request goes out anyway after `UPDATE_REQUEST_SAFETY` of silence, so
/// a lost reply cannot stall the picture. A client at idle therefore wakes about
/// once a second instead of 60 times a second.
#[derive(Debug)]
struct UpdateRequests {
    last: Option<std::time::Instant>,
    wanted: bool,
    /// False while the viewer is hidden: no incremental request goes out.
    visible: bool,
}

impl Default for UpdateRequests {
    fn default() -> Self {
        // The first request starts the stream.
        Self {
            last: None,
            wanted: true,
            visible: true,
        }
    }
}

impl UpdateRequests {
    /// The server sent something: ask for the next update.
    fn on_update(&mut self) {
        self.wanted = true;
    }

    fn set_visible(&mut self, visible: bool) {
        self.visible = visible;
    }

    /// Another request (a full one) went out; it covers the pending want.
    fn sent(&mut self, now: std::time::Instant) {
        self.last = Some(now);
        self.wanted = false;
    }

    /// True when an incremental request may go out now; marks it as sent.
    fn due(&mut self, now: std::time::Instant) -> bool {
        if !self.visible {
            return false;
        }
        let since = self.last.map(|at| now.duration_since(at));
        let ready = since.is_none_or(|d| d >= UPDATE_REQUEST_MIN);
        let safety = since.is_some_and(|d| d >= UPDATE_REQUEST_SAFETY);
        if (self.wanted && ready) || safety {
            self.sent(now);
            return true;
        }
        false
    }

    /// Time until `due` can turn true.
    fn wait(&self, now: std::time::Instant) -> Option<std::time::Duration> {
        if !self.visible {
            return None;
        }
        let Some(at) = self.last else {
            return Some(std::time::Duration::ZERO);
        };
        let since = now.duration_since(at);
        let target = if self.wanted {
            UPDATE_REQUEST_MIN
        } else {
            UPDATE_REQUEST_SAFETY
        };
        Some(target.saturating_sub(since))
    }
}

/// Shortest spacing of incremental requests (the former fixed 60 Hz timer).
const UPDATE_REQUEST_MIN: std::time::Duration = std::time::Duration::from_millis(16);

/// Longest silence before an incremental request is sent anyway.
const UPDATE_REQUEST_SAFETY: std::time::Duration = std::time::Duration::from_secs(1);

/// Minimum spacing of full framebuffer requests, see `FullRefresh`.
const FULL_REFRESH_QUIET: std::time::Duration = std::time::Duration::from_millis(500);

/// Result of one `resize_desktop` call: the size asked for and the answer.
type ResizeOutcome = ((u16, u16), Result<vnc::DesktopLayout, vnc::ResizeError>);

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
    #[test]
    fn update_requests_follow_updates_and_a_safety_interval() {
        use std::time::{Duration, Instant};
        let t0 = Instant::now();
        let at = |ms| t0 + Duration::from_millis(ms);
        let mut r = super::UpdateRequests::default();
        assert!(r.due(at(0)), "the first request starts the stream");
        assert!(!r.due(at(500)), "nothing wanted, safety not reached");
        r.on_update();
        assert!(!r.due(at(5)), "spaced at least 16 ms apart");
        assert_eq!(r.wait(at(5)), Some(Duration::from_millis(11)));
        assert!(r.due(at(16)));
        assert!(!r.due(at(17)));
        assert_eq!(r.wait(at(16)), Some(super::UPDATE_REQUEST_SAFETY));
        assert!(!r.due(at(16 + 999)));
        assert!(r.due(at(16 + 1000)), "safety request after 1 s of silence");
    }

    #[test]
    fn the_loop_sleeps_to_the_end_of_the_quiet_window() {
        use std::time::{Duration, Instant};
        let ms = Duration::from_millis;
        // Quiet window with an update wanted 100 ms ago: the incremental wait
        // is already zero, but the loop must not spin for 400 ms.
        let t0 = Instant::now();
        let mut r = super::UpdateRequests::default();
        r.sent(t0);
        r.on_update();
        let w = r.wait(t0 + ms(100));
        assert_eq!(w, Some(Duration::ZERO));
        assert!(super::loop_wait(Some(ms(400)), false, w).unwrap() >= ms(400));
        // A held full request goes out when the window ends, not later.
        assert_eq!(
            super::loop_wait(Some(ms(400)), true, Some(ms(900))),
            Some(ms(400))
        );
        // Hidden: only the window. No window: the incremental wait.
        assert_eq!(super::loop_wait(Some(ms(400)), false, None), Some(ms(400)));
        assert_eq!(super::loop_wait(None, false, Some(ms(7))), Some(ms(7)));
        assert_eq!(super::loop_wait(None, false, None), None);
    }

    #[test]
    fn a_hidden_viewer_requests_nothing() {
        use std::time::{Duration, Instant};
        let t0 = Instant::now();
        let mut r = super::UpdateRequests::default();
        assert!(r.due(t0));
        r.set_visible(false);
        r.on_update();
        assert!(!r.due(t0 + Duration::from_secs(5)));
        assert_eq!(r.wait(t0 + Duration::from_secs(5)), None);
        r.set_visible(true);
        assert!(r.due(t0 + Duration::from_secs(5)));
    }

    #[test]
    fn the_newest_visibility_wins_however_many_changes_were_coalesced() {
        use std::time::{Duration, Instant};
        let visibility = super::VncVisibility::new();
        let mut rx = visibility.subscribe();
        let mut requests = super::UpdateRequests::default();
        let mut full = super::FullRefresh::default();
        let t0 = Instant::now();
        // The loop has not run between the two calls: it sees one change.
        visibility.set(false);
        visibility.set(true);
        assert!(rx.has_changed().unwrap());
        super::apply_visibility(*rx.borrow_and_update(), &mut requests, &mut full);
        assert!(!rx.has_changed().unwrap(), "one change, one wake-up");
        assert!(requests.due(t0), "a stale hide paused a visible viewer");
        assert!(full.due(t0), "showing requests the whole screen");
        // And the other way round.
        visibility.set(true);
        visibility.set(false);
        super::apply_visibility(*rx.borrow_and_update(), &mut requests, &mut full);
        assert!(!requests.due(t0 + Duration::from_secs(5)));
    }

    #[test]
    fn showing_an_already_visible_client_wakes_nothing() {
        use std::time::{Duration, Instant};
        let visibility = super::VncVisibility::new();
        let mut rx = visibility.subscribe();
        visibility.set(true);
        assert!(!rx.has_changed().unwrap(), "no change, no wake-up");
        // Hidden for longer than the grace, then shown: still refreshes.
        visibility.set(false);
        visibility.set(true);
        assert!(rx.has_changed().unwrap());
        let mut requests = super::UpdateRequests::default();
        let mut full = super::FullRefresh::default();
        super::apply_visibility(*rx.borrow_and_update(), &mut requests, &mut full);
        assert!(full.due(Instant::now() + Duration::from_secs(1)));
        // Repeated hide is not a change either.
        visibility.set(false);
        let _ = rx.borrow_and_update();
        visibility.set(false);
        assert!(!rx.has_changed().unwrap());
    }

    #[test]
    fn setting_visibility_works_with_no_client_running() {
        let visibility = super::VncVisibility::new();
        assert!(visibility.is_visible());
        visibility.set(false);
        assert!(!visibility.is_visible(), "the state must be kept");
        visibility.set(true);
        assert!(visibility.is_visible());
    }

    #[test]
    fn a_full_request_covers_the_pending_update_request() {
        use std::time::{Duration, Instant};
        let t0 = Instant::now();
        let mut r = super::UpdateRequests::default();
        r.sent(t0);
        r.on_update();
        r.sent(t0 + Duration::from_millis(20));
        assert!(!r.due(t0 + Duration::from_millis(40)));
    }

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
        /// Full (non-incremental) framebuffer requests.
        full_requests: usize,
        /// Incremental framebuffer requests.
        incremental_requests: usize,
        /// A full request arrived after a `SetDesktopSize` was answered.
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
    #[expect(
        clippy::too_many_lines,
        reason = "one linear protocol script; splitting it hides the message order"
    )]
    fn fake_server(
        listener: &TcpListener,
        advertise: bool,
        echo: bool,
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
                    // The incremental flag is the first byte after the type;
                    // 0 asks for the whole framebuffer.
                    if head[0] != 0 {
                        seen.incremental_requests += 1;
                    }
                    if head[0] == 0 {
                        seen.full_requests += 1;
                        seen.full_fbur_after_resize |= answered_resize;
                        // Some servers answer every full request with their
                        // layout again.
                        if echo && layout_sent {
                            s.write_all(&extended(0, 800, 600)).unwrap();
                        }
                    }
                }
                // PointerEvent: button mask, x, y.
                5 => {
                    if rest(5).is_none() {
                        return seen;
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
        connect_fake_server(advertise, false)
    }

    fn connect_fake_server(
        advertise: bool,
        echo: bool,
    ) -> (VncClient, std::thread::JoinHandle<Seen>, Arc<AtomicBool>) {
        connect_fake_server_with(advertise, echo, |_| {})
    }

    /// Like `connect_fake_server`, with `before_connect` run on the client
    /// before `connect()`.
    fn connect_fake_server_with(
        advertise: bool,
        echo: bool,
        before_connect: impl FnOnce(&VncClient),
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
                echo,
                Duration::from_millis(300),
                &server_stop,
            )
        });
        let mut client = VncClient::new(VncClientConfig::new("127.0.0.1").with_port(port));
        before_connect(&client);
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
        assert!(wait_for(&client, Duration::from_secs(5), |e| matches!(
            e,
            VncClientEvent::ResolutionChanged {
                width: 1280,
                height: 720
            }
        )));
        // A full request may be held back up to the pacing window.
        std::thread::sleep(FULL_REFRESH_QUIET + Duration::from_millis(400));
        client.disconnect();
        stop.store(true, Ordering::SeqCst);
        let seen = server.join().unwrap();
        assert!(
            seen.full_fbur_after_resize,
            "no full framebuffer request after the resize was answered"
        );
    }

    /// A server that answers every full request with its layout, and a viewer
    /// that asks for a full refresh on every layout it is told about (the
    /// worst case, without the GUI's changed-size guard), must not loop.
    #[test]
    fn echoed_layouts_do_not_make_full_requests_loop() {
        let (mut client, server, stop) = connect_fake_server(true, true);
        let started = Instant::now();
        let window = Duration::from_millis(2200);
        client
            .send_command(VncClientCommand::RefreshScreen)
            .unwrap();
        let rx = client.event_receiver().expect("connected");
        while let Some(left) = window.checked_sub(started.elapsed()) {
            if let Ok(VncClientEvent::ResolutionChanged { .. }) = rx.recv_timeout(left) {
                client
                    .send_command(VncClientCommand::RefreshScreen)
                    .unwrap();
            }
        }
        client.disconnect();
        stop.store(true, Ordering::SeqCst);
        let seen = server.join().unwrap();
        // One per pacing window plus the connect-time request and slack;
        // unpaced, this loop runs at network speed (thousands).
        assert!(
            seen.full_requests >= 2 && seen.full_requests <= 8,
            "{} full requests in {window:?}",
            seen.full_requests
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

    /// At idle the client must not poll the server at the old 60 Hz.
    #[test]
    fn an_idle_connection_sends_few_incremental_requests() {
        let (mut client, server, stop) = run_against_fake_server(false);
        std::thread::sleep(Duration::from_millis(2100));
        client.disconnect();
        stop.store(true, Ordering::SeqCst);
        let seen = server.join().unwrap();
        // The first request plus one safety request a second; 60 Hz polling
        // would send about 125 in 2.1 s.
        assert!(
            seen.incremental_requests >= 2 && seen.incremental_requests <= 6,
            "{} incremental requests in 2.1 s",
            seen.incremental_requests
        );
    }

    #[test]
    fn the_waker_runs_after_events_are_queued() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let stop = Arc::new(AtomicBool::new(false));
        let server_stop = Arc::clone(&stop);
        let server = std::thread::spawn(move || {
            fake_server(
                &listener,
                false,
                false,
                Duration::from_millis(300),
                &server_stop,
            )
        });
        let woken = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = Arc::clone(&woken);
        let mut client = VncClient::new(VncClientConfig::new("127.0.0.1").with_port(port));
        client.set_event_waker(Arc::new(move || {
            counter.fetch_add(1, Ordering::SeqCst);
        }));
        client.connect().unwrap();
        assert!(wait_for(&client, Duration::from_secs(5), |e| matches!(
            e,
            VncClientEvent::Connected
        )));
        assert!(woken.load(Ordering::SeqCst) >= 1);
        client.disconnect();
        stop.store(true, Ordering::SeqCst);
        server.join().unwrap();
    }

    /// Hides the viewer right after connecting, waits 2.3 s (two safety
    /// intervals) and optionally shows it again before disconnecting.
    ///
    /// A hide sent right after Connected can lose a race with the first
    /// incremental request, so a test may see one request before the gate
    /// closes; the assertions allow for that single request.
    fn run_hidden(show: bool) -> Seen {
        let (mut client, server, stop) = run_against_fake_server(false);
        client.visibility().set(false);
        std::thread::sleep(Duration::from_millis(2300));
        if show {
            client.visibility().set(true);
            // A full request may be held back up to the pacing window.
            std::thread::sleep(FULL_REFRESH_QUIET + Duration::from_millis(300));
        }
        client.disconnect();
        stop.store(true, Ordering::SeqCst);
        server.join().unwrap()
    }

    #[test]
    fn a_hidden_client_requests_no_updates() {
        let seen = run_hidden(false);
        // At most the request that raced the hide; visible, 2.3 s sends 3 or more.
        assert!(
            seen.incremental_requests <= 1,
            "{} incremental requests while hidden",
            seen.incremental_requests
        );
    }

    #[test]
    fn showing_a_hidden_client_requests_one_full_refresh() {
        let hidden = run_hidden(false);
        let shown = run_hidden(true);
        assert_eq!(
            shown.full_requests,
            hidden.full_requests + 1,
            "exactly one full request after show"
        );
    }

    /// The race this guards: a hide queued behind input and a show sent right
    /// after it. Here both go through the shared state, so whatever the command
    /// channel holds, the newest call decides.
    #[test]
    fn a_hide_then_show_burst_ends_visible_and_requests_updates() {
        let (mut client, server, stop) = run_against_fake_server(false);
        for _ in 0..200 {
            // Fill the command channel; a full one rejects the rest.
            let _ = client.send_pointer(1, 1, 0);
        }
        let visibility = client.visibility();
        for _ in 0..50 {
            visibility.set(false);
            visibility.set(true);
        }
        assert!(visibility.is_visible());
        std::thread::sleep(Duration::from_millis(2300));
        client.disconnect();
        stop.store(true, Ordering::SeqCst);
        let seen = server.join().unwrap();
        // Visible, 2.3 s sends the first request and one a second after it.
        assert!(
            seen.incremental_requests >= 2,
            "{} incremental requests: the viewer was left hidden",
            seen.incremental_requests
        );
    }

    #[test]
    fn a_show_then_hide_burst_ends_hidden() {
        let (mut client, server, stop) = run_against_fake_server(false);
        let visibility = client.visibility();
        for _ in 0..50 {
            visibility.set(true);
            visibility.set(false);
        }
        assert!(!visibility.is_visible());
        std::thread::sleep(Duration::from_millis(2300));
        client.disconnect();
        stop.store(true, Ordering::SeqCst);
        let seen = server.join().unwrap();
        // At most the request that raced the first change.
        assert!(
            seen.incremental_requests <= 1,
            "{} incremental requests while hidden",
            seen.incremental_requests
        );
    }

    #[test]
    fn a_state_set_before_connecting_applies_from_the_first_request() {
        let (mut client, server, stop) =
            connect_fake_server_with(false, false, |client| client.visibility().set(false));
        std::thread::sleep(Duration::from_millis(2300));
        client.disconnect();
        stop.store(true, Ordering::SeqCst);
        let seen = server.join().unwrap();
        assert_eq!(
            seen.incremental_requests, 0,
            "a viewer hidden before connecting still asked for updates"
        );
    }

    #[test]
    fn a_hidden_client_still_handles_resize_and_disconnect() {
        let (mut client, server, stop) = run_against_fake_server(true);
        // The fake server announces its layout only on a client message that
        // arrives after its delay; a full request does that.
        std::thread::sleep(Duration::from_millis(400));
        client
            .send_command(VncClientCommand::RefreshScreen)
            .unwrap();
        std::thread::sleep(Duration::from_millis(300));
        client.visibility().set(false);
        std::thread::sleep(Duration::from_millis(100));
        client.set_desktop_size(1280, 720).unwrap();
        assert!(
            wait_for(&client, Duration::from_secs(5), |e| matches!(
                e,
                VncClientEvent::ResolutionChanged {
                    width: 1280,
                    height: 720
                }
            )),
            "resize while hidden did not complete"
        );
        client.disconnect();
        stop.store(true, Ordering::SeqCst);
        let seen = server.join().unwrap();
        assert_eq!(seen.sizes, vec![(1280, 720)]);
    }
}
