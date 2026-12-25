//! Runs a local script on many hosts: bash over SSH, PowerShell over WinRM.
//!
//! The script travels over stdin and nothing is written to the server. It is
//! read whole before any of it runs, and stdin stays open for the whole run so
//! that losing the connection stops the script, see [`REMOTE_COMMAND`]. Each host goes
//! through the same control channel as SSH key setup
//! ([`crate::ssh_key_setup::remote_command_args`]): strict host key checking, no
//! forwarding, no tty, and passwords through the askpass helper only.

use std::collections::HashSet;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use thiserror::Error;
use uuid::Uuid;

use secrecy::{ExposeSecret, SecretString};
use zeroize::Zeroizing;

use crate::automation::{
    KeyElement, KeySequence, PendingKind, RUN_TIMEOUT_CEILING_MS, SCRUBBED_ENV_VARS, ScriptEngine,
    ScriptHost, ScriptProgram, ScriptStep,
};
use crate::models::{
    Connection, ConnectionGroup, ProtocolConfig, ProtocolType, collect_descendant_group_ids,
};
use crate::proc::{self, Polled};
use crate::ssh_key_setup::{self, DeployCredentials, SecretFiles, SshTarget};
use crate::ssh_tunnel::{self, SshTunnel, SshTunnelParams};

/// The remote command that receives the script on stdin, ended by a NUL byte.
///
/// Reading everything first means commands inside the script see an empty stdin
/// instead of eating the rest of the script, as they do under `bash -s`. The
/// `bash -n` pass is what makes a syntax error stop the script before its first
/// line runs; `eval` alone would execute the lines ahead of the error. `eval` is
/// a builtin, so the script size is not limited by `ARG_MAX`. The check reads the
/// script through a pipe from the `printf` builtin, never a here-string: bash
/// before 5.1 writes every here-string to a temporary file on the host, and later
/// versions do so above 64 KiB.
///
/// There is no tty, so sshd sends no hangup when the connection ends and the
/// script would carry on. The sender therefore holds stdin open until the run is
/// over: the script runs as its own process group (`set -m`) and a watcher waiting
/// on stdin signals that group when it reaches end of file, TERM first and KILL
/// two seconds later. Once past the `read` the watcher ignores TERM, or the
/// exiting shell would cancel the KILL still owed to a script that survived TERM.
/// A status of 255 also prints [`SCRIPT_EXIT_255_MARKER`], see there.
pub const REMOTE_COMMAND: &str = r#"bash -c 'exec 3<&0; IFS= read -r -d "" s || exit 125; printf %s "$s" | bash -n || exit 2; set -m; eval "$s" </dev/null 3<&- & p=$!; set +m; { read -r _ <&3; trap "" TERM; kill -TERM -- -$p; sleep 2; kill -KILL -- -$p; } >/dev/null 2>&1 & w=$!; wait $p; c=$?; kill $w 2>/dev/null; [ $c -ne 255 ] || printf "\036rustconn-script-exit-255\n" >&2; exit $c'"#;

/// The stderr line [`REMOTE_COMMAND`] prints when the script exits with 255.
///
/// `ssh` uses 255 for its own failures, so the status alone cannot tell a script
/// that chose it from a connection that failed.
const SCRIPT_EXIT_255_MARKER: &[u8] = b"\x1erustconn-script-exit-255";

/// Runs a PowerShell script over WinRM with the `pywinrm` library.
///
/// `evil-winrm` has no way to run one script and report its exit status, so
/// script runs need a client that does. The first stdin line is a JSON header
/// holding the password; then comes the script and a NUL. As with SSH, stdin stays
/// open for the whole run: at end of file the helper closes the remote shell,
/// which ends the script on the host.
///
/// The script is sent base64-encoded because a WinRM console reads stdin in the
/// OEM code page, and in chunks because a WinRM message is limited in size.
/// Every stream is merged and printed by the bootstrap, because under
/// `-EncodedCommand` PowerShell otherwise writes them to stderr as CLIXML, whatever
/// `-OutputFormat` says. It has to be a script block: `Invoke-Expression` loses the
/// error stream when redirected. `Out-String` renders objects before the final
/// `exit`, which would discard a table still waiting in the default formatter. A
/// script fails if its last output was an error, as `$?` would report.
///
/// ponytail: NTLM only; add Kerberos through `transport` if domains need it.
/// ponytail: a table still being formatted when the script calls `exit N` is lost,
/// because `exit` ends the process; `| Out-String` in the script avoids it.
const WINRM_HELPER: &str = r#"
import base64, json, os, sys, threading
def fail(message):
    sys.stderr.write(message + "\n")
    sys.stderr.flush()
    sys.exit(255)
try:
    from winrm.protocol import Protocol
    from winrm.exceptions import WinRMOperationTimeoutError as Idle
except ImportError:
    fail("pywinrm is not installed on this computer. Install python3-winrm, or: pip install pywinrm")
BOOT = r'''
$ProgressPreference='SilentlyContinue'
try { [Console]::OutputEncoding = New-Object Text.UTF8Encoding($false) } catch {}
$__rc_s = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String([Console]::In.ReadToEnd()))
$__rc_t = $null; $__rc_e = $null
[void][Management.Automation.Language.Parser]::ParseInput($__rc_s, [ref]$__rc_t, [ref]$__rc_e)
if ($__rc_e.Count) { foreach ($__rc_x in $__rc_e) { [Console]::Error.WriteLine($__rc_x.ToString()) }; exit 2 }
$global:LASTEXITCODE = 0
$__rc_f = $false
try {
    & ([ScriptBlock]::Create($__rc_s)) *>&1 | ForEach-Object {
        $__rc_f = $_ -is [Management.Automation.ErrorRecord]
        if ($__rc_f) { [Console]::Error.WriteLine($_.ToString()) }
        elseif ($_ -is [Management.Automation.WarningRecord]) { [Console]::Error.WriteLine("WARNING: " + $_.Message) }
        elseif ($_ -is [Management.Automation.InformationRecord]) { [Console]::Out.WriteLine($_.ToString()) }
        elseif ($_ -is [Management.Automation.VerboseRecord] -or $_ -is [Management.Automation.DebugRecord]) { [Console]::Error.WriteLine($_.Message) }
        else { $_ }
    } | Out-String -Stream -Width 160 | ForEach-Object { [Console]::Out.WriteLine($_) }
} catch { [Console]::Error.WriteLine($_.ToString()); exit 1 }
if ($LASTEXITCODE) { exit $LASTEXITCODE }
if ($__rc_f) { exit 1 }
exit 0
'''
stream = sys.stdin.buffer
header = json.loads(stream.readline())
script = bytearray()
while True:
    byte = stream.read(1)
    if not byte:
        sys.exit(125)
    if byte == b"\0":
        break
    script += byte
stop = threading.Event()
def watch():
    while os.read(0, 4096):
        pass
    stop.set()
threading.Thread(target=watch, daemon=True).start()
try:
    client = Protocol(endpoint=header["endpoint"], transport="ntlm", username=header["username"],
                      password=header["password"], server_cert_validation=header["certificates"],
                      read_timeout_sec=15, operation_timeout_sec=10)
    del header
    shell = client.open_shell()
    command = client.run_command(shell, "powershell", ["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass",
        "-OutputFormat", "Text", "-EncodedCommand", base64.b64encode(BOOT.encode("utf-16-le")).decode()])
    data = base64.b64encode(bytes(script)).decode()
    size = 65536
    for start in range(0, len(data), size):
        if stop.is_set():
            break
        client.send_command_input(shell, command, data[start:start + size], end=start + size >= len(data))
    done = False
    code = 0
    while not done and not stop.is_set():
        try:
            out, err, code, done = client.get_command_output_raw(shell, command)
        except Idle:
            continue
        sys.stdout.buffer.write(out)
        sys.stdout.buffer.flush()
        sys.stderr.buffer.write(err)
        sys.stderr.buffer.flush()
    if stop.is_set():
        client.close_shell(shell)
        sys.exit(130)
    client.cleanup_command(shell, command)
    client.close_shell(shell)
except Exception as error:
    fail("WinRM failed: %s" % error)
if code == 255:
    sys.stderr.write("\x1erustconn-script-exit-255\n")
elif not 0 <= code <= 255:
    sys.stderr.write("exit code %d\n" % code)
    code = 1
sys.stderr.flush()
sys.exit(code)
"#;

/// How long the WinRM helper gets to close the remote shell when stopped: one
/// operation timeout, plus the close itself.
const WINRM_STOP_GRACE: Duration = Duration::from_secs(25);

/// Largest script accepted. A script is text; a bigger file is a wrong pick.
pub const MAX_SCRIPT_BYTES: u64 = 1024 * 1024;
/// Output kept per host, so a chatty script cannot exhaust memory.
pub const MAX_OUTPUT_BYTES_PER_HOST: usize = 4 * 1024 * 1024;
/// Hosts running at once unless the caller chooses.
pub const DEFAULT_PARALLEL: usize = 8;
/// Upper bound on hosts running at once.
pub const MAX_PARALLEL: usize = 64;
/// Time allowed per host unless the caller chooses.
pub const DEFAULT_HOST_TIMEOUT: Duration = Duration::from_mins(10);

/// Longest output line delivered in one piece.
const MAX_LINE_BYTES: u64 = 64 * 1024;
/// How long to wait for output after `ssh` exits. A `ProxyCommand` child can
/// outlive it and hold the pipe open, so this must not wait for end of file.
const OUTPUT_DRAIN: Duration = Duration::from_secs(2);

/// Why a local script file cannot be used.
#[derive(Debug, Error)]
pub enum ScriptFileError {
    /// The file could not be read.
    #[error("cannot read the script: {0}")]
    Unreadable(#[from] std::io::Error),
    /// The path is not a regular file.
    #[error("the script is not a regular file")]
    NotAFile,
    /// The file is empty or only whitespace.
    #[error("the script is empty")]
    Empty,
    /// The file is larger than [`MAX_SCRIPT_BYTES`].
    #[error("the script is larger than {max} bytes")]
    TooLarge {
        /// The limit in bytes.
        max: u64,
    },
    /// The file holds NUL bytes, so it is not a shell script.
    #[error("the script is a binary file")]
    Binary,
}

/// Reads and checks a local script.
///
/// # Errors
///
/// Returns a [`ScriptFileError`] when the file is unreadable, not a regular
/// file, empty, too large or binary.
pub fn load_script(path: &Path) -> Result<Vec<u8>, ScriptFileError> {
    let metadata = std::fs::metadata(path)?;
    if !metadata.is_file() {
        return Err(ScriptFileError::NotAFile);
    }
    if metadata.len() > MAX_SCRIPT_BYTES {
        return Err(ScriptFileError::TooLarge {
            max: MAX_SCRIPT_BYTES,
        });
    }
    let script = std::fs::read(path)?;
    if script.contains(&0) {
        return Err(ScriptFileError::Binary);
    }
    if script.iter().all(u8::is_ascii_whitespace) {
        return Err(ScriptFileError::Empty);
    }
    Ok(script)
}

/// Which kind of script a file is, which decides the hosts it can run on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScriptKind {
    /// A bash script, for SSH hosts.
    Bash,
    /// A PowerShell script (`.ps1`), for WinRM hosts.
    PowerShell,
    /// A `.rsc` session script, which needs an interactive SSH shell.
    Rsc,
}

impl ScriptKind {
    /// Tells the kind from a file name.
    #[must_use]
    pub fn of_path(path: &Path) -> Self {
        match path.extension().and_then(|e| e.to_str()) {
            Some(ext) if ext.eq_ignore_ascii_case("ps1") => Self::PowerShell,
            Some(ext) if ext.eq_ignore_ascii_case("rsc") => Self::Rsc,
            _ => Self::Bash,
        }
    }

    const fn protocol(self) -> ProtocolType {
        match self {
            Self::Bash | Self::Rsc => ProtocolType::Ssh,
            Self::PowerShell => ProtocolType::WinRm,
        }
    }
}

/// The connections a selection resolves to.
#[derive(Debug, Default)]
pub struct ScriptTargets<'a> {
    /// Connections the script can run on, sorted by name.
    pub hosts: Vec<&'a Connection>,
    /// Selected connections left out because they use another protocol.
    pub skipped: usize,
}

/// Resolves selected connection and group ids to the hosts a `kind` script runs on.
///
/// A group stands for every connection in it and in its subgroups.
#[must_use]
pub fn script_targets<'a>(
    selected: &[Uuid],
    connections: &'a [Connection],
    groups: &[ConnectionGroup],
    kind: ScriptKind,
) -> ScriptTargets<'a> {
    let group_ids: HashSet<Uuid> = selected
        .iter()
        .copied()
        .filter(|id| groups.iter().any(|g| g.id == *id))
        .flat_map(|id| collect_descendant_group_ids(id, groups))
        .collect();

    let mut targets = ScriptTargets::default();
    for connection in connections {
        let chosen = selected.contains(&connection.id)
            || connection.group_id.is_some_and(|g| group_ids.contains(&g));
        if !chosen {
            continue;
        }
        if connection.protocol == kind.protocol() {
            targets.hosts.push(connection);
        } else {
            targets.skipped += 1;
        }
    }
    targets.hosts.sort_by_key(|c| c.name.to_lowercase());
    targets
}

/// One host to run the script on.
#[derive(Debug)]
pub struct RemoteHost {
    /// The display name, for reporting.
    pub name: String,
    /// How to reach it.
    pub transport: ScriptTransport,
    /// The host's effective environment is Production. The run starts on it
    /// only when [`RunOptions::production_confirmed`] is set: the caller (the
    /// GUI dialog, the CLI prompt or `--yes`) is the one that asked.
    pub production: bool,
}

/// How a script reaches a host.
#[derive(Debug)]
pub enum ScriptTransport {
    /// Bash over SSH.
    Ssh {
        /// Where to connect, with the connection's own `ssh` arguments.
        target: SshTarget,
        /// Passwords for the host and its jump hosts. Empty for key or agent login.
        credentials: DeployCredentials,
    },
    /// PowerShell over WinRM.
    WinRm(WinRmTarget),
}

/// A WinRM host to run a script on.
#[derive(Debug)]
pub struct WinRmTarget {
    /// Host name or address.
    pub host: String,
    /// WinRM port.
    pub port: u16,
    /// The account, `DOMAIN\\user` for a domain account.
    pub account: String,
    /// The account password.
    pub password: Option<SecretString>,
    /// Use HTTPS.
    pub use_ssl: bool,
    /// Accept a self-signed or mismatched certificate.
    pub accept_invalid_certs: bool,
    /// An SSH tunnel to reach the host through.
    pub tunnel: Option<SshTunnelParams>,
}

impl WinRmTarget {
    /// Builds the target of a WinRM `connection`, `None` for any other protocol.
    ///
    /// The tunnel's jump host must already be in `known_hosts`: its `ssh` is
    /// given `StrictHostKeyChecking=yes` ahead of the caller's arguments, so a
    /// run never accepts a new key or sends a password to an unknown one. Jump
    /// hosts beyond it, reached through `-J`, follow the user's ssh
    /// configuration, as in [`crate::sftp`].
    #[must_use]
    pub fn for_connection(
        connection: &Connection,
        password: Option<SecretString>,
        tunnel: Option<SshTunnelParams>,
    ) -> Option<Self> {
        let ProtocolConfig::WinRm(config) = &connection.protocol_config else {
            return None;
        };
        Some(Self {
            host: connection.host.clone(),
            port: connection.port,
            account: crate::protocol::winrm_account_name(connection).unwrap_or_default(),
            password,
            use_ssl: config.use_ssl,
            accept_invalid_certs: config.accept_invalid_certs,
            tunnel: tunnel.map(require_known_host_key),
        })
    }
}

/// Puts `StrictHostKeyChecking=yes` first in a tunnel's arguments. OpenSSH
/// keeps the first value of an option, so the caller's arguments cannot relax it.
fn require_known_host_key(mut tunnel: SshTunnelParams) -> SshTunnelParams {
    tunnel
        .extra_args
        .splice(0..0, ["-o".to_string(), STRICT_HOST_KEYS.to_string()]);
    tunnel
}

/// The forced host key option of a run's `ssh` commands.
const STRICT_HOST_KEYS: &str = "StrictHostKeyChecking=yes";

/// Swaps the first `StrictHostKeyChecking=yes` in `args` for `accept-new`
/// ([`RunOptions::accept_new_host_keys`]). The first one is the forced prefix of
/// [`ssh_key_setup::remote_command_args`] and [`require_known_host_key`], and
/// OpenSSH keeps the first value of an option, so it is the one that decides.
fn accept_new_host_keys(args: &mut [String]) {
    if let Some(option) = args.iter_mut().find(|arg| arg.as_str() == STRICT_HOST_KEYS) {
        *option = "StrictHostKeyChecking=accept-new".to_string();
    }
}

/// How a run behaves.
#[derive(Debug, Clone)]
pub struct RunOptions {
    /// Hosts running at once, from 1 to [`MAX_PARALLEL`].
    pub parallel: usize,
    /// Time allowed per host before it is stopped.
    pub timeout: Duration,
    /// Set to `true` to stop running hosts and skip the rest.
    pub cancel: Arc<AtomicBool>,
    /// Record a host key seen for the first time instead of refusing it:
    /// `StrictHostKeyChecking=accept-new` in place of the forced `yes`, on
    /// the target's `ssh` and on a WinRM host's tunnel. A changed key is still
    /// refused. The jump hosts of an SSH target are the caller's route; give
    /// them [`ssh_tunnel::HopHostKeys::AcceptNew`] to match.
    pub accept_new_host_keys: bool,
    /// A person confirmed running on production hosts. Without it a host with
    /// [`RemoteHost::production`] is not started and reports
    /// [`LaunchError::ProductionNotConfirmed`], so no entry point can run a
    /// script on production by leaving the question out.
    pub production_confirmed: bool,
}

impl Default for RunOptions {
    fn default() -> Self {
        Self {
            parallel: DEFAULT_PARALLEL,
            timeout: DEFAULT_HOST_TIMEOUT,
            cancel: Arc::new(AtomicBool::new(false)),
            accept_new_host_keys: false,
            production_confirmed: false,
        }
    }
}

/// How the script ended on one host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScriptOutcome {
    /// The script exited with status 0.
    Succeeded,
    /// The script exited with a failure status (`None` if killed by a signal).
    ScriptFailed {
        /// The exit status.
        code: Option<i32>,
    },
    /// A `.rsc` session script stopped on an error of its own, such as an
    /// `expect` that timed out; the host's output names the step. It has no
    /// exit status, so it is not reported as one.
    StepFailed,
    /// `ssh` exited with 255 on its own account: it could not connect or log in,
    /// or the connection dropped.
    ConnectionFailed,
    /// The host exceeded its time limit.
    TimedOut,
    /// The run was cancelled.
    Cancelled,
    /// The client could not be started for this host. A
    /// [`ScriptEvent::NotStarted`] says why, unless waiting for it failed.
    NotStarted,
}

/// Why a host's client could not be started.
///
/// Typed so the GUI can translate the reason; the `detail` fields carry the
/// untranslated text of the underlying error, which never holds a secret.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum LaunchError {
    /// `ssh` is not on `PATH`.
    #[error("ssh was not found")]
    SshNotFound,
    /// `python3` is not on `PATH`.
    #[error("python3 was not found")]
    PythonNotFound,
    /// The Python found cannot import `winrm`: outside a sandbox `python3`
    /// lacks the library, inside one the `pywinrm` component is not installed.
    #[error("the pywinrm library is not installed")]
    PyWinRmNotInstalled,
    /// A WinRM host has no password; the helper cannot log in without one.
    #[error("WinRM needs a password; none is saved for this host")]
    NoWinRmPassword,
    /// The host's `ssh` arguments were refused.
    #[error("the host cannot be reached with ssh: {detail}")]
    InvalidTarget {
        /// Why, untranslated.
        detail: String,
    },
    /// The askpass files for the passwords could not be written.
    #[error("the password could not be handed to ssh: {detail}")]
    PasswordNotStaged {
        /// Why, untranslated.
        detail: String,
    },
    /// The SSH tunnel to a WinRM host's jump host did not come up.
    #[error("the SSH tunnel could not be opened: {detail}")]
    TunnelFailed {
        /// Why, untranslated.
        detail: String,
    },
    /// The WinRM helper's request could not be encoded.
    #[error("the WinRM request could not be prepared: {detail}")]
    RequestNotEncoded {
        /// Why, untranslated.
        detail: String,
    },
    /// The client process could not be spawned.
    #[error("{program} could not be started: {detail}")]
    SpawnFailed {
        /// The program's path.
        program: String,
        /// Why, untranslated.
        detail: String,
    },
    /// The host is Production and the run was not confirmed for production.
    #[error("the host is a production host and the run was not confirmed for production")]
    ProductionNotConfirmed,
    /// A `.rsc` session script needs an interactive SSH shell, not WinRM.
    #[error("a session script needs an SSH connection")]
    SessionNeedsSsh,
}

/// Which pipe an output line came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputStream {
    /// Standard output.
    Stdout,
    /// Standard error, including messages from `ssh` itself.
    Stderr,
}

/// Progress of a run. `host` is an index into the list passed to [`run_script`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScriptEvent {
    /// The host has started.
    Started {
        /// The host.
        host: usize,
    },
    /// The host printed a line.
    Output {
        /// The host.
        host: usize,
        /// The pipe it came from.
        stream: OutputStream,
        /// The line, without control characters.
        line: String,
    },
    /// The host passed [`MAX_OUTPUT_BYTES_PER_HOST`]; later output is dropped.
    OutputTruncated {
        /// The host.
        host: usize,
    },
    /// The host's client could not be started. A
    /// [`ScriptEvent::Finished`] with [`ScriptOutcome::NotStarted`] follows.
    NotStarted {
        /// The host.
        host: usize,
        /// Why.
        reason: LaunchError,
    },
    /// The host has finished.
    Finished {
        /// The host.
        host: usize,
        /// How it ended.
        outcome: ScriptOutcome,
    },
}

/// Receives events, from several threads at once.
pub type ScriptEventSink = Arc<dyn Fn(ScriptEvent) + Send + Sync>;

/// Runs `script` on every host and returns when all have finished.
///
/// Blocks, so keep it off the GTK main thread.
pub fn run_script(
    script: &Arc<Vec<u8>>,
    hosts: &[RemoteHost],
    options: &RunOptions,
    on_event: &ScriptEventSink,
) {
    let has_winrm = hosts
        .iter()
        .any(|h| matches!(h.transport, ScriptTransport::WinRm(_)));
    let programs = Programs {
        ssh: crate::which::find_in_path("ssh"),
        // Never read without a WinRM host, so an SSH-only run starts no probe.
        python: if has_winrm {
            winrm_python()
        } else {
            Err(LaunchError::PythonNotFound)
        },
    };
    run_script_with(&programs, script, hosts, options, on_event);
}

/// The local programs a run can use.
struct Programs {
    ssh: Option<PathBuf>,
    /// A Python that can import `winrm`, or why there is none.
    python: Result<PathBuf, LaunchError>,
}

/// The Python that runs [`WINRM_HELPER`].
///
/// Inside a sandbox it is the `pywinrm` component's wrapper, a `python3` that
/// sees the component's site-packages; outside one it is `python3` from `PATH`.
fn winrm_python() -> Result<PathBuf, LaunchError> {
    let python = if crate::is_sandboxed() {
        crate::cli_download::get_component(crate::cli_download::PYWINRM_COMPONENT)
            .and_then(crate::cli_download::DownloadableComponent::find_installed_binary)
            .ok_or(LaunchError::PyWinRmNotInstalled)?
    } else {
        crate::which::find_in_path("python3").ok_or(LaunchError::PythonNotFound)?
    };
    probe_winrm(python)
}

/// How long `python -c "import winrm"` may take.
const WINRM_PROBE_TIMEOUT: Duration = Duration::from_secs(10);

/// Refuses `python` when it cleanly fails to import `winrm`, so a missing
/// library is named before the run instead of as each host's ImportError.
///
/// A probe that cannot be spawned, polled or finished in time passes: the
/// real launch then reports what is wrong.
fn probe_winrm(python: PathBuf) -> Result<PathBuf, LaunchError> {
    let child = Command::new(&python)
        .args(["-c", "import winrm"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    let child = match child {
        Ok(child) => child,
        Err(error) => {
            tracing::debug!(%error, "the pywinrm probe could not start");
            return Ok(python);
        }
    };
    match crate::proc::wait_bounded(child, WINRM_PROBE_TIMEOUT, "pywinrm probe") {
        Ok(crate::proc::Waited::Exited(output)) if !output.status.success() => {
            Err(LaunchError::PyWinRmNotInstalled)
        }
        Ok(_) => Ok(python),
        Err(error) => {
            tracing::debug!(%error, "the pywinrm probe could not be polled");
            Ok(python)
        }
    }
}

fn run_script_with(
    programs: &Programs,
    script: &Arc<Vec<u8>>,
    hosts: &[RemoteHost],
    options: &RunOptions,
    on_event: &ScriptEventSink,
) {
    let workers = options.parallel.clamp(1, MAX_PARALLEL).min(hosts.len());
    let next = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some(host) = hosts.get(index) else {
                        break;
                    };
                    let outcome = if options.cancel.load(Ordering::Relaxed) {
                        ScriptOutcome::Cancelled
                    } else if host.production && !options.production_confirmed {
                        not_started(index, LaunchError::ProductionNotConfirmed, on_event)
                    } else {
                        on_event(ScriptEvent::Started { host: index });
                        run_host(programs, script, index, host, options, on_event)
                    };
                    on_event(ScriptEvent::Finished {
                        host: index,
                        outcome,
                    });
                }
            });
        }
    });
}

fn not_started(host: usize, reason: LaunchError, on_event: &ScriptEventSink) -> ScriptOutcome {
    on_event(ScriptEvent::NotStarted { host, reason });
    ScriptOutcome::NotStarted
}

/// One host's client process, ready to start.
struct Launch {
    program: PathBuf,
    args: Vec<String>,
    env: Vec<(String, String)>,
    /// Written to stdin ahead of the script.
    preamble: Zeroizing<Vec<u8>>,
    /// How long the client gets to clean up after stdin closes.
    stop_grace: Duration,
    /// Held to the end of the run: dropping it removes the secret files.
    _files: SecretFiles,
    /// Held to the end of the run: dropping it closes the tunnel.
    _tunnel: Option<SshTunnel>,
}

fn ssh_launch(
    programs: &Programs,
    target: &SshTarget,
    credentials: &DeployCredentials,
    accept_new: bool,
) -> Result<Launch, LaunchError> {
    let program = programs.ssh.clone().ok_or(LaunchError::SshNotFound)?;
    let mut args =
        ssh_key_setup::remote_command_args(target, credentials.password.is_some(), REMOTE_COMMAND)
            .map_err(|error| LaunchError::InvalidTarget {
                detail: error.to_string(),
            })?;
    if accept_new {
        accept_new_host_keys(&mut args);
    }
    let mut files = SecretFiles::default();
    let mut env = ssh_key_setup::stage_password_env(
        &credentials.jump_host_passwords,
        credentials.password.as_ref(),
        &mut files,
    )
    .map_err(|error| LaunchError::PasswordNotStaged {
        detail: error.to_string(),
    })?;
    ssh_key_setup::ensure_askpass_display(&mut env);
    Ok(Launch {
        program,
        args,
        env,
        preamble: Zeroizing::default(),
        stop_grace: Duration::ZERO,
        _files: files,
        _tunnel: None,
    })
}

/// The first stdin line of [`WINRM_HELPER`].
#[derive(serde::Serialize)]
struct WinRmHeader<'a> {
    endpoint: &'a str,
    username: &'a str,
    password: &'a str,
    certificates: &'a str,
}

/// The most bytes [`winrm_preamble`] can write for `header`.
///
/// JSON escapes a byte into at most six (`\u001f`), and the keys, quotes and
/// punctuation fit in the fixed part.
fn winrm_preamble_capacity(header: &WinRmHeader<'_>) -> usize {
    let fields = header.endpoint.len()
        + header.username.len()
        + header.password.len()
        + header.certificates.len();
    fields * 6 + 128
}

/// The JSON header line holding the password, in one buffer that never grows.
///
/// A `Vec` that reallocates frees its old storage without zeroing it, and
/// `serde_json::to_vec` grows from a small start, so each step would leave a
/// copy of the password behind. Reserving the worst case first keeps the only
/// copy in the `Zeroizing` buffer.
fn winrm_preamble(header: &WinRmHeader<'_>) -> Result<Zeroizing<Vec<u8>>, LaunchError> {
    let mut preamble = Zeroizing::new(Vec::with_capacity(winrm_preamble_capacity(header)));
    serde_json::to_writer(&mut *preamble, header).map_err(|e| LaunchError::RequestNotEncoded {
        detail: e.to_string(),
    })?;
    preamble.push(b'\n');
    Ok(preamble)
}

fn winrm_launch(
    programs: &Programs,
    target: &WinRmTarget,
    accept_new: bool,
) -> Result<Launch, LaunchError> {
    let program = programs.python.clone()?;
    let password = target
        .password
        .as_ref()
        .ok_or(LaunchError::NoWinRmPassword)?;

    let tunnel_failed = |e: ssh_tunnel::SshTunnelError| LaunchError::TunnelFailed {
        detail: e.to_string(),
    };
    let tunnel = target
        .tunnel
        .as_ref()
        .map(|params| {
            let relaxed;
            let params = if accept_new {
                let mut copy = params.clone();
                accept_new_host_keys(&mut copy.extra_args);
                relaxed = copy;
                &relaxed
            } else {
                params
            };
            let mut tunnel = ssh_tunnel::create_tunnel(params).map_err(tunnel_failed)?;
            ssh_tunnel::wait_for_tunnel_ready(
                &mut tunnel,
                ssh_tunnel::TUNNEL_READY_ATTEMPTS,
                ssh_tunnel::TUNNEL_READY_INTERVAL,
            )
            .map_err(tunnel_failed)?;
            Ok::<_, LaunchError>(tunnel)
        })
        .transpose()?;
    let (host, port) = tunnel.as_ref().map_or_else(
        || (target.host.clone(), target.port),
        |tunnel| ("127.0.0.1".to_string(), tunnel.local_port()),
    );
    let scheme = if target.use_ssl { "https" } else { "http" };
    let host = if host.contains(':') {
        format!("[{host}]")
    } else {
        host
    };
    let header = WinRmHeader {
        endpoint: &format!("{scheme}://{host}:{port}/wsman"),
        username: &target.account,
        password: password.expose_secret(),
        certificates: if target.accept_invalid_certs {
            "ignore"
        } else {
            "validate"
        },
    };
    let preamble = winrm_preamble(&header)?;
    Ok(Launch {
        program,
        args: vec!["-c".to_string(), WINRM_HELPER.to_string()],
        env: Vec::new(),
        preamble,
        stop_grace: WINRM_STOP_GRACE,
        _files: SecretFiles::default(),
        _tunnel: tunnel,
    })
}

fn run_host(
    programs: &Programs,
    script: &Arc<Vec<u8>>,
    index: usize,
    host: &RemoteHost,
    options: &RunOptions,
    on_event: &ScriptEventSink,
) -> ScriptOutcome {
    let launched = match &host.transport {
        ScriptTransport::Ssh {
            target,
            credentials,
        } => ssh_launch(programs, target, credentials, options.accept_new_host_keys),
        ScriptTransport::WinRm(target) => {
            winrm_launch(programs, target, options.accept_new_host_keys)
        }
    };
    let mut launch = match launched {
        Ok(launch) => launch,
        Err(error) => return not_started(index, error, on_event),
    };

    let mut child = match Command::new(&launch.program)
        .args(&launch.args)
        .envs(std::mem::take(&mut launch.env))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(child) => child,
        Err(error) => {
            let reason = LaunchError::SpawnFailed {
                program: launch.program.display().to_string(),
                detail: error.to_string(),
            };
            return not_started(index, reason, on_event);
        }
    };

    let (release_stdin, hold_stdin) = mpsc::channel::<()>();
    let preamble = std::mem::take(&mut launch.preamble);
    if let Some(mut pipe) = child.stdin.take() {
        let script = Arc::clone(script);
        // A thread of its own: `ssh` may fill its output pipes before it has
        // read the whole script. A write error means `ssh` exited, which the
        // exit status reports. The pipe stays open until this function returns,
        // because its end of file is what stops the script (see REMOTE_COMMAND).
        std::thread::spawn(move || {
            let sent = pipe.write_all(&preamble).is_ok()
                && pipe.write_all(&script).is_ok()
                && pipe.write_all(&[0]).is_ok();
            drop(preamble);
            if sent {
                let _ = pipe.flush();
                let _ = hold_stdin.recv();
            }
        });
    }

    let budget = Arc::new(AtomicUsize::new(0));
    let exited_255 = Arc::new(AtomicBool::new(false));
    let (done_tx, done_rx) = mpsc::channel();
    let mut pumps = 0;
    if let Some(pipe) = child.stdout.take() {
        pumps += 1;
        spawn_pump(
            pipe,
            OutputStream::Stdout,
            index,
            &budget,
            &exited_255,
            on_event,
            &done_tx,
        );
    }
    if let Some(pipe) = child.stderr.take() {
        pumps += 1;
        spawn_pump(
            pipe,
            OutputStream::Stderr,
            index,
            &budget,
            &exited_255,
            on_event,
            &done_tx,
        );
    }
    drop(done_tx);

    let outcome = wait_for(&mut child, options, release_stdin, launch.stop_grace);

    let deadline = Instant::now() + OUTPUT_DRAIN;
    for _ in 0..pumps {
        let left = deadline.saturating_duration_since(Instant::now());
        if done_rx.recv_timeout(left).is_err() {
            break;
        }
    }
    if outcome == ScriptOutcome::ConnectionFailed && exited_255.load(Ordering::Relaxed) {
        return ScriptOutcome::ScriptFailed { code: Some(255) };
    }
    outcome
}

/// Waits for `child`, stopping it on timeout or cancellation.
fn wait_for(
    child: &mut Child,
    options: &RunOptions,
    release_stdin: mpsc::Sender<()>,
    stop_grace: Duration,
) -> ScriptOutcome {
    let outcome = match proc::poll_until(child, options.timeout, &options.cancel) {
        Ok(Polled::Exited(status)) => {
            return match status.code() {
                Some(0) => ScriptOutcome::Succeeded,
                Some(255) => ScriptOutcome::ConnectionFailed,
                code => ScriptOutcome::ScriptFailed { code },
            };
        }
        Ok(Polled::Cancelled) => ScriptOutcome::Cancelled,
        Ok(Polled::OutOfTime) => ScriptOutcome::TimedOut,
        Err(error) => {
            tracing::warn!(%error, "could not wait for the client");
            ScriptOutcome::NotStarted
        }
    };
    stop(child, release_stdin, stop_grace);
    outcome
}

/// Closes the client's stdin, gives it `grace` to clean up, then kills it.
fn stop(child: &mut Child, release_stdin: mpsc::Sender<()>, grace: Duration) {
    drop(release_stdin);
    if !matches!(
        proc::poll_until(child, grace, &AtomicBool::new(false)),
        Ok(Polled::Exited(_))
    ) {
        let _ = child.kill();
        let _ = child.wait();
    }
}

fn spawn_pump(
    pipe: impl Read + Send + 'static,
    stream: OutputStream,
    host: usize,
    budget: &Arc<AtomicUsize>,
    exited_255: &Arc<AtomicBool>,
    on_event: &ScriptEventSink,
    done: &mpsc::Sender<()>,
) {
    let budget = Arc::clone(budget);
    let exited_255 = Arc::clone(exited_255);
    let on_event = Arc::clone(on_event);
    let done = done.clone();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(pipe);
        let mut line = Vec::new();
        loop {
            line.clear();
            let read = reader
                .by_ref()
                .take(MAX_LINE_BYTES)
                .read_until(b'\n', &mut line);
            let count = match read {
                Ok(0) | Err(_) => break,
                Ok(count) => count,
            };
            if stream == OutputStream::Stderr
                && line.strip_suffix(b"\n").unwrap_or(&line) == SCRIPT_EXIT_255_MARKER
            {
                exited_255.store(true, Ordering::Relaxed);
                continue;
            }
            let used = budget.fetch_add(count, Ordering::Relaxed) + count;
            if used <= MAX_OUTPUT_BYTES_PER_HOST {
                on_event(ScriptEvent::Output {
                    host,
                    stream,
                    line: clean_line(&line),
                });
            } else if used - count <= MAX_OUTPUT_BYTES_PER_HOST {
                on_event(ScriptEvent::OutputTruncated { host });
            }
        }
        let _ = done.send(());
    });
}

/// Makes remote output safe to display: a hostile server must not be able to
/// send terminal escape sequences to the CLI's terminal.
///
/// Whole escape sequences go first, then every control character that is left
/// except tab, so a lone ESC never survives either.
fn clean_line(raw: &[u8]) -> String {
    crate::session::strip_ansi_escapes(&String::from_utf8_lossy(raw))
        .chars()
        .filter(|c| *c == '\t' || !c.is_control())
        .collect()
}

/// A question a `.rsc` session script asks while it runs.
///
/// The GUI answers it on the main thread and sends the value back. `None` means
/// the user cancelled, which stops the script on every host that asked.
#[derive(Debug)]
pub struct AskRequest {
    /// The host index in the run.
    pub host: usize,
    /// The host's display name.
    pub host_name: String,
    /// The question, after variable substitution.
    pub prompt: String,
    /// Whether the answer is shown; `false` for `ask … hide`.
    pub echo: bool,
    /// A pre-filled answer, if the script offers one.
    pub default: Option<String>,
    /// Where the answer goes.
    ///
    /// A plain `String`, not a `SecretString`, because it ends as a script
    /// variable: the answer is moved, never copied, from the dialog into
    /// [`ScriptEngine::on_ask_result`], which zeroizes every value when it is
    /// replaced or dropped. Only a visible answer is cached for other hosts. A
    /// receiver that sends an answer nobody takes wipes it itself.
    pub reply: mpsc::Sender<Option<String>>,
}

/// Receives [`AskRequest`]s from the session-script threads.
///
/// The callback must not block for long: it only hands the request to the
/// main thread, which shows the dialog and replies.
pub type AskSink = Arc<dyn Fn(AskRequest) + Send + Sync>;

/// Why a session script could not start.
#[derive(Debug, Error)]
pub enum SessionScriptError {
    /// The source did not parse.
    #[error("{0}")]
    Parse(#[from] crate::automation::ScriptParseError),
    /// The script drives the window's sessions, which this runner cannot do.
    #[error("the script starts or manages sessions, which a multi-host run cannot do")]
    NeedsSessionControl,
}

/// Runs a `.rsc` session script on every host and returns when all have
/// finished.
///
/// Each host gets its own interactive `ssh` shell and its own engine, driven
/// by a worker thread. `ask` questions are answered once and the answer is
/// reused for every host, so a fleet run shows one dialog per question rather
/// than one per host. The script's own `log` files are not written: the caller
/// receives every line through `on_event` and decides where it goes.
///
/// Blocks, so keep it off the GTK main thread.
///
/// # Errors
///
/// Returns [`SessionScriptError`] when the source does not parse or uses
/// session-management steps.
pub fn run_session_script(
    source: &str,
    hosts: &[RemoteHost],
    options: &RunOptions,
    ask: &AskSink,
    on_event: &ScriptEventSink,
) -> Result<(), SessionScriptError> {
    let ssh = crate::which::find_in_path("ssh");
    run_session_script_with(ssh.as_deref(), source, hosts, options, ask, on_event)
}

fn run_session_script_with(
    ssh: Option<&Path>,
    source: &str,
    hosts: &[RemoteHost],
    options: &RunOptions,
    ask: &AskSink,
    on_event: &ScriptEventSink,
) -> Result<(), SessionScriptError> {
    let program = crate::automation::parse_program(source)?;
    if ScriptEngine::new(program.clone()).uses_session_control() {
        return Err(SessionScriptError::NeedsSessionControl);
    }
    let cache = AskCache::default();
    let workers = options.parallel.clamp(1, MAX_PARALLEL).min(hosts.len());
    let next = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some(host) = hosts.get(index) else {
                        break;
                    };
                    let outcome = if options.cancel.load(Ordering::Relaxed) {
                        ScriptOutcome::Cancelled
                    } else if host.production && !options.production_confirmed {
                        not_started(index, LaunchError::ProductionNotConfirmed, on_event)
                    } else {
                        on_event(ScriptEvent::Started { host: index });
                        run_session_host(ssh, &program, index, host, options, &cache, ask, on_event)
                    };
                    on_event(ScriptEvent::Finished {
                        host: index,
                        outcome,
                    });
                }
            });
        }
    });
    Ok(())
}

/// The answer to each distinct **visible** question, shared by every host.
///
/// Hidden answers are never cached: an enable password can differ per host,
/// and sending one device's secret to another fails or locks the account.
/// The lock is held while the dialog is open, so two hosts that reach the same
/// question at once ask it once; a second question waits rather than opening a
/// second dialog.
#[derive(Default)]
struct AskCache {
    answers: Mutex<std::collections::HashMap<String, Option<String>>>,
}

impl AskCache {
    fn ask(
        &self,
        sink: &AskSink,
        host: usize,
        host_name: &str,
        prompt: &str,
        echo: bool,
        default: Option<&str>,
    ) -> Option<String> {
        let key = format!("{echo}\u{1f}{prompt}");
        let mut answers = self
            .answers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if echo && let Some(answer) = answers.get(&key) {
            return answer.clone();
        }
        let (reply, answer) = mpsc::channel();
        sink(AskRequest {
            host,
            host_name: host_name.to_string(),
            prompt: prompt.to_string(),
            echo,
            default: default.map(str::to_string),
            reply,
        });
        let value = answer.recv().ok().flatten();
        if echo {
            answers.insert(key, value.clone());
        }
        value
    }
}

/// The `ssh` client of one `.rsc` host, ready to start.
fn session_ssh_launch(
    ssh: Option<&Path>,
    target: &SshTarget,
    credentials: &DeployCredentials,
    accept_new: bool,
) -> Result<Launch, LaunchError> {
    let program = ssh.map(Path::to_path_buf).ok_or(LaunchError::SshNotFound)?;
    let mut args = ssh_key_setup::interactive_command_args(target, credentials.password.is_some())
        .map_err(|error| LaunchError::InvalidTarget {
            detail: error.to_string(),
        })?;
    if accept_new {
        accept_new_host_keys(&mut args);
    }
    let mut files = SecretFiles::default();
    let mut env = ssh_key_setup::stage_password_env(
        &credentials.jump_host_passwords,
        credentials.password.as_ref(),
        &mut files,
    )
    .map_err(|error| LaunchError::PasswordNotStaged {
        detail: error.to_string(),
    })?;
    ssh_key_setup::ensure_askpass_display(&mut env);
    Ok(Launch {
        program,
        args,
        env,
        preamble: Zeroizing::default(),
        // Closing stdin ends the remote shell; two seconds is the same grace
        // an interactive client gets to say goodbye.
        stop_grace: Duration::from_secs(2),
        _files: files,
        _tunnel: None,
    })
}

/// What a reader thread saw.
enum ReadEvent {
    Data(Vec<u8>),
    Closed,
}

/// One host of a `.rsc` run: an interactive `ssh` shell and its engine.
#[expect(
    clippy::too_many_lines,
    reason = "one event loop over the engine's pending kinds; splitting it would only move the loop"
)]
#[expect(
    clippy::too_many_arguments,
    reason = "one worker call site; each argument is a distinct piece of the run"
)]
fn run_session_host(
    ssh: Option<&Path>,
    program: &ScriptProgram,
    index: usize,
    host: &RemoteHost,
    options: &RunOptions,
    cache: &AskCache,
    ask: &AskSink,
    on_event: &ScriptEventSink,
) -> ScriptOutcome {
    let launched = match &host.transport {
        ScriptTransport::Ssh {
            target,
            credentials,
        } => session_ssh_launch(ssh, target, credentials, options.accept_new_host_keys),
        ScriptTransport::WinRm(_) => Err(LaunchError::SessionNeedsSsh),
    };
    let mut launch = match launched {
        Ok(launch) => launch,
        Err(error) => return not_started(index, error, on_event),
    };

    let mut child = match Command::new(&launch.program)
        .args(&launch.args)
        .envs(std::mem::take(&mut launch.env))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(child) => child,
        Err(error) => {
            let reason = LaunchError::SpawnFailed {
                program: launch.program.display().to_string(),
                detail: error.to_string(),
            };
            return not_started(index, reason, on_event);
        }
    };

    let Some(stdin) = child.stdin.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return not_started(
            index,
            LaunchError::SpawnFailed {
                program: launch.program.display().to_string(),
                detail: "stdin was not captured".to_string(),
            },
            on_event,
        );
    };

    // Bounded, so a chatty host blocks its reader (and then ssh's pipe)
    // instead of queueing output the engine is not consuming.
    let (reader, chunks) = mpsc::sync_channel(256);
    if let Some(pipe) = child.stdout.take() {
        spawn_session_reader(pipe, reader.clone());
    }
    if let Some(pipe) = child.stderr.take() {
        spawn_session_reader(pipe, reader);
    }

    let budget = AtomicUsize::new(0);
    let truncated = AtomicBool::new(false);
    let mut engine = ScriptEngine::new(program.clone());
    let mut shell = SessionHost {
        stdin,
        last_line: String::new(),
        terminal: Terminal::new(),
        ask_result: AskOutcome::NotAsked,
        run: None,
        sink: on_event,
        host: index,
        budget: &budget,
        truncated: &truncated,
        cache,
        ask,
        host_name: &host.name,
    };
    let deadline = Instant::now() + options.timeout;
    let mut outcome = None;
    let mut line = String::new();
    let mut ansi_carry = String::new();
    let mut closed = 0usize;
    let mut engine_bytes = 0usize;

    // Let the login banner and the first prompt settle before the first step.
    // `getprompt` is answered from the last line received, and Cisco guard
    // steps (`if_goto $prompt /(config/`) are meaningless against an empty
    // buffer. A connection that closes here never reaches the script.
    let settle_until = (Instant::now() + Duration::from_secs(5)).min(deadline);
    let mut quiet_until = None;
    let mut connection_closed = false;
    loop {
        let now = Instant::now();
        if now >= settle_until || options.cancel.load(Ordering::Relaxed) {
            break;
        }
        match chunks.recv_timeout(Duration::from_millis(100)) {
            Ok(ReadEvent::Data(bytes)) => {
                if let Err(error) = feed_session_output(
                    &mut shell,
                    &mut engine,
                    &bytes,
                    &mut ansi_carry,
                    &mut line,
                    &mut engine_bytes,
                ) {
                    engine.finish(Some(error));
                    break;
                }
                quiet_until = Some(Instant::now() + Duration::from_millis(200));
            }
            Ok(ReadEvent::Closed) => {
                closed += 1;
                if closed == 2 {
                    connection_closed = true;
                    break;
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if quiet_until.is_some_and(|quiet| now >= quiet) {
                    break;
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                connection_closed = true;
                break;
            }
        }
    }
    if connection_closed {
        engine.finish(Some(
            "the connection closed before the script started".to_string(),
        ));
        outcome = Some(ScriptOutcome::ConnectionFailed);
    }

    'run: loop {
        engine.pump(&mut shell);
        if engine.is_finished() {
            break;
        }
        if options.cancel.load(Ordering::Relaxed) {
            outcome = Some(ScriptOutcome::Cancelled);
            engine.cancel();
            break;
        }
        if Instant::now() >= deadline {
            outcome = Some(ScriptOutcome::TimedOut);
            engine.cancel();
            break;
        }
        match engine.pending() {
            PendingKind::None => {}
            PendingKind::Ask => {
                let value = match std::mem::replace(&mut shell.ask_result, AskOutcome::NotAsked) {
                    AskOutcome::Answer(value) => value,
                    AskOutcome::NotAsked => None,
                };
                engine.on_ask_result(value);
            }
            PendingKind::Run => {
                let (command, timeout) = shell.run.take().unwrap_or_default();
                match run_local_command(&command, timeout) {
                    Ok((code, stdout)) => engine.on_run_result(code, stdout),
                    Err(error) => engine.finish(Some(error)),
                }
            }
            PendingKind::Wait => {
                let wait = match engine.current_step() {
                    Some(ScriptStep::Wait(ms)) => Duration::from_millis(u64::from(*ms)),
                    _ => Duration::ZERO,
                };
                if !sleep_unless_stopped(wait, options, deadline) {
                    outcome = Some(if options.cancel.load(Ordering::Relaxed) {
                        ScriptOutcome::Cancelled
                    } else {
                        ScriptOutcome::TimedOut
                    });
                    engine.cancel();
                    break;
                }
                engine.on_timer();
            }
            PendingKind::Expect | PendingKind::Capture | PendingKind::ReadLine => {
                let step_timeout = match engine.current_step() {
                    Some(
                        ScriptStep::Expect { timeout_ms, .. }
                        | ScriptStep::Capture { timeout_ms, .. }
                        | ScriptStep::ReadLine { timeout_ms, .. },
                    ) => Duration::from_millis(u64::from(
                        timeout_ms.unwrap_or(crate::automation::DEFAULT_TIMEOUT_MS),
                    )),
                    _ => Duration::from_millis(u64::from(crate::automation::DEFAULT_TIMEOUT_MS)),
                };
                let until = (Instant::now() + step_timeout).min(deadline);
                loop {
                    if options.cancel.load(Ordering::Relaxed) {
                        outcome = Some(ScriptOutcome::Cancelled);
                        engine.cancel();
                        break 'run;
                    }
                    let now = Instant::now();
                    if now >= deadline {
                        outcome = Some(ScriptOutcome::TimedOut);
                        engine.cancel();
                        break 'run;
                    }
                    if now >= until {
                        engine.on_timer();
                        break;
                    }
                    match chunks.recv_timeout(until - now) {
                        Ok(ReadEvent::Data(bytes)) => {
                            match feed_session_output(
                                &mut shell,
                                &mut engine,
                                &bytes,
                                &mut ansi_carry,
                                &mut line,
                                &mut engine_bytes,
                            ) {
                                Ok(true) => break,
                                Ok(false) => {}
                                Err(error) => {
                                    engine.finish(Some(error));
                                    break 'run;
                                }
                            }
                        }
                        Ok(ReadEvent::Closed) => {
                            closed += 1;
                            if closed == 2 {
                                if !engine.is_finished() {
                                    engine.finish(Some(
                                        "the connection closed before the script finished"
                                            .to_string(),
                                    ));
                                }
                                outcome = Some(ScriptOutcome::ConnectionFailed);
                                break 'run;
                            }
                        }
                        Err(mpsc::RecvTimeoutError::Timeout) => {
                            // The step and the host can reach their deadlines
                            // together; the host's limit is the one the user
                            // set, so it must say Timed out, not a step error.
                            if options.cancel.load(Ordering::Relaxed) {
                                outcome = Some(ScriptOutcome::Cancelled);
                                engine.cancel();
                                break 'run;
                            }
                            if Instant::now() >= deadline {
                                outcome = Some(ScriptOutcome::TimedOut);
                                engine.cancel();
                                break 'run;
                            }
                            engine.on_timer();
                            break;
                        }
                        Err(mpsc::RecvTimeoutError::Disconnected) => {
                            if !engine.is_finished() {
                                engine.finish(Some(
                                    "the connection closed before the script finished".to_string(),
                                ));
                            }
                            outcome = Some(ScriptOutcome::ConnectionFailed);
                            break 'run;
                        }
                    }
                }
            }
            PendingKind::StartSession | PendingKind::SelectSession => {
                engine.finish(Some(
                    "the script manages sessions, which a multi-host run cannot do".to_string(),
                ));
            }
        }
    }

    if outcome.is_none() {
        if let Some(error) = engine.error() {
            shell.emit(&format!("Script stopped: {error}"));
            outcome = Some(ScriptOutcome::StepFailed);
        } else {
            outcome = Some(ScriptOutcome::Succeeded);
        }
    }
    if !line.is_empty() {
        shell.emit(&line);
    }
    drop(shell);
    stop_session_child(&mut child, launch.stop_grace);
    // The client's own exit status is not the script's: closing its stdin after
    // a finished script makes `ssh` leave with a signal or 255. A connection
    // that dropped before the script finished is the path that reports
    // `ConnectionFailed`.
    outcome.unwrap_or(ScriptOutcome::NotStarted)
}

/// Reads one of the session's pipes into the driver.
fn spawn_session_reader(mut pipe: impl Read + Send + 'static, tx: mpsc::SyncSender<ReadEvent>) {
    std::thread::spawn(move || {
        let mut buffer = [0u8; 8192];
        loop {
            match pipe.read(&mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(count) => {
                    if tx.send(ReadEvent::Data(buffer[..count].to_vec())).is_err() {
                        return;
                    }
                }
            }
        }
        let _ = tx.send(ReadEvent::Closed);
    });
}

/// Whether an `ask` is the bundled "save this transcript to a local file"
/// confirmation.
///
/// The phrasing is deliberately specific: the file-save questions say both
/// “save” and “another path”, while the write guards say APPLY/ERASE and the
/// hidden enable-password question says neither.
fn is_save_prompt(prompt: &str) -> bool {
    let prompt = prompt.to_lowercase();
    prompt.contains("save") && prompt.contains("another path")
}

/// What a host's `ask` produced; `Answer(None)` is a cancelled dialog.
enum AskOutcome {
    NotAsked,
    Answer(Option<String>),
}

/// One host's engine host: writes to the shell and reports output.
struct SessionHost<'a> {
    stdin: ChildStdin,
    /// The last non-empty output line, for `getprompt`.
    last_line: String,
    /// Tracks the cursor so a device's terminal queries get a real answer.
    terminal: Terminal,
    ask_result: AskOutcome,
    run: Option<(String, Option<u32>)>,
    sink: &'a ScriptEventSink,
    host: usize,
    budget: &'a AtomicUsize,
    truncated: &'a AtomicBool,
    cache: &'a AskCache,
    ask: &'a AskSink,
    host_name: &'a str,
}

impl SessionHost<'_> {
    /// Writes bytes to the shell and flushes them.
    fn write(&mut self, bytes: &[u8]) {
        let _ = self.stdin.write_all(bytes);
        let _ = self.stdin.flush();
    }

    /// Remembers the last non-empty line, which `getprompt` returns.
    fn note(&mut self, text: &str) {
        if let Some(last) = text
            .rsplit('\n')
            .map(str::trim)
            .find(|line| !line.is_empty())
        {
            self.last_line = last.to_string();
        }
    }

    /// Sends one line to the results view, within the per-host budget.
    fn emit(&self, line: &str) {
        let used = self.budget.fetch_add(line.len() + 1, Ordering::Relaxed) + line.len() + 1;
        if used <= MAX_OUTPUT_BYTES_PER_HOST {
            (self.sink)(ScriptEvent::Output {
                host: self.host,
                stream: OutputStream::Stdout,
                line: line.to_string(),
            });
        } else if used - line.len() - 1 <= MAX_OUTPUT_BYTES_PER_HOST
            && !self.truncated.swap(true, Ordering::Relaxed)
        {
            (self.sink)(ScriptEvent::OutputTruncated { host: self.host });
        }
    }
}

impl ScriptHost for SessionHost<'_> {
    fn send(&mut self, sequence: &KeySequence) {
        for element in &sequence.elements {
            match element {
                KeyElement::Text(text) => {
                    let _ = self.stdin.write_all(text.as_bytes());
                }
                KeyElement::SpecialKey(key) => {
                    let _ = self.stdin.write_all(key.to_vte_bytes());
                }
                KeyElement::Wait(ms) => {
                    std::thread::sleep(Duration::from_millis(u64::from(*ms)));
                }
                KeyElement::Variable(name) => {
                    // `ScriptEngine::substitute_sequence` replaces every
                    // variable before a sequence gets here and drops one with
                    // no value, so this is a guard, not a path: typing the
                    // variable's *name* into a device CLI is never the intent.
                    self.emit(&format!(
                        "Variable ${{{name}}} has no value; nothing was sent for it."
                    ));
                }
            }
        }
        let _ = self.stdin.flush();
    }

    fn print_message(&mut self, text: &str) {
        for line in text.lines() {
            self.emit(line);
        }
    }

    fn set_log(&mut self, _path: Option<&str>, _tail: &[u8]) -> bool {
        // The run already writes every line to its own per-host file; a second
        // log written by the script would duplicate it and could land anywhere.
        true
    }

    fn get_prompt(&mut self) -> Option<String> {
        let line = self.last_line.trim();
        (!line.is_empty()).then(|| line.to_string())
    }

    fn set_caption(&mut self, _title: &str) {}

    fn ask(&mut self, prompt: &str, echo: bool, default: Option<&str>) {
        // The bundled save scripts ask for a local log file. This run writes
        // its own per-host log and ignores that file, so the question only
        // gates the read; answer it and say where the output really goes.
        // Hidden questions (enable passwords) and APPLY/ERASE guards do not
        // match the save wording and are still asked.
        if echo && is_save_prompt(prompt) {
            self.emit("Save prompt answered yes; this run writes its own per-host log.");
            self.ask_result = AskOutcome::Answer(Some("yes".to_string()));
            return;
        }
        // Blocking here is what keeps the engine's `pump` honest: the answer is
        // handed back after `pump` returns, because the engine is borrowed.
        self.ask_result = AskOutcome::Answer(self.cache.ask(
            self.ask,
            self.host,
            self.host_name,
            prompt,
            echo,
            default,
        ));
    }

    fn message(&mut self, text: &str, _ok_button: bool) {
        for line in text.lines() {
            self.emit(line);
        }
    }

    fn start_session(&mut self, _selector: &str, _manual_login: bool, _cluster: Option<&str>) {}
    fn select_session(&mut self, _selector: &str) {}
    fn stop_session(&mut self, _session: &str) {}
    fn split(&mut self, _first: &str, _second: &str, _vertical: bool) {}
    fn unsplit(&mut self, _session: &str) {}
    fn to_window(&mut self, _session: &str) {}
    fn to_tab(&mut self, _session: &str) {}

    fn run_command(&mut self, command: &str, timeout_ms: Option<u32>) {
        self.run = Some((command.to_string(), timeout_ms));
    }
}

/// Splits a cleaned chunk into lines and sends each complete line.
fn emit_lines(host: &SessionHost<'_>, text: &str, line: &mut String) {
    for ch in text.chars() {
        if ch == '\n' {
            host.emit(line);
            line.clear();
        } else {
            line.push(ch);
        }
    }
}

/// Strips and feeds one output chunk; returns `true` when the pending step was
/// satisfied, and an error when the host printed more than this run keeps.
fn feed_session_output(
    shell: &mut SessionHost<'_>,
    engine: &mut ScriptEngine,
    bytes: &[u8],
    ansi_carry: &mut String,
    line: &mut String,
    engine_bytes: &mut usize,
) -> Result<bool, String> {
    let raw = format!("{ansi_carry}{}", String::from_utf8_lossy(bytes));
    let (complete, carry) = split_incomplete_escape(&raw);
    *ansi_carry = carry.to_string();
    let reply = shell.terminal.feed(complete);
    if !reply.is_empty() {
        shell.write(&reply);
    }
    let text = strip_controls(complete);
    *engine_bytes += text.len();
    if *engine_bytes > MAX_OUTPUT_BYTES_PER_HOST {
        return Err("the host printed more output than this run keeps".to_string());
    }
    shell.note(&text);
    emit_lines(shell, &text, line);
    Ok(engine.on_output(text.as_bytes()))
}

/// Splits at a trailing escape sequence that continues in the next read, so
/// both stripping and cursor tracking see whole sequences only.
fn split_incomplete_escape(text: &str) -> (&str, &str) {
    let Some(start) = text.rfind('\x1b') else {
        return (text, "");
    };
    if escape_complete(&text[start..]) {
        (text, "")
    } else {
        (&text[..start], &text[start..])
    }
}

/// A cursor-only terminal model, enough to answer the queries a device CLI
/// uses to learn the screen size.
///
/// A real VTE answers a cursor position report; without one, MikroTik's login
/// prints `ESC Z … ESC[6n`, waits for the terminal, and never shows a prompt.
struct Terminal {
    rows: u16,
    cols: u16,
    row: u16,
    col: u16,
}

impl Terminal {
    fn new() -> Self {
        Self {
            rows: 24,
            cols: 80,
            row: 1,
            col: 1,
        }
    }

    /// Feeds a whole output chunk and returns the replies to write back.
    fn feed(&mut self, text: &str) -> Vec<u8> {
        let mut reply = Vec::new();
        let mut chars = text.chars().peekable();
        while let Some(ch) = chars.next() {
            match ch {
                '\x1b' => match chars.next() {
                    Some('[') => {
                        let mut params = String::new();
                        let mut final_char = None;
                        while let Some(&c) = chars.peek() {
                            chars.next();
                            if ('@'..='~').contains(&c) {
                                final_char = Some(c);
                                break;
                            }
                            params.push(c);
                        }
                        if let Some(final_char) = final_char {
                            self.csi(&params, final_char, &mut reply);
                        }
                    }
                    Some('Z') => reply.extend_from_slice(b"\x1b[?1;2c"),
                    Some(']') => {
                        let mut previous = '\0';
                        for c in chars.by_ref() {
                            if c == '\x07' || (previous == '\x1b' && c == '\\') {
                                break;
                            }
                            previous = c;
                        }
                    }
                    Some('P' | '^' | '_' | 'X') => {
                        let mut previous = '\0';
                        for c in chars.by_ref() {
                            if previous == '\x1b' && c == '\\' {
                                break;
                            }
                            previous = c;
                        }
                    }
                    Some(_) | None => {}
                },
                '\r' => self.col = 1,
                '\n' => self.row = (self.row + 1).min(self.rows),
                '\x08' => self.col = self.col.saturating_sub(1).max(1),
                c if !c.is_control() => {
                    self.col += 1;
                    if self.col > self.cols {
                        self.col = 1;
                        self.row = (self.row + 1).min(self.rows);
                    }
                }
                _ => {}
            }
        }
        reply
    }

    fn csi(&mut self, params: &str, final_char: char, reply: &mut Vec<u8>) {
        let private = params.starts_with('?');
        let numbers: Vec<u16> = params
            .trim_start_matches('?')
            .split(';')
            .filter_map(|part| part.parse().ok())
            .collect();
        let count = numbers.first().copied().unwrap_or(1).max(1);
        match final_char {
            'A' => self.row = self.row.saturating_sub(count).max(1),
            'B' => self.row = (self.row + count).min(self.rows),
            'C' => self.col = (self.col + count).min(self.cols),
            'D' => self.col = self.col.saturating_sub(count).max(1),
            'H' | 'f' => {
                self.row = numbers.first().copied().unwrap_or(1).clamp(1, self.rows);
                self.col = numbers.get(1).copied().unwrap_or(1).clamp(1, self.cols);
            }
            'n' if count == 6 => {
                let private = if private { "?" } else { "" };
                reply.extend_from_slice(
                    format!("\x1b[{private}{};{}R", self.row, self.col).as_bytes(),
                );
            }
            'n' if count == 5 => reply.extend_from_slice(b"\x1b[0n"),
            // Device attributes (DA1), as a VT100 with advanced video.
            'c' => reply.extend_from_slice(b"\x1b[?1;2c"),
            _ => {}
        }
    }
}

/// Whether the escape sequence beginning at the start of `sequence` is whole.
fn escape_complete(sequence: &str) -> bool {
    let mut chars = sequence.chars();
    if chars.next() != Some('\x1b') {
        return true;
    }
    match chars.next() {
        None => false,
        Some('[') => chars.any(|c| ('@'..='~').contains(&c)),
        Some(']') => {
            let mut previous = '\0';
            for c in chars {
                if c == '\x07' || (previous == '\x1b' && c == '\\') {
                    return true;
                }
                previous = c;
            }
            false
        }
        Some('P' | '^' | '_' | 'X') => {
            let mut previous = '\0';
            for c in chars {
                if previous == '\x1b' && c == '\\' {
                    return true;
                }
                previous = c;
            }
            false
        }
        Some(_) => true,
    }
}

/// Strips complete escape sequences and every control character a terminal
/// would not show.
fn strip_controls(text: &str) -> String {
    crate::session::strip_ansi_escapes(text)
        .chars()
        .filter(|c| *c == '\n' || *c == '\t' || !c.is_control())
        .collect()
}

/// Sleeps `wait`, returning `false` when the run was stopped first.
fn sleep_unless_stopped(wait: Duration, options: &RunOptions, deadline: Instant) -> bool {
    let mut left = wait;
    while !left.is_zero() {
        if options.cancel.load(Ordering::Relaxed) || Instant::now() >= deadline {
            return false;
        }
        let step = left.min(Duration::from_millis(50));
        std::thread::sleep(step);
        left = left.saturating_sub(step);
    }
    true
}

/// Runs a `.rsc` `run` command locally, as the session runner does.
fn run_local_command(command: &str, timeout_ms: Option<u32>) -> Result<(i32, String), String> {
    let mut process = Command::new("sh");
    process
        .arg("-c")
        .arg(command)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for var in SCRUBBED_ENV_VARS {
        process.env_remove(var);
    }
    let child = process
        .spawn()
        .map_err(|error| format!("Command failed: {error}"))?;
    // ponytail: a command that fills a pipe before exiting stalls until the
    // timeout; the GUI session runner drains on an async task. Fine for the
    // short `run` commands the bundled scripts use.
    let budget = Duration::from_millis(u64::from(timeout_ms.unwrap_or(RUN_TIMEOUT_CEILING_MS)));
    match proc::wait_bounded(child, budget, "script run") {
        Ok(crate::proc::Waited::Exited(output)) => Ok((
            output.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&output.stdout).into_owned(),
        )),
        Ok(crate::proc::Waited::TimedOut) => {
            Err(format!("Command timed out after {}ms", budget.as_millis()))
        }
        Err(error) => Err(format!("Command failed: {error}")),
    }
}

/// Closes the shell, gives it a moment to leave, then kills it.
fn stop_session_child(child: &mut Child, grace: Duration) {
    let never = AtomicBool::new(false);
    if !matches!(
        proc::poll_until(child, grace, &never),
        Ok(Polled::Exited(_))
    ) {
        let _ = child.kill();
        let _ = child.wait();
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;
    use std::sync::{Mutex, OnceLock};

    use super::*;

    /// A stand-in for `ssh` whose behaviour is chosen by the destination, the
    /// second-to-last argument. Written once and probed before use, because
    /// another test forking while the file is open for writing makes exec fail
    /// with ETXTBSY.
    fn stub() -> &'static Path {
        static STUB: OnceLock<(tempfile::TempDir, PathBuf)> = OnceLock::new();
        let (_, path) = STUB.get_or_init(|| {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("ssh");
            let body = r#"#!/bin/bash
# A session-script run has no remote command, so its destination is the last
# argument; `shell` is the interactive stand-in used by those tests.
case "${!#}" in
shell)
  # No PTY here, so the `\r` an ENTER key sends must be read as a line end
  # the way a remote PTY would translate it. `read` splits on the CR itself:
  # BSD `tr` buffers its output to a pipe, so a `tr` filter never echoes.
  printf 'shell# '
  while IFS= read -r -d $'\r' line; do
    printf '%s\r\n' "$line"
    printf 'shell# '
  done
  exit 0
  ;;
esac
for last in "$@"; do dest="$prev"; prev="$last"; done
case "$dest" in
  down) echo "ssh: connect failed" >&2; exit 255 ;;
esac
IFS= read -r -d "" script
case "$dest" in
  echo-script) printf %s "$script" ;;
  both) echo out; echo err >&2 ;;
  fail) exit 3 ;;
  script255) printf '\036rustconn-script-exit-255\n' >&2; exit 255 ;;
  slow) sleep 30 ;;
  escape) printf 'a\033]0;x\007b\n' ;;
  color) printf 'a\033[31mb\n' ;;
  flood) yes aaaaaaaaaaaaaaaa | head -c 5000000 ;;
esac
"#;
            std::fs::write(&path, body).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            for _ in 0..200 {
                if Command::new(&path)
                    .arg("x")
                    .arg("y")
                    .stdin(Stdio::null())
                    .status()
                    .is_ok()
                {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            (dir, path)
        });
        path
    }

    /// `python3` running against a stand-in `winrm` module. The script's text
    /// picks the behaviour; `None` when this machine has no Python.
    fn python_stub() -> Option<&'static Path> {
        static STUB: OnceLock<Option<(tempfile::TempDir, PathBuf)>> = OnceLock::new();
        let made = STUB.get_or_init(|| {
            let python = crate::which::find_in_path("python3")?;
            let dir = tempfile::tempdir().ok()?;
            let module = dir.path().join("winrm");
            std::fs::create_dir(&module).ok()?;
            std::fs::write(module.join("__init__.py"), "").ok()?;
            std::fs::write(
                module.join("exceptions.py"),
                "class WinRMOperationTimeoutError(Exception):\n    pass\n",
            )
            .ok()?;
            std::fs::write(
                module.join("protocol.py"),
                r#"
import base64, time
from winrm.exceptions import WinRMOperationTimeoutError
class Protocol:
    def __init__(self, endpoint, transport, username, password, server_cert_validation, read_timeout_sec, operation_timeout_sec):
        if password != "s3cret":
            raise Exception("401 unauthorized")
        self.info = "%s %s %s" % (endpoint, username, server_cert_validation)
        self.data = ""
        self.closed_file = None
    def open_shell(self):
        return "shell"
    def run_command(self, shell, command, args):
        self.command = command
        return "cmd"
    def send_command_input(self, shell, cmd, text, end=False):
        self.data += text
    def get_command_output_raw(self, shell, cmd):
        script = base64.b64decode(self.data).decode()
        if script.startswith("slow:"):
            self.closed_file = script[5:].strip()
            time.sleep(0.05)
            raise WinRMOperationTimeoutError()
        code = int(script[5:]) if script.startswith("exit:") else 0
        return (("%s|%s|%s\n" % (self.command, self.info, script)).encode(), b"", code, True)
    def cleanup_command(self, shell, cmd):
        pass
    def close_shell(self, shell):
        if self.closed_file:
            open(self.closed_file, "w").close()
"#,
            )
            .ok()?;
            let path = dir.path().join("python3");
            std::fs::write(
                &path,
                format!(
                    "#!/bin/sh\nPYTHONPATH='{}' exec '{}' \"$@\"\n",
                    dir.path().display(),
                    python.display()
                ),
            )
            .ok()?;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).ok()?;
            for _ in 0..200 {
                if Command::new(&path).arg("-c").arg("pass").status().is_ok() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Some((dir, path))
        });
        made.as_ref().map(|(_, path)| path.as_path())
    }

    fn windows(password: &str) -> RemoteHost {
        RemoteHost {
            name: "win".to_string(),
            production: false,
            transport: ScriptTransport::WinRm(WinRmTarget {
                host: "win.lan".to_string(),
                port: 5985,
                account: "CORP\\alice".to_string(),
                password: Some(SecretString::from(password.to_string())),
                use_ssl: false,
                accept_invalid_certs: false,
                tunnel: None,
            }),
        }
    }

    #[test]
    fn a_powershell_script_runs_over_winrm() {
        if python_stub().is_none() {
            return;
        }
        let events = run(&[windows("s3cret")], &RunOptions::default(), "Get-Date");
        assert_eq!(
            lines(&events, 0),
            ["powershell|http://win.lan:5985/wsman CORP\\alice validate|Get-Date"]
        );
        assert_eq!(outcome(&events, 0), ScriptOutcome::Succeeded);
    }

    #[test]
    fn a_powershell_exit_code_is_reported() {
        if python_stub().is_none() {
            return;
        }
        let events = run(&[windows("s3cret")], &RunOptions::default(), "exit:7");
        assert_eq!(
            outcome(&events, 0),
            ScriptOutcome::ScriptFailed { code: Some(7) }
        );
        let events = run(&[windows("s3cret")], &RunOptions::default(), "exit:255");
        assert_eq!(
            outcome(&events, 0),
            ScriptOutcome::ScriptFailed { code: Some(255) }
        );
    }

    #[test]
    fn a_rejected_winrm_login_is_a_connection_failure() {
        if python_stub().is_none() {
            return;
        }
        let events = run(&[windows("wrong")], &RunOptions::default(), "x");
        assert_eq!(outcome(&events, 0), ScriptOutcome::ConnectionFailed);
        let text = lines(&events, 0).join(" ");
        assert!(text.contains("401"), "{text}");
        assert!(
            !text.contains("wrong"),
            "the password stays out of the output"
        );
    }

    #[test]
    fn a_winrm_host_with_no_password_is_not_started() {
        let mut host = windows("x");
        if let ScriptTransport::WinRm(target) = &mut host.transport {
            target.password = None;
        }
        let events = run(&[host], &RunOptions::default(), "x");
        assert_eq!(outcome(&events, 0), ScriptOutcome::NotStarted);
        // Without python3 that is found first.
        let expected = if python_stub().is_some() {
            LaunchError::NoWinRmPassword
        } else {
            LaunchError::PythonNotFound
        };
        assert_eq!(not_started_reason(&events, 0), Some(expected));
    }

    #[test]
    fn the_winrm_probe_accepts_a_python_with_winrm() {
        let Some(python) = python_stub() else {
            return;
        };
        assert_eq!(probe_winrm(python.to_path_buf()), Ok(python.to_path_buf()));
    }

    #[test]
    fn the_winrm_probe_refuses_a_python_without_winrm() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("python3");
        std::fs::write(&path, "#!/bin/sh\nexit 1\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        // Another test forking while the file was open for writing makes the
        // first exec fail with ETXTBSY, which the probe would let pass.
        for _ in 0..200 {
            if Command::new(&path).stdin(Stdio::null()).status().is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(probe_winrm(path), Err(LaunchError::PyWinRmNotInstalled));
    }

    #[test]
    fn stopping_a_winrm_run_closes_the_remote_shell() {
        if python_stub().is_none() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("closed");
        let options = RunOptions {
            timeout: Duration::from_millis(400),
            ..RunOptions::default()
        };
        let script = format!("slow:{}", marker.display());
        let events = run(&[windows("s3cret")], &options, &script);
        assert_eq!(outcome(&events, 0), ScriptOutcome::TimedOut);
        assert!(marker.exists(), "the shell must be closed before giving up");
    }

    #[test]
    fn debug_output_of_a_winrm_target_holds_no_password() {
        let host = windows("hunter2");
        assert!(!format!("{host:?}").contains("hunter2"));
    }

    #[test]
    fn the_file_extension_picks_the_script_kind() {
        assert_eq!(
            ScriptKind::of_path(Path::new("a.PS1")),
            ScriptKind::PowerShell
        );
        assert_eq!(ScriptKind::of_path(Path::new("a.RSC")), ScriptKind::Rsc);
        assert_eq!(ScriptKind::of_path(Path::new("a.sh")), ScriptKind::Bash);
        assert_eq!(ScriptKind::of_path(Path::new("a")), ScriptKind::Bash);
    }

    fn host(dest: &str) -> RemoteHost {
        RemoteHost {
            name: dest.to_string(),
            production: false,
            transport: ScriptTransport::Ssh {
                target: SshTarget {
                    host: dest.to_string(),
                    port: 22,
                    username: None,
                    session_args: Vec::new(),
                    known_hosts_file: None,
                },
                credentials: DeployCredentials::default(),
            },
        }
    }

    fn run(hosts: &[RemoteHost], options: &RunOptions, script: &str) -> Vec<ScriptEvent> {
        let events = Arc::new(Mutex::new(Vec::new()));
        let collected = Arc::clone(&events);
        let sink: ScriptEventSink = Arc::new(move |e| collected.lock().unwrap().push(e));
        let programs = Programs {
            ssh: Some(stub().to_path_buf()),
            python: python_stub()
                .map(Path::to_path_buf)
                .ok_or(LaunchError::PythonNotFound),
        };
        run_script_with(
            &programs,
            &Arc::new(script.as_bytes().to_vec()),
            hosts,
            options,
            &sink,
        );
        events.lock().unwrap().clone()
    }

    /// A production host does not start until the run is confirmed for
    /// production, whatever entry point built the hosts.
    #[test]
    fn a_production_host_needs_the_confirmation() {
        let mut prod = host("prod");
        prod.production = true;
        let events = run(&[prod], &RunOptions::default(), "x");
        assert_eq!(outcome(&events, 0), ScriptOutcome::NotStarted);
        assert!(events.iter().any(|e| matches!(
            e,
            ScriptEvent::NotStarted {
                reason: LaunchError::ProductionNotConfirmed,
                ..
            }
        )));
        let mut prod = host("prod");
        prod.production = true;
        let confirmed = RunOptions {
            production_confirmed: true,
            ..RunOptions::default()
        };
        let events = run(&[prod], &confirmed, "x");
        assert_ne!(outcome(&events, 0), ScriptOutcome::NotStarted);
    }

    fn outcome(events: &[ScriptEvent], host: usize) -> ScriptOutcome {
        events
            .iter()
            .find_map(|e| match e {
                ScriptEvent::Finished { host: h, outcome } if *h == host => Some(*outcome),
                _ => None,
            })
            .expect("every host finishes")
    }

    fn not_started_reason(events: &[ScriptEvent], host: usize) -> Option<LaunchError> {
        events.iter().find_map(|e| match e {
            ScriptEvent::NotStarted { host: h, reason } if *h == host => Some(reason.clone()),
            _ => None,
        })
    }

    fn lines(events: &[ScriptEvent], host: usize) -> Vec<String> {
        let mut lines: Vec<String> = events
            .iter()
            .filter_map(|e| match e {
                ScriptEvent::Output { host: h, line, .. } if *h == host => Some(line.clone()),
                _ => None,
            })
            .collect();
        lines.sort();
        lines
    }

    /// Runs a `.rsc` script against the interactive `shell` stand-in.
    fn run_session(
        hosts: &[RemoteHost],
        script: &str,
        answer: Option<&str>,
    ) -> (Vec<ScriptEvent>, Vec<String>) {
        let events = Arc::new(Mutex::new(Vec::new()));
        let collected = Arc::clone(&events);
        let sink: ScriptEventSink = Arc::new(move |e| collected.lock().unwrap().push(e));
        let asked = Arc::new(Mutex::new(Vec::new()));
        let asked_seen = Arc::clone(&asked);
        let answer = answer.map(str::to_string);
        let ask: AskSink = Arc::new(move |request| {
            asked_seen.lock().unwrap().push(request.prompt.clone());
            let _ = request.reply.send(answer.clone());
        });
        run_session_script_with(
            Some(stub()),
            script,
            hosts,
            &RunOptions {
                parallel: 2,
                timeout: Duration::from_secs(10),
                ..RunOptions::default()
            },
            &ask,
            &sink,
        )
        .expect("the script parses");
        let events = events.lock().unwrap().clone();
        let asked = asked.lock().unwrap().clone();
        (events, asked)
    }

    #[test]
    fn the_script_reaches_the_host_on_stdin() {
        let events = run(
            &[host("echo-script")],
            &RunOptions::default(),
            "line1\nline2\n",
        );
        assert_eq!(lines(&events, 0), ["line1", "line2"]);
        assert_eq!(outcome(&events, 0), ScriptOutcome::Succeeded);
    }

    #[test]
    fn both_streams_are_reported() {
        let events = run(&[host("both")], &RunOptions::default(), "x");
        assert_eq!(lines(&events, 0), ["err", "out"]);
    }

    #[test]
    fn the_terminal_answers_a_router_os_size_probe() {
        let mut terminal = Terminal::new();
        let reply = terminal.feed("\r\x1b[9999B\x1bZ  \x1b[6n");
        let reply = String::from_utf8_lossy(&reply);
        assert!(reply.contains("\x1b[?1;2c"), "{reply:?}");
        assert!(reply.contains("\x1b[24;3R"), "{reply:?}");
        let reply = terminal.feed("\x1b[H\x1b[9999C\x1b[6n");
        assert_eq!(String::from_utf8_lossy(&reply), "\x1b[1;80R");
        let reply = terminal.feed("\x1b[?6n");
        assert_eq!(String::from_utf8_lossy(&reply), "\x1b[?1;80R");
    }

    #[test]
    fn an_escape_split_between_reads_is_held_back() {
        assert_eq!(split_incomplete_escape("a\x1b[31"), ("a", "\x1b[31"));
        assert_eq!(split_incomplete_escape("a\x1b[31m"), ("a\x1b[31m", ""));
        assert_eq!(split_incomplete_escape("a\x1b]0;ti"), ("a", "\x1b]0;ti"));
    }

    #[test]
    fn a_session_script_talks_to_an_interactive_shell() {
        let (events, _) = run_session(
            &[host("shell")],
            "expect \"shell#\" 5\nsend \"hello{ENTER}\"\nexpect \"hello\" 5\nprint done\n",
            None,
        );
        assert_eq!(outcome(&events, 0), ScriptOutcome::Succeeded, "{events:?}");
        let text = lines(&events, 0);
        assert!(text.iter().any(|line| line.contains("hello")), "{text:?}");
        assert!(text.contains(&"done".to_string()), "{text:?}");
    }

    #[test]
    fn a_failed_step_is_a_script_error_not_an_exit_status() {
        let (events, _) = run_session(&[host("shell")], "expect \"never\" 1\n", None);
        assert_eq!(outcome(&events, 0), ScriptOutcome::StepFailed, "{events:?}");
        assert!(
            lines(&events, 0)
                .iter()
                .any(|line| line.starts_with("Script stopped:")),
            "{events:?}"
        );
    }

    #[test]
    fn an_unresolved_variable_is_not_typed_by_name() {
        let (events, _) = run_session(
            &[host("shell")],
            "expect \"shell#\" 5\nsend \"${nosuchvar}marker{ENTER}\"\nexpect \"marker\" 5\n",
            None,
        );
        assert_eq!(outcome(&events, 0), ScriptOutcome::Succeeded, "{events:?}");
        let text = lines(&events, 0);
        assert!(
            text.iter()
                .any(|line| line.contains("marker") && !line.contains("nosuchvar")),
            "the marker reached the shell without the variable's name: {text:?}"
        );
    }

    #[test]
    fn a_session_script_asks_once_for_every_host() {
        let (events, asked) = run_session(
            &[host("shell"), host("shell")],
            "ask \"Name:\" name\nprint $name\n",
            Some("Ada"),
        );
        assert_eq!(asked, ["Name:"]);
        assert_eq!(outcome(&events, 0), ScriptOutcome::Succeeded);
        assert_eq!(outcome(&events, 1), ScriptOutcome::Succeeded);
        assert!(lines(&events, 0).contains(&"Ada".to_string()));
    }

    #[test]
    fn a_session_script_over_its_time_limit_is_stopped() {
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink: ScriptEventSink = Arc::new({
            let events = Arc::clone(&events);
            move |event| events.lock().unwrap().push(event)
        });
        let ask: AskSink = Arc::new(|request| {
            let _ = request.reply.send(None);
        });
        let options = RunOptions {
            parallel: 1,
            timeout: Duration::from_secs(1),
            ..RunOptions::default()
        };
        run_session_script_with(
            Some(stub()),
            "expect \"never\" 30\n",
            &[host("shell")],
            &options,
            &ask,
            &sink,
        )
        .expect("the script parses");
        let events = events.lock().unwrap().clone();
        assert_eq!(outcome(&events, 0), ScriptOutcome::TimedOut);
    }

    #[test]
    fn only_file_save_prompts_are_auto_answered() {
        assert!(is_save_prompt(
            "Save the BGP peer summary to 'x'? Type yes, no, another path, or nothing to cancel:"
        ));
        assert!(!is_save_prompt("Enable password:"));
        assert!(!is_save_prompt(
            "Configure this router now? Type yes or no:"
        ));
        assert!(!is_save_prompt("Type the hostname and ERASE to continue."));
        // A write guard that happens to say "save" and "YES" must still ask.
        assert!(!is_save_prompt(
            "Save the running configuration to startup? Type YES to save:"
        ));
    }

    #[test]
    fn a_save_prompt_is_answered_without_a_dialog() {
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink: ScriptEventSink = Arc::new({
            let events = Arc::clone(&events);
            move |event| events.lock().unwrap().push(event)
        });
        let asked = Arc::new(AtomicUsize::new(0));
        let ask: AskSink = Arc::new({
            let asked = Arc::clone(&asked);
            move |request| {
                asked.fetch_add(1, Ordering::Relaxed);
                let _ = request.reply.send(None);
            }
        });
        run_session_script_with(
            Some(stub()),
            "ask \"Save the output to '/tmp/x.log'? Type yes, no, another path, or nothing to cancel:\" answer\nprint \"answer=$answer\"\n",
            &[host("shell")],
            &RunOptions::default(),
            &ask,
            &sink,
        )
        .expect("the script parses");
        assert_eq!(
            asked.load(Ordering::Relaxed),
            0,
            "a file-save question must not open a dialog"
        );
        let events = events.lock().unwrap().clone();
        assert_eq!(outcome(&events, 0), ScriptOutcome::Succeeded);
        let text = lines(&events, 0);
        assert!(text.iter().any(|line| line == "answer=yes"), "{text:?}");
        assert!(
            text.iter()
                .any(|line| line.contains("Save prompt answered yes")),
            "{text:?}"
        );
    }

    #[test]
    fn a_question_that_is_not_a_save_prompt_reaches_the_dialog() {
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink: ScriptEventSink = Arc::new({
            let events = Arc::clone(&events);
            move |event| events.lock().unwrap().push(event)
        });
        let asked = Arc::new(Mutex::new(Vec::new()));
        let ask: AskSink = Arc::new({
            let asked = Arc::clone(&asked);
            move |request| {
                asked.lock().unwrap().push(request.prompt.clone());
                let _ = request.reply.send(Some("no".to_string()));
            }
        });
        run_session_script_with(
            Some(stub()),
            "ask \"Configure this router now? Type yes or no:\" answer\nprint \"answer=$answer\"\n",
            &[host("shell")],
            &RunOptions::default(),
            &ask,
            &sink,
        )
        .expect("the script parses");
        assert_eq!(
            *asked.lock().unwrap(),
            ["Configure this router now? Type yes or no:"],
            "a question that is not a file-save prompt must be asked, not answered"
        );
        let events = events.lock().unwrap().clone();
        assert!(lines(&events, 0).contains(&"answer=no".to_string()));
    }

    #[test]
    fn a_hidden_session_answer_is_asked_per_host() {
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink: ScriptEventSink = Arc::new({
            let events = Arc::clone(&events);
            move |event| events.lock().unwrap().push(event)
        });
        let asked = Arc::new(Mutex::new(Vec::new()));
        let ask: AskSink = Arc::new({
            let asked = Arc::clone(&asked);
            move |request| {
                asked.lock().unwrap().push(request.host);
                let _ = request.reply.send(Some(format!("pw{}", request.host)));
            }
        });
        run_session_script_with(
            Some(stub()),
            "ask \"Password:\" hide pw\nprint \"pw=$pw\"\n",
            &[host("shell"), host("shell")],
            &RunOptions {
                parallel: 2,
                timeout: Duration::from_secs(10),
                ..RunOptions::default()
            },
            &ask,
            &sink,
        )
        .expect("the script parses");
        let mut asked = asked.lock().unwrap().clone();
        asked.sort_unstable();
        assert_eq!(asked, [0, 1], "every host must be asked for its own secret");
        let events = events.lock().unwrap().clone();
        assert_eq!(outcome(&events, 0), ScriptOutcome::Succeeded);
        assert_eq!(outcome(&events, 1), ScriptOutcome::Succeeded);
        assert!(lines(&events, 0).contains(&"pw=pw0".to_string()));
        assert!(lines(&events, 1).contains(&"pw=pw1".to_string()));
    }

    #[test]
    fn a_session_script_that_manages_sessions_is_refused() {
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink: ScriptEventSink = Arc::new(move |e| events.lock().unwrap().push(e));
        let ask: AskSink = Arc::new(|request| {
            let _ = request.reply.send(None);
        });
        let error = run_session_script_with(
            Some(stub()),
            "start web1\n",
            &[host("shell")],
            &RunOptions::default(),
            &ask,
            &sink,
        )
        .expect_err("session management is refused");
        assert!(matches!(error, SessionScriptError::NeedsSessionControl));
    }

    #[test]
    fn each_host_gets_its_own_outcome() {
        let hosts = [host("ok"), host("fail"), host("down")];
        let events = run(&hosts, &RunOptions::default(), "x");
        assert_eq!(outcome(&events, 0), ScriptOutcome::Succeeded);
        assert_eq!(
            outcome(&events, 1),
            ScriptOutcome::ScriptFailed { code: Some(3) }
        );
        assert_eq!(outcome(&events, 2), ScriptOutcome::ConnectionFailed);
    }

    #[test]
    fn a_script_exiting_with_255_is_not_a_connection_failure() {
        let events = run(&[host("script255")], &RunOptions::default(), "x");
        assert_eq!(
            outcome(&events, 0),
            ScriptOutcome::ScriptFailed { code: Some(255) }
        );
        assert!(lines(&events, 0).is_empty(), "the marker stays hidden");
    }

    #[test]
    fn a_host_over_its_time_limit_is_stopped() {
        let options = RunOptions {
            timeout: Duration::from_millis(100),
            ..RunOptions::default()
        };
        let started = Instant::now();
        let events = run(&[host("slow")], &options, "x");
        assert_eq!(outcome(&events, 0), ScriptOutcome::TimedOut);
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn a_cancelled_run_starts_nothing_more() {
        let options = RunOptions::default();
        options.cancel.store(true, Ordering::Relaxed);
        let events = run(&[host("ok"), host("ok")], &options, "x");
        assert_eq!(outcome(&events, 0), ScriptOutcome::Cancelled);
        assert_eq!(outcome(&events, 1), ScriptOutcome::Cancelled);
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, ScriptEvent::Started { .. }))
        );
    }

    #[test]
    fn an_invalid_target_is_not_started() {
        let events = run(&[host("-oProxyCommand=evil")], &RunOptions::default(), "x");
        assert_eq!(outcome(&events, 0), ScriptOutcome::NotStarted);
        assert!(
            matches!(
                not_started_reason(&events, 0),
                Some(LaunchError::InvalidTarget { .. })
            ),
            "{events:?}"
        );
    }

    /// The marker is written out in shell and in Python; all three spellings
    /// must give the bytes the reader looks for.
    #[test]
    fn the_exit_255_marker_is_spelt_the_same_everywhere() {
        assert_eq!(SCRIPT_EXIT_255_MARKER, b"\x1erustconn-script-exit-255");
        assert!(REMOTE_COMMAND.contains(r"\036rustconn-script-exit-255\n"));
        assert!(WINRM_HELPER.contains(r#""\x1erustconn-script-exit-255\n""#));
    }

    #[test]
    fn terminal_escapes_are_removed_from_output() {
        let events = run(&[host("escape")], &RunOptions::default(), "x");
        assert_eq!(lines(&events, 0), ["ab"]);
        let events = run(&[host("color")], &RunOptions::default(), "x");
        assert_eq!(lines(&events, 0), ["ab"]);
    }

    #[test]
    fn output_past_the_limit_is_dropped_once() {
        let events = run(&[host("flood")], &RunOptions::default(), "x");
        let truncated = events
            .iter()
            .filter(|e| matches!(e, ScriptEvent::OutputTruncated { .. }))
            .count();
        assert_eq!(truncated, 1);
        assert_eq!(outcome(&events, 0), ScriptOutcome::Succeeded);
    }

    /// Starts [`REMOTE_COMMAND`] the way a remote login shell would, with the
    /// script sent and stdin still open, as during a run.
    fn start_remote(script: &str) -> Option<(Child, std::process::ChildStdin)> {
        crate::which::find_in_path("bash")?;
        let mut child = Command::new("sh")
            .arg("-c")
            .arg(REMOTE_COMMAND)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .ok()?;
        let mut stdin = child.stdin.take()?;
        stdin.write_all(script.as_bytes()).ok()?;
        stdin.write_all(&[0]).ok()?;
        Some((child, stdin))
    }

    fn remote(script: &str) -> Option<std::process::Output> {
        let (child, stdin) = start_remote(script)?;
        let output = child.wait_with_output().ok();
        drop(stdin);
        output
    }

    #[test]
    fn the_remote_command_keeps_the_exit_status() {
        let Some(output) = remote("echo hi\nexit 7\n") else {
            return;
        };
        assert_eq!(output.status.code(), Some(7));
        assert_eq!(output.stdout, b"hi\n");
    }

    #[test]
    fn a_command_reading_stdin_cannot_eat_the_script() {
        let Some(output) = remote("cat\necho after\n") else {
            return;
        };
        assert_eq!(output.stdout, b"after\n");
    }

    #[test]
    fn the_winrm_preamble_never_reallocates() {
        // Control characters are the worst case for JSON escaping.
        let worst = "\u{1}".repeat(300);
        for password in ["hunter2", "quo\"te\\back", "пароль", worst.as_str()] {
            let header = WinRmHeader {
                endpoint: "https://[fe80::1]:5986/wsman",
                username: "CORP\\alice",
                password,
                certificates: "validate",
            };
            let preamble = winrm_preamble(&header).unwrap();
            assert_eq!(preamble.capacity(), winrm_preamble_capacity(&header));
            assert_eq!(preamble.last(), Some(&b'\n'));
            let parsed: serde_json::Value = serde_json::from_slice(&preamble).unwrap();
            assert_eq!(parsed["password"], password);
        }
    }

    #[test]
    fn the_remote_command_needs_no_temporary_file() {
        // A here-document or here-string can land in a file on the host.
        assert!(!REMOTE_COMMAND.contains("<<"));
    }

    #[test]
    fn a_syntax_error_runs_nothing() {
        let Some(output) = remote("echo before\nif then\n") else {
            return;
        };
        assert_eq!(output.stdout, b"");
        assert_ne!(output.status.code(), Some(0));
    }

    #[test]
    fn the_remote_command_marks_a_status_of_255() {
        let Some(output) = remote("exit 255\n") else {
            return;
        };
        assert_eq!(output.status.code(), Some(255));
        assert_eq!(
            output.stderr.strip_suffix(b"\n"),
            Some(SCRIPT_EXIT_255_MARKER)
        );
    }

    #[test]
    fn a_script_of_the_largest_size_runs() {
        let filler = "#".repeat(usize::try_from(MAX_SCRIPT_BYTES).unwrap() - 32);
        let Some(output) = remote(&format!("{filler}\necho big\n")) else {
            return;
        };
        assert_eq!(output.stdout, b"big\n");
    }

    /// Closing stdin is what a dropped connection does to the remote command.
    ///
    /// The script outlives the wrapper's 2 s TERM-to-KILL grace by 4 s. With
    /// `sleep 3` the lead was 1 s, and the time between `started` and the
    /// watcher seeing end of file used it up once under a full parallel
    /// `release.sh` run. The check waits past the moment a surviving script
    /// would create the marker, counted from `started`, not from `wait`.
    fn assert_stopped_on_end_of_input(preamble: &str) {
        const SCRIPT_SLEEP: Duration = Duration::from_secs(6);
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("still-ran");
        let script = format!(
            "{preamble}\necho started\nsleep {}\ntouch '{}'\n",
            SCRIPT_SLEEP.as_secs(),
            marker.display()
        );
        let Some((mut child, stdin)) = start_remote(&script) else {
            return;
        };
        let mut started = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut started)
            .unwrap();
        let started_at = std::time::Instant::now();
        assert_eq!(started, "started\n");
        drop(stdin);
        let _ = child.wait();
        let deadline = started_at + SCRIPT_SLEEP + Duration::from_secs(1);
        std::thread::sleep(deadline.saturating_duration_since(std::time::Instant::now()));
        assert!(!marker.exists(), "the script kept running");
    }

    #[test]
    fn losing_the_connection_stops_the_script() {
        assert_stopped_on_end_of_input("");
    }

    #[test]
    fn a_script_ignoring_term_is_still_stopped() {
        assert_stopped_on_end_of_input("trap '' TERM");
    }

    #[test]
    fn scripts_are_validated() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.sh");
        std::fs::write(&path, "echo hi\n").unwrap();
        assert_eq!(load_script(&path).unwrap(), b"echo hi\n");

        std::fs::write(&path, "  \n\t").unwrap();
        assert!(matches!(load_script(&path), Err(ScriptFileError::Empty)));
        std::fs::write(&path, b"a\0b").unwrap();
        assert!(matches!(load_script(&path), Err(ScriptFileError::Binary)));
        assert!(matches!(
            load_script(dir.path()),
            Err(ScriptFileError::NotAFile)
        ));
        assert!(matches!(
            load_script(&dir.path().join("missing")),
            Err(ScriptFileError::Unreadable(_))
        ));
        std::fs::write(&path, vec![b'a'; 1024 * 1024 + 1]).unwrap();
        assert!(matches!(
            load_script(&path),
            Err(ScriptFileError::TooLarge { .. })
        ));
    }

    #[test]
    fn a_group_selects_its_subgroups_and_only_ssh_hosts() {
        let parent = ConnectionGroup::new("parent".to_string());
        let mut child = ConnectionGroup::new("child".to_string());
        child.parent_id = Some(parent.id);
        let mut b = Connection::new_ssh("b".to_string(), "b".to_string(), 22);
        b.group_id = Some(parent.id);
        let mut a = Connection::new_ssh("a".to_string(), "a".to_string(), 22);
        a.group_id = Some(child.id);
        let other = Connection::new_ssh("other".to_string(), "o".to_string(), 22);
        let mut telnet = Connection::new_ssh("t".to_string(), "t".to_string(), 23);
        telnet.protocol = ProtocolType::Telnet;
        telnet.group_id = Some(parent.id);

        let connections = [b, a, other, telnet];
        let groups = [parent.clone(), child];
        let targets = script_targets(&[parent.id], &connections, &groups, ScriptKind::Bash);
        let names: Vec<&str> = targets.hosts.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["a", "b"]);
        assert_eq!(targets.skipped, 1);
    }

    #[test]
    fn a_connection_can_be_selected_directly() {
        let conn = Connection::new_ssh("a".to_string(), "a".to_string(), 22);
        let id = conn.id;
        let connections = [conn];
        let targets = script_targets(&[id], &connections, &[], ScriptKind::Bash);
        assert_eq!(targets.hosts.len(), 1);
        let targets = script_targets(&[id], &connections, &[], ScriptKind::Rsc);
        assert_eq!(targets.hosts.len(), 1, "a session script uses SSH");
        let targets = script_targets(&[id], &connections, &[], ScriptKind::PowerShell);
        assert_eq!((targets.hosts.len(), targets.skipped), (0, 1));
    }

    #[test]
    fn a_winrm_tunnel_requires_a_known_jump_host_key() {
        let connection = Connection::new(
            "win".to_string(),
            "win.lan".to_string(),
            5985,
            ProtocolConfig::WinRm(crate::models::WinRmConfig::default()),
        );
        let tunnel = SshTunnelParams {
            jump_host: "jump".to_string(),
            jump_port: 22,
            remote_host: "win.lan".to_string(),
            remote_port: 5985,
            identity_file: None,
            password: None,
            extra_args: vec!["-o".to_string(), "StrictHostKeyChecking=no".to_string()],
            launcher: ssh_tunnel::TunnelLauncher::OpenSsh,
        };
        let target = WinRmTarget::for_connection(&connection, None, Some(tunnel)).unwrap();
        assert_eq!(
            target.tunnel.unwrap().extra_args,
            [
                "-o",
                "StrictHostKeyChecking=yes",
                "-o",
                "StrictHostKeyChecking=no"
            ]
        );
    }

    /// `accept_new_host_keys` relaxes the forced option, the one OpenSSH reads,
    /// and leaves a later caller value alone rather than adding to it.
    #[test]
    fn accept_new_relaxes_only_the_forced_host_key_option() {
        let target = SshTarget::new("web.lan".to_string(), 22, None, Vec::new());
        let mut args = ssh_key_setup::remote_command_args(&target, false, "true").unwrap();
        assert_eq!(args[1], "StrictHostKeyChecking=yes");
        accept_new_host_keys(&mut args);
        assert_eq!(args[1], "StrictHostKeyChecking=accept-new");
        assert!(!args.iter().any(|a| a == "StrictHostKeyChecking=yes"));

        let mut tunnel = vec![
            "-o".to_string(),
            "StrictHostKeyChecking=yes".to_string(),
            "-o".to_string(),
            "StrictHostKeyChecking=yes".to_string(),
        ];
        accept_new_host_keys(&mut tunnel);
        assert_eq!(
            tunnel,
            [
                "-o",
                "StrictHostKeyChecking=accept-new",
                "-o",
                "StrictHostKeyChecking=yes"
            ]
        );
    }
}
