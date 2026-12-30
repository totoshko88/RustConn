//! Session lifecycle management: logging, activity monitoring, and child-exit handling.
//!
//! Extracted from `window/mod.rs` — sets up session logging, activity
//! monitoring with notifications, and child-exited cleanup/reconnect logic.

use zeroize::Zeroizing;

use super::*;

/// Longest a trailing partial line is held before it is written anyway.
///
/// Output is written a line at a time, so a prompt — which carries no line
/// break, because the shell is waiting on the same line — would otherwise sit in
/// the buffer unrecorded. Half a second is short enough that a transcript
/// followed live shows the prompt, and long enough that a line arriving in
/// several chunks is not split across records (issue
/// [#247](https://github.com/totoshko88/RustConn/issues/247)).
const PARTIAL_LINE_GRACE: std::time::Duration = std::time::Duration::from_millis(500);

/// Longest run of bytes the transcript writer holds without a newline before it
/// flushes them as one partial record.
///
/// Without this cap a session that emits a megabyte-scale line with no `\n`
/// (broken UTF-8 dumps, a `cat` of a binary, a runaway `tmux` capture) grows
/// [`TranscriptWriter::pending`] without bound, and every 8 KB PTY chunk then
/// rescans the whole buffer for a newline and for a prompt word — the work is
/// quadratic in the line length and runs on the GTK main thread, which is the
/// livelock and the multi-gigabyte blow-up of issue
/// [#338](https://github.com/totoshko88/RustConn/issues/338). Flushing at a
/// bound keeps the per-chunk work bounded and the transcript still complete: an
/// over-long line lands in the log split across a few records instead of one.
///
/// 256 KiB is far above any real prompt or log line yet small enough that the
/// per-chunk rescan stays negligible.
const MAX_PENDING_LINE_BYTES: usize = 256 * 1024;

/// Bytes at the tail of a still-growing line the prompt check looks at.
///
/// A password prompt is short and sits at the very end of the pending bytes, so
/// scanning the whole buffer for it on every chunk is wasted work — and on a
/// huge un-terminated line it is one half of the issue #338 quadratic. A prompt
/// cannot be longer than this window, so the tail carries the same answer at a
/// fixed cost. Larger than any prompt, small enough to scan on every chunk.
const PROMPT_SCAN_TAIL_BYTES: usize = 4096;

/// Layers a per-connection activity-monitor override over the global defaults.
///
/// `connection` is `None` for a session with nothing saved behind it — the local
/// shell, and anything else opened without a connection record. That case takes
/// the global defaults, which is what "default" means: the only thing such a
/// session lacks is the per-connection override.
///
/// It used to abort resolution instead, and the caller treated that as "do not
/// monitor this session at all". The cost was larger than a missing setting: the
/// abort happened before `connect_command_finished` was wired, so a local shell
/// had no `vte.shell.postexec` subscription and Command mode could never fire on
/// it, no matter what the shell sent or what the picker was set to. Activity and
/// Silence were equally absent, and because the whole setup returned early there
/// was no `Activity monitoring started` line either — the one signal that would
/// have shown it.
///
/// The name is returned empty rather than invented here, because this function has
/// no session to ask; `setup_activity_monitoring` fills it from the tab.
fn effective_activity_config(
    defaults: &rustconn_core::activity_monitor::ActivityMonitorDefaults,
    connection: Option<&rustconn_core::models::Connection>,
) -> (
    rustconn_core::activity_monitor::MonitorMode,
    u32,
    u32,
    String,
) {
    let Some(conn) = connection else {
        return (
            defaults.mode,
            defaults.effective_quiet_period(),
            defaults.effective_silence_timeout(),
            String::new(),
        );
    };
    let name = conn.name.clone();
    if let Some(ref config) = conn.activity_monitor_config {
        (
            config.effective_mode(defaults),
            config.effective_quiet_period(defaults),
            config.effective_silence_timeout(defaults),
            name,
        )
    } else {
        (
            defaults.mode,
            defaults.effective_quiet_period(),
            defaults.effective_silence_timeout(),
            name,
        )
    }
}

/// Writes a session's transcript from the bytes its child actually produced.
///
/// This is fed by [`crate::terminal::pty_relay`] rather than read back from the
/// widget. Scraping the widget cannot be made correct: VTE rewraps its buffer
/// when the window is resized and renumbers the rows underneath the reader, so
/// a scraped transcript repeats some lines and skips others — the contract tests
/// in `terminal::vte_contract_tests` pin that behaviour down. Reading the PTY
/// instead means the log is a copy of the session, in order, with nothing
/// inferred (issue #247).
///
/// Bytes are buffered until a line is complete, because a log file is read by
/// lines and because redaction matches patterns against them. Everything held
/// here is zeroizing: this is the byte stream a password prompt travels on.
struct TranscriptWriter {
    logger: Rc<RefCell<rustconn_core::session::SessionLogger>>,
    /// Bytes of the line currently being written by the child.
    pending: Zeroizing<Vec<u8>>,
    /// When the pending line was last added to, for [`PARTIAL_LINE_GRACE`].
    pending_since: Option<std::time::Instant>,
}

impl TranscriptWriter {
    fn new(logger: Rc<RefCell<rustconn_core::session::SessionLogger>>) -> Self {
        Self {
            logger,
            pending: Zeroizing::new(Vec::new()),
            pending_since: None,
        }
    }

    /// Accepts a chunk of PTY output and writes every complete line in it.
    fn accept(&mut self, chunk: &[u8]) {
        // The newline search only needs to look at the bytes just added: every
        // earlier byte was already scanned by a previous `accept` and found to
        // carry no `\n` (a `\n` would have drained everything up to it). Scanning
        // only the chunk keeps this O(chunk), not O(whole growing buffer) — the
        // rescan that made a newline-free megabyte line quadratic (issue #338).
        let search_from = self.pending.len();
        self.pending.extend_from_slice(chunk);

        // `\n` is the only separator worth splitting on. A bare `\r` returns the
        // cursor to the start of the same line — progress bars and spinners use
        // it — and treating it as a line break would turn one download into
        // hundreds of log lines.
        let last_break = self.pending[search_from..]
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map(|offset| search_from + offset);
        if let Some(index) = last_break {
            let complete = Zeroizing::new(self.pending[..=index].to_vec());
            self.pending = Zeroizing::new(self.pending[index + 1..].to_vec());
            self.write(&complete);
        }

        // A line with no newline for a very long time — a binary dump, a
        // `cat` of a huge file, a runaway capture — must not accumulate without
        // bound: doing so grows `pending` until the per-chunk work and the
        // memory both explode on the GTK main thread (issue #338). Flush it as a
        // partial record so the transcript stays complete, split across a few
        // records rather than held as one unbounded line.
        if self.pending.len() >= MAX_PENDING_LINE_BYTES {
            let partial = std::mem::replace(&mut self.pending, Zeroizing::new(Vec::new()));
            self.pending_since = None;
            self.write(&partial);
            return;
        }

        // A password prompt (`Password: `) carries no newline, so it would
        // normally wait out `PARTIAL_LINE_GRACE` before reaching the logger —
        // but the user answers it at once, and the answer travels on the
        // separate `INPUT:` channel. If the prompt has not armed the logger by
        // then, the answer is not recognised as the secret and is logged in the
        // clear (issue #321). Flush a pending prompt through immediately so the
        // logger is armed before the keystrokes arrive.
        //
        // A prompt sits at the very end of the pending bytes and is short, so
        // only the tail is scanned: on a long line, scanning the whole buffer
        // here on every chunk was the other half of the #338 quadratic.
        if !self.pending.is_empty() {
            let tail_start = self.pending.len().saturating_sub(PROMPT_SCAN_TAIL_BYTES);
            let plain = Zeroizing::new(rustconn_core::session::strip_ansi_escapes(
                &String::from_utf8_lossy(&self.pending[tail_start..]),
            ));
            if rustconn_core::session::contains_sensitive_prompt(&plain) {
                let prompt = std::mem::replace(&mut self.pending, Zeroizing::new(Vec::new()));
                self.pending_since = None;
                self.write(&prompt);
                return;
            }
        }
        self.pending_since = (!self.pending.is_empty()).then(std::time::Instant::now);
    }

    /// Writes a partial line that has stopped growing, such as a prompt.
    fn flush_stale_partial(&mut self) {
        let Some(since) = self.pending_since else {
            return;
        };
        if since.elapsed() < PARTIAL_LINE_GRACE || self.pending.is_empty() {
            return;
        }
        let partial = std::mem::replace(&mut self.pending, Zeroizing::new(Vec::new()));
        self.pending_since = None;
        self.write(&partial);
    }

    /// Writes whatever is left, for a session whose process has exited.
    fn finish(&mut self) {
        if self.pending.is_empty() {
            return;
        }
        let partial = std::mem::replace(&mut self.pending, Zeroizing::new(Vec::new()));
        self.pending_since = None;
        self.write(&partial);
    }

    fn write(&self, data: &[u8]) {
        // A VTE signal can fire while another handler holds the logger; losing a
        // chunk is better than panicking a session, and the next one follows in
        // milliseconds.
        let Ok(mut logger) = self.logger.try_borrow_mut() else {
            return;
        };
        // `write` strips escape sequences, redacts credentials, and prefixes each
        // line with a timestamp only when the connection asks for one. Deciding
        // that here as well is what made "Add Timestamps: off" stamp every
        // record anyway: the branch meant to be the plain one wrapped the output
        // in `[timestamp] OUTPUT:`.
        if let Err(e) = logger.write(data).and_then(|()| logger.flush()) {
            tracing::warn!(%e, "Session transcript write failed");
        }
    }
}

/// The connection-derived values a session log needs besides its configuration.
struct LogContextParts {
    /// Connection name, expanded as `${connection_name}`
    connection_name: String,
    /// Protocol id, expanded as `${protocol}`
    protocol: String,
    /// Log directory `RustConn` manages itself (pruning is confined to it)
    managed_dir: std::path::PathBuf,
}

impl MainWindow {
    /// Resolves the effective session-logging configuration for a connection.
    ///
    /// Returns the configuration together with the protocol name needed for
    /// `${protocol}` expansion and the directory `RustConn` manages itself (the
    /// only place age-based pruning is allowed to run). `None` means logging is
    /// off for this session.
    fn resolve_log_config(
        state: &SharedAppState,
        connection_id: Uuid,
    ) -> Option<(rustconn_core::session::LogConfig, LogContextParts)> {
        let state_ref = state.try_borrow().ok()?;
        let settings = state_ref.settings();
        let managed_dir = Self::managed_log_dir_from(&state_ref);
        let conn = state_ref.get_connection(connection_id)?;
        let config = rustconn_core::session::LogConfig::resolve(
            &settings.logging,
            &managed_dir,
            conn.log_config.as_ref(),
        )?;
        let parts = LogContextParts {
            connection_name: conn.name.clone(),
            protocol: conn.protocol_config.protocol_type().as_str().to_string(),
            managed_dir,
        };
        Some((config, parts))
    }

    /// The log directory `RustConn` manages itself.
    ///
    /// This is where the global logging switch writes and the only directory
    /// age-based pruning is allowed to touch. A relative setting is resolved
    /// against the configuration directory.
    pub(super) fn managed_log_dir(state: &SharedAppState) -> Option<std::path::PathBuf> {
        let state_ref = state.try_borrow().ok()?;
        Some(Self::managed_log_dir_from(&state_ref))
    }

    fn managed_log_dir_from(state_ref: &crate::state::AppState) -> std::path::PathBuf {
        let configured = &state_ref.settings().logging.log_directory;
        if configured.is_absolute() {
            configured.clone()
        } else {
            state_ref.config_manager().config_dir().join(configured)
        }
    }

    /// The directory a connection's session logs are written to.
    ///
    /// A per-connection path template can put them anywhere, so this expands the
    /// template the same way a session start would and returns its parent. Falls
    /// back to the managed directory when the connection logs nowhere of its own.
    pub(super) fn session_log_dir(
        state: &SharedAppState,
        connection_id: Uuid,
    ) -> Option<std::path::PathBuf> {
        let Some((config, parts)) = Self::resolve_log_config(state, connection_id) else {
            return Self::managed_log_dir(state);
        };
        let context =
            rustconn_core::session::LogContext::new(&parts.connection_name, &parts.protocol);
        rustconn_core::session::SessionLogger::expand_path_template(
            &config.path_template,
            &context,
            None,
        )
        .ok()
        .and_then(|path| path.parent().map(std::path::Path::to_path_buf))
        .or(Some(parts.managed_dir))
    }

    /// Sets up session logging for a terminal session
    ///
    /// The per-connection configuration (connection editor → Logs) takes
    /// precedence over the global switch (Settings → Terminal → Logging); when
    /// both are off nothing is written and this returns immediately.
    ///
    /// Directory creation and file opening are performed asynchronously
    /// to avoid blocking the GTK main thread on slow storage.
    pub fn setup_session_logging(
        state: &SharedAppState,
        notebook: &SharedNotebook,
        session_id: Uuid,
        connection_id: Uuid,
        connection_name: &str,
    ) {
        let Some((config, parts)) = Self::resolve_log_config(state, connection_id) else {
            return;
        };

        let retention_days = config.retention_days;
        let max_files = config.max_files;
        let connection_name_for_pruning = connection_name.to_string();
        let path_template = config.path_template.clone();
        let managed_dir = parts.managed_dir;

        let context = rustconn_core::session::LogContext::new(connection_name, parts.protocol);
        let connection_name_for_header = connection_name.to_string();
        let connection_name_for_callback = connection_name.to_string();
        let notebook_clone = notebook.clone();

        // Template expansion, directory creation and the first write all touch
        // the filesystem, so they happen off the GTK main thread.
        crate::utils::spawn_blocking_with_callback(
            move || {
                // Age-based pruning is destructive, so it is confined to the
                // directory RustConn owns. A user-supplied absolute template
                // may point anywhere — those files are never touched.
                rustconn_core::session::prune_logs(&managed_dir, retention_days);

                let mut logger = rustconn_core::session::SessionLogger::new(config, &context, None)
                    .map_err(|e| e.to_string())?;
                // After the new file exists, so it counts toward the cap. Same
                // confinement as above: only the managed directory.
                if let Some(max_files) = max_files {
                    rustconn_core::session::prune_excess_logs(
                        &managed_dir,
                        &connection_name_for_pruning,
                        max_files,
                    );
                }
                let header = format!(
                    "=== Session Log ===\nConnection: {}\nConnection ID: {}\nSession ID: {}\nStarted: {}\n",
                    connection_name_for_header,
                    connection_id,
                    session_id,
                    chrono::Local::now().format("%Y-%m-%d %H:%M:%S")
                );
                logger.write_record(&header).map_err(|e| e.to_string())?;
                logger.flush().map_err(|e| e.to_string())?;
                Ok(logger)
            },
            move |result: Result<rustconn_core::session::SessionLogger, String>| match result {
                Ok(logger) => {
                    let log_path = logger.log_path().to_path_buf();
                    tracing::info!(
                        connection_name = %connection_name_for_callback,
                        log_path = %log_path.display(),
                        "Session logging enabled"
                    );

                    // Store log file path in session info
                    notebook_clone.set_log_file(session_id, log_path);

                    Self::setup_logging_handlers(&notebook_clone, session_id, logger);
                }
                Err(e) => {
                    tracing::error!(%e, template = %path_template, "Session logging setup failed");
                    // A silent failure is what made issue #247 so hard to
                    // diagnose: the log simply never appeared anywhere.
                    if let Some(root) = notebook_clone.widget().root()
                        && let Some(window) = root.downcast_ref::<gtk4::Window>()
                    {
                        crate::toast::show_toast_on_window(
                            window,
                            &crate::i18n::i18n_f("Session log could not be created: {}", &[&e]),
                            crate::toast::ToastType::Error,
                        );
                    }
                }
            },
        );
    }

    /// Resolves the effective activity-monitor settings for a session.
    ///
    /// Returns `(mode, quiet_period_secs, silence_timeout_secs, connection_name)`
    /// from the per-connection override layered over the global defaults. The name
    /// is empty for a session with no connection behind it; the caller supplies the
    /// tab's own name in that case.
    ///
    /// Returns `None` only if the application state is currently borrowed. A
    /// missing connection is not a failure — see [`effective_activity_config`].
    fn resolve_activity_config(
        state: &SharedAppState,
        connection_id: Uuid,
    ) -> Option<(
        rustconn_core::activity_monitor::MonitorMode,
        u32,
        u32,
        String,
    )> {
        let state_ref = state.try_borrow().ok()?;
        Some(effective_activity_config(
            &state_ref.settings().activity_monitor,
            state_ref.get_connection(connection_id),
        ))
    }

    /// Re-registers activity monitoring for a session after an in-place reconnect.
    ///
    /// In-place reconnect reuses the existing VTE terminal widget, so the
    /// `contents_changed` / `child_exited` handlers wired in
    /// [`Self::setup_activity_monitoring`] persist. Only the coordinator's
    /// session entry needs recreating — it was removed when the previous child
    /// process exited. Re-wiring the handlers here would double them.
    pub(crate) fn reactivate_activity_monitoring(
        state: &SharedAppState,
        activity: &types::SharedActivityCoordinator,
        connection_id: Uuid,
        session_id: Uuid,
    ) {
        let Some((mode, quiet, silence, _name)) =
            Self::resolve_activity_config(state, connection_id)
        else {
            return;
        };
        activity.start(session_id, mode, quiet, silence);
        tracing::debug!(
            %session_id,
            %connection_id,
            ?mode,
            "Activity monitoring re-armed after in-place reconnect"
        );
    }

    /// Sets up activity monitoring for a terminal session.
    ///
    /// Called once per session from the notebook's `on_session_created` hook,
    /// so it covers every terminal protocol (SSH, Telnet, serial, Kubernetes,
    /// Mosh, Zero Trust) and both synchronous and async connection paths.
    ///
    /// Resolves per-connection or global defaults, registers the session with
    /// the coordinator (even when the mode is Off, so the per-tab menu can
    /// enable it later), connects VTE `contents_changed` to `on_output()`, and
    /// delivers notifications (tab indicator, toast, desktop notification).
    /// Also wires `connect_child_exited` for cleanup.
    pub(crate) fn setup_activity_monitoring(
        state: &SharedAppState,
        notebook: &SharedNotebook,
        activity: &types::SharedActivityCoordinator,
        session_id: Uuid,
        connection_id: Uuid,
    ) {
        // Resolve effective config from per-connection override + global defaults
        let Some((mode, quiet, silence, conn_name)) =
            Self::resolve_activity_config(state, connection_id)
        else {
            return;
        };

        // A session with no connection record has no name to borrow, so take the
        // tab's own — that is the string the user sees, and notifications name the
        // session rather than the connection anyway.
        let conn_name = if conn_name.is_empty() {
            notebook
                .get_session_info(session_id)
                .map_or_else(String::new, |info| info.name)
        } else {
            conn_name
        };

        // Always register the session with the coordinator, even when the mode
        // is Off. This lets the per-tab "Monitor" menu cycle the mode on a live
        // session (Off → Activity → Silence → Command → Off) without
        // reconnecting (issue #180).
        // `start` only arms the silence timer for Silence mode, and `on_output`
        // is a no-op for Off, so Off mode carries no meaningful runtime cost.
        activity.start(session_id, mode, quiet, silence);

        // Set up silence callback for timer-based silence notifications.
        // The callback is global to the coordinator, so it resolves the session
        // name dynamically rather than capturing a single connection's name
        // (otherwise every session would report the most recently wired name).
        let notebook_for_silence = notebook.clone();
        let sessions_for_silence = notebook.sessions_map();
        activity.set_silence_callback(move |sid, ntype| {
            let name = notebook_for_silence
                .get_session_info(sid)
                .map_or_else(String::new, |info| info.name);
            Self::deliver_activity_notification(
                &notebook_for_silence,
                &sessions_for_silence,
                sid,
                ntype,
                &name,
            );
        });

        // 4.2: Connect contents_changed to on_output() for activity detection
        let activity_for_output = Rc::clone(activity);
        let notebook_for_output = notebook.clone();
        let sessions_for_output = notebook.sessions_map();
        let conn_name_for_output = conn_name.clone();
        notebook.connect_contents_changed(session_id, move || {
            if let Some(ntype) = activity_for_output.on_output(session_id) {
                Self::deliver_activity_notification(
                    &notebook_for_output,
                    &sessions_for_output,
                    session_id,
                    ntype,
                    &conn_name_for_output,
                );
            }
        });

        // Shell integration: the remote shell tells us a command returned, and with
        // what status, via VTE's `vte.shell.postexec` termprop (OSC 666). Wired
        // unconditionally like `contents_changed` above so the per-tab Monitor menu
        // can cycle into Command mode on a live session without reconnecting (the
        // same reason `activity.start` runs even for Off — issue #180); the mode
        // check lives in `on_command_finished`.
        //
        // Two ways this stays quiet, both expected: a build without the `vte-0-78`
        // feature connects nothing, and a remote host with no shell integration
        // never sets the termprop.
        let command_wired = notebook.get_terminal(session_id).is_some_and(|terminal| {
            let activity_for_command = Rc::clone(activity);
            let notebook_for_command = notebook.clone();
            let sessions_for_command = notebook.sessions_map();
            let conn_name_for_command = conn_name.clone();
            crate::terminal::termprops::connect_command_finished(&terminal, move |exit_code| {
                if let Some(ntype) = activity_for_command.on_command_finished(session_id, exit_code)
                {
                    Self::deliver_activity_notification(
                        &notebook_for_command,
                        &sessions_for_command,
                        session_id,
                        ntype,
                        &conn_name_for_command,
                    );
                }
            })
        });

        // 4.7: On child exit, stop the coordinator to clean up timers
        let activity_for_exit = Rc::clone(activity);
        notebook.connect_child_exited(
            session_id,
            ChildExitHook::ActivityMonitor,
            move |_exit_status| {
                activity_for_exit.stop(session_id);
            },
        );

        tracing::debug!(
            %session_id,
            %connection_id,
            ?mode,
            quiet_period = quiet,
            silence_timeout = silence,
            shell_integration = command_wired,
            "Activity monitoring started"
        );
    }

    /// Delivers an activity/silence notification through all channels:
    /// tab indicator icon, toast, and desktop notification (when unfocused).
    fn deliver_activity_notification(
        notebook: &SharedNotebook,
        sessions: &Rc<RefCell<std::collections::HashMap<Uuid, adw::TabPage>>>,
        session_id: Uuid,
        ntype: crate::activity_coordinator::NotificationType,
        session_name: &str,
    ) {
        use crate::activity_coordinator::NotificationType;
        use crate::i18n::i18n_f;

        let (icon_name, toast_msg) = match ntype {
            NotificationType::Activity => (
                "dialog-information-symbolic",
                i18n_f("Activity detected: {}", &[session_name]),
            ),
            NotificationType::Silence => (
                "dialog-warning-symbolic",
                i18n_f("Silence detected: {}", &[session_name]),
            ),
            // The exit code is the point of this one: "finished" and "failed with
            // status 1" are different news, and the shell told us which.
            //
            // `object-select-symbolic` rather than `emblem-ok-symbolic`: the latter
            // is gone from adwaita-icon-theme 50, and since the app forces the
            // Adwaita theme for consistency there is no fallback behind it — the
            // tab indicator rendered as a missing-image placeholder. Check a new
            // icon name against the installed theme before using it; a name GTK
            // cannot resolve fails silently at the point of drawing.
            NotificationType::CommandFinished { exit_code: Some(0) } => (
                "object-select-symbolic",
                i18n_f("Command finished: {}", &[session_name]),
            ),
            NotificationType::CommandFinished {
                exit_code: Some(code),
            } => (
                "dialog-error-symbolic",
                i18n_f(
                    "Command failed with status {}: {}",
                    &[&code.to_string(), session_name],
                ),
            ),
            NotificationType::CommandFinished { exit_code: None } => (
                "object-select-symbolic",
                i18n_f("Command finished: {}", &[session_name]),
            ),
        };

        // 4.3: Set tab indicator icon
        notebook.set_tab_notification(session_id, &icon_name, "");
        if let Some(page) = sessions.borrow().get(&session_id) {
            // And `needs-attention`, which is what actually survives.
            //
            // `indicator-icon` above is one slot shared with the split-pane
            // colour, the offline mark and the View Only eye, and the first two
            // outrank a notification (`refresh_tab_indicator`), so its icon may
            // not show at all and the user never learns anything happened.
            // `needs-attention` is a separate property nothing else touches,
            // and libadwaita surfaces it in all three places this UI has: a
            // line under the tab in AdwTabBar (or a highlighted edge when the
            // tab is scrolled out of view), a dot on the AdwTabOverview
            // thumbnail, and a dot on the AdwTabButton.
            //
            // Cleared by `TerminalNotebook::acknowledge_tab` when the tab is
            // selected, not here: libadwaita does not clear it on selection,
            // and the point is that it outlives the moment.
            page.set_needs_attention(true);
        }

        // 4.4: Show toast via existing ToastOverlay — on the window the session
        // actually lives in, which is its own one while it is detached
        // (issue #236).
        let host_window: Option<gtk4::Window> =
            super::detach_actions::detached_host_window(session_id)
                .map(gtk4::prelude::Cast::upcast)
                .or_else(|| notebook.widget().root().and_downcast::<gtk4::Window>());
        if let Some(ref window) = host_window {
            let toast_type = match ntype {
                NotificationType::Activity => crate::toast::ToastType::Info,
                NotificationType::Silence => crate::toast::ToastType::Warning,
                // A remote command that failed is news about the far end, not an
                // application error, so it stays a toast at Warning rather than
                // escalating to Error — which `dialogs-guide.md` reserves for a
                // failure that risks the user's data or an unfinished action.
                NotificationType::CommandFinished {
                    exit_code: Some(code),
                } if code != 0 => crate::toast::ToastType::Warning,
                NotificationType::CommandFinished { .. } => crate::toast::ToastType::Info,
            };
            crate::toast::show_toast_on_window(window, &toast_msg, toast_type);

            // 4.5: Send desktop notification when window is unfocused
            // Not while locked: the text names the connection.
            if !window.is_active()
                && !crate::app_lock::is_locked()
                && let Some(app) = window.application()
            {
                let notification = gio::Notification::new(&toast_msg);
                notification.set_icon(&gio::ThemedIcon::new(icon_name));
                app.send_notification(Some(&format!("activity-{session_id}")), &notification);
            }
        }
    }

    /// Sets up the child exited handler for session cleanup
    pub fn setup_child_exited_handler(
        state: &SharedAppState,
        notebook: &SharedNotebook,
        sidebar: &SharedSidebar,
        session_id: Uuid,
        connection_id: Uuid,
    ) {
        let state_clone = state.clone();
        let sidebar_clone = sidebar.clone();
        let notebook_clone = notebook.clone();
        let connection_id_str = connection_id.to_string();

        // Capture post-disconnect task and connection info before entering the closure
        let post_disconnect_conn = state
            .try_borrow()
            .ok()
            .and_then(|s| s.get_connection(connection_id).cloned());
        let post_disconnect_task = post_disconnect_conn
            .as_ref()
            .and_then(|c| c.post_disconnect_task.clone());

        let post_disconnect_variables = state
            .try_borrow()
            .ok()
            .zip(post_disconnect_conn.as_ref())
            .map(|(s, conn)| super::protocols::connection_globals(&s, conn))
            .unwrap_or_default();
        let post_disconnect_folder_id = post_disconnect_conn.as_ref().and_then(|c| c.group_id);

        let post_disconnect_folder_tracker = state
            .try_borrow()
            .ok()
            .map(|s| Arc::clone(s.folder_tracker()))
            .unwrap_or_default();

        // A Custom Command (Generic Zero Trust) is a one-shot launcher, not a
        // session: RustDesk, WinBox or `xdg-open` return as soon as their own
        // window is up. Leaving a dead terminal with a reconnect banner behind
        // is pure noise (#151), so such a tab always closes on a clean exit —
        // a failure still keeps the tab so its output stays readable.
        let is_custom_command = post_disconnect_conn.as_ref().is_some_and(|c| {
            matches!(
                &c.protocol_config,
                rustconn_core::ProtocolConfig::ZeroTrust(zt)
                    if matches!(zt.provider, rustconn_core::models::ZeroTrustProvider::Generic)
            )
        });

        // Capture close-on-clean-exit setting before entering the closure
        let close_on_clean_exit = is_custom_command
            || state
                .try_borrow()
                .is_ok_and(|s| s.settings().terminal.close_on_clean_exit);

        notebook.connect_child_exited(session_id, ChildExitHook::Disconnect, move |exit_status| {
            // The child can linger on a reconnect overlay, but its expect rules
            // must not: cancel polling and scrub resolved responses immediately.
            notebook_clone.clear_automation_session(session_id);

            // Execute post-disconnect task if configured.
            //
            // Not on the way out. The task runs on a detached worker thread and
            // reports back through a 16 ms `glib::timeout_add_local`, so during
            // shutdown both ends are already gone: the process exits from under
            // the thread mid-command, and the main loop that would deliver the
            // result is stopped, so neither the success nor the failure arm can
            // ever log. Starting an arbitrary user command that cannot finish and
            // cannot be reported is worse than not starting it — a cleanup script
            // interrupted halfway is a state nobody asked for. Said out loud,
            // because a task that silently did not run is the same puzzle from the
            // other side.
            if crate::app::is_shutting_down()
                && let Some(ref task) = post_disconnect_task
            {
                tracing::info!(
                    %connection_id,
                    command = %task.command,
                    "Skipping post-disconnect task: the application is shutting down and the \
                     task could neither complete nor report"
                );
            } else if let Some(ref task) = post_disconnect_task {
                tracing::info!(
                    %connection_id,
                    command = %task.command,
                    "Executing post-disconnect task"
                );

                let mut var_manager = VariableManager::new();
                for var in &post_disconnect_variables {
                    var_manager.set_global(var.clone());
                }
                // Add connection-scoped synthetic variables (host, port, username, name)
                if let Some(ref conn) = post_disconnect_conn {
                    var_manager.set_connection(
                        connection_id,
                        rustconn_core::Variable::new("host", &conn.host),
                    );
                    var_manager.set_connection(
                        connection_id,
                        rustconn_core::Variable::new("port", conn.port.to_string()),
                    );
                    if let Some(ref user) = conn.username {
                        var_manager.set_connection(
                            connection_id,
                            rustconn_core::Variable::new("username", user),
                        );
                    }
                    var_manager.set_connection(
                        connection_id,
                        rustconn_core::Variable::new("name", &conn.name),
                    );
                }

                let executor =
                    TaskExecutor::with_tracker(Arc::new(var_manager), Arc::clone(&post_disconnect_folder_tracker));

                // Run it off the main thread. A post-disconnect task is an
                // arbitrary user command — a script, an ssh, a curl against a
                // host that may itself be unreachable — and blocking here
                // freezes the entire application, every other terminal, RDP and
                // VNC tab included, for as long as it takes: up to the ceiling
                // below. Nothing further down depends on the outcome; the arms
                // only log. Same shape the wake-on-LAN host check already uses.
                let task_for_run = task.clone();
                let command_for_log = task.command.clone();
                crate::utils::spawn_blocking_with_callback(
                    move || {
                        crate::async_utils::with_runtime(|rt| {
                            rt.block_on(async {
                                // ponytail: 60s ceiling bounds the worker thread;
                                // the task's own timeout (if configured) fires first.
                                let ceiling = std::time::Duration::from_mins(1);
                                tokio::time::timeout(
                                    ceiling,
                                    executor.execute_post_disconnect(
                                        &task_for_run,
                                        VariableScope::Connection(connection_id),
                                        post_disconnect_folder_id,
                                    ),
                                )
                                .await
                                .unwrap_or(Err(
                                    rustconn_core::automation::TaskError::Timeout(60_000),
                                ))
                            })
                        })
                    },
                    move |result| match result {
                        Ok(Ok(_)) => {
                            tracing::info!(
                                %connection_id,
                                "Post-disconnect task completed successfully"
                            );
                        }
                        Ok(Err(e)) => {
                            tracing::warn!(
                                %connection_id,
                                command = %command_for_log,
                                error = %e,
                                "Post-disconnect task failed"
                            );
                        }
                        Err(runtime_err) => {
                            tracing::warn!(
                                %connection_id,
                                error = %runtime_err,
                                "Failed to create async runtime for post-disconnect task"
                            );
                        }
                    },
                );
            }

            // Get history entry ID before session info is removed
            let history_entry_id = notebook_clone
                .get_session_info(session_id)
                .and_then(|info| info.history_entry_id);

            // No `AppState::terminate_session` here. Terminal sessions live in
            // the notebook; nothing in the GUI registers them in the core
            // `SessionManager`, so that call could only ever answer "Session not
            // found" — logged as a warning whenever a connection failed while its
            // tab stayed open. The session log is owned by the handlers in
            // `setup_logging_handlers`, which flush it on the same signal.

            // Check if session still exists in notebook
            // If it doesn't, the tab was closed by user
            if notebook_clone.get_session_info(session_id).is_none() {
                // Record connection end in history (user closed tab)
                if let Some(entry_id) = history_entry_id
                    && let Ok(mut state_mut) = state_clone.try_borrow_mut() {
                        state_mut.record_connection_end(entry_id);
                    }
                // Decrement session count - status changes only if no other sessions active
                sidebar_clone.decrement_session_count(&connection_id_str, session_id, false);
                return;
            }

            // If the app is shutting down, suppress failure handling — the exit
            // is expected, because `shutdown_sessions_for_exit` signalled this
            // child on the way out. Until the flag moved to the top of that
            // function this was unreachable on the quit path: it was set in
            // `connect_shutdown`, which runs from the `app.quit()` that follows
            // the teardown, so every guard asking the question got `false`.
            if crate::app::is_shutting_down() {
                sidebar_clone.decrement_session_count(&connection_id_str, session_id, false);
                return;
            }

            // Parse waitpid status to determine if exit was a failure or intentional kill
            // WIFSIGNALED: (status & 0x7f) != 0
            // WTERMSIG: status & 0x7f
            // WIFEXITED: (status & 0x7f) == 0
            // WEXITSTATUS: (status >> 8) & 0xff

            let term_sig = exit_status & 0x7f;
            let exit_code = (exit_status >> 8) & 0xff;

            // A failure is anything but exit 0 or a standard termination
            // signal (see `child_exit_is_failure`).
            let is_failure = child_exit_is_failure(exit_status);

            // Record connection end/failure in history
            if let Some(entry_id) = history_entry_id
                && let Ok(mut state_mut) = state_clone.try_borrow_mut() {
                    if is_failure {
                        let error_msg =
                            format!("Exit status: {exit_status} (Signal: {term_sig}, Code: {exit_code})");
                        state_mut.record_connection_failed(entry_id, &error_msg);
                    } else {
                        state_mut.record_connection_end(entry_id);
                    }
                }

            if is_failure {
                tracing::error!(%session_id, exit_status, term_sig, exit_code, "Session exited with failure");
            }

            // Stop recording if active before marking as disconnected
            notebook_clone.stop_recording(session_id);

            // If the session exited cleanly and close-on-clean-exit is enabled,
            // close the tab automatically instead of showing the reconnect overlay.
            if !is_failure && close_on_clean_exit {
                tracing::info!(
                    %session_id,
                    %connection_id,
                    "Session exited cleanly, auto-closing tab (close_on_clean_exit=true)"
                );
                // Defer close_tab to the next idle iteration of the main loop.
                // Closing the VTE widget synchronously from within its own
                // `child-exited` signal can race with a pending GTK snapshot,
                // causing a use-after-free SIGSEGV in libvte/pango (#171).
                let nb = notebook_clone.clone();
                let sb = sidebar_clone.clone();
                let cid = connection_id_str.clone();
                glib::idle_add_local_once(move || {
                    // Guard: if user already closed the tab before idle fires,
                    // the session no longer exists — skip to avoid double
                    // decrement_session_count.
                    if nb.get_session_info(session_id).is_none() {
                        return;
                    }
                    nb.close_tab(session_id);
                    sb.decrement_session_count(&cid, session_id, false);
                });
                return;
            }

            // Defer all remaining widget/VTE work (disconnect indicator,
            // terminal.reset(), reconnect banner, auto-reconnect setup) to
            // the next main-loop idle. `child-exited` is emitted from inside
            // VTE — resetting VTE state or mutating the widget tree during
            // the emission can race with the pending GTK snapshot of the
            // current frame and crash in libvte/pango (#171).
            let notebook_clone = notebook_clone.clone();
            let state_clone = state_clone.clone();
            let sidebar_clone = sidebar_clone.clone();
            let connection_id_str = connection_id_str.clone();
            glib::idle_add_local_once(move || {
            // Guard: the tab may have been closed before this idle ran.
            if notebook_clone.get_session_info(session_id).is_none() {
                sidebar_clone.decrement_session_count(&connection_id_str, session_id, is_failure);
                return;
            }

            // A Zero Trust CLI whose credentials expired says so in its last
            // output lines. Read them before `mark_tab_disconnected` resets the
            // VTE state.
            let cloud_login = if is_failure {
                Self::expired_cloud_login(&state_clone, &notebook_clone, session_id, connection_id)
            } else {
                None
            };
            let is_expired_credentials = cloud_login.is_some();

            // Skip auto-reconnect for SSH authentication failures: the host is
            // reachable but the credentials are wrong, so polling would
            // reconnect at once and loop. OpenSSH exits 255 both for a refused
            // key and for a lost connection (a `ServerAliveInterval` timeout,
            // a reset, a broken pipe, #217), so the verdict also reads ssh's
            // last message and the session's lifetime. Like the cloud login,
            // it reads the screen before `mark_tab_disconnected` resets it.
            let is_ssh_auth_failure = notebook_clone
                .get_session_info(session_id)
                .filter(|info| exit_code == 255 && info.protocol == "ssh")
                .is_some_and(|info| {
                    let lifetime_secs = chrono::Utc::now()
                        .signed_duration_since(info.started_at())
                        .num_seconds();
                    // The screen can hold whatever the session printed, so the
                    // copy is scrubbed when it goes out of scope.
                    let screen = Zeroizing::new(
                        notebook_clone.get_terminal_text(session_id).unwrap_or_default(),
                    );
                    let auth_failure = rustconn_core::protocol::ssh_exit_is_auth_failure(
                        exit_code,
                        &info.protocol,
                        lifetime_secs,
                        &screen,
                    );
                    tracing::debug!(
                        %session_id,
                        exit_code,
                        lifetime_secs,
                        auth_failure,
                        "ssh exit verdict"
                    );
                    auth_failure
                });

            // A WinRM sign-in the service refused: same treatment as a refused
            // ssh login, read before `mark_tab_disconnected` resets the screen.
            let is_winrm_auth_failure = notebook_clone
                .get_session_info(session_id)
                .filter(|info| info.protocol == "winrm")
                .is_some_and(|info| {
                    let lifetime_secs = chrono::Utc::now()
                        .signed_duration_since(info.started_at())
                        .num_seconds();
                    let screen = Zeroizing::new(
                        notebook_clone.get_terminal_text(session_id).unwrap_or_default(),
                    );
                    rustconn_core::protocol::winrm_exit_is_auth_failure(
                        exit_code,
                        &info.protocol,
                        lifetime_secs,
                        &screen,
                    )
                });
            if is_winrm_auth_failure {
                tracing::warn!(
                    %session_id,
                    %connection_id,
                    "Skipping auto-reconnect: the WinRM service refused the sign-in"
                );
            }
            let is_ssh_auth_failure = is_ssh_auth_failure || is_winrm_auth_failure;

            // A telnet server that hung up (an idle timeout) is not a network
            // loss: the host answers the probe, so reconnecting only opens a
            // session the server closes again, once a minute. Read before
            // `mark_tab_disconnected` resets the screen.
            let is_server_closed = notebook_clone
                .get_session_info(session_id)
                .is_some_and(|info| {
                    let screen = Zeroizing::new(
                        notebook_clone.get_terminal_text(session_id).unwrap_or_default(),
                    );
                    rustconn_core::protocol::telnet_exit_is_server_close(&info.protocol, &screen)
                });
            if is_server_closed {
                tracing::info!(
                    %session_id,
                    %connection_id,
                    "Skipping auto-reconnect: the server closed the telnet session"
                );
                if let Some(window) = notebook_clone.widget().root().and_downcast::<gtk4::Window>() {
                    crate::toast::show_toast_on_window(
                        &window,
                        &crate::i18n::i18n("The server closed the connection."),
                        crate::toast::ToastType::Info,
                    );
                }
            }
            // Mark tab as disconnected and show reconnect overlay
            notebook_clone.mark_tab_disconnected(session_id);
            notebook_clone.show_reconnect_overlay(session_id);
            if let Some(login) = cloud_login {
                notebook_clone.offer_cloud_login(session_id, login);
            }

            // A refused password must not be served again from the session
            // cache for the next five minutes: the retry reads the vault again
            // (issue #351). A keepalive timeout or a reset no longer counts as
            // a refusal, so it keeps the cached credential.
            // ponytail: only the target's entry. A refused jump-host password
            // stays cached until it expires, because the exit status does not
            // say which hop failed; parse ssh's stderr if that ever matters.
            if is_ssh_auth_failure {
                crate::state::forget_cached_credentials(&state_clone, connection_id);
            }

            // Skip auto-reconnect for rapid crashes (session lived < 5 seconds).
            // This prevents infinite reconnect loops when the terminal process
            // crashes immediately (e.g., SIGSEGV in VTE on macOS).
            let is_rapid_crash = notebook_clone
                .get_session_info(session_id)
                .is_some_and(|info| {
                    let elapsed = chrono::Utc::now()
                        .signed_duration_since(info.connected_at)
                        .num_seconds();
                    elapsed < 5
                });

            if is_rapid_crash {
                tracing::warn!(
                    %session_id,
                    %connection_id,
                    "Skipping auto-reconnect: session crashed within 5 seconds of start"
                );
            }
            // The rapid-crash check reads the tab's start, so it never fires
            // for a reconnect. A host that answers the port probe but closes
            // every session (a server that accepts and hangs up) was therefore
            // reconnected at once, forever, the sidebar flipping between
            // connected and failed. Stop after `max_attempts` consecutive
            // reconnects that each ended quickly.
            let short_lived_streak = notebook_clone
                .get_session_info(session_id)
                .map_or(0, |info| {
                    let lifetime_secs = chrono::Utc::now()
                        .signed_duration_since(info.started_at())
                        .num_seconds();
                    notebook_clone.record_short_lived_reconnect(
                        session_id,
                        info.reconnected_at.is_some(),
                        lifetime_secs,
                    )
                });
            let max_attempts = state_clone
                .try_borrow()
                .ok()
                .and_then(|s| s.get_connection(connection_id).map(|c| c.retry_config.clone().unwrap_or_default().max_attempts))
                .unwrap_or_default();
            let is_reconnect_loop = short_lived_streak >= max_attempts.max(1);
            if is_reconnect_loop {
                tracing::warn!(
                    %session_id,
                    %connection_id,
                    short_lived_streak,
                    "Skipping auto-reconnect: the session keeps closing right after each reconnect"
                );
            }
            let verdict = rustconn_core::connection::SessionEnd {
                failure: is_failure,
                auth_failure: is_ssh_auth_failure,
                rapid_crash: is_rapid_crash,
                reconnect_loop: is_reconnect_loop,
                expired_credentials: is_expired_credentials,
                server_closed: is_server_closed,
            }
            .verdict();

            // Record the verdict for the unattended sweeps (network change,
            // resume from sleep) before acting on it. They can only see that a
            // reconnect banner is up, and a banner is also shown for a shell the
            // user closed with `exit` and for a process that died seconds after
            // starting — where reconnecting is exactly what must not happen.
            // Without this, `exit` re-enters the host by itself on the next
            // Wi-Fi roam.
            //
            // The `is_ssh_auth_failure` term deliberately does *not* apply here,
            // so `reconnect_sessions_after_outage` (network_monitor.rs) and the
            // resume sweep, which read only this flag, need no verdict of their
            // own. The verdict is a heuristic over ssh's last message: a sweep
            // fires once, on a discrete external event, and one re-prompt is a
            // far smaller price than never recovering a dropped SSH session
            // (#217). The poll below needs it because it retries every few
            // seconds and would spin forever on bad credentials.
            //
            // Expired cloud credentials are excluded from both: the host is
            // reachable, so every reconnect would fail the same way until the
            // user signs in again.
            notebook_clone.set_auto_reconnect_eligible(session_id, verdict.sweep);

            if verdict.poll
                && let Ok(state_ref) = state_clone.try_borrow()
                && let Some(conn) = state_ref.get_connection(connection_id)
            {
                // Use per-connection retry config or default
                let retry_config = conn.retry_config.clone()
                    .unwrap_or_default();

                // If retry is explicitly disabled, skip auto-reconnect
                if !retry_config.enabled {
                    drop(state_ref);
                    sidebar_clone.decrement_session_count(&connection_id_str, session_id, is_failure);
                    return;
                }

                let host = conn.host.clone();
                let port = conn.port;
                // VNC is not probed: the poll waits one backoff delay and the
                // reconnect itself is the check (the reconnect-loop guard above
                // bounds it).
                let probe = conn.probe_mode();
                drop(state_ref);

                // The poll probes host:port over TCP. A connection with no
                // address of its own (Kubernetes, a Zero Trust command, a
                // serial port) has nothing to probe: the probe could only fail
                // every time and the poll would end without a reconnect. The
                // reconnect overlay stays for a manual reconnect.
                if host.trim().is_empty() || port == 0 {
                    tracing::debug!(
                        %connection_id,
                        "Skipping auto-reconnect poll: the connection has no host and port to probe"
                    );
                    sidebar_clone.decrement_session_count(&connection_id_str, session_id, is_failure);
                    return;
                }

                let cancel = std::sync::Arc::new(
                    std::sync::atomic::AtomicBool::new(false),
                );
                // Register cancel token so closing the tab cancels polling
                notebook_clone.register_poll_cancel(session_id, cancel.clone());

                tracing::info!(
                    %connection_id,
                    %host,
                    %port,
                    max_attempts = retry_config.max_attempts,
                    initial_delay_ms = retry_config.initial_delay_ms,
                    "Starting auto-reconnect with exponential backoff"
                );

                // Update the reconnect banner to show auto-reconnect status
                notebook_clone.update_reconnect_banner_status(session_id, true);

                // Channel for attempt progress updates (background → main thread)
                let (attempt_tx, attempt_rx) = std::sync::mpsc::channel::<u32>();
                let notebook_attempt = notebook_clone.clone();
                let max_attempts_for_ui = retry_config.max_attempts;
                gtk4::glib::timeout_add_local(std::time::Duration::from_millis(100), move || {
                    match attempt_rx.try_recv() {
                        Ok(attempt) => {
                            notebook_attempt.update_reconnect_banner_attempt(
                                session_id,
                                attempt,
                                max_attempts_for_ui,
                            );
                            gtk4::glib::ControlFlow::Continue
                        }
                        Err(std::sync::mpsc::TryRecvError::Empty) => {
                            gtk4::glib::ControlFlow::Continue
                        }
                        Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                            gtk4::glib::ControlFlow::Break
                        }
                    }
                });

                // Clone notebook's on_reconnect callback for use in the polling result
                let on_reconnect = notebook_clone.reconnect_callback();
                let notebook_cleanup = notebook_clone.clone();

                crate::utils::spawn_blocking_with_callback(
                    move || {
                        let rt = tokio::runtime::Runtime::new()
                            .map_err(rustconn_core::host_check::HostCheckError::Io)?;
                        rt.block_on(
                            rustconn_core::host_check::poll_until_online_with_backoff(
                                &host,
                                port,
                                probe,
                                &retry_config,
                                &cancel,
                                |attempt, is_online| {
                                    tracing::debug!(
                                        attempt,
                                        is_online,
                                        "Auto-reconnect probe"
                                    );
                                    let _ = attempt_tx.send(attempt);
                                },
                            ),
                        )
                    },
                    move |result| {
                        // Clean up the cancel token
                        notebook_cleanup.cancel_poll(session_id);
                        if matches!(result, Ok(true)) {
                            // Guard: if the user closed the tab while polling
                            // was active, the session no longer exists — skip
                            // reconnect to avoid creating an orphan tab. A
                            // detached session has no tab but is very much
                            // alive, so it counts as existing (issue #236).
                            let session_exists = notebook_cleanup
                                .sessions_map()
                                .borrow()
                                .contains_key(&session_id)
                                || notebook_cleanup.is_detached(session_id);
                            if !session_exists {
                                tracing::debug!(
                                    %session_id,
                                    "Tab closed during polling, skipping reconnect"
                                );
                                return;
                            }
                            tracing::info!(
                                %connection_id,
                                "Host is back online, triggering reconnect"
                            );
                            if let Some(ref cb) = *on_reconnect.borrow() {
                                cb(session_id, connection_id);
                            }
                        }
                    },
                );
            }

            // Decrement session count - status changes only if no other sessions active
            sidebar_clone.decrement_session_count(&connection_id_str, session_id, is_failure);
            });
        });
    }

    /// Returns the login command when a Zero Trust session ended on expired credentials.
    ///
    /// Reads the session's visible terminal text, so it must run before
    /// `mark_tab_disconnected` resets the VTE state. `None` for any other
    /// protocol, for a session that ran longer than
    /// [`rustconn_core::protocol::STARTUP_FAILURE_WINDOW_SECS`] (its screen is
    /// the remote host's output, not the CLI's), for an unrecognised failure,
    /// and while the state is borrowed.
    fn expired_cloud_login(
        state: &SharedAppState,
        notebook: &SharedNotebook,
        session_id: Uuid,
        connection_id: Uuid,
    ) -> Option<rustconn_core::protocol::CloudLogin> {
        let info = notebook.get_session_info(session_id)?;
        if !info.protocol.starts_with("zerotrust") {
            return None;
        }
        let age_secs = chrono::Utc::now()
            .signed_duration_since(info.started_at())
            .num_seconds();
        if age_secs > rustconn_core::protocol::STARTUP_FAILURE_WINDOW_SECS {
            return None;
        }
        // The screen can hold whatever the session printed, so the copy is
        // scrubbed when it goes out of scope.
        let output = Zeroizing::new(notebook.get_terminal_text(session_id)?);
        let state_ref = state.try_borrow().ok()?;
        let conn = state_ref.get_connection(connection_id)?;
        let rustconn_core::ProtocolConfig::ZeroTrust(zt_config) = &conn.protocol_config else {
            return None;
        };
        rustconn_core::protocol::expired_credentials_login(zt_config, &output)
    }

    /// Runs a cloud CLI login in the session's terminal, then reconnects.
    ///
    /// The login runs in the same terminal rather than in the background
    /// because these commands are interactive: `aws login` may ask for a
    /// region, and every one of them prints a URL or device code to use when
    /// no browser opens. Running through [`TerminalNotebook::spawn_command`]
    /// also gives it the same `PATH` and sandbox config directories
    /// (`CLOUDSDK_CONFIG`, `AZURE_CONFIG_DIR`, …) as the session, so the
    /// renewed token lands where the reconnect will look for it.
    ///
    /// The session's disconnect handler is replaced for the login's lifetime:
    /// the login exiting is not a session ending, and must not record history
    /// or run the post-disconnect task a second time. A successful login
    /// triggers the reconnect, which wires the real handler again; a failed one
    /// brings the banner back with the login button.
    pub(crate) fn start_cloud_login(
        notebook: &SharedNotebook,
        session_id: Uuid,
        connection_id: Uuid,
        login: rustconn_core::protocol::CloudLogin,
    ) {
        use crate::i18n::i18n;
        use rustconn_core::protocol::format_command_message;

        tracing::info!(
            %session_id,
            %connection_id,
            provider = login.provider_name(),
            command = %login.command_line(),
            "Starting cloud login for expired credentials"
        );

        notebook.remove_reconnect_banner(session_id);

        let notebook_weak = Rc::downgrade(notebook);
        let login_for_retry = login.clone();
        notebook.connect_child_exited(session_id, ChildExitHook::Disconnect, move |exit_status| {
            let Some(nb) = notebook_weak.upgrade() else {
                return;
            };
            // A waitpid status of 0 is exactly "exited normally with code 0":
            // any signal sets the low bits, any exit code the next byte.
            let succeeded = exit_status == 0;
            let login = login_for_retry.clone();
            // Deferred for the same reason as the disconnect path: mutating the
            // widget tree or resetting VTE inside `child-exited` can race the
            // pending GTK snapshot (#171).
            glib::idle_add_local_once(move || {
                if crate::app::is_shutting_down() || nb.get_session_info(session_id).is_none() {
                    return;
                }
                if succeeded {
                    tracing::info!(%session_id, %connection_id, "Cloud login finished, reconnecting");
                    let on_reconnect = nb.reconnect_callback();
                    if let Some(ref callback) = *on_reconnect.borrow() {
                        callback(session_id, connection_id);
                    }
                } else {
                    tracing::warn!(
                        %session_id,
                        exit_status,
                        provider = login.provider_name(),
                        "Cloud login did not succeed"
                    );
                    nb.mark_tab_disconnected(session_id);
                    nb.show_reconnect_overlay(session_id);
                    nb.offer_cloud_login(session_id, login);
                }
            });
        });

        notebook.display_output(
            session_id,
            &format!(
                "\r\n🔐 {}\r\n{}\r\n\r\n",
                i18n(
                    "Sign in again in the browser. The session reconnects when the login finishes."
                ),
                format_command_message(&login.command_line())
            ),
        );

        let argv = login.spawn_argv();
        let argv: Vec<&str> = argv.iter().map(String::as_str).collect();
        // A failed spawn leaves the spawn-failure banner, which names what
        // could not start; `/bin/sh` failing is a PTY problem, not an expired
        // sign-in, so the login button is deliberately not put back over it.
        if notebook.spawn_command(session_id, &argv, None, None, None)
            && let Some(terminal) = notebook.get_terminal(session_id)
        {
            // The login may prompt (a region, a device code confirmation).
            terminal.grab_focus();
        }
    }

    /// Sets up logging handlers for a terminal session based on settings
    ///
    /// Supports three logging modes:
    /// - Activity: logs change counts (default, lightweight)
    /// - Input: logs user commands sent to terminal
    /// - Output: logs full terminal transcript
    ///
    /// Everything goes through [`rustconn_core::session::SessionLogger`], so the
    /// configured timestamp format, size rotation, retention and credential
    /// redaction all apply — whether the configuration came from the connection
    /// editor or from the global settings.
    fn setup_logging_handlers(
        notebook: &SharedNotebook,
        session_id: Uuid,
        logger: rustconn_core::session::SessionLogger,
    ) {
        let (log_activity, log_input, log_output) = {
            let config = logger.config();
            (config.log_activity, config.log_input, config.log_output)
        };
        let logger = Rc::new(RefCell::new(logger));

        // Set up activity logging (change counts)
        if log_activity {
            let logger_clone = logger.clone();
            let change_counter: Rc<RefCell<u32>> = Rc::new(RefCell::new(0));
            let last_log_time: Rc<RefCell<std::time::Instant>> =
                Rc::new(RefCell::new(std::time::Instant::now()));
            let flush_counter: Rc<RefCell<u32>> = Rc::new(RefCell::new(0));

            notebook.connect_contents_changed(session_id, move || {
                let mut counter = change_counter.borrow_mut();
                *counter += 1;

                let mut flush_count = flush_counter.borrow_mut();
                *flush_count += 1;

                let now = std::time::Instant::now();
                let elapsed = now.duration_since(*last_log_time.borrow());

                if *counter >= 100 || elapsed.as_secs() >= 5 {
                    let flush = *flush_count >= 10 || elapsed.as_secs() >= 30;
                    log_event(
                        &logger_clone,
                        &format!("Terminal activity ({} changes)", *counter),
                        flush,
                    );
                    if flush {
                        *flush_count = 0;
                    }

                    *counter = 0;
                    *last_log_time.borrow_mut() = now;
                }
            });
        }

        // Set up input logging (user commands)
        if log_input {
            let logger_clone = logger.clone();
            let input_buffer: Rc<RefCell<String>> = Rc::new(RefCell::new(String::new()));
            let last_flush: Rc<RefCell<std::time::Instant>> =
                Rc::new(RefCell::new(std::time::Instant::now()));

            notebook.connect_commit(session_id, move |text| {
                let mut buffer = input_buffer.borrow_mut();

                // Handle special characters
                for ch in text.chars() {
                    match ch {
                        '\r' | '\n' => {
                            // End of command - log it
                            if !buffer.is_empty() {
                                log_event(&logger_clone, &format!("INPUT: {}", *buffer), true);
                                buffer.clear();
                            }
                        }
                        '\x7f' | '\x08' => {
                            // Backspace - remove last char
                            buffer.pop();
                        }
                        '\x03' => {
                            // Ctrl+C
                            log_event(&logger_clone, "INPUT: ^C", true);
                            buffer.clear();
                        }
                        '\x04' => {
                            // Ctrl+D
                            log_event(&logger_clone, "INPUT: ^D", true);
                        }
                        _ if ch.is_control() => {
                            // Skip other control characters
                        }
                        _ => {
                            buffer.push(ch);
                        }
                    }
                }

                // Periodic flush for long-running commands
                let now = std::time::Instant::now();
                if now.duration_since(*last_flush.borrow()).as_secs() >= 30 && !buffer.is_empty() {
                    log_event(
                        &logger_clone,
                        &format!("INPUT (partial): {}", *buffer),
                        true,
                    );
                    *last_flush.borrow_mut() = now;
                }
            });
        }

        // Set up output logging (full transcript, issue #247).
        //
        // The transcript is a copy of the session's PTY output, delivered by the
        // relay as the child produces it. There is no sampling and no diffing:
        // the previous implementations read the text back out of the widget,
        // which cannot be made correct because VTE rewraps and renumbers its
        // buffer on a resize.
        if log_output {
            let writer = Rc::new(RefCell::new(TranscriptWriter::new(logger.clone())));

            let writer_for_output = Rc::clone(&writer);
            notebook.add_output_observer(session_id, move |chunk: &[u8]| {
                // A reentrant call cannot happen — observers run one at a time on
                // the main thread — but dropping a chunk is still better than
                // panicking a live session.
                if let Ok(mut writer) = writer_for_output.try_borrow_mut() {
                    writer.accept(chunk);
                }
            });

            // On exit the shell's last line (a `logout`, an authentication
            // failure) is still partial, and no further output will complete it.
            // This handler holds the second strong reference, and it is released
            // when the terminal is destroyed — after the close path has removed
            // the observer, so a session ending normally still gets its final
            // line.
            let writer_on_exit = Rc::clone(&writer);
            notebook.connect_child_exited(
                session_id,
                ChildExitHook::Transcript,
                move |_exit_status| {
                    if let Ok(mut writer) = writer_on_exit.try_borrow_mut() {
                        writer.finish();
                    }
                },
            );

            // A prompt carries no line break, so a trailing partial line needs a
            // deadline of its own rather than waiting for output that will only
            // arrive once the user has typed something. The timer holds a weak
            // reference, which is also how it ends: once the tab is gone and both
            // strong references with it, the upgrade fails and the source stops.
            // It deliberately survives an in-place reconnect, because the same
            // writer keeps serving the reconnected session.
            let writer_for_timer = Rc::downgrade(&writer);
            glib::timeout_add_local(PARTIAL_LINE_GRACE, move || {
                let Some(writer) = writer_for_timer.upgrade() else {
                    return glib::ControlFlow::Break;
                };
                if let Ok(mut writer) = writer.try_borrow_mut() {
                    writer.flush_stale_partial();
                }
                glib::ControlFlow::Continue
            });
        }

        // Flush when the session's process exits, so the log is readable while
        // the tab lingers on the reconnect overlay. Deliberately not `close()`:
        // an in-place reconnect reuses this terminal and keeps these handlers,
        // so closing the writer here would silently end logging for the rest of
        // the tab's life. The "Session ended" marker is written by the logger's
        // `Drop` when the tab is finally closed.
        notebook.connect_child_exited(session_id, ChildExitHook::SessionLog, move |_exit_status| {
            if let Ok(mut logger) = logger.try_borrow_mut()
                && let Err(e) = logger.flush()
            {
                tracing::warn!(%e, "Session log flush on exit failed");
            }
        });
    }
}

/// Whether a terminal child's waitpid status is a failure rather than an
/// ordinary end.
///
/// Exit code 0 is a clean end, and so is a standard termination signal (HUP,
/// INT, KILL, TERM), delivered directly or reported by a shell as `128 + N`:
/// those are the user or the system ending the session on purpose. Anything
/// else is a failure. Shared by the connection disconnect path and the Local
/// Shell, so `close_on_clean_exit` means the same for both.
pub(crate) const fn child_exit_is_failure(exit_status: i32) -> bool {
    // WIFSIGNALED: (status & 0x7f) != 0, WTERMSIG: status & 0x7f,
    // WEXITSTATUS: (status >> 8) & 0xff
    let term_sig = exit_status & 0x7f;
    if term_sig != 0 {
        !matches!(term_sig, 1 | 2 | 9 | 15)
    } else {
        let exit_code = (exit_status >> 8) & 0xff;
        exit_code != 0 && !matches!(exit_code, 129 | 130 | 137 | 143)
    }
}

#[cfg(test)]
mod child_exit_tests {
    use super::child_exit_is_failure;

    #[test]
    fn exit_zero_and_standard_signals_are_clean() {
        assert!(!child_exit_is_failure(0));
        for signal in [1, 2, 9, 15] {
            assert!(!child_exit_is_failure(signal), "signal {signal}");
        }
        for code in [129, 130, 137, 143] {
            assert!(!child_exit_is_failure(code << 8), "exit code {code}");
        }
    }

    #[test]
    fn other_exits_are_failures() {
        assert!(child_exit_is_failure(1 << 8));
        assert!(child_exit_is_failure(255 << 8));
        // SIGSEGV
        assert!(child_exit_is_failure(11));
    }
}

/// Writes one timestamped event record through the session logger.
///
/// A VTE signal can fire while another handler still holds the logger, so a
/// failed borrow drops the record instead of panicking — losing one activity
/// line is preferable to killing the session.
fn log_event(
    logger: &Rc<RefCell<rustconn_core::session::SessionLogger>>,
    event: &str,
    flush: bool,
) {
    let Ok(mut logger) = logger.try_borrow_mut() else {
        return;
    };
    // "Add Timestamps" governs every line in the file, not just the transcript:
    // a log the user asked to keep unstamped should not have stamps on its
    // `INPUT:` and activity records either.
    let record = if logger.config().log_timestamps {
        format!("[{}] {event}", logger.current_timestamp())
    } else {
        event.to_owned()
    };
    if let Err(e) = logger.write_record(&record) {
        tracing::warn!(%e, "Session log write failed");
        return;
    }
    if flush && let Err(e) = logger.flush() {
        tracing::warn!(%e, "Session log flush failed");
    }
}

#[cfg(test)]
mod transcript_writer_tests {
    use rustconn_core::session::{LogConfig, LogContext, SessionLogger};

    use super::{MAX_PENDING_LINE_BYTES, PARTIAL_LINE_GRACE, TranscriptWriter};

    /// Builds a writer over a real log file and returns both.
    ///
    /// `LogConfig::new` leaves timestamps off, which is the default and
    /// therefore the shape most session logs take.
    fn writer() -> (TranscriptWriter, tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::TempDir::new().expect("temp dir");
        let config = LogConfig::new(
            dir.path()
                .join("session.log")
                .to_string_lossy()
                .into_owned(),
        );
        let logger = SessionLogger::new(config, &LogContext::new("host", "ssh"), None)
            .expect("logger opens");
        let path = logger.log_path().to_owned();
        let logger = std::rc::Rc::new(std::cell::RefCell::new(logger));
        (TranscriptWriter::new(logger), dir, path)
    }

    fn read(path: &std::path::Path) -> String {
        std::fs::read_to_string(path).expect("read log back")
    }

    #[test]
    fn complete_lines_are_written_and_the_partial_is_held() {
        let (mut writer, _dir, path) = writer();
        writer.accept(b"first line\nsecond line\npart");

        let written = read(&path);
        assert!(written.contains("first line"), "{written}");
        assert!(written.contains("second line"), "{written}");
        assert!(
            !written.contains("part"),
            "an unfinished line must wait for its newline: {written}"
        );
    }

    #[test]
    fn a_line_split_across_chunks_is_written_once_and_whole() {
        // The relay hands over whatever a read returned, so a line arriving in
        // three pieces is the normal case, not an edge case.
        let (mut writer, _dir, path) = writer();
        writer.accept(b"total ");
        writer.accept(b"used ");
        writer.accept(b"free\n");

        let written = read(&path);
        assert_eq!(
            written.matches("total used free").count(),
            1,
            "the line must appear exactly once, reassembled: {written}"
        );
    }

    #[test]
    fn carriage_returns_do_not_split_a_line() {
        // A progress bar redraws itself with `\r`. Treating that as a line break
        // would turn one download into hundreds of log lines.
        let (mut writer, _dir, path) = writer();
        writer.accept(b"10%\r 50%\r100%\n");

        let written = read(&path);
        assert!(written.contains("100%"), "{written}");
        assert_eq!(
            written.lines().filter(|l| l.contains('%')).count(),
            1,
            "one line, not one per redraw: {written}"
        );
    }

    #[test]
    fn timestamps_are_absent_unless_the_connection_asks_for_them() {
        // "Add Timestamps" governs the whole file. The transcript used to wrap
        // output in `[timestamp] OUTPUT:` on exactly the path that is supposed to
        // have no timestamps, so a log with the switch off was stamped anyway.
        let (mut writer, _dir, path) = writer();
        writer.accept(b"plain output\n");

        let written = read(&path);
        assert!(written.contains("plain output"), "{written}");
        assert!(
            !written.contains("] OUTPUT:"),
            "no record marker when timestamps are off: {written}"
        );
        assert!(
            written
                .lines()
                .filter(|line| line.contains("plain output"))
                .all(|line| !line.trim_start().starts_with('[')),
            "the output line must carry no timestamp: {written}"
        );
    }

    #[test]
    fn timestamps_are_written_when_the_connection_asks_for_them() {
        let dir = tempfile::TempDir::new().expect("temp dir");
        let config = LogConfig::new(
            dir.path()
                .join("stamped.log")
                .to_string_lossy()
                .into_owned(),
        )
        .with_log_timestamps(true);
        let logger = SessionLogger::new(config, &LogContext::new("host", "ssh"), None)
            .expect("logger opens");
        let path = logger.log_path().to_owned();
        let mut writer = TranscriptWriter::new(std::rc::Rc::new(std::cell::RefCell::new(logger)));

        writer.accept(b"stamped output\n");

        let written = read(&path);
        assert!(
            written
                .lines()
                .any(|line| line.contains("stamped output") && line.trim_start().starts_with('[')),
            "with the switch on, the line must be prefixed: {written}"
        );
    }

    #[test]
    fn a_stale_partial_line_is_written_so_a_prompt_is_recorded() {
        // A shell prompt carries no newline: the shell is waiting on the same
        // line. Diagnosing a connection needs to see where it stopped (issue
        // #247), so a partial that stops growing is written anyway.
        let (mut writer, _dir, path) = writer();
        writer.accept(b"[ec2-user@ip-10-0-0-1 ~]$ ");
        assert!(
            !read(&path).contains("ec2-user"),
            "held at first, in case more of the line follows"
        );

        std::thread::sleep(PARTIAL_LINE_GRACE + std::time::Duration::from_millis(100));
        writer.flush_stale_partial();

        assert!(
            read(&path).contains("[ec2-user@ip-10-0-0-1 ~]$"),
            "a prompt must reach the log without waiting for the next command"
        );
    }

    #[test]
    fn a_growing_partial_line_is_not_flushed_early() {
        let (mut writer, _dir, path) = writer();
        writer.accept(b"still ");
        std::thread::sleep(PARTIAL_LINE_GRACE + std::time::Duration::from_millis(100));
        // More output resets the clock, so the line is still being written.
        writer.accept(b"arriving");
        writer.flush_stale_partial();

        assert!(
            !read(&path).contains("still arriving"),
            "a line that is still growing must not be cut in half"
        );
    }

    #[test]
    fn finish_writes_the_last_line_of_a_session() {
        // `logout` and an authentication failure both land on an unterminated
        // line that no later output will complete.
        let (mut writer, _dir, path) = writer();
        writer.accept(b"Permission denied (publickey).");
        writer.finish();

        assert!(
            read(&path).contains("Permission denied (publickey)."),
            "the last thing a session says must be recorded"
        );
    }

    #[test]
    fn finish_on_an_empty_buffer_writes_nothing() {
        let (mut writer, _dir, path) = writer();
        writer.accept(b"line\n");
        let before = read(&path);
        writer.finish();
        assert_eq!(before, read(&path), "no empty record may be appended");
    }

    #[test]
    fn escape_sequences_are_stripped_but_the_text_survives() {
        // Raw PTY output is full of colour codes; the log is read by people.
        let (mut writer, _dir, path) = writer();
        writer.accept(b"\x1b[32mconnected\x1b[0m to host\r\n");

        let written = read(&path);
        assert!(!written.contains('\x1b'), "escapes must be gone: {written}");
        assert!(written.contains("connected"), "{written}");
        assert!(written.contains("to host"), "{written}");
    }

    #[test]
    fn a_credential_in_the_stream_is_redacted() {
        // The transcript now carries what the child wrote, byte for byte, so
        // redaction is the only thing between an echoed secret and the log file.
        // It still runs on this path: the writer goes through the same
        // `write_record` the scraped transcript used.
        let (mut writer, _dir, path) = writer();
        writer.accept(b"password: hunter2\n");

        let written = read(&path);
        assert!(
            !written.contains("hunter2"),
            "the secret must not reach the log: {written}"
        );
        assert!(
            written.contains("[REDACTED]"),
            "the line must be marked, not silently dropped: {written}"
        );
    }

    // Regression for issue #338: a session that emits a very long line with no
    // newline used to grow `pending` without bound and rescan the whole buffer
    // on every 8 KB chunk, spinning the GTK main thread at 100% CPU and
    // exhausting memory. The writer must instead flush the run at a byte bound.
    #[test]
    fn a_newline_free_flood_is_flushed_at_the_byte_bound() {
        let (mut writer, _dir, path) = writer();

        // Feed well past the cap in relay-sized 8 KB chunks, never a newline —
        // the shape of a binary dump or a runaway capture. This must complete
        // quickly and write something, rather than buffering it all.
        let chunk = vec![b'x'; 8192];
        let chunks = (MAX_PENDING_LINE_BYTES / chunk.len()) + 4;
        for _ in 0..chunks {
            writer.accept(&chunk);
        }

        // Whatever is still pending is under the cap: the flush happened.
        assert!(
            writer.pending.len() < MAX_PENDING_LINE_BYTES,
            "an un-terminated line must not accumulate past the cap: {} bytes held",
            writer.pending.len()
        );
        assert!(
            !read(&path).is_empty(),
            "the flood must reach the log as partial records, not sit unbounded in memory"
        );
    }

    #[test]
    fn a_bounded_flush_loses_no_bytes() {
        let (mut writer, _dir, path) = writer();

        // Two caps' worth of 'x' with no newline, then a newline to drain the
        // tail. Every byte must survive, split across records but complete.
        let total = MAX_PENDING_LINE_BYTES * 2 + 1234;
        let chunk = vec![b'x'; 8192];
        let mut sent = 0usize;
        while sent < total {
            let take = chunk.len().min(total - sent);
            writer.accept(&chunk[..take]);
            sent += take;
        }
        writer.accept(b"\n");

        let written = read(&path);
        let count = written.bytes().filter(|b| *b == b'x').count();
        assert_eq!(count, total, "every byte of the long line must be logged");
    }

    #[test]
    fn a_prompt_at_the_tail_of_a_long_line_still_arms_redaction() {
        // The prompt check scans only the tail now. A prompt that ends a long
        // line must still be recognised and flushed at once, so the logger is
        // armed before the answer arrives on the INPUT channel (issue #321) —
        // the tail window is where the prompt lives.
        let (mut writer, _dir, _path) = writer();

        // A long newline-free preamble, then a prompt right at the end, under
        // the cap so no forced byte-bound flush intervenes.
        let filler = vec![b'.'; MAX_PENDING_LINE_BYTES / 2];
        writer.accept(&filler);
        writer.accept(b"password: ");

        // Recognising the prompt drains `pending` immediately (it is written and
        // the buffer cleared). If the tail scan had missed it, the preamble plus
        // prompt would still be held, waiting out PARTIAL_LINE_GRACE.
        assert!(
            writer.pending.is_empty(),
            "a prompt ending a long line must be flushed at once so the logger arms: {} bytes still held",
            writer.pending.len()
        );
    }
}

#[cfg(test)]
mod activity_config_tests {
    use rustconn_core::activity_monitor::{
        ActivityMonitorConfig, ActivityMonitorDefaults, MonitorMode,
    };
    use rustconn_core::models::Connection;

    use super::effective_activity_config;

    /// Global defaults with an explicit mode, so a test can tell "the default
    /// applied" apart from "Off happened to be right".
    fn defaults(mode: MonitorMode) -> ActivityMonitorDefaults {
        ActivityMonitorDefaults {
            mode,
            quiet_period_secs: 10,
            silence_timeout_secs: 30,
        }
    }

    /// The regression. A session with no connection record — the local shell —
    /// aborted resolution, and the caller read that as "do not monitor this
    /// session", returning before `connect_command_finished` was wired. So Command
    /// mode could never fire on a local shell whatever the shell emitted, Activity
    /// and Silence were equally absent, and no `Activity monitoring started` line
    /// was logged to show it.
    #[test]
    fn a_session_without_a_connection_takes_the_global_defaults() {
        let (mode, quiet, silence, name) =
            effective_activity_config(&defaults(MonitorMode::Command), None);

        assert_eq!(
            mode,
            MonitorMode::Command,
            "a session with no connection has no override, so the global default is \
             the whole answer"
        );
        assert_eq!(quiet, 10);
        assert_eq!(silence, 30);
        assert!(
            name.is_empty(),
            "there is no connection to name here; the caller substitutes the tab's own"
        );
    }

    /// SHALL CONTINUE TO: a saved connection with no override reads the globals and
    /// reports its own name.
    #[test]
    fn a_connection_without_an_override_still_takes_the_globals() {
        let conn = Connection::new_ssh("prod-db".to_string(), "10.0.0.1".to_string(), 22);

        let (mode, quiet, silence, name) =
            effective_activity_config(&defaults(MonitorMode::Silence), Some(&conn));

        assert_eq!(mode, MonitorMode::Silence);
        assert_eq!(quiet, 10);
        assert_eq!(silence, 30);
        assert_eq!(name, "prod-db", "notifications name the connection");
    }

    /// SHALL CONTINUE TO: a per-connection override beats the global default in
    /// every field it sets.
    #[test]
    fn a_per_connection_override_wins_over_the_globals() {
        let mut conn = Connection::new_ssh("build-host".to_string(), "10.0.0.2".to_string(), 22);
        conn.activity_monitor_config = Some(ActivityMonitorConfig {
            mode: Some(MonitorMode::Activity),
            quiet_period_secs: Some(42),
            silence_timeout_secs: Some(99),
        });

        let (mode, quiet, silence, name) =
            effective_activity_config(&defaults(MonitorMode::Off), Some(&conn));

        assert_eq!(mode, MonitorMode::Activity);
        assert_eq!(quiet, 42);
        assert_eq!(silence, 99);
        assert_eq!(name, "build-host");
    }

    /// The connection-less branch has to go through the `effective_*` accessors
    /// rather than reading the fields, or an out-of-range stored value would reach
    /// a timer. Clamping is the observable difference between the two.
    #[test]
    fn a_connectionless_session_gets_its_periods_clamped() {
        let out_of_range = ActivityMonitorDefaults {
            mode: MonitorMode::Silence,
            quiet_period_secs: 0,
            silence_timeout_secs: 100_000,
        };

        let (_, quiet, silence, _) = effective_activity_config(&out_of_range, None);

        assert_eq!(quiet, 1, "0 is below the 1-second floor");
        assert_eq!(silence, 600, "100000 is above the 600-second ceiling");
    }
}
