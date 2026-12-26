//! SFTP URI and command builder
//!
//! Provides utilities for building SFTP URIs and CLI commands
//! for SSH connections with SFTP enabled.

use std::path::PathBuf;
use std::sync::{OnceLock, RwLock};

use crate::models::{Connection, ConnectionGroup, SshKeySource};
use crate::remote_editor::bracket_host;

/// Information about a running ssh-agent instance.
///
/// Stored globally via [`set_agent_info`] so that any code spawning
/// child processes can inject `SSH_AUTH_SOCK` (and optionally
/// `SSH_AGENT_PID`) via [`apply_agent_env`].
#[derive(Debug, Clone)]
pub struct SshAgentInfo {
    /// Path to the agent socket (value for `SSH_AUTH_SOCK`).
    pub socket_path: String,
    /// Agent process ID (value for `SSH_AGENT_PID`), if known.
    pub pid: Option<String>,
}

/// Global storage for the ssh-agent info discovered or started at
/// application startup. Initialised once from `main()`.
static AGENT_INFO: OnceLock<SshAgentInfo> = OnceLock::new();

/// Opens when the background start from [`start_ssh_agent_in_background`] is
/// over, whether or not it found an agent. Unset when nothing started one.
static AGENT_STARTUP: OnceLock<std::sync::Arc<crate::startup_gate::StartupGate<()>>> =
    OnceLock::new();

/// The thread that called [`start_ssh_agent_in_background`]: `main()`, which
/// then runs the GTK main loop. A reader on this thread does not wait for the
/// start when a socket is already known (see [`must_wait_for_agent`]).
static AGENT_STARTER_THREAD: OnceLock<std::thread::ThreadId> = OnceLock::new();

/// How long a launch waits for the background agent start. `ssh-agent -s` is
/// itself bounded by `AGENT_COMMAND_TIMEOUT`, so this only guards a lost thread.
const AGENT_STARTUP_WAIT: std::time::Duration = std::time::Duration::from_secs(6);

/// Runs [`ensure_ssh_agent`] on a thread and stores the result with
/// [`set_agent_info`], so a slow or absent `ssh-agent` does not delay the window.
///
/// Readers of the stored agent ([`get_agent_info`],
/// [`resolve_ssh_agent_socket`], [`agent_env_vars`]) on a worker thread wait for
/// this thread, so a launch right after start still gets the agent. The calling
/// thread (the GTK main thread) waits only when no socket is known at all.
/// Call once, from `main()`.
pub fn start_ssh_agent_in_background() {
    let gate = std::sync::Arc::new(crate::startup_gate::StartupGate::pending());
    if AGENT_STARTUP.set(std::sync::Arc::clone(&gate)).is_err() {
        return;
    }
    let _ = AGENT_STARTER_THREAD.set(std::thread::current().id());
    let spawned = std::thread::Builder::new()
        .name("ssh-agent-start".into())
        .spawn({
            let gate = std::sync::Arc::clone(&gate);
            move || {
                if let Some(info) = ensure_ssh_agent() {
                    set_agent_info(info);
                } else {
                    tracing::warn!(
                        "Could not ensure ssh-agent is running; \
                         SFTP via file managers may require manual setup"
                    );
                }
                gate.open(());
            }
        });
    if spawned.is_err() {
        gate.open(());
    }
}

/// Whether a reader must wait for a still-running background agent start.
///
/// A worker thread always waits, as it always has. The GTK main thread must not
/// wait on a startup gate (see [`crate::startup_gate`]), so it uses what is
/// already known — the inherited `SSH_AUTH_SOCK` — and waits only when nothing
/// is: then the launch has no agent otherwise. That wait cannot deadlock, since
/// the `ssh-agent-start` thread never needs the GTK thread, and it is bounded.
const fn must_wait_for_agent(on_gtk_thread: bool, env_socket_known: bool) -> bool {
    !on_gtk_thread || !env_socket_known
}

/// Whether the inherited `SSH_AUTH_SOCK` names a socket (set and not blank).
fn env_agent_socket_known() -> bool {
    std::env::var("SSH_AUTH_SOCK").is_ok_and(|value| !value.trim().is_empty())
}

/// The stored agent, after any background start has finished — or, on the GTK
/// main thread with a socket already known, whatever is stored right now.
fn agent_info() -> Option<&'static SshAgentInfo> {
    if let Some(gate) = AGENT_STARTUP.get()
        && gate.get().is_none()
    {
        let on_gtk_thread = AGENT_STARTER_THREAD.get() == Some(&std::thread::current().id());
        if must_wait_for_agent(on_gtk_thread, env_agent_socket_known()) {
            if gate.wait(AGENT_STARTUP_WAIT).is_none() {
                tracing::warn!("ssh-agent start did not finish in time; continuing without it");
            }
        } else {
            tracing::debug!("ssh-agent start still running; using the inherited SSH_AUTH_SOCK");
        }
    }
    AGENT_INFO.get()
}

/// Stores ssh-agent information globally.
///
/// Call this once from `main()` after [`ensure_ssh_agent`] returns
/// agent info. Subsequent calls are silently ignored (first write wins).
pub fn set_agent_info(info: SshAgentInfo) {
    let _ = AGENT_INFO.set(info);
}

/// Returns the globally stored ssh-agent info, if any.
#[must_use]
pub fn get_agent_info() -> Option<&'static SshAgentInfo> {
    agent_info()
}

/// The agent socket from Settings, shared by every launch in this process.
///
/// Set by [`set_global_agent_socket`] when settings load or change, so the
/// terminal, SFTP, mc, tunnel, monitoring and `ssh-add` paths all see the
/// same value without each one being handed the settings.
static GLOBAL_AGENT_SOCKET: RwLock<Option<String>> = RwLock::new(None);

/// Stores the global SSH agent socket from Settings (`None` or empty clears it).
///
/// The value is trimmed and `~` is expanded. It is stored even when
/// [`validate_socket_path`] rejects it: ssh then fails on that path where the
/// user can see it, rather than quietly using another agent.
pub fn set_global_agent_socket(path: Option<&str>) {
    let normalized = path.and_then(normalize_socket_path);
    if let Ok(mut slot) = GLOBAL_AGENT_SOCKET.write() {
        *slot = normalized;
    }
}

fn global_agent_socket() -> Option<String> {
    GLOBAL_AGENT_SOCKET
        .read()
        .ok()
        .and_then(|slot| slot.clone())
}

/// Trims a socket path and expands a leading `~` or `~/` to `home`.
/// Empty input gives `None`. `~user` and relative paths are returned as they
/// are, so [`validate_socket_path`] can report them.
fn normalize_socket_path_with(raw: &str, home: Option<&str>) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let home = home.filter(|h| !h.is_empty());
    match (raw, home) {
        ("~", Some(home)) => Some(home.to_owned()),
        (_, Some(home)) if raw.starts_with("~/") => {
            Some(format!("{}{}", home.trim_end_matches('/'), &raw[1..]))
        }
        _ => Some(raw.to_owned()),
    }
}

/// [`normalize_socket_path_with`] using `$HOME`.
#[must_use]
pub fn normalize_socket_path(raw: &str) -> Option<String> {
    normalize_socket_path_with(raw, std::env::var("HOME").ok().as_deref())
}

/// Picks the agent socket by precedence.
///
/// Order: per-connection, global setting, the agent RustConn found or started
/// (`detected`), the inherited `SSH_AUTH_SOCK` (`env`). Empty and blank values
/// count as unset.
///
/// `detected` is the inherited `SSH_AUTH_SOCK` whenever that agent was alive at
/// startup, so it only differs from `env` when `env` was stale and RustConn
/// started its own agent; it goes first so a stale variable cannot win.
/// A relative or missing path is returned as given: see [`validate_socket_path`].
#[must_use]
pub fn pick_agent_socket(
    per_connection: Option<&str>,
    global: Option<&str>,
    detected: Option<&str>,
    env: Option<&str>,
) -> Option<String> {
    [per_connection, global, detected, env]
        .into_iter()
        .flatten()
        .find_map(normalize_socket_path)
}

/// The socket the user chose for a launch, if any.
///
/// The connection's own, else the one from Settings. `None` when neither is
/// set, i.e. the launch uses whatever agent is found. This is the value worth
/// validating and reporting.
#[must_use]
pub fn custom_agent_socket(per_connection: Option<&str>) -> Option<String> {
    pick_agent_socket(per_connection, global_agent_socket().as_deref(), None, None)
}

/// The one place that decides which ssh-agent socket a launch uses.
///
/// Precedence: `per_connection` (a connection's or group's own socket, see
/// [`crate::connection::ssh_inheritance::resolve_ssh_agent_socket`]), then
/// `global_override`, then the socket from Settings
/// ([`set_global_agent_socket`]), then the agent RustConn found or started at
/// startup, then the inherited `SSH_AUTH_SOCK`. `None` means no agent is known
/// and the child inherits whatever the environment holds.
#[must_use]
pub fn resolve_ssh_agent_socket(
    per_connection: Option<&str>,
    global_override: Option<&str>,
) -> Option<String> {
    let global = global_override
        .and_then(normalize_socket_path)
        .or_else(global_agent_socket);
    // A chosen socket outranks the detected agent, so do not wait for it.
    if let Some(chosen) = pick_agent_socket(per_connection, global.as_deref(), None, None) {
        return Some(chosen);
    }
    pick_agent_socket(
        None,
        None,
        agent_info().map(|info| info.socket_path.as_str()),
        std::env::var("SSH_AUTH_SOCK").ok().as_deref(),
    )
}

/// The environment a child needs to reach the resolved agent, as
/// `(name, value)` pairs, for callers that use another `Command` type
/// (tokio) or build an environment vector (VTE).
///
/// `SSH_AGENT_PID` is included only when the socket is the agent RustConn
/// started, since a pid says nothing about another agent.
#[must_use]
pub fn agent_env_vars(per_connection: Option<&str>) -> Vec<(&'static str, String)> {
    agent_env_vars_with(per_connection, None)
}

fn agent_env_vars_with(
    per_connection: Option<&str>,
    global_override: Option<&str>,
) -> Vec<(&'static str, String)> {
    let Some(socket) = resolve_ssh_agent_socket(per_connection, global_override) else {
        return Vec::new();
    };
    // No second wait: resolving above already waited when it had to.
    let pid = AGENT_INFO
        .get()
        .filter(|info| info.socket_path == socket)
        .and_then(|info| info.pid.clone());
    let mut vars = vec![("SSH_AUTH_SOCK", socket)];
    if let Some(pid) = pid {
        vars.push(("SSH_AGENT_PID", pid));
    }
    vars
}

/// Applies the resolved agent socket (see [`resolve_ssh_agent_socket`]) to a
/// [`std::process::Command`] so the child reaches the agent the user chose.
///
/// Uses the Settings socket, the agent RustConn started and the inherited
/// environment. Use [`apply_agent_env_with_overrides`] when the connection has
/// its own socket.
///
/// This replaces the former `std::env::set_var("SSH_AUTH_SOCK", …)`
/// pattern, which became `unsafe` in Rust 2024 edition.
pub fn apply_agent_env(cmd: &mut std::process::Command) {
    apply_agent_env_with_overrides(cmd, None, None);
}

/// [`apply_agent_env_with_overrides`] for a [`tokio::process::Command`].
pub fn apply_agent_env_async(cmd: &mut tokio::process::Command, per_connection: Option<&str>) {
    for (key, value) in agent_env_vars(per_connection) {
        cmd.env(key, value);
    }
}

/// Like [`apply_agent_env`], for a connection that may carry its own socket
/// (`per_connection`) or a caller-held Settings value (`global_override`).
pub fn apply_agent_env_with_overrides(
    cmd: &mut std::process::Command,
    per_connection: Option<&str>,
    global_override: Option<&str>,
) {
    for (key, value) in agent_env_vars_with(per_connection, global_override) {
        cmd.env(key, value);
    }
}

/// Result of validating an ssh-agent socket path.
///
/// Used by the GUI to tell the user why a socket path will not work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SocketPathValidation {
    /// The path is a socket owned by the current user.
    Valid,
    /// The path is absolute but nothing exists there.
    NotFound,
    /// The path is not absolute (after `~` expansion).
    NotAbsolute,
    /// Something exists at the path but it is not a socket.
    NotSocket,
    /// The socket belongs to another user.
    NotOwned,
    /// The path is empty (no validation needed).
    Empty,
}

/// Validates an ssh-agent socket path.
///
/// Trims the text and expands a leading `~`, then checks in this order:
/// empty, absolute, exists, is a socket, owned by the current user. The check
/// follows symlinks, as ssh does.
#[must_use]
pub fn validate_socket_path(path: &str) -> SocketPathValidation {
    validate_socket_path_as(path, current_uid())
}

fn current_uid() -> Option<u32> {
    #[cfg(unix)]
    {
        Some(nix::unistd::getuid().as_raw())
    }
    #[cfg(not(unix))]
    {
        None
    }
}

/// [`validate_socket_path`] against an explicit user id (`None` skips the
/// ownership check).
fn validate_socket_path_as(path: &str, uid: Option<u32>) -> SocketPathValidation {
    let Some(path) = normalize_socket_path(path) else {
        return SocketPathValidation::Empty;
    };
    if !path.starts_with('/') {
        return SocketPathValidation::NotAbsolute;
    }
    let Ok(metadata) = std::fs::metadata(&path) else {
        return SocketPathValidation::NotFound;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::{FileTypeExt, MetadataExt};
        if !metadata.file_type().is_socket() {
            return SocketPathValidation::NotSocket;
        }
        if uid.is_some_and(|uid| metadata.uid() != uid) {
            return SocketPathValidation::NotOwned;
        }
    }
    #[cfg(not(unix))]
    let _ = (&metadata, uid);
    SocketPathValidation::Valid
}

/// Builds an SFTP URI for the given connection.
///
/// Format: `sftp://[user@]host[:port][/path]`
///
/// The user name and the path are percent-encoded, so a user such as
/// `user@domain` or `DOM\user` does not move the host boundary and a path
/// holding `#`, `?` or `%` is not cut or rejected by the URI parser. `/` stays
/// a separator and the path's other bytes are encoded only when they are not
/// unreserved characters.
///
/// Used by GUI (`nautilus`) and CLI (`xdg-open`) to open the host file
/// manager's SFTP browser. When `path` is `Some`, it is normalised to an
/// absolute path and appended so the file manager opens there instead of the
/// server root (issue #212).
#[must_use]
pub fn build_sftp_uri(username: Option<&str>, host: &str, port: u16, path: Option<&str>) -> String {
    let user_part = username.map_or_else(String::new, |u| {
        format!("{}@", percent_encode_uri_part(u, false))
    });
    let host = bracket_host(host);
    let base = if port == 22 {
        format!("sftp://{user_part}{host}")
    } else {
        format!("sftp://{user_part}{host}:{port}")
    };
    match normalize_remote_path(path) {
        Some(p) => format!("{base}{}", percent_encode_uri_part(&p, true)),
        None => base,
    }
}

/// Percent-encodes `input` for a URI user-info or path component.
///
/// Everything except the unreserved characters (`A-Z a-z 0-9 - . _ ~`) is
/// written as `%XX` per UTF-8 byte; `keep_slash` leaves `/` alone for a path.
fn percent_encode_uri_part(input: &str, keep_slash: bool) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric()
            || matches!(byte, b'-' | b'.' | b'_' | b'~')
            || (keep_slash && byte == b'/')
        {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

/// Normalises an optional remote path into an absolute URI suffix.
///
/// Returns `None` for an empty/whitespace path. Otherwise trims trailing
/// slashes and guarantees a single leading slash, so both `home/user` and
/// `/home/user/` become `/home/user`. A literal `/` stays `/` (server root).
///
// The result is still a plain path; `build_sftp_uri` encodes it.
fn normalize_remote_path(path: Option<&str>) -> Option<String> {
    let trimmed = path?.trim();
    if trimmed.is_empty() {
        return None;
    }
    let no_trailing = trimmed.trim_end_matches('/');
    Some(if no_trailing.starts_with('/') {
        no_trailing.to_string()
    } else {
        format!("/{no_trailing}")
    })
}

/// Returns the connection's configured SFTP remote path, if any (SSH/SFTP only).
fn connection_remote_path(connection: &Connection) -> Option<&str> {
    match &connection.protocol_config {
        crate::models::ProtocolConfig::Ssh(cfg) | crate::models::ProtocolConfig::Sftp(cfg) => {
            cfg.remote_path.as_deref()
        }
        _ => None,
    }
}

/// Builds an SFTP URI from a `Connection`, honouring its configured remote path.
///
/// Returns `None` if the connection is not SSH. Does no network I/O: when no
/// remote path is configured the URI points at the server root. For the
/// home-directory auto-resolution used by the file browser, see
/// [`build_sftp_browser_uri`].
#[must_use]
pub fn build_sftp_uri_from_connection(connection: &Connection) -> Option<String> {
    if !matches!(
        connection.protocol_config,
        crate::models::ProtocolConfig::Ssh(_) | crate::models::ProtocolConfig::Sftp(_)
    ) {
        return None;
    }

    Some(build_sftp_uri(
        connection.username.as_deref(),
        &connection.host,
        connection.port,
        connection_remote_path(connection),
    ))
}

/// Session cache of remote-home probe outcomes, keyed by `user@host:port`.
///
/// `Some(path)` is a resolved home directory; `None` records a probe that
/// failed this session (e.g. a password-only host that `BatchMode` cannot
/// authenticate), so a second SFTP open does not repeat the round-trip.
static HOME_CACHE: OnceLock<std::sync::Mutex<std::collections::HashMap<String, Option<String>>>> =
    OnceLock::new();

fn home_cache() -> &'static std::sync::Mutex<std::collections::HashMap<String, Option<String>>> {
    HOME_CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

/// Best-effort resolution of the remote login home directory via `ssh … pwd`.
///
/// The GVFS sftp backend mounts at the server root `/`, so a file manager
/// opening a bare `sftp://host` URI lands in `/` — inaccessible on shared
/// hosting (issue #212). Resolving the home directory lets the caller build a
/// URI that opens where the user actually has access, matching `ssh` (a login
/// shell starts in `$HOME`).
///
/// Reuses the connection's jump-host chain, port and identity file. Runs a
/// non-interactive `pwd` with `BatchMode=yes` (so it never prompts and cannot
/// hang waiting for a password), a short `ConnectTimeout`, and keepalives to
/// bound a stall after connect. The outcome — success *or* failure — is
/// memoised per host, so a second SFTP open in the same session skips the
/// round-trip even when the probe cannot authenticate (password-only hosts).
/// A per-connection/group ssh-agent socket override is honoured.
///
/// This performs blocking network I/O — call it off the GTK main thread.
///
/// Returns `None` if the connection is not SSH, `ssh` is unavailable,
/// non-interactive auth is not possible, or the output is not an absolute path.
#[must_use]
pub fn resolve_remote_home(
    connection: &Connection,
    connections: &[Connection],
    groups: &[ConnectionGroup],
    network: &crate::config::NetworkSettings,
) -> Option<String> {
    if !matches!(
        connection.protocol_config,
        crate::models::ProtocolConfig::Ssh(_) | crate::models::ProtocolConfig::Sftp(_)
    ) {
        return None;
    }

    let user = connection.username.as_deref().unwrap_or_default();
    let cache_key = format!("{user}@{}:{}", connection.host, connection.port);
    if let Ok(cache) = home_cache().lock()
        && let Some(outcome) = cache.get(&cache_key)
    {
        // A cached `None` means a prior probe failed this session — return it
        // without retrying (avoids repeating the round-trip on every open).
        return outcome.clone();
    }

    let mut cmd = std::process::Command::new("ssh");
    // BatchMode=yes → never prompts, so it cannot hang on auth; ConnectTimeout
    // bounds the TCP connect. ServerAliveInterval/CountMax bound a channel that
    // stalls *after* connect (3s × 2 missed keepalives ≈ 6s) so a dead link
    // mid-`pwd` cannot pin the blocking thread. `pwd` runs instantly otherwise.
    // StrictHostKeyChecking=yes → a background probe never records a host key
    // the user has not accepted, even when their ssh config says `accept-new`
    // or `no`; an unknown key fails the probe like any other failure. The
    // `-J` hops do not inherit `-o` and keep the user's own setting; this
    // probe hands them no askpass, so a key they accept is one the user
    // configured or answered for.
    cmd.arg("-o")
        .arg("BatchMode=yes")
        .arg("-o")
        .arg("StrictHostKeyChecking=yes")
        .arg("-o")
        .arg("ConnectTimeout=8")
        .arg("-o")
        .arg("ServerAliveInterval=3")
        .arg("-o")
        .arg("ServerAliveCountMax=2");

    // Covers both bastion forms: the free-text `proxy_jump` and a jump host
    // picked from the connection list (`jump_host_id`). Only the former used to
    // be honoured here, so the probe could not reach a host behind a
    // picker-selected bastion and the browser fell back to the server root.
    if let Some(proxy_jump) =
        crate::connection::resolve_proxy_jump_value(connection, connections, groups, network)
    {
        cmd.arg("-J").arg(proxy_jump);
    }
    if connection.port != 22 {
        cmd.arg("-p").arg(connection.port.to_string());
    }
    if let Some(key_path) =
        crate::connection::ssh_inheritance::resolve_ssh_key_path(connection, groups)
    {
        cmd.arg("-i").arg(key_path);
    }

    let target = if user.is_empty() {
        connection.host.clone()
    } else {
        format!("{user}@{}", connection.host)
    };
    cmd.arg(&target)
        .arg("pwd")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        // Capture stderr so a failing probe can be diagnosed (issue #212): on
        // Ubuntu 26.04 the probe silently failed and there was no way to see
        // why. Logged at debug level below; run with `RUST_LOG=debug`.
        .stderr(std::process::Stdio::piped())
        // Strip host SSH_ASKPASS so BatchMode is not defeated by a GUI prompt.
        .env_remove("SSH_ASKPASS");

    tracing::debug!(
        %target,
        port = connection.port,
        "Probing remote home directory via `ssh … pwd` (issue #212)"
    );
    // Honour a per-connection/group ssh-agent socket override so the probe
    // authenticates with the same agent the real connection uses; otherwise
    // BatchMode would fail and reintroduce the server-root landing (#212).
    apply_agent_env_with_overrides(
        &mut cmd,
        crate::connection::ssh_inheritance::resolve_ssh_agent_socket(connection, groups).as_deref(),
        None,
    );

    // Take the last absolute-looking line, ignoring any stray banner output.
    // Each failure mode is logged distinctly so `RUST_LOG=debug` reveals why a
    // probe fell back to the server root (issue #212): spawn error, non-zero
    // exit (usually BatchMode auth failure — stderr carries the reason), or
    // output with no absolute path.
    let resolved = match cmd.output() {
        Err(e) => {
            tracing::warn!(%target, error = %e, "`ssh … pwd` probe could not run");
            None
        }
        Ok(o) if !o.status.success() => {
            let stderr = String::from_utf8_lossy(&o.stderr);
            tracing::debug!(
                %target,
                status = ?o.status.code(),
                stderr = %stderr.trim(),
                "`ssh … pwd` probe failed (likely BatchMode auth); \
                 falling back to server root"
            );
            None
        }
        Ok(o) => {
            let stdout = String::from_utf8_lossy(&o.stdout);
            let path = stdout
                .lines()
                .rev()
                .map(str::trim)
                .find(|line| line.starts_with('/'))
                .map(str::to_string);
            if let Some(home) = &path {
                tracing::debug!(%target, %home, "Resolved remote home directory");
            } else {
                tracing::debug!(
                    %target,
                    stdout = %stdout.trim(),
                    "`ssh … pwd` probe returned no absolute path; \
                     falling back to server root"
                );
            }
            path
        }
    };

    // Cache the outcome, including failure (`None`), for the session.
    if let Ok(mut cache) = home_cache().lock() {
        cache.insert(cache_key, resolved.clone());
    }
    resolved
}

/// Builds the SFTP file-browser URI, resolving the home directory when needed.
///
/// Hybrid of the configured remote path and auto-detection (issue #212):
/// 1. an explicit `remote_path` on the connection wins (covers chroot and
///    non-standard layouts, and skips the network round-trip);
/// 2. otherwise the login home directory is resolved via [`resolve_remote_home`];
/// 3. if resolution fails, falls back to the bare URI (server root).
///
/// Returns `None` if the connection is not SSH. Performs blocking network I/O
/// in case 2 — call it off the GTK main thread.
#[must_use]
pub fn build_sftp_browser_uri(
    connection: &Connection,
    connections: &[Connection],
    groups: &[ConnectionGroup],
    network: &crate::config::NetworkSettings,
) -> Option<String> {
    if !matches!(
        connection.protocol_config,
        crate::models::ProtocolConfig::Ssh(_) | crate::models::ProtocolConfig::Sftp(_)
    ) {
        return None;
    }

    let path = if let Some(explicit) = connection_remote_path(connection)
        .map(str::trim)
        .filter(|p| !p.is_empty())
    {
        Some(explicit.to_string())
    } else {
        resolve_remote_home(connection, connections, groups, network)
    };

    Some(build_sftp_uri(
        connection.username.as_deref(),
        &connection.host,
        connection.port,
        path.as_deref(),
    ))
}

/// Builds an `sftp` CLI command for the given connection.
///
/// Returns `None` if the connection is not SSH.
///
/// Resolves the full jump-host chain — a free-text `proxy_jump`, one inherited
/// from a group, and a jump host referenced by `jump_host_id` — into `-J`.
///
/// The returned `Vec` has the program name as the first element,
/// followed by arguments: `["sftp", "-P", "port", "user@host"]`.
#[must_use]
pub fn build_sftp_command(
    connection: &Connection,
    connections: &[Connection],
    groups: &[ConnectionGroup],
    network: &crate::config::NetworkSettings,
) -> Option<Vec<String>> {
    if !matches!(
        connection.protocol_config,
        crate::models::ProtocolConfig::Ssh(_) | crate::models::ProtocolConfig::Sftp(_)
    ) {
        return None;
    }

    let mut cmd = vec!["sftp".to_string()];

    // Full bastion chain: the free-text `proxy_jump`, a group-inherited one, and
    // a jump host picked from the connection list.
    if let Some(proxy_jump) =
        crate::connection::resolve_proxy_jump_value(connection, connections, groups, network)
    {
        cmd.push("-J".to_string());
        cmd.push(proxy_jump);
    }

    if connection.port != 22 {
        cmd.push("-P".to_string());
        cmd.push(connection.port.to_string());
    }

    // Add identity file from inheritance chain if available
    if let Some(key_path) =
        crate::connection::ssh_inheritance::resolve_ssh_key_path(connection, groups)
    {
        cmd.push("-i".to_string());
        cmd.push(key_path.to_string_lossy().into_owned());
    }

    // `sftp` reads what follows a colon as a remote path.
    let host = bracket_host(&connection.host);
    let target = if let Some(ref user) = connection.username {
        format!("{user}@{host}")
    } else {
        host
    };
    cmd.push(target);

    Some(cmd)
}

/// Extracts the SSH key file path from a connection's config.
///
/// Uses SSH inheritance resolution: checks the connection-level setting
/// first, then walks the group hierarchy via [`crate::connection::ssh_inheritance::resolve_ssh_key_path`].
///
/// # Arguments
/// * `connection` — the connection to resolve the key for
/// * `groups` — the full group hierarchy for inheritance resolution
///
/// Returns `None` if no key is configured or the connection is not SSH.
#[must_use]
pub fn get_ssh_key_path(connection: &Connection, groups: &[ConnectionGroup]) -> Option<PathBuf> {
    // Delegate to the inheritance resolver which handles:
    // 1. Connection-level File { path } → return path
    // 2. Agent with file-like comment → handled below as fallback
    // 3. Inherit / no config → walk group chain
    //
    // First try the inheritance resolver for File and Inherit cases
    if let Some(path) = crate::connection::ssh_inheritance::resolve_ssh_key_path(connection, groups)
    {
        return Some(path);
    }

    // Handle Agent key_source with file-like comment (not covered by inheritance resolver)
    let ssh = match &connection.protocol_config {
        crate::models::ProtocolConfig::Ssh(cfg) | crate::models::ProtocolConfig::Sftp(cfg) => cfg,
        _ => return None,
    };

    if let SshKeySource::Agent { comment, .. } = &ssh.key_source {
        let p = std::path::Path::new(comment);
        if comment.starts_with('/') || comment.starts_with('~') {
            if comment.starts_with('~') {
                return dirs::home_dir()
                    .map(|home| home.join(comment.strip_prefix("~/").unwrap_or(comment)));
            }
            return Some(p.to_path_buf());
        }
    }

    // Legacy key_path fallback (only when inheritance resolver returned None
    // and key_source is not Agent with file path)
    ssh.key_path
        .as_ref()
        .filter(|p| !p.as_os_str().is_empty())
        .cloned()
}

/// Checks whether ssh-agent is reachable.
///
/// True when the socket [`default_agent_socket`] resolves to exists.
#[must_use]
pub fn is_ssh_agent_available() -> bool {
    default_agent_socket().is_some_and(|sock| std::path::Path::new(&sock).exists())
}

/// Ensures an ssh-agent is running and returns its connection info.
///
/// On some desktop environments (notably KDE on openSUSE Tumbleweed)
/// ssh-agent is not started by default. This function:
///
/// 1. Checks if `SSH_AUTH_SOCK` is already set and the socket exists
/// 2. If not, starts `ssh-agent` and parses its output
/// 3. Returns [`SshAgentInfo`] so the caller can store it globally
///    via [`set_agent_info`]
///
/// The caller is responsible for calling [`set_agent_info`] with the
/// returned value. Child processes then receive the agent socket via
/// [`apply_agent_env`] or inherit it from the process environment.
///
/// # Returns
///
/// `Some(SshAgentInfo)` if an agent is available (either pre-existing
/// or freshly started), `None` if we failed to find or start one.
pub fn ensure_ssh_agent() -> Option<SshAgentInfo> {
    if let Ok(sock) = std::env::var("SSH_AUTH_SOCK")
        && !sock.is_empty()
        && std::path::Path::new(&sock).exists()
    {
        tracing::debug!(%sock, "ssh-agent already available");
        let pid = std::env::var("SSH_AGENT_PID").ok();
        return Some(SshAgentInfo {
            socket_path: sock,
            pid,
        });
    }

    tracing::info!("SSH_AUTH_SOCK not set or socket missing; starting ssh-agent");

    // In Flatpak, ~/.ssh is mounted read-only so ssh-agent cannot create its
    // socket there. Use `-a <path>` to place the socket in a writable directory.
    let explicit_socket = if crate::flatpak::is_flatpak() {
        let dir = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".to_string());
        let path = format!("{dir}/rustconn-ssh-agent.sock");
        // Remove stale socket from a previous run
        let _ = std::fs::remove_file(&path);
        tracing::debug!(%path, "Using explicit ssh-agent socket path (Flatpak)");
        Some(path)
    } else {
        None
    };

    let mut cmd = std::process::Command::new("ssh-agent");
    if let Some(ref sock_path) = explicit_socket {
        cmd.arg("-a").arg(sock_path);
    }
    cmd.arg("-s");

    // Bounded: this runs at startup, before the main window, so an
    // `ssh-agent` that never exits must not hold the whole program.
    let output = match crate::ssh_agent::run_agent_command(
        cmd,
        crate::ssh_agent::AGENT_COMMAND_TIMEOUT,
        "ssh-agent -s",
    ) {
        Ok(Some(o)) => o,
        Ok(None) => {
            tracing::warn!(
                timeout_s = crate::ssh_agent::AGENT_COMMAND_TIMEOUT.as_secs(),
                "ssh-agent did not finish in time; killed it"
            );
            return None;
        }
        Err(e) => {
            tracing::warn!(?e, "Failed to run ssh-agent");
            return None;
        }
    };

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        tracing::warn!(
            %stderr,
            "ssh-agent exited with non-zero status"
        );
        return None;
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut sock = None;
    let mut pid = None;

    for line in stdout.lines() {
        if let Some(val) = line
            .strip_prefix("SSH_AUTH_SOCK=")
            .and_then(|s| s.split(';').next())
        {
            sock = Some(val.to_string());
        }
        if let Some(val) = line
            .strip_prefix("SSH_AGENT_PID=")
            .and_then(|s| s.split(';').next())
        {
            pid = Some(val.to_string());
        }
    }

    let Some(sock_val) = sock else {
        tracing::warn!(
            %stdout,
            "Could not parse SSH_AUTH_SOCK from ssh-agent output"
        );
        return None;
    };

    tracing::info!(
        %sock_val,
        pid = pid.as_deref().unwrap_or("unknown"),
        "Started ssh-agent"
    );

    Some(SshAgentInfo {
        socket_path: sock_val,
        pid,
    })
}

/// The agent socket SFTP, mc, tunnels and an SSH session without a
/// per-connection agent socket use: [`resolve_ssh_agent_socket`] with no
/// connection socket. `None` when no agent is known.
#[must_use]
pub fn default_agent_socket() -> Option<String> {
    resolve_ssh_agent_socket(None, None)
}

/// Loads one SSH private key into the ssh-agent that SFTP and mc will use, the
/// add path the GUI's launchers and the CLI share (A3).
///
/// The agent is the one a child spawned through [`apply_agent_env`] reaches,
/// from [`resolve_ssh_agent_socket`] with the connection's own `agent_socket`.
/// That socket is resolved once and used for the whole add,
/// through [`crate::ssh_agent::SshAgentManager::add_own_key`]: asking the agent
/// which keys it holds, the `ssh-add -t 43200`
/// ([`crate::ssh_agent::OWN_KEY_LIFETIME`]) and recording the key when its own
/// file carries its public blob, which the GUI removes again on exit, screen
/// lock and suspend ([`crate::ssh_agent::evict_own_keys`]). The CLI removes it
/// once a `--cli` or `--mc` session's child exits; for the detached file
/// manager it launches, the lifetime alone bounds the key. A key the agent already
/// holds is left as it is, because it may be the user's, and when that cannot
/// be told the key is not added. The `ssh-add` has no stdin, no host
/// `SSH_ASKPASS` (it may name a helper absent in the Flatpak sandbox) and
/// `SSH_ASKPASS_REQUIRE=never`, so no passphrase prompt opens, and it is
/// bounded to 30 s.
///
/// The caller decides what a failure means, so this returns the reason rather
/// than a bool: a path that shows the user a message needs it, and a path
/// that only logs can ignore it. The text is untranslated English; a GUI
/// caller translates its own message.
///
/// # Errors
///
/// Returns [`IdentityLoadError::Unverified`] when the agent's answer cannot
/// settle whether it already holds this key (the key was left out, but the
/// agent may hold it). Returns [`IdentityLoadError::Failed`] with the trimmed
/// `ssh-add` stderr when the agent rejects the key, or a message when no
/// agent socket is known, the agent cannot be asked which keys it holds, or
/// `ssh-add` could not be run or did not finish in time.
pub fn ensure_identity_loaded(
    key_path: &std::path::Path,
    agent_socket: Option<&str>,
) -> Result<(), IdentityLoadError> {
    let Some(socket) = resolve_ssh_agent_socket(agent_socket, None) else {
        tracing::warn!(
            ?key_path,
            "no SSH agent socket is known; not adding the key"
        );
        return Err(IdentityLoadError::Failed(
            "no SSH agent is running (SSH_AUTH_SOCK is not set)".to_owned(),
        ));
    };
    crate::ssh_agent::SshAgentManager::new(Some(socket))
        .add_own_key(key_path)
        .map_err(|e| {
            tracing::warn!(?key_path, error = %e, "could not add the SSH key to the agent");
            IdentityLoadError::from(e)
        })
}

/// Why [`ensure_identity_loaded`] did not put the key in the agent. The text
/// is untranslated English.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum IdentityLoadError {
    /// RustConn could not tell whether the agent already holds the key, so it
    /// left the agent alone. The agent may hold it anyway: a launch that
    /// needs the key can go ahead with a warning.
    #[error("{0}")]
    Unverified(String),
    /// The key is not in the agent through RustConn: no agent, the agent
    /// could not be asked, or `ssh-add` failed or did not finish in time.
    #[error("{0}")]
    Failed(String),
}

impl From<crate::ssh_agent::AgentError> for IdentityLoadError {
    fn from(error: crate::ssh_agent::AgentError) -> Self {
        use crate::ssh_agent::AgentError;
        match error {
            AgentError::KeyPresenceUnknown(message) => Self::Unverified(message),
            AgentError::AddKeyFailed(message) => Self::Failed(message),
            other => Self::Failed(other.to_string()),
        }
    }
}

/// Ensures the connection's SSH key is loaded in ssh-agent.
///
/// Resolves the key path through SSH inheritance and, when one is configured
/// and present, loads it via [`ensure_identity_loaded`]. This is the SFTP/mc
/// entry point (and the CLI's): neither mc nor a file manager can pass an
/// identity file directly, so the key must be in the agent first.
///
/// Returns `true` if the key was added or none is needed, `false` if `ssh-add`
/// failed. The bool form is kept for the existing callers; a caller that needs
/// the failure text calls [`ensure_identity_loaded`] directly.
pub fn ensure_key_in_agent(connection: &Connection, groups: &[ConnectionGroup]) -> bool {
    let Some(key_path) = get_ssh_key_path(connection, groups) else {
        // No key configured — ssh-agent may already have the
        // right key, or password auth is used. Proceed anyway.
        return true;
    };

    if !key_path.exists() {
        tracing::warn!(?key_path, "SSH key file not found, skipping ssh-add");
        return true; // Don't block SFTP — agent may have it
    }

    let agent_socket =
        crate::connection::ssh_inheritance::resolve_ssh_agent_socket(connection, groups);
    ensure_identity_loaded(&key_path, agent_socket.as_deref()).is_ok()
}

/// Returns the XDG Downloads directory path as a string.
///
/// Uses `$XDG_DOWNLOAD_DIR` (via `dirs::download_dir()`) with
/// fallback to `~/Downloads`. Creates the directory if it does
/// not exist.
#[must_use]
pub fn get_downloads_dir() -> String {
    let path = dirs::download_dir().unwrap_or_else(|| {
        dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("/tmp"))
            .join("Downloads")
    });
    if !path.exists() {
        let _ = std::fs::create_dir_all(&path);
    }
    path.to_string_lossy().into_owned()
}

/// Builds a Midnight Commander command to open an SFTP panel.
///
/// Returns `None` if the connection is not SSH.
///
/// Uses mc's shell VFS: `["mc", "-g", "<downloads>", "sh://user@host:port/~"]`.
/// Left panel shows the XDG Downloads directory, right panel the remote host.
/// Requires the SSH key to be loaded in ssh-agent beforehand.
///
/// The URI carries only user, host and port because that is all mc's `sh://`
/// syntax accepts. Everything else the connection configures — jump host,
/// identity file, `HostKeyAlias`, custom options — reaches the `ssh` that mc
/// spawns through [`crate::mc_ssh::prepare_mc_ssh_env`], which the caller must
/// apply to the mc process environment.
#[must_use]
pub fn build_mc_sftp_command(connection: &Connection) -> Option<Vec<String>> {
    if !matches!(
        connection.protocol_config,
        crate::models::ProtocolConfig::Ssh(_) | crate::models::ProtocolConfig::Sftp(_)
    ) {
        return None;
    }

    // Append /~ so mc opens the remote user's home directory
    // instead of the filesystem root.
    let host = bracket_host(&connection.host);
    let target = if let Some(ref user) = connection.username {
        if connection.port == 22 {
            format!("sh://{user}@{host}/~")
        } else {
            format!("sh://{user}@{host}:{}/~", connection.port)
        }
    } else if connection.port == 22 {
        format!("sh://{host}/~")
    } else {
        format!("sh://{host}:{}/~", connection.port)
    };

    let local_dir = get_downloads_dir();

    // In Flatpak, /app/bin/mc is a shell wrapper script that sources
    // mc-wrapper.sh for directory-change-on-exit. Use mc.bin (the real
    // binary) directly to avoid the extra shell layer — the wrapper's
    // directory-change-on-exit feature is irrelevant since mc runs in
    // a dedicated VTE tab, not the user's interactive shell.
    let mc_binary = if crate::flatpak::is_flatpak() {
        "/app/bin/mc.bin".to_string()
    } else {
        "mc".to_string()
    };

    // Return mc arguments directly (no sh -c wrapper) so VTE spawns
    // mc as the direct child of the PTY. This ensures mc receives
    // mouse events from VTE without a shell intercepting them.
    //
    // `-g` (--oldmouse) forces "normal tracking" mouse mode (X10/1000)
    // instead of SGR mode (1006). VTE 0.80 negotiates SGR mouse
    // encoding which mc's ncurses may not parse correctly, causing
    // raw escape sequences to leak as text artifacts. Normal tracking
    // mode is simpler and universally supported.
    Some(vec![mc_binary, "-g".to_string(), local_dir, target])
}

/// Programs "Open SFTP" falls back to on Linux, in the order they are tried.
///
/// Each entry is the executable, its display name and the arguments that go
/// before the URI. The arguments are also looked up by executable name for the
/// system default handler, whose `.desktop` entry usually lacks them (`dolphin %u`
/// would reuse a window, `caja %U` would draw the desktop).
///
/// FileZilla comes first: a dedicated client the user installed is the clearest
/// sign of what they want. The file managers follow, one per desktop: KDE,
/// GNOME, MATE, Cinnamon, Xfce (the last three browse `sftp://` through GVfs).
pub const LINUX_SFTP_CLIENTS: &[(&str, &str, &[&str])] = &[
    ("filezilla", "FileZilla", &[]),
    ("dolphin", "Dolphin", &["--new-window"]),
    ("nautilus", "Nautilus", &["--new-window"]),
    ("caja", "Caja", &["--no-desktop", "--browser"]),
    ("nemo", "Nemo", &[]),
    ("thunar", "Thunar", &[]),
];

/// Executables that register `sftp://` to stream media from, not to browse
/// files. As on macOS, such a default is not an SFTP client.
const SFTP_MEDIA_PLAYERS: &[&str] = &[
    "vlc",
    "mpv",
    "celluloid",
    "totem",
    "smplayer",
    "haruna",
    "parole",
];

/// The desktop's registered handler of `sftp://`: its display name and the
/// command line of its `.desktop` entry, already split into words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemSftpHandler {
    /// Display name of the app.
    pub name: String,
    /// Command line of its `.desktop` entry, split into words.
    pub argv: Vec<String>,
}

/// Where a [`LinuxSftpClient`] came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SftpClientSource {
    /// The app registered for `sftp://`.
    SystemDefault,
    /// None is registered (or it is not an SFTP client): the first of
    /// [`LINUX_SFTP_CLIENTS`] found on `PATH`.
    Fallback,
    /// A Flatpak: `xdg-open`, which goes through the portal to the host's handler.
    XdgOpen,
}

/// What "Open SFTP" starts on Linux, and what Settings shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinuxSftpClient {
    /// Display name of the app.
    pub name: String,
    /// The executable to spawn.
    pub program: PathBuf,
    /// Arguments that go before the URI.
    pub args: Vec<String>,
    /// Where the choice came from.
    pub source: SftpClientSource,
}

/// Picks the program "Open SFTP" starts on Linux. The one function behind both
/// the action and the Settings row, so the row shows what the action runs.
///
/// Inside a Flatpak GIO does not see the host's handlers, so `xdg-open` is used
/// without asking it. Otherwise the system default handler wins, started
/// directly (not through `xdg-open`, which on KDE may hand the URI to an
/// already running Dolphin without the ssh-agent socket); the table
/// [`LINUX_SFTP_CLIENTS`] only adds the arguments a known client needs and
/// serves as the fallback when no usable default is registered. `find` looks a
/// program up on `PATH`.
#[must_use]
pub fn resolve_linux_sftp_client(
    flatpak: bool,
    system_default: Option<SystemSftpHandler>,
    find: impl Fn(&str) -> Option<PathBuf>,
) -> Option<LinuxSftpClient> {
    if flatpak {
        return Some(LinuxSftpClient {
            name: "xdg-open".to_string(),
            program: PathBuf::from("xdg-open"),
            args: Vec::new(),
            source: SftpClientSource::XdgOpen,
        });
    }
    let known_args = |program: &std::path::Path| -> Vec<String> {
        let file = program.file_name().and_then(|f| f.to_str());
        LINUX_SFTP_CLIENTS
            .iter()
            .find(|(exe, _, _)| Some(*exe) == file)
            .map(|(_, _, args)| args.iter().map(|a| (*a).to_string()).collect())
            .unwrap_or_default()
    };
    let from_default = system_default.and_then(|handler| {
        // `%u`, `%U`, `%f`... and Flatpak's `@@u` markers are placeholders the
        // caller replaces with the URI; the URI is appended instead.
        let mut words = handler
            .argv
            .into_iter()
            .filter(|w| !(w.starts_with('%') || w.starts_with("@@")));
        let exe = words.next()?;
        let program = find(&exe)?;
        let file = program.file_name()?.to_str()?;
        if SFTP_MEDIA_PLAYERS.contains(&file) {
            return None;
        }
        let mut args: Vec<String> = words.collect();
        for extra in known_args(&program) {
            if !args.contains(&extra) {
                args.push(extra);
            }
        }
        Some(LinuxSftpClient {
            name: handler.name,
            program,
            args,
            source: SftpClientSource::SystemDefault,
        })
    });
    from_default.or_else(|| {
        LINUX_SFTP_CLIENTS.iter().find_map(|(exe, name, args)| {
            find(exe).map(|program| LinuxSftpClient {
                name: (*name).to_string(),
                program,
                args: args.iter().map(|a| (*a).to_string()).collect(),
                source: SftpClientSource::Fallback,
            })
        })
    })
}

// The Flatpak-only `ensure_flatpak_mc_ssh_wrapper` used to live here. It wrote a
// PATH-shadowing `ssh` wrapper that injected nothing but a writable
// `known_hosts`, which left every other SSH option — a jump host above all
// (issue #255) — unreachable from mc. `crate::mc_ssh` generalises the same trick:
// it generates a full `ssh_config` per session and applies on every platform.

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_ipv6_host_is_bracketed() {
        assert_eq!(
            build_sftp_uri(Some("u"), "2001:db8::1", 2222, None),
            "sftp://u@[2001:db8::1]:2222"
        );
        let mut conn = Connection::new_ssh("v6".to_string(), "2001:db8::1".to_string(), 22);
        conn.username = Some("u".to_string());
        let sftp = build_sftp_command(&conn, &[], &[], &crate::config::NetworkSettings::default())
            .unwrap();
        assert_eq!(sftp.last().map(String::as_str), Some("u@[2001:db8::1]"));
        let mc = build_mc_sftp_command(&conn).unwrap();
        assert_eq!(
            mc.last().map(String::as_str),
            Some("sh://u@[2001:db8::1]/~")
        );
    }

    #[test]
    fn gtk_thread_waits_for_agent_only_when_no_socket_is_known() {
        // Worker threads wait as before, whatever the environment holds.
        assert!(must_wait_for_agent(false, true));
        assert!(must_wait_for_agent(false, false));
        // The GTK thread uses the inherited socket instead of waiting.
        assert!(!must_wait_for_agent(true, true));
        assert!(must_wait_for_agent(true, false));
    }

    #[test]
    fn test_build_sftp_uri_with_user_default_port() {
        let uri = build_sftp_uri(Some("admin"), "server.example.com", 22, None);
        assert_eq!(uri, "sftp://admin@server.example.com");
    }

    #[test]
    fn test_build_sftp_uri_without_user() {
        let uri = build_sftp_uri(None, "10.0.0.1", 22, None);
        assert_eq!(uri, "sftp://10.0.0.1");
    }

    #[test]
    fn test_build_sftp_uri_custom_port() {
        let uri = build_sftp_uri(Some("root"), "host.local", 2222, None);
        assert_eq!(uri, "sftp://root@host.local:2222");
    }

    #[test]
    fn test_build_sftp_uri_with_path_appends_absolute() {
        // Relative and trailing-slash forms both normalise to one absolute path.
        assert_eq!(
            build_sftp_uri(Some("u"), "host", 22, Some("home/u")),
            "sftp://u@host/home/u"
        );
        assert_eq!(
            build_sftp_uri(Some("u"), "host", 2222, Some("/home/u/")),
            "sftp://u@host:2222/home/u"
        );
    }

    #[test]
    fn test_build_sftp_uri_empty_path_is_ignored() {
        assert_eq!(
            build_sftp_uri(Some("u"), "host", 22, Some("   ")),
            "sftp://u@host"
        );
    }

    #[test]
    fn test_build_sftp_uri_encodes_user_and_path() {
        // A UPN-style user must not move the host boundary.
        assert_eq!(
            build_sftp_uri(Some("user@corp.example"), "host", 22, None),
            "sftp://user%40corp.example@host"
        );
        assert_eq!(
            build_sftp_uri(Some("DOM\\user"), "host", 22, None),
            "sftp://DOM%5Cuser@host"
        );
        // `#`, `?` and `%` end a path or break the URI unless encoded; a space
        // and non-ASCII text are encoded per UTF-8 byte; `/` stays.
        assert_eq!(
            build_sftp_uri(
                Some("u"),
                "host",
                22,
                Some("/srv/a#1/b?c/50%/john doe/\u{e4}")
            ),
            "sftp://u@host/srv/a%231/b%3Fc/50%25/john%20doe/%C3%A4"
        );
        // A Windows drive path keeps its slashes; the colon is encoded.
        assert_eq!(
            build_sftp_uri(None, "host", 22, Some("/C:/Users/John Doe")),
            "sftp://host/C%3A/Users/John%20Doe"
        );
    }
    #[test]
    fn test_normalize_remote_path() {
        assert_eq!(normalize_remote_path(None), None);
        assert_eq!(normalize_remote_path(Some("")), None);
        assert_eq!(normalize_remote_path(Some("/")), Some("/".to_string()));
        assert_eq!(
            normalize_remote_path(Some("var/www")),
            Some("/var/www".to_string())
        );
    }

    #[test]
    fn test_build_sftp_uri_from_connection_uses_remote_path() {
        use crate::models::ProtocolConfig;
        let mut conn = Connection::new_ssh("Test".to_string(), "host".to_string(), 22);
        conn.username = Some("u".to_string());
        if let ProtocolConfig::Ssh(cfg) = &mut conn.protocol_config {
            cfg.remote_path = Some("/var/www/vhosts/example".to_string());
        }
        assert_eq!(
            build_sftp_uri_from_connection(&conn).unwrap(),
            "sftp://u@host/var/www/vhosts/example"
        );
    }

    #[test]
    fn test_build_sftp_command_default_port() {
        let mut conn =
            Connection::new_ssh("Test".to_string(), "server.example.com".to_string(), 22);
        conn.username = Some("admin".to_string());

        let cmd = build_sftp_command(&conn, &[], &[], &crate::config::NetworkSettings::default())
            .unwrap();
        assert_eq!(cmd, vec!["sftp", "admin@server.example.com"]);
    }

    #[test]
    fn test_build_sftp_command_custom_port() {
        let mut conn = Connection::new_ssh("Test".to_string(), "host.local".to_string(), 2222);
        conn.username = Some("root".to_string());

        let cmd = build_sftp_command(&conn, &[], &[], &crate::config::NetworkSettings::default())
            .unwrap();
        assert_eq!(cmd, vec!["sftp", "-P", "2222", "root@host.local"]);
    }

    #[test]
    fn test_build_sftp_command_non_ssh() {
        let conn = Connection::new_rdp("Test".to_string(), "server.example.com".to_string(), 3389);
        assert!(
            build_sftp_command(&conn, &[], &[], &crate::config::NetworkSettings::default())
                .is_none()
        );
    }

    #[test]
    fn test_build_sftp_command_includes_referenced_jump_host() {
        // A jump host chosen in the connection editor is stored as a reference,
        // not as a `proxy_jump` string; `sftp` used to miss it entirely.
        let mut bastion =
            Connection::new_ssh("Bastion".to_string(), "jump.example.com".to_string(), 22);
        bastion.username = Some("ops".to_string());

        let mut conn =
            Connection::new_ssh("Test".to_string(), "target.example.com".to_string(), 22);
        conn.username = Some("me".to_string());
        if let crate::models::ProtocolConfig::Ssh(ref mut cfg) = conn.protocol_config {
            cfg.jump_host_id = Some(bastion.id);
        }

        let cmd = build_sftp_command(
            &conn,
            std::slice::from_ref(&bastion),
            &[],
            &crate::config::NetworkSettings::default(),
        )
        .unwrap();
        assert_eq!(
            cmd,
            vec![
                "sftp",
                "-J",
                "ops@jump.example.com",
                "me@target.example.com"
            ]
        );
    }

    #[test]
    fn test_build_sftp_uri_from_ssh_connection() {
        let mut conn =
            Connection::new_ssh("Test".to_string(), "server.example.com".to_string(), 22);
        conn.username = Some("admin".to_string());

        let uri = build_sftp_uri_from_connection(&conn).unwrap();
        assert_eq!(uri, "sftp://admin@server.example.com");
    }

    #[test]
    fn test_build_sftp_uri_from_non_ssh() {
        let conn = Connection::new_rdp("Test".to_string(), "server.example.com".to_string(), 3389);
        assert!(build_sftp_uri_from_connection(&conn).is_none());
    }

    #[test]
    fn test_build_mc_sftp_command_default_port() {
        let mut conn =
            Connection::new_ssh("Test".to_string(), "server.example.com".to_string(), 22);
        conn.username = Some("admin".to_string());

        let cmd = build_mc_sftp_command(&conn).unwrap();
        // Direct argv: ["mc", "-g", <downloads>, "sh://user@host/~"]
        assert_eq!(cmd.len(), 4);
        assert_eq!(cmd[0], "mc");
        assert_eq!(cmd[1], "-g");
        assert_eq!(cmd[3], "sh://admin@server.example.com/~");
    }

    #[test]
    fn test_build_mc_sftp_command_custom_port() {
        let mut conn = Connection::new_ssh("Test".to_string(), "host.local".to_string(), 2222);
        conn.username = Some("root".to_string());

        let cmd = build_mc_sftp_command(&conn).unwrap();
        assert_eq!(cmd.len(), 4);
        assert_eq!(cmd[0], "mc");
        assert_eq!(cmd[1], "-g");
        assert_eq!(cmd[3], "sh://root@host.local:2222/~");
    }

    #[test]
    fn test_build_mc_sftp_command_non_ssh() {
        let conn = Connection::new_rdp("Test".to_string(), "server.example.com".to_string(), 3389);
        assert!(build_mc_sftp_command(&conn).is_none());
    }

    // --- Task 2.4: validate_socket_path tests ---

    #[test]
    fn test_validate_socket_path_empty() {
        assert_eq!(validate_socket_path(""), SocketPathValidation::Empty);
    }

    #[test]
    fn test_validate_socket_path_not_absolute() {
        assert_eq!(
            validate_socket_path("relative/path"),
            SocketPathValidation::NotAbsolute
        );
    }

    #[test]
    fn test_validate_socket_path_not_found() {
        assert_eq!(
            validate_socket_path("/nonexistent/socket.sock"),
            SocketPathValidation::NotFound
        );
    }

    // --- Task 2.5: resolve_ssh_agent_socket tests ---

    #[test]
    fn test_resolve_per_connection_wins() {
        let result = resolve_ssh_agent_socket(Some("/per/conn.sock"), Some("/global.sock"));
        assert_eq!(result, Some("/per/conn.sock".to_string()));
    }

    #[test]
    fn test_resolve_global_when_no_per_connection() {
        let result = resolve_ssh_agent_socket(None, Some("/global.sock"));
        assert_eq!(result, Some("/global.sock".to_string()));
    }

    #[test]
    fn test_resolve_empty_per_connection_falls_through() {
        let result = resolve_ssh_agent_socket(Some(""), Some("/global.sock"));
        assert_eq!(result, Some("/global.sock".to_string()));
    }

    #[test]
    fn test_resolve_empty_strings_treated_as_none() {
        // Both empty — should fall through to OnceLock or None
        let result = resolve_ssh_agent_socket(Some(""), Some(""));
        // OnceLock may or may not be set in test env; just verify
        // empty strings don't produce a result themselves
        if let Some(ref path) = result {
            // If we got something, it must be from OnceLock (non-empty)
            assert!(!path.is_empty());
        }
    }

    #[test]
    fn test_resolve_all_none_without_oncelock() {
        // When OnceLock is not set and no overrides, result depends on
        // whether AGENT_INFO was set by another test. We verify the
        // function doesn't panic and returns a consistent result.
        let result = resolve_ssh_agent_socket(None, None);
        // Result is either None (no OnceLock) or Some(path) from OnceLock
        if let Some(ref path) = result {
            assert!(!path.is_empty());
        }
    }

    #[test]
    fn test_resolve_per_connection_overrides_everything() {
        // Per-connection should win regardless of global
        let result =
            resolve_ssh_agent_socket(Some("/custom/agent.sock"), Some("/global/agent.sock"));
        assert_eq!(result, Some("/custom/agent.sock".to_string()));
    }

    #[test]
    fn test_resolve_empty_global_falls_through() {
        let result = resolve_ssh_agent_socket(None, Some(""));
        // Empty global should be treated as None, falling through to OnceLock
        if let Some(ref path) = result {
            assert!(!path.is_empty());
        }
    }

    // ── A3: ensure_key_in_agent invariants kept during ssh-add consolidation ──

    /// "Cannot tell" stays its own outcome, so the mc launcher can warn and
    /// go on instead of refusing.
    #[test]
    fn a_key_presence_rustconn_cannot_tell_is_unverified_not_failed() {
        use crate::ssh_agent::AgentError;
        assert_eq!(
            IdentityLoadError::from(AgentError::KeyPresenceUnknown("why".to_owned())),
            IdentityLoadError::Unverified("why".to_owned())
        );
        assert_eq!(
            IdentityLoadError::from(AgentError::AddKeyFailed("bad key".to_owned())),
            IdentityLoadError::Failed("bad key".to_owned())
        );
        assert!(matches!(
            IdentityLoadError::from(AgentError::NotRunning),
            IdentityLoadError::Failed(_)
        ));
    }

    #[test]
    fn ensure_key_in_agent_proceeds_when_no_key_is_configured() {
        // SHALL CONTINUE TO: a connection with no SSH key must not block the
        // SFTP/mc launch — the agent may already hold the right key, or
        // password auth is used. No `ssh-add` runs.
        let conn = Connection::new_ssh("Test".to_string(), "host".to_string(), 22);
        assert!(ensure_key_in_agent(&conn, &[]));
    }

    #[test]
    fn ensure_key_in_agent_proceeds_when_key_file_is_absent() {
        // SHALL CONTINUE TO: a configured key whose file does not exist must
        // not block the launch (the agent may still have it loaded).
        let mut conn = Connection::new_ssh("Test".to_string(), "host".to_string(), 22);
        if let crate::models::ProtocolConfig::Ssh(ref mut cfg) = conn.protocol_config {
            cfg.key_source = crate::models::SshKeySource::File {
                path: PathBuf::from("/nonexistent/rustconn-test-key-does-not-exist"),
            };
        }
        assert!(ensure_key_in_agent(&conn, &[]));
    }

    // --- F-01: one resolution function for every ssh launch ---

    #[test]
    fn pick_follows_the_documented_precedence() {
        let pick = pick_agent_socket;
        assert_eq!(
            pick(Some("/c"), Some("/g"), Some("/d"), Some("/e")),
            Some("/c".into())
        );
        assert_eq!(
            pick(None, Some("/g"), Some("/d"), Some("/e")),
            Some("/g".into())
        );
        assert_eq!(pick(None, None, Some("/d"), Some("/e")), Some("/d".into()));
        assert_eq!(pick(None, None, None, Some("/e")), Some("/e".into()));
        assert_eq!(pick(None, None, None, None), None);
    }

    #[test]
    fn pick_treats_empty_and_blank_values_as_unset() {
        assert_eq!(
            pick_agent_socket(Some(""), Some("  "), Some(""), Some("/e")),
            Some("/e".into())
        );
        assert_eq!(pick_agent_socket(Some(" "), None, None, Some("")), None);
    }

    #[test]
    fn pick_trims_and_keeps_a_relative_path_for_the_validator_to_report() {
        assert_eq!(
            pick_agent_socket(
                Some(
                    "  /a.sock 
"
                ),
                None,
                None,
                None
            ),
            Some("/a.sock".into())
        );
        assert_eq!(
            pick_agent_socket(Some("rel/agent"), Some("/g"), None, None),
            Some("rel/agent".into())
        );
    }

    #[test]
    fn tilde_expands_only_as_a_leading_home_reference() {
        let n = |raw| normalize_socket_path_with(raw, Some("/home/me"));
        assert_eq!(n("~/a.sock"), Some("/home/me/a.sock".into()));
        assert_eq!(n("~"), Some("/home/me".into()));
        assert_eq!(n("~other/a"), Some("~other/a".into()));
        assert_eq!(n("/x/~/a"), Some("/x/~/a".into()));
        assert_eq!(n(""), None);
        assert_eq!(
            normalize_socket_path_with("~/a", Some("/home/me/")),
            Some("/home/me/a".into())
        );
        assert_eq!(normalize_socket_path_with("~/a", None), Some("~/a".into()));
    }

    #[test]
    fn an_explicit_global_override_wins_over_detected_and_env_but_not_the_connection() {
        assert_eq!(
            resolve_ssh_agent_socket(Some("/c.sock"), Some("/g.sock")),
            Some("/c.sock".into())
        );
        assert_eq!(
            resolve_ssh_agent_socket(None, Some("/g.sock")),
            Some("/g.sock".into())
        );
    }

    #[cfg(unix)]
    mod validation {
        use super::*;
        use std::os::unix::net::UnixListener;

        fn socket_in(dir: &std::path::Path) -> String {
            let path = dir.join("agent.sock");
            // The listener is leaked on purpose: the file must outlive the call.
            std::mem::forget(UnixListener::bind(&path).unwrap());
            path.to_str().unwrap().to_owned()
        }

        #[test]
        fn a_socket_owned_by_the_user_is_valid() {
            let dir = tempfile::tempdir().unwrap();
            assert_eq!(
                validate_socket_path(&socket_in(dir.path())),
                SocketPathValidation::Valid
            );
        }

        #[test]
        fn surrounding_whitespace_is_ignored() {
            let dir = tempfile::tempdir().unwrap();
            let padded = format!("  {}\n", socket_in(dir.path()));
            assert_eq!(validate_socket_path(&padded), SocketPathValidation::Valid);
        }

        #[test]
        fn a_regular_file_is_not_a_socket() {
            let dir = tempfile::tempdir().unwrap();
            let file = dir.path().join("agent.sock");
            std::fs::write(&file, b"").unwrap();
            assert_eq!(
                validate_socket_path(file.to_str().unwrap()),
                SocketPathValidation::NotSocket
            );
        }

        #[test]
        fn a_directory_is_not_a_socket() {
            let dir = tempfile::tempdir().unwrap();
            assert_eq!(
                validate_socket_path(dir.path().to_str().unwrap()),
                SocketPathValidation::NotSocket
            );
        }

        #[test]
        fn a_socket_of_another_user_is_not_owned() {
            let dir = tempfile::tempdir().unwrap();
            let path = socket_in(dir.path());
            let me = nix::unistd::getuid().as_raw();
            assert_eq!(
                validate_socket_path_as(&path, Some(me.wrapping_add(1))),
                SocketPathValidation::NotOwned
            );
            assert_eq!(
                validate_socket_path_as(&path, None),
                SocketPathValidation::Valid
            );
        }

        #[test]
        fn a_missing_file_and_a_relative_path_are_reported_apart() {
            assert_eq!(
                validate_socket_path("/nonexistent/rc/agent.sock"),
                SocketPathValidation::NotFound
            );
            assert_eq!(
                validate_socket_path("agent.sock"),
                SocketPathValidation::NotAbsolute
            );
            assert_eq!(validate_socket_path(""), SocketPathValidation::Empty);
            assert_eq!(validate_socket_path("   "), SocketPathValidation::Empty);
        }
    }
    mod linux_sftp_client {
        use super::super::*;
        use std::path::PathBuf;

        fn only(names: &'static [&'static str]) -> impl Fn(&str) -> Option<PathBuf> {
            move |binary: &str| {
                names
                    .contains(&binary)
                    .then(|| PathBuf::from("/usr/bin").join(binary))
            }
        }

        fn handler(name: &str, argv: &[&str]) -> Option<SystemSftpHandler> {
            Some(SystemSftpHandler {
                name: name.to_string(),
                argv: argv.iter().map(|w| (*w).to_string()).collect(),
            })
        }

        #[test]
        fn the_system_default_wins_over_the_table() {
            let got = resolve_linux_sftp_client(
                false,
                handler("FileZilla", &["filezilla", "%U"]),
                only(&["filezilla", "dolphin"]),
            )
            .unwrap();
            assert_eq!(got.source, SftpClientSource::SystemDefault);
            assert_eq!(got.name, "FileZilla");
            assert_eq!(got.program, PathBuf::from("/usr/bin/filezilla"));
            assert!(got.args.is_empty());
        }

        #[test]
        fn a_known_default_gets_its_extra_arguments_once() {
            let got = resolve_linux_sftp_client(
                false,
                handler("Files", &["nautilus", "--new-window", "%U"]),
                only(&["nautilus"]),
            )
            .unwrap();
            assert_eq!(got.args, ["--new-window"]);
            let got =
                resolve_linux_sftp_client(false, handler("Caja", &["caja", "%U"]), only(&["caja"]))
                    .unwrap();
            assert_eq!(got.args, ["--no-desktop", "--browser"]);
        }

        #[test]
        fn an_unknown_default_keeps_its_own_arguments() {
            let got = resolve_linux_sftp_client(
                false,
                handler("Cyberduck", &["cyberduck", "--open", "%u"]),
                only(&["cyberduck"]),
            )
            .unwrap();
            assert_eq!(got.args, ["--open"]);
        }

        #[test]
        fn no_default_falls_back_to_the_table_in_order() {
            let pick = |names| {
                resolve_linux_sftp_client(false, None, only(names)).map(|c| (c.name, c.source))
            };
            assert_eq!(
                pick(&["caja", "filezilla"]),
                Some(("FileZilla".into(), SftpClientSource::Fallback))
            );
            assert_eq!(pick(&["nautilus", "dolphin"]).unwrap().0, "Dolphin");
            let caja = resolve_linux_sftp_client(false, None, only(&["caja"])).unwrap();
            assert_eq!(caja.args, ["--no-desktop", "--browser"]);
            assert_eq!(pick(&[]), None);
        }

        #[test]
        fn a_default_that_is_missing_or_a_media_player_falls_back() {
            // Registered but not installed on PATH.
            let got = resolve_linux_sftp_client(
                false,
                handler("Gone", &["gone-app", "%u"]),
                only(&["thunar"]),
            )
            .unwrap();
            assert_eq!(
                (got.name.as_str(), got.source),
                ("Thunar", SftpClientSource::Fallback)
            );
            // VLC registers sftp:// for streaming.
            let got = resolve_linux_sftp_client(
                false,
                handler("VLC", &["vlc", "--started-from-file", "%U"]),
                only(&["vlc", "nemo"]),
            )
            .unwrap();
            assert_eq!(got.name, "Nemo");
            assert_eq!(
                resolve_linux_sftp_client(false, handler("VLC", &["vlc", "%U"]), only(&["vlc"])),
                None
            );
        }

        #[test]
        fn a_flatpak_always_uses_xdg_open() {
            let got = resolve_linux_sftp_client(true, None, only(&[])).unwrap();
            assert_eq!(got.source, SftpClientSource::XdgOpen);
            assert_eq!(got.program, PathBuf::from("xdg-open"));
        }
    }
}
