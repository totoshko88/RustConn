//! RDP session widget with FreeRDP integration
//!
//! This module provides the `EmbeddedRdpWidget` struct for RDP session management
//! within the GTK4 application.
//!
//! # Architecture
//!
//! Unlike VNC which uses a pure Rust client (`vnc-rs`) for true embedded rendering,
//! RDP sessions use FreeRDP subprocess (wlfreerdp/xfreerdp) which opens its own window.
//! The widget displays connection status and manages the FreeRDP process lifecycle.
//!
//! ## Why not true embedded RDP?
//!
//! True embedded RDP (rendering frames directly in our GTK widget) would require:
//! - A pure Rust RDP client like `ironrdp` (complex API, limited documentation)
//! - Or FreeRDP with custom frame capture (requires FreeRDP modifications)
//!
//! The current approach provides:
//! - Reliable RDP connections via mature FreeRDP
//! - Session management (start/stop/status)
//! - Automatic client detection (wlfreerdp, xfreerdp3, xfreerdp)
//! - Qt/Wayland warning suppression for better compatibility
//!
//! # Client Mode
//!
//! - **Embedded mode**: Uses wlfreerdp (preferred) - opens separate window but managed by widget
//! - **External mode**: Uses xfreerdp - explicit external window mode
//!
//! Both modes open FreeRDP in a separate window; the difference is in client selection
//! and user expectations.

pub mod buffer;
pub mod detect;
pub mod launcher;
pub mod thread;
pub mod types;
pub mod ui;

mod autotype;
pub(crate) mod cert;
mod clipboard;
// `pub(crate)` so the tabless external launcher (`crate::embedded`) can reuse the
// changed-certificate detection and dialog-body helpers instead of duplicating
// the banner patterns and thumbprint parsing. (#324)
pub(crate) mod connection;
mod drawing;
mod ephemeral_args;
pub mod file_dnd;
mod input;
mod polling_handlers;
mod resize;

// Re-export types for external use
use std::cell::{Cell, RefCell};
use std::process::Child;
use std::rc::Rc;

pub use buffer::CairoBackedBuffer;
pub use file_dnd::{FileDndCircuitBreaker, LocalFileInfo};
use gtk4::prelude::*;
use gtk4::{Box as GtkBox, Button, DrawingArea, Label, Orientation, ToggleButton, glib};
pub use launcher::SafeFreeRdpLauncher;
pub(crate) use launcher::{StderrLines, StdoutLines};
#[cfg(feature = "rdp-embedded")]
use rustconn_core::rdp_client::RdpClientCommand;
pub use thread::FreeRdpThread;
#[cfg(feature = "rdp-embedded")]
pub use thread::{ClipboardFileTransfer, FileDownloadState};
pub use types::{
    EmbeddedRdpError, EmbeddedSharedFolder, FreeRdpThreadState, RdpCommand, RdpConfig,
    RdpConnectionState, RdpEvent,
};
use types::{ErrorCallback, FallbackCallback, StateCallback};

use crate::i18n::i18n;

/// Error text reported when the server requires NLA and no password was given.
///
/// The session code matches it with
/// [`is_credentials_required_message`] to open the password dialog instead of
/// treating the attempt as failed; both live here so they cannot drift apart.
pub fn credentials_required_message() -> String {
    i18n("The server requires a password to sign in.")
}

/// Returns `true` when `msg` is [`credentials_required_message`].
pub fn is_credentials_required_message(msg: &str) -> bool {
    msg == credentials_required_message()
}

/// Error text for a sign-in the server refused for a wrong user name or password.
///
/// Worded by the connection's Server OS setting. On `Auto` it names the way out
/// for a KRdp server, whose `HYBRID_EX` regression returns the same status with
/// correct credentials (issue #366). The session code matches it with
/// [`is_invalid_credentials_message`] to ask for the password again.
pub fn invalid_credentials_message(server_os: rustconn_core::models::RdpServerOs) -> String {
    use rustconn_core::models::RdpServerOs;
    match server_os {
        RdpServerOs::Windows => {
            i18n("The user name or password is incorrect. Check them and try again.")
        }
        RdpServerOs::Auto => i18n(
            "The user name or password is incorrect. Check them and try again. If the server is KDE KRdp and they are correct, set Server OS to Linux in the connection's RDP settings or update KRdp to 6.7.90 or newer.",
        ),
        RdpServerOs::Linux => i18n(
            "Authentication failed: invalid username or password. If the credentials are correct and the server is a Linux RDP host (KDE KRdp, xrdp), this can instead be the server's NLA regression with FreeRDP 3.32 — update KRdp to 6.7.90 or newer, or set ExtSecurity=0 on the server (FreeRDP issue #13567).",
        ),
    }
}

/// Returns `true` when `msg` is an [`invalid_credentials_message`].
pub fn is_invalid_credentials_message(msg: &str) -> bool {
    rustconn_core::models::RdpServerOs::all()
        .iter()
        .any(|os| msg == invalid_credentials_message(*os))
}

/// Inter-character delay when autotyping a command into the Windows Run dialog.
///
/// Matches the previous scancode path (~30 ms/key) — slow enough that the
/// remote Run dialog registers every character reliably over a busy session.
#[cfg(feature = "rdp-embedded")]
const RUN_DIALOG_AUTOTYPE_DELAY_MS: u32 = 30;

/// Delay before the first character is autotyped into the Run dialog.
///
/// Win+R needs time to open the dialog before input is accepted; 300 ms is
/// comfortably above the ~200 ms a typical server takes to show it.
#[cfg(feature = "rdp-embedded")]
const RUN_DIALOG_OPEN_DELAY_MS: u32 = 300;

/// Pixel slack for treating a framebuffer and the drawing area as the same size.
///
/// Absorbs the ≤1 px even-rounding residual from [`round_rdp_desktop`] plus
/// sub-pixel scale-factor rounding. Applied loosely — device pixels in the
/// post-connect snap check, CSS pixels in the 1:1 blit — the exact unit is
/// immaterial at this magnitude.
const DESKTOP_MATCH_SLACK_PX: u32 = 4;

/// RDP desktop resolution ceiling in device pixels (matches the initial-connect
/// clamp). Stays under the MS-RDPEDISP 8192 px hard limit: a server rejects a
/// `DISPLAYCONTROL_MONITOR_LAYOUT` whose width or height exceeds 8192.
#[cfg(feature = "rdp-embedded")]
const RDP_MAX_DESKTOP_W: u32 = 7680;
/// Height counterpart of [`RDP_MAX_DESKTOP_W`].
#[cfg(feature = "rdp-embedded")]
const RDP_MAX_DESKTOP_H: u32 = 4320;

/// Rounds a measured device-pixel desktop size into a valid RDP resize request.
///
/// Both dimensions are forced even and clamped to [`RDP_MAX_DESKTOP_W`] ×
/// [`RDP_MAX_DESKTOP_H`]. MS-RDPEDISP mandates an even width; an even height is
/// a safe superset that keeps RemoteFX/H.264 tiling artifact-free — the old
/// "multiple of 4" rule was over-conservative and cost up to 3 px of edge.
/// Callers must still reject a sub-640×480 result (widget mid-layout).
#[cfg(feature = "rdp-embedded")]
const fn round_rdp_desktop(width: u32, height: u32) -> (u32, u32) {
    let w = width & !1;
    let h = height & !1;
    (
        if w > RDP_MAX_DESKTOP_W {
            RDP_MAX_DESKTOP_W
        } else {
            w
        },
        if h > RDP_MAX_DESKTOP_H {
            RDP_MAX_DESKTOP_H
        } else {
            h
        },
    )
}

/// Converts an effective display scale (e.g. `2.0`) into the RDP desktop scale
/// factor percentage (e.g. `200`) forwarded to the server in a Display Control
/// monitor layout. Mirrors the initial-connect computation so a dynamic resize
/// keeps the same server-side DPI the user selected.
///
/// With `Display Scale = Auto` the effective scale is `1.0`, so this returns
/// `100` and the remote renders at native 100% on the logical-sized desktop.
#[cfg(feature = "rdp-embedded")]
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "effective scale is a small positive multiplier; the percentage fits u32"
)]
fn rdp_scale_percent(effective_scale: f64) -> u32 {
    (effective_scale * 100.0) as u32
}

/// Returns the real (possibly fractional) display scale for a widget.
///
/// On GTK 4.12+ / Wayland with fractional scaling (e.g. 125%), the integer
/// `Widget::scale_factor()` rounds up (returns 2), hiding the real 1.25.
/// This helper reads `Surface::scale()` which returns the true `f64` value,
/// falling back to the integer `scale_factor()` when the surface is unavailable
/// (widget not yet mapped, X11 without fractional support).
///
/// The returned value is what the **compositor** multiplies the window by.
/// Passing it to `DisplayScaleOverride::resolved_scale()` enables "Smart Auto"
/// to detect fractional scaling and match device pixels for sharp rendering.
#[cfg(feature = "rdp-embedded")]
fn widget_fractional_scale(widget: &impl gtk4::prelude::WidgetExt) -> f64 {
    use gtk4::prelude::NativeExt;

    // Try the GTK 4.12+ Surface::scale() for the real fractional value.
    if let Some(native) = widget.native()
        && let Some(surface) = native.surface()
    {
        let s = surface.scale();
        if s > 0.0 {
            return s;
        }
    }

    // Fallback: integer scale_factor (1 or 2 on most systems).
    f64::from(widget.scale_factor())
}

/// Launches `command` through the Windows Run dialog, layout-independently.
///
/// Opens Run with the Win+R scancode hotkey, types `command` via Unicode
/// autotype (`TS_UNICODE_KEYBOARD_EVENT`, immune to the remote keyboard layout
/// — issue #184), then presses Enter. The three commands are processed in order
/// by the client's single command loop.
///
/// # Errors
/// Returns `SendError` if the IronRDP command channel is closed.
#[cfg(feature = "rdp-embedded")]
fn send_run_dialog_command(
    sender: &tokio::sync::mpsc::UnboundedSender<RdpClientCommand>,
    command: &str,
) -> Result<(), tokio::sync::mpsc::error::SendError<RdpClientCommand>> {
    sender.send(RdpClientCommand::SendKeySequence {
        keys: rustconn_core::build_open_run_dialog(),
    })?;
    sender.send(RdpClientCommand::AutotypeText {
        text: command.to_string(),
        inter_char_delay_ms: RUN_DIALOG_AUTOTYPE_DELAY_MS,
        initial_delay_ms: RUN_DIALOG_OPEN_DELAY_MS,
    })?;
    sender.send(RdpClientCommand::SendKeySequence {
        keys: rustconn_core::build_enter_sequence(),
    })
}

/// Invokes a callback stored in a `RefCell<Option<T>>` using the take-invoke-restore
/// pattern. This prevents `BorrowMutError` panics when the callback re-enters and
/// borrows the same cell.
fn with_callback<T>(cell: &RefCell<Option<T>>, f: impl FnOnce(&T)) {
    let cb = cell.borrow_mut().take();
    if let Some(ref callback) = cb {
        f(callback);
        *cell.borrow_mut() = cb;
    }
}

/// Embedded RDP widget using Wayland subsurface
///
/// This widget provides native RDP session embedding within GTK4 applications.
/// It uses a `DrawingArea` for rendering and integrates with FreeRDP for
/// protocol handling.
///
/// # Features
///
/// - Native Wayland subsurface integration
/// - FreeRDP frame capture via EndPaint callback
/// - Keyboard and mouse input forwarding
/// - Dynamic resolution changes on resize
/// - Automatic fallback to external xfreerdp
///
/// # Example
///
/// ```ignore
/// use crate::embedded_rdp::{EmbeddedRdpWidget, RdpConfig};
///
/// let widget = EmbeddedRdpWidget::new();
///
/// // Configure connection
/// let config = RdpConfig::new("192.168.1.100")
///     .with_username("admin")
///     .with_resolution(1920, 1080);
///
/// // Connect
/// widget.connect(&config)?;
/// ```
pub struct EmbeddedRdpWidget {
    /// Main container widget
    container: GtkBox,
    /// Toolbar with Ctrl+Alt+Del button
    toolbar: GtkBox,
    /// Floating toolbar controller shared by pointer, touch, and keyboard paths
    toolbar_auto_hide: Rc<crate::embedded_toolbar_overflow::ToolbarAutoHide>,
    /// Status label for reconnect indicator
    status_label: Label,
    /// Copy button
    copy_button: Button,
    /// Paste button
    paste_button: Button,
    /// Ctrl+Alt+Del button
    ctrl_alt_del_button: Button,
    /// Autotype dropdown (input buttons are disabled while View Only is on)
    autotype_button: gtk4::MenuButton,
    /// Separator between buttons
    separator: gtk4::Separator,
    /// Drawing area for rendering RDP frames
    drawing_area: DrawingArea,
    /// Persistent Cairo-backed pixel buffer for zero-copy rendering.
    /// Used by IronRDP embedded mode to avoid 33MB copies per frame at 4K.
    cairo_buffer: Rc<RefCell<CairoBackedBuffer>>,
    /// Current connection state
    state: Rc<RefCell<RdpConnectionState>>,
    /// Whether the frame on screen may no longer reflect the server.
    ///
    /// Set when the machine resumes from sleep: the socket is very likely dead,
    /// but the kernel has not confirmed it yet, so the picture is *stale*
    /// rather than wrong. Drawn dimmed so a frozen desktop cannot be mistaken
    /// for a live one, and cleared by the next frame that arrives (issue #248).
    stale: Rc<Cell<bool>>,
    /// Current configuration
    config: Rc<RefCell<Option<RdpConfig>>>,
    /// FreeRDP child process (for external mode)
    process: Rc<RefCell<Option<Child>>>,
    /// Accumulated stderr lines from the external FreeRDP process (for error classification)
    stderr_lines: Rc<RefCell<Option<StderrLines>>>,
    /// Accumulated stdout lines from the external FreeRDP process (for certificate prompt detection)
    stdout_lines: Rc<RefCell<Option<StdoutLines>>>,
    /// FreeRDP thread wrapper for embedded mode
    freerdp_thread: Rc<RefCell<Option<FreeRdpThread>>>,
    /// IronRDP command sender for embedded mode
    #[cfg(feature = "rdp-embedded")]
    ironrdp_command_tx: Rc<RefCell<Option<tokio::sync::mpsc::UnboundedSender<RdpClientCommand>>>>,
    /// Whether using embedded mode (wlfreerdp) or external mode (xfreerdp)
    is_embedded: Rc<RefCell<bool>>,
    /// Whether using IronRDP (true) or FreeRDP (false) for embedded mode
    is_ironrdp: Rc<RefCell<bool>>,
    /// Current widget width
    width: Rc<RefCell<u32>>,
    /// Current widget height
    height: Rc<RefCell<u32>>,
    /// RDP server framebuffer width (for coordinate transformation)
    rdp_width: Rc<RefCell<u32>>,
    /// RDP server framebuffer height (for coordinate transformation)
    rdp_height: Rc<RefCell<u32>>,
    /// State change callback
    on_state_changed: Rc<RefCell<Option<StateCallback>>>,
    /// Error callback
    on_error: Rc<RefCell<Option<ErrorCallback>>>,
    /// Fallback notification callback
    on_fallback: Rc<RefCell<Option<FallbackCallback>>>,
    /// Explicit consent callback for legacy Standard RDP Security.
    on_legacy_security_required:
        Rc<RefCell<Option<super::embedded_rdp::types::LegacySecurityCallback>>>,
    /// Certificate changed callback — shown as a dialog instead of a toast
    on_cert_changed: Rc<RefCell<Option<super::embedded_rdp::types::CertChangedCallback>>>,
    /// Reconnect callback
    on_reconnect: Rc<RefCell<Option<Box<dyn Fn() + 'static>>>>,
    /// View Only callback — fired whenever the toggle changes the live session's
    /// read-only mode, so the host can mirror it (e.g. the tab's eye marker).
    on_view_only_changed: Rc<RefCell<Option<Box<dyn Fn(bool) + 'static>>>>,
    /// Reconnect banner (shown when disconnected, at bottom of container)
    reconnect_banner: GtkBox,
    /// Label inside the reconnect banner, so its wording can state the reason.
    reconnect_label: Label,
    /// Reconnect button inside the banner
    reconnect_button: Button,
    /// Reconnect timer source ID for debounced resize reconnect
    reconnect_timer: Rc<RefCell<Option<glib::SourceId>>>,
    /// Automatic reconnection attempts made since the connection dropped; `0`
    /// while none is under way. Lives on the widget because every attempt is a
    /// fresh `connect()` with a fresh polling loop.
    auto_reconnect_attempt: Rc<Cell<u32>>,
    /// The pending automatic reconnection attempt, cancelled by a manual
    /// reconnect or a disconnect.
    auto_reconnect_timer: Rc<RefCell<Option<glib::SourceId>>>,
    /// Shared folders the server has refused, by share name. Every reconnect
    /// (on resize, the xrdp fallback, an automatic reconnection) announces the
    /// folders again, so this keeps the notice to once per tab (issue #407).
    #[cfg(feature = "rdp-embedded")]
    refused_shared_folders: Rc<RefCell<std::collections::HashSet<String>>>,
    /// Where Windows key combinations go while this viewer has focus
    /// (`RdpConfig::keyboard_hook`); read by the notebook on every focus
    /// change, so it may be set after the tab exists.
    keyboard_hook: Rc<Cell<Option<rustconn_core::models::RdpKeyboardHook>>>,
    /// View-only mode: while set, keyboard and pointer input are suppressed so
    /// the operator can observe without touching the remote session (the
    /// embedded VNC toolbar carries the same toggle).
    view_only: Rc<Cell<bool>>,
    /// "View Only" toggle in the session toolbar
    view_only_button: ToggleButton,
    /// Releases any keys/mouse buttons currently held by the operator (set by the
    /// input handlers), so turning View Only on mid-press doesn't leave them stuck
    /// down on the remote session.
    release_held_input: Rc<RefCell<Option<Box<dyn Fn() + 'static>>>>,
    /// Remote clipboard text (received from server via CLIPRDR)
    remote_clipboard_text: Rc<RefCell<Option<String>>>,
    /// Available clipboard formats from server
    remote_clipboard_formats: Rc<RefCell<Vec<rustconn_core::ClipboardFormatInfo>>>,
    /// Audio player for RDP audio redirection
    #[cfg(feature = "rdp-audio")]
    audio_player: Rc<RefCell<Option<crate::audio::RdpAudioPlayer>>>,
    /// Clipboard file transfer state
    #[cfg(feature = "rdp-embedded")]
    file_transfer: Rc<RefCell<ClipboardFileTransfer>>,
    /// Save Files button (shown when files available on remote clipboard)
    #[cfg(feature = "rdp-embedded")]
    save_files_button: Button,
    /// Connection generation counter to track stale callbacks
    /// Incremented on each connect() call to invalidate old polling loops
    connection_generation: Rc<RefCell<u64>>,
    /// Unique widget ID for debugging
    widget_id: u64,
    /// Signal handler ID for the drawing area resize handler
    resize_handler_id: Rc<RefCell<Option<glib::SignalHandlerId>>>,
    /// CSS (logical) widget size at the last dynamic-resolution request.
    ///
    /// Guards against a resize feedback loop: a resolution change can nudge the
    /// widget's allocation by a few px (toolbar reflow / tab re-measure), which
    /// would otherwise re-trigger a request. A new request is only sent when the
    /// logical size moved beyond a threshold from this reference. `None` until
    /// the first request.
    last_resize_request_css: Rc<RefCell<Option<(u32, u32)>>>,
    /// Live `changed` subscription on the local clipboard (Phase 3), if any.
    ///
    /// Not feature-gated: `disconnect` has to clear it on every teardown path,
    /// including `Drop`, and that method is compiled in every configuration
    /// (issue #261).
    clipboard_monitor: connection::ClipboardMonitorSlot,
    /// Flag to suppress clipboard change events when we set the clipboard
    /// ourselves (Copy button or Phase 2 auto-sync), preventing feedback loops.
    clipboard_sync_suppressed: Rc<RefCell<bool>>,
    /// True while a file drag-and-drop offer is outstanding, i.e. between the
    /// drop and the server either pulling the file or the offer timing out.
    ///
    /// CLIPRDR keeps a single current clipboard offer, so the local-clipboard
    /// text-sync must not announce text while this is set — a text announce
    /// replaces the file offer and the server then asks for text instead of the
    /// file descriptor, so the transfer silently never happens. Cleared when the
    /// server requests the file contents (offer consumed) or by a safety timeout,
    /// so a drop cannot disable text sync for the rest of the session.
    file_offer_active: Rc<Cell<bool>>,
    /// Mouse jiggler timer source ID (sends periodic mouse moves to prevent idle disconnect)
    jiggler_timer: Rc<RefCell<Option<glib::SourceId>>>,
    /// Circuit breaker for file drag-and-drop (auto-disables after repeated failures)
    file_dnd_circuit_breaker: Rc<RefCell<file_dnd::FileDndCircuitBreaker>>,
    /// Toast overlay for file DnD notifications (set via `set_toast_overlay`)
    toast_overlay: Rc<RefCell<Option<libadwaita::ToastOverlay>>>,
    /// Scripts dropdown button (kept for dynamic menu updates with user snippets)
    scripts_button: gtk4::MenuButton,
    /// Windows-admin-tools dropdown button, hidden for a Linux server (issue #366)
    quick_actions_button: gtk4::MenuButton,
}

/// String extraction for xgettext — labels defined in `rustconn-core` as
/// `&'static str` constants that are passed to `i18n()` at runtime.
/// xgettext cannot extract them from the loop, so we list them here as literals.
/// This function is never called; it exists solely for `po/update-pot.sh`.
#[expect(
    unreachable_code,
    reason = "kept alive for GTK widget lifecycle / future API exposure"
)]
fn _extract_builtin_labels() {
    return;
    // Quick Actions labels
    i18n("Task Manager");
    i18n("Settings");
    i18n("Registry Editor");
    i18n("Device Manager");
    i18n("Event Viewer");
    i18n("Services");
    i18n("Disk Management");
    i18n("Resource Monitor");
    i18n("Computer Management");
    // RdpServerOs display names (defined in rustconn-core, issue #366)
    i18n("Auto (Windows tools shown)");
    i18n("Windows");
    i18n("Linux (hide Windows tools)");
    // ScriptDelivery display names (defined in rustconn-core)
    i18n("Auto");
    i18n("Clipboard (fast)");
    i18n("Autotype (reliable)");
    // Shell Launchers section header
    i18n("Shell Launchers");
    // Scripts section header
    i18n("Scripts");
    // Shell launcher labels
    i18n("PowerShell (Admin)");
    i18n("CMD (Admin)");
}

/// Shared handles the mouse jiggler needs to inject keep-alive input on a timer.
///
/// Bundled into one cloneable struct so the jiggler can be armed from both
/// [`EmbeddedRdpWidget::set_state`] **and** the connection-established event
/// handlers in [`connection`], which set the state directly and never route
/// through `set_state`. That gap is why #185 stayed broken even after the
/// keystroke fix: the timer was only ever armed from `set_state`, which embedded
/// mode skips on connect, so `start_jiggler` was never reached.
///
/// [`connection`]: self::connection
// ponytail: 7 shared Rc handles bundled rather than passed individually; if the
// jiggler ever grows real state, promote this into a proper controller object.
#[derive(Clone)]
struct JigglerHandles {
    timer: Rc<RefCell<Option<glib::SourceId>>>,
    state: Rc<RefCell<RdpConnectionState>>,
    is_ironrdp: Rc<RefCell<bool>>,
    #[cfg(feature = "rdp-embedded")]
    ironrdp_tx: Rc<RefCell<Option<tokio::sync::mpsc::UnboundedSender<RdpClientCommand>>>>,
    freerdp_thread: Rc<RefCell<Option<FreeRdpThread>>>,
    rdp_width: Rc<RefCell<u32>>,
    rdp_height: Rc<RefCell<u32>>,
}

impl JigglerHandles {
    /// Arms the mouse-jiggler timer, replacing any timer already running.
    ///
    /// Sends a tiny ±1px mouse move **and** a no-op Scroll Lock keystroke every
    /// `interval_secs` seconds (clamped to 10–600). The keystroke is required
    /// because Windows does not reset its workstation lock / screensaver timer
    /// on RDP-injected pointer motion alone ([#185]); Scroll Lock is
    /// layout-independent, produces no character, and a make/break/make/break
    /// sequence leaves the remote toggle state untouched.
    ///
    /// [#185]: https://github.com/totoshko88/RustConn/issues/185
    fn start(&self, interval_secs: u32) {
        self.stop();

        let interval = interval_secs.clamp(10, 600);
        let state = self.state.clone();
        let is_ironrdp = self.is_ironrdp.clone();
        #[cfg(feature = "rdp-embedded")]
        let ironrdp_tx = self.ironrdp_tx.clone();
        let freerdp_thread = self.freerdp_thread.clone();
        let rdp_width = self.rdp_width.clone();
        let rdp_height = self.rdp_height.clone();
        // Toggle between +1 and -1 so the cursor oscillates in place
        let jiggle_toggle = Rc::new(std::cell::Cell::new(false));

        let source_id = glib::timeout_add_seconds_local(interval, move || {
            // GDK keyval 0xFF14 / scancode 0x46 (set 1) are layout-independent.
            const SCROLL_LOCK_KEYVAL: u32 = 0xFF14;

            if *state.borrow() != RdpConnectionState::Connected {
                return glib::ControlFlow::Break;
            }

            // Use center as a safe reference point but only move ±1px
            let cx = *rdp_width.borrow() / 2;
            let cy = *rdp_height.borrow() / 2;
            let toggle = jiggle_toggle.get();
            jiggle_toggle.set(!toggle);
            let offset: i32 = if toggle { 1 } else { -1 };

            let using_ironrdp = *is_ironrdp.borrow();
            if using_ironrdp {
                #[cfg(feature = "rdp-embedded")]
                if let Some(ref tx) = *ironrdp_tx.borrow() {
                    const SCROLL_LOCK_SCANCODE: u16 = 0x46;
                    let _ = tx.send(RdpClientCommand::PointerEvent {
                        x: (cx as i32 + offset).max(0) as u16,
                        y: cy as u16,
                        buttons: 0,
                    });
                    for pressed in [true, false, true, false] {
                        let _ = tx.send(RdpClientCommand::KeyEvent {
                            scancode: SCROLL_LOCK_SCANCODE,
                            pressed,
                            extended: false,
                        });
                    }
                }
            } else if let Some(ref thread) = *freerdp_thread.borrow() {
                let _ = thread.send_command(RdpCommand::MouseEvent {
                    x: cx as i32 + offset,
                    y: cy as i32,
                    button: 0,
                    pressed: false,
                });
                for pressed in [true, false, true, false] {
                    let _ = thread.send_command(RdpCommand::KeyEvent {
                        keyval: SCROLL_LOCK_KEYVAL,
                        pressed,
                    });
                }
            }

            tracing::trace!("Mouse jiggler tick");
            glib::ControlFlow::Continue
        });

        *self.timer.borrow_mut() = Some(source_id);
        tracing::debug!(interval_secs = interval, "Mouse jiggler started");
    }

    /// Stops the mouse-jiggler timer if one is running.
    fn stop(&self) {
        if let Some(source_id) = self.timer.borrow_mut().take() {
            source_id.remove();
            tracing::debug!("Mouse jiggler stopped");
        }
    }
}

impl EmbeddedRdpWidget {
    /// Creates a new embedded RDP widget
    #[must_use]
    pub fn new() -> Self {
        let container = GtkBox::new(Orientation::Vertical, 0);
        container.set_hexpand(true);
        container.set_vexpand(true);

        // Create toolbar with clipboard and Ctrl+Alt+Del buttons (right-aligned like VNC)
        let toolbar = GtkBox::new(Orientation::Horizontal, 4);
        toolbar.add_css_class("embedded-toolbar");
        toolbar.set_margin_start(6);
        toolbar.set_margin_end(6);
        toolbar.set_margin_top(6);
        toolbar.set_margin_bottom(6);
        // Hug the buttons: a full-width toolbar ate clicks across the whole
        // top edge of the remote desktop, and the fit-resolution button now
        // sits with the rest of them instead of alone in the left corner.
        toolbar.set_halign(gtk4::Align::End);

        // Fit-resolution button — left-aligned. Re-requests the RDP resolution
        // to match the current window size (same effect as resizing the window),
        // covering servers without dynamic resolution where the session did not
        // fill the window after connecting.
        let fit_resolution_button = Button::from_icon_name("video-display-symbolic");
        fit_resolution_button.add_css_class("flat");
        fit_resolution_button.set_tooltip_text(Some(&i18n("Fit resolution to window")));
        fit_resolution_button.update_property(&[gtk4::accessible::Property::Label(&i18n(
            "Fit resolution to window",
        ))]);
        toolbar.append(&fit_resolution_button);

        // Expanding spacer pushes the remaining buttons to the right edge
        let toolbar_spacer = GtkBox::new(Orientation::Horizontal, 0);
        toolbar_spacer.set_hexpand(true);
        toolbar.append(&toolbar_spacer);

        // Status label for reconnect indicator (hidden by default)
        let status_label = Label::new(None);
        status_label.set_visible(false);
        status_label.set_margin_end(12);
        status_label.add_css_class("dim-label");
        toolbar.append(&status_label);

        // Copy button - copies remote clipboard to local (enabled when data available)
        let copy_button = Button::with_label(&i18n("Copy"));
        copy_button.set_tooltip_text(Some(&i18n(
            "Copy remote clipboard to local (waiting for remote data…)",
        )));
        copy_button.set_sensitive(false); // Disabled until we receive clipboard data
        toolbar.append(&copy_button);

        // Paste button - pastes from local clipboard to remote
        let paste_button = Button::with_label(&i18n("Paste"));
        paste_button.set_tooltip_text(Some(&i18n("Paste from local clipboard to remote session")));
        toolbar.append(&paste_button);

        // Autotype dropdown — consolidates "Type Clipboard" and "Type Text…" (GNOME HIG)
        let autotype_button = gtk4::MenuButton::new();
        autotype_button.set_label(&i18n("Autotype"));
        autotype_button.set_tooltip_text(Some(&i18n(
            "Send text as keystrokes (bypasses paste restrictions)",
        )));
        autotype_button.add_css_class("flat");
        autotype_button.update_property(&[gtk4::accessible::Property::Label(&i18n("Autotype"))]);
        {
            let menu = gtk4::gio::Menu::new();
            menu.append(
                Some(&i18n("Type Clipboard")),
                Some("rdp-autotype.type-clipboard"),
            );
            menu.append(Some(&i18n("Type Text…")), Some("rdp-autotype.type-text"));
            autotype_button.set_menu_model(Some(&menu));
        }
        toolbar.append(&autotype_button);

        // View-only toggle — while active this viewer only observes the remote
        // session: keyboard, mouse and wheel input are suppressed, so the
        // operator can watch without touching the session (the embedded VNC
        // toolbar carries the same toggle).
        let view_only_button = ToggleButton::with_label(&i18n("View Only"));
        view_only_button.add_css_class("flat");
        view_only_button.add_css_class("accent");
        view_only_button.set_tooltip_text(Some(&i18n(
            "Observe only: block all input to the remote session",
        )));
        view_only_button.update_property(&[gtk4::accessible::Property::Label(&i18n("View Only"))]);
        toolbar.append(&view_only_button);

        // Hidden buttons for autotype actions (signal handlers attached later)
        let type_clipboard_button = Button::new();
        type_clipboard_button.set_visible(false);
        let type_text_button = Button::new();
        type_text_button.set_visible(false);

        // Scripts dropdown menu — run PowerShell scripts via clipboard+paste
        let scripts_button = gtk4::MenuButton::new();
        scripts_button.set_icon_name("utilities-terminal-symbolic");
        scripts_button.set_tooltip_text(Some(&i18n("Run PowerShell script on remote")));
        scripts_button.add_css_class("flat");
        scripts_button.update_property(&[gtk4::accessible::Property::Label(&i18n(
            "Run script on remote",
        ))]);
        {
            // Initially empty; shell launchers + user snippets added via update_scripts_menu()
            let menu = gtk4::gio::Menu::new();
            scripts_button.set_menu_model(Some(&menu));
        }
        toolbar.append(&scripts_button);

        // Separator
        let separator = gtk4::Separator::new(Orientation::Vertical);
        separator.set_margin_start(6);
        separator.set_margin_end(6);
        toolbar.append(&separator);

        let ctrl_alt_del_button = Button::with_label(&i18n("Ctrl+Alt+Del"));
        // Flat + accent-coloured text (same pattern as the header Shell button),
        // not a filled `suggested-action` block: a solid blue button was the only
        // filled control in a row of flat buttons and read as the screen's primary
        // action, which Ctrl+Alt+Del is not. `.accent` tints just the label so it
        // still stands out as a special command without dominating the toolbar.
        ctrl_alt_del_button.add_css_class("flat");
        ctrl_alt_del_button.add_css_class("accent");
        ctrl_alt_del_button.set_tooltip_text(Some(&i18n("Send Ctrl+Alt+Del to remote session")));
        toolbar.append(&ctrl_alt_del_button);

        // Windows Admin quick actions dropdown menu
        let quick_actions_button = gtk4::MenuButton::new();
        quick_actions_button.set_icon_name("view-more-symbolic");
        quick_actions_button.set_tooltip_text(Some(&i18n("Windows admin tools")));
        quick_actions_button.add_css_class("flat");
        quick_actions_button.update_property(&[gtk4::accessible::Property::Label(&i18n(
            "Windows admin tools",
        ))]);
        {
            let menu = gtk4::gio::Menu::new();
            let mut current_group = rustconn_core::QUICK_ACTIONS.first().map_or(0, |a| a.group);
            let mut section = gtk4::gio::Menu::new();
            for action in rustconn_core::QUICK_ACTIONS {
                if action.group != current_group {
                    menu.append_section(None, &section);
                    section = gtk4::gio::Menu::new();
                    current_group = action.group;
                }
                section.append(
                    Some(&i18n(action.label)),
                    Some(&format!("rdp.{}", action.id)),
                );
            }
            menu.append_section(None, &section);
            quick_actions_button.set_menu_model(Some(&menu));
        }
        toolbar.append(&quick_actions_button);

        // Save Files button (shown when files available on remote clipboard)
        #[cfg(feature = "rdp-embedded")]
        let save_files_button = Button::with_label(&i18n("Save Files"));
        #[cfg(feature = "rdp-embedded")]
        {
            save_files_button.set_tooltip_text(Some(&i18n("Save files from remote clipboard")));
            save_files_button.set_visible(false); // Hidden until files available
            toolbar.append(&save_files_button);
        }

        // Hide toolbar initially (show when connected).
        // The toolbar is placed in a Revealer inside a GTK Overlay so it
        // floats over the DrawingArea without consuming vertical space. This
        // keeps the RDP resolution equal to the full widget size and avoids
        // proportion changes when the toolbar appears/disappears (issue #259).
        toolbar.set_visible(true); // visibility controlled by revealer, not the box
        let toolbar_revealer = gtk4::Revealer::new();
        // Crossfade avoids geometry changes during the transition — SlideDown
        // forces the overlay to re-clip on every animation frame, which
        // invalidates the DrawingArea beneath and causes expensive full
        // redraws of the RDP framebuffer during the reveal/hide animation.
        toolbar_revealer.set_transition_type(gtk4::RevealerTransitionType::Crossfade);
        toolbar_revealer.set_transition_duration(150);
        toolbar_revealer.set_reveal_child(false);
        // Start non-targetable: the revealer is an overlay child and must not
        // capture input when the toolbar is hidden. ToolbarAutoHide flips this
        // to true when revealing and back to false when hiding.
        toolbar_revealer.set_can_target(false);
        toolbar_revealer.set_valign(gtk4::Align::Start);
        // Hug the toolbar instead of stretching: an expanding revealer made
        // the revealed bar span the full viewer width, and its background
        // swallowed clicks over the whole strip. Right-aligned, where the
        // toolbar's own buttons sit.
        toolbar_revealer.set_hexpand(false);
        toolbar_revealer.set_halign(gtk4::Align::End);
        // The background class goes on the toolbar itself (the revealer's child),
        // not the revealer — so no visible background remains when the toolbar is hidden.
        toolbar.add_css_class("rdp-toolbar-overlay");
        toolbar_revealer.set_child(Some(&toolbar));

        let drawing_area = DrawingArea::new();
        drawing_area.set_hexpand(true);
        drawing_area.set_vexpand(true);

        // Overlay: drawing_area fills the space, toolbar floats on top
        let overlay = gtk4::Overlay::new();
        overlay.set_child(Some(&drawing_area));
        overlay.add_overlay(&toolbar_revealer);
        overlay.set_hexpand(true);
        overlay.set_vexpand(true);

        container.append(&overlay);
        // Explicitly set content size to 0 so the DrawingArea does not report
        // a natural size based on the RDP framebuffer dimensions. Without this,
        // AdwTabOverview warns "exceeds AdwApplicationWindow size" because it
        // measures the child's natural size for thumbnail generation.
        drawing_area.set_content_width(0);
        drawing_area.set_content_height(0);
        // Don't set fixed content size - let the widget expand to fill available space
        // The actual RDP resolution will be set when connect() is called
        drawing_area.set_can_focus(true);
        drawing_area.set_focusable(true);

        // Adaptive toolbar overflow: fold the secondary actions into a "⋯"
        // popover on narrow panels/windows, keeping Fit resolution and
        // Ctrl+Alt+Del directly visible. Existing widgets are reparented, so
        // their handlers (wired below) stay bound.
        {
            let mut secondary: Vec<gtk4::Widget> = vec![
                copy_button.clone().upcast(),
                paste_button.clone().upcast(),
                autotype_button.clone().upcast(),
                scripts_button.clone().upcast(),
                quick_actions_button.clone().upcast(),
            ];
            #[cfg(feature = "rdp-embedded")]
            secondary.push(save_files_button.clone().upcast());
            crate::embedded_toolbar_overflow::ToolbarOverflow::new(&toolbar, secondary)
                .attach(&drawing_area);
        }

        let toolbar_auto_hide = crate::embedded_toolbar_overflow::ToolbarAutoHide::attach(
            &overlay,
            &toolbar,
            &toolbar_revealer,
        );

        // Reconnect banner (shown when disconnected, at bottom like VTE sessions)
        let reconnect_banner = GtkBox::new(Orientation::Horizontal, 6);
        reconnect_banner.set_margin_start(12);
        reconnect_banner.set_margin_end(12);
        reconnect_banner.set_margin_top(6);
        reconnect_banner.set_margin_bottom(6);
        reconnect_banner.set_halign(gtk4::Align::Center);
        reconnect_banner.set_widget_name("reconnect-banner");
        reconnect_banner.set_visible(false);

        let reconnect_label = Label::new(Some(&i18n("Session disconnected")));
        reconnect_label.add_css_class("dim-label");

        let reconnect_button = Button::with_label(&i18n("Reconnect"));
        reconnect_button.add_css_class("suggested-action");
        reconnect_button.set_tooltip_text(Some(&i18n("Reconnect to this session")));

        reconnect_banner.append(&reconnect_label);
        reconnect_banner.append(&reconnect_button);

        container.append(&reconnect_banner);

        let cairo_buffer = Rc::new(RefCell::new(CairoBackedBuffer::new(1280, 720)));
        let state = Rc::new(RefCell::new(RdpConnectionState::Disconnected));
        let width = Rc::new(RefCell::new(1280u32));
        let height = Rc::new(RefCell::new(720u32));
        let rdp_width = Rc::new(RefCell::new(1280u32));
        let rdp_height = Rc::new(RefCell::new(720u32));
        let is_embedded = Rc::new(RefCell::new(false));
        let is_ironrdp = Rc::new(RefCell::new(false));

        #[cfg(feature = "rdp-embedded")]
        let ironrdp_command_tx: Rc<
            RefCell<Option<tokio::sync::mpsc::UnboundedSender<RdpClientCommand>>>,
        > = Rc::new(RefCell::new(None));

        let stale_frame = Rc::new(Cell::new(false));

        let widget = Self {
            container,
            toolbar,
            toolbar_auto_hide,
            status_label,
            copy_button: copy_button.clone(),
            paste_button: paste_button.clone(),
            ctrl_alt_del_button: ctrl_alt_del_button.clone(),
            autotype_button: autotype_button.clone(),
            separator,
            drawing_area,
            cairo_buffer,
            state,
            stale: stale_frame,
            config: Rc::new(RefCell::new(None)),
            process: Rc::new(RefCell::new(None)),
            stderr_lines: Rc::new(RefCell::new(None)),
            stdout_lines: Rc::new(RefCell::new(None)),
            freerdp_thread: Rc::new(RefCell::new(None)),
            #[cfg(feature = "rdp-embedded")]
            ironrdp_command_tx,
            is_embedded,
            is_ironrdp,
            width,
            height,
            rdp_width,
            rdp_height,
            on_state_changed: Rc::new(RefCell::new(None)),
            on_error: Rc::new(RefCell::new(None)),
            on_fallback: Rc::new(RefCell::new(None)),
            on_legacy_security_required: Rc::new(RefCell::new(None)),
            on_cert_changed: Rc::new(RefCell::new(None)),
            on_reconnect: Rc::new(RefCell::new(None)),
            on_view_only_changed: Rc::new(RefCell::new(None)),
            reconnect_banner,
            reconnect_label,
            reconnect_button,
            reconnect_timer: Rc::new(RefCell::new(None)),
            auto_reconnect_attempt: Rc::new(Cell::new(0)),
            auto_reconnect_timer: Rc::new(RefCell::new(None)),
            #[cfg(feature = "rdp-embedded")]
            refused_shared_folders: Rc::new(RefCell::new(std::collections::HashSet::new())),
            keyboard_hook: Rc::new(Cell::new(None)),
            view_only: Rc::new(Cell::new(false)),
            view_only_button: view_only_button.clone(),
            release_held_input: Rc::new(RefCell::new(None)),
            remote_clipboard_text: Rc::new(RefCell::new(None)),
            remote_clipboard_formats: Rc::new(RefCell::new(Vec::new())),
            #[cfg(feature = "rdp-audio")]
            audio_player: Rc::new(RefCell::new(None)),
            #[cfg(feature = "rdp-embedded")]
            file_transfer: Rc::new(RefCell::new(ClipboardFileTransfer::new())),
            #[cfg(feature = "rdp-embedded")]
            save_files_button: save_files_button.clone(),
            connection_generation: Rc::new(RefCell::new(0)),
            widget_id: {
                use std::sync::atomic::{AtomicU64, Ordering};
                static WIDGET_COUNTER: AtomicU64 = AtomicU64::new(1);
                WIDGET_COUNTER.fetch_add(1, Ordering::SeqCst)
            },
            resize_handler_id: Rc::new(RefCell::new(None)),
            last_resize_request_css: Rc::new(RefCell::new(None)),
            clipboard_monitor: Rc::new(RefCell::new(None)),
            clipboard_sync_suppressed: Rc::new(RefCell::new(false)),
            file_offer_active: Rc::new(Cell::new(false)),
            jiggler_timer: Rc::new(RefCell::new(None)),
            file_dnd_circuit_breaker: Rc::new(RefCell::new(file_dnd::FileDndCircuitBreaker::new())),
            toast_overlay: Rc::new(RefCell::new(None)),
            scripts_button: scripts_button.clone(),
            quick_actions_button: quick_actions_button.clone(),
        };

        widget.setup_drawing();
        widget.setup_input_handlers();
        widget.setup_resize_handler();
        widget.setup_fit_resolution_button(&fit_resolution_button);
        widget.setup_clipboard_buttons(&copy_button, &paste_button);
        widget.setup_ctrl_alt_del_button(&ctrl_alt_del_button);
        #[cfg(feature = "rdp-embedded")]
        widget.setup_autotype_clipboard_button(&type_clipboard_button);
        #[cfg(feature = "rdp-embedded")]
        widget.setup_autotype_dialog_button(&type_text_button);
        widget.setup_autotype_actions(&type_clipboard_button, &type_text_button);
        widget.setup_view_only_button(&view_only_button);
        widget.setup_quick_actions();
        widget.setup_script_actions();
        widget.setup_reconnect_button();
        widget.setup_visibility_handler();
        #[cfg(feature = "rdp-embedded")]
        widget.setup_save_files_button(&save_files_button);
        widget.setup_file_dnd();

        widget
    }

    /// Sets up file drag-and-drop on the RDP drawing area.
    ///
    /// When files are dropped, they are announced to the RDP server via the
    /// CLIPRDR file clipboard channel. Includes circuit breaker logic that
    /// auto-disables after 3 consecutive failures with a toast notification.
    fn setup_file_dnd(&self) {
        #[cfg(feature = "rdp-embedded")]
        {
            let circuit_breaker = self.file_dnd_circuit_breaker.clone();
            let ironrdp_tx = self.ironrdp_command_tx.clone();
            let state = self.state.clone();
            let is_embedded = self.is_embedded.clone();
            let view_only = self.view_only.clone();
            let status_label = self.status_label.clone();
            let cb_for_callback = self.file_dnd_circuit_breaker.clone();
            let toast_overlay_ref = self.toast_overlay.clone();
            let config = self.config.clone();
            let file_offer_active = self.file_offer_active.clone();
            let file_transfer_for_dnd = self.file_transfer.clone();
            let toast_for_success = self.toast_overlay.clone();

            file_dnd::setup_rdp_file_drop_target(
                self.drawing_area.upcast_ref::<gtk4::Widget>(),
                circuit_breaker,
                toast_overlay_ref,
                move |files| {
                    let current_state = *state.borrow();
                    let embedded = *is_embedded.borrow();

                    // Dropping files announces them into the remote session — the
                    // operator's own input — so View Only suppresses it too.
                    if !types::input_allowed(embedded, current_state, view_only.get()) {
                        tracing::debug!(
                            protocol = "rdp",
                            ?current_state,
                            embedded,
                            "File DnD: not connected, not embedded, or view-only"
                        );
                        return;
                    }

                    // File transfer rides entirely on the CLIPRDR channel, and
                    // that channel is only registered when the connection has
                    // clipboard sharing on (see connection.rs `with_clipboard`).
                    // Dropping a file while it is off produced an announce with
                    // no channel to carry it — the drop was accepted and even
                    // reported "ready to paste", but nothing could ever happen.
                    // Refuse the drop up front and say why, instead of failing
                    // silently in the session loop.
                    let clipboard_on = config
                        .borrow()
                        .as_ref()
                        .is_some_and(|c| c.clipboard_direction.allows_local_to_remote());
                    if !clipboard_on {
                        tracing::info!(
                            protocol = "rdp",
                            "File DnD refused: clipboard sharing is disabled for this connection"
                        );
                        status_label.set_text(&crate::i18n::i18n(
                            "Enable clipboard sharing to send files to the remote session",
                        ));
                        status_label.set_visible(true);
                        let hide_label = status_label.clone();
                        glib::timeout_add_local_once(
                            std::time::Duration::from_secs(4),
                            move || {
                                hide_label.set_visible(false);
                            },
                        );
                        return;
                    }

                    if let Some(ref sender) = *ironrdp_tx.borrow() {
                        // Hand the file list to IronRDP's file-copy API. It both
                        // populates IronRDP's internal file list — without which
                        // it rejects the server's File Contents Request before our
                        // backend sees it — and sends the FileGroupDescriptorW
                        // FormatList itself, so we must not build or announce a
                        // competing one by hand. Doing that left IronRDP's list
                        // empty and the offer failed on the Windows side with
                        // "Unspecified error".
                        let paths: Vec<std::path::PathBuf> =
                            files.iter().map(|f| f.path.clone()).collect();
                        let infos: Vec<rustconn_core::rdp_client::ClipboardFileInfo> = files
                            .iter()
                            .enumerate()
                            .map(|(i, f)| {
                                rustconn_core::rdp_client::ClipboardFileInfo::new(
                                    f.name.clone(),
                                    f.size,
                                    f.attributes,
                                    f.last_modified,
                                    i as u32,
                                )
                            })
                            .collect();

                        // Mark the file offer outstanding so the local-clipboard
                        // text-sync does not replace it before the server pulls
                        // the file (CLIPRDR keeps a single current offer). Cleared
                        // when the server requests the contents, or by the safety
                        // timeout below so a drop cannot mute text sync forever.
                        file_offer_active.set(true);
                        let clear_offer = file_offer_active.clone();
                        let file_transfer_for_timeout = file_transfer_for_dnd.clone();
                        let ironrdp_tx_for_timeout = ironrdp_tx.clone();
                        // 30 s comfortably covers a server's request round-trip;
                        // past that, assume the offer went unclaimed and let text
                        // sync resume rather than stay muted for the session.
                        glib::timeout_add_local_once(
                            std::time::Duration::from_secs(30),
                            move || {
                                if clear_offer.replace(false) {
                                    tracing::debug!(
                                        protocol = "rdp",
                                        "File clipboard offer expired unclaimed; \
                                         re-enabling local clipboard text sync"
                                    );
                                    // A local change deferred while the offer
                                    // was outstanding has nothing left to wait
                                    // for either (issue #390, review finding:
                                    // DnD-postponed deferral has no trigger of
                                    // its own).
                                    polling_handlers::release_announce_hold(
                                        &file_transfer_for_timeout,
                                        &clear_offer,
                                        &ironrdp_tx_for_timeout,
                                    );
                                }
                            },
                        );

                        let _ = sender.send(RdpClientCommand::InitiateFileCopy {
                            paths,
                            files: infos,
                        });

                        cb_for_callback.borrow_mut().record_success();

                        // Say what actually happened and what to do next. RDP has
                        // no drag-to-desktop: a dropped file goes onto the remote
                        // *clipboard*, and the user must press Ctrl+V in the remote
                        // session to place it. Without this the drop looks like it
                        // did nothing (the file never appears on the remote desktop
                        // on its own).
                        let file_count = files.len().to_string();
                        let message = crate::i18n::i18n_f(
                            "{} file(s) copied to the remote clipboard — press Ctrl+V in the session to paste",
                            &[&file_count],
                        );

                        // A toast is the HIG-correct surface for the result of an
                        // action, and it is far harder to miss than the inline
                        // status line. Show it when the overlay is available; keep
                        // the status line as the fallback (and for the brief moment
                        // before the overlay is wired after the widget is parented).
                        if let Some(ref overlay) = *toast_for_success.borrow() {
                            let toast = crate::toast::plain_toast(&message);
                            toast.set_timeout(6);
                            overlay.add_toast(toast);
                        } else {
                            status_label.set_text(&message);
                            status_label.set_visible(true);
                            let hide_label = status_label.clone();
                            glib::timeout_add_local_once(
                                std::time::Duration::from_secs(6),
                                move || {
                                    hide_label.set_visible(false);
                                },
                            );
                        }

                        // "Queued", not "done": whether the format list actually
                        // reaches the server is decided in the session loop
                        // (handle_clipboard_copy), which logs the outcome. This
                        // line used to say "Announced …" unconditionally, which
                        // read as success even when the copy was dropped for a
                        // missing or not-yet-ready CLIPRDR channel.
                        tracing::info!(
                            protocol = "rdp",
                            file_count = files.len(),
                            "Queued file announce to RDP server via CLIPRDR (outcome logged by the session loop)"
                        );
                    } else {
                        tracing::warn!(
                            protocol = "rdp",
                            "File DnD: IronRDP command channel not available"
                        );
                        cb_for_callback
                            .borrow_mut()
                            .record_failure("Clipboard channel not ready");
                    }
                },
            );
        }
    }

    /// Returns a reference to the file DnD circuit breaker for external monitoring.
    #[must_use]
    pub fn file_dnd_circuit_breaker(&self) -> &Rc<RefCell<file_dnd::FileDndCircuitBreaker>> {
        &self.file_dnd_circuit_breaker
    }

    /// Sets the toast overlay for file DnD notifications.
    ///
    /// Should be called after the widget is added to the window hierarchy.
    /// The toast overlay is used to show "File drag disabled" messages when
    /// the circuit breaker trips.
    pub fn set_toast_overlay(&self, overlay: libadwaita::ToastOverlay) {
        *self.toast_overlay.borrow_mut() = Some(overlay);
    }

    /// Updates the Scripts dropdown menu with shell launchers and user-defined
    /// Windows-compatible snippets.
    ///
    /// Called after the widget is created, when the application state is available.
    /// Rebuilds the menu to include 4 shell launchers and user snippets that
    /// have `target == Windows` or `target == Any`.
    pub fn update_scripts_menu(&self, user_snippets: &[&rustconn_core::models::Snippet]) {
        use gtk4::gio;

        let menu = gio::Menu::new();

        // Shell Launchers section
        let launchers_section = gio::Menu::new();
        launchers_section.append(Some(&i18n("PowerShell")), Some("rdp-shell.powershell"));
        launchers_section.append(
            Some(&i18n("PowerShell (Admin)")),
            Some("rdp-shell.powershell-admin"),
        );
        launchers_section.append(Some(&i18n("CMD")), Some("rdp-shell.cmd"));
        launchers_section.append(Some(&i18n("CMD (Admin)")), Some("rdp-shell.cmd-admin"));
        menu.append_section(Some(&i18n("Shell Launchers")), &launchers_section);

        // User snippets section (only Windows-compatible ones)
        let windows_snippets: Vec<&rustconn_core::models::Snippet> = user_snippets
            .iter()
            .filter(|s| s.target.is_windows_compatible())
            .copied()
            .collect();

        if !windows_snippets.is_empty() {
            let user_section = gio::Menu::new();
            for snippet in &windows_snippets {
                user_section.append(
                    Some(&snippet.name),
                    Some(&format!("rdp-user-script.{}", snippet.id)),
                );
            }
            menu.append_section(Some(&i18n("Scripts")), &user_section);

            // Register actions for user snippets
            self.register_user_script_actions(&windows_snippets);
        }

        self.scripts_button.set_menu_model(Some(&menu));
    }

    /// Tailors the toolbar to the server OS (issue #366).
    ///
    /// The quick-actions menu launches Windows admin consoles (via `Win+R` and
    /// `compmgmt.msc`, `regedit`, …) and the Scripts menu offers PowerShell/CMD,
    /// all of which do nothing on a Linux RDP server (GNOME Remote Desktop,
    /// KRdp). When the connection says the server is Linux, both dropdowns are
    /// hidden; everything else on the toolbar — Copy/Paste, Ctrl+Alt+Del, Auto
    /// Type — works on any server and stays. `Auto`/`Windows` keep both shown,
    /// preserving today's behaviour.
    pub fn apply_server_os(&self, server_os: rustconn_core::models::RdpServerOs) {
        let show = server_os.shows_windows_tools();
        self.quick_actions_button.set_visible(show);
        self.scripts_button.set_visible(show);
    }

    /// Registers GIO actions for user-defined Windows snippets.
    ///
    /// Each snippet gets an action `rdp-user-script.<uuid>` that sends
    /// the snippet command via autotype (Unicode keyboard events) into
    /// the already-open shell, followed by Enter after 500ms.
    fn register_user_script_actions(&self, snippets: &[&rustconn_core::models::Snippet]) {
        use gtk4::gio;

        let action_group = gio::SimpleActionGroup::new();

        for snippet in snippets {
            let action_name = snippet.id.to_string();
            let action = gio::SimpleAction::new(&action_name, None);

            #[cfg(feature = "rdp-embedded")]
            {
                let tx = self.ironrdp_command_tx.clone();
                let script_text = snippet.command.clone();
                let snippet_name = snippet.name.clone();
                let status_label = self.status_label.clone();
                let config = self.config.clone();
                let snippet_delivery = snippet.delivery;

                // Boxed so the confirmation callback can own a handle to it. The
                // action closure is `Fn` and may fire repeatedly, so the send
                // path cannot simply be moved out of it.
                let send_script: Rc<dyn Fn()> = Rc::new(move || {
                    let Some(ref sender) = *tx.borrow() else {
                        return;
                    };

                    let use_clipboard = match snippet_delivery {
                        rustconn_core::models::ScriptDelivery::Clipboard => true,
                        rustconn_core::models::ScriptDelivery::Autotype => false,
                        rustconn_core::models::ScriptDelivery::Auto => config
                            .borrow()
                            .as_ref()
                            .is_none_or(|c| c.script_paste_via_clipboard),
                    };

                    if use_clipboard {
                        // Fast path: send via clipboard + Ctrl+V (instant)
                        if let Err(e) = sender.send(rustconn_core::RdpClientCommand::ClipboardText(
                            script_text.clone(),
                        )) {
                            tracing::warn!(
                                protocol = "rdp",
                                snippet = %snippet_name,
                                error = %e,
                                "Script clipboard send failed: channel not ready"
                            );
                            status_label.set_text(&i18n("Channel not ready"));
                            status_label.set_visible(true);
                            let hide = status_label.clone();
                            glib::timeout_add_local_once(
                                std::time::Duration::from_secs(3),
                                move || {
                                    hide.set_visible(false);
                                },
                            );
                            return;
                        }

                        // After 150ms (let server process clipboard), send Ctrl+V
                        let tx_paste = tx.clone();
                        let tx_enter = tx.clone();
                        let status = status_label.clone();
                        glib::timeout_add_local_once(
                            std::time::Duration::from_millis(150),
                            move || {
                                if let Some(ref sender) = *tx_paste.borrow() {
                                    // Ctrl+V: paste from clipboard
                                    let keys = vec![
                                        (0x1D_u16, true, false),  // Ctrl down
                                        (0x2F_u16, true, false),  // V down
                                        (0x2F_u16, false, false), // V up
                                        (0x1D_u16, false, false), // Ctrl up
                                    ];
                                    let _ = sender.send(
                                        rustconn_core::RdpClientCommand::SendKeySequence { keys },
                                    );
                                }

                                // After 200ms send Enter to execute
                                glib::timeout_add_local_once(
                                    std::time::Duration::from_millis(200),
                                    move || {
                                        if let Some(ref sender) = *tx_enter.borrow() {
                                            let enter_keys = rustconn_core::build_enter_sequence();
                                            let _ = sender.send(
                                                rustconn_core::RdpClientCommand::SendKeySequence {
                                                    keys: enter_keys,
                                                },
                                            );
                                        }

                                        status.set_text(&i18n("Script sent"));
                                        status.set_visible(true);
                                        let hide = status.clone();
                                        glib::timeout_add_local_once(
                                            std::time::Duration::from_secs(3),
                                            move || {
                                                hide.set_visible(false);
                                            },
                                        );
                                    },
                                );
                            },
                        );
                    } else {
                        // Slow path: character-by-character autotype (reliable fallback)
                        if let Err(e) = sender.send(rustconn_core::RdpClientCommand::AutotypeText {
                            text: script_text.clone(),
                            inter_char_delay_ms: 5,
                            initial_delay_ms: 0,
                        }) {
                            tracing::warn!(
                                protocol = "rdp",
                                snippet = %snippet_name,
                                error = %e,
                                "User script execution aborted: channel not ready"
                            );
                            status_label.set_text(&i18n("Channel not ready"));
                            status_label.set_visible(true);
                            let hide = status_label.clone();
                            glib::timeout_add_local_once(
                                std::time::Duration::from_secs(3),
                                move || {
                                    hide.set_visible(false);
                                },
                            );
                            return;
                        }

                        // After 500ms send Enter to execute
                        let tx_enter = tx.clone();
                        let status = status_label.clone();
                        glib::timeout_add_local_once(
                            std::time::Duration::from_millis(500),
                            move || {
                                if let Some(ref sender) = *tx_enter.borrow() {
                                    let enter_keys = rustconn_core::build_enter_sequence();
                                    let _ = sender.send(
                                        rustconn_core::RdpClientCommand::SendKeySequence {
                                            keys: enter_keys,
                                        },
                                    );
                                }

                                status.set_text(&i18n("Script sent"));
                                status.set_visible(true);
                                let hide = status.clone();
                                glib::timeout_add_local_once(
                                    std::time::Duration::from_secs(3),
                                    move || {
                                        hide.set_visible(false);
                                    },
                                );
                            },
                        );
                    }

                    tracing::info!(
                        protocol = "rdp",
                        snippet = %snippet_name,
                        clipboard = use_clipboard,
                        "User script sent"
                    );
                });

                // A Windows snippet reaches a remote shell exactly like a
                // terminal one, so the per-snippet confirmation has to be
                // honoured on this path too — it is a separate delivery
                // mechanism, not a separate feature.
                let confirm_before_run = snippet.confirm_before_run;
                let confirm_name = snippet.name.clone();
                let confirm_command = snippet.command.clone();
                let confirm_parent = self.container.clone();
                let state = self.state.clone();
                let is_embedded = self.is_embedded.clone();
                let view_only = self.view_only.clone();

                action.connect_activate(move |_, _| {
                    // A snippet types a command into the remote session — the
                    // operator's own input — so View Only suppresses it.
                    if !types::input_allowed(
                        *is_embedded.borrow(),
                        *state.borrow(),
                        view_only.get(),
                    ) {
                        return;
                    }
                    if !confirm_before_run {
                        send_script();
                        return;
                    }

                    tracing::debug!(
                        protocol = "rdp",
                        snippet = %confirm_name,
                        "Script asks for confirmation; waiting for the user"
                    );

                    let send = Rc::clone(&send_script);
                    let cancel_name = confirm_name.clone();
                    crate::alert::show_confirm(
                        &confirm_parent,
                        &i18n("Execute Snippet?"),
                        // Truncated with the same helper the terminal gate uses,
                        // and for the same reason: an AlertDialog grows with its
                        // body until it stops being readable. This path showed the
                        // command whole, so a generated one-liner made the dialog
                        // unreadable on exactly the snippets most worth reading.
                        &crate::i18n::i18n_f(
                            "This runs “{}” in the active session:\n\n{}",
                            &[
                                &confirm_name,
                                &crate::window::snippets::truncate_command(&confirm_command),
                            ],
                        ),
                        &i18n("Run"),
                        true,
                        move |confirmed| {
                            if confirmed {
                                // The send path logs its own "User script sent".
                                send();
                            } else {
                                tracing::debug!(
                                    protocol = "rdp",
                                    snippet = %cancel_name,
                                    "Script run cancelled at the confirmation dialog"
                                );
                            }
                        },
                    );
                });
            }

            action_group.add_action(&action);
        }

        self.container
            .insert_action_group("rdp-user-script", Some(&action_group));
    }

    /// Sets up visibility handler to redraw when widget becomes visible again
    /// This fixes the issue where the image disappears when switching tabs
    fn setup_visibility_handler(&self) {
        let drawing_area = self.drawing_area.clone();

        // Redraw when the widget becomes visible (e.g., switching back to this tab)
        self.container.connect_map(move |_| {
            drawing_area.queue_draw();
        });
    }

    /// Sets up the reconnect button click handler
    fn setup_reconnect_button(&self) {
        let on_reconnect = self.on_reconnect.clone();
        let auto_reconnect_attempt = self.auto_reconnect_attempt.clone();
        let auto_reconnect_timer = self.auto_reconnect_timer.clone();

        self.reconnect_button.connect_clicked(move |_| {
            // A click takes over from automatic reconnection: it connects now,
            // and a failure is reported instead of starting another wait.
            auto_reconnect_attempt.set(0);
            if let Some(timer) = auto_reconnect_timer.borrow_mut().take() {
                timer.remove();
            }
            if let Some(ref callback) = *on_reconnect.borrow() {
                callback();
            }
        });
    }

    /// Applies the connection's `keyboard_hook` choice. `None` follows the
    /// application's auto-capture setting.
    pub fn set_keyboard_hook(&self, hook: Option<rustconn_core::models::RdpKeyboardHook>) {
        self.keyboard_hook.set(hook);
    }

    /// The cell the notebook reads the keyboard choice from on focus changes.
    #[must_use]
    pub fn keyboard_hook_cell(&self) -> Rc<Cell<Option<rustconn_core::models::RdpKeyboardHook>>> {
        self.keyboard_hook.clone()
    }

    /// Wires the toolbar "View Only" toggle.
    ///
    /// While active, the input handlers suppress keyboard, mouse and wheel
    /// input to the remote session (they read [`Self::view_only`]), and the
    /// idle mouse jiggler is stopped so no synthetic keep-alive input keeps
    /// arriving either.
    fn setup_view_only_button(&self, button: &ToggleButton) {
        let view_only = self.view_only.clone();
        // The jiggler handles own their copies of the shared state, so the
        // toggle can arm/disarm the keep-alive without borrowing the widget
        // into a `'static` closure.
        let jiggler = self.jiggler_handles();
        let state = self.state.clone();
        let config = self.config.clone();
        let release_held = self.release_held_input.clone();
        // The input buttons reflect the mode (disabled while View Only is on), so
        // the operator can see at a glance what the toggle is holding.
        let input_buttons = [
            self.paste_button.clone().upcast::<gtk4::Widget>(),
            self.ctrl_alt_del_button.clone().upcast::<gtk4::Widget>(),
            self.autotype_button.clone().upcast::<gtk4::Widget>(),
            self.scripts_button.clone().upcast::<gtk4::Widget>(),
            self.quick_actions_button.clone().upcast::<gtk4::Widget>(),
        ];
        let on_view_only_changed = self.on_view_only_changed.clone();
        button.connect_toggled(move |toggle| {
            let active = toggle.is_active();
            view_only.set(active);
            // Keep the stored config in step, so a reconnect starts the way
            // the operator last left the session (the VNC viewer does the same).
            if let Some(cfg) = config.borrow_mut().as_mut() {
                cfg.view_only = active;
            }
            for widget in &input_buttons {
                widget.set_sensitive(!active);
            }
            if active {
                // Observing only: hold the synthetic keep-alive input too
                jiggler.stop();
                // Release any keys / mouse buttons the operator is holding so they
                // aren't stuck down on the remote session while we observe.
                if let Some(release) = release_held.borrow().as_ref() {
                    release();
                }
            } else if *state.borrow() == RdpConnectionState::Connected
                && let Some(cfg) = config.borrow().as_ref()
                && cfg.jiggler_enabled
            {
                jiggler.start(cfg.jiggler_interval_secs);
            }
            if let Some(callback) = on_view_only_changed.borrow().as_ref() {
                callback(active);
            }
            tracing::debug!(view_only = active, "[RDP] View Only toggled");
        });
    }

    /// Connects a callback for View Only toggle changes.
    ///
    /// Fires with the new mode each time the toolbar toggle changes the live
    /// session's read-only state, so the host can mirror it — e.g. add or drop
    /// the tab's eye marker without re-reading the widget's state.
    pub fn connect_view_only_changed<F>(&self, callback: F)
    where
        F: Fn(bool) + 'static,
    {
        *self.on_view_only_changed.borrow_mut() = Some(Box::new(callback));
    }

    /// Registers GIO actions for the Autotype dropdown menu.
    ///
    /// Maps `rdp-autotype.type-clipboard` and `rdp-autotype.type-text` actions
    /// to programmatic clicks on the hidden autotype buttons (which have their
    /// signal handlers already connected via `setup_autotype_*_button`).
    fn setup_autotype_actions(&self, type_clipboard_btn: &Button, type_text_btn: &Button) {
        use gtk4::gio;

        let action_group = gio::SimpleActionGroup::new();

        let clipboard_action = gio::SimpleAction::new("type-clipboard", None);
        let btn = type_clipboard_btn.clone();
        clipboard_action.connect_activate(move |_, _| {
            btn.emit_clicked();
        });
        action_group.add_action(&clipboard_action);

        let text_action = gio::SimpleAction::new("type-text", None);
        let btn = type_text_btn.clone();
        text_action.connect_activate(move |_, _| {
            btn.emit_clicked();
        });
        action_group.add_action(&text_action);

        self.container
            .insert_action_group("rdp-autotype", Some(&action_group));
    }

    /// Sets up the Windows admin quick actions menu.
    ///
    /// Registers a GIO action for each entry in [`rustconn_core::QUICK_ACTIONS`].
    /// When triggered, the action builds the corresponding key sequence and
    /// sends it to the IronRDP client via `SendKeySequence`.
    fn setup_quick_actions(&self) {
        use gtk4::gio;

        let action_group = gio::SimpleActionGroup::new();

        for action_def in rustconn_core::QUICK_ACTIONS {
            let action = gio::SimpleAction::new(action_def.id, None);

            #[cfg(feature = "rdp-embedded")]
            {
                let tx = self.ironrdp_command_tx.clone();
                let action_id = action_def.id;
                let state = self.state.clone();
                let is_embedded = self.is_embedded.clone();
                let view_only = self.view_only.clone();
                action.connect_activate(move |_, _| {
                    // Quick actions type hotkeys / run-dialog commands into the
                    // remote session — the operator's own input — so View Only
                    // suppresses them too.
                    let allowed = types::input_allowed(
                        *is_embedded.borrow(),
                        *state.borrow(),
                        view_only.get(),
                    );
                    let Some(ref sender) = *tx.borrow() else {
                        return;
                    };
                    if !allowed {
                        return;
                    }
                    // Hotkey actions (Task Manager, Settings) are pure modifier
                    // combos — sent as scancodes. Run-dialog actions type their
                    // command via Unicode autotype so they are correct on any
                    // remote keyboard layout (issue #184).
                    let sent = if let Some(keys) = rustconn_core::build_hotkey_sequence(action_id) {
                        sender
                            .send(RdpClientCommand::SendKeySequence { keys })
                            .is_ok()
                    } else if let Some(cmd) = rustconn_core::run_command_for(action_id) {
                        send_run_dialog_command(sender, cmd).is_ok()
                    } else {
                        false
                    };
                    if sent {
                        tracing::info!(
                            protocol = "rdp",
                            action = action_id,
                            "Quick action triggered"
                        );
                    }
                });
            }

            action_group.add_action(&action);
        }

        self.container
            .insert_action_group("rdp", Some(&action_group));
    }

    /// Sets up the shell launcher actions for the Scripts menu.
    ///
    /// Registers 4 GIO actions (`rdp-shell.powershell`, `rdp-shell.powershell-admin`,
    /// `rdp-shell.cmd`, `rdp-shell.cmd-admin`) that open shells via Win+R.
    fn setup_script_actions(&self) {
        use gtk4::gio;

        let action_group = gio::SimpleActionGroup::new();

        // Shell launcher definitions: (action_name, Win+R command)
        let launchers: &[(&str, &str)] = &[
            ("powershell", "powershell"),
            (
                "powershell-admin",
                "powershell -Command \"Start-Process powershell -Verb RunAs\"",
            ),
            ("cmd", "cmd"),
            (
                "cmd-admin",
                "powershell -Command \"Start-Process cmd -Verb RunAs\"",
            ),
        ];

        for &(action_name, command) in launchers {
            let action = gio::SimpleAction::new(action_name, None);

            #[cfg(feature = "rdp-embedded")]
            {
                let tx = self.ironrdp_command_tx.clone();
                let status_label = self.status_label.clone();
                let cmd = command.to_string();
                let state = self.state.clone();
                let is_embedded = self.is_embedded.clone();
                let view_only = self.view_only.clone();

                action.connect_activate(move |_, _| {
                    let Some(ref sender) = *tx.borrow() else {
                        return;
                    };
                    // A shell launcher types a command into the remote session —
                    // the operator's own input — so View Only suppresses it.
                    if !types::input_allowed(
                        *is_embedded.borrow(),
                        *state.borrow(),
                        view_only.get(),
                    ) {
                        return;
                    }

                    // Open Run, type the command via Unicode autotype (layout
                    // independent — issue #184), then press Enter.
                    if let Err(e) = send_run_dialog_command(sender, &cmd) {
                        tracing::warn!(
                            protocol = "rdp",
                            launcher = cmd.as_str(),
                            error = %e,
                            "Shell launcher aborted: channel not ready"
                        );
                        status_label.set_text(&i18n("Channel not ready"));
                        status_label.set_visible(true);
                        let hide = status_label.clone();
                        glib::timeout_add_local_once(
                            std::time::Duration::from_secs(3),
                            move || {
                                hide.set_visible(false);
                            },
                        );
                        return;
                    }

                    tracing::info!(
                        protocol = "rdp",
                        launcher = cmd.as_str(),
                        "Shell launcher triggered"
                    );
                });
            }

            action_group.add_action(&action);
        }

        self.container
            .insert_action_group("rdp-shell", Some(&action_group));
    }

    /// Sets up the Save Files button click handler for clipboard file transfer
    #[cfg(feature = "rdp-embedded")]
    fn setup_save_files_button(&self, button: &Button) {
        let file_transfer = self.file_transfer.clone();
        let file_offer_active = self.file_offer_active.clone();
        let ironrdp_tx = self.ironrdp_command_tx.clone();
        let status_label = self.status_label.clone();
        let save_btn = button.clone();

        button.connect_clicked(move |_| {
            if file_transfer.borrow().available_files.is_empty() {
                return;
            }

            // Held from here, *before* the picker opens: under a portal
            // (Flatpak, Snap) the picker is a separate Wayland client, and focus
            // returning to RustConn on close can fire a spurious local
            // clipboard `changed` signal before the callback below has even
            // run. Focus can return either side of the callback, so the hold
            // has to start before `select_folder` is called at all, not inside
            // it (issue #390).
            file_transfer.borrow_mut().begin_folder_pick();

            // The dialog below is unparented, so GTK does not block a second
            // click while it is open. Two open pickers cannot both be
            // represented by the single `folder_pick_pending` flag: cancelling
            // one releases the hold while the other is still open, and its own
            // focus return can then reproduce #390. Disabling the button for
            // the duration of one picker is simpler than counting them, and
            // every path below that does not go on to start a batch restores
            // it (review finding: second Save click re-opens the race).
            save_btn.set_sensitive(false);

            // Show file chooser dialog for target directory
            let dialog = gtk4::FileDialog::builder()
                .title(i18n("Select folder to save files"))
                .modal(true)
                .build();

            let file_transfer_clone = file_transfer.clone();
            let file_offer_active_clone = file_offer_active.clone();
            let ironrdp_tx_clone = ironrdp_tx.clone();
            let status_label_clone = status_label.clone();
            let save_btn_clone = save_btn.clone();

            dialog.select_folder(
                None::<&gtk4::Window>,
                None::<&gtk4::gio::Cancellable>,
                move |result| {
                    // Releases the hold `begin_folder_pick` took above, sends on
                    // whatever local clipboard change the monitor deferred
                    // while it was up, and re-enables the button this picker
                    // disabled. Shared by every outcome that does not go on to
                    // start a batch.
                    let release_hold = |fts: &Rc<RefCell<ClipboardFileTransfer>>,
                                        offer_active: &Rc<Cell<bool>>,
                                        tx: &Rc<
                        RefCell<Option<tokio::sync::mpsc::UnboundedSender<RdpClientCommand>>>,
                    >,
                                        btn: &Button| {
                        fts.borrow_mut().cancel_folder_pick();
                        polling_handlers::release_announce_hold(fts, offer_active, tx);
                        btn.set_sensitive(true);
                    };

                    let path = match result {
                        // The only two outcomes that mean the user closed the
                        // picker without choosing anything — not a failure.
                        Err(e)
                            if e.matches(gtk4::DialogError::Dismissed)
                                || e.matches(gtk4::DialogError::Cancelled) =>
                        {
                            tracing::debug!(protocol = "rdp", "Save Files folder picker dismissed");
                            release_hold(
                                &file_transfer_clone,
                                &file_offer_active_clone,
                                &ironrdp_tx_clone,
                                &save_btn_clone,
                            );
                            return;
                        }
                        Err(e) => {
                            tracing::warn!(
                                protocol = "rdp",
                                error = %e,
                                "Save Files folder picker failed"
                            );
                            release_hold(
                                &file_transfer_clone,
                                &file_offer_active_clone,
                                &ironrdp_tx_clone,
                                &save_btn_clone,
                            );
                            return;
                        }
                        Ok(folder) => {
                            let Some(path) = folder.path() else {
                                tracing::warn!(
                                    protocol = "rdp",
                                    "Save Files folder picker returned no local path"
                                );
                                release_hold(
                                    &file_transfer_clone,
                                    &file_offer_active_clone,
                                    &ironrdp_tx_clone,
                                    &save_btn_clone,
                                );
                                return;
                            };
                            path
                        }
                    };

                    // Arm the run over the list offered now, not the one
                    // offered when the button was pressed: the remote
                    // clipboard can change while the dialog is open, and a
                    // stale count left the batch unable to settle.
                    // `begin_batch` also clears the previous run's downloads
                    // and its save-failure tally, which setting the fields by
                    // hand did not: a second click on the same file list
                    // never re-announces it, so the old failures were
                    // counted again in the new summary. It also clears the
                    // folder-pick hold taken above: from here the hold is
                    // carried by the batch itself.
                    let first = {
                        let mut transfer = file_transfer_clone.borrow_mut();
                        if transfer.begin_batch(path.clone()) == 0 {
                            None
                        } else {
                            transfer.start_next_download()
                        }
                    };
                    let Some((stream_id, file_index)) = first else {
                        tracing::info!(
                            protocol = "rdp",
                            "The remote clipboard no longer offers files; nothing to save"
                        );
                        // No batch started, so nothing else holds the announce,
                        // and the button this picker disabled must come back.
                        polling_handlers::release_announce_hold(
                            &file_transfer_clone,
                            &file_offer_active_clone,
                            &ironrdp_tx_clone,
                        );
                        save_btn_clone.set_sensitive(true);
                        return;
                    };

                    // Disable button during transfer
                    save_btn_clone.set_sensitive(false);
                    save_btn_clone.set_label(&i18n("Downloading…"));

                    // One file at a time. This asks for the first file's
                    // size; its first data range follows the size reply (see
                    // handle_clipboard_file_size), each further range the
                    // previous chunk, and the next file starts when this
                    // one has settled.
                    if let Some(ref sender) = *ironrdp_tx_clone.borrow() {
                        let _ = sender.send(RdpClientCommand::RequestFileContents {
                            stream_id,
                            file_index,
                            request_size: true,
                            offset: 0,
                            length: 0,
                        });
                    }

                    // Show progress
                    status_label_clone.set_text(&i18n("Downloading files…"));
                    status_label_clone.set_visible(true);
                },
            );
        });
    }

    /// Connects a callback for reconnect button clicks
    ///
    /// The callback is invoked when the user clicks the Reconnect button
    /// after a session has disconnected or encountered an error.
    pub fn connect_reconnect<F>(&self, callback: F)
    where
        F: Fn() + 'static,
    {
        *self.on_reconnect.borrow_mut() = Some(Box::new(callback));
    }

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

    /// Shows the session toolbar early, before connecting.
    ///
    /// With the overlay layout the toolbar does not consume vertical space, so
    /// this no longer affects the measured DrawingArea resolution. It reveals
    /// the toolbar briefly so the user sees the available actions while the
    /// connection is being established; the auto-hide timer takes over once
    /// connected.
    pub fn show_toolbar(&self) {
        self.toolbar_auto_hide.show_briefly();
    }

    /// Applies the connection's `hide_floating_toolbar` choice (issue #260).
    ///
    /// A setter rather than a constructor argument because the widget is built
    /// before its config exists: `window::rdp_vnc` calls
    /// [`EmbeddedRdpWidget::new`] and only then assembles the `RdpConfig`. Call
    /// this before [`show_toolbar`](Self::show_toolbar) or `connect`, whichever
    /// comes first, so no reveal path has run yet.
    ///
    /// Scoped to this viewer's own toolbar and reveal handle. The split view's
    /// panel corner buttons are not affected: they are the only discoverable way
    /// to close or detach a pane.
    pub fn set_toolbar_enabled(&self, enabled: bool) {
        self.toolbar_auto_hide.set_enabled(enabled);
    }

    /// Queues a redraw of the drawing area
    pub fn queue_draw(&self) {
        self.drawing_area.queue_draw();
    }

    /// Returns the current connection state
    #[must_use]
    pub fn state(&self) -> RdpConnectionState {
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
        F: Fn(RdpConnectionState) + 'static,
    {
        let reconnect_banner = self.reconnect_banner.clone();
        let copy_button = self.copy_button.clone();
        let paste_button = self.paste_button.clone();
        let view_only_button = self.view_only_button.clone();
        let ctrl_alt_del_button = self.ctrl_alt_del_button.clone();
        let separator = self.separator.clone();
        let toolbar_auto_hide = self.toolbar_auto_hide.clone();

        *self.on_state_changed.borrow_mut() = Some(Box::new(move |state| {
            // Update button visibility based on state
            let show_reconnect = matches!(
                state,
                RdpConnectionState::Disconnected | RdpConnectionState::Error
            );

            // Show/hide reconnect banner at bottom
            reconnect_banner.set_visible(show_reconnect);

            // When disconnected, hide toolbar buttons
            copy_button.set_visible(!show_reconnect);
            paste_button.set_visible(!show_reconnect);
            view_only_button.set_visible(!show_reconnect);
            ctrl_alt_del_button.set_visible(!show_reconnect);
            separator.set_visible(!show_reconnect);

            // Hide toolbar overlay when disconnected; show briefly when
            // connected so the user knows the actions are available.
            if show_reconnect {
                toolbar_auto_hide.hide();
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

    /// Connects a callback for fallback notifications
    ///
    /// This callback is invoked when embedded mode fails and the system
    /// falls back to external xfreerdp mode.
    pub fn connect_fallback<F>(&self, callback: F)
    where
        F: Fn(&str) + 'static,
    {
        *self.on_fallback.borrow_mut() = Some(Box::new(callback));
    }

    /// Connects the explicit-consent handler for legacy Standard RDP Security.
    ///
    /// The handler must resolve the supplied one-shot decision. Rejecting it,
    /// closing the dialog, or having no handler all fail closed.
    pub fn connect_legacy_security_required<F>(&self, callback: F)
    where
        F: Fn(super::embedded_rdp::types::LegacySecurityDecision) + 'static,
    {
        *self.on_legacy_security_required.borrow_mut() = Some(Box::new(callback));
    }

    /// Connects a callback for certificate change notifications.
    ///
    /// Called when FreeRDP detects that the server certificate has changed.
    /// The callback receives `(host, port, message)` and should show a
    /// confirmation dialog. On user acceptance, call
    /// [`cert::remove_known_certificate`]
    /// then reconnect.
    pub fn connect_cert_changed<F>(&self, callback: F)
    where
        F: Fn(&str, u16, &str) + 'static,
    {
        *self.on_cert_changed.borrow_mut() = Some(Box::new(callback));
    }

    /// Reports a fallback and notifies listeners
    fn report_fallback(&self, message: &str) {
        with_callback(&self.on_fallback, |cb| cb(message));
    }

    /// Sets the connection state and notifies listeners
    fn set_state(&self, new_state: RdpConnectionState) {
        *self.state.borrow_mut() = new_state;
        self.drawing_area.queue_draw();

        // Auto-manage jiggler based on connection state
        match new_state {
            RdpConnectionState::Connected => {
                // Check if jiggler is enabled in config
                if let Some(ref config) = *self.config.borrow()
                    && config.jiggler_enabled
                {
                    self.start_jiggler(config.jiggler_interval_secs);
                }
            }
            RdpConnectionState::Disconnected | RdpConnectionState::Error => {
                self.stop_jiggler();
            }
            RdpConnectionState::Connecting => {}
        }

        with_callback(&self.on_state_changed, |cb| cb(new_state));
    }

    /// Bundles the shared handles the mouse jiggler timer operates on.
    ///
    /// Lets the jiggler be armed/disarmed from the connection event handlers
    /// (which set the state directly, bypassing `set_state`) as well as from
    /// `set_state` itself — see [`JigglerHandles`] and #185.
    fn jiggler_handles(&self) -> JigglerHandles {
        JigglerHandles {
            timer: self.jiggler_timer.clone(),
            state: self.state.clone(),
            is_ironrdp: self.is_ironrdp.clone(),
            #[cfg(feature = "rdp-embedded")]
            ironrdp_tx: self.ironrdp_command_tx.clone(),
            freerdp_thread: self.freerdp_thread.clone(),
            rdp_width: self.rdp_width.clone(),
            rdp_height: self.rdp_height.clone(),
        }
    }

    /// Starts the mouse jiggler timer. See [`JigglerHandles::start`].
    pub fn start_jiggler(&self, interval_secs: u32) {
        self.jiggler_handles().start(interval_secs);
    }

    /// Stops the mouse jiggler timer. See [`JigglerHandles::stop`].
    pub fn stop_jiggler(&self) {
        self.jiggler_handles().stop();
    }
}

impl Default for EmbeddedRdpWidget {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for EmbeddedRdpWidget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EmbeddedRdpWidget")
            .field("state", &self.state.borrow())
            .field("is_embedded", &self.is_embedded.borrow())
            .field("width", &self.width.borrow())
            .field("height", &self.height.borrow())
            .finish_non_exhaustive()
    }
}

// ============================================================================
// Paint callbacks and direct input API
// ============================================================================

impl EmbeddedRdpWidget {
    /// Handles FreeRDP BeginPaint callback
    ///
    /// This is called by FreeRDP before rendering a frame region.
    /// In embedded mode, this prepares the pixel buffer for updates.
    pub fn on_begin_paint(&self) {
        // In a real implementation, this would:
        // 1. Lock the pixel buffer
        // 2. Prepare for incoming frame data
    }

    /// Sends a keyboard event to the RDP session
    ///
    /// # Arguments
    ///
    /// * `keyval` - GTK key value
    /// * `pressed` - Whether the key is pressed or released
    pub fn send_key(&self, keyval: u32, pressed: bool) {
        if !*self.is_embedded.borrow() {
            return;
        }

        if *self.state.borrow() != RdpConnectionState::Connected {
            return;
        }

        // Send keyboard event via FreeRDP thread
        if let Some(ref thread) = *self.freerdp_thread.borrow() {
            let _ = thread.send_command(RdpCommand::KeyEvent { keyval, pressed });
        }
    }

    /// Sends Ctrl+Alt+Del key sequence to the RDP session
    ///
    /// This is commonly used to unlock Windows login screens or access
    /// the security options menu.
    pub fn send_ctrl_alt_del(&self) {
        if !*self.is_embedded.borrow() {
            return;
        }

        if *self.state.borrow() != RdpConnectionState::Connected {
            return;
        }

        // Send the Ctrl+Alt+Del command to the FreeRDP thread
        if let Some(ref thread) = *self.freerdp_thread.borrow() {
            let _ = thread.send_command(RdpCommand::SendCtrlAltDel);
        }
    }

    /// Sends a mouse event to the RDP session
    ///
    /// # Arguments
    ///
    /// * `x` - X coordinate
    /// * `y` - Y coordinate
    /// * `button` - Mouse button (0 = none/motion, 1 = left, 2 = middle, 3 = right)
    /// * `pressed` - Whether the button is pressed or released
    pub fn send_mouse(&self, x: i32, y: i32, button: u32, pressed: bool) {
        if !*self.is_embedded.borrow() {
            return;
        }

        if *self.state.borrow() != RdpConnectionState::Connected {
            return;
        }

        // Send mouse event via FreeRDP thread
        if let Some(ref thread) = *self.freerdp_thread.borrow() {
            let _ = thread.send_command(RdpCommand::MouseEvent {
                x,
                y,
                button,
                pressed,
            });
        }
    }

    /// Notifies the RDP session of a resolution change
    ///
    /// # Arguments
    ///
    /// * `width` - New width in pixels
    /// * `height` - New height in pixels
    pub fn notify_resize(&self, width: u32, height: u32) {
        if !*self.is_embedded.borrow() {
            return;
        }

        if *self.state.borrow() != RdpConnectionState::Connected {
            return;
        }

        // Update internal dimensions
        *self.width.borrow_mut() = width;
        *self.height.borrow_mut() = height;

        // Send resize command via FreeRDP thread
        if let Some(ref thread) = *self.freerdp_thread.borrow() {
            let _ = thread.send_command(RdpCommand::Resize { width, height });
        }
    }

    /// Returns whether the RDP session is connected
    #[must_use]
    pub fn is_connected(&self) -> bool {
        *self.state.borrow() == RdpConnectionState::Connected
    }

    /// Returns whether the RDP session is disconnected or in error state.
    ///
    /// Used by the network monitor to determine if a session should be
    /// reconnected after a network interface change.
    #[must_use]
    pub fn is_disconnected(&self) -> bool {
        matches!(
            *self.state.borrow(),
            RdpConnectionState::Disconnected | RdpConnectionState::Error
        )
    }

    /// Returns the current configuration
    #[must_use]
    pub fn config(&self) -> Option<RdpConfig> {
        self.config.borrow().clone()
    }

    /// Marks the displayed frame as possibly stale after the machine resumed.
    ///
    /// A suspend leaves the TCP connection half-open, and the kernel needs up to
    /// the keepalive detection window to confirm it. Until then the session
    /// still reports itself as connected while showing a picture that may be
    /// minutes old. Rather than guess, the frame is dimmed and the reconnect
    /// banner is offered so the user can act at once instead of staring at a
    /// frozen desktop (issue #248).
    ///
    /// Non-destructive on purpose: a session that survived a short sleep clears
    /// the mark by itself as soon as the next frame arrives.
    pub fn mark_stale(&self) {
        // Only meaningful while the widget still believes it is connected; a
        // session that already failed has the real banner up.
        if *self.state.borrow() != RdpConnectionState::Connected || self.stale.get() {
            return;
        }
        self.stale.set(true);
        self.reconnect_label.set_text(&i18n(
            "Connection may have been lost while the computer slept",
        ));
        self.reconnect_banner.set_visible(true);
        self.drawing_area.queue_draw();
    }

    /// Clears the stale mark once the session proves it is still alive.
    ///
    /// Called from the event pump when a frame arrives. Restores the banner text
    /// so a later genuine disconnect reads correctly.
    pub fn clear_stale(&self) {
        if !self.stale.get() {
            return;
        }
        self.stale.set(false);
        self.reconnect_label.set_text(&i18n("Session disconnected"));
        // Hide only if the session is genuinely live; a real disconnect that
        // arrived in the meantime owns the banner now.
        if *self.state.borrow() == RdpConnectionState::Connected {
            self.reconnect_banner.set_visible(false);
        }
        self.drawing_area.queue_draw();
    }

    /// Returns whether the displayed frame is marked as possibly stale.
    #[must_use]
    pub fn is_stale(&self) -> bool {
        self.stale.get()
    }
}

impl Drop for EmbeddedRdpWidget {
    fn drop(&mut self) {
        self.disconnect();
    }
}

impl crate::embedded_trait::EmbeddedWidget for EmbeddedRdpWidget {
    fn widget(&self) -> &gtk4::Box {
        &self.container
    }

    fn state(&self) -> crate::embedded_trait::EmbeddedConnectionState {
        match *self.state.borrow() {
            RdpConnectionState::Disconnected => {
                crate::embedded_trait::EmbeddedConnectionState::Disconnected
            }
            RdpConnectionState::Connecting => {
                crate::embedded_trait::EmbeddedConnectionState::Connecting
            }
            RdpConnectionState::Connected => {
                crate::embedded_trait::EmbeddedConnectionState::Connected
            }
            RdpConnectionState::Error => crate::embedded_trait::EmbeddedConnectionState::Error,
        }
    }

    fn is_embedded(&self) -> bool {
        *self.is_embedded.borrow()
    }

    fn disconnect(&self) -> Result<(), crate::embedded_trait::EmbeddedError> {
        // Call the existing disconnect method (returns ())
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
        "RDP"
    }
}

// Tests moved to types.rs, buffer.rs, and launcher.rs submodules
