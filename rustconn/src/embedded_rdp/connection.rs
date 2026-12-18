//! Connection management for the embedded RDP widget
//!
//! Contains connect, disconnect, reconnect, and connection status methods
//! including IronRDP native client integration and FreeRDP fallback.

use std::cell::RefCell;
use std::rc::Rc;

use gtk4::glib;
use gtk4::prelude::*;
#[cfg(feature = "rdp-embedded")]
use rustconn_core::rdp_client::RdpClientCommand;
use secrecy::ExposeSecret;

use super::launcher::{FreeRdpLaunchResult, SafeFreeRdpLauncher, StderrLines, StdoutLines};
use super::thread::{
    EMBEDDED_STDERR_LOG_BYTES, FreeRdpThread, embedded_exit_is_failure, tail_excerpt,
};
use super::types::{
    EmbeddedClientExit, EmbeddedRdpError, FreeRdpThreadState, RdpCommand, RdpConfig,
    RdpConnectionState, RdpEvent,
};
use crate::i18n::{i18n, i18n_f};

/// Result of classifying a FreeRDP stderr failure.
///
/// Distinguishes certificate mismatch (which needs a user confirmation dialog)
/// from regular errors (which show a toast).
pub(super) enum FreerdpFailure {
    /// The server certificate changed since the last connection.
    /// The user should be prompted to accept or reject the new certificate.
    CertificateMismatch(String),
    /// A regular connection error (auth, transport, codec, etc.)
    Error(String),
}

/// A live `changed` subscription on the local clipboard.
///
/// The `GdkClipboard` belongs to the `GdkDisplay`, not to the widget, so a
/// handler that is never disconnected keeps firing for every clipboard change
/// in the whole application long after the session that installed it is gone
/// (issue #261). Each callback starts a `read_text_async`, which on X11 runs a
/// selection conversion on a GIO worker thread, so leaked handlers multiply
/// into concurrent conversions.
///
/// The clipboard object is stored next to the handler id on purpose: by the
/// time teardown runs the drawing area may already be unrooted, and
/// re-deriving the clipboard from the widget's display is then unreliable.
pub(super) struct ClipboardMonitor {
    clipboard: gtk4::gdk::Clipboard,
    handler_id: glib::SignalHandlerId,
    /// Connection generation that installed this monitor.
    generation: u64,
}

/// Slot holding the local clipboard monitor of the current session, if any.
pub(super) type ClipboardMonitorSlot = Rc<RefCell<Option<ClipboardMonitor>>>;

/// Takes the local clipboard monitor out of `slot` and disconnects it.
///
/// `only_generation` restricts removal to a monitor installed by that
/// connection generation. A stale polling loop must not tear down the monitor
/// of the session that replaced it: the slot is shared across generations, so
/// an unconditional take there would disconnect the *live* handler and silently
/// stop local→server clipboard sync after every reconnect (issue #261).
/// Teardown paths pass `None` to remove whatever is installed.
pub(super) fn remove_clipboard_monitor(slot: &ClipboardMonitorSlot, only_generation: Option<u64>) {
    // Take before disconnecting: dropping the handler's closure releases its
    // captured `Rc`s, and holding the `RefCell` borrow across that would turn
    // any re-entrant access into a panic.
    let monitor = {
        let mut guard = slot.borrow_mut();
        if let Some(generation) = only_generation
            && guard.as_ref().is_some_and(|m| m.generation != generation)
        {
            return;
        }
        guard.take()
    };

    if let Some(ClipboardMonitor {
        clipboard,
        handler_id,
        generation,
    }) = monitor
    {
        clipboard.disconnect(handler_id);
        tracing::debug!(
            protocol = "rdp",
            generation,
            "Disconnected local clipboard monitor"
        );
    }
}

/// Whether the profile allows clipboard sharing for this session.
///
/// Defaults to enabled when no config is stored, matching `RdpConfig::default`.
/// Every automatic clipboard access has to consult this: the flag used to reach
/// only the CLIPRDR channel in `rustconn-core` and the external FreeRDP
/// argument, so turning clipboard sharing off left the GTK-side monitor and the
/// server→local auto-sync running (issue #261).
///
/// Also consulted by the toolbar Copy/Paste handlers and by autotype: while the
/// upstream GTK bug is unfixed, reading the local selection is what crashes, so
/// turning the setting off has to stop *every* read rather than only the
/// automatic ones.
pub(super) fn clipboard_sharing_enabled(config: &Rc<RefCell<Option<RdpConfig>>>) -> bool {
    config
        .borrow()
        .as_ref()
        .is_none_or(|c| c.clipboard_direction.enabled())
}

// Poll background FreeRDP startup often enough to keep the UI responsive without
// busy-looping on the GTK main thread.
const EXTERNAL_LAUNCH_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(50);

/// The only target port the embedded RD Gateway tunnel can reach.
///
/// `ironrdp-mstsgu` hard-codes 3389 in the MS-TSGU channel-create request, so
/// gateway connections to any other port have to use the external FreeRDP
/// client, which forwards the real port.
#[cfg(all(feature = "rdp-embedded", feature = "rd-gateway"))]
const MSTSGU_TUNNEL_PORT: u16 = 3389;

/// Terminates a process that finished launching after its connection attempt became stale.
fn discard_stale_external_launch(result: FreeRdpLaunchResult) {
    if let Ok((mut child, _, _)) = result {
        std::thread::spawn(move || {
            let _ = child.kill();
            let _ = child.wait();
        });
    }
}

/// Lines FreeRDP prints when a stored certificate no longer matches the one the
/// server presented.
///
/// Every entry is a **complete** line: FreeRDP terminates each with a newline, so
/// `BufReader::lines()` yields them while the client is still running. The prompt
/// that follows them — "Do you trust the above certificate? (Y/T/N) " — is
/// deliberately absent. `client_cli_accept_certificate` prints it with no
/// trailing newline and then reads stdin, so a line-oriented reader cannot
/// observe it until EOF, which never arrives while the client waits for an
/// answer. Matching the prompt reads as the obvious choice and can never fire.
/// (#324)
const CERTIFICATE_CHANGED_BANNERS: [&str; 2] = [
    // `!!!Certificate for 172.22.1.1:3389 (RDP-Server) has changed!!!`
    "has changed!!!",
    "does not match the certificate used for previous connections",
];

/// Whether the captured output shows FreeRDP refusing a certificate that no
/// longer matches the stored one.
///
/// Kept separate from the broader matching in [`classify_client_output`] because
/// the watchdog acts on this before the client exits, and that action kills the
/// process — so it may only trigger on a banner that unambiguously means the
/// stored certificate was rejected, never on a warning the client could still
/// recover from.
///
/// `pub(crate)` because the tabless external path (`embedded::RdpLauncher`) runs
/// its own watcher and must recognise the same banner rather than growing a
/// second copy of the pattern list. (#324)
pub(crate) fn reports_changed_certificate(joined: &str) -> bool {
    CERTIFICATE_CHANGED_BANNERS
        .iter()
        .any(|banner| joined.contains(banner))
}

/// Extracts the new and previously trusted thumbprints from captured stdout.
///
/// FreeRDP prints a `New Certificate details:` block and then an
/// `Old Certificate details:` block, each carrying one `Thumbprint:` line, so
/// the first two thumbprints in stream order are the new one and the old one.
/// Returns `None` unless both are present, so a caller can fall back to a
/// message that names no fingerprint rather than showing an empty field.
fn certificate_thumbprints(lines: &[String]) -> Option<(String, String)> {
    let mut thumbprints = lines
        .iter()
        .filter_map(|line| line.trim().strip_prefix("Thumbprint:"))
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    let new_thumbprint = thumbprints.next()?;
    let old_thumbprint = thumbprints.next()?;
    Some((new_thumbprint, old_thumbprint))
}

/// Builds the body of the changed-certificate dialog from captured stdout.
///
/// Quotes both thumbprints when FreeRDP reported them: accepting a changed
/// certificate is a trust decision, and it is not one the user can make without
/// seeing what they are being asked to trust.
///
/// `pub(crate)` so the tabless external path can build the identical dialog body
/// from its own captured stdout. (#324)
pub(crate) fn certificate_changed_message(stdout_lines: &StdoutLines) -> String {
    let thumbprints = {
        let lines = stdout_lines.lock().unwrap_or_else(|e| e.into_inner());
        certificate_thumbprints(&lines)
    };
    match thumbprints {
        Some((new_thumbprint, old_thumbprint)) => i18n_f(
            "Server certificate has changed since the last connection.\n\nNew fingerprint: {}\nPreviously trusted: {}",
            &[&new_thumbprint, &old_thumbprint],
        ),
        None => i18n("Server certificate has changed since the last connection."),
    }
}

/// Builds the dialog body for a TOFU certificate change reported by the embedded
/// IronRDP client.
///
/// The IronRDP path delivers both SHA-256 fingerprints structured (unlike the
/// FreeRDP path, which scrapes them from stdout), so both are always shown. The
/// wording matches [`certificate_changed_message`] so the two clients present an
/// identical "Certificate changed" dialog. (#324)
#[cfg(feature = "rdp-embedded")]
pub(crate) fn certificate_changed_dialog_body(
    new_fingerprint: &str,
    old_fingerprint: &str,
) -> String {
    i18n_f(
        "Server certificate has changed since the last connection.\n\nNew fingerprint: {}\nPreviously trusted: {}",
        &[&new_fingerprint, &old_fingerprint],
    )
}

/// Joins everything the client has printed so far, across both streams.
///
/// FreeRDP splits its diagnostics: `WLog` writes the `ERRCONNECT_*` codes to
/// stderr, while the certificate report goes to stdout through plain `printf`.
/// Classifying stderr alone therefore missed every certificate failure, which is
/// what made #324 present as "no errors, no warnings, no connection".
fn joined_client_output(stderr_lines: &StderrLines, stdout_lines: &StdoutLines) -> String {
    let mut joined = {
        let lines = stderr_lines.lock().unwrap_or_else(|e| e.into_inner());
        lines.join(" ")
    };
    {
        let lines = stdout_lines.lock().unwrap_or_else(|e| e.into_inner());
        if !lines.is_empty() {
            joined.push(' ');
            joined.push_str(&lines.join(" "));
        }
    }
    joined
}

/// Classifies captured FreeRDP output into a user-friendly error message.
///
/// Scans both streams for known FreeRDP failure patterns and returns an
/// appropriate localized message. Falls back to a generic message when the
/// failure reason is unrecognizable.
fn classify_freerdp_failure(
    stderr_lines: &StderrLines,
    stdout_lines: &StdoutLines,
    status_str: &str,
) -> FreerdpFailure {
    let joined = joined_client_output(stderr_lines, stdout_lines);
    classify_client_output(&joined, status_str)
}

/// Returns `true` when the client output shows the server dropped the session
/// during the RDP capabilities exchange — the signature of a minimal
/// rdpgfx/AVC-only server such as KRDP refusing the external client (issue #409).
///
/// FreeRDP's transport loop reports the connection state it failed in and the
/// generic run-loop failure separately, so both markers must be present: the
/// `CAPABILITIES_EXCHANGE` state name and `STATE_RUN_FAILED`. Requiring both
/// keeps an unrelated `STATE_RUN_FAILED` (which FreeRDP also logs for a broker
/// redirection or a mid-session transport drop) from being mis-read as this
/// case. The connection and sign-in have already succeeded by this phase, so the
/// earlier, more specific transport and authentication markers are checked ahead
/// of this one in [`classify_client_output`].
fn reports_minimal_server_rejection(joined: &str) -> bool {
    joined.contains("CAPABILITIES_EXCHANGE") && joined.contains("STATE_RUN_FAILED")
}

/// Maps joined client output to a failure, split out from the locking so the
/// pattern table is reachable from tests.
fn classify_client_output(joined: &str, status_str: &str) -> FreerdpFailure {
    if joined.contains("ERRCONNECT_LOGON_FAILURE")
        || joined.contains("LOGON_FAILURE")
        || joined.contains("ERRCONNECT_AUTHENTICATION_FAILED")
        || joined.contains("nla_recv_pdu")
            && (joined.contains("STATUS_LOGON_FAILURE") || joined.contains("0x00020014"))
    {
        FreerdpFailure::Error(i18n("Authentication failed: invalid username or password."))
    } else if joined.contains("ERRCONNECT_LOGON_TYPE_NOT_GRANTED") {
        FreerdpFailure::Error(i18n(
            "Access denied: you do not have permission to log on to this server via RDP.",
        ))
    } else if joined.contains("ERRCONNECT_ACCOUNT_LOCKED_OUT") {
        FreerdpFailure::Error(i18n(
            "Account is locked out. Wait a few minutes and try again.",
        ))
    } else if joined.contains("ERRCONNECT_ACCOUNT_DISABLED") {
        FreerdpFailure::Error(i18n("Account is disabled on the server."))
    } else if joined.contains("ERRCONNECT_PASSWORD_EXPIRED")
        || joined.contains("ERRCONNECT_PASSWORD_MUST_CHANGE")
    {
        FreerdpFailure::Error(i18n(
            "Password expired. Change the password on the server and try again.",
        ))
    } else if joined.contains("ERRCONNECT_HYBRID_REQUIRED_BY_SERVER")
        || joined.contains("HYBRID_REQUIRED_BY_SERVER")
    {
        // The server requires NLA (CredSSP/HYBRID). This is reached by the
        // #366 TLS-only fallback path: the embedded client's CredSSP was
        // rejected with STATUS_LOGON_FAILURE (0xc000006d), which is
        // indistinguishable from a wrong password, so the session was handed to
        // external FreeRDP pinned to `/sec:tls` on the KRdp/FreeRDP-3.32
        // HYBRID_EX hunch. A server that genuinely *requires* NLA then refuses
        // the TLS-only attempt with ERRCONNECT_HYBRID_REQUIRED_BY_SERVER —
        // meaning the original 0xc000006d really was a credential failure, not
        // the HYBRID_EX regression. Say so plainly instead of surfacing the raw
        // `exit status: 161`, which told the user nothing actionable.
        FreerdpFailure::Error(i18n(
            "This server requires Network Level Authentication. \
             The username or password is likely incorrect — check your credentials and try again.",
        ))
    } else if joined.contains("ERRCONNECT_CONNECT_TRANSPORT_FAILED")
        || joined.contains("connect_failed")
    {
        FreerdpFailure::Error(i18n(
            "Connection failed: server is unreachable. Check the host address and port.",
        ))
    } else if reports_minimal_server_rejection(joined) {
        // The TCP/TLS connection and sign-in succeeded, then the server tore it
        // down during the capabilities exchange: FreeRDP logs the connection
        // state it was in (`CAPABILITIES_EXCHANGE`) and `STATE_RUN_FAILED [-1]`.
        // A minimal screen-sharing peer such as KRDP implements only the
        // rdpgfx/AVC (EGFX) capability set and refuses the full standard RDP
        // caps the external FreeRDP client advertises in Demand Active; the
        // embedded IronRDP client negotiates only the EGFX caps and connects to
        // the same server. Tell the user which client to use (the UI calls it
        // the "Embedded" Client Mode) rather than leaving them with a bare
        // `exit status`. (issue #409)
        // One literal on purpose: a `\`-continued string drops the next line's
        // indent at compile time but xgettext keeps it, so the msgid would
        // never match the runtime text and the translation would never load.
        FreerdpFailure::Error(i18n(
            "The server rejected the external client during the capabilities exchange. This server (for example KRDP) only speaks the embedded client's protocol. Set the connection's Client Mode to Embedded and connect again.",
        ))
    } else if reports_changed_certificate(joined)
        || joined.contains("certificate not trusted")
        || joined.contains("Certificate") && joined.contains("denied")
    {
        FreerdpFailure::CertificateMismatch(i18n(
            "Server certificate has changed since the last connection.",
        ))
    } else if joined.contains("failed to open display") || joined.contains("xf_setup_x11") {
        // The X11 FreeRDP client could not open a display: on macOS the X11
        // `xfreerdp` build with no XQuartz/DISPLAY, which exits 136. The remedy
        // is the SDL FreeRDP client (`brew install freerdp` ships it), which
        // opens its own native window — auto-detection now prefers it on macOS
        // (`freerdp_launch_order`). Point the user at installing FreeRDP instead
        // of surfacing a bare `exit status: 136`. The precise cause goes to the
        // log; the user message reuses the existing install advice.
        tracing::warn!(
            protocol = "rdp",
            status = %status_str,
            "[FreeRDP] external X11 client could not open a display (no XQuartz/DISPLAY) — \
             install the SDL FreeRDP client (brew install freerdp)"
        );
        FreerdpFailure::Error(no_supported_freerdp_message())
    } else {
        FreerdpFailure::Error(i18n_f(
            "RDP connection failed ({}). Run with RUST_LOG=debug for details.",
            &[status_str],
        ))
    }
}

/// Polls a freshly launched external FreeRDP client for an early exit.
///
/// A real RDP session never terminates within the first few seconds. If the
/// external client exits that quickly it almost always failed to connect
/// (authentication failure, rejected certificate, unsupported codec, or the
/// wrong display backend). Without this watchdog the widget stayed in a
/// phantom `Connected` state while the user only saw a window flash and close.
///
/// Surfaces the exit as an `Error` (with the process status) instead. The real
/// failure reason is captured from both of the client's streams by
/// [`SafeFreeRdpLauncher::launch`]. (Fixes #177 follow-up: "it closes automatically")
///
/// Also watches stdout for the changed-certificate banner, which FreeRDP prints
/// before it stops to ask whether the new certificate is trusted. That is a
/// second, longer-lived job than catching an early exit — see the two deadlines
/// below — because a client asking a question can sit there indefinitely.
/// (Fixes #324)
#[expect(
    clippy::too_many_arguments,
    reason = "watchdog needs all shared state refs to detect and report early-exit and certificate failures"
)]
fn arm_external_exit_watchdog(
    process: Rc<RefCell<Option<std::process::Child>>>,
    state: Rc<RefCell<RdpConnectionState>>,
    on_state_changed: Rc<RefCell<Option<super::types::StateCallback>>>,
    on_error: Rc<RefCell<Option<super::types::ErrorCallback>>>,
    on_cert_changed: Rc<RefCell<Option<super::types::CertChangedCallback>>>,
    drawing_area: gtk4::DrawingArea,
    stderr_lines: StderrLines,
    stdout_lines: StdoutLines,
    host: String,
    port: u16,
) {
    // Poll every 500 ms for ~3 s. Long enough to catch an immediate auth/cert
    // Poll every 500 ms, against two deadlines, because the watchdog has two
    // jobs running on different time constants.
    //
    // An early *exit* means the connection failed: a real session never ends
    // within the first few seconds. Past that point a client that stops is the
    // user closing its window, so reporting that as a failure would be wrong —
    // the exit check stops at EXIT_WATCH_POLLS, where it has always stopped.
    //
    // A *stall* has no such bound. FreeRDP prints the changed-certificate banner
    // as soon as the TLS handshake finishes and then waits for an answer, and
    // behind an RD Gateway or a slow link that is well past three seconds. The
    // certificate check therefore keeps looking until CERT_WATCH_POLLS. Stdin is
    // `/dev/null`, so the client normally declines and exits by itself well
    // inside the exit window; this is the backstop for one that does not.
    const POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(500);
    const EXIT_WATCH_POLLS: u32 = 6;
    const CERT_WATCH_POLLS: u32 = 60;

    let report = ExternalFailureCells {
        state: state.clone(),
        on_state_changed,
        on_error,
        on_cert_changed,
        drawing_area,
        host: host.clone(),
        port,
    };
    let mut polls = 0u32;
    glib::timeout_add_local(POLL_INTERVAL, move || {
        // Stop if the session ended elsewhere (the user disconnected, or an
        // error was already reported). During the early-exit grace window the
        // state is still Connecting: the watchdog promotes it to Connected once
        // the client proves it stays alive, so a client that dies inside the
        // window is reported as a failed connection, never a connected one the
        // sidebar would show green.
        if matches!(
            *state.borrow(),
            RdpConnectionState::Error | RdpConnectionState::Disconnected
        ) {
            return glib::ControlFlow::Break;
        }
        polls += 1;

        let certificate_changed = polls <= CERT_WATCH_POLLS && {
            let lines = stdout_lines.lock().unwrap_or_else(|e| e.into_inner());
            reports_changed_certificate(&lines.join(" "))
        };
        if certificate_changed {
            tracing::info!(
                protocol = "rdp",
                %host,
                port,
                "[FreeRDP] Server certificate changed — stopping the client and asking the user"
            );
            // Whatever the client is waiting on, it will not arrive through
            // these pipes. Move the decision into the GUI and stop the process.
            if let Some(mut child) = process.borrow_mut().take() {
                let _ = child.kill();
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
            }
            let failure =
                FreerdpFailure::CertificateMismatch(certificate_changed_message(&stdout_lines));
            report_external_failure(&report, &failure);
            return glib::ControlFlow::Break;
        }

        let exit_status = match process.borrow_mut().as_mut() {
            Some(child) => child.try_wait().ok().flatten(),
            None => return glib::ControlFlow::Break,
        };

        // The client has outlived the early-exit window without dying, so the
        // session is really up: promote Connecting → Connected now (the launch
        // left it Connecting on purpose). The sidebar only turns connected here,
        // after the client has proved itself.
        let still_connecting = matches!(*state.borrow(), RdpConnectionState::Connecting);
        if exit_status.is_none() && EXIT_WATCH_POLLS < polls && still_connecting {
            announce_external_connected(&report);
        }

        // The external client sometimes does not exit when its window is closed
        // or the session drops — the SDL client against KRdp logs
        // `client_auto_reconnect_ex: Network disconnect!` / `CONNECT_CANCELLED`
        // and keeps the process alive, so `try_wait` above never reports an exit
        // and the tab stayed on "running in external window" forever (issue
        // #366). We are only here because the session WAS established (the state
        // guard above is Connected), so a disconnect line means the session has
        // ended: kill the process and move the GUI to Disconnected. Only act
        // after the early-exit window so a transient start-up line is not read
        // as an established session dropping.
        if EXIT_WATCH_POLLS < polls && exit_status.is_none() {
            let disconnected = {
                // Only the tail matters and the buffers are unbounded Vecs, so
                // scan the last few lines instead of re-joining the whole thing
                // every 500 ms for the life of the session.
                let err = stderr_lines.lock().unwrap_or_else(|e| e.into_inner());
                let out = stdout_lines.lock().unwrap_or_else(|e| e.into_inner());
                let tail = |v: &[String]| -> bool {
                    v.iter().rev().take(20).any(|l| {
                        l.contains("Network disconnect")
                            || l.contains("ERRCONNECT_CONNECT_CANCELLED")
                    })
                };
                tail(&err) || tail(&out)
            };
            if disconnected {
                tracing::info!(
                    protocol = "rdp",
                    %host,
                    port,
                    "[FreeRDP] External client reported a disconnect without exiting — \
                     ending the session and freeing the tab"
                );
                if let Some(mut child) = process.borrow_mut().take() {
                    let _ = child.kill();
                    std::thread::spawn(move || {
                        let _ = child.wait();
                    });
                }
                *report.state.borrow_mut() = RdpConnectionState::Disconnected;
                report.drawing_area.queue_draw();
                let scb = report.on_state_changed.borrow_mut().take();
                if let Some(ref cb) = scb {
                    cb(RdpConnectionState::Disconnected);
                }
                *report.on_state_changed.borrow_mut() = scb;
                return glib::ControlFlow::Break;
            }
        }

        if let Some(status) = exit_status {
            // Reap the dead child so disconnect() doesn't try to wait on it again.
            *process.borrow_mut() = None;

            if EXIT_WATCH_POLLS < polls {
                // Outside the early-exit window the connection had been
                // established, so this is the session ending, not a connection
                // failing — do not surface it as an error. But the GUI is still
                // showing the external-connected state, so it must be moved to
                // Disconnected or the tab hangs on "Starting RDP…" after the
                // client window closes (issue #366: an SDL/xfreerdp session to
                // KRdp that ends after the window closes left the tab stuck).
                tracing::debug!(
                    protocol = "rdp",
                    status = %status,
                    "[FreeRDP] External client exited after the early-failure window — session ended"
                );
                *report.state.borrow_mut() = RdpConnectionState::Disconnected;
                report.drawing_area.queue_draw();
                let scb = report.on_state_changed.borrow_mut().take();
                if let Some(ref cb) = scb {
                    cb(RdpConnectionState::Disconnected);
                }
                *report.on_state_changed.borrow_mut() = scb;
                return glib::ControlFlow::Break;
            }

            let status_str = status.to_string();
            tracing::error!(
                protocol = "rdp",
                status = %status_str,
                "[FreeRDP] External client exited shortly after launch — connection failed"
            );

            let failure = classify_freerdp_failure(&stderr_lines, &stdout_lines, &status_str);
            report_external_failure(&report, &failure);

            return glib::ControlFlow::Break;
        }

        // The exit and disconnect checks above must keep running for the whole
        // session, so this loop continues as long as the state guard holds it
        // Connected — it is `disconnect()` / a reported failure / a caught exit
        // that ends it, not a fixed deadline (issue #366: a long session that
        // outlived the old 30s cap left the tab stuck when its window closed).
        // Only the certificate-stall check is time-bounded; once past its window
        // the loop keeps polling for exit/disconnect at the slower cadence.
        glib::ControlFlow::Continue
    });
}

/// The widget cells [`report_external_failure`] needs to surface a failure.
struct ExternalFailureCells {
    state: Rc<RefCell<RdpConnectionState>>,
    on_state_changed: Rc<RefCell<Option<super::types::StateCallback>>>,
    on_error: Rc<RefCell<Option<super::types::ErrorCallback>>>,
    on_cert_changed: Rc<RefCell<Option<super::types::CertChangedCallback>>>,
    drawing_area: gtk4::DrawingArea,
    host: String,
    port: u16,
}

/// Moves the widget into the error state and reports the failure to the GUI.
///
/// Every callback goes through take-invoke-restore: a callback may close the tab
/// and re-enter the same cell, which would otherwise panic with `BorrowMutError`.
///
/// A `CertificateMismatch` with no certificate callback registered falls through
/// to the error callback. An `Error` state carrying no message at all is
/// indistinguishable from a frozen window, and the certificate branch is reached
/// from the watchdog, which cannot know what the embedder wired up.
fn report_external_failure(cells: &ExternalFailureCells, failure: &FreerdpFailure) {
    *cells.state.borrow_mut() = RdpConnectionState::Error;
    cells.drawing_area.queue_draw();

    let scb = cells.on_state_changed.borrow_mut().take();
    if let Some(ref cb) = scb {
        cb(RdpConnectionState::Error);
    }
    *cells.on_state_changed.borrow_mut() = scb;

    let message = match *failure {
        FreerdpFailure::CertificateMismatch(ref msg) => {
            let ccb = cells.on_cert_changed.borrow_mut().take();
            let handled = ccb.is_some();
            if let Some(ref cb) = ccb {
                cb(&cells.host, cells.port, msg);
            }
            *cells.on_cert_changed.borrow_mut() = ccb;
            if handled {
                return;
            }
            msg
        }
        FreerdpFailure::Error(ref msg) => msg,
    };

    let ecb = cells.on_error.borrow_mut().take();
    if let Some(ref cb) = ecb {
        cb(message);
    }
    *cells.on_error.borrow_mut() = ecb;
}

/// Promotes the widget to Connected once the external client has outlived the
/// early-exit window.
///
/// Called by the exit watchdog rather than at launch, so a client that dies
/// inside the grace period (e.g. the macOS X11 `xfreerdp` that exits with
/// status 136 because it has no display) is reported as a failed connection and
/// the sidebar never shows it connected.
fn announce_external_connected(cells: &ExternalFailureCells) {
    *cells.state.borrow_mut() = RdpConnectionState::Connected;
    cells.drawing_area.queue_draw();
    super::with_callback(&cells.on_state_changed, |callback| {
        callback(RdpConnectionState::Connected);
    });
}

/// Reports how the embedded FreeRDP client's process ended.
///
/// An exit inside [`super::thread::EMBEDDED_EARLY_EXIT_WINDOW`] is a failed
/// connection, classified from the client's stderr the way the external
/// client's early exit is. A later exit is the session ending. Before the exit
/// was watched at all, either one left the tab showing "Connected" over a client
/// that was gone (issue #351).
fn report_embedded_client_exit(exit: &EmbeddedClientExit, cells: &ExternalFailureCells) {
    let status = exit.status.to_string();
    // Bounded, and FreeRDP's own output: the args file is never read back, and
    // a line quoting a password switch never made it into the tail.
    let stderr_excerpt = tail_excerpt(&exit.stderr_tail, EMBEDDED_STDERR_LOG_BYTES);
    tracing::debug!(
        protocol = "rdp",
        status = %status,
        running_ms = exit.running_for.as_millis(),
        stderr_tail = %stderr_excerpt,
        "[FreeRDP] Embedded client exited"
    );
    if embedded_exit_is_failure(exit.running_for) {
        tracing::error!(
            protocol = "rdp",
            status = %status,
            "[FreeRDP] Embedded client exited right after launch — connection failed"
        );
        let failure = classify_client_output(&exit.stderr_tail, &status);
        report_external_failure(cells, &failure);
    } else {
        tracing::info!(protocol = "rdp", status = %status, "[FreeRDP] Embedded session ended");
        *cells.state.borrow_mut() = RdpConnectionState::Disconnected;
        cells.drawing_area.queue_draw();
        super::with_callback(&cells.on_state_changed, |callback| {
            callback(RdpConnectionState::Disconnected);
        });
    }
}

/// Tells the user which FreeRDP was refused, once per launch (issue #351).
///
/// Only a version that was read is named; a client whose version could not be
/// read is covered by the error that follows on its own.
pub(crate) fn warn_unsupported_freerdp(version: Option<rustconn_core::protocol::FreeRdpVersion>) {
    if let Some(version) = version {
        crate::toast::show_warning_toast_on_active_window(&i18n_f(
            "FreeRDP {} is not supported. Install FreeRDP 3.",
            &[&version.to_string()],
        ));
    }
}

/// The error for a launch that found no FreeRDP 3 client.
pub(crate) fn no_supported_freerdp_message() -> String {
    i18n("RDP connection failed. Install FreeRDP 3 for external RDP sessions.")
}

/// Why a connection has to use FreeRDP instead of the embedded IronRDP client.
///
/// Turned into a translated sentence by [`Self::message`]. The reason used to be
/// a formatted `Debug` dump — "Security layer Tls / TLS level None requires
/// FreeRDP (IronRDP only supports TLS 1.2+)" — shown untranslated, and for a
/// TLS-only connection it did not even name the cause (issue #351).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FreeRdpRequirement {
    /// The legacy RDP security layer, which has no TLS at all
    LegacyRdpSecurity,
    /// TLS without Network Level Authentication
    TlsWithoutNla,
    /// A TLS security level below 2, which allows TLS 1.0 and 1.1
    LegacyTls,
    /// A RemoteApp (RAIL) program, which IronRDP cannot host
    RemoteApp,
    /// Audio left playing on the remote computer, which IronRDP cannot request
    RemoteAudio,
    /// The local microphone, in a build without `rdp-audio` to capture it
    Microphone,
}

impl FreeRdpRequirement {
    /// The first cause that sends `config` to FreeRDP, in the order the
    /// connection editor lists them, or `None` when IronRDP can serve it.
    fn of(config: &RdpConfig) -> Option<Self> {
        if matches!(
            config.security_layer,
            rustconn_core::models::RdpSecurityLayer::Rdp
        ) {
            return Some(Self::LegacyRdpSecurity);
        }
        if config.security_layer.requires_freerdp() {
            return Some(Self::TlsWithoutNla);
        }
        if config.tls_security_level.is_some_and(|level| level < 2) {
            return Some(Self::LegacyTls);
        }
        if config
            .remote_app_program
            .as_ref()
            .is_some_and(|program| !program.is_empty())
        {
            return Some(Self::RemoteApp);
        }
        if config.audio_mode.requires_freerdp() {
            return Some(Self::RemoteAudio);
        }
        // The embedded client carries the microphone itself when the GUI can
        // capture (`rdp-audio`).
        if config.microphone_enabled && !cfg!(feature = "rdp-audio") {
            return Some(Self::Microphone);
        }
        None
    }

    /// The notice shown when the connection switches to FreeRDP.
    fn message(self) -> String {
        match self {
            Self::LegacyRdpSecurity => i18n(
                "The embedded client does not support the legacy RDP security layer. Using FreeRDP instead.",
            ),
            Self::TlsWithoutNla => {
                i18n("The embedded client does not support TLS without NLA. Using FreeRDP instead.")
            }
            Self::LegacyTls => i18n(
                "The embedded client does not support TLS security levels below 2. Using FreeRDP instead.",
            ),
            Self::RemoteApp => {
                i18n("The embedded client does not support RemoteApp. Using FreeRDP instead.")
            }
            Self::RemoteAudio => i18n(
                "The embedded client does not support playing audio on the remote computer. Using FreeRDP instead.",
            ),
            Self::Microphone => i18n(
                "The embedded client does not support microphone redirection. Using FreeRDP instead.",
            ),
        }
    }
}

/// Groups the shared state references needed by `handle_ironrdp_error`.
///
/// Replaces the 13-parameter function signature with a single context struct,
/// improving readability and reducing clippy `too_many_arguments` warnings.
#[cfg(feature = "rdp-embedded")]
#[derive(Clone)]
pub(super) struct RdpConnectionContext {
    pub state: Rc<RefCell<RdpConnectionState>>,
    pub drawing_area: gtk4::DrawingArea,
    pub toolbar: gtk4::Box,
    pub on_state_changed: Rc<RefCell<Option<super::types::StateCallback>>>,
    pub on_error: Rc<RefCell<Option<super::types::ErrorCallback>>>,
    pub on_fallback: Rc<RefCell<Option<super::types::FallbackCallback>>>,
    pub on_legacy_security_required: Rc<RefCell<Option<super::types::LegacySecurityCallback>>>,
    pub on_cert_changed: Rc<RefCell<Option<super::types::CertChangedCallback>>>,
    pub is_embedded: Rc<RefCell<bool>>,
    pub is_ironrdp: Rc<RefCell<bool>>,
    pub ironrdp_tx: Rc<RefCell<Option<tokio::sync::mpsc::UnboundedSender<RdpClientCommand>>>>,
    pub client_ref: Rc<RefCell<Option<rustconn_core::rdp_client::RdpClient>>>,
    pub fallback_config: Rc<RefCell<Option<RdpConfig>>>,
    pub fallback_process: Rc<RefCell<Option<std::process::Child>>>,
    pub clipboard_monitor: ClipboardMonitorSlot,
    /// Whether we already attempted a retry without GFX pipeline.
    /// Prevents infinite retry loops. (Issue #218)
    pub gfx_retry_attempted: Rc<RefCell<bool>>,
    /// Whether we already handed this connection to external FreeRDP pinned to
    /// TLS for the KRdp/FreeRDP-3.32 HYBRID_EX regression. Fired once so a
    /// server that rejects the TLS-only path too shows the real auth error with
    /// the KRdp advice instead of looping. (Issue #366)
    pub tls_only_fallback_attempted: Rc<RefCell<bool>>,
    /// Reconnect callback — triggers a fresh `connect()` with the (now-modified)
    /// stored config. Shared with the reconnect button.
    pub on_reconnect: Rc<RefCell<Option<Box<dyn Fn() + 'static>>>>,
    /// Current widget connection generation, used to invalidate stale consent.
    pub connection_generation: Rc<RefCell<u64>>,
    /// Generation that produced this error and consent request.
    pub generation: u64,
    /// The banner shown while disconnected, and its label, which counts the
    /// automatic reconnection attempts.
    pub reconnect_banner: gtk4::Box,
    pub reconnect_label: gtk4::Label,
    /// Automatic reconnection attempts since the connection dropped; `0` when
    /// none is under way. Shared with the widget, across connects.
    pub auto_reconnect_attempt: Rc<std::cell::Cell<u32>>,
    /// The pending automatic reconnection attempt.
    pub auto_reconnect_timer: Rc<RefCell<Option<glib::SourceId>>>,
    /// Set by the GFX→Legacy retry so the reconnect it triggers keeps
    /// `force_legacy_graphics` on; cleared and consumed by `reconnect()`.
    /// Shared with the widget because the retry's reconnect goes through a fresh
    /// `connect()` with a new polling loop (#218).
    pub force_legacy_next_reconnect: Rc<std::cell::Cell<bool>>,
}

/// Shared widget state needed to launch an external RDP process after consent.
#[derive(Clone)]
struct ExternalLaunchContext {
    process: Rc<RefCell<Option<std::process::Child>>>,
    stderr_lines: Rc<RefCell<Option<StderrLines>>>,
    stdout_lines: Rc<RefCell<Option<StdoutLines>>>,
    state: Rc<RefCell<RdpConnectionState>>,
    is_embedded: Rc<RefCell<bool>>,
    drawing_area: gtk4::DrawingArea,
    on_state_changed: Rc<RefCell<Option<super::types::StateCallback>>>,
    on_error: Rc<RefCell<Option<super::types::ErrorCallback>>>,
    on_fallback: Rc<RefCell<Option<super::types::FallbackCallback>>>,
    on_cert_changed: Rc<RefCell<Option<super::types::CertChangedCallback>>>,
    connection_generation: Rc<RefCell<u64>>,
    generation: u64,
}

impl ExternalLaunchContext {
    fn is_current(&self) -> bool {
        *self.connection_generation.borrow() == self.generation
    }
}

impl super::EmbeddedRdpWidget {
    /// Detects if wlfreerdp is available for embedded mode
    #[must_use]
    pub fn detect_wlfreerdp() -> bool {
        crate::embedded_rdp::detect::detect_wlfreerdp()
    }

    /// Captures the widget state an external-launch continuation needs.
    fn external_launch_context(&self, generation: u64) -> ExternalLaunchContext {
        ExternalLaunchContext {
            process: self.process.clone(),
            stderr_lines: self.stderr_lines.clone(),
            stdout_lines: self.stdout_lines.clone(),
            state: self.state.clone(),
            is_embedded: self.is_embedded.clone(),
            drawing_area: self.drawing_area.clone(),
            on_state_changed: self.on_state_changed.clone(),
            on_error: self.on_error.clone(),
            on_fallback: self.on_fallback.clone(),
            on_cert_changed: self.on_cert_changed.clone(),
            connection_generation: self.connection_generation.clone(),
            generation,
        }
    }

    /// Requests consent for a connection explicitly configured for RDP Security.
    fn request_configured_legacy_security_consent(&self, config: &RdpConfig, generation: u64) {
        let context = self.external_launch_context(generation);
        let config = config.clone();
        let decision_context = context.clone();
        let decision: super::types::LegacySecurityDecision = Box::new(move |accepted| {
            if !decision_context.is_current() {
                tracing::debug!(
                    protocol = "rdp",
                    generation,
                    "Ignoring stale legacy-security decision"
                );
                return;
            }
            if accepted {
                let _ = Self::launch_external_with_context(&decision_context, &config, true);
            } else {
                Self::report_external_error(
                    &decision_context,
                    &i18n("Connection cancelled because the server requires legacy RDP security."),
                );
            }
        });
        Self::invoke_legacy_security_callback(
            &self.on_legacy_security_required,
            decision,
            &context,
        );
    }

    /// Invokes the UI consent callback, rejecting safely when none is installed.
    fn invoke_legacy_security_callback(
        callback_cell: &Rc<RefCell<Option<super::types::LegacySecurityCallback>>>,
        decision: super::types::LegacySecurityDecision,
        context: &ExternalLaunchContext,
    ) {
        let callback = callback_cell.borrow_mut().take();
        if let Some(callback) = callback {
            callback(decision);
            *callback_cell.borrow_mut() = Some(callback);
        } else {
            tracing::warn!(
                protocol = "rdp",
                "Legacy security consent handler is missing"
            );
            if context.is_current() {
                decision(false);
            }
        }
    }

    /// Resets the View Only toggle and stores the configuration of a new attempt.
    ///
    /// Every attempt starts with normal input and no View Only eye. The
    /// configured mode is applied only when an embedded client reports
    /// Connected (both handlers in [`Self::connect`]): View Only gates the
    /// embedded input path alone, so a session that falls back to or runs as
    /// the external client must not show the toggle or the tab eye.
    /// `set_active` emits only on change, and the toggle's handler keeps the
    /// input gate, the jiggler and the eye-marker callback in step.
    ///
    /// The reset comes **before** the store: the toggle's handler writes its
    /// state into the stored configuration, so resetting afterwards turned the
    /// `view_only` of a reconnect (including the automatic resolution
    /// reconnect) into `false` and gave input back to an observer.
    fn begin_attempt(&self, config: &RdpConfig) {
        self.view_only.set(false);
        self.view_only_button.set_active(false);
        *self.config.borrow_mut() = Some(config.clone());
    }

    /// Connects to an RDP server
    ///
    /// This method attempts to use wlfreerdp for embedded mode first.
    /// If wlfreerdp is not available or fails, it falls back to xfreerdp in external mode.
    ///
    /// # Arguments
    ///
    /// * `config` - The RDP connection configuration
    ///
    /// # Errors
    ///
    /// Returns error if connection fails or no FreeRDP client is available
    pub fn connect(&self, config: &RdpConfig) -> Result<(), EmbeddedRdpError> {
        // Every attempt gets a generation, including direct external launches,
        // so decisions from an older consent dialog cannot reuse credentials.
        let generation = {
            let mut counter = self.connection_generation.borrow_mut();
            *counter += 1;
            *counter
        };
        tracing::debug!(
            protocol = "rdp",
            widget_id = self.widget_id,
            generation,
            "connect() called"
        );

        self.begin_attempt(config);

        // Tailor the toolbar to the server OS: a Linux server hides the
        // Windows-only admin tools and shell launchers (issue #366).
        self.apply_server_os(config.server_os);

        // Update state
        self.set_state(RdpConnectionState::Connecting);

        // The card stands in for the status text until the first frame. An
        // automatic reconnect keeps the stale frame and its banner instead.
        if self.auto_reconnect_attempt.get() == 0 {
            let target = match config.username.as_deref() {
                Some(user) if !user.is_empty() => format!("{user}@{}", config.host),
                _ => config.host.clone(),
            };
            self.connecting.arm(&target);
        }

        if matches!(
            config.security_layer,
            rustconn_core::models::RdpSecurityLayer::Rdp
        ) {
            self.request_configured_legacy_security_consent(config, generation);
            return Ok(());
        }

        // Check if IronRDP embedded mode is available
        // This is determined at compile time via the rdp-embedded feature flag
        if Self::is_ironrdp_available() {
            // Skip IronRDP when the connection needs something only FreeRDP can
            // do: the RDP security layer, TLS without NLA, a TLS security level
            // below 2, RemoteApp, or "Play on the remote computer", which needs
            // INFO_REMOTECONSOLEAUDIO that ironrdp-connector never sets (issue
            // #245). The user is told which, in their language (issue #351).
            if let Some(requirement) = FreeRdpRequirement::of(config) {
                tracing::info!(
                    protocol = "rdp",
                    requirement = ?requirement,
                    security_layer = ?config.security_layer,
                    tls_security_level = ?config.tls_security_level,
                    audio_mode = ?config.audio_mode,
                    remote_app = config.remote_app_program.as_ref().is_some_and(|p| !p.is_empty()),
                    "Skipping IronRDP: this connection needs FreeRDP"
                );
                self.report_fallback(&requirement.message());
            } else {
                // extra_args are FreeRDP command-line options; the embedded
                // IronRDP client has no command line to put them on, so they
                // are dropped here. Say so instead of letting the user think
                // their /sound or /audio-mode override took effect (issue #245).
                if !config.extra_args.is_empty() {
                    tracing::warn!(
                        protocol = "rdp",
                        arg_count = config.extra_args.len(),
                        "Custom FreeRDP arguments ignored — the embedded client takes no command line"
                    );
                    crate::toast::show_warning_toast_on_active_window(&i18n(
                        "Custom FreeRDP arguments are ignored by the embedded client. \
                         Set the RDP client mode to External to apply them.",
                    ));
                }

                // Try IronRDP embedded mode first
                match self.connect_ironrdp(config) {
                    Ok(()) => {
                        return Ok(());
                    }
                    Err(e) => {
                        // Log the error and fall back to FreeRDP
                        let reason = format!("IronRDP connection failed: {e}");
                        self.report_fallback(&reason);
                        self.cleanup_embedded_mode();
                    }
                }
            }
        } else {
            // IronRDP not available, notify user
            self.report_fallback("Native RDP client not available, using FreeRDP external mode");
        }

        // Try wlfreerdp for embedded-like experience
        // Skip embedded mode for RemoteApp — RAIL requires its own window management
        // which is incompatible with Wayland subsurface embedding.
        let is_remote_app = config
            .remote_app_program
            .as_ref()
            .is_some_and(|p| !p.is_empty());

        // Skip embedded wlfreerdp when an RD Gateway is configured. The embedded
        // thread (see `thread.rs`) does not emit gateway arguments, so it would
        // connect straight to the gateway host on 3389 without tunnelling and
        // render a broken session. Gateway routing exists only in the IronRDP
        // path (MS-TSGU) and in the external launcher's argument builder.
        let has_gateway = config
            .gateway_hostname
            .as_ref()
            .is_some_and(|h| !h.is_empty());

        if Self::detect_wlfreerdp() && !is_remote_app && !has_gateway {
            match self.connect_embedded(config) {
                Ok(()) => {
                    // Check if fallback was triggered by the thread. Asked
                    // without keeping the cell borrowed: cleaning up takes the
                    // thread out of it. A failure the thread reports later
                    // reaches the same fallback through the polling loop.
                    let fallback = self
                        .freerdp_thread
                        .borrow()
                        .as_ref()
                        .is_some_and(FreeRdpThread::fallback_triggered);
                    if fallback {
                        // Fallback was triggered, clean up and try external mode
                        self.cleanup_embedded_mode();
                        return self.connect_external_with_notification(config);
                    }
                    return Ok(());
                }
                Err(e) => {
                    // Log the error and fall back to external mode
                    let reason = format!("Embedded RDP failed: {e}");
                    self.report_fallback(&reason);
                    self.cleanup_embedded_mode();
                }
            }
        }

        // Fall back to external mode (xfreerdp)
        self.connect_external_with_notification(config)
    }

    /// Checks if IronRDP native client is available
    ///
    /// This is determined at compile time via the `rdp-embedded` feature flag.
    /// When IronRDP dependencies are resolved, this will return true.
    #[must_use]
    pub fn is_ironrdp_available() -> bool {
        crate::embedded_rdp::detect::is_ironrdp_available()
    }

    /// Connects using IronRDP native client
    ///
    /// This method uses the pure Rust IronRDP library for true embedded
    /// RDP rendering within the GTK widget.
    #[cfg(feature = "rdp-embedded")]
    pub(super) fn connect_ironrdp(&self, config: &RdpConfig) -> Result<(), EmbeddedRdpError> {
        use rustconn_core::rdp_client::{RdpClient, RdpClientConfig};

        // When rd-gateway feature is disabled and gateway is configured,
        // fall back to external xfreerdp which supports gateway.
        #[cfg(not(feature = "rd-gateway"))]
        if config
            .gateway_hostname
            .as_ref()
            .is_some_and(|h| !h.is_empty())
        {
            tracing::warn!(
                protocol = "rdp",
                host = %config.host,
                gateway = ?config.gateway_hostname,
                "RD Gateway configured but rd-gateway feature disabled — \
                 falling back to external client"
            );
            return Err(EmbeddedRdpError::GatewayNotSupported);
        }

        // A gateway target on a non-standard port cannot be tunnelled by
        // `ironrdp-mstsgu` (see MSTSGU_TUNNEL_PORT) — hand it to the external
        // client instead of silently connecting to the wrong port.
        #[cfg(feature = "rd-gateway")]
        if config.port != MSTSGU_TUNNEL_PORT
            && config
                .gateway_hostname
                .as_ref()
                .is_some_and(|h| !h.is_empty())
        {
            tracing::info!(
                protocol = "rdp",
                host = %config.host,
                port = config.port,
                "RD Gateway target port is not 3389 — using the external client"
            );
            return Err(EmbeddedRdpError::GatewayNotSupported);
        }

        // The public connect entry point already assigned this attempt's
        // generation; direct tests may use generation zero.
        let generation = *self.connection_generation.borrow();

        // A new session starts with a clean clipboard file-transfer state.
        // `disconnect()` clears it too, but a session the server drops ends in
        // the polling loop's `Disconnected`/error branch, and every reconnect
        // route (the Reconnect button, a network-change reconnect, a
        // cert-accept reconnect, the IronRDP-error fallback) calls `connect()`
        // directly without going through `disconnect()` first. Without this,
        // a batch cut off mid-download stays in `downloads`, so
        // `holds_local_announce()` is still true in the reconnected session —
        // whose clipboard monitor shares this same `Rc` — and every local
        // clipboard change is silently deferred forever (issue #390, review
        // finding: hold surviving reconnect).
        //
        // `folder_pick_pending` is preserved rather than dropped by `clear()`:
        // an open folder picker's callback holds the same `Rc` and resolves on
        // its own regardless of which session is live by then, but it is the
        // very flag protecting the window between focus returning from the
        // picker and that callback running. Dropping it here would open that
        // window back up for exactly the length of a reconnect, so the safer
        // choice is to carry it over rather than assume the callback's own
        // cleanup makes it moot.
        {
            let mut transfer = self.file_transfer.borrow_mut();
            let folder_pick_pending = transfer.folder_pick_pending;
            transfer.clear();
            transfer.folder_pick_pending = folder_pick_pending;
        }
        self.save_files_button.set_visible(false);
        self.save_files_button.set_sensitive(true);

        // Get actual widget size for initial resolution. The remote desktop is
        // requested at the widget's LOGICAL size (Auto = 1.0×) so we don't push
        // scale-factor-inflated device resolutions over the network; the
        // framebuffer is upscaled locally for HiDPI. Explicit Display Scale
        // values raise the remote resolution for a sharper image.
        let effective_scale = config
            .scale_override
            .resolved_scale(super::widget_fractional_scale(&self.drawing_area));
        // Base DPI scale as a percentage (e.g. 2.0 → 200). With Display Scale =
        // Auto this is 100 (native rendering on the logical-sized desktop).
        #[expect(
            clippy::cast_possible_truncation,
            reason = "RDP scale percent is a small value (100–300) that fits u16"
        )]
        let base_scale_percent = super::rdp_scale_percent(effective_scale) as u16;
        // Resolve the initial resolution AND the DPI scale through the shared
        // core helper, so the connect path matches the resize / Fit-resolution
        // paths. For a small window (logical < 640x480) it requests a >=minimum
        // desktop at a fixed 100% DPI and lets the viewer downscale the frame —
        // so the cursor/UI stay normal-sized and content is dense, instead of a
        // huge 200%-DPI cursor on a cramped ~373x270 logical desktop.
        let (actual_width, actual_height, rdp_scale_percent) = {
            let w = self.drawing_area.width();
            let h = self.drawing_area.height();
            if w > 100 && h > 100 {
                // Convert CSS pixels to device pixels using effective scale
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "value range fits the target type and is non-negative by construction in this code path"
                )]
                let device_w = (f64::from(w.unsigned_abs()) * effective_scale) as u32;
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "value range fits the target type and is non-negative by construction in this code path"
                )]
                let device_h = (f64::from(h.unsigned_abs()) * effective_scale) as u32;
                let req = rustconn_core::display_geometry::desktop_request_for_area(
                    device_w,
                    device_h,
                    640,
                    480,
                    base_scale_percent,
                );
                // Even dimensions + resolution ceiling (see round_rdp_desktop);
                // the helper already guarantees >= 640x480.
                let (width, height) = super::round_rdp_desktop(req.width, req.height);
                (width, height, u32::from(req.scale_percent))
            } else {
                // Widget not yet realized, use config values at the base scale.
                (config.width, config.height, u32::from(base_scale_percent))
            }
        };

        tracing::debug!(
            protocol = "rdp",
            host = %config.host,
            port = config.port,
            "Attempting IronRDP connection"
        );

        tracing::debug!(
            protocol = "rdp",
            width = actual_width,
            height = actual_height,
            "Using widget-size resolution"
        );
        tracing::debug!(
            protocol = "rdp",
            effective_scale = format_args!("{:.2}", effective_scale),
            desktop_scale_factor = rdp_scale_percent,
            "Scale configuration"
        );
        tracing::debug!(
            protocol = "rdp",
            has_username = config.username.is_some(),
            has_domain = config.domain.is_some(),
            has_password = config.password.is_some(),
            "Credential status"
        );

        // Log shared folders configuration
        if !config.shared_folders.is_empty() {
            tracing::debug!(
                protocol = "rdp",
                folder_count = config.shared_folders.len(),
                "Configuring shared folders via RDPDR"
            );
            for folder in &config.shared_folders {
                tracing::debug!(
                    protocol = "rdp",
                    share_name = %folder.share_name,
                    local_path = %folder.local_path.display(),
                    "Shared folder"
                );
            }
        }

        // Convert EmbeddedSharedFolder to SharedFolder for RdpClientConfig
        let shared_folders: Vec<rustconn_core::rdp_client::SharedFolder> = config
            .shared_folders
            .iter()
            .map(|f| rustconn_core::rdp_client::SharedFolder::new(&f.share_name, &f.local_path))
            .collect();

        // Convert GUI config to RdpClientConfig using actual widget size
        let mut client_config = RdpClientConfig::new(&config.host)
            .with_port(config.port)
            .with_resolution(
                crate::utils::dimension_to_u16(actual_width),
                crate::utils::dimension_to_u16(actual_height),
            )
            .with_clipboard_direction(config.clipboard_direction)
            .with_shared_folders(shared_folders)
            .with_printer(config.printer_enabled)
            // Only `Local` means "this client plays the stream". `Remote` never
            // reaches here — it forces the FreeRDP path, because IronRDP cannot
            // signal INFO_REMOTECONSOLEAUDIO (issue #245).
            .with_audio(config.audio_mode.is_local_playback())
            .with_performance_mode(config.performance_mode)
            .with_color_depth(config.performance_mode.color_depth())
            .with_scale_factor(rdp_scale_percent);
        // The microphone needs the GUI to capture, which `rdp-audio` builds in;
        // without it the session goes to FreeRDP (`FreeRdpRequirement`).
        client_config.microphone_enabled = cfg!(feature = "rdp-audio") && config.microphone_enabled;
        client_config.load_balance_info = config.load_balance_info.clone();

        if let Some(ref username) = config.username {
            client_config = client_config.with_username(username);
        }

        if let Some(ref password) = config.password {
            client_config = client_config.with_password(password.expose_secret());
        }

        if let Some(ref domain) = config.domain {
            client_config = client_config.with_domain(domain);
        }

        // Disable NLA (CredSSP) when credentials are incomplete — CredSSP
        // requires both username and password; empty identity causes
        // "Got empty identity" error. The server will prompt instead.
        if config.username.is_none() || config.password.is_none() {
            tracing::debug!(
                protocol = "rdp",
                has_username = config.username.is_some(),
                has_password = config.password.is_some(),
                "Disabling NLA: credentials incomplete"
            );
            client_config = client_config.with_nla(false);
        }

        if let Some(klid) = config.keyboard_layout {
            client_config = client_config.with_keyboard_layout(klid);
        }

        // Route the session through the RD Gateway (MS-TSGU) when one is
        // configured. Without this the embedded client resolved and dialled the
        // target host directly, which cannot work for hosts that only exist
        // behind the gateway (issue #246).
        #[cfg(feature = "rd-gateway")]
        if let Some(ref gw_host) = config.gateway_hostname
            && !gw_host.is_empty()
        {
            tracing::info!(
                protocol = "rdp",
                gateway = %gw_host,
                gateway_port = config.gateway_port,
                target = %config.host,
                "Routing embedded RDP session through RD Gateway"
            );
            client_config = client_config.with_gateway(
                rustconn_core::rdp_client::GatewayConfig::always_for_target(
                    gw_host.as_str(),
                    config.gateway_port,
                    config.gateway_username.clone(),
                ),
            );
        }

        // Apply user-selected graphics mode for the embedded IronRDP client.
        // Auto (default) lets IronRDP negotiate GFX/H.264; Legacy/RemoteFx skip
        // the EGFX pipeline entirely. (Issue #218 — user workaround)
        if !matches!(
            config.graphics_mode,
            rustconn_core::rdp_client::graphics::GraphicsMode::Auto
        ) {
            tracing::info!(
                protocol = "rdp",
                graphics_mode = ?config.graphics_mode,
                "User-selected graphics mode applied"
            );
            client_config = client_config.with_graphics_mode(config.graphics_mode);
        }

        // Enable MPTCP if the user toggled it — the client will attempt to
        // create an MPTCP socket and fall back to regular TCP transparently.
        if config.mptcp {
            client_config.mptcp = true;
        }

        // Carry the Kerberos-NLA opt-in through to the embedded client (issue
        // #351). An account in AD "Protected Users" may not use NTLM, so an NTLM
        // sign-in fails with STATUS_ACCOUNT_RESTRICTION. sspi signs in with the
        // saved password, not a `kinit` ticket, and has no NTLM fallback once
        // Kerberos is chosen. The KDC Address names a domain controller or an
        // MS-KKDCP proxy; when it is empty the core looks the KDC up.
        if config.kerberos_enabled {
            client_config = client_config.with_kerberos(true);
            if let Some(ref url) = config.kdc_proxy_url
                && !url.is_empty()
            {
                client_config = client_config.with_kdc_proxy_url(url.clone());
            }
            // NLA is off when the credentials are incomplete (see above), and
            // then there is no Kerberos exchange to warn about.
            if client_config.nla_enabled {
                Self::warn_about_kerberos_settings(
                    &client_config.host,
                    client_config.username.as_deref(),
                    client_config.domain.as_deref(),
                );
            }
        }

        // Carry the "Ignore Certificate" toggle through to the embedded client.
        // When set, the TOFU check is skipped and any certificate is accepted
        // silently (equivalent to xfreerdp /cert:ignore); when unset, the client
        // records the fingerprint on first use and refuses a changed one.
        client_config.ignore_certificate = config.ignore_certificate;

        // When GFX pipeline previously failed (e.g. decode errors, no first
        // frame), retry with Legacy graphics mode — this skips the EGFX DVC
        // registration entirely and forces RemoteFX/bitmap path. (Issue #218)
        // This overrides the user's graphics_mode for the retry attempt only.
        if config.force_legacy_graphics {
            tracing::info!(
                protocol = "rdp",
                "Retrying with Legacy graphics (GFX pipeline disabled)"
            );
            client_config = client_config
                .with_graphics_mode(rustconn_core::rdp_client::graphics::GraphicsMode::Legacy);
        }

        // Create and connect the IronRDP client
        let mut client = RdpClient::new(client_config);
        client
            .connect()
            .map_err(|e| EmbeddedRdpError::Connection(format!("IronRDP connection failed: {e}")))?;

        // Store command sender for input handling
        if let Some(tx) = client.command_sender() {
            *self.ironrdp_command_tx.borrow_mut() = Some(tx);
        }

        // Mark as embedded mode using IronRDP
        *self.is_embedded.borrow_mut() = true;
        *self.is_ironrdp.borrow_mut() = true;

        // Show toolbar with Ctrl+Alt+Del button
        // (may already be visible via show_toolbar() called before measure — idempotent)
        self.toolbar.set_visible(true);

        // Hide local cursor if configured (avoids double cursor with remote)
        if !config.show_local_cursor {
            self.drawing_area.set_cursor_from_name(Some("none"));
        }

        // Initialize RDP dimensions from actual widget size (not config)
        *self.rdp_width.borrow_mut() = actual_width;
        *self.rdp_height.borrow_mut() = actual_height;

        // Resize and clear Cairo-backed buffer to match actual size
        {
            let mut cbuf = self.cairo_buffer.borrow_mut();
            cbuf.resize(actual_width, actual_height);
            cbuf.clear();
        }

        // Set up event polling for IronRDP
        self.setup_ironrdp_polling(client, generation, effective_scale);

        self.set_state(RdpConnectionState::Connecting);
        Ok(())
    }

    /// Sets up the IronRDP event polling loop
    ///
    /// This is extracted from `connect_ironrdp` to keep the method manageable.
    #[cfg(feature = "rdp-embedded")]
    fn setup_ironrdp_polling(
        &self,
        client: rustconn_core::rdp_client::RdpClient,
        generation: u64,
        effective_scale: f64,
    ) {
        use rustconn_core::rdp_client::{RdpClientCommand, RdpClientEvent};

        /// How long to wait for the first displayable frame after the server
        /// reports the session as connected before falling back to the external
        /// FreeRDP client. Servers that only offer GFX/H.264 (which IronRDP cannot
        /// decode yet) connect successfully but never produce a frame.
        ///
        /// 15 s accommodates Windows Server 2019 with AD auth + login scripts
        /// where the desktop may take 10+ seconds to render the first frame
        /// through the GFX pipeline. (Fixes #177, #218)
        const FIRST_FRAME_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

        /// One extra window granted when the base timeout elapses while the
        /// server is still sending data (keepalive/RTT, Display Control) but has
        /// painted nothing — a slow Windows sign-in, e.g. a first-time user
        /// profile being created, which was measured at ~48 s to the first
        /// frame. 15 + 45 = 60 s covers that without tearing the session down
        /// and restarting the whole logon wait. A server that is silent, or one
        /// that is graphics-only (handled immediately by the decode-failure and
        /// unsupported-codec paths), never reaches or never benefits from this.
        const FIRST_FRAME_EXTENSION: std::time::Duration = std::time::Duration::from_secs(45);

        let state = self.state.clone();
        // Resume-from-sleep marker: a frame proves the socket outlived the
        // suspend, so the dimming and its banner are withdrawn (issue #248).
        let stale_frame = self.stale.clone();
        let stale_banner = self.reconnect_banner.clone();
        let on_frame_arrived = self.on_frame_arrived.clone();
        let stale_label = self.reconnect_label.clone();
        let auto_reconnect_attempt = self.auto_reconnect_attempt.clone();
        let auto_reconnect_timer = self.auto_reconnect_timer.clone();
        let refused_shared_folders = self.refused_shared_folders.clone();
        let drawing_area = self.drawing_area.clone();
        let toolbar = self.toolbar.clone();
        let on_state_changed = self.on_state_changed.clone();
        let on_error = self.on_error.clone();
        let rdp_width_ref = self.rdp_width.clone();
        let rdp_height_ref = self.rdp_height.clone();
        let cairo_buffer = self.cairo_buffer.clone();
        let is_embedded = self.is_embedded.clone();
        let is_ironrdp = self.is_ironrdp.clone();
        let ironrdp_tx = self.ironrdp_command_tx.clone();
        let view_only = self.view_only.clone();
        let view_only_button = self.view_only_button.clone();
        let remote_clipboard_text = self.remote_clipboard_text.clone();
        let remote_clipboard_formats = self.remote_clipboard_formats.clone();
        let copy_button = self.copy_button.clone();
        let file_transfer = self.file_transfer.clone();
        let save_files_button = self.save_files_button.clone();
        let status_label = self.status_label.clone();
        let connection_generation = self.connection_generation.clone();
        #[cfg(feature = "rdp-audio")]
        let audio_player = self.audio_player.clone();
        // Microphone capture for this connection; dropped, and so stopped,
        // with the polling loop.
        #[cfg(feature = "rdp-audio")]
        let microphone: std::rc::Rc<
            std::cell::RefCell<Option<crate::audio::RdpMicrophone>>,
        > = std::rc::Rc::new(std::cell::RefCell::new(None));
        let clipboard_monitor = self.clipboard_monitor.clone();

        // Use the struct-level suppression flag so both the Copy button handler
        // and the Phase 2 auto-sync can suppress the clipboard-changed callback.
        let clipboard_sync_suppressed = self.clipboard_sync_suppressed.clone();
        // Threaded into the local-clipboard monitor so a text change cannot
        // replace an outstanding file drag-and-drop offer, and cleared when the
        // server requests the file (offer consumed).
        let file_offer_active = self.file_offer_active.clone();

        // Capture fallback-related state for auto-fallback on protocol errors
        // (e.g. xrdp ServerDemandActive incompatibility — IronRDP issue #139)
        let on_fallback = self.on_fallback.clone();
        let on_legacy_security_required = self.on_legacy_security_required.clone();
        let on_cert_changed = self.on_cert_changed.clone();
        let fallback_config = self.config.clone();
        let fallback_process = self.process.clone();

        // Capture reconnect callback and file DnD circuit breaker for event handling
        let on_reconnect = self.on_reconnect.clone();
        let force_legacy_next_reconnect = self.force_legacy_next_reconnect.clone();
        let config = self.config.clone();
        let file_dnd_cb = self.file_dnd_circuit_breaker.clone();

        // Initial "snap to settled size". The connect resolution is measured
        // before the permanent session toolbar has laid out, leaving the server
        // desktop a few dozen px too tall for the drawing area — a mismatch
        // below RESIZE_THRESHOLD_PX that the debounced resize handler ignores,
        // so the first frame is softly rescaled. This corrects it once over
        // Display Control (MS-RDPEDISP) for a 1:1 map. It reads the live server
        // size and sends at most one SetDesktopSize (guarded by snap_attempted);
        // a no-op when the size already matches (e.g. reconnect). It is fired
        // ONLY by DisplayControlReady — the channel is not ready right after
        // connect, so firing it earlier would fail encode_resize and fall over
        // to a disruptive reconnect. If the server never negotiates Display
        // Control the snap simply never runs and the frame is scaled to fit.
        let snap_attempted = std::rc::Rc::new(std::cell::Cell::new(false));
        let snap_to_settled: std::rc::Rc<dyn Fn()> = {
            let config = config.clone();
            let ironrdp_tx = ironrdp_tx.clone();
            let drawing_area = drawing_area.clone();
            let rdp_width_ref = rdp_width_ref.clone();
            let rdp_height_ref = rdp_height_ref.clone();
            let snap_attempted = snap_attempted.clone();
            std::rc::Rc::new(move || {
                if snap_attempted.get() {
                    return;
                }
                // A server that resizes only by reconnecting (Linux, the
                // toggle, or an Auto server that ignored a layout) would leave
                // the snap's layout unapplied, and an ignored layout falls back
                // to a reconnect: not worth it for a few pixels the viewer
                // already scales away.
                if config
                    .borrow()
                    .as_ref()
                    .is_some_and(super::types::RdpConfig::resize_needs_reconnect)
                {
                    return;
                }
                let server_w = *rdp_width_ref.borrow();
                let server_h = *rdp_height_ref.borrow();
                let effective_scale = config.borrow().as_ref().map_or(1.0, |c| {
                    c.scale_override
                        .resolved_scale(super::widget_fractional_scale(&drawing_area))
                });
                let css_w = drawing_area.width().unsigned_abs();
                let css_h = drawing_area.height().unsigned_abs();
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "value range fits the target type and is non-negative by construction in this code path"
                )]
                let dev_w = (f64::from(css_w) * effective_scale) as u32;
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "value range fits the target type and is non-negative by construction in this code path"
                )]
                let dev_h = (f64::from(css_h) * effective_scale) as u32;
                // Adaptive request through the shared core helper (same path as
                // connect / resize / Fit): a small window gets a >=minimum
                // desktop at 100% DPI, downscaled locally (dense, normal cursor).
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "RDP scale percent is a small value (100–300) that fits u16"
                )]
                let snap_base_scale = super::rdp_scale_percent(effective_scale) as u16;
                let snap_req = rustconn_core::display_geometry::desktop_request_for_area(
                    dev_w,
                    dev_h,
                    640,
                    480,
                    snap_base_scale,
                );
                // Even dimensions + ceiling (see round_rdp_desktop).
                let (settled_w, settled_h) =
                    super::round_rdp_desktop(snap_req.width, snap_req.height);
                let settled_scale = u32::from(snap_req.scale_percent);

                // Only when realized, a sane size, and actually different (slack
                // absorbs the ≤1px even-rounding residual).
                if css_w > 100
                    && css_h > 100
                    && settled_w >= 640
                    && settled_h >= 480
                    && (settled_w.abs_diff(server_w) > super::DESKTOP_MATCH_SLACK_PX
                        || settled_h.abs_diff(server_h) > super::DESKTOP_MATCH_SLACK_PX)
                {
                    snap_attempted.set(true);
                    // Keep the stored config in sync
                    let current_config = config.borrow().clone();
                    if let Some(mut c) = current_config {
                        c = c.with_resolution(settled_w, settled_h);
                        *config.borrow_mut() = Some(c);
                    }
                    if let Some(ref sender) = *ironrdp_tx.borrow() {
                        #[expect(
                            clippy::cast_possible_truncation,
                            reason = "RDP resolution is clamped well below u16::MAX in this code path"
                        )]
                        let sw = settled_w as u16;
                        #[expect(
                            clippy::cast_possible_truncation,
                            reason = "RDP resolution is clamped well below u16::MAX in this code path"
                        )]
                        let sh = settled_h as u16;
                        let _ = sender.send(RdpClientCommand::SetDesktopSize {
                            width: sw,
                            height: sh,
                            scale_percent: Some(settled_scale),
                        });
                    }
                    tracing::info!(
                        protocol = "rdp",
                        server_w,
                        server_h,
                        settled_w,
                        settled_h,
                        "[RDP] Snapping desktop to settled drawing-area size (toolbar layout)"
                    );
                }
            })
        };

        // Mouse jiggler handles — armed on Connected here because the embedded
        // connection path sets the state directly and never calls set_state (#185).
        let jiggler = self.jiggler_handles();

        // Capture effective scale for cursor size correction
        let cursor_scale = effective_scale;

        // Capture local cursor visibility preference
        let show_local_cursor = self
            .config
            .borrow()
            .as_ref()
            .is_none_or(|c| c.show_local_cursor);

        // Store client in a shared reference for the polling closure
        let client = std::rc::Rc::new(std::cell::RefCell::new(Some(client)));
        let client_ref = client.clone();
        let polling_interval = u64::from(
            self.config
                .borrow()
                .as_ref()
                .map_or(16, |c| c.polling_interval_ms),
        );

        // First-frame watchdog state: tracks when the session became connected
        // and whether any real frame has been blitted yet.
        let first_frame_received = std::rc::Rc::new(std::cell::RefCell::new(false));
        let connected_at: std::rc::Rc<std::cell::RefCell<Option<std::time::Instant>>> =
            std::rc::Rc::new(std::cell::RefCell::new(None));
        // Whether the server has sent anything (any event other than the
        // connect itself) since it reported the session connected. Distinguishes
        // a slow sign-in that is still talking from a graphics-only server that
        // paints nothing, so the watchdog extends the former once instead of
        // tearing it down (see FIRST_FRAME_EXTENSION). Reset on each Connected.
        let server_active = std::cell::Cell::new(false);
        // Whether the first-frame watchdog has already granted its one
        // extension for this connected session. Reset on each Connected.
        let watchdog_extended = std::cell::Cell::new(false);

        // GFX retry state: when the GFX pipeline fails (decode errors, no first
        // frame), we retry once with Legacy graphics mode before falling back to
        // external FreeRDP. Avoids the double-connection race on single-session
        // servers where FreeRDP fails with NLA because IronRDP's session hasn't
        // fully torn down yet. (Issue #218)
        let gfx_retry_attempted = std::rc::Rc::new(std::cell::RefCell::new(false));

        // TLS-only external-fallback state: a server that negotiates HYBRID_EX
        // but then rejects CredSSP (the KRdp / FreeRDP-3.32 regression —
        // issue #366) is handed once to external FreeRDP pinned to /sec:tls.
        let tls_only_fallback_attempted = std::rc::Rc::new(std::cell::RefCell::new(false));

        // Graphics pipeline shown in the status bar. Starts at the mode our
        // advertised capabilities imply and is corrected by
        // `GraphicsModeActive` if the EGFX channel actually comes up — which
        // only happens for GFX sessions, so a session that stays on the
        // RemoteFX/bitmap path keeps the initial value (issue #262).
        let negotiated_graphics_mode = std::rc::Rc::new(std::cell::RefCell::new(
            self.config
                .borrow()
                .as_ref()
                .map_or(rustconn_core::rdp_client::GraphicsMode::Auto, |c| {
                    c.assumed_graphics_mode()
                }),
        ));

        // Background-tab throttle counter: when the drawing area is not
        // mapped (tab in background), we skip frame processing to save CPU.
        // Lifecycle events (connect, disconnect, error) are still handled.
        let background_tick_counter = std::rc::Rc::new(std::cell::Cell::new(0u32));

        glib::timeout_add_local(
            std::time::Duration::from_millis(polling_interval),
            move || {
                if client_ref.borrow().is_none() {
                    return glib::ControlFlow::Break;
                }

                // Check if this polling loop is stale (a newer connection was started)
                if *connection_generation.borrow() != generation {
                    tracing::debug!(
                        protocol = "rdp",
                        generation,
                        "Polling loop is stale, stopping"
                    );
                    // Clean up client without firing callbacks
                    if let Some(mut c) = client_ref.borrow_mut().take() {
                        c.disconnect();
                    }
                    // Only our own monitor — the session that superseded this
                    // generation has already installed its own (issue #261).
                    remove_clipboard_monitor(&clipboard_monitor, Some(generation));
                    return glib::ControlFlow::Break;
                }

                // Check if we're still in embedded mode
                if !*is_embedded.borrow() || !*is_ironrdp.borrow() {
                    // Clean up client
                    if let Some(mut c) = client_ref.borrow_mut().take() {
                        c.disconnect();
                    }
                    *ironrdp_tx.borrow_mut() = None;
                    toolbar.set_visible(false);
                    remove_clipboard_monitor(&clipboard_monitor, Some(generation));
                    return glib::ControlFlow::Break;
                }

                // Background-tab optimization: when the drawing area is not
                // mapped (tab not visible), skip most ticks to save CPU. We
                // still poll every ~16th tick (~250ms at 16ms interval) to
                // handle lifecycle events (disconnect, error, watchdog).
                let is_background = !drawing_area.is_mapped();
                if is_background {
                    let tick = background_tick_counter.get().wrapping_add(1);
                    background_tick_counter.set(tick);
                    // Only process every 16th tick when backgrounded (~256ms)
                    if !tick.is_multiple_of(16) {
                        return glib::ControlFlow::Continue;
                    }
                }

                // Track if we need to redraw
                let mut needs_redraw = false;
                let mut should_break = false;
                // Deferred error message — handle_ironrdp_error needs
                // client_ref.borrow_mut() which conflicts with the immutable
                // borrow held by the event polling loop (#57)
                let mut deferred_error: Option<String> = None;
                // Whether `deferred_error` is an established session's
                // connection dropping (`ConnectionLost`), which may reconnect
                // automatically, rather than a failure.
                let mut connection_lost = false;
                // Deferred TOFU certificate-change notification, handled the same
                // way and for the same borrow reason as `deferred_error`.
                let mut deferred_cert_changed: Option<(String, u16, String, String)> = None;

                // Borrowed view of the frame state the extracted handlers need.
                // Built once per tick; every field is a reference to a variable
                // this closure already owns, so it costs nothing.
                let frame_ctx = super::polling_handlers::FrameContext {
                    cairo_buffer: &cairo_buffer,
                    rdp_width: &rdp_width_ref,
                    rdp_height: &rdp_height_ref,
                    first_frame_received: &first_frame_received,
                    connected_at: &connected_at,
                    stale_frame: &stale_frame,
                    stale_label: &stale_label,
                    stale_banner: &stale_banner,
                    on_frame_arrived: &on_frame_arrived,
                    ironrdp_tx: &ironrdp_tx,
                };
                let file_ctx = super::polling_handlers::FileTransferContext {
                    file_transfer: &file_transfer,
                    save_files_button: &save_files_button,
                    status_label: &status_label,
                    ironrdp_tx: &ironrdp_tx,
                    file_offer_active: &file_offer_active,
                };

                // Poll for events from IronRDP client
                if let Some(ref client) = *client_ref.borrow() {
                    while let Some(event) = client.try_recv_event() {
                        // The connect event arms the watchdog; anything else is
                        // the server still talking, which lets the watchdog
                        // extend a slow sign-in rather than tear it down.
                        if matches!(event, RdpClientEvent::Connected { .. }) {
                            server_active.set(false);
                            watchdog_extended.set(false);
                        } else {
                            server_active.set(true);
                        }
                        match event {
                            RdpClientEvent::Connected { width, height } => {
                                tracing::debug!(
                                    protocol = "rdp",
                                    width,
                                    height,
                                    "IronRDP connected"
                                );
                                *state.borrow_mut() = RdpConnectionState::Connected;
                                // A reconnection that got through ends the
                                // automatic attempts.
                                if auto_reconnect_attempt.replace(0) > 0 {
                                    stale_label.set_text(&i18n("Session disconnected"));
                                }
                                // Arm the first-frame watchdog (see FIRST_FRAME_TIMEOUT)
                                *connected_at.borrow_mut() = Some(std::time::Instant::now());

                                // Use server's resolution for the buffer
                                let server_w = u32::from(width);
                                let server_h = u32::from(height);
                                *rdp_width_ref.borrow_mut() = server_w;
                                *rdp_height_ref.borrow_mut() = server_h;
                                {
                                    let mut cbuf = cairo_buffer.borrow_mut();
                                    cbuf.resize(server_w, server_h);
                                    cbuf.clear();
                                }

                                // The initial "snap to settled size" is triggered
                                // only by DisplayControlReady (see snap_to_settled) —
                                // never on a timer. Real servers can take much longer
                                // than a couple of seconds to negotiate the Display
                                // Control channel, and forcing the snap before it is
                                // ready makes encode_resize fail over to a full
                                // reconnect (the visible connect → reconnect flicker,
                                // and connection resets from the churn). If the channel
                                // never becomes ready the desktop simply stays at the
                                // server size and is scaled to fit — a slightly softer
                                // frame, but no reconnect and no dropped session.

                                // Phase 3: Monitor local clipboard changes and
                                // announce to server via cliprdr
                                if clipboard_sharing_enabled(&config) {
                                    let display = drawing_area.display();
                                    let clipboard = display.clipboard();
                                    let tx = ironrdp_tx.clone();
                                    let suppressed = clipboard_sync_suppressed.clone();
                                    let offer_active = file_offer_active.clone();
                                    let file_transfer_for_monitor = file_transfer.clone();
                                    // Drop a monitor left behind by an earlier
                                    // generation before installing this one; the
                                    // slot holds a single entry (issue #261).
                                    remove_clipboard_monitor(&clipboard_monitor, None);
                                    let handler_id = clipboard.connect_changed(move |cb| {
                                        // Skip if this change was triggered by our own
                                        // server→client sync (Phase 2)
                                        if *suppressed.borrow() {
                                            return;
                                        }
                                        // Skip while a file drag-and-drop offer is
                                        // outstanding. CLIPRDR keeps a single current
                                        // offer, so announcing text here would replace
                                        // the file offer before the server pulled it —
                                        // the server would then request text and the
                                        // file would never transfer. A real text change
                                        // during the drop is deferred rather than
                                        // dropped: whatever ends up on the clipboard
                                        // after the offer is consumed will announce
                                        // itself on the next owner-change.
                                        if offer_active.get() {
                                            tracing::debug!(
                                                protocol = "rdp",
                                                "Local clipboard change ignored: a file offer is \
                                                 outstanding (would override it)"
                                            );
                                            return;
                                        }
                                        // Only announce text when the clipboard
                                        // actually offers text. CLIPRDR keeps a single
                                        // current offer, so every Format List PDU
                                        // *replaces* the previous one — announcing text
                                        // unconditionally clobbered an in-flight file
                                        // offer from a drag-and-drop the moment any
                                        // owner-change landed (a file drop leaves the
                                        // clipboard advertising URIs, not text, yet this
                                        // fired a text announce ~2 s later and the server
                                        // then requested text instead of the file
                                        // descriptor — so file upload silently never
                                        // completed). Reading the *advertised formats* is
                                        // metadata only; it does not transfer data and so
                                        // does not hit the #261 GTK text-converter crash,
                                        // which is in the data-read path.
                                        let offers_text = cb
                                            .formats()
                                            .contains_type(gtk4::glib::types::Type::STRING)
                                            || cb.formats().contain_mime_type("text/plain");
                                        if !offers_text {
                                            tracing::trace!(
                                                protocol = "rdp",
                                                "[Clipboard] Local change does not offer text; \
                                                 not announcing (avoids clobbering a file offer)"
                                            );
                                            return;
                                        }
                                        // Skip while a "Save N Files" download holds the
                                        // announce: the folder picker is open, or a batch
                                        // has files still in flight. Announcing here would
                                        // replace the server-side clipboard the download is
                                        // reading from — a Format List PDU is not additive,
                                        // it replaces the previous one — so the server would
                                        // stop answering FileContentsRequests for a file
                                        // RustConn is still fetching and the transfer would
                                        // time out with nothing saved (issue #390). The
                                        // change is not dropped: it is sent once the hold
                                        // comes down, from `release_announce_hold`.
                                        if file_transfer_for_monitor
                                            .borrow()
                                            .holds_local_announce()
                                        {
                                            file_transfer_for_monitor.borrow_mut().defer_announce();
                                            tracing::debug!(
                                                protocol = "rdp",
                                                "Local clipboard change deferred: a remote file \
                                                 download is in progress"
                                            );
                                            return;
                                        }
                                        // Announce availability only — deliberately
                                        // NOT reading the selection here.
                                        //
                                        // `read_text_async` on X11 negotiates
                                        // UTF8_STRING first but falls back to
                                        // COMPOUND_TEXT/TEXT/STRING when that
                                        // transfer fails, and GTK 4.22 hands the
                                        // server-reported property type straight to
                                        // its text-list converter without a NULL
                                        // check. A failed property fetch reports type
                                        // `None`, which becomes a NULL encoding, and
                                        // the converter dereferences it on a GIO
                                        // worker thread — killing the process
                                        // (issue #261). This signal fires for every
                                        // copy anywhere on the desktop, so that was a
                                        // standing bet against the whole session.
                                        //
                                        // MS-RDPECLIP does not need the bytes yet: the
                                        // peer replies with a Format Data Request,
                                        // which arrives as ClipboardDataRequest and is
                                        // answered by reading the clipboard then. Reads
                                        // now happen once per paste inside the session
                                        // instead of once per copy on the desktop.
                                        if let Some(ref sender) = *tx.borrow() {
                                            let _ = sender.send(
                                                RdpClientCommand::AnnounceClipboardFormats(
                                                    vec![
                                                        rustconn_core::ClipboardFormatInfo::unicode_text(),
                                                    ],
                                                ),
                                            );
                                            tracing::debug!(
                                                protocol = "rdp",
                                                "[Clipboard] Local clipboard changed, \
                                                 announced text format to server"
                                            );
                                        }
                                    });
                                    *clipboard_monitor.borrow_mut() = Some(ClipboardMonitor {
                                        clipboard: clipboard.clone(),
                                        handler_id,
                                        generation,
                                    });
                                }

                                if let Some(ref callback) = *on_state_changed.borrow() {
                                    callback(RdpConnectionState::Connected);
                                }

                                // The View Only toggle follows the connection's
                                // configured mode: a fresh connection starts the
                                // way the saved View Only switch asks, not
                                // blindly observing (the toggle's handler keeps
                                // the jiggler and the input gate in step).
                                view_only_button.set_active(
                                    config.borrow().as_ref().is_some_and(|c| c.view_only),
                                );

                                // Arm the mouse jiggler now: embedded mode never
                                // routes a Connected transition through set_state,
                                // so this is the only place it can start (#185).
                                // A new connection resets to normal input (below),
                                // so only arm when view-only is off — otherwise a
                                // reconnect would re-move the cursor while we
                                // observe.
                                if !view_only.get()
                                    && let Some(interval) = config
                                        .borrow()
                                        .as_ref()
                                        .filter(|c| c.jiggler_enabled)
                                        .map(|c| c.jiggler_interval_secs)
                                {
                                    jiggler.start(interval);
                                }
                                needs_redraw = true;
                            }
                            RdpClientEvent::Disconnected => {
                                tracing::debug!(protocol = "rdp", generation, "Disconnected event");
                                jiggler.stop();
                                remove_clipboard_monitor(&clipboard_monitor, Some(generation));
                                // Check if this polling loop is still current before firing callback
                                if *connection_generation.borrow() == generation {
                                    *state.borrow_mut() = RdpConnectionState::Disconnected;
                                    toolbar.set_visible(false);
                                    // Restore the local arrow pointer. The remote
                                    // session may have left the cursor hidden
                                    // (`CursorHidden` → "none") — e.g. a Windows
                                    // box on its "Restarting…" screen shows no
                                    // cursor just before it drops the link — and
                                    // nothing else resets it once the session
                                    // ends, so the "Session disconnected" /
                                    // Reconnect overlay would be presented with an
                                    // invisible pointer, making Reconnect hard to
                                    // click (issue #383). There is no remote
                                    // session left to own the pointer, so force
                                    // the default arrow regardless of
                                    // show_local_cursor.
                                    drawing_area.set_cursor_from_name(Some("default"));
                                    if let Some(ref callback) = *on_state_changed.borrow() {
                                        callback(RdpConnectionState::Disconnected);
                                    }
                                    needs_redraw = true;
                                    should_break = true;
                                } else {
                                    tracing::debug!(
                                        protocol = "rdp",
                                        generation,
                                        "Ignoring Disconnected from stale generation"
                                    );
                                    should_break = true;
                                }
                            }
                            RdpClientEvent::Error(msg) => {
                                // Defer error handling — handle_ironrdp_error calls
                                // client_ref.borrow_mut().take() which would panic
                                // while client_ref.borrow() is held by this loop
                                jiggler.stop();
                                deferred_error = Some(msg);
                                needs_redraw = true;
                                should_break = true;
                                break;
                            }
                            RdpClientEvent::ConnectionLost(msg) => {
                                // Deferred for the same borrow reason as an
                                // error, then given to handle_connection_lost.
                                jiggler.stop();
                                deferred_error = Some(msg);
                                connection_lost = true;
                                needs_redraw = true;
                                should_break = true;
                                break;
                            }
                            RdpClientEvent::CertificateChanged {
                                host,
                                port,
                                new_fingerprint,
                                old_fingerprint,
                            } => {
                                // A TOFU mismatch is not an ordinary error: the
                                // GUI must ask the user whether to trust the new
                                // certificate, not show a toast. Deferred for the
                                // same borrow reason as `deferred_error`.
                                jiggler.stop();
                                deferred_cert_changed =
                                    Some((host, port, new_fingerprint, old_fingerprint));
                                needs_redraw = true;
                                should_break = true;
                                break;
                            }
                            RdpClientEvent::FrameUpdate { rect, data } => {
                                super::polling_handlers::handle_frame_update(
                                    &frame_ctx, rect, &data,
                                );
                                needs_redraw = true;
                            }
                            RdpClientEvent::FullFrameUpdate {
                                width,
                                height,
                                data,
                            } => {
                                super::polling_handlers::handle_full_frame_update(
                                    &frame_ctx, width, height, &data,
                                );
                                needs_redraw = true;
                            }
                            RdpClientEvent::ResolutionChanged { width, height } => {
                                super::polling_handlers::handle_resolution_changed(
                                    &frame_ctx, width, height,
                                );
                                needs_redraw = true;
                            }
                            RdpClientEvent::AuthRequired => {
                                tracing::debug!(protocol = "rdp", "Authentication required");
                            }
                            RdpClientEvent::ClipboardText(text) => {
                                // A server that keeps CLIPRDR open must not be
                                // able to take ownership of the local clipboard
                                // when the profile disables sharing (issue #261).
                                if clipboard_sharing_enabled(&config) {
                                    super::polling_handlers::handle_clipboard_text(
                                        &drawing_area,
                                        &remote_clipboard_text,
                                        &copy_button,
                                        &clipboard_sync_suppressed,
                                        &file_transfer,
                                        text,
                                    );
                                }
                            }
                            RdpClientEvent::ClipboardFormatsAvailable(formats) => {
                                tracing::debug!(
                                    protocol = "rdp",
                                    format_count = formats.len(),
                                    "Clipboard formats available"
                                );
                                *remote_clipboard_formats.borrow_mut() = formats;
                            }
                            RdpClientEvent::ClipboardInitiateCopy(formats) => {
                                if let Some(ref sender) = *ironrdp_tx.borrow() {
                                    let _ = sender.send(RdpClientCommand::ClipboardCopy(formats));
                                }
                            }
                            RdpClientEvent::ClipboardDataRequest(format) => {
                                // The server asks for our clipboard content — an
                                // outbound send. In View Only we block outbound
                                // clipboard (but still allow inbound sync) so the
                                // observation session can't reach back.
                                if !clipboard_sharing_enabled(&config) || view_only.get() {
                                    tracing::debug!(
                                        protocol = "rdp",
                                        format_id = format.id,
                                        view_only = view_only.get(),
                                        "Ignoring server clipboard request — \
                                         sharing off or view-only"
                                    );
                                    continue;
                                }
                                tracing::debug!(
                                    format_id = format.id,
                                    "Server requests clipboard data"
                                );
                                let display = drawing_area.display();
                                let clipboard = display.clipboard();
                                let tx = ironrdp_tx.clone();
                                let format_id = format.id;

                                clipboard.read_text_async(
                                    None::<&gtk4::gio::Cancellable>,
                                    move |result| {
                                        if let Ok(Some(text)) = result {
                                            tracing::debug!(
                                                chars = text.len(),
                                                "Sending clipboard text to server"
                                            );
                                            if let Some(ref sender) = *tx.borrow() {
                                                if format_id == 13 {
                                                    // CF_UNICODETEXT
                                                    let data: Vec<u8> = text
                                                        .encode_utf16()
                                                        .flat_map(u16::to_le_bytes)
                                                        .chain([0, 0])
                                                        .collect();
                                                    let _ = sender.send(
                                                        RdpClientCommand::ClipboardData {
                                                            format_id,
                                                            data,
                                                        },
                                                    );
                                                } else {
                                                    let mut data = text.as_bytes().to_vec();
                                                    data.push(0);
                                                    let _ = sender.send(
                                                        RdpClientCommand::ClipboardData {
                                                            format_id,
                                                            data,
                                                        },
                                                    );
                                                }
                                            }
                                        }
                                    },
                                );
                            }
                            RdpClientEvent::ClipboardPasteRequest(format) => {
                                if let Some(ref sender) = *ironrdp_tx.borrow() {
                                    let _ = sender.send(RdpClientCommand::RequestClipboardData {
                                        format_id: format.id,
                                    });
                                }
                            }
                            RdpClientEvent::CursorDefault => {
                                if show_local_cursor {
                                    drawing_area.set_cursor_from_name(Some("default"));
                                }
                                // When show_local_cursor is false, keep cursor hidden
                                // (server bitmap cursor from CursorUpdate is still shown)
                            }
                            RdpClientEvent::CursorHidden => {
                                drawing_area.set_cursor_from_name(Some("none"));
                            }
                            RdpClientEvent::CursorPosition { .. } => {
                                // Server-side cursor position update - handled client-side
                            }
                            RdpClientEvent::CursorUpdate {
                                hotspot_x,
                                hotspot_y,
                                width,
                                height,
                                data,
                            } => {
                                Self::handle_cursor_update(
                                    &drawing_area,
                                    cursor_scale,
                                    hotspot_x,
                                    hotspot_y,
                                    width,
                                    height,
                                    &data,
                                );
                            }
                            RdpClientEvent::ServerMessage(msg) => {
                                tracing::debug!(protocol = "rdp", message = %msg, "Server message");
                            }
                            RdpClientEvent::FileContentsRequested {
                                stream_id,
                                file_index,
                                is_size_request,
                                offset,
                                requested_size,
                            } => {
                                // The server is asking for one of the files we
                                // announced (client → server upload). The backend
                                // that received the PDU has no writer, so it raised
                                // this event; answer it by asking the session loop
                                // to read the local file and submit the response.
                                //
                                // The offer has now been consumed, so lift the
                                // text-sync hold — a later copy may legitimately
                                // replace the clipboard once the file is on its way.
                                file_offer_active.set(false);
                                // A local clipboard change deferred while the
                                // offer was outstanding has nothing left to wait
                                // for: send it now rather than leaving it for
                                // some later, unrelated picker-close or batch end
                                // (issue #390, review finding: DnD-postponed
                                // deferral has no trigger of its own).
                                super::polling_handlers::release_announce_hold(
                                    &file_transfer,
                                    &file_offer_active,
                                    &ironrdp_tx,
                                );
                                if let Some(ref sender) = *ironrdp_tx.borrow() {
                                    let _ = sender.send(RdpClientCommand::ProvideFileContents {
                                        stream_id,
                                        file_index,
                                        request_size: is_size_request,
                                        offset,
                                        length: requested_size,
                                    });
                                }
                            }
                            #[cfg(feature = "rdp-audio")]
                            RdpClientEvent::AudioFormatChanged(format) => {
                                tracing::debug!(
                                    protocol = "rdp",
                                    sample_rate = format.samples_per_sec,
                                    channels = format.channels,
                                    "Audio format changed"
                                );
                                if let Ok(mut player_opt) = audio_player.try_borrow_mut() {
                                    if player_opt.is_none() {
                                        *player_opt = Some(crate::audio::RdpAudioPlayer::new());
                                    }
                                    if let Some(ref mut player) = *player_opt
                                        && let Err(e) = player.configure(format)
                                    {
                                        tracing::warn!(protocol = "rdp", error = %e, "Audio configure failed");
                                    }
                                }
                            }
                            #[cfg(feature = "rdp-audio")]
                            RdpClientEvent::AudioData { data, .. } => {
                                if let Ok(player_opt) = audio_player.try_borrow()
                                    && let Some(ref player) = *player_opt
                                {
                                    player.queue_data(&data);
                                }
                            }
                            #[cfg(feature = "rdp-audio")]
                            RdpClientEvent::AudioVolume { left, right } => {
                                if let Ok(player_opt) = audio_player.try_borrow()
                                    && let Some(ref player) = *player_opt
                                {
                                    player.set_volume(left, right);
                                }
                            }
                            #[cfg(feature = "rdp-audio")]
                            RdpClientEvent::AudioClose => {
                                tracing::debug!(protocol = "rdp", "Audio channel closed");
                                if let Ok(mut player_opt) = audio_player.try_borrow_mut()
                                    && let Some(ref mut player) = *player_opt
                                {
                                    player.stop();
                                }
                            }
                            #[cfg(feature = "rdp-audio")]
                            RdpClientEvent::MicrophoneOpened {
                                channels,
                                samples_per_sec,
                                packet_size,
                                ..
                            } => {
                                // A format change reopens capture; stop the
                                // old stream before the new one claims the device.
                                microphone.borrow_mut().take();
                                let sender = ironrdp_tx.borrow().clone();
                                if let Some(sender) = sender {
                                    match crate::audio::RdpMicrophone::start(
                                        channels,
                                        samples_per_sec,
                                        packet_size,
                                        move |packet| {
                                            let _ = sender
                                                .send(RdpClientCommand::MicrophoneData(packet));
                                        },
                                    ) {
                                        Ok(capture) => *microphone.borrow_mut() = Some(capture),
                                        Err(e) => tracing::warn!(
                                            protocol = "rdp",
                                            error = %e,
                                            "Microphone capture failed to start"
                                        ),
                                    }
                                }
                            }
                            #[cfg(feature = "rdp-audio")]
                            RdpClientEvent::MicrophoneClosed => {
                                microphone.borrow_mut().take();
                            }
                            #[cfg(not(feature = "rdp-audio"))]
                            RdpClientEvent::AudioFormatChanged(_)
                            | RdpClientEvent::AudioData { .. }
                            | RdpClientEvent::AudioVolume { .. }
                            | RdpClientEvent::AudioClose
                            | RdpClientEvent::MicrophoneOpened { .. }
                            | RdpClientEvent::MicrophoneClosed => {
                                // Audio not enabled - ignore
                            }
                            RdpClientEvent::ClipboardDataReady { format_id, data } => {
                                tracing::debug!(
                                    protocol = "rdp",
                                    format_id,
                                    bytes = data.len(),
                                    "Clipboard data ready"
                                );
                                if let Some(ref sender) = *ironrdp_tx.borrow() {
                                    let _ = sender
                                        .send(RdpClientCommand::ClipboardData { format_id, data });
                                }
                            }
                            RdpClientEvent::ClipboardFileList(files) => {
                                super::polling_handlers::handle_clipboard_file_list(
                                    &file_ctx, files,
                                );
                            }
                            RdpClientEvent::ClipboardFileContents { stream_id, data } => {
                                super::polling_handlers::handle_clipboard_file_contents(
                                    &file_ctx, stream_id, &data,
                                );
                            }
                            RdpClientEvent::ClipboardFileSize { stream_id, size } => {
                                super::polling_handlers::handle_clipboard_file_size(
                                    &file_ctx, stream_id, size,
                                );
                            }
                            RdpClientEvent::ClipboardFileError { stream_id } => {
                                super::polling_handlers::handle_clipboard_file_error(
                                    &file_ctx, stream_id,
                                );
                            }
                            RdpClientEvent::DisplayControlReady => {
                                // The Display Control channel is negotiated → run the
                                // initial snap now, so the resize goes over MS-RDPEDISP
                                // (smooth) instead of failing over to a reconnect.
                                let snap: &dyn Fn() = &*snap_to_settled;
                                snap();
                            }
                            RdpClientEvent::DisplayControlUnavailable {
                                width,
                                height,
                                layout_ignored,
                            } => {
                                super::polling_handlers::handle_display_control_unavailable(
                                    &config,
                                    &ironrdp_tx,
                                    &on_reconnect,
                                    width,
                                    height,
                                    layout_ignored,
                                );
                            }
                            RdpClientEvent::Rtt { rtt_ms } => {
                                super::polling_handlers::handle_rtt(
                                    &config,
                                    &status_label,
                                    rtt_ms,
                                    *negotiated_graphics_mode.borrow(),
                                );
                            }
                            RdpClientEvent::GraphicsModeActive { mode } => {
                                tracing::info!(
                                    protocol = "rdp",
                                    graphics_mode = mode.display_name(),
                                    "EGFX pipeline negotiated"
                                );
                                *negotiated_graphics_mode.borrow_mut() = mode;
                            }
                            RdpClientEvent::FileClipboardUnsupported => {
                                tracing::info!(
                                    protocol = "rdp",
                                    "Server does not support file clipboard — disabling file DnD"
                                );
                                file_dnd_cb
                                    .borrow_mut()
                                    .disable("Server does not support file clipboard");
                            }
                            RdpClientEvent::SharedFolderRejected { name } => {
                                // The core logged the refusal at warn; the session
                                // continues, so this is a notice, not an error.
                                // Once per tab: each reconnect announces again.
                                let first_refusal =
                                    refused_shared_folders.borrow_mut().insert(name.clone());
                                if first_refusal {
                                    crate::toast::show_warning_toast_on_active_window(&i18n_f(
                                        "The server refused the shared folder “{}”",
                                        &[&name],
                                    ));
                                }
                            }
                            RdpClientEvent::GfxDecodeFailure {
                                consecutive_failures,
                            } => {
                                // GFX H.264 pipeline is failing persistently.
                                // This means the server chose a codec we cannot
                                // decode (e.g. AVC444 on a misconfigured OpenH264).
                                // Trigger immediate fallback instead of waiting for
                                // the no-frame-watchdog timeout. (Fixes #218)
                                //
                                // Deliberately NOT gated on `first_frame_received`:
                                // the GFX pipeline can lose every frame while
                                // legacy updates or small uncompressed regions
                                // still paint something, and one such pixel used
                                // to latch the flag and disable every recovery
                                // path for the rest of the session (issue #262).
                                // The handler emits this once per failure run, so
                                // it cannot flap.
                                tracing::warn!(
                                    protocol = "rdp",
                                    consecutive_failures,
                                    "GFX H.264 persistent decode failure — triggering fallback"
                                );
                                deferred_error = Some(
                                    "gfx pipeline decode failure \
                                     (server codec incompatible with client)"
                                        .to_string(),
                                );
                                should_break = true;
                                break;
                            }
                            RdpClientEvent::GfxUnsupportedCodec {
                                codec,
                                dropped_frames,
                            } => {
                                // The server is sending surface content in a
                                // codec `ironrdp-egfx` has no decoder for, so the
                                // GFX pipeline paints nothing at all. Retry
                                // without GFX rather than leaving the user with a
                                // frozen desktop (issue #262).
                                tracing::warn!(
                                    protocol = "rdp",
                                    codec = %codec,
                                    dropped_frames,
                                    "GFX pipeline cannot decode the server's codec — triggering fallback"
                                );
                                deferred_error = Some(format!(
                                    "gfx unsupported codec: {codec} \
                                     ({dropped_frames} surface updates dropped)"
                                ));
                                should_break = true;
                                break;
                            }
                            RdpClientEvent::H264Unavailable { reason } => {
                                // A GFX/H.264 mode was requested but no decoder
                                // loaded, so the session fell back to a software
                                // codec. Surface it once so the quality drop is
                                // visible rather than silent (issue #262). No
                                // fallback to trigger — the session already works.
                                use rustconn_core::rdp_client::graphics::H264UnavailableReason;
                                let message = match reason {
                                    H264UnavailableReason::RejectedNonCisco => i18n(
                                        "H.264 is off — the installed OpenH264 isn't a Cisco \
build. Open Settings → Connection → Media Codecs to download it.",
                                    ),
                                    H264UnavailableReason::NotFound => i18n(
                                        "H.264 is off — no OpenH264 codec is installed. \
Open Settings → Connection → Media Codecs to download it.",
                                    ),
                                    H264UnavailableReason::LoadFailed => i18n(
                                        "H.264 is off — the OpenH264 codec could not be loaded. \
Open Settings → Connection → Media Codecs to re-download it.",
                                    ),
                                };
                                tracing::info!(
                                    protocol = "rdp",
                                    ?reason,
                                    "H.264 unavailable — using the software graphics path"
                                );
                                // Keep the toast to one short line; the
                                // call-to-action is a button that opens Settings
                                // (→ Connection → Media Codecs) rather than a long
                                // sentence the single-line toast would ellipsize.
                                crate::toast::show_warning_toast_with_action_on_active_window(
                                    &message,
                                    &i18n("Open Settings"),
                                    "win.settings",
                                );
                            }
                        }
                    }
                }

                // Only redraw once after processing all events (skip if backgrounded)
                if needs_redraw && !is_background {
                    drawing_area.queue_draw();
                }

                // First-frame watchdog: if the server reported the session as
                // Connected but never produced a displayable frame within
                // FIRST_FRAME_TIMEOUT, it almost certainly uses a graphics
                // pipeline IronRDP cannot decode yet (GFX/H.264/AVC444). Inject a
                // synthetic protocol error so handle_ironrdp_error falls back to
                // the external FreeRDP client, which supports those codecs.
                // (Fixes #177 — "connected but desktop not showing".)
                if deferred_error.is_none()
                    && !*first_frame_received.borrow()
                    && let Some(connected_instant) = *connected_at.borrow()
                {
                    use rustconn_core::rdp_client::FirstFrameWatchdog;
                    match rustconn_core::rdp_client::first_frame_watchdog_action(
                        connected_instant.elapsed(),
                        FIRST_FRAME_TIMEOUT,
                        FIRST_FRAME_EXTENSION,
                        server_active.get(),
                        watchdog_extended.get(),
                    ) {
                        FirstFrameWatchdog::KeepWaiting => {}
                        FirstFrameWatchdog::Extend => {
                            // The server is still sending data but has painted
                            // nothing yet — a slow sign-in. Grant one extension
                            // instead of tearing the session down (and restarting
                            // the whole logon wait).
                            watchdog_extended.set(true);
                            tracing::info!(
                                protocol = "rdp",
                                base_secs = FIRST_FRAME_TIMEOUT.as_secs(),
                                extension_secs = FIRST_FRAME_EXTENSION.as_secs(),
                                "[IronRDP] No frame yet but the server is still sending data \
                                 — extending the first-frame watchdog once (slow sign-in)"
                            );
                        }
                        FirstFrameWatchdog::FallBack => {
                            tracing::warn!(
                                protocol = "rdp",
                                timeout_secs = FIRST_FRAME_TIMEOUT.as_secs(),
                                "[IronRDP] Connected but no frame received — falling back to \
                                 external client (likely GFX/H.264-only server)"
                            );
                            deferred_error = Some(
                                "no-frame-watchdog: server connected but sent no displayable frames"
                                    .to_string(),
                            );
                            should_break = true;
                        }
                    }
                }

                // Handle deferred error AFTER the client_ref.borrow() is dropped,
                // so handle_ironrdp_error can safely call client_ref.borrow_mut()
                if let Some(ref error_msg) = deferred_error {
                    let ctx = RdpConnectionContext {
                        state: state.clone(),
                        drawing_area: drawing_area.clone(),
                        toolbar: toolbar.clone(),
                        on_state_changed: on_state_changed.clone(),
                        on_error: on_error.clone(),
                        on_fallback: on_fallback.clone(),
                        on_legacy_security_required: on_legacy_security_required.clone(),
                        on_cert_changed: on_cert_changed.clone(),
                        is_embedded: is_embedded.clone(),
                        is_ironrdp: is_ironrdp.clone(),
                        ironrdp_tx: ironrdp_tx.clone(),
                        client_ref: client_ref.clone(),
                        fallback_config: fallback_config.clone(),
                        fallback_process: fallback_process.clone(),
                        clipboard_monitor: clipboard_monitor.clone(),
                        gfx_retry_attempted: gfx_retry_attempted.clone(),
                        tls_only_fallback_attempted: tls_only_fallback_attempted.clone(),
                        on_reconnect: on_reconnect.clone(),
                        connection_generation: connection_generation.clone(),
                        generation,
                        reconnect_banner: stale_banner.clone(),
                        reconnect_label: stale_label.clone(),
                        auto_reconnect_attempt: auto_reconnect_attempt.clone(),
                        auto_reconnect_timer: auto_reconnect_timer.clone(),
                        force_legacy_next_reconnect: force_legacy_next_reconnect.clone(),
                    };
                    if connection_lost {
                        Self::handle_connection_lost(error_msg, &ctx);
                    } else {
                        Self::handle_ironrdp_error(error_msg, &ctx);
                    }
                }

                // Handle a deferred TOFU certificate change AFTER the
                // client_ref.borrow() is dropped, so the client can be torn down
                // and the consent dialog shown without a nested borrow.
                if let Some((host, port, new_fingerprint, old_fingerprint)) =
                    deferred_cert_changed.take()
                {
                    // Ignore a mismatch reported by a stale generation — the
                    // widget has already moved on to another connection.
                    if *connection_generation.borrow() == generation {
                        // Tear down the dead IronRDP client, but do NOT emit an
                        // Error state. The Error handler closes the tab when the
                        // session never produced a frame (rdp_vnc.rs), which is
                        // exactly this case — and the tab is where the reconnect
                        // has to land after the user accepts the new certificate.
                        // Closing it here left the accepted session rendering into
                        // an orphaned DrawingArea with no visible window. Keep the
                        // widget in Connecting until the trust decision resolves.
                        *is_embedded.borrow_mut() = false;
                        *is_ironrdp.borrow_mut() = false;
                        *ironrdp_tx.borrow_mut() = None;
                        toolbar.set_visible(false);
                        if let Some(mut client) = client_ref.borrow_mut().take() {
                            client.disconnect();
                        }
                        *state.borrow_mut() = RdpConnectionState::Connecting;

                        let message =
                            certificate_changed_dialog_body(&new_fingerprint, &old_fingerprint);
                        // Take-invoke-restore: the callback synchronously opens a
                        // modal dialog and, on accept, calls back into
                        // `reconnect()`, so the RefCell must not stay borrowed.
                        let ccb = on_cert_changed.borrow_mut().take();
                        if let Some(ref cb) = ccb {
                            cb(&host, port, &message);
                        } else {
                            tracing::warn!(
                                protocol = "rdp",
                                "Server certificate changed but no cert-changed handler is installed"
                            );
                        }
                        *on_cert_changed.borrow_mut() = ccb;
                    } else {
                        tracing::debug!(
                            protocol = "rdp",
                            generation,
                            "Ignoring certificate change from stale generation"
                        );
                    }
                }

                if should_break {
                    return glib::ControlFlow::Break;
                }

                glib::ControlFlow::Continue
            },
        );
    }

    /// Handles the connection of an established session dropping.
    ///
    /// Reconnects automatically when the connection asks for it, as Remote
    /// Desktop Connection does after a network drop; otherwise, or once the
    /// attempts run out, it is reported like any other failure. A session the
    /// server ends never gets here: that arrives as a plain `Disconnected`.
    #[cfg(feature = "rdp-embedded")]
    fn handle_connection_lost(msg: &str, ctx: &RdpConnectionContext) {
        use crate::shutdown::SessionEnd;
        remove_clipboard_monitor(&ctx.clipboard_monitor, Some(ctx.generation));
        let enabled = ctx
            .fallback_config
            .borrow()
            .as_ref()
            .is_some_and(|config| config.auto_reconnect);
        let end = SessionEnd::now(enabled);
        if end == SessionEnd::Ignore {
            // The shutdown ended the tunnel under the session. The window still
            // hears `Disconnected`, which while quitting only closes the
            // session's history entry.
            tracing::debug!(
                protocol = "rdp",
                error = %msg,
                "[IronRDP] Connection lost while quitting: not reconnecting"
            );
            Self::notify_ironrdp_state(ctx, RdpConnectionState::Disconnected);
            return;
        }
        tracing::warn!(
            protocol = "rdp",
            error = %msg,
            "[IronRDP] Connection to the server lost"
        );
        if end == SessionEnd::Reconnect && Self::schedule_auto_reconnect(ctx) {
            return;
        }
        Self::handle_ironrdp_error(msg, ctx);
    }

    /// Schedules the next automatic reconnection attempt, or returns `false`
    /// once [`AUTO_RECONNECT_MAX_ATTEMPTS`] have been made.
    ///
    /// The first attempt tells the window the session dropped, so its tab shows
    /// it as disconnected; later ones only keep the banner up, so the window's
    /// state handler sees one `Disconnected` and one `Connected` per outage and
    /// its session count stays balanced.
    ///
    /// [`AUTO_RECONNECT_MAX_ATTEMPTS`]: rustconn_core::rdp_client::AUTO_RECONNECT_MAX_ATTEMPTS
    #[cfg(feature = "rdp-embedded")]
    fn schedule_auto_reconnect(ctx: &RdpConnectionContext) -> bool {
        use rustconn_core::rdp_client::{AUTO_RECONNECT_MAX_ATTEMPTS, auto_reconnect_delay};

        let attempt = ctx.auto_reconnect_attempt.get() + 1;
        if attempt > AUTO_RECONNECT_MAX_ATTEMPTS {
            tracing::warn!(
                protocol = "rdp",
                attempts = AUTO_RECONNECT_MAX_ATTEMPTS,
                "[IronRDP] Giving up reconnecting automatically"
            );
            return false;
        }
        ctx.auto_reconnect_attempt.set(attempt);

        // Tear down the dead client, as the graphics retry does.
        *ctx.ironrdp_tx.borrow_mut() = None;
        if let Some(mut client) = ctx.client_ref.borrow_mut().take() {
            client.disconnect();
        }

        if attempt == 1 {
            Self::notify_ironrdp_state(ctx, RdpConnectionState::Disconnected);
        } else {
            *ctx.state.borrow_mut() = RdpConnectionState::Disconnected;
            ctx.drawing_area.queue_draw();
        }
        ctx.reconnect_label.set_text(&i18n_f(
            "Connection lost. Reconnecting (attempt {} of {})…",
            &[
                &attempt.to_string(),
                &AUTO_RECONNECT_MAX_ATTEMPTS.to_string(),
            ],
        ));
        ctx.reconnect_banner.set_visible(true);

        let delay = auto_reconnect_delay(attempt);
        tracing::info!(
            protocol = "rdp",
            attempt,
            delay_secs = delay.as_secs(),
            "[IronRDP] Reconnecting automatically"
        );
        let timer = ctx.auto_reconnect_timer.clone();
        let current_generation = ctx.connection_generation.clone();
        let generation = *ctx.connection_generation.borrow();
        let on_reconnect = ctx.on_reconnect.clone();
        let source = glib::timeout_add_local_once(delay, move || {
            // The source has fired, so its id only needs forgetting.
            let _ = timer.borrow_mut().take();
            // A disconnect or another connect since then owns the widget now.
            if *current_generation.borrow() != generation {
                return;
            }
            if let Some(ref callback) = *on_reconnect.borrow() {
                callback();
            }
        });
        if let Some(previous) = ctx.auto_reconnect_timer.borrow_mut().replace(source) {
            previous.remove();
        }
        true
    }

    /// Handles IronRDP protocol errors with auto-fallback to FreeRDP
    #[cfg(feature = "rdp-embedded")]
    fn handle_ironrdp_error(msg: &str, ctx: &RdpConnectionContext) {
        // While quitting, neither a retry of an automatic reconnection nor a
        // fallback to FreeRDP: the shutdown caused the failure. The window still
        // hears `Disconnected`, which while quitting only closes the session's
        // history entry.
        if crate::shutdown::ignores_session_ends() {
            remove_clipboard_monitor(&ctx.clipboard_monitor, Some(ctx.generation));
            tracing::debug!(
                protocol = "rdp",
                error = %msg,
                "[IronRDP] Session failed while quitting: not handled"
            );
            Self::notify_ironrdp_state(ctx, RdpConnectionState::Disconnected);
            return;
        }
        tracing::error!(
            protocol = "rdp",
            error = %msg,
            "[IronRDP] Protocol error during session"
        );

        // Clean up clipboard monitor on any error
        remove_clipboard_monitor(&ctx.clipboard_monitor, Some(ctx.generation));

        // Decide what to do with the failure. The matching itself lives in
        // `rustconn_core::rdp_client::failure` as a pure, unit-tested function —
        // keeping it here as inline `msg.contains(..)` chains broke every time
        // an upstream error string changed (issues #199, #234, #235).
        //
        // The classes that matter here:
        // * `Authentication` — CredSSP/NLA rejected the credentials. The
        //   external client would fail identically, so no fallback.
        // * `GraphicsPipeline` — GFX/EGFX produced nothing decodable; retry
        //   once with Legacy graphics, then fall back.
        // * `SecurityUnsupported` — the server offers only Standard RDP
        //   Security, which IronRDP does not implement at all (issue #235).
        // * `ProtocolIncompatible` — connector/server mismatch, e.g. GNOME
        //   Remote Desktop's `invalid state (this is a bug)` (issue #199).
        // * `GatewayFailure` — the MS-TSGU tunnel failed; the external client
        //   implements the same tunnel with more authentication methods than
        //   `ironrdp-mstsgu`'s HTTP Basic, so it is worth a try (issue #246).
        let class = rustconn_core::rdp_client::classify_rdp_failure(msg);
        tracing::debug!(
            protocol = "rdp",
            failure_class = ?class,
            "[IronRDP] Failure classified"
        );

        // An automatic reconnection whose attempt could not reach the server —
        // the network may still be down — waits and tries again. Anything else,
        // such as a refused sign-in or a server the embedded client cannot
        // serve, ends the attempts and is handled below as usual.
        if ctx.auto_reconnect_attempt.get() > 0 {
            if class == rustconn_core::rdp_client::RdpFailureClass::Other
                && Self::schedule_auto_reconnect(ctx)
            {
                return;
            }
            ctx.auto_reconnect_attempt.set(0);
            ctx.reconnect_label.set_text(&i18n("Session disconnected"));
        }

        // A KRdp 6.6.x / FreeRDP-3.32 server advertises HYBRID_EX it cannot
        // complete, so the embedded IronRDP client's CredSSP is rejected with
        // STATUS_LOGON_FAILURE (0xc000006d) even with correct credentials — the
        // #366 regression (FreeRDP #13567). Remmina reaches the same server by
        // negotiating plain TLS, which never offers HYBRID_EX. So before
        // believing the auth failure, hand the session once to external FreeRDP
        // with the security layer pinned to TLS (`/sec:tls`), which drops
        // HYBRID_EX exactly as Remmina does. Guarded to fire once: if the
        // TLS-only path is rejected too, the real auth error (with the KRdp
        // advice from `parse_ironrdp_error`) surfaces instead of looping.
        // Two distinct failures against the same family of Linux RDP servers
        // (GRD/KRdp, FreeRDP 3.32) are reached only by negotiating plain TLS,
        // exactly as Remmina and GNOME Connections do, so both hand off to the
        // external client with the security layer pinned to `/sec:tls`:
        //
        // * a CredSSP rejection — KRdp 6.6.x advertises HYBRID_EX it cannot
        //   complete, so the embedded client's NLA is refused with
        //   STATUS_LOGON_FAILURE (0xc000006d) even with correct credentials
        //   (issue #366, FreeRDP #13567);
        // * a silent post-TLS connect stall — a GNOME Remote Desktop server (or
        //   one reached over an SSH bridge) completes TLS and then never answers
        //   the embedded client's NLA/finalize, producing the #392/#381 stall.
        //   `ProtocolIncompatible` already falls this back to the external
        //   client, but the generic path keeps the default HYBRID_EX
        //   negotiation and an explicit `/bpp`, which re-create the same
        //   problem; the TLS-only config matches the working external command.
        //
        // Guarded to fire once (shared guard): if the TLS-only path is rejected
        // too, the real error — the #366 auth advice or the "server
        // incompatible" banner — surfaces instead of looping.
        // A Kerberos CredSSP integrity (MIC) mismatch is the opposite case: the
        // server requires NLA, so a `/sec:tls` retry is refused with
        // HYBRID_REQUIRED_BY_SERVER, while external FreeRDP with `/sec:nla`
        // connects (issue #351). Hand off once, keeping NLA on.
        if !*ctx.tls_only_fallback_attempted.borrow()
            && rustconn_core::rdp_client::warrants_nla_external_fallback(msg)
        {
            *ctx.tls_only_fallback_attempted.borrow_mut() = true;
            tracing::info!(
                protocol = "rdp",
                error = %msg,
                "[IronRDP] CredSSP MIC mismatch, handing off to external FreeRDP pinned to NLA (/sec:nla)"
            );
            if let Some(ref mut config) = *ctx.fallback_config.borrow_mut() {
                config.security_layer = rustconn_core::models::RdpSecurityLayer::Nla;
                config.disable_nla = false;
            } else {
                tracing::warn!(
                    protocol = "rdp",
                    "[IronRDP] no fallback config, external FreeRDP starts without the NLA pin"
                );
            }
            Self::prepare_freerdp_fallback(ctx);
            Self::launch_freerdp_fallback(ctx, msg);
            return;
        }

        // A wrong password against a Windows (or unmarked) server is reported
        // and asked for again, not handed off: core decides by the Server OS.
        let server_os = ctx
            .fallback_config
            .borrow()
            .as_ref()
            .map(|config| config.server_os)
            .unwrap_or_default();
        let tls_only_reason =
            if rustconn_core::rdp_client::warrants_tls_only_fallback(msg, server_os) {
                Some("CredSSP rejected (possible KRdp/FreeRDP-3.32 HYBRID_EX regression)")
            } else if rustconn_core::rdp_client::warrants_tls_only_stall_fallback(msg) {
                Some("connect stalled after TLS (GNOME Remote Desktop / SSH-bridge, #392/#381)")
            } else {
                None
            };
        let should_route_tls_only =
            !*ctx.tls_only_fallback_attempted.borrow() && tls_only_reason.is_some();

        if should_route_tls_only {
            *ctx.tls_only_fallback_attempted.borrow_mut() = true;
            tracing::info!(
                protocol = "rdp",
                error = %msg,
                reason = tls_only_reason.unwrap_or_default(),
                "[IronRDP] handing off to external FreeRDP pinned to TLS (/sec:tls)"
            );
            if let Some(ref mut config) = *ctx.fallback_config.borrow_mut() {
                Self::pin_fallback_to_tls_only(config);
            }
            Self::prepare_freerdp_fallback(ctx);
            Self::launch_freerdp_fallback(ctx, msg);
            return;
        }

        // A CredSSP/NLA rejection with STATUS_LOGON_FAILURE (0xc000006d) is
        // reported to the user by `parse_ironrdp_error` below; `Authentication`
        // does not warrant an external fallback (the external client fails the
        // same CredSSP exchange) so it stops there with actionable advice. See
        // issue #366 for the KRdp/FreeRDP-3.32 Ext-security server regression
        // that produces this status with correct credentials.
        // An attempt made without a password (password source "None") against
        // a server that requires NLA: the server cannot show its own login
        // screen, so the caller must ask for the password instead.
        let attempted_without_password = ctx
            .fallback_config
            .borrow()
            .as_ref()
            .is_some_and(|config| config.password.is_none());
        if attempted_without_password && rustconn_core::rdp_client::server_requires_nla(msg) {
            tracing::info!(
                protocol = "rdp",
                "[IronRDP] Server requires NLA and no password was given, asking for credentials"
            );
            Self::report_ironrdp_error(ctx, &super::credentials_required_message());
            return;
        }
        if !class.warrants_freerdp_fallback() {
            // The config borrow ends with this statement, before the error
            // callback runs: that callback may reconnect, which rewrites it.
            let message = Self::parse_ironrdp_error(msg, ctx.fallback_config.borrow().as_ref());
            Self::report_ironrdp_error(ctx, &message);
            return;
        }

        // GFX errors get one retry with Legacy graphics before the session is
        // handed over to the external client. `gfx_retry_attempted` lives on the
        // polling loop, which a reconnect replaces, so it cannot bound the retry
        // across the reconnect; `force_legacy_graphics` (persisted on the config)
        // is what proves the Legacy attempt has already run. Retrying a session
        // that is already on the Legacy path would loop between Legacy attempts,
        // each restarting the sign-in, so once it is set the session falls back
        // to the external client instead (#218).
        let should_retry_without_gfx = class
            == rustconn_core::rdp_client::RdpFailureClass::GraphicsPipeline
            && !*ctx.gfx_retry_attempted.borrow()
            && ctx.fallback_config.borrow().as_ref().is_none_or(|cfg| {
                matches!(
                    cfg.graphics_mode,
                    rustconn_core::rdp_client::graphics::GraphicsMode::Auto
                ) && !cfg.force_legacy_graphics
            });

        if should_retry_without_gfx {
            *ctx.gfx_retry_attempted.borrow_mut() = true;
            tracing::info!(
                protocol = "rdp",
                error = %msg,
                "[IronRDP] GFX pipeline failed — retrying with Legacy graphics"
            );
            *ctx.ironrdp_tx.borrow_mut() = None;
            if let Some(mut client) = ctx.client_ref.borrow_mut().take() {
                client.disconnect();
            }
            if let Some(ref mut config) = *ctx.fallback_config.borrow_mut() {
                config.force_legacy_graphics = true;
            }
            // Tell the reconnect this flag is the retry's, so `reconnect()`
            // keeps it on instead of clearing it for a fresh GFX attempt — the
            // whole point of the retry is to disable EGFX (#218).
            ctx.force_legacy_next_reconnect.set(true);

            // Give single-session servers one second to tear down the previous
            // NLA session before reconnecting with the legacy graphics path.
            let on_reconnect = ctx.on_reconnect.clone();
            let state = ctx.state.clone();
            let on_state_changed = ctx.on_state_changed.clone();
            glib::timeout_add_local_once(std::time::Duration::from_secs(1), move || {
                *state.borrow_mut() = RdpConnectionState::Connecting;
                if let Some(ref callback) = *on_state_changed.borrow() {
                    callback(RdpConnectionState::Connecting);
                }
                if let Some(ref callback) = *on_reconnect.borrow() {
                    callback();
                }
            });
            return;
        }

        tracing::warn!(
            protocol = "rdp",
            failure_class = ?class,
            error = %msg,
            "[IronRDP] Server incompatible with the embedded client"
        );
        if rustconn_core::rdp_client::is_license_exchange_failure(msg) {
            tracing::info!(
                protocol = "rdp",
                reason = "license_exchange_unsupported",
                "The server runs RDS licensing and the embedded client cannot complete the \
                 licensing exchange (upstream IronRDP #1629) — handing the session to the \
                 external client"
            );
        }

        // A server with only Standard RDP Security (xrdp) ends the session
        // when FreeRDP asks it to resize, so the fallback must not ask.
        if rustconn_core::rdp_client::is_standard_security_only(msg)
            && let Some(ref mut config) = *ctx.fallback_config.borrow_mut()
        {
            Self::pin_fallback_to_fixed_size(config);
        }
        Self::prepare_freerdp_fallback(ctx);

        if class.requires_explicit_consent() {
            Self::request_legacy_security_consent(ctx, msg);
        } else {
            Self::launch_freerdp_fallback(ctx, msg);
        }
    }

    /// Pins an external-FreeRDP fallback config to plain TLS for a Linux RDP
    /// server (GRD/KRdp, FreeRDP 3.32).
    ///
    /// Shared by the two routes that need it — the #366 CredSSP rejection and
    /// the #392/#381 post-TLS stall — so the exact set of flags that was
    /// bisected live against a real KRdp server lives in one place and cannot
    /// drift between the callers.
    #[cfg(feature = "rdp-embedded")]
    fn pin_fallback_to_tls_only(config: &mut RdpConfig) {
        // Pin TLS only — this emits `/sec:tls`, which drops HYBRID/HYBRID_EX
        // from the negotiation. Deliberately NOT `disable_nla`: `/sec:tls`
        // already excludes NLA, and adding `/sec:nla:off` on top produced a
        // conflicting negotiation that failed against KRdp.
        config.security_layer = rustconn_core::models::RdpSecurityLayer::Tls;
        // Drop an explicit colour depth: these servers drive their own
        // framebuffer and answer an explicit `/bpp:32` in the capabilities
        // exchange with PDU_TYPE_DEACTIVATE_ALL (bisected live against a real
        // KRdp — issue #366). None lets FreeRDP negotiate bpp with the server,
        // which is what the working `xfreerdp … /sec:tls` command does.
        config.color_depth = None;
        Self::pin_fallback_to_fixed_size(config);
    }
    /// Opens an external-FreeRDP fallback as a fixed-size window that scales
    /// its content, so the server is never asked to resize the desktop.
    ///
    /// FitScreen emits `/size:100%`, a monitor-sized window the user cannot
    /// resize; a Custom start size with `/smart-sizing` opens a smaller
    /// resizable window whose content scales to fit (issue #366, KRdp, where
    /// `/dynamic-resolution` left the content not fitting). xrdp with
    /// Standard RDP Security drops the session on a resize: it answers the
    /// first `/dynamic-resolution` layout with a deactivate-reactivate whose
    /// finalization FreeRDP 3 rejects (`FINALIZATION_CLIENT_SYNC`, "expected
    /// FINALIZE_SC_SYNCHRONIZE_PDU"), right after the sign-in. smart_sizing and
    /// dynamic_resolution are mutually exclusive (#341).
    #[cfg(feature = "rdp-embedded")]
    fn pin_fallback_to_fixed_size(config: &mut RdpConfig) {
        config.external_display_mode = rustconn_core::models::RdpDisplayMode::Custom;
        config.external_resolution = Some(rustconn_core::models::Resolution::new(1280, 800));
        config.dynamic_resolution = false;
        config.smart_sizing = true;
    }

    /// Clears embedded-client state before an external fallback or consent prompt.
    #[cfg(feature = "rdp-embedded")]
    fn prepare_freerdp_fallback(ctx: &RdpConnectionContext) {
        *ctx.is_embedded.borrow_mut() = false;
        *ctx.is_ironrdp.borrow_mut() = false;
        *ctx.ironrdp_tx.borrow_mut() = None;
        ctx.toolbar.set_visible(false);
        if let Some(mut client) = ctx.client_ref.borrow_mut().take() {
            client.disconnect();
        }
    }

    /// Requests explicit consent before retrying with legacy Standard RDP Security.
    ///
    /// `reason` is carried through to [`Self::launch_freerdp_fallback`] so the
    /// banner can name the cause once the external client is running.
    #[cfg(feature = "rdp-embedded")]
    fn request_legacy_security_consent(ctx: &RdpConnectionContext, reason: &str) {
        let decision_ctx = ctx.clone();
        let decision_reason = reason.to_string();
        let decision: super::types::LegacySecurityDecision = Box::new(move |accepted| {
            if *decision_ctx.connection_generation.borrow() != decision_ctx.generation {
                tracing::debug!(
                    protocol = "rdp",
                    generation = decision_ctx.generation,
                    "Ignoring stale legacy-security decision"
                );
                return;
            }
            if accepted {
                Self::launch_freerdp_fallback(&decision_ctx, &decision_reason);
            } else {
                tracing::info!(protocol = "rdp", "Legacy RDP security fallback rejected");
                Self::report_ironrdp_error(
                    &decision_ctx,
                    &i18n("Connection cancelled because the server requires legacy RDP security."),
                );
            }
        });

        // Take-invoke-restore allows the UI callback to synchronously create a
        // modal dialog without keeping the RefCell borrowed.
        let callback = ctx.on_legacy_security_required.borrow_mut().take();
        if let Some(callback) = callback {
            callback(decision);
            *ctx.on_legacy_security_required.borrow_mut() = Some(callback);
        } else {
            tracing::warn!(
                protocol = "rdp",
                "Legacy RDP security required but no consent handler is installed"
            );
            decision(false);
        }
    }

    /// Launches the external FreeRDP compatibility path after policy approval.
    ///
    /// `reason` is the original failure message, used only to word the banner
    /// shown once the external client is up.
    #[cfg(feature = "rdp-embedded")]
    fn launch_freerdp_fallback(ctx: &RdpConnectionContext, reason: &str) {
        if *ctx.connection_generation.borrow() != ctx.generation {
            tracing::debug!(
                protocol = "rdp",
                generation = ctx.generation,
                "External RDP fallback cancelled because the attempt is stale"
            );
            return;
        }
        let Some(config) = ctx.fallback_config.borrow().as_ref().cloned() else {
            Self::report_ironrdp_error(
                ctx,
                &i18n("Could not prepare the external RDP compatibility client."),
            );
            return;
        };

        // Name the cause when we can. A Windows host running RDS licensing is
        // not "incompatible" in any way the user can act on, and the generic
        // wording sent issue #218 chasing credentials for the wrong reason; the
        // embedded client cannot finish the licensing exchange yet (upstream
        // IronRDP #1629), which is a different and more useful thing to say.
        // A server offering only Standard RDP Security (xrdp's default
        // `security_layer=negotiate`) is fixed on the server, so say how.
        let fallback_notice = if rustconn_core::rdp_client::is_standard_security_only(reason) {
            i18n(
                "The server offers only legacy RDP security, so the session opened in the external RDP client. To open it here, turn on TLS on the server, for example security_layer=tls in xrdp.ini.",
            )
        } else if rustconn_core::rdp_client::is_license_exchange_failure(reason) {
            i18n("Using external RDP client (server requires RDS licensing)")
        } else {
            i18n("Using external RDP client (server incompatible)")
        };

        let launch_handle = SafeFreeRdpLauncher::new().launch_background(config.clone());
        let context = ctx.clone();
        glib::timeout_add_local(EXTERNAL_LAUNCH_POLL_INTERVAL, move || {
            if *context.connection_generation.borrow() != context.generation {
                return glib::ControlFlow::Break;
            }
            let result = match launch_handle.try_recv() {
                Ok(result) => result,
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    return glib::ControlFlow::Continue;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    if *context.connection_generation.borrow() == context.generation {
                        Self::report_ironrdp_error(
                            &context,
                            &i18n("The external RDP client could not be started."),
                        );
                    }
                    return glib::ControlFlow::Break;
                }
            };

            if *context.connection_generation.borrow() != context.generation {
                discard_stale_external_launch(result);
                return glib::ControlFlow::Break;
            }

            let (stderr_buf, stdout_buf) = match result {
                Ok((child, stderr_buf, stdout_buf)) => {
                    tracing::info!(
                        protocol = "rdp",
                        host = %config.host,
                        port = %config.port,
                        "[IronRDP] Fallback to external FreeRDP"
                    );
                    *context.fallback_process.borrow_mut() = Some(child);
                    (stderr_buf, stdout_buf)
                }
                Err(error) => {
                    tracing::error!(
                        protocol = "rdp",
                        %error,
                        host = %config.host,
                        "[IronRDP] External FreeRDP fallback failed"
                    );
                    // Name the FreeRDP 2 that was refused, if that is why
                    // (issue #351); the error below says what to install.
                    if let EmbeddedRdpError::NoSupportedFreeRdp(unsupported) = error {
                        warn_unsupported_freerdp(unsupported);
                    }
                    Self::report_ironrdp_error(
                        &context,
                        &i18n(
                            "Could not start the external RDP client. Install FreeRDP 3 and try again.",
                        ),
                    );
                    return glib::ControlFlow::Break;
                }
            };

            // Stay Connecting until the exit watchdog confirms the client
            // survives its early-exit window; it promotes to Connected then, so
            // a client that dies right after launch (the xrdp/X11 fallback that
            // exits ~0.5 s later) is reported failed and the sidebar never shows
            // it connected.
            Self::notify_ironrdp_state(&context, RdpConnectionState::Connecting);
            let callback = context.on_fallback.borrow_mut().take();
            if let Some(ref callback) = callback {
                callback(&fallback_notice);
            }
            *context.on_fallback.borrow_mut() = callback;

            arm_external_exit_watchdog(
                context.fallback_process.clone(),
                context.state.clone(),
                context.on_state_changed.clone(),
                context.on_error.clone(),
                context.on_cert_changed.clone(),
                context.drawing_area.clone(),
                stderr_buf,
                stdout_buf,
                config.host.clone(),
                config.port,
            );
            glib::ControlFlow::Break
        });
    }

    /// Updates state without holding a callback cell across user code.
    #[cfg(feature = "rdp-embedded")]
    fn notify_ironrdp_state(ctx: &RdpConnectionContext, state: RdpConnectionState) {
        *ctx.state.borrow_mut() = state;
        // Repaint the placeholder: without this the Cairo surface keeps showing
        // the previous state's text — e.g. the external-fallback path set
        // Connected but the widget stayed on "Starting RDP…", and the later
        // Disconnected on client exit never showed either (issue #366).
        ctx.drawing_area.queue_draw();
        let callback = ctx.on_state_changed.borrow_mut().take();
        if let Some(ref callback) = callback {
            callback(state);
        }
        *ctx.on_state_changed.borrow_mut() = callback;
    }

    /// Reports a terminal IronRDP failure without RefCell re-entrancy.
    #[cfg(feature = "rdp-embedded")]
    fn report_ironrdp_error(ctx: &RdpConnectionContext, message: &str) {
        ctx.toolbar.set_visible(false);
        Self::notify_ironrdp_state(ctx, RdpConnectionState::Error);
        let callback = ctx.on_error.borrow_mut().take();
        if let Some(ref callback) = callback {
            callback(message);
        }
        *ctx.on_error.borrow_mut() = callback;
    }

    /// Parses IronRDP error messages into user-friendly descriptions.
    ///
    /// The NLA sign-in part is classified in core, by
    /// `rustconn_core::rdp_client::classify_auth_failure`; this only words the
    /// result. `config` is the attempt that failed: whether it asked for
    /// Kerberos changes the advice for a refused account, and its domain names
    /// the realm when sspi's message does not.
    #[cfg(feature = "rdp-embedded")]
    fn parse_ironrdp_error(msg: &str, config: Option<&RdpConfig>) -> String {
        use rustconn_core::rdp_client::{classify_auth_failure, kerberos_realm};

        if let Some(kind) = classify_auth_failure(msg) {
            let kerberos = config.is_some_and(|config| config.kerberos_enabled);
            let realm = config.and_then(|config| {
                kerberos_realm(config.username.as_deref(), config.domain.as_deref())
            });
            let server_os = config.map(|config| config.server_os).unwrap_or_default();
            return Self::auth_failure_message(&kind, kerberos, realm.as_deref(), server_os);
        }
        // Worded by the error's own text: a `tls` or `timed out` somewhere in
        // a session error's cause chain says nothing about the connection.
        let own = rustconn_core::rdp_client::split_error_cause(msg).0;
        // TLS errors
        if own.contains("TLS") || own.contains("tls") {
            return i18n("TLS connection failed. The server may not support this security level.");
        }
        // Connection refused / unreachable
        if own.contains("Connection refused") || own.contains("connection refused") {
            return i18n("Connection refused. Check host and port.");
        }
        if own.contains("timed out") || own.contains("Timeout") {
            return i18n("Connection timed out. Check that the host is reachable.");
        }
        // Fallback: the original message (already formatted by
        // EmbeddedClientError), cause chain included, for the history entry.
        msg.to_string()
    }

    /// Words a classified NLA sign-in failure for the user (issue #351).
    ///
    /// `kerberos` says whether the attempt asked for Kerberos, `realm` is the
    /// realm derived from the connection, used when sspi's message names none.
    /// `server_os` is the connection's Server OS setting, which words a wrong
    /// password ([`super::invalid_credentials_message`]).
    #[cfg(feature = "rdp-embedded")]
    fn auth_failure_message(
        kind: &rustconn_core::rdp_client::AuthFailureKind,
        kerberos: bool,
        realm: Option<&str>,
        server_os: rustconn_core::models::RdpServerOs,
    ) -> String {
        use rustconn_core::rdp_client::AuthFailureKind as Kind;

        match kind {
            Kind::InvalidCredentials => super::invalid_credentials_message(server_os),
            // STATUS_ACCOUNT_RESTRICTION over NTLM is what an account in AD
            // "Protected Users" gets; Kerberos is the way in.
            Kind::AccountRestriction if !kerberos => i18n(
                "Account restrictions refused this sign-in. Protected Users members cannot use NTLM: turn on Kerberos Authentication in the connection's RDP settings.",
            ),
            Kind::AccountRestriction | Kind::LogonRestriction => {
                i18n("Authentication failed: account restrictions prevent this login.")
            }
            Kind::PasswordMustChange => i18n(
                "The password must be changed before the first sign-in. Change it or ask the server administrator to reset it, then connect again.",
            ),
            Kind::AccountDisabled => {
                i18n("The account is disabled. Ask the server administrator to enable it.")
            }
            Kind::AccountLockedOut => i18n(
                "The account is locked out after too many failed sign-ins. Wait for the lockout to end or ask the server administrator to unlock it.",
            ),
            Kind::PasswordExpired => i18n(
                "The password has expired. Change it or ask the server administrator to reset it, then connect again.",
            ),
            Kind::AccountExpired => i18n("Authentication failed: account has expired."),
            Kind::AccountRevoked => {
                i18n("Authentication failed: account is disabled, locked out or expired.")
            }
            Kind::LogonTypeNotGranted => {
                i18n("Authentication failed: user is not allowed to log on to this computer.")
            }
            Kind::NoKdc { realm: named } => match named.as_deref().or(realm) {
                Some(realm) => i18n_f(
                    "No Kerberos KDC was found for the {} realm. Enter a KDC Address in the connection's RDP settings or add the realm to /etc/krb5.conf.",
                    &[realm],
                ),
                None => i18n(
                    "Kerberos needs the DNS domain. Enter it in the Domain field, for example EXAMPLE.COM.",
                ),
            },
            Kind::KdcUnreachable => i18n(
                "Could not reach the Kerberos KDC. Enter a domain controller's name or IP address as the KDC Address in the connection's RDP settings.",
            ),
            Kind::ClockSkew => i18n(
                "Kerberos sign-in failed: this computer's clock differs from the domain's by more than five minutes. Synchronize the clock and try again.",
            ),
            Kind::UnknownServerPrincipal => i18n(
                "The domain does not know this server by the name in Host. Connect by the server's DNS name, as registered in the domain.",
            ),
            Kind::Generic => i18n("NLA authentication failed. Check username and password."),
        }
    }

    /// Warns before connecting about settings Kerberos cannot work with.
    ///
    /// Advisory only, the connection goes ahead. These settings make Kerberos
    /// fail with errors that do not point back at them — sspi even switches an
    /// IP address to NTLM without saying so — so they are named up front.
    #[cfg(feature = "rdp-embedded")]
    fn warn_about_kerberos_settings(host: &str, username: Option<&str>, domain: Option<&str>) {
        use rustconn_core::rdp_client::{KerberosHint, kerberos_preflight};

        for hint in kerberos_preflight(host, username, domain) {
            tracing::warn!(
                protocol = "rdp",
                host = %host,
                ?hint,
                "Kerberos is unlikely to work with this connection's settings"
            );
            let message = match hint {
                KerberosHint::HostNotDnsName => i18n(
                    "Kerberos needs the server's DNS name. Connecting by IP address or through an SSH tunnel fails.",
                ),
                KerberosHint::ShortDomainName => i18n(
                    "Kerberos needs the DNS domain, for example EXAMPLE.COM, not the short domain name.",
                ),
                KerberosHint::MissingDomain => i18n(
                    "Kerberos needs the DNS domain. Enter it in the Domain field, for example EXAMPLE.COM.",
                ),
            };
            crate::toast::show_warning_toast_on_active_window(&message);
        }
    }

    /// Handles cursor update events from IronRDP, with HiDPI downscaling
    #[cfg(feature = "rdp-embedded")]
    fn handle_cursor_update(
        drawing_area: &gtk4::DrawingArea,
        cursor_scale: f64,
        hotspot_x: u16,
        hotspot_y: u16,
        width: u16,
        height: u16,
        data: &[u8],
    ) {
        use gtk4::gdk;

        let expected = usize::from(width) * usize::from(height) * 4;
        if data.len() < expected {
            tracing::warn!(
                expected,
                actual = data.len(),
                "Cursor bitmap data too small, skipping"
            );
            return;
        }

        // The server renders the pointer at the session DPI, which now matches
        // our display scale — so a 200% session sends a 2× (device-pixel) cursor
        // bitmap. GDK interprets a cursor texture's dimensions as *logical*
        // pixels (there is no HiDPI/scale hint on `from_texture`), so handing it
        // the raw device bitmap yields a cursor ~`scale`× too large. We therefore
        // downscale device→logical here.
        //
        // The downscale is an area-average (box filter), NOT nearest-neighbor:
        // NN samples one source pixel per destination pixel and drops the rest,
        // which erased the thin 1px strokes of HiDPI cursors (the "half missing"
        // pointer). Averaging every covered source pixel preserves them. At
        // Display Scale = Auto the session runs at 100%, so `scale` is 1.0 and
        // this is an identity copy (plus premultiply + R↔B swap for GDK).
        let w = usize::from(width);
        let h = usize::from(height);
        let bpp = 4;
        let scale = cursor_scale.max(1.0);
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "cursor dimensions are small and non-negative; logical size fits usize"
        )]
        let dst_w = ((w as f64 / scale).round() as usize).max(1);
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "cursor dimensions are small and non-negative; logical size fits usize"
        )]
        let dst_h = ((h as f64 / scale).round() as usize).max(1);

        // Contiguous source spans: sx1 of column N equals sx0 of column N+1, so
        // every source pixel contributes to exactly one destination pixel.
        let span = |d: usize, src_max: usize| {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "cursor dimensions are small and non-negative; span fits usize"
            )]
            let lo = ((d as f64) * scale).round() as usize;
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "cursor dimensions are small and non-negative; span fits usize"
            )]
            let hi = (((d + 1) as f64) * scale).round() as usize;
            (lo.min(src_max), hi.min(src_max).max(lo + 1).min(src_max))
        };

        // Output is B8g8r8a8 premultiplied: server data is straight-alpha RGBA,
        // so we premultiply before averaging (correct edge blending) and swap
        // R↔B on write.
        let mut out = vec![0u8; dst_w * dst_h * bpp];
        for dy in 0..dst_h {
            let (sy0, sy1) = span(dy, h);
            for dx in 0..dst_w {
                let (sx0, sx1) = span(dx, w);
                let (mut acc_r, mut acc_g, mut acc_b, mut acc_a, mut count) =
                    (0u32, 0u32, 0u32, 0u32, 0u32);
                for sy in sy0..sy1 {
                    for sx in sx0..sx1 {
                        let o = (sy * w + sx) * bpp;
                        let a = u32::from(data[o + 3]);
                        acc_r += u32::from(data[o]) * a / 255;
                        acc_g += u32::from(data[o + 1]) * a / 255;
                        acc_b += u32::from(data[o + 2]) * a / 255;
                        acc_a += a;
                        count += 1;
                    }
                }
                let count = count.max(1);
                let d = (dy * dst_w + dx) * bpp;
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "averaged 8-bit channel stays within u8"
                )]
                {
                    out[d] = (acc_b / count) as u8; // B
                    out[d + 1] = (acc_g / count) as u8; // G
                    out[d + 2] = (acc_r / count) as u8; // R
                    out[d + 3] = (acc_a / count) as u8; // A
                }
            }
        }

        let hotspot_logical_x = (f64::from(hotspot_x) / scale).round() as i32;
        let hotspot_logical_y = (f64::from(hotspot_y) / scale).round() as i32;

        let bytes = glib::Bytes::from(&out);
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_possible_wrap,
            reason = "logical cursor dimensions are small and fit i32 texture args"
        )]
        let texture = gdk::MemoryTexture::new(
            dst_w as i32,
            dst_h as i32,
            gdk::MemoryFormat::B8g8r8a8Premultiplied,
            &bytes,
            dst_w * bpp,
        );
        let cursor =
            gdk::Cursor::from_texture(&texture, hotspot_logical_x, hotspot_logical_y, None);
        drawing_area.set_cursor(Some(&cursor));
    }

    /// Fallback when rdp-embedded feature is not enabled
    #[cfg(not(feature = "rdp-embedded"))]
    pub(super) fn connect_ironrdp(&self, _config: &RdpConfig) -> Result<(), EmbeddedRdpError> {
        Err(EmbeddedRdpError::FallbackToExternal(
            "IronRDP not available (rdp-embedded feature not enabled)".to_string(),
        ))
    }

    /// Cleans up embedded mode resources
    pub(super) fn cleanup_embedded_mode(&self) {
        if let Some(handler_id) = self.resize_handler_id.borrow_mut().take() {
            self.drawing_area.disconnect(handler_id);
        }
        remove_clipboard_monitor(&self.clipboard_monitor, None);
        if let Some(mut thread) = self.freerdp_thread.borrow_mut().take() {
            thread.shutdown();
        }
        *self.is_embedded.borrow_mut() = false;
    }

    /// Connects using external mode with user notification
    ///
    /// The notice comes from the launch once the client is up. Sent up front,
    /// as it used to be, it promised a window ahead of a launch that then found
    /// no FreeRDP 3 to run (issue #351).
    pub(super) fn connect_external_with_notification(
        &self,
        config: &RdpConfig,
    ) -> Result<(), EmbeddedRdpError> {
        let generation = *self.connection_generation.borrow();
        Self::launch_external_with_context(&self.external_launch_context(generation), config, true)
    }

    /// Connects using embedded mode (wlfreerdp) with thread isolation
    fn connect_embedded(&self, config: &RdpConfig) -> Result<(), EmbeddedRdpError> {
        tracing::debug!(
            protocol = "rdp",
            host = %config.host,
            port = config.port,
            "Attempting embedded FreeRDP connection"
        );

        // Spawn FreeRDP in a dedicated thread to isolate Qt/GTK conflicts
        let freerdp_thread = FreeRdpThread::spawn(config)?;

        // Send connect command to the thread
        freerdp_thread.send_command(RdpCommand::Connect(Box::new(config.clone())))?;

        // Store the thread handle
        *self.freerdp_thread.borrow_mut() = Some(freerdp_thread);
        *self.is_embedded.borrow_mut() = true;

        // Initialize RDP dimensions from config
        *self.rdp_width.borrow_mut() = config.width;
        *self.rdp_height.borrow_mut() = config.height;

        // Set state to connecting - actual connected state will be set
        // when we receive the Connected event from the thread
        self.set_state(RdpConnectionState::Connecting);

        // Set up a GLib timeout to poll for RDP events (~30 FPS)
        let state = self.state.clone();
        let drawing_area = self.drawing_area.clone();
        let on_state_changed = self.on_state_changed.clone();
        let on_error = self.on_error.clone();
        let rdp_width_ref = self.rdp_width.clone();
        let rdp_height_ref = self.rdp_height.clone();
        let is_embedded = self.is_embedded.clone();
        let freerdp_thread_ref = self.freerdp_thread.clone();
        // This attempt's generation. A disconnect or a newer attempt bumps the
        // counter, and this loop must not act on the thread that replaced it.
        let generation = *self.connection_generation.borrow();
        let connection_generation = self.connection_generation.clone();
        // An exit of the client right after launch is reported exactly as the
        // external client's early exit is (issue #351).
        let failure_cells = ExternalFailureCells {
            state: self.state.clone(),
            on_state_changed: self.on_state_changed.clone(),
            on_error: self.on_error.clone(),
            on_cert_changed: self.on_cert_changed.clone(),
            drawing_area: self.drawing_area.clone(),
            host: config.host.clone(),
            port: config.port,
        };
        // The external client takes over when the thread cannot start its own.
        let external_context = self.external_launch_context(generation);
        let fallback_config = config.clone();

        // Mouse jiggler handles + config — armed on Connected here because this
        // event path sets the state directly, bypassing set_state (#185).
        let jiggler = self.jiggler_handles();
        let jiggler_config = self.config.clone();
        let view_only = self.view_only.clone();
        let view_only_button = self.view_only_button.clone();

        glib::timeout_add_local(std::time::Duration::from_millis(33), move || {
            // Check if we're still in embedded mode, and still this attempt
            if !*is_embedded.borrow() || *connection_generation.borrow() != generation {
                return glib::ControlFlow::Break;
            }

            // Drain the events before acting on any of them: a callback below
            // can end the session, which takes the thread out of this cell, so
            // the cell must not stay borrowed while they run.
            let events: Vec<RdpEvent> = match freerdp_thread_ref.borrow().as_ref() {
                Some(thread) => std::iter::from_fn(|| thread.try_recv_event()).collect(),
                None => return glib::ControlFlow::Break,
            };

            for event in events {
                match event {
                    RdpEvent::Connected => {
                        tracing::debug!(protocol = "rdp", "FreeRDP connected");
                        *state.borrow_mut() = RdpConnectionState::Connected;
                        super::with_callback(&on_state_changed, |callback| {
                            callback(RdpConnectionState::Connected);
                        });
                        // The View Only toggle follows the connection's
                        // configured mode, as in the IronRDP handler (the
                        // toggle's handler keeps the jiggler and the input
                        // gate in step).
                        view_only_button.set_active(
                            jiggler_config
                                .borrow()
                                .as_ref()
                                .is_some_and(|c| c.view_only),
                        );
                        // A new connection resets to normal input (below), so only
                        // arm when view-only is off — otherwise a reconnect would
                        // re-move the cursor while we observe.
                        if !view_only.get()
                            && let Some(interval) = jiggler_config
                                .borrow()
                                .as_ref()
                                .filter(|c| c.jiggler_enabled)
                                .map(|c| c.jiggler_interval_secs)
                        {
                            jiggler.start(interval);
                        }
                        drawing_area.queue_draw();
                    }
                    RdpEvent::Disconnected => {
                        tracing::debug!(protocol = "rdp", "FreeRDP disconnected");
                        jiggler.stop();
                        *state.borrow_mut() = RdpConnectionState::Disconnected;
                        super::with_callback(&on_state_changed, |callback| {
                            callback(RdpConnectionState::Disconnected);
                        });
                        drawing_area.queue_draw();
                        return glib::ControlFlow::Break;
                    }
                    RdpEvent::Error(msg) => {
                        tracing::error!(protocol = "rdp", error = %msg, "FreeRDP error");
                        jiggler.stop();
                        *state.borrow_mut() = RdpConnectionState::Error;
                        super::with_callback(&on_error, |callback| callback(&msg));
                        drawing_area.queue_draw();
                        return glib::ControlFlow::Break;
                    }
                    RdpEvent::FallbackTriggered(reason) => {
                        // The thread could not start its client. Hand the
                        // session to the external client instead of leaving it
                        // in Connecting with nothing behind it.
                        tracing::warn!(
                            protocol = "rdp",
                            reason = %reason,
                            "Embedded FreeRDP could not start — using the external client"
                        );
                        jiggler.stop();
                        *is_embedded.borrow_mut() = false;
                        let thread = freerdp_thread_ref.borrow_mut().take();
                        if let Some(mut thread) = thread {
                            thread.shutdown();
                        }
                        let _ = Self::launch_external_with_context(
                            &external_context,
                            &fallback_config,
                            true,
                        );
                        return glib::ControlFlow::Break;
                    }
                    RdpEvent::ClientExited(exit) => {
                        jiggler.stop();
                        report_embedded_client_exit(&exit, &failure_cells);
                        return glib::ControlFlow::Break;
                    }
                    RdpEvent::FrameUpdate {
                        x,
                        y,
                        width,
                        height,
                    } => {
                        if width > 0 && height > 0 {
                            let current_w = *rdp_width_ref.borrow();
                            let current_h = *rdp_height_ref.borrow();
                            if width != current_w || height != current_h {
                                tracing::debug!(
                                    protocol = "rdp",
                                    width,
                                    height,
                                    "FreeRDP resolution changed"
                                );
                                *rdp_width_ref.borrow_mut() = width;
                                *rdp_height_ref.borrow_mut() = height;
                            }
                        }
                        drawing_area.queue_draw();
                        let _ = (x, y); // Suppress unused warnings
                    }
                    RdpEvent::AuthRequired => {
                        tracing::debug!(protocol = "rdp", "FreeRDP authentication required");
                    }
                }
            }

            glib::ControlFlow::Continue
        });

        Ok(())
    }

    /// Launches FreeRDP using a generation-bound context.
    fn launch_external_with_context(
        context: &ExternalLaunchContext,
        config: &RdpConfig,
        notify_fallback: bool,
    ) -> Result<(), EmbeddedRdpError> {
        if !context.is_current() {
            tracing::debug!(
                protocol = "rdp",
                generation = context.generation,
                "External RDP launch cancelled because the attempt is stale"
            );
            return Ok(());
        }

        let launch_handle = SafeFreeRdpLauncher::new().launch_background(config.clone());
        let launch_context = context.clone();
        let launch_config = config.clone();
        glib::timeout_add_local(EXTERNAL_LAUNCH_POLL_INTERVAL, move || {
            if !launch_context.is_current() {
                return glib::ControlFlow::Break;
            }
            let result = match launch_handle.try_recv() {
                Ok(result) => result,
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    return glib::ControlFlow::Continue;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    Self::report_external_error(
                        &launch_context,
                        &i18n("The external RDP client could not be started."),
                    );
                    return glib::ControlFlow::Break;
                }
            };

            if !launch_context.is_current() {
                discard_stale_external_launch(result);
                return glib::ControlFlow::Break;
            }

            match result {
                Ok((child, stderr_buf, stdout_buf)) => {
                    *launch_context.process.borrow_mut() = Some(child);
                    *launch_context.stderr_lines.borrow_mut() = Some(stderr_buf.clone());
                    *launch_context.stdout_lines.borrow_mut() = Some(stdout_buf.clone());
                    *launch_context.is_embedded.borrow_mut() = false;
                    // Stay Connecting until the exit watchdog confirms the
                    // client survives its early-exit window; it promotes to
                    // Connected then, so a client that dies right after launch
                    // (e.g. the macOS X11 xfreerdp with no display) is reported
                    // failed and the sidebar never shows it connected.
                    *launch_context.state.borrow_mut() = RdpConnectionState::Connecting;
                    let callback = launch_context.on_state_changed.borrow_mut().take();
                    if let Some(ref callback) = callback {
                        callback(RdpConnectionState::Connecting);
                    }
                    *launch_context.on_state_changed.borrow_mut() = callback;
                    launch_context.drawing_area.queue_draw();
                    if notify_fallback {
                        let callback = launch_context.on_fallback.borrow_mut().take();
                        if let Some(ref callback) = callback {
                            callback(&i18n("RDP session will open in an external window"));
                        }
                        *launch_context.on_fallback.borrow_mut() = callback;
                    }
                    arm_external_exit_watchdog(
                        launch_context.process.clone(),
                        launch_context.state.clone(),
                        launch_context.on_state_changed.clone(),
                        launch_context.on_error.clone(),
                        launch_context.on_cert_changed.clone(),
                        launch_context.drawing_area.clone(),
                        stderr_buf,
                        stdout_buf,
                        launch_config.host.clone(),
                        launch_config.port,
                    );
                }
                Err(error) => {
                    let detail = error.to_string();
                    let client_missing =
                        detail.contains("not found") || detail.contains("No such file");
                    let message = match error {
                        // Only FreeRDP 2, or nothing at all, is installed: say
                        // so once, then fail (issue #351).
                        EmbeddedRdpError::NoSupportedFreeRdp(unsupported) => {
                            warn_unsupported_freerdp(unsupported);
                            no_supported_freerdp_message()
                        }
                        _ if client_missing => no_supported_freerdp_message(),
                        _ => i18n_f("Failed to start FreeRDP: {}", &[&detail]),
                    };
                    tracing::error!(
                        protocol = "rdp",
                        error = %detail,
                        "[FreeRDP] External client could not be launched"
                    );
                    Self::report_external_error(&launch_context, &message);
                }
            }
            glib::ControlFlow::Break
        });
        Ok(())
    }

    /// Reports an external-launch failure without retaining callback borrows.
    fn report_external_error(context: &ExternalLaunchContext, message: &str) {
        if !context.is_current() {
            return;
        }
        *context.state.borrow_mut() = RdpConnectionState::Error;
        let state_callback = context.on_state_changed.borrow_mut().take();
        if let Some(ref callback) = state_callback {
            callback(RdpConnectionState::Error);
        }
        *context.on_state_changed.borrow_mut() = state_callback;

        let error_callback = context.on_error.borrow_mut().take();
        if let Some(ref callback) = error_callback {
            callback(message);
        }
        *context.on_error.borrow_mut() = error_callback;
    }

    /// Disconnects from the RDP server
    ///
    /// This method properly cleans up all resources including:
    /// - FreeRDP thread (if using embedded mode)
    /// - External process (if using external mode)
    /// - Wayland surface resources
    /// - Pixel buffer
    pub fn disconnect(&self) {
        // Increment connection generation to invalidate any active polling loops
        *self.connection_generation.borrow_mut() += 1;

        // A pending automatic reconnection must not bring a closed session back.
        self.auto_reconnect_attempt.set(0);
        if let Some(timer) = self.auto_reconnect_timer.borrow_mut().take() {
            timer.remove();
        }

        // Disconnect resize signal handler
        if let Some(handler_id) = self.resize_handler_id.borrow_mut().take() {
            self.drawing_area.disconnect(handler_id);
        }

        // The clipboard monitor is attached to the display-global GdkClipboard,
        // which outlives this widget. Left connected it keeps running a
        // selection read for every copy anywhere in the application, for the
        // rest of the process lifetime — the path that crashed in issue #261.
        // This runs on every teardown, including `Drop`.
        remove_clipboard_monitor(&self.clipboard_monitor, None);

        // Shutdown FreeRDP thread if running
        if let Some(mut thread) = self.freerdp_thread.borrow_mut().take() {
            thread.shutdown();
        }

        // Kill external process if running
        self.terminate_external_process();

        // Clear Cairo-backed buffer
        self.cairo_buffer.borrow_mut().clear();

        // Drop any in-flight "Save N Files" batch and the folder-pick hold
        // with it. Without this a download or an open folder picker cut off
        // by a disconnect or reconnect never settles — the new session's
        // monitor would then see `holds_local_announce()` stuck true forever
        // and silently defer every later local clipboard change (issue #390,
        // review finding: hold surviving session teardown).
        #[cfg(feature = "rdp-embedded")]
        {
            self.file_transfer.borrow_mut().clear();
            self.save_files_button.set_visible(false);
            self.save_files_button.set_sensitive(true);
        }

        // Reset state (but keep config for potential reconnect)
        *self.is_embedded.borrow_mut() = false;
        self.set_state(RdpConnectionState::Disconnected);
    }

    /// Reconnects using the stored configuration
    ///
    /// This method attempts to reconnect to the RDP server using the
    /// configuration from the previous connection.
    ///
    /// # Errors
    ///
    /// Returns an error if no previous configuration exists or if
    /// the connection fails.
    pub fn reconnect(&self) -> Result<(), EmbeddedRdpError> {
        let config = self.config.borrow().clone();
        if let Some(mut config) = config {
            // A user-initiated reconnect gives the GFX pipeline another chance,
            // so `force_legacy_graphics` is cleared. The one exception is the
            // automatic GFX→Legacy retry, which sets `force_legacy_next_reconnect`
            // first: that reconnect must keep Legacy on, or the retry would
            // re-register EGFX and never actually disable it. The flag is
            // consumed here so the next user reconnect is a fresh GFX attempt
            // again. (Issue #218)
            if !self.force_legacy_next_reconnect.replace(false) {
                config.force_legacy_graphics = false;
            }
            self.connect(&config)
        } else {
            Err(EmbeddedRdpError::Connection(
                "No previous configuration to reconnect".to_string(),
            ))
        }
    }

    /// Reconnects with a new resolution
    ///
    /// This method disconnects and reconnects with the specified resolution.
    /// Used when Display Control is not available for dynamic resize.
    ///
    /// # Errors
    ///
    /// Returns an error if no previous configuration exists or if
    /// the connection fails.
    pub fn reconnect_with_resolution(
        &self,
        width: u32,
        height: u32,
    ) -> Result<(), EmbeddedRdpError> {
        let config = self.config.borrow().clone();
        if let Some(mut config) = config {
            tracing::info!(
                protocol = "rdp",
                width,
                height,
                "Reconnecting with new resolution"
            );
            config = config.with_resolution(width, height);
            self.connect(&config)
        } else {
            Err(EmbeddedRdpError::Connection(
                "No previous configuration to reconnect".to_string(),
            ))
        }
    }

    /// Kills the external FreeRDP process if running, then reaps it.
    ///
    /// Not graceful, and the comments here used to claim otherwise:
    /// `std::process::Child::kill` sends `SIGKILL`, which cannot be caught, so
    /// there is no shutdown for FreeRDP to perform and nothing to wait out. The
    /// reap that follows is what stops a zombie, not part of any escalation.
    ///
    /// That is the deliberate answer rather than an omission. A `SIGTERM` grace
    /// period exists for a session child — `terminal::child_teardown` gives one to
    /// `telnet`, `ssh` and `picocom` — because the process on the other end may be
    /// a shell running an editor with unsaved work. An external viewer is a window
    /// onto a desktop that lives on the remote host; it holds no local state that
    /// a clean exit would flush, so the grace period would buy nothing and delay
    /// the teardown of every session by its length.
    fn terminate_external_process(&self) {
        if let Some(mut child) = self.process.borrow_mut().take() {
            let _ = child.kill();

            // Wait for the process to exit with a timeout
            // This prevents zombie processes
            match child.try_wait() {
                Ok(Some(_status)) => {
                    // Process already exited
                }
                Ok(None) => {
                    // Process still running, wait for it
                    let _ = child.wait();
                }
                Err(_) => {
                    // Error checking status, try to wait anyway
                    let _ = child.wait();
                }
            }
        }
    }

    /// Checks if the external process is still running
    ///
    /// Returns `true` if the process is running, `false` otherwise.
    pub fn is_process_running(&self) -> bool {
        if let Some(ref mut child) = *self.process.borrow_mut() {
            match child.try_wait() {
                Ok(Some(_)) => {
                    // Process has exited
                    false
                }
                Ok(None) => {
                    // Process is still running
                    true
                }
                Err(_) => {
                    // Error checking, assume not running
                    false
                }
            }
        } else {
            false
        }
    }

    /// Checks the connection status and updates state if process has exited
    ///
    /// This should be called periodically to detect when external processes
    /// have terminated unexpectedly.
    pub fn check_connection_status(&self) {
        // Check external process
        if !*self.is_embedded.borrow()
            && self.process.borrow().is_some()
            && !self.is_process_running()
        {
            // Process has exited, update state
            self.process.borrow_mut().take();
            self.set_state(RdpConnectionState::Disconnected);
        }

        // Check embedded mode thread
        if *self.is_embedded.borrow()
            && let Some(ref thread) = *self.freerdp_thread.borrow()
        {
            match thread.state() {
                FreeRdpThreadState::Error => {
                    self.set_state(RdpConnectionState::Error);
                }
                FreeRdpThreadState::ShuttingDown => {
                    self.set_state(RdpConnectionState::Disconnected);
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use rustconn_core::models::{RdpAudioMode, RdpSecurityLayer};

    use super::{
        FreeRdpRequirement, FreerdpFailure, RdpConfig, certificate_thumbprints,
        classify_client_output, reports_changed_certificate,
    };

    fn config_with(change: impl FnOnce(&mut RdpConfig)) -> RdpConfig {
        let mut config = RdpConfig::new("rdp.example.com");
        change(&mut config);
        config
    }

    /// The xrdp connection that dropped after sign-in: Fit Screen and dynamic
    /// resolution. The legacy-security fallback must open a fixed window that
    /// scales instead, so FreeRDP never asks xrdp to resize.
    #[cfg(feature = "rdp-embedded")]
    #[test]
    fn the_fixed_size_fallback_never_asks_the_server_to_resize() {
        let mut config = config_with(|c| {
            c.external_display_mode = rustconn_core::models::RdpDisplayMode::FitScreen;
            c.dynamic_resolution = true;
            c.smart_sizing = false;
        });
        super::super::EmbeddedRdpWidget::pin_fallback_to_fixed_size(&mut config);
        assert!(!config.dynamic_resolution);
        assert!(config.smart_sizing);
        assert_eq!(
            config.external_display_mode,
            rustconn_core::models::RdpDisplayMode::Custom
        );
        assert!(config.external_resolution.is_some());
    }

    /// The reporter's connection: security layer TLS, no TLS level set. The
    /// cause is TLS without NLA — not a TLS version, which the old message
    /// claimed while printing "TLS level None" (issue #351).
    #[test]
    fn a_tls_only_connection_names_tls_without_nla() {
        let config = config_with(|c| c.security_layer = RdpSecurityLayer::Tls);
        assert_eq!(
            FreeRdpRequirement::of(&config),
            Some(FreeRdpRequirement::TlsWithoutNla)
        );
        // TLS without NLA comes first even when a legacy TLS level is set too.
        let config = config_with(|c| {
            c.security_layer = RdpSecurityLayer::Tls;
            c.tls_security_level = Some(0);
        });
        assert_eq!(
            FreeRdpRequirement::of(&config),
            Some(FreeRdpRequirement::TlsWithoutNla)
        );
    }

    #[test]
    fn each_freerdp_only_setting_maps_to_its_own_cause() {
        let cases = [
            (
                config_with(|c| c.security_layer = RdpSecurityLayer::Rdp),
                FreeRdpRequirement::LegacyRdpSecurity,
            ),
            (
                config_with(|c| c.tls_security_level = Some(1)),
                FreeRdpRequirement::LegacyTls,
            ),
            (
                config_with(|c| {
                    c.security_layer = RdpSecurityLayer::Nla;
                    c.tls_security_level = Some(0);
                }),
                FreeRdpRequirement::LegacyTls,
            ),
            (
                config_with(|c| c.remote_app_program = Some("||notepad".to_string())),
                FreeRdpRequirement::RemoteApp,
            ),
            (
                config_with(|c| c.audio_mode = RdpAudioMode::Remote),
                FreeRdpRequirement::RemoteAudio,
            ),
        ];
        for (config, expected) in cases {
            assert_eq!(FreeRdpRequirement::of(&config), Some(expected));
        }
    }

    #[test]
    fn microphone_needs_freerdp_only_without_local_audio() {
        let config = config_with(|c| c.microphone_enabled = true);
        let expected = (!cfg!(feature = "rdp-audio")).then_some(FreeRdpRequirement::Microphone);
        assert_eq!(FreeRdpRequirement::of(&config), expected);
    }

    #[test]
    fn a_connection_ironrdp_can_serve_needs_no_freerdp() {
        for config in [
            RdpConfig::new("rdp.example.com"),
            config_with(|c| c.security_layer = RdpSecurityLayer::Nla),
            config_with(|c| c.tls_security_level = Some(2)),
            config_with(|c| c.remote_app_program = Some(String::new())),
            config_with(|c| c.audio_mode = RdpAudioMode::Local),
            // External-only, so it waits for a FreeRDP session instead of forcing one
            config_with(|c| c.smartcard_enabled = true),
            // Brokers are followed by the embedded client too
            config_with(|c| c.load_balance_info = Some("tsv://x.1.y".to_string())),
        ] {
            assert_eq!(FreeRdpRequirement::of(&config), None);
        }
    }

    /// Every cause reads as a sentence: no `Debug` output, and each one names
    /// what it is about.
    #[test]
    fn each_cause_has_its_own_readable_message() {
        let causes = [
            FreeRdpRequirement::LegacyRdpSecurity,
            FreeRdpRequirement::TlsWithoutNla,
            FreeRdpRequirement::LegacyTls,
            FreeRdpRequirement::RemoteApp,
            FreeRdpRequirement::RemoteAudio,
            FreeRdpRequirement::Microphone,
        ];
        let messages: Vec<String> = causes.iter().map(|cause| cause.message()).collect();
        for message in &messages {
            assert!(message.ends_with("Using FreeRDP instead."), "{message}");
            assert!(
                !message.contains("None") && !message.contains("Some("),
                "{message}"
            );
        }
        let mut distinct = messages;
        distinct.sort();
        distinct.dedup();
        assert_eq!(distinct.len(), causes.len());
    }

    /// What FreeRDP 3.x actually writes to stdout when a stored certificate no
    /// longer matches, taken from the report in issue #324. The drain thread
    /// trims each line, so these are already trimmed.
    fn changed_certificate_stdout() -> Vec<String> {
        [
            "!!!Certificate for 172.22.1.1:3389 (RDP-Server) has changed!!!",
            "New Certificate details:",
            "Common Name: WINDOWS-PROXMOX",
            "Subject:     CN = WINDOWS-PROXMOX",
            "Issuer:      CN = WINDOWS-PROXMOX",
            "Valid from:  Sep  1 01:00:33 2026 GMT",
            "Valid to:    Mar  1 01:00:33 2027 GMT",
            "Thumbprint:  aa:bb:cc:dd",
            "Old Certificate details:",
            "Subject:     CN = WINDOWS-PROXMOX",
            "Issuer:      CN = WINDOWS-PROXMOX",
            "Valid from:  Apr  6 01:00:33 2026 GMT",
            "Valid to:    Oct  6 01:00:33 2026 GMT",
            "Thumbprint:  11:22:33:44",
            "The above X.509 certificate does not match the certificate used for previous connections.",
            "This may indicate that the certificate has been tampered with.",
            "Please contact the administrator of the RDP server and clarify.",
        ]
        .iter()
        .map(|line| (*line).to_owned())
        .collect()
    }

    #[test]
    fn banner_is_detected_without_the_prompt_line() {
        // The regression this guards: `client_cli_accept_certificate` prints
        // "Do you trust the above certificate? (Y/T/N) " with no trailing
        // newline and then blocks reading stdin, so a line reader never yields
        // it while the client is stalled. Detection has to work from the banner
        // alone, which is what this input contains.
        let lines = changed_certificate_stdout();
        assert!(reports_changed_certificate(&lines.join(" ")));
        assert!(
            !lines
                .iter()
                .any(|line| line.contains("Do you trust the above certificate")),
            "the fixture must not contain the prompt: it is unreachable by a line reader"
        );
    }

    #[test]
    fn first_banner_line_alone_is_enough() {
        // The banner arrives before the explanatory paragraph, and behind a slow
        // link the watchdog can tick in between.
        let first = "!!!Certificate for 10.0.0.5:3389 (RDP-Server) has changed!!!";
        assert!(reports_changed_certificate(first));
    }

    #[test]
    fn ordinary_output_is_not_a_certificate_change() {
        assert!(!reports_changed_certificate(
            "[INFO][com.freerdp.gdi] - [gdi_init_ex]: Local framebuffer format PIXEL_FORMAT_BGRX32"
        ));
        assert!(!reports_changed_certificate(""));
        // A first-contact certificate that is merely unknown is a different
        // condition, and one `/cert:tofu` accepts by itself.
        assert!(!reports_changed_certificate(
            "The above X.509 certificate could not be verified, possibly because you do not have \
             the CA certificate in your certificate store, or the certificate has expired."
        ));
    }

    #[test]
    fn stdout_only_certificate_failure_classifies_as_mismatch() {
        // #324: the banner is on stdout while stderr carries nothing about it,
        // so classifying stderr alone fell through to the generic message.
        let joined = changed_certificate_stdout().join(" ");
        assert!(matches!(
            classify_client_output(&joined, "exit status: 1"),
            FreerdpFailure::CertificateMismatch(_)
        ));
    }

    #[test]
    fn authentication_failure_still_wins_over_certificate_text() {
        // Both streams are joined now, so ordering inside the pattern table
        // matters: a logon failure must not be reported as a certificate problem.
        let joined = format!(
            "{} ERRCONNECT_LOGON_FAILURE [0x00020014]",
            changed_certificate_stdout().join(" ")
        );
        assert!(matches!(
            classify_client_output(&joined, "exit status: 1"),
            FreerdpFailure::Error(_)
        ));
    }

    /// The embedded client's stderr tail is joined with newlines rather than
    /// spaces; the classifier reads it the same way (issue #351).
    #[test]
    fn an_embedded_stderr_tail_is_classified_like_external_output() {
        let tail = "[WARN][com.freerdp.client] - starting\n\
                    [ERROR][com.freerdp.core] - ERRCONNECT_CONNECT_TRANSPORT_FAILED [0x0002000D]";
        match classify_client_output(tail, "exit status: 131") {
            FreerdpFailure::Error(msg) => assert!(msg.contains("unreachable"), "{msg}"),
            FreerdpFailure::CertificateMismatch(msg) => {
                panic!("unexpected certificate classification: {msg}")
            }
        }
    }

    #[test]
    fn unrecognised_output_falls_back_to_the_status() {
        match classify_client_output("nothing familiar here", "exit status: 137") {
            FreerdpFailure::Error(msg) => assert!(msg.contains("exit status: 137")),
            FreerdpFailure::CertificateMismatch(msg) => {
                panic!("unexpected certificate classification: {msg}")
            }
        }
    }

    #[test]
    fn x11_display_failure_points_at_installing_freerdp() {
        // The macOS X11 `xfreerdp` with no XQuartz/DISPLAY: it prints
        // `xf_setup_x11: failed to open display` and exits 136. The user must
        // get the install advice, not the opaque exit code (0.27.0 macOS bug).
        let joined =
            "[ERROR][com.freerdp.client.x11] - [xf_setup_x11]: failed to open display: (null)";
        match classify_client_output(joined, "exit status: 136") {
            FreerdpFailure::Error(msg) => {
                assert!(msg.contains("Install FreeRDP"), "{msg}");
                assert!(!msg.contains("136"), "opaque exit code leaked: {msg}");
            }
            FreerdpFailure::CertificateMismatch(msg) => {
                panic!("unexpected certificate classification: {msg}")
            }
        }
    }

    #[test]
    fn hybrid_required_reports_nla_not_the_raw_exit_status() {
        // Verbatim external sdl-freerdp output on the #366 TLS-only fallback path
        // when the server genuinely requires NLA: the `/sec:tls` retry is refused
        // with ERRCONNECT_HYBRID_REQUIRED_BY_SERVER. The user must get an
        // actionable "requires NLA / check credentials" message, not the bare
        // `exit status: 161` the generic fallthrough produced.
        let joined = "[ERROR][com.freerdp.core.nego] - [nego_connect]: Protocol Security \
             Negotiation Failure: HYBRID_REQUIRED_BY_SERVER [0x00000005]\n\
             [ERROR][com.freerdp.core] - [nego_connect]: ERRCONNECT_HYBRID_REQUIRED_BY_SERVER \
             [0x0002001E]\n\
             The server requires Network Level Authentication, but it is not enabled.";
        match classify_client_output(joined, "exit status: 161") {
            FreerdpFailure::Error(msg) => {
                assert!(msg.contains("Network Level Authentication"), "{msg}");
                assert!(
                    !msg.contains("161"),
                    "raw exit status leaked to the user: {msg}"
                );
            }
            FreerdpFailure::CertificateMismatch(msg) => {
                panic!("unexpected certificate classification: {msg}")
            }
        }
    }

    #[test]
    fn capabilities_exchange_rejection_points_at_the_builtin_client() {
        // #409: the external client reaches the capabilities exchange against a
        // minimal rdpgfx/AVC-only server (KRDP) and the server tears the session
        // down. FreeRDP logs the state it was in plus STATE_RUN_FAILED. The user
        // must be told to use the built-in client, not shown a bare exit status.
        let joined = "[ERROR][com.freerdp.core.rdp] - \
             [rdp_recv_callback]: CONNECTION_STATE_CAPABILITIES_EXCHANGE_DEMAND_ACTIVE - \
             freerdp_peer::Capabilities() callback failed\n\
             [ERROR][com.freerdp.core.transport] - [transport_check_fds]: \
             transport->ReceiveCallback() - STATE_RUN_FAILED [-1]";
        match classify_client_output(joined, "exit status: 1") {
            FreerdpFailure::Error(msg) => {
                assert!(msg.contains("Embedded"), "{msg}");
                assert!(msg.contains("capabilities exchange"), "{msg}");
                assert!(!msg.contains("exit status"), "raw status leaked: {msg}");
            }
            FreerdpFailure::CertificateMismatch(msg) => {
                panic!("unexpected certificate classification: {msg}")
            }
        }
    }

    #[test]
    fn a_lone_state_run_failed_is_not_the_minimal_server_case() {
        // STATE_RUN_FAILED alone (a mid-session transport drop or a broker
        // redirection) must not be mis-read as the #409 capabilities rejection:
        // without the CAPABILITIES_EXCHANGE state it falls through to the status.
        match classify_client_output(
            "transport->ReceiveCallback() - STATE_RUN_FAILED [-1]",
            "exit status: 137",
        ) {
            FreerdpFailure::Error(msg) => assert!(msg.contains("exit status: 137"), "{msg}"),
            FreerdpFailure::CertificateMismatch(msg) => {
                panic!("unexpected certificate classification: {msg}")
            }
        }
    }

    #[test]
    fn thumbprints_are_read_new_then_old() {
        let (new_thumbprint, old_thumbprint) =
            certificate_thumbprints(&changed_certificate_stdout())
                .expect("both thumbprints are present in the fixture");
        assert_eq!(new_thumbprint, "aa:bb:cc:dd");
        assert_eq!(old_thumbprint, "11:22:33:44");
    }

    #[test]
    fn a_single_thumbprint_is_not_enough_to_quote() {
        // A first-contact report carries one thumbprint. Rather than show the
        // user an empty "previously trusted" field, the caller falls back to the
        // message that names no fingerprint at all.
        let lines = vec![
            "Thumbprint:  aa:bb:cc:dd".to_owned(),
            "The above X.509 certificate could not be verified".to_owned(),
        ];
        assert!(certificate_thumbprints(&lines).is_none());
        assert!(certificate_thumbprints(&[]).is_none());
    }

    #[test]
    fn an_empty_thumbprint_value_is_ignored() {
        // FreeRDP omits the value when it cannot compute a fingerprint; an empty
        // field would otherwise be quoted into the dialog as if it were one.
        let lines = vec![
            "Thumbprint:".to_owned(),
            "Thumbprint:  aa:bb:cc:dd".to_owned(),
            "Thumbprint:  11:22:33:44".to_owned(),
        ];
        let (new_thumbprint, old_thumbprint) =
            certificate_thumbprints(&lines).expect("two non-empty thumbprints remain");
        assert_eq!(new_thumbprint, "aa:bb:cc:dd");
        assert_eq!(old_thumbprint, "11:22:33:44");
    }

    /// A reconnect of a View Only session passes the stored configuration
    /// (`view_only: true`) back into `connect`. Resetting the toggle for the
    /// new attempt must not rewrite that configuration, or the session comes
    /// back accepting input — silently so on the automatic resolution
    /// reconnect.
    #[test]
    #[ignore = "initialises GTK: needs a display and its own process; run with xvfb-run -a scripts/run-ignored-gui-tests.sh"]
    fn a_new_attempt_keeps_the_view_only_mode_it_was_given() {
        use gtk4::prelude::*;

        if libadwaita::init().is_err() {
            return;
        }
        let widget = crate::embedded_rdp::EmbeddedRdpWidget::new();
        let observing = config_with(|c| c.view_only = true);
        // The previous attempt is connected and observing.
        *widget.config.borrow_mut() = Some(observing.clone());
        widget.view_only_button.set_active(true);

        widget.begin_attempt(&observing);

        assert!(
            !widget.view_only_button.is_active(),
            "every attempt starts with the toggle off"
        );
        assert!(!widget.view_only.get());
        assert!(
            widget.config.borrow().as_ref().is_some_and(|c| c.view_only),
            "the stored configuration keeps the mode the Connected handlers apply"
        );
    }
}
