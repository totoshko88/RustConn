//! The data a diagnostic run produces: steps, checks, findings and the report.
//!
//! Nothing here holds a finished sentence. A check carries a [`FindingCode`] and
//! typed [`Field`]s, and the text is built from them where it is shown: the
//! dialog translates, the report is English. A [`Field`] has no variant for a
//! secret, so a password cannot reach a report by being formatted into it.

use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// A step of a run, in the order they run.
///
/// "Result" is not a step: it is computed from these (see
/// [`DiagnosticsReport::verdict`]), so no step has to check itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepId {
    /// What the connection resolves to: endpoint, variables, jump chain.
    Configuration,
    /// The programs and libraries the protocol needs.
    Components,
    /// Where the credentials come from, without reading them.
    Credentials,
    /// Checks that need no remote host: DNS, key files, the agent, known hosts.
    LocalChecks,
    /// Reaching the target, directly or through its jump hosts.
    RouteChecks,
}

impl StepId {
    /// Every step, in run order.
    pub const ALL: [Self; 5] = [
        Self::Configuration,
        Self::Components,
        Self::Credentials,
        Self::LocalChecks,
        Self::RouteChecks,
    ];
}

/// How a finished check came out.
///
/// `Passed`, `Warning` and `Failed` are in order of severity; [`aggregate`]
/// takes the worst of a set and lets [`CheckStatus::Skipped`] count for nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckStatus {
    /// Nothing wrong was found.
    Passed,
    /// Something is off, but the connection may still work.
    Warning,
    /// The connection will probably fail because of this.
    Failed,
    /// Not run; the check says why.
    Skipped,
}

/// Why a check did not run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkipReason {
    /// The check does not apply to this connection.
    NotApplicable,
    /// The check is not available for this protocol or route yet.
    NotSupportedYet,
    /// An earlier check failed and this one needs its result.
    Blocked,
    /// A jump host asked for a password, a passphrase, a PIN or a host key
    /// confirmation, which a probe never answers.
    NeedsInteractiveLogin,
    /// The user cancelled the run.
    Cancelled,
    /// The whole run took longer than its budget.
    TimedOut,
}

/// What a network check was aimed at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Target {
    /// The host the connection is for.
    Target,
    /// The jump host dialled first from this computer; `0` is the only one
    /// probed directly.
    Jump(u8),
    /// A candidate gateway of a failover list, in order.
    Gateway(u8),
}

impl fmt::Display for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Target => f.write_str("target"),
            Self::Jump(n) => write!(f, "jump-{}", u16::from(*n) + 1),
            Self::Gateway(n) => write!(f, "gateway-{}", u16::from(*n) + 1),
        }
    }
}

/// A program or library a protocol can need.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComponentId {
    /// OpenSSH client.
    Ssh,
    /// The embedded RDP client (IronRDP).
    EmbeddedRdp,
    /// A FreeRDP 3 client.
    FreeRdp,
    /// An external VNC viewer.
    VncViewer,
    /// A web browser for a Web connection.
    Browser,
    /// The embedded web view.
    EmbeddedWeb,
    /// `kubectl`.
    Kubectl,
    /// The AWS CLI.
    AwsCli,
}

/// What a check looked at. Stable names: a check keeps its id across versions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckId {
    /// Host and port are present and in range.
    Endpoint,
    /// The jump chain, with inheritance and fallbacks.
    JumpRoute,
    /// Settings that make a route this tool cannot follow.
    RouteSettings,
    /// A client program or library.
    Component(ComponentId),
    /// Where the credentials come from.
    CredentialSource,
    /// The secret backend the credentials are in.
    Vault,
    /// The key file of an SSH connection.
    KeyFile,
    /// The SSH agent.
    SshAgent,
    /// Name resolution.
    Dns(Target),
    /// The `known_hosts` entry of the target.
    KnownHost,
    /// A TCP dial.
    Tcp(Target),
    /// The first bytes the server sends (SSH, VNC).
    Banner(Target),
    /// The TLS handshake of an HTTPS target.
    Tls,
    /// The target reached from its jump hosts, or by `kubectl` or `aws`.
    Probe,
}

/// What a finding says. The text is built from this and the fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FindingCode {
    // Configuration
    /// Host and port are usable.
    EndpointOk,
    /// The host is empty or the port is 0.
    EndpointInvalid,
    /// The host holds a `${variable}`, which this check does not expand.
    HostUsesVariable,
    /// The connection has no jump host.
    RouteDirect,
    /// The connection goes through jump hosts.
    RouteViaJump,
    /// The route is set by a `ProxyCommand` or free-text `ProxyJump`.
    RouteProxyCommand,
    /// An RD Gateway, a SOCKS proxy or an SSH tunnel sits on the route.
    RouteIndirect,
    /// The jump chain is unusable (a cycle, or a jump host that was deleted).
    RouteInvalid,
    /// Certificate checking is off for a Web connection.
    CertificateCheckOff,
    // Components
    /// The component is installed.
    ComponentOk,
    /// The component is not installed.
    ComponentMissing,
    /// A component is installed but cannot be used (FreeRDP 2 for FreeRDP 3 options).
    ComponentUnsupported,
    // Credentials
    /// The credentials are asked for when connecting.
    CredentialsPrompt,
    /// The connection stores no credentials and the protocol needs some.
    CredentialsNone,
    /// A credential variable is defined.
    VariableDefined,
    /// A credential variable is not defined.
    VariableMissing,
    /// A credential script is set; it is not run.
    ScriptNotRun,
    /// The vault answers and has an entry.
    VaultOk,
    /// The vault answers; whether it has an entry cannot be told without reading it.
    VaultEntryUnknown,
    /// The vault answers and has no entry for this connection.
    VaultNoEntry,
    /// The vault is locked.
    VaultLocked,
    /// The vault client is not installed.
    VaultClientMissing,
    /// The vault service does not answer.
    VaultUnavailable,
    /// This run cannot tell the state of the vault.
    VaultUnknown,
    /// The key file is there and its permissions are fine.
    KeyFileOk,
    /// The key file does not exist.
    KeyFileMissing,
    /// The key file cannot be read.
    KeyFileUnreadable,
    /// The key file can be read by other users.
    KeyFileLoosePermissions,
    /// The SSH agent answers.
    AgentOk,
    /// The agent socket is not set or does not answer.
    AgentUnavailable,
    /// The wanted key is not loaded in the agent.
    AgentKeyNotLoaded,
    // Local checks
    /// The name resolved.
    DnsOk,
    /// The name did not resolve.
    DnsFailed,
    /// Name resolution took longer than its limit.
    DnsTimeout,
    /// The host is an address, so there is nothing to resolve.
    DnsIpLiteral,
    /// The jump host resolves the target's name, not this computer.
    DnsByJumpHost,
    /// `known_hosts` has the host.
    KnownHostKnown,
    /// `known_hosts` does not have the host; the first connection will ask.
    KnownHostUnknown,
    /// `known_hosts` cannot be read.
    KnownHostUnreadable,
    // Route
    /// The TCP dial succeeded.
    TcpOk,
    /// The TCP dial succeeded but was slow.
    TcpSlow,
    /// Nothing listens on the port.
    TcpRefused,
    /// The dial got no answer in time.
    TcpTimeout,
    /// There is no route to the host.
    TcpUnreachable,
    /// The dial failed for another reason.
    TcpError,
    /// The server sent the expected banner.
    BannerOk,
    /// The server sent something else.
    BannerMismatch,
    /// The server closed the connection or sent nothing.
    BannerMissing,
    /// The TLS handshake worked. The certificate is not judged: core has no root store.
    TlsOk,
    /// The TLS handshake failed.
    TlsFailed,
    /// The target answered from its jump hosts.
    ProbeOk,
    /// The jump host did not answer.
    ProbeJumpFailed,
    /// The jump host answered but the target did not.
    ProbeTargetFailed,
    /// The jump host refused the login.
    ProbeAuthDenied,
    /// The jump host's key does not match `known_hosts`.
    ProbeHostKey,
    /// The probe was skipped: it needs an interactive login.
    ProbeNeedsLogin,
    /// A tool the probe needs is missing.
    ProbeToolMissing,
    /// The route cannot be checked by this tool.
    RouteNotChecked,
    /// The route settings are not something a probe can follow.
    ProbeInvalid,
    /// A gateway candidate answered.
    GatewayOk,
    /// A gateway candidate did not answer.
    GatewayDown,
    /// Not run.
    NotRun,
}

/// A typed value of a finding.
///
/// The variant decides what the report may print (see [`Field::visible_in`]).
/// There is no variant for a secret, a user name or an identifier.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum Field {
    /// A host name or address, tied to what it is aimed at.
    Host(Target, String),
    /// A TCP port.
    Port(u16),
    /// A duration in milliseconds.
    Millis(u64),
    /// A count.
    Count(u32),
    /// A version string of a program.
    Version(String),
    /// A component.
    Component(ComponentId),
    /// A class of address: loopback, private, link-local, public.
    AddressClass(AddressClass),
    /// A file, kept as a path; the report prints at most its last element.
    File(PathBuf),
    /// Where a setting comes from.
    Source(SettingSource),
    /// The kind of credential source: `vault`, `prompt`, `variable`, `script`.
    CredentialKind(String),
    /// The name of the connection; shown only in a detailed report.
    ConnectionName(String),
    /// An untrusted text (an error from a program); shown only in a detailed
    /// report, after scrubbing.
    Raw(String),
}

/// A class of IP address, so a report can say what a host is without saying which.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AddressClass {
    /// 127.0.0.0/8 or ::1.
    Loopback,
    /// RFC 1918, unique local.
    Private,
    /// 169.254.0.0/16, fe80::/10.
    LinkLocal,
    /// Anything else.
    Public,
}

/// Where a setting of a connection comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SettingSource {
    /// The connection itself.
    Connection,
    /// A group above it, or the global network settings.
    Inherited,
}

/// How much a report may say.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Detail {
    /// Aliases instead of hosts; no names, paths or error text. The default,
    /// because a report is pasted into issues.
    #[default]
    Safe,
    /// Host names, file names and scrubbed error text. Still no user names,
    /// paths, identifiers or secrets.
    Detailed,
}

impl Field {
    /// Whether a report at `detail` prints this field at all.
    #[must_use]
    pub const fn visible_in(&self, detail: Detail) -> bool {
        match self {
            Self::Port(_)
            | Self::Millis(_)
            | Self::Count(_)
            | Self::Version(_)
            | Self::Component(_)
            | Self::AddressClass(_)
            | Self::Source(_)
            | Self::CredentialKind(_) => true,
            Self::Host(..) | Self::File(_) | Self::ConnectionName(_) | Self::Raw(_) => {
                matches!(detail, Detail::Detailed)
            }
        }
    }
}

/// What the person can do about a finding. The core only names it; the dialog
/// or the CLI decides what it does. A run itself changes nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "action", content = "arg", rename_all = "snake_case")]
pub enum RecommendedAction {
    /// Unlock the vault.
    UnlockVault,
    /// Install a program.
    InstallComponent(ComponentId, PackageChannel),
    /// Change a setting of the connection.
    EditConnection(EditField),
    /// Start the SSH agent or load the key.
    FixSshAgent,
    /// Review the changed host key in the existing dialog.
    ReviewHostKey,
    /// Look at the network or a firewall between here and the host.
    CheckNetwork,
    /// Run the checks again.
    Retry,
}

/// A setting of a connection a finding points at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EditField {
    /// The host.
    Host,
    /// The port.
    Port,
    /// The key file.
    KeyFile,
    /// The jump host.
    JumpHost,
    /// Where the credentials come from.
    CredentialSource,
}

/// How the program was installed, which decides how a missing component is
/// added.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PackageChannel {
    /// Flatpak.
    Flatpak,
    /// Snap.
    Snap,
    /// A native package or a build from source.
    Native,
}

/// What a check found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    /// What was found.
    pub code: FindingCode,
    /// The values it came with.
    pub fields: Vec<Field>,
}

impl Finding {
    /// A finding without values.
    #[must_use]
    pub const fn new(code: FindingCode) -> Self {
        Self {
            code,
            fields: Vec::new(),
        }
    }

    /// Adds a value.
    #[must_use]
    pub fn with(mut self, field: Field) -> Self {
        self.fields.push(field);
        self
    }
}

/// One finished check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Check {
    /// What was checked.
    pub id: CheckId,
    /// Its step.
    pub step: StepId,
    /// How it came out.
    pub status: CheckStatus,
    /// Why it is not run, for a skipped check.
    pub skip: Option<SkipReason>,
    /// What was found.
    pub finding: Finding,
    /// What to do about it.
    pub action: Option<RecommendedAction>,
    /// How long it took.
    pub elapsed_ms: Option<u64>,
}

impl Check {
    /// A check that ran.
    #[must_use]
    pub const fn ran(
        step: StepId,
        id: CheckId,
        status: CheckStatus,
        finding: Finding,
        action: Option<RecommendedAction>,
    ) -> Self {
        Self {
            id,
            step,
            status,
            skip: None,
            finding,
            action,
            elapsed_ms: None,
        }
    }

    /// A check that did not run.
    #[must_use]
    pub const fn skipped(step: StepId, id: CheckId, reason: SkipReason) -> Self {
        Self {
            id,
            step,
            status: CheckStatus::Skipped,
            skip: Some(reason),
            finding: Finding::new(FindingCode::NotRun),
            action: None,
            elapsed_ms: None,
        }
    }

    /// The same check with a measured time.
    #[must_use]
    pub fn timed(mut self, took: Duration) -> Self {
        self.elapsed_ms = Some(u64::try_from(took.as_millis()).unwrap_or(u64::MAX));
        self
    }
}

/// A step and its checks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepResult {
    /// Which step.
    pub step: StepId,
    /// How the step came out, from its checks.
    pub status: CheckStatus,
    /// Its checks, in run order.
    pub checks: Vec<Check>,
}

/// Progress, for a dialog or a terminal. Sent as the run goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiagnosticsEvent {
    /// A step began.
    StepStarted(StepId),
    /// A check began; it is shown as running until its `CheckFinished`.
    CheckStarted(StepId, CheckId),
    /// A check ended.
    CheckFinished(Check),
    /// The run ended.
    Finished,
}

/// The outcome of a run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiagnosticsReport {
    /// Version of this layout, for `--format json` readers.
    pub schema: u32,
    /// The version of the application that made it.
    pub app_version: String,
    /// The protocol of the connection.
    pub protocol: String,
    /// Name of the connection, for a detailed report only.
    pub connection_name: String,
    /// The five steps, always, in order.
    pub steps: Vec<StepResult>,
    /// The worst status of the checks that ran.
    pub verdict: CheckStatus,
    /// The check that explains the verdict: the first failed one, else the
    /// first warning.
    pub primary: Option<(StepId, CheckId)>,
    /// Whether the user cancelled the run.
    pub cancelled: bool,
    /// How long the run took.
    pub duration_ms: u64,
}

impl DiagnosticsReport {
    /// The version of the layout.
    pub const SCHEMA: u32 = 1;

    /// Every check, in run order.
    pub fn checks(&self) -> impl Iterator<Item = &Check> {
        self.steps.iter().flat_map(|s| s.checks.iter())
    }

    /// The check that explains the verdict.
    #[must_use]
    pub fn primary_check(&self) -> Option<&Check> {
        let (step, id) = self.primary?;
        self.checks().find(|c| c.step == step && c.id == id)
    }

    /// The count of checks with `status`.
    #[must_use]
    pub fn count(&self, status: CheckStatus) -> usize {
        self.checks().filter(|c| c.status == status).count()
    }
}

/// The worst status of `statuses`, with a skipped check counting for nothing,
/// and a set where every check was skipped (or that is empty) coming out
/// skipped.
#[must_use]
pub fn aggregate(statuses: impl IntoIterator<Item = CheckStatus>) -> CheckStatus {
    statuses
        .into_iter()
        .filter(|s| *s != CheckStatus::Skipped)
        .max()
        .unwrap_or(CheckStatus::Skipped)
}
