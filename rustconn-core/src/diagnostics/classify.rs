//! From what the system said to a status, a finding and a next step.
//!
//! Pure functions, one per kind of observation. The runner calls them and the
//! tests pin them, so a refused port stays a failed check with "edit the port"
//! whatever the code around it does.

use std::net::IpAddr;

use super::env::{
    AgentState, BannerKind, BannerOutcome, ComponentState, DnsOutcome, KeyFileState,
    KnownHostState, TcpOutcome, TlsOutcome, VaultState,
};
use super::model::{
    AddressClass, CheckStatus, ComponentId, EditField, Field, Finding, FindingCode, PackageChannel,
    RecommendedAction, SkipReason, Target,
};
use crate::testing::{TestResult, TestStatus};

/// A dial slower than this is a warning (milliseconds).
pub const SLOW_TCP_MS: u64 = 1500;

/// What a classifier decided.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verdict {
    /// How it came out.
    pub status: CheckStatus,
    /// Why it was not run, when skipped.
    pub skip: Option<SkipReason>,
    /// What was found.
    pub finding: Finding,
    /// What to do about it.
    pub action: Option<RecommendedAction>,
}

impl Verdict {
    fn new(status: CheckStatus, code: FindingCode) -> Self {
        Self {
            status,
            skip: None,
            finding: Finding::new(code),
            action: None,
        }
    }

    pub(crate) fn passed(code: FindingCode) -> Self {
        Self::new(CheckStatus::Passed, code)
    }

    pub(crate) fn warning(code: FindingCode) -> Self {
        Self::new(CheckStatus::Warning, code)
    }

    pub(crate) fn failed(code: FindingCode) -> Self {
        Self::new(CheckStatus::Failed, code)
    }

    pub(crate) fn skipped(code: FindingCode, reason: SkipReason) -> Self {
        Self {
            skip: Some(reason),
            ..Self::new(CheckStatus::Skipped, code)
        }
    }

    pub(crate) fn with(mut self, field: Field) -> Self {
        self.finding.fields.push(field);
        self
    }

    pub(crate) const fn then(mut self, action: RecommendedAction) -> Self {
        self.action = Some(action);
        self
    }
}

/// The class of an address.
#[must_use]
pub fn address_class(ip: &IpAddr) -> AddressClass {
    match ip {
        IpAddr::V4(v4) if v4.is_loopback() => AddressClass::Loopback,
        IpAddr::V4(v4) if v4.is_private() => AddressClass::Private,
        IpAddr::V4(v4) if v4.is_link_local() => AddressClass::LinkLocal,
        IpAddr::V6(v6) if v6.is_loopback() => AddressClass::Loopback,
        IpAddr::V6(v6) => {
            let first = v6.segments()[0];
            if first & 0xfe00 == 0xfc00 {
                AddressClass::Private
            } else if first & 0xffc0 == 0xfe80 {
                AddressClass::LinkLocal
            } else {
                AddressClass::Public
            }
        }
        IpAddr::V4(_) => AddressClass::Public,
    }
}

/// A name lookup.
#[must_use]
pub fn dns(outcome: &DnsOutcome, target: Target, host: &str) -> Verdict {
    let host_field = Field::Host(target, host.to_string());
    match outcome {
        DnsOutcome::Resolved(addrs) if addrs.is_empty() => Verdict::failed(FindingCode::DnsFailed)
            .with(host_field)
            .then(RecommendedAction::EditConnection(EditField::Host)),
        DnsOutcome::Resolved(addrs) => {
            let count = u32::try_from(addrs.len()).unwrap_or(u32::MAX);
            Verdict::passed(FindingCode::DnsOk)
                .with(host_field)
                .with(Field::AddressClass(address_class(&addrs[0])))
                .with(Field::Count(count))
        }
        DnsOutcome::NotFound => Verdict::failed(FindingCode::DnsFailed)
            .with(host_field)
            .then(RecommendedAction::EditConnection(EditField::Host)),
        DnsOutcome::TimedOut => Verdict::failed(FindingCode::DnsTimeout)
            .with(host_field)
            .then(RecommendedAction::CheckNetwork),
    }
}

/// A TCP dial.
#[must_use]
pub fn tcp(outcome: TcpOutcome, target: Target, host: &str, port: u16) -> Verdict {
    let at = |v: Verdict| {
        v.with(Field::Host(target, host.to_string()))
            .with(Field::Port(port))
    };
    match outcome {
        TcpOutcome::Connected(took) => {
            let ms = u64::try_from(took.as_millis()).unwrap_or(u64::MAX);
            let code = if ms > SLOW_TCP_MS {
                FindingCode::TcpSlow
            } else {
                FindingCode::TcpOk
            };
            let v = if ms > SLOW_TCP_MS {
                Verdict::warning(code)
            } else {
                Verdict::passed(code)
            };
            at(v).with(Field::Millis(ms))
        }
        TcpOutcome::Refused => at(Verdict::failed(FindingCode::TcpRefused))
            .then(RecommendedAction::EditConnection(EditField::Port)),
        TcpOutcome::TimedOut => {
            at(Verdict::failed(FindingCode::TcpTimeout)).then(RecommendedAction::CheckNetwork)
        }
        TcpOutcome::Unreachable => {
            at(Verdict::failed(FindingCode::TcpUnreachable)).then(RecommendedAction::CheckNetwork)
        }
        TcpOutcome::DnsFailed => Verdict::failed(FindingCode::DnsFailed)
            .with(Field::Host(target, host.to_string()))
            .then(RecommendedAction::EditConnection(EditField::Host)),
        TcpOutcome::Other => {
            at(Verdict::failed(FindingCode::TcpError)).then(RecommendedAction::CheckNetwork)
        }
    }
}

/// The first bytes of a server.
#[must_use]
pub fn banner(outcome: &BannerOutcome, kind: BannerKind) -> Verdict {
    let wrong_port = RecommendedAction::EditConnection(EditField::Port);
    match outcome {
        BannerOutcome::Matched(version) => {
            Verdict::passed(FindingCode::BannerOk).with(Field::Version(match kind {
                BannerKind::Ssh | BannerKind::Rfb => version.clone(),
            }))
        }
        BannerOutcome::Mismatch => Verdict::failed(FindingCode::BannerMismatch).then(wrong_port),
        BannerOutcome::Closed => Verdict::failed(FindingCode::BannerMissing).then(wrong_port),
        BannerOutcome::TimedOut => {
            Verdict::failed(FindingCode::BannerMissing).then(RecommendedAction::CheckNetwork)
        }
        BannerOutcome::Failed => {
            Verdict::failed(FindingCode::TcpError).then(RecommendedAction::CheckNetwork)
        }
    }
}

/// A TLS handshake.
#[must_use]
pub fn tls(outcome: TlsOutcome) -> Verdict {
    match outcome {
        TlsOutcome::Completed => Verdict::passed(FindingCode::TlsOk),
        TlsOutcome::Failed => {
            Verdict::failed(FindingCode::TlsFailed).then(RecommendedAction::CheckNetwork)
        }
        TlsOutcome::TimedOut => {
            Verdict::failed(FindingCode::TcpTimeout).then(RecommendedAction::CheckNetwork)
        }
    }
}

/// A program the protocol needs.
#[must_use]
pub fn component(id: ComponentId, state: &ComponentState, channel: PackageChannel) -> Verdict {
    let install = RecommendedAction::InstallComponent(id, channel);
    match state {
        ComponentState::Installed(version) => {
            let v = Verdict::passed(FindingCode::ComponentOk).with(Field::Component(id));
            match version {
                Some(version) => v.with(Field::Version(version.clone())),
                None => v,
            }
        }
        ComponentState::Missing => Verdict::failed(FindingCode::ComponentMissing)
            .with(Field::Component(id))
            .then(install),
        ComponentState::Unsupported(found) => Verdict::failed(FindingCode::ComponentUnsupported)
            .with(Field::Component(id))
            .with(Field::Version(found.clone()))
            .then(install),
    }
}

/// The secret backend of a connection.
#[must_use]
pub fn vault(state: VaultState) -> Verdict {
    match state {
        VaultState::Available(Some(true)) => Verdict::passed(FindingCode::VaultOk),
        VaultState::Available(Some(false)) => Verdict::failed(FindingCode::VaultNoEntry).then(
            RecommendedAction::EditConnection(EditField::CredentialSource),
        ),
        VaultState::Available(None) => Verdict::warning(FindingCode::VaultEntryUnknown),
        VaultState::Locked => {
            Verdict::failed(FindingCode::VaultLocked).then(RecommendedAction::UnlockVault)
        }
        VaultState::ClientMissing => Verdict::failed(FindingCode::VaultClientMissing).then(
            RecommendedAction::EditConnection(EditField::CredentialSource),
        ),
        VaultState::ServiceUnavailable => Verdict::failed(FindingCode::VaultUnavailable).then(
            RecommendedAction::EditConnection(EditField::CredentialSource),
        ),
        VaultState::Unknown => Verdict::warning(FindingCode::VaultUnknown),
    }
}

/// A key file on disk.
#[must_use]
pub fn key_file(state: KeyFileState, path: &std::path::Path) -> Verdict {
    let file = Field::File(path.to_path_buf());
    let edit = RecommendedAction::EditConnection(EditField::KeyFile);
    match state {
        KeyFileState::Missing => Verdict::failed(FindingCode::KeyFileMissing)
            .with(file)
            .then(edit),
        KeyFileState::Unreadable => Verdict::failed(FindingCode::KeyFileUnreadable)
            .with(file)
            .then(edit),
        KeyFileState::Readable { loose: true } => {
            Verdict::warning(FindingCode::KeyFileLoosePermissions).with(file)
        }
        KeyFileState::Readable { loose: false } => {
            Verdict::passed(FindingCode::KeyFileOk).with(file)
        }
    }
}

/// The SSH agent. `needs_keys` when the connection relies on the agent for its key.
#[must_use]
pub fn agent(state: AgentState, needs_keys: bool) -> Verdict {
    match state {
        AgentState::Unavailable => {
            let v = if needs_keys {
                Verdict::failed(FindingCode::AgentUnavailable)
            } else {
                Verdict::warning(FindingCode::AgentUnavailable)
            };
            v.then(RecommendedAction::FixSshAgent)
        }
        AgentState::Running(0) if needs_keys => {
            Verdict::warning(FindingCode::AgentKeyNotLoaded).then(RecommendedAction::FixSshAgent)
        }
        AgentState::Running(keys) => Verdict::passed(FindingCode::AgentOk)
            .with(Field::Count(u32::try_from(keys).unwrap_or(u32::MAX))),
    }
}

/// An entry of `known_hosts`.
#[must_use]
pub fn known_host(state: KnownHostState) -> Verdict {
    match state {
        KnownHostState::Known => Verdict::passed(FindingCode::KnownHostKnown),
        KnownHostState::Unknown => Verdict::passed(FindingCode::KnownHostUnknown),
        KnownHostState::Unreadable => Verdict::warning(FindingCode::KnownHostUnreadable),
    }
}

/// What a route probe (`ssh -W`, `kubectl`, `aws ssm`) returned.
///
/// The probe reports through [`TestResult`]; its `jump_host_status` and
/// `skip_kind` details and the shape of its message separate the cases. The
/// message text is never copied into the finding.
#[must_use]
pub fn route_probe(result: &TestResult) -> Verdict {
    let took = |v: Verdict| match result.latency_ms {
        Some(ms) => v.with(Field::Millis(ms)),
        None => v,
    };
    match result.status {
        TestStatus::Ok => took(Verdict::passed(FindingCode::ProbeOk)),
        TestStatus::Skipped => {
            let kind = result.skip_kind().unwrap_or_default();
            if kind.is_empty() {
                let missing = result
                    .skip_reason()
                    .is_some_and(|r| r.contains("not installed"));
                if missing {
                    Verdict::skipped(FindingCode::ProbeToolMissing, SkipReason::NotApplicable)
                        .then(RecommendedAction::CheckNetwork)
                } else {
                    Verdict::skipped(FindingCode::RouteNotChecked, SkipReason::NotSupportedYet)
                }
            } else {
                Verdict::skipped(
                    FindingCode::ProbeNeedsLogin,
                    SkipReason::NeedsInteractiveLogin,
                )
            }
        }
        TestStatus::Failed => {
            let error = result.error.as_deref().unwrap_or_default();
            let jump = result
                .details
                .get("jump_host_status")
                .map(String::as_str)
                .unwrap_or_default();
            let target = result
                .details
                .get("target_status")
                .map(String::as_str)
                .unwrap_or_default();
            let lower = error.to_ascii_lowercase();
            if lower.contains("host key verification failed")
                || lower.contains("remote host identification has changed")
            {
                Verdict::failed(FindingCode::ProbeHostKey).then(RecommendedAction::ReviewHostKey)
            } else if lower.contains("permission denied") {
                Verdict::failed(FindingCode::ProbeAuthDenied)
                    .then(RecommendedAction::EditConnection(EditField::JumpHost))
            } else if target == "failed" {
                Verdict::failed(FindingCode::ProbeTargetFailed)
                    .then(RecommendedAction::CheckNetwork)
            } else if jump == "failed" {
                Verdict::failed(FindingCode::ProbeJumpFailed)
                    .then(RecommendedAction::EditConnection(EditField::JumpHost))
            } else if lower.contains("invalid configuration") {
                Verdict::failed(FindingCode::ProbeInvalid)
                    .then(RecommendedAction::EditConnection(EditField::Host))
            } else {
                Verdict::failed(FindingCode::TcpError).then(RecommendedAction::CheckNetwork)
            }
        }
    }
}
