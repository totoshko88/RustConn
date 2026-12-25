//! What a run needs from the machine it runs on.
//!
//! Every look at the system goes through [`DiagnosticsEnv`], so the
//! classification of a refused port, a locked vault or a missing client is
//! tested by handing the runner a fake that answers that way, with no network
//! and no installed programs. `SystemEnv` is the real one.
//!
//! The trait has no method that writes, creates a file, starts a session or
//! reads a secret. That is the "a run changes nothing" rule, kept by the shape
//! of the interface instead of by care in each caller.

use std::net::IpAddr;
use std::path::Path;
use std::time::Duration;

use async_trait::async_trait;

use super::model::{ComponentId, PackageChannel};
use crate::models::Connection;
use crate::testing::{TestContext, TestResult};

/// How a name resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DnsOutcome {
    /// These addresses.
    Resolved(Vec<IpAddr>),
    /// The resolver says there is no such name.
    NotFound,
    /// No answer within the limit.
    TimedOut,
}

/// How a TCP dial ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TcpOutcome {
    /// Connected after this long.
    Connected(Duration),
    /// Nothing listens there.
    Refused,
    /// No answer within the limit.
    TimedOut,
    /// No route to the host or network.
    Unreachable,
    /// The name did not resolve.
    DnsFailed,
    /// Anything else.
    Other,
}

/// What the first bytes of a server should say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BannerKind {
    /// `SSH-2.0-...`
    Ssh,
    /// `RFB 003.008`
    Rfb,
}

/// How reading a banner ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BannerOutcome {
    /// The expected banner; the version token that follows the prefix.
    Matched(String),
    /// Some other bytes.
    Mismatch,
    /// The server closed the connection without sending anything.
    Closed,
    /// Nothing arrived within the limit.
    TimedOut,
    /// The connection failed before a banner could be read.
    Failed,
}

/// How a TLS handshake ended. The certificate is not judged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TlsOutcome {
    /// The handshake completed.
    Completed,
    /// The server did not speak TLS, or refused the handshake.
    Failed,
    /// No answer within the limit.
    TimedOut,
}

/// A program found on this computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ComponentState {
    /// Found; its version when it could be read.
    Installed(Option<String>),
    /// Not found.
    Missing,
    /// Found, but too old or the wrong kind; what was found.
    Unsupported(String),
}

/// The state of the secret backend a connection's credentials are in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VaultState {
    /// Reachable; whether it has an entry for the connection, when it can say
    /// so without reading the secret.
    Available(Option<bool>),
    /// Reachable but locked.
    Locked,
    /// The client program or library is not installed.
    ClientMissing,
    /// The service does not answer.
    ServiceUnavailable,
    /// This run cannot tell (the command line has no access to the unlock state
    /// of the application).
    Unknown,
}

/// Whether `known_hosts` has a host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KnownHostState {
    /// There is an entry.
    Known,
    /// There is none.
    Unknown,
    /// The file or `ssh-keygen` could not be read.
    Unreadable,
}

/// A key file on disk, looked at without reading its contents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyFileState {
    /// Not there.
    Missing,
    /// There, but not readable.
    Unreadable,
    /// Readable; `loose` when other users can read it (Unix only).
    Readable {
        /// Group or world can read or write the file.
        loose: bool,
    },
}

/// The SSH agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentState {
    /// No socket, or it does not answer.
    Unavailable,
    /// Answering, with this many keys loaded.
    Running(usize),
}

/// What a run looks at on the system.
#[async_trait]
pub trait DiagnosticsEnv: Send + Sync {
    /// Resolves `host` within `limit`.
    async fn resolve(&self, host: &str, limit: Duration) -> DnsOutcome;

    /// Dials `host:port` within `limit`.
    async fn tcp_connect(&self, host: &str, port: u16, limit: Duration) -> TcpOutcome;

    /// Dials, reads the first line the server sends and checks it.
    async fn read_banner(
        &self,
        host: &str,
        port: u16,
        kind: BannerKind,
        limit: Duration,
    ) -> BannerOutcome;

    /// Dials and completes a TLS handshake, without judging the certificate.
    async fn tls_handshake(&self, host: &str, port: u16, limit: Duration) -> TlsOutcome;

    /// Probes the connection the way a session would reach it: through its jump
    /// hosts with `ssh -W`, with `kubectl`, or with `aws ssm`. Never sends a
    /// password.
    async fn route_probe(
        &self,
        connection: &Connection,
        ctx: &TestContext<'_>,
        limit: Duration,
    ) -> TestResult;

    /// Looks for a program.
    async fn component(&self, id: ComponentId) -> ComponentState;

    /// How this program was installed, for the install hint.
    fn package_channel(&self) -> PackageChannel;

    /// The state of the secret backend of `connection`.
    async fn vault_state(&self, connection: &Connection) -> VaultState;

    /// Whether `known_hosts` has `host:port`.
    async fn known_host(&self, host: &str, port: u16, limit: Duration) -> KnownHostState;

    /// Looks at a key file. Async so a slow or hung file system cannot hold
    /// the run past its cancel and deadline.
    async fn key_file(&self, path: &Path) -> KeyFileState;

    /// Asks the agent.
    async fn agent_state(&self, limit: Duration) -> AgentState;
}
