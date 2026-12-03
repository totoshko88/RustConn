//! Local shell tab creation

use rustconn_core::shell_escape::{ShellQuoteError, try_escape_path};

use super::*;
use crate::i18n::i18n;

impl MainWindow {
    /// Opens a local shell terminal with split view integration
    ///
    /// Returns the id of the new session, so the caller that has to reapply
    /// snapshot state to the tab — the session restore path — can do so without
    /// a parallel parameter every other caller would have to answer for.
    pub(super) fn open_local_shell_with_split(
        notebook: &SharedNotebook,
        split_view: &SharedSplitView,
        state: Option<&SharedAppState>,
        label: Option<&str>,
        group: Option<&str>,
    ) -> Uuid {
        let session_id = Self::spawn_local_shell(notebook, state, label);

        // Reapply the tab group the session carried when the snapshot was taken,
        // so a grouped local shell restores grouped instead of ungrouped. The id
        // is known synchronously here because a local shell starts immediately.
        if let Some(group) = group.filter(|g| !g.is_empty()) {
            notebook.set_tab_group(session_id, group);
        }

        // Per spec: New connections ALWAYS create independent Root_Tabs
        // Register session for potential drag-and-drop, but don't show in split pane
        if let Some(info) = notebook.get_session_info(session_id) {
            // The display widget is resolved on demand via the content provider.
            split_view.add_session(info);
        }

        // Hide split view, show TabView content for the new tab
        split_view.widget().set_visible(false);
        split_view.widget().set_vexpand(false);
        notebook.widget().set_vexpand(true);
        notebook.show_tab_view_content();

        // Note: The switch_page signal handler will handle visibility
        // based on whether the session has a split_color assigned

        session_id
    }

    /// Creates a local shell session and starts the user's shell in it.
    ///
    /// `label` is the title of the new tab; `None` titles it with the default.
    /// The restore path passes the label the tab carried when the snapshot was
    /// taken, which is what carries a user's own name across a restart.
    ///
    /// Returns the new session id. Nothing beyond the tab and the child process
    /// is touched — no split-view visibility, no tab switching — because the
    /// caller decides where the session belongs: [`Self::open_local_shell_with_split`]
    /// leaves it in its own tab, while the empty split panel's Local Shell button
    /// moves it straight into that panel.
    pub(crate) fn spawn_local_shell(
        notebook: &SharedNotebook,
        state: Option<&SharedAppState>,
        label: Option<&str>,
    ) -> Uuid {
        let title = local_shell_label(label.unwrap_or_default());

        // Get terminal settings from state if available
        let terminal_settings = state
            .and_then(|s| s.try_borrow().ok())
            .map(|s| s.settings().terminal.clone())
            .unwrap_or_default();

        let session_id = notebook.create_terminal_tab_with_settings(
            Uuid::nil(),
            title,
            LOCAL_SHELL_PROTOCOL,
            None,
            &terminal_settings,
            None,
            &[],
        );

        Self::start_local_shell_process(notebook, session_id, &terminal_settings);

        // A shell that exits leaves a tab that takes no input. Mark it ended
        // and show the banner every other terminal session gets, so the tab
        // can be closed with Q or the shell started again with R (or the
        // Reconnect button) instead of sitting there dead. With "Close tab on
        // clean exit" on, a clean exit (`exit`, Ctrl+D) closes the tab instead,
        // exactly as it does for a connection.
        let close_on_clean_exit = terminal_settings.close_on_clean_exit;
        let notebook_weak = Rc::downgrade(notebook);
        notebook.connect_child_exited(session_id, ChildExitHook::Disconnect, move |exit_status| {
            let Some(notebook) = notebook_weak.upgrade() else {
                return;
            };
            let is_failure = session_lifecycle::child_exit_is_failure(exit_status);
            tracing::info!(%session_id, exit_status, is_failure, "local shell exited");
            // Deferred like the connection disconnect path: resetting VTE or
            // changing the widget tree inside `child-exited` can race the
            // pending GTK snapshot (#171).
            glib::idle_add_local_once(move || {
                // Closed by the user, or ended by the quit path.
                if crate::app::is_shutting_down() || notebook.get_session_info(session_id).is_none()
                {
                    return;
                }
                // `close_tab` closes a tab, a detached window or a split
                // guest (whose pane goes with it), exactly as a connection's
                // clean exit does.
                if close_on_clean_exit && !is_failure {
                    notebook.close_tab(session_id);
                    return;
                }
                notebook.mark_tab_disconnected(session_id);
                notebook.show_reconnect_overlay(session_id);
            });
        });

        session_id
    }

    /// Starts the shell process of a local shell session in its terminal.
    ///
    /// Used when the session is created and again when an ended one is
    /// restarted in place, so both run exactly the same command.
    pub(super) fn start_local_shell_process(
        notebook: &SharedNotebook,
        session_id: Uuid,
        terminal_settings: &rustconn_core::config::TerminalSettings,
    ) {
        // Get user's default shell
        let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/bash".to_string());

        // Check if a custom local shell command is configured
        let custom_command = if terminal_settings.local_shell_command.is_empty() {
            None
        } else {
            Some(terminal_settings.local_shell_command.clone())
        };

        // In Flatpak, spawn the shell on the host via flatpak-spawn so the
        // user gets their full system shell with all tools and dotfiles (#122).
        //
        // The session runs on a PTY of our own (see `pty_spawn::spawn_on_pty`).
        // `flatpak-spawn --host` with the Development interface forwards
        // stdin/stdout/stderr — the PTY fd included — to the host process, but
        // the host shell needs a controlling terminal of its own for job
        // control, which is what `script` provides. That second PTY is why the
        // spawn waits for the widget's allocation; see
        // `spawn_host_shell_when_allocated`.
        //
        // $SHELL inside the sandbox is /bin/sh, not the user's host shell.
        // Query the host $SHELL first (once per process), then exec into it.
        if rustconn_core::flatpak::is_flatpak() {
            let host_shell = flatpak_host_shell();

            // `script` (util-linux) allocates a real PTY on the host, which is
            // what gives the shell job control — Ctrl-Z, fg, bg. It is not
            // present on every host, and calling it unconditionally is issue
            // [#306]: the Local Shell button failed outright with `Failed to
            // start command: script` on a Fedora 44 host. Fedora moved the
            // binary out of `util-linux` into its own `util-linux-script`
            // package in F42, so a host with `util-linux-core` installed — which
            // is what a minimal install has — does not have it, and the advice
            // to install `util-linux-core` does not help.
            //
            // So probe the host and fall back to running the shell directly. Job
            // control is lost in the fallback, which is worth saying out loud
            // because it is a real downgrade; a shell that opens without Ctrl-Z
            // still beats a button that does nothing.
            //
            // The same probe already existed one module away, in
            // `protocols.rs`'s Generic-command path, and was not applied here —
            // the two copies had drifted, which is why the Generic path survived
            // a missing `script` and this one did not.
            //
            // The command travels as a positional parameter (`$1`) and *not*
            // interpolated into the runner string. That is the whole reason this
            // shape was chosen, and it is worth stating because the obvious
            // alternative is broken in a way that only shows up on one input.
            // Interpolating needs two different quoting depths — `script -c`
            // takes the command as a single argument, the fallback `exec` takes
            // it bare — and an implementation that escapes once and substitutes
            // twice looks right until a custom command contains a single quote.
            // Measured on `printf 'it works\n'` as the custom command: the
            // interpolating version fails with `script: unexpected number of
            // arguments` when `script` is present, and produces nothing at all
            // when it is absent. With `$1` there is one quoting layer, applied
            // in one place, and both branches run the command unchanged.
            //
            // [#306]: https://github.com/totoshko88/RustConn/issues/306
            match flatpak_host_shell_spawn_cmd(&host_shell, custom_command.as_deref()) {
                Ok(spawn_cmd) => {
                    Self::spawn_host_shell_when_allocated(notebook, session_id, spawn_cmd);
                }
                Err(e) => {
                    tracing::error!(%e, %session_id, "Local shell command cannot be quoted");
                    let message = i18n("The command contains a NUL character and cannot be run");
                    notebook.display_output(session_id, &format!("\r\n{message}\r\n"));
                    if let Some(root) = notebook.widget().root()
                        && let Some(window) = root.downcast_ref::<gtk4::Window>()
                    {
                        crate::toast::show_toast_on_window(
                            window,
                            &message,
                            crate::toast::ToastType::Error,
                        );
                    }
                }
            }
        } else if let Some(ref cmd) = custom_command {
            // Custom command: run via user's shell with -c
            notebook.spawn_command(session_id, &[&shell, "-c", cmd], None, None, None);
        } else {
            // On macOS, launch as login shell so .zprofile/.zshrc are sourced
            // and the shell gets a proper controlling terminal.
            #[cfg(target_os = "macos")]
            notebook.spawn_command(session_id, &[&shell, "--login"], None, None, None);
            #[cfg(not(target_os = "macos"))]
            notebook.spawn_command(session_id, &[&shell], None, None, None);
        }
    }

    /// Starts the Flatpak host shell once its terminal widget has a size.
    ///
    /// `flatpak-spawn --host` hands this session's PTY to the host, where
    /// `script` creates a *second* PTY and copies the window size from its own
    /// stdin — once, at startup, and never again. Spawning before the widget has
    /// been allocated therefore freezes the host PTY at VTE's 24×80 default: the
    /// later `TIOCSWINSZ` from `TerminalNotebook::watch_grid_size` reaches the
    /// sandbox PTY only, and the `SIGWINCH` it raises goes to the sandbox
    /// foreground process group — `flatpak-spawn`, which forwards `SIGHUP`,
    /// `SIGINT`, `SIGQUIT`, `SIGTERM`, `SIGCONT`, `SIGTSTP`, `SIGUSR1` and
    /// `SIGUSR2` to the host, and not `SIGWINCH`. Programs that read their
    /// geometry once at startup (`mc`, `htop`, shells) then draw at the wrong
    /// size (issue #294).
    ///
    /// Waiting for the widget's grid to *settle* is the whole fix: the spawn
    /// path's `grid_size` reports the real grid from then on and `script`
    /// inherits it. "Settled" means a non-zero pixel allocation plus two
    /// consecutive ticks reporting the same row/column count — a plain non-zero
    /// allocation is not enough, because it arrives a frame before VTE
    /// recomputes the grid for it, so a tab opened while the window is a
    /// different size than the last one would otherwise spawn on the first tick
    /// with the previous grid still in place (issue #294). The predicate is the
    /// allocation rather than "is the grid still 24×80", because a window
    /// genuinely that size is a valid state and not a symptom.
    ///
    /// There is deliberately no resize forwarding beside this. The
    /// `flatpak-spawn --host -- stty rows R cols C` that used to sit here ran
    /// `stty` against *its own* stdin, which is the stdin `RustConn` itself was
    /// started with — `/dev/null` under a desktop launcher, the user's own
    /// terminal when started from a shell, never the session's PTY. It could
    /// only fail silently or resize the wrong terminal, and it did both without
    /// anyone noticing because the exit status was discarded. A mid-session
    /// resize consequently does not reach the Flatpak host shell.
    pub(super) fn spawn_host_shell_when_allocated(
        notebook: &SharedNotebook,
        session_id: Uuid,
        spawn_cmd: String,
    ) {
        /// Re-check interval. GTK lays out on the frame clock, so the first tick
        /// normally already sees an allocation; 20 ms is short enough that the
        /// later shell start is imperceptible.
        const POLL: std::time::Duration = std::time::Duration::from_millis(20);
        /// Ceiling on the wait, so ~1 s. A terminal that never gets an
        /// allocation — a tab in a window the compositor never maps — must still
        /// get its shell, at whatever size VTE reports.
        const POLL_LIMIT: u32 = 50;

        let notebook = Rc::downgrade(notebook);
        let mut ticks = 0_u32;
        // The grid from the previous tick. `script` copies the window size once
        // and never again, so it must inherit the *settled* grid, not a
        // transitional one. Issue #294: a non-zero pixel allocation
        // (`width()/height() > 0`) arrives a frame before VTE recomputes its
        // row/column count for that allocation, so a new tab opened while the
        // window is at a different size than the last one fired the spawn on the
        // first tick (`ticks=1`) with the *previous* grid still in place — the
        // 18×77 the user saw. Waiting until two consecutive ticks report the
        // same non-zero grid means the layout has come to rest before the host
        // shell reads it. VTE reports its own 24×80 default while unallocated,
        // which is itself a stable pair, so the pixel-allocation guard below is
        // still required to tell "settled at 24×80" from "not laid out yet".
        let mut last_grid: Option<(u16, u16)> = None;
        glib::timeout_add_local(POLL, move || {
            let Some(notebook) = notebook.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let Some(terminal) = notebook.get_terminal(session_id) else {
                // The tab was closed before the shell started.
                return glib::ControlFlow::Break;
            };
            ticks += 1;
            let allocated = terminal.width() > 0 && terminal.height() > 0;
            let grid = (
                u16::try_from(terminal.row_count().max(0)).unwrap_or(u16::MAX),
                u16::try_from(terminal.column_count().max(0)).unwrap_or(u16::MAX),
            );
            let settled = allocated && last_grid == Some(grid);
            last_grid = Some(grid);
            if !settled && ticks < POLL_LIMIT {
                return glib::ControlFlow::Continue;
            }
            if !allocated {
                tracing::warn!(
                    %session_id,
                    "Terminal never received an allocation; starting the host shell at VTE's default size"
                );
            } else if !settled {
                tracing::warn!(
                    %session_id,
                    "Terminal grid never settled; starting the host shell at the last reported size"
                );
            }
            tracing::debug!(
                %session_id,
                rows = grid.0,
                cols = grid.1,
                ticks,
                "Starting the Flatpak host shell"
            );
            notebook.spawn_command(session_id, &["/bin/sh", "-c", &spawn_cmd], None, None, None);
            glib::ControlFlow::Break
        });
    }
}

/// How long the Flatpak host gets to report its `$SHELL`.
const HOST_SHELL_PROBE_BUDGET: std::time::Duration = std::time::Duration::from_secs(2);

/// The shell a Flatpak local shell starts when the host does not name one.
const FALLBACK_HOST_SHELL: &str = "/bin/bash";

/// The host's `$SHELL`, for a local shell in a Flatpak build.
///
/// Asked through `flatpak-spawn --host` on the GTK thread while the tab opens.
/// That used to happen for every new local shell, with no limit on the wait.
/// The host's login shell does not change under a running RustConn, so an
/// answer is kept for the life of the process, and the question is bounded by
/// [`HOST_SHELL_PROBE_BUDGET`]. No answer in time, a failure or an empty answer
/// gives [`FALLBACK_HOST_SHELL`] and is not kept, so the next tab asks again.
fn flatpak_host_shell() -> String {
    static HOST_SHELL: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    if let Some(shell) = HOST_SHELL.get() {
        return shell.clone();
    }
    match ask_host_shell() {
        Some(shell) => HOST_SHELL.get_or_init(|| shell).clone(),
        None => FALLBACK_HOST_SHELL.to_string(),
    }
}

/// Runs `echo $SHELL` on the Flatpak host within [`HOST_SHELL_PROBE_BUDGET`].
fn ask_host_shell() -> Option<String> {
    let child = std::process::Command::new("flatpak-spawn")
        .args(["--host", "sh", "-c", "echo $SHELL"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn();
    let waited = child.and_then(|child| {
        rustconn_core::proc::wait_bounded(child, HOST_SHELL_PROBE_BUDGET, "host $SHELL")
    });
    // A timeout is logged by `wait_bounded`; the child is killed and reaped.
    let output = match waited {
        Ok(waited) => waited.output()?,
        Err(e) => {
            tracing::warn!(%e, "Could not ask the Flatpak host for its $SHELL");
            return None;
        }
    };
    if !output.status.success() {
        tracing::debug!(status = %output.status, "The Flatpak host did not report its $SHELL");
        return None;
    }
    let shell = String::from_utf8_lossy(&output.stdout).trim().to_string();
    (!shell.is_empty()).then_some(shell)
}

/// Builds the `sh -c` script that starts the host shell through `flatpak-spawn`.
///
/// `host_shell` is the host's `$SHELL`; `custom_command`, when set, runs under
/// it with `-c`, otherwise the shell starts as a login shell. The result is one
/// `sh -c` script, so the command crosses two quoting layers and arrives as the
/// positional parameter `$1` of the host runner. Pure, so the quoting can be
/// tested without GTK or a Flatpak.
///
/// # Errors
///
/// Returns `ShellQuoteError::Nul` when the shell path or the custom command holds
/// a NUL character; the command is never cut off at it.
fn flatpak_host_shell_spawn_cmd(
    host_shell: &str,
    custom_command: Option<&str>,
) -> Result<String, ShellQuoteError> {
    // If a custom command is set, run it via the host shell.
    // Otherwise use the default login shell behavior.
    let inner = if let Some(cmd) = custom_command {
        let escaped_cmd = try_escape_path(cmd)?;
        format!("{host_shell} -c {escaped_cmd}")
    } else {
        format!("{host_shell} --login")
    };
    let inner_escaped = try_escape_path(&inner)?;
    let host_runner = "if command -v script >/dev/null 2>&1; then exec script -qfc \"$1\" /dev/null; else exec sh -c \"$1\"; fi";
    Ok(format!(
        "flatpak-spawn --host --env=TERM=xterm-256color -- sh -c '{host_runner}' rustconn {inner_escaped}"
    ))
}

#[cfg(test)]
mod tests {
    //! Pins the exact script `flatpak_host_shell_spawn_cmd` produces, so the
    //! quoting can be changed without changing a byte of it.

    use rustconn_core::shell_escape::ShellQuoteError;

    use super::flatpak_host_shell_spawn_cmd;

    const PREFIX: &str = "flatpak-spawn --host --env=TERM=xterm-256color -- sh -c 'if command -v script >/dev/null 2>&1; then exec script -qfc \"$1\" /dev/null; else exec sh -c \"$1\"; fi' rustconn '";

    /// (custom command, expected text after `PREFIX`) for host shell `/bin/bash`.
    const CUSTOM: &[(&str, &str)] = &[
        ("", "/bin/bash -c '\\'''\\'''"),
        ("it's", "/bin/bash -c '\\''it'\\''\\'\\'''\\''s'\\'''"),
        ("'", "/bin/bash -c '\\'''\\''\\'\\'''\\'''\\'''"),
        (
            "''",
            "/bin/bash -c '\\'''\\''\\'\\'''\\'''\\''\\'\\'''\\'''\\'''",
        ),
        ("a\nb", "/bin/bash -c '\\''a\nb'\\'''"),
        ("$(x)", "/bin/bash -c '\\''$(x)'\\'''"),
        ("`x`", "/bin/bash -c '\\''`x`'\\'''"),
        ("say \"hi\"", "/bin/bash -c '\\''say \"hi\"'\\'''"),
        ("héllo ✓", "/bin/bash -c '\\''héllo ✓'\\'''"),
    ];

    #[test]
    fn custom_command_script_is_pinned() {
        for (cmd, tail) in CUSTOM {
            assert_eq!(
                flatpak_host_shell_spawn_cmd("/bin/bash", Some(cmd)).expect("no NUL"),
                format!("{PREFIX}{tail}"),
                "custom command {cmd:?}"
            );
        }
    }

    #[test]
    fn login_shell_script_is_pinned() {
        assert_eq!(
            flatpak_host_shell_spawn_cmd("/bin/zsh", None).expect("no NUL"),
            format!("{PREFIX}/bin/zsh --login'")
        );
    }

    /// The command that reaches the host shell's `-c` must be the configured one,
    /// byte for byte, after both quoting layers: the script goes through
    /// `sh -c` to `flatpak-spawn` (layer one), and the argument it receives is a
    /// command line the host shell parses again (layer two).
    #[cfg(unix)]
    #[test]
    fn custom_command_survives_both_quoting_layers() {
        use super::super::flatpak_stub::{
            ADVERSARIAL, last_argument_reaching_flatpak_spawn, write_stub,
        };
        for cmd in ADVERSARIAL {
            let dir = tempfile::tempdir().expect("tempdir");
            // A stand-in host shell that records the argument after `-c`.
            let host_shell = dir.path().join("hostsh");
            write_stub(
                dir.path(),
                "hostsh",
                "printf '%s' \"$2\" > \"$(dirname \"$0\")/host-arg\"",
            );
            let script =
                flatpak_host_shell_spawn_cmd(host_shell.to_str().expect("utf-8"), Some(cmd))
                    .expect("no NUL");
            let inner = last_argument_reaching_flatpak_spawn(dir.path(), &script);
            let inner = String::from_utf8(inner).expect("utf-8");
            let status = std::process::Command::new("/bin/sh")
                .args(["-c", &inner])
                .status()
                .expect("run inner command");
            assert!(status.success(), "inner command failed for {cmd:?}");
            let got = std::fs::read(dir.path().join("host-arg")).expect("host shell ran");
            assert_eq!(got, cmd.as_bytes(), "custom command {cmd:?}");
            assert!(!std::path::Path::new("/tmp/rustconn-must-not-exist").exists());
        }
    }

    #[cfg(unix)]
    #[test]
    fn login_shell_command_line_reaches_flatpak_spawn_unchanged() {
        use super::super::flatpak_stub::last_argument_reaching_flatpak_spawn;
        let dir = tempfile::tempdir().expect("tempdir");
        let script = flatpak_host_shell_spawn_cmd("/bin/zsh", None).expect("no NUL");
        let got = last_argument_reaching_flatpak_spawn(dir.path(), &script);
        assert_eq!(got, b"/bin/zsh --login");
    }

    /// A NUL in the custom command or the host shell is refused, never cut off.
    #[test]
    fn nul_is_rejected_not_truncated() {
        assert_eq!(
            flatpak_host_shell_spawn_cmd("/bin/bash", Some("echo a\0b")),
            Err(ShellQuoteError::Nul)
        );
        assert_eq!(
            flatpak_host_shell_spawn_cmd("/bin/ba\0sh", None),
            Err(ShellQuoteError::Nul)
        );
    }
}
