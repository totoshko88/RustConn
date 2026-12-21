//! SSH command execution for monitoring
//!
//! Runs monitoring commands on remote hosts via `ssh` with `SSH_ASKPASS`
//! for password-authenticated connections. This uses a separate SSH process
//! (not the VTE terminal session) to avoid interfering with the user's
//! interactive shell.
//!
//! Password authentication uses the `SSH_ASKPASS` mechanism instead of
//! `sshpass`: a temporary script reads the password from an owner-only file
//! whose path is passed in the environment, and `SSH_ASKPASS_REQUIRE=force`
//! tells OpenSSH to use it even without a TTY. The password value never enters
//! the SSH process environment. This eliminates the `sshpass` external
//! dependency.

use std::sync::Arc;
use std::time::Duration;

use futures::stream::StreamExt;
use secrecy::SecretString;
use tokio::process::Command;

/// Default timeout for SSH monitoring commands (seconds)
const SSH_EXEC_TIMEOUT_SECS: u64 = 10;

/// Directory that holds RustConn's SSH ControlMaster sockets.
///
/// Prefers `XDG_RUNTIME_DIR` (tmpfs, user-private, short path). On macOS the
/// fallback is `/tmp` rather than `$TMPDIR`: the latter is ~52 chars under
/// `/var/folders/...`, which alone eats half of the 104-byte socket path limit.
fn control_socket_dir() -> String {
    std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| {
        if cfg!(target_os = "macos") {
            "/tmp".to_string()
        } else {
            std::env::temp_dir().to_string_lossy().to_string()
        }
    })
}

/// Usable length of `sockaddr_un.sun_path`: 104 bytes on macOS, 108 on Linux,
/// minus the NUL terminator. The smaller value keeps paths portable.
const SOCKET_PATH_MAX: usize = 103;

/// Extra bytes OpenSSH appends while the multiplex master is being created.
///
/// `muxserver_listen()` binds `"{ControlPath}.{16 random chars}"` first and
/// only then renames it into place, so the path that actually reaches
/// `bind()` is a dot plus 16 characters longer than what we pass in.
const MUX_TEMP_SUFFIX_LEN: usize = 17;

/// Budget reserved for the `%r` (remote username) expansion.
///
/// SSH expands `%r` itself, so the length of the real username is unknown here
/// and a fixed budget is the only defence. Linux caps local usernames at 32
/// chars, cloud/IdP setups hand out UUIDs (36) and Entra ID hands out UPNs, so
/// the budget covers 48.
///
/// Raising it further is not free: the whole path must fit
/// [`SOCKET_PATH_MAX`], so a larger reserve pushes more hosts from the readable
/// form onto the digest form and eventually out of `XDG_RUNTIME_DIR` into
/// `/tmp` — where the socket is no longer user-private and the cleanup helpers
/// (which scan [`control_socket_dir`]) would stop finding it. 48 keeps the
/// digest form comfortably inside a runtime directory of up to 21 chars.
const USERNAME_RESERVE: usize = 48;

/// Length of the digest used when the readable form does not fit.
///
/// 12 hex chars = 48 bits of SHA-256: collision-free in practice for the
/// handful of hosts a single user connects to.
const HOST_DIGEST_LEN: usize = 12;

/// Worst-case length of a `ControlPath` template once SSH is done with it.
///
/// `%r` (2 chars) becomes a username of up to [`USERNAME_RESERVE`] chars, and
/// the master adds [`MUX_TEMP_SUFFIX_LEN`] bytes before renaming.
fn expanded_path_len(template: &str) -> usize {
    template.len() - "%r".len() + USERNAME_RESERVE + MUX_TEMP_SUFFIX_LEN
}

/// Returns a short, stable digest of `host:port` for use in a socket name.
///
/// Hostnames are hashed rather than truncated: two hosts sharing a long
/// prefix (`<uuid>-a.example.com` / `<uuid>-b.example.com`) must never end up
/// multiplexing over the same master connection.
fn host_digest(host: &str, port: u16) -> String {
    let key = format!("{host}\u{0}{port}");
    let digest = ring::digest::digest(&ring::digest::SHA256, key.as_bytes());
    let mut hex = hex::encode(digest.as_ref());
    hex.truncate(HOST_DIGEST_LEN);
    hex
}

/// Returns the SSH `ControlPath` for a given host/port combination.
///
/// This path is shared between the main VTE terminal SSH connection and the
/// monitoring SSH process. By using the same `ControlPath`, monitoring can
/// multiplex over the already-authenticated master connection, avoiding a
/// second key/passphrase prompt.
///
/// The result is guaranteed to stay within the Unix domain socket path limit
/// even after SSH expands `%r` and appends its temporary master suffix. Hosts
/// whose readable form would overflow are identified by a digest instead
/// (issue #239).
#[must_use]
pub fn ssh_control_path(host: &str, port: u16) -> String {
    control_path_in(&control_socket_dir(), host, port)
}

/// Builds the `ControlPath` template inside `dir` (see [`ssh_control_path`]).
fn control_path_in(dir: &str, host: &str, port: u16) -> String {
    // Preferred, human-readable form: {dir}/rc-{host}-{port}-%r
    let readable = format!("{dir}/rc-{host}-{port}-%r");
    if expanded_path_len(&readable) <= SOCKET_PATH_MAX {
        return readable;
    }

    // Too long — fall back to a digest of host+port (also covers the port,
    // so it can be dropped from the name).
    let digest = host_digest(host, port);
    let hashed = format!("{dir}/rc-{digest}-%r");
    if expanded_path_len(&hashed) <= SOCKET_PATH_MAX {
        return hashed;
    }

    // Even the digest form does not fit, so the directory itself is the
    // problem (an unusually long XDG_RUNTIME_DIR). /tmp is the last resort.
    let fallback = format!("/tmp/rc-{digest}-%r");
    tracing::warn!(
        %dir,
        %fallback,
        "Runtime directory too long for an SSH ControlMaster socket, using /tmp"
    );
    fallback
}

/// Reports whether a ControlMaster socket for `host:port` is already present.
///
/// Used as a connect-time fast path (P4): when the master socket is already
/// there, a new SSH session multiplexes over it, so the pre-connect port check
/// is redundant (the TCP connection is already up) and no target-password
/// askpass file need be written (the master is already authenticated).
///
/// `ControlPath` contains `%r` (the remote user), which OpenSSH expands at
/// runtime, so the exact file name is not known here — this matches any socket
/// file sharing the path's prefix. It additionally requires the match to be a
/// Unix **socket**, not a stale regular file, so a leftover non-socket does not
/// trigger the fast path. It does **not** run `ssh -O check`: that would spawn
/// the very process the fast path exists to avoid, and a socket that is present
/// but dead is simply re-established by OpenSSH's own `ControlMaster=auto`
/// fallback — the only cost of a false positive is a skipped port check, which
/// `bypasses_direct_probe` connections already skip safely.
#[must_use]
pub fn control_socket_present(host: &str, port: u16) -> bool {
    let control_path = ssh_control_path(host, port);
    let prefix = control_path.replace("-%r", "-");
    socket_with_prefix_exists(&prefix)
}

/// Like [`glob_socket_exists`] but requires the match to be a Unix socket.
fn socket_with_prefix_exists(prefix: &str) -> bool {
    let Some(dir) = std::path::Path::new(prefix).parent() else {
        return false;
    };
    let Some(file_prefix) = std::path::Path::new(prefix).file_name() else {
        return false;
    };
    let file_prefix_str = file_prefix.to_string_lossy();

    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };

    entries.filter_map(Result::ok).any(|entry| {
        if !entry
            .file_name()
            .to_string_lossy()
            .starts_with(file_prefix_str.as_ref())
        {
            return false;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::FileTypeExt as _;
            entry.file_type().map(|ft| ft.is_socket()).unwrap_or(false)
        }
        #[cfg(not(unix))]
        {
            true
        }
    })
}

/// Checks if any file exists with the given prefix (for socket detection).
///
/// SSH expands `%r` in `ControlPath` to the remote username, so we can't
/// predict the exact filename. Instead we check if any file starting with
/// the prefix (everything before `-%r`) exists in the directory.
fn glob_socket_exists(prefix: &str) -> bool {
    let Some(dir) = std::path::Path::new(prefix).parent() else {
        return false;
    };
    let Some(file_prefix) = std::path::Path::new(prefix).file_name() else {
        return false;
    };
    let file_prefix_str = file_prefix.to_string_lossy();

    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };

    entries.filter_map(Result::ok).any(|entry| {
        entry
            .file_name()
            .to_string_lossy()
            .starts_with(file_prefix_str.as_ref())
    })
}

/// Closes the SSH ControlMaster socket for a given host/port.
///
/// Sends `ssh -O exit` to gracefully terminate the master connection.
/// Called when the last session to a host is closed or on application exit.
/// Errors are logged but not propagated (best-effort cleanup).
pub async fn close_control_socket(host: &str, port: u16, username: Option<&str>) {
    let control_path = ssh_control_path(host, port);

    let mut cmd = Command::new("ssh");
    cmd.arg("-O").arg("exit");
    cmd.arg("-o").arg(format!("ControlPath={control_path}"));

    if port != 22 {
        cmd.arg("-p").arg(port.to_string());
    }

    let destination = if let Some(user) = username {
        format!("{user}@{host}")
    } else {
        host.to_string()
    };
    cmd.arg(&destination);

    cmd.stdout(std::process::Stdio::null());
    cmd.stderr(std::process::Stdio::null());

    match tokio::time::timeout(Duration::from_secs(3), cmd.output()).await {
        Ok(Ok(output)) => {
            if output.status.success() {
                tracing::debug!(%host, port, "ControlMaster socket closed");
            } else {
                tracing::debug!(%host, port, "ControlMaster socket already closed or not found");
            }
        }
        Ok(Err(e)) => {
            tracing::debug!(%host, port, error = %e, "Failed to close ControlMaster socket");
        }
        Err(_) => {
            tracing::debug!(%host, port, "Timeout closing ControlMaster socket");
        }
    }
}

/// Finds and closes all RustConn SSH ControlMaster sockets.
///
/// Scans the runtime directory (`XDG_RUNTIME_DIR` or system temp) for socket
/// files matching the `rc-*` naming pattern and sends `ssh -O exit` to each.
/// This is called on application exit to ensure no stale sockets linger,
/// regardless of session state (which may already be `Terminated` by the time
/// the GTK shutdown handler runs).
///
/// Errors are logged but not propagated (best-effort cleanup).
pub async fn close_all_control_sockets() {
    let dir = control_socket_dir();

    let Ok(entries) = std::fs::read_dir(&dir) else {
        tracing::debug!(dir, "Cannot read runtime directory for socket cleanup");
        return;
    };

    let socket_files: Vec<_> = entries
        .filter_map(Result::ok)
        .filter(|entry| {
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            // Match RustConn SSH sockets: rc-{host}-{port}-{username}
            // Exclude askpass scripts: rc-askpass-*
            if !name_str.starts_with("rc-") || name_str.starts_with("rc-askpass-") {
                return false;
            }
            // Only include actual Unix sockets (skip regular files that happen
            // to match the naming pattern).
            #[cfg(unix)]
            {
                use std::os::unix::fs::FileTypeExt;
                entry.file_type().map(|ft| ft.is_socket()).unwrap_or(false)
            }
            #[cfg(not(unix))]
            {
                true
            }
        })
        .collect();

    if socket_files.is_empty() {
        return;
    }

    tracing::debug!(
        count = socket_files.len(),
        "Closing RustConn SSH ControlMaster sockets on exit"
    );

    futures::stream::iter(socket_files.iter().map(|entry| {
        let path = entry.path();
        let path_str = path.to_string_lossy().to_string();
        async move {
            let mut cmd = Command::new("ssh");
            cmd.arg("-O").arg("exit");
            cmd.arg("-o").arg(format!("ControlPath={path_str}"));
            // Use a dummy destination — ssh -O exit only needs the socket path
            // to identify the master, but requires a destination argument.
            // We use "_" as a placeholder (less likely to collide with a real
            // Host entry in ~/.ssh/config than "none" or "localhost").
            cmd.arg("_");
            cmd.stdout(std::process::Stdio::null());
            cmd.stderr(std::process::Stdio::null());

            match tokio::time::timeout(Duration::from_secs(3), cmd.output()).await {
                Ok(Ok(output)) => {
                    if output.status.success() {
                        tracing::debug!(socket = %path_str, "ControlMaster socket closed");
                    } else {
                        // Socket may already be stale — remove the file directly
                        let _ = std::fs::remove_file(&path);
                        tracing::debug!(
                            socket = %path_str,
                            "ControlMaster socket not responding, removed file"
                        );
                    }
                }
                Ok(Err(e)) => {
                    tracing::debug!(
                        socket = %path_str, error = %e,
                        "Failed to close ControlMaster socket"
                    );
                }
                Err(_) => {
                    // Timeout — force remove the stale socket file
                    let _ = std::fs::remove_file(&path);
                    tracing::debug!(
                        socket = %path_str,
                        "Timeout closing ControlMaster socket, removed file"
                    );
                }
            }
        }
    }))
    // Limit concurrency to avoid spawning too many ssh processes at once
    .buffer_unordered(10)
    .collect::<Vec<()>>()
    .await;
}

/// Checks all RustConn SSH ControlMaster sockets and removes only dead ones.
///
/// Unlike [`close_all_control_sockets`] (which unconditionally kills every
/// master), this function first probes each socket with `ssh -O check`. If the
/// master is still alive and responsive, the socket is left untouched. Only
/// sockets where `check` fails (master exited, TCP connection dead) are cleaned
/// up by removing the stale socket file.
///
/// This is the appropriate function to call on network-change events where the
/// route to the SSH host may not have changed (e.g. VPN connect/disconnect that
/// only adds/removes specific routes without affecting the default gateway).
///
/// # Returns
/// The number of stale sockets that were removed.
pub async fn close_dead_control_sockets() -> u32 {
    let dir = control_socket_dir();

    let Ok(entries) = std::fs::read_dir(&dir) else {
        tracing::debug!(dir, "Cannot read runtime directory for socket health check");
        return 0;
    };

    let socket_files: Vec<_> = entries
        .filter_map(Result::ok)
        .filter(|entry| {
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            if !name_str.starts_with("rc-") || name_str.starts_with("rc-askpass-") {
                return false;
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::FileTypeExt;
                entry.file_type().map(|ft| ft.is_socket()).unwrap_or(false)
            }
            #[cfg(not(unix))]
            {
                true
            }
        })
        .collect();

    if socket_files.is_empty() {
        return 0;
    }

    tracing::debug!(
        count = socket_files.len(),
        "Checking health of RustConn SSH ControlMaster sockets"
    );

    let removed = std::sync::atomic::AtomicU32::new(0);

    futures::stream::iter(socket_files.iter().map(|entry| {
        let path = entry.path();
        let path_str = path.to_string_lossy().to_string();
        let removed_ref = &removed;
        async move {
            // Probe the socket with `ssh -O check` — if the master is alive
            // and the underlying TCP connection is healthy, this returns exit 0.
            let mut cmd = Command::new("ssh");
            cmd.arg("-O").arg("check");
            cmd.arg("-o").arg(format!("ControlPath={path_str}"));
            cmd.arg("_");
            cmd.stdout(std::process::Stdio::null());
            cmd.stderr(std::process::Stdio::null());

            match tokio::time::timeout(Duration::from_secs(3), cmd.output()).await {
                Ok(Ok(output)) if output.status.success() => {
                    // Master is alive — do not touch this socket
                    tracing::debug!(
                        socket = %path_str,
                        "ControlMaster socket is healthy, keeping alive"
                    );
                }
                Ok(Ok(_output)) => {
                    // `ssh -O check` failed → master is dead, remove stale file
                    let _ = std::fs::remove_file(&path);
                    removed_ref.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    tracing::debug!(
                        socket = %path_str,
                        "ControlMaster socket is dead, removed stale file"
                    );
                }
                Ok(Err(e)) => {
                    tracing::debug!(
                        socket = %path_str, error = %e,
                        "Failed to check ControlMaster socket health"
                    );
                }
                Err(_) => {
                    // Timeout on check — master is likely stuck, remove socket
                    let _ = std::fs::remove_file(&path);
                    removed_ref.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    tracing::debug!(
                        socket = %path_str,
                        "Timeout checking ControlMaster socket, removed stale file"
                    );
                }
            }
        }
    }))
    .buffer_unordered(10)
    .collect::<Vec<()>>()
    .await;

    let count = removed.load(std::sync::atomic::Ordering::Relaxed);
    if count > 0 {
        tracing::info!(
            removed = count,
            total = socket_files.len(),
            "Removed dead ControlMaster sockets after network change"
        );
    } else {
        tracing::debug!(
            total = socket_files.len(),
            "All ControlMaster sockets are healthy — no cleanup needed"
        );
    }
    count
}

/// RAII wrapper for the temporary `SSH_ASKPASS` script.
///
/// Deletes the script and the owner-only secret file when the last
/// `Arc<AskpassScript>` reference is dropped (i.e. when the monitoring session
/// ends and the factory closure is freed).
///
/// `script` is the helper OpenSSH runs; `secret_file` holds the password bytes.
/// The password lives in `secret_file`, not in the SSH process environment —
/// the env carries only its path. Both are torn down together, zeroizing the
/// secret file first.
struct AskpassScript {
    script: std::path::PathBuf,
    secret_file: std::path::PathBuf,
}

impl Drop for AskpassScript {
    fn drop(&mut self) {
        // Zeroize-then-unlink the secret file (it held the plaintext); the
        // script carries no secret, so a plain remove is enough.
        crate::ssh_tunnel::cleanup_askpass_script(&self.secret_file);
        if let Err(e) = std::fs::remove_file(&self.script) {
            tracing::debug!(
                path = %self.script.display(),
                error = %e,
                "Failed to clean up askpass script"
            );
        }
    }
}

/// Builds jump host arguments for the SSH monitoring command.
///
/// `-J` (ProxyJump) spawns a nested SSH process per hop that does NOT inherit
/// `-o` flags from the outer command, so a hop would fall back to the user's
/// `StrictHostKeyChecking` (usually `ask`) and could put the host-key question
/// to a desktop askpass, or to the monitoring password helper. This replaces
/// `-J` with a nested `ProxyCommand` that gives every hop
/// `StrictHostKeyChecking=yes` ([`HopHostKeys::KnownOnly`]). In Flatpak each
/// hop also gets the identity and the writable known_hosts file, which `-J`
/// would drop as well (issue #191 follow-up); outside it, as with `-J`, the
/// user's ssh config supplies them.
///
/// The command is logged only when `log` is set: it is rebuilt for every poll,
/// and the caller passes [`LogOnce::first`] so a session logs it once.
///
/// [`HopHostKeys::KnownOnly`]: crate::ssh_tunnel::HopHostKeys::KnownOnly
fn build_jump_host_args(
    cmd: &mut Command,
    jump_host: &str,
    identity_file: Option<&str>,
    log: bool,
) {
    let flatpak_kh = crate::flatpak::get_flatpak_known_hosts_path();
    // The chain may carry several hops (`a,b,c`), target-first (RustConn's
    // internal order), which is the order the nested command takes.
    let hops: Vec<&str> = jump_host
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if hops.is_empty() {
        return;
    }
    let proxy_cmd = crate::ssh_tunnel::build_nested_proxy_command(
        &hops,
        identity_file.filter(|_| flatpak_kh.is_some()),
        flatpak_kh.as_deref(),
        crate::ssh_tunnel::HopHostKeys::KnownOnly,
    );
    if log {
        tracing::debug!(
            protocol = "ssh",
            proxy_command = %proxy_cmd,
            "Monitoring: using a ProxyCommand that refuses unknown host keys on every hop"
        );
    }
    cmd.arg("-o").arg(format!("ProxyCommand={proxy_cmd}"));
}

/// A flag that is up for the first caller only, shared by every poll of one
/// monitoring session so a line that is the same on every poll is logged once.
#[derive(Debug, Default)]
struct LogOnce(std::sync::atomic::AtomicBool);

impl LogOnce {
    /// `true` the first time it is asked, `false` from then on.
    fn first(&self) -> bool {
        !self.0.swap(true, std::sync::atomic::Ordering::Relaxed)
    }
}

/// Waits for the main SSH session's ControlMaster socket to appear.
///
/// Polls for up to 5 seconds (50 × 100ms) checking if any socket file
/// matching the control path pattern exists. Returns `true` if found.
async fn wait_for_control_socket(control_path: &str) -> bool {
    let socket_prefix = control_path.replace("-%r", "-");
    for _ in 0..50 {
        if std::path::Path::new(control_path).exists() || glob_socket_exists(&socket_prefix) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    false
}

/// Creates the `SSH_ASKPASS` helper and the owner-only secret file for a
/// password, or `None` without a password or when they cannot be created.
fn make_askpass(password: Option<&SecretString>) -> Option<Arc<AskpassScript>> {
    match password {
        Some(pw) => match (
            crate::ssh_tunnel::create_tunnel_askpass_script(),
            crate::ssh_tunnel::create_tunnel_secret_file(pw),
        ) {
            (Ok(script), Ok(secret_file)) => Some(Arc::new(AskpassScript {
                script,
                secret_file,
            })),
            (script_result, secret_result) => {
                if let Ok(ref path) = script_result {
                    crate::ssh_tunnel::cleanup_askpass_script(path);
                }
                if let Ok(ref path) = secret_result {
                    crate::ssh_tunnel::cleanup_askpass_script(path);
                }
                let error = script_result
                    .err()
                    .or_else(|| secret_result.err())
                    .unwrap_or_default();
                tracing::error!(
                    %error,
                    "Failed to create SSH_ASKPASS helper; \
                     password auth will not work for monitoring"
                );
                None
            }
        },
        None => None,
    }
}

/// Why a command run over `ssh` failed.
///
/// The text is the same for both variants, so a caller that only shows or
/// logs it needs no match.
#[derive(Debug, thiserror::Error)]
pub enum SshExecError {
    /// `ssh` refused the target or a jump host because its key differs from
    /// the one in `known_hosts`; `change` says which entry, in which file.
    #[error("{output}")]
    HostKeyChanged {
        /// The host and file `ssh` reported.
        change: Box<crate::ssh_host_key::ChangedHostKey>,
        /// The failure text, as [`SshExecError::Failed`] would carry it.
        output: String,
    },
    /// Any other failure: the exit status with `ssh`'s output, a spawn
    /// error or a timeout.
    #[error("{0}")]
    Failed(String),
}

/// Where and how to reach the host a command runs on.
///
/// Holds no secret: a password travels separately, through the askpass file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecTarget {
    /// Remote hostname or IP.
    pub host: String,
    /// SSH port.
    pub port: u16,
    /// SSH user; `None` leaves it to ssh's own configuration.
    pub username: Option<String>,
    /// Path to the private key, if any.
    pub identity_file: Option<String>,
    /// Jump host chain for `-J` (e.g. `"user@bastion:22"`).
    pub jump_host: Option<String>,
    /// The connection's own ssh-agent socket, if any; the Settings socket and
    /// the rest follow [`crate::sftp::resolve_ssh_agent_socket`].
    pub agent_socket: Option<String>,
}

/// How a command authenticates besides a key or the agent.
#[derive(Clone, Copy)]
struct Auth<'a> {
    /// The askpass helper that hands ssh the password, when there is one.
    askpass: Option<&'a AskpassScript>,
    /// A password was given, even if its askpass helper could not be made:
    /// then ssh must not run in batch mode, which would refuse to ask.
    has_password: bool,
}

/// Ends ssh's options with `--`, then adds the destination and the command.
///
/// After `--` a host or user that starts with "-", from a hand-edited or
/// imported config, can only be the destination, never an option.
fn push_destination(cmd: &mut Command, target: &ExecTarget, command: &str) {
    let destination = if let Some(ref user) = target.username {
        format!("{user}@{}", target.host)
    } else {
        target.host.clone()
    };
    cmd.arg("--");
    cmd.arg(destination);
    cmd.arg(command);
}

/// The error for a run that exited non-zero: [`SshExecError::HostKeyChanged`]
/// when ssh's own `stderr` reports a changed key for a host of this route,
/// [`SshExecError::Failed`] with `failure` otherwise.
fn failure_error(target: &ExecTarget, stderr: &str, failure: String) -> SshExecError {
    let route = crate::ssh_host_key::route_hosts(&target.host, target.jump_host.as_deref());
    match crate::ssh_host_key::classify(stderr, &route) {
        crate::ssh_host_key::HostKeyFailure::Changed(Some(change)) => {
            SshExecError::HostKeyChanged {
                change: Box::new(change),
                output: failure,
            }
        }
        _ => SshExecError::Failed(failure),
    }
}

/// Runs one command on the target over `ssh` and returns its stdout.
///
/// With `wait_for_master` the command first waits up to five seconds for the
/// interactive session's ControlMaster socket, as monitoring does; without it,
/// an existing master is reused and otherwise the command authenticates on its
/// own (`ControlMaster=auto`).
async fn run_ssh_command(
    target: &ExecTarget,
    auth: Auth<'_>,
    command: &str,
    wait_for_master: bool,
    timeout: Duration,
    log_proxy: bool,
    input: Option<&SecretString>,
) -> Result<String, SshExecError> {
    let control_path = ssh_control_path(&target.host, target.port);
    let mut cmd = Command::new("ssh");
    // The fallback master authenticates, so it needs the session's agent.
    crate::sftp::apply_agent_env_async(&mut cmd, target.agent_socket.as_deref());

    // Wait for the main SSH session's ControlMaster socket to appear.
    let socket_ready = wait_for_master && wait_for_control_socket(&control_path).await;

    if socket_ready {
        // Socket exists — connect as slave only (no new auth needed).
        cmd.arg("-o").arg("ControlMaster=no");
    } else if !wait_for_master {
        // A one-shot command: reuse a master that is already up, or
        // authenticate on its own and leave a short-lived master behind.
        cmd.arg("-o").arg("ControlMaster=auto");
        cmd.arg("-o").arg("ControlPersist=30");
    } else {
        // Socket not found after timeout — fall back to creating our own
        // master. This handles edge cases where the main session doesn't
        // use ControlMaster (e.g., user disabled it in extra_args).
        tracing::debug!(
            %control_path,
            "Monitoring: ControlMaster socket not found, creating own master"
        );
        cmd.arg("-o").arg("ControlMaster=auto");
        cmd.arg("-o").arg("ControlPersist=30");
    }
    cmd.arg("-o").arg(format!("ControlPath={control_path}"));

    if let Some(script) = auth.askpass {
        // SSH_ASKPASS mechanism: OpenSSH calls the script, which reads
        // the password from the owner-only secret file. The env carries
        // only that file's path, never the password. DISPLAY must be set
        // (even empty) and SSH_ASKPASS_REQUIRE=force skips the TTY check.
        cmd.env("SSH_ASKPASS", &script.script);
        cmd.env("SSH_ASKPASS_REQUIRE", "force");
        cmd.env(
            crate::ssh_tunnel::TUNNEL_ASKPASS_ENV_VAR,
            &script.secret_file,
        );
        // Ensure DISPLAY is set so SSH considers ASKPASS
        if std::env::var("DISPLAY").is_err() {
            cmd.env("DISPLAY", "");
        }
    } else if !auth.has_password {
        // Batch mode only when NOT using password auth
        cmd.arg("-o").arg("BatchMode=yes");
    }

    // Only a host key already in known_hosts: the probe runs in the
    // background, so it must never accept a key the user has not
    // accepted in the session's terminal, nor ask about one. A probe
    // that meets an unknown key fails like any other probe (logged at
    // debug by the collector).
    cmd.arg("-o").arg("StrictHostKeyChecking=yes");

    // In Flatpak, ~/.ssh is read-only — use writable known_hosts path
    if let Some(kh_opt) = crate::flatpak::get_flatpak_known_hosts_path()
        .and_then(|kh_path| crate::ssh_tunnel::user_known_hosts_option(&kh_path))
    {
        cmd.arg("-o").arg(kh_opt);
    }

    // Short connection timeout
    cmd.arg("-o").arg("ConnectTimeout=5");

    // Jump host chain for tunneled connections
    if let Some(ref jh) = target.jump_host {
        build_jump_host_args(&mut cmd, jh, target.identity_file.as_deref(), log_proxy);
    }

    if target.port != 22 {
        cmd.arg("-p").arg(target.port.to_string());
    }

    if let Some(ref key) = target.identity_file {
        cmd.arg("-i").arg(key);
    }

    push_destination(&mut cmd, target, command);

    // Suppress stderr to avoid noise
    cmd.stderr(std::process::Stdio::piped());
    cmd.stdout(std::process::Stdio::piped());

    // The command's standard input: nothing, as `output()` gives, or one
    // secret line for a remote program that reads it (`sudo -S`). The secret
    // goes through the encrypted channel only, never the command line.
    cmd.stdin(if input.is_some() {
        std::process::Stdio::piped()
    } else {
        std::process::Stdio::null()
    });
    // A timeout drops the future below; without this the `ssh` child, and
    // whatever it runs on the far side, would outlive it.
    cmd.kill_on_drop(true);
    let run = async {
        let mut child = cmd.spawn()?;
        if let (Some(secret), Some(mut stdin)) = (input, child.stdin.take()) {
            use secrecy::ExposeSecret;
            use tokio::io::AsyncWriteExt;
            // A remote side that does not read it may close early; the
            // command's own result says what happened then.
            let _ = stdin.write_all(secret.expose_secret().as_bytes()).await;
            let _ = stdin.write_all(b"\n").await;
        }
        child.wait_with_output().await
    };

    match tokio::time::timeout(timeout, run).await {
        Ok(Ok(output)) => {
            if output.status.success() {
                String::from_utf8(output.stdout)
                    .map_err(|e| SshExecError::Failed(format!("Invalid UTF-8 in SSH output: {e}")))
            } else {
                // A non-zero exit still carries diagnostic output, and for
                // RouterOS the signal the collector keys on ("bad command
                // name") is printed to STDOUT, not stderr — its console
                // exits non-zero for every Linux command. Include both so
                // the collector can detect RouterOS from the error, and a
                // real Linux failure is easier to read. (See
                // `looks_like_routeros` and the collector's OS detection.)
                let stderr = String::from_utf8_lossy(&output.stderr);
                let stdout = String::from_utf8_lossy(&output.stdout);
                let failure = format!(
                    "SSH command failed (exit {}): {} {}",
                    output.status,
                    stderr.trim(),
                    stdout.trim()
                );
                Err(failure_error(target, &stderr, failure))
            }
        }
        Ok(Err(e)) => Err(SshExecError::Failed(format!(
            "Failed to spawn SSH process: {e}"
        ))),
        Err(_) => Err(SshExecError::Failed(format!(
            "SSH command timed out after {}s",
            timeout.as_secs()
        ))),
    }
}

/// Runs a single command on a host over `ssh` and returns its stdout.
///
/// Authentication is the same as [`ssh_exec_factory`]'s: key, agent, or a
/// password handed over through `SSH_ASKPASS` and an owner-only file, never
/// the command line or the environment. Only a host key already in
/// `known_hosts` is accepted. An interactive session's ControlMaster to the
/// same host is reused when one is up; the command does not wait for one.
/// `input`, when given, is written to the command's standard input as one
/// line, for a program that reads a secret there (`sudo -S`).
///
/// # Errors
///
/// Returns [`SshExecError::HostKeyChanged`] when the key of the target or a
/// jump host changed, otherwise [`SshExecError::Failed`] with the exit status
/// and ssh's stderr and stdout, or a message when ssh cannot be started or
/// `timeout` passes.
pub async fn ssh_exec_once(
    target: &ExecTarget,
    password: Option<&SecretString>,
    command: &str,
    timeout: Duration,
    input: Option<&SecretString>,
) -> Result<String, SshExecError> {
    let askpass = make_askpass(password);
    let auth = Auth {
        askpass: askpass.as_deref(),
        has_password: password.is_some(),
    };
    run_ssh_command(target, auth, command, false, timeout, true, input).await
}

/// Builds an SSH exec closure for use with [`super::start_collector`].
///
/// The returned closure spawns `ssh` with the given host/port/user and
/// executes the provided shell command, returning stdout as a `String`.
///
/// When a password is provided, the `SSH_ASKPASS` mechanism is used:
/// a temporary script echoes the password from an environment variable,
/// and `SSH_ASKPASS_REQUIRE=force` tells OpenSSH to invoke it. This
/// replaces the previous `sshpass` dependency.
///
/// # Arguments
/// * `host` - Remote hostname or IP
/// * `port` - SSH port
/// * `username` - Optional SSH username
/// * `identity_file` - Optional path to SSH private key
/// * `password` - Optional password (as `SecretString`) for SSH_ASKPASS auth
/// * `jump_host` - Optional jump host chain for `-J` flag (e.g. `"user@bastion:22"`)
/// * `agent_socket` - The connection's own ssh-agent socket, if any; the
///   Settings socket and the rest follow [`crate::sftp::resolve_ssh_agent_socket`]
#[expect(
    clippy::needless_pass_by_value,
    reason = "the password is taken by value so callers hand it over; only the askpass file built from it outlives the call"
)]
pub fn ssh_exec_factory(
    host: String,
    port: u16,
    username: Option<String>,
    identity_file: Option<String>,
    password: Option<SecretString>,
    jump_host: Option<String>,
    agent_socket: Option<String>,
) -> impl Fn(
    String,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<String, String>> + Send>>
+ Send
+ 'static {
    // Create the askpass script and the owner-only secret file once at factory
    // creation time; both are reused for every monitoring command invocation
    // and removed together when the factory (and its last Arc) is dropped. The
    // password reaches OpenSSH through the file, never the environment. Shared
    // with the embedded tunnel path in `ssh_tunnel`.
    let askpass_script = make_askpass(password.as_ref());
    // One per factory, which is one per monitoring session.
    let proxy_logged = Arc::new(LogOnce::default());

    let has_password = password.is_some();
    let target = Arc::new(ExecTarget {
        host,
        port,
        username,
        identity_file,
        jump_host,
        agent_socket,
    });

    move |command: String| {
        let target = Arc::clone(&target);
        let askpass_script = askpass_script.clone();
        let proxy_logged = Arc::clone(&proxy_logged);

        Box::pin(async move {
            let auth = Auth {
                askpass: askpass_script.as_deref(),
                has_password,
            };
            run_ssh_command(
                &target,
                auth,
                &command,
                true,
                Duration::from_secs(SSH_EXEC_TIMEOUT_SECS),
                proxy_logged.first(),
                None,
            )
            .await
            .map_err(|e| e.to_string())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ExecTarget, LogOnce, MUX_TEMP_SUFFIX_LEN, SOCKET_PATH_MAX, SshExecError, USERNAME_RESERVE,
        control_path_in, push_destination, socket_with_prefix_exists, ssh_control_path,
    };

    /// Monitoring and the CLI only show the text, which stays what it was.
    #[test]
    fn the_error_text_is_the_failure_text() {
        let text = "SSH command failed (exit 255): Host key verification failed.";
        assert_eq!(SshExecError::Failed(text.to_owned()).to_string(), text);
        let stderr = "Host key for pve has changed and you have requested strict checking.\nOffending ED25519 key in /k:1\n";
        let route = crate::ssh_host_key::route_hosts("pve", None);
        let crate::ssh_host_key::HostKeyFailure::Changed(Some(change)) =
            crate::ssh_host_key::classify(stderr, &route)
        else {
            panic!("a changed key");
        };
        let changed = SshExecError::HostKeyChanged {
            change: Box::new(change),
            output: text.to_owned(),
        };
        assert_eq!(changed.to_string(), text);
    }

    /// A host or user that looks like an option still lands after `--`, where
    /// ssh reads it only as the destination.
    #[test]
    fn the_destination_comes_after_the_end_of_options() {
        let target = ExecTarget {
            host: "-oProxyCommand=x".to_string(),
            port: 22,
            username: Some("-l".to_string()),
            identity_file: None,
            jump_host: None,
            agent_socket: None,
        };
        let mut cmd = tokio::process::Command::new("ssh");
        cmd.arg("-o").arg("ConnectTimeout=5");
        push_destination(&mut cmd, &target, "uptime");
        let args: Vec<_> = cmd
            .as_std()
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            args,
            [
                "-o",
                "ConnectTimeout=5",
                "--",
                "-l@-oProxyCommand=x",
                "uptime"
            ]
        );
    }

    /// The jump-host ProxyCommand is rebuilt on every poll; only the first
    /// poll of a session logs it, and a new session logs it again.
    #[test]
    fn proxy_command_is_logged_once_per_session() {
        let session = LogOnce::default();
        assert!(session.first());
        assert!(!session.first());
        assert!(!session.first());
        assert!(LogOnce::default().first(), "another session logs its own");
    }

    /// Simulates what OpenSSH actually binds: `%r` expanded to a username of
    /// `username_len` chars plus the temporary master suffix.
    fn bound_socket_len(template: &str, username_len: usize) -> usize {
        template.len() - "%r".len() + username_len + MUX_TEMP_SUFFIX_LEN
    }

    #[test]
    fn short_host_keeps_readable_form() {
        let path = control_path_in("/run/user/1000", "192.168.1.10", 22);
        assert_eq!(path, "/run/user/1000/rc-192.168.1.10-22-%r");
    }

    #[test]
    fn long_host_with_uuid_username_fits_socket_limit() {
        // Reproduces issue #239: UUID subdomain + UUID remote username.
        let host = "0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0-server.example.com";
        let path = control_path_in("/run/user/1000", host, 5902);
        let uuid_username_len = 36;

        assert!(
            bound_socket_len(&path, uuid_username_len) <= SOCKET_PATH_MAX,
            "path {path} would overflow sun_path once expanded"
        );
        assert!(
            bound_socket_len(&path, USERNAME_RESERVE) <= SOCKET_PATH_MAX,
            "path {path} must also fit the reserved username budget"
        );
        assert!(path.ends_with("-%r"), "path must keep the %r token: {path}");
    }

    #[test]
    fn hosts_sharing_a_long_prefix_get_distinct_paths() {
        let prefix = "0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0-server";
        let a = control_path_in("/run/user/1000", &format!("{prefix}-a.example.com"), 22);
        let b = control_path_in("/run/user/1000", &format!("{prefix}-b.example.com"), 22);
        assert_ne!(a, b, "truncation must not merge two different hosts");
    }

    #[test]
    fn digest_form_is_stable_and_port_specific() {
        let host = "0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0-server.example.com";
        let first = control_path_in("/run/user/1000", host, 22);
        let second = control_path_in("/run/user/1000", host, 22);
        assert_eq!(first, second, "same host/port must map to the same socket");
        assert_ne!(
            first,
            control_path_in("/run/user/1000", host, 2222),
            "different ports must not share a master socket"
        );
    }

    /// The digest form must still fit inside `XDG_RUNTIME_DIR`: `/tmp` is not
    /// user-private and the cleanup helpers only scan the runtime directory, so
    /// a larger `USERNAME_RESERVE` must not silently push sockets out of it.
    #[test]
    fn digest_form_stays_in_runtime_dir() {
        let host = "x".repeat(200);
        for dir in ["/run/user/1000", "/run/user/1000000"] {
            let path = control_path_in(dir, &host, 22);
            assert!(
                path.starts_with(dir),
                "socket left the runtime directory {dir}: {path}"
            );
            assert!(bound_socket_len(&path, USERNAME_RESERVE) <= SOCKET_PATH_MAX);
        }
    }

    #[test]
    fn overlong_directory_falls_back_to_tmp() {
        let dir = format!("/run/user/1000/{}", "d".repeat(80));
        let path = control_path_in(&dir, "example.com", 22);
        assert!(path.starts_with("/tmp/rc-"), "unexpected fallback: {path}");
        assert!(bound_socket_len(&path, USERNAME_RESERVE) <= SOCKET_PATH_MAX);
    }

    #[test]
    fn public_path_fits_for_pathological_host() {
        let host = "x".repeat(255);
        let path = ssh_control_path(&host, 65535);
        assert!(
            bound_socket_len(&path, USERNAME_RESERVE) <= SOCKET_PATH_MAX,
            "ssh_control_path returned an unusable path: {path}"
        );
    }

    // ── P4: ControlMaster socket detection ────────────────────────────────

    #[cfg(unix)]
    #[test]
    fn a_real_socket_sharing_the_prefix_is_detected() {
        use std::os::unix::net::UnixListener;

        let dir = tempfile::tempdir().unwrap();
        let prefix = dir.path().join("rc-host-22-");
        // OpenSSH binds `<prefix><user>`; emulate it with a real socket.
        let socket_path = dir.path().join("rc-host-22-alice");
        let _listener = UnixListener::bind(&socket_path).unwrap();

        assert!(socket_with_prefix_exists(prefix.to_str().unwrap()));
    }

    #[cfg(unix)]
    #[test]
    fn a_regular_file_sharing_the_prefix_is_not_a_socket() {
        // A stale non-socket left with the prefix must NOT trigger the fast
        // path — only a live socket does.
        let dir = tempfile::tempdir().unwrap();
        let prefix = dir.path().join("rc-host-22-");
        std::fs::write(dir.path().join("rc-host-22-alice"), b"stale").unwrap();

        assert!(!socket_with_prefix_exists(prefix.to_str().unwrap()));
    }

    #[test]
    fn an_empty_directory_has_no_socket() {
        let dir = tempfile::tempdir().unwrap();
        let prefix = dir.path().join("rc-host-22-");
        assert!(!socket_with_prefix_exists(prefix.to_str().unwrap()));
    }
}
