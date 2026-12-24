//! The English text of a report.
//!
//! A report is English whatever the interface language is, because it is meant
//! to be pasted into an issue. The dialog builds its own translated titles from
//! the same codes and uses [`fields_text`] only for the values.

use std::fmt::Write as _;

use super::model::{
    AddressClass, Check, CheckId, CheckStatus, ComponentId, Detail, DiagnosticsReport, Field,
    FindingCode, PackageChannel, RecommendedAction, SettingSource, SkipReason, StepId, Target,
};
use super::sanitize::{Identity, MAX_FREE_TEXT, clean, file_name, scrub};

/// The title of a step.
#[must_use]
pub const fn step_title(step: StepId) -> &'static str {
    match step {
        StepId::Configuration => "Configuration",
        StepId::Components => "Required components",
        StepId::Credentials => "Credentials",
        StepId::LocalChecks => "Local checks",
        StepId::RouteChecks => "Route checks",
    }
}

/// The name of a status.
#[must_use]
pub const fn status_word(status: CheckStatus) -> &'static str {
    match status {
        CheckStatus::Passed => "PASSED",
        CheckStatus::Warning => "WARNING",
        CheckStatus::Failed => "FAILED",
        CheckStatus::Skipped => "SKIPPED",
    }
}

/// The name of a component.
#[must_use]
pub const fn component_name(id: ComponentId) -> &'static str {
    match id {
        ComponentId::Ssh => "OpenSSH client",
        ComponentId::EmbeddedRdp => "embedded RDP client",
        ComponentId::FreeRdp => "FreeRDP 3 client",
        ComponentId::VncViewer => "VNC viewer",
        ComponentId::Browser => "web browser",
        ComponentId::EmbeddedWeb => "embedded web view",
        ComponentId::Kubectl => "kubectl",
        ComponentId::AwsCli => "AWS CLI",
    }
}

/// The name of a check.
#[must_use]
pub fn check_label(id: CheckId) -> String {
    match id {
        CheckId::Endpoint => "Host and port".into(),
        CheckId::JumpRoute => "Jump hosts".into(),
        CheckId::RouteSettings => "Route settings".into(),
        CheckId::Component(c) => component_name(c).into(),
        CheckId::CredentialSource => "Credential source".into(),
        CheckId::Vault => "Secret backend".into(),
        CheckId::KeyFile => "Key file".into(),
        CheckId::SshAgent => "SSH agent".into(),
        CheckId::Dns(t) => format!("DNS, {t}"),
        CheckId::KnownHost => "known_hosts".into(),
        CheckId::Tcp(t) => format!("TCP, {t}"),
        CheckId::Banner(t) => format!("Banner, {t}"),
        CheckId::Tls => "TLS handshake".into(),
        CheckId::Probe => "Route to the target".into(),
    }
}

/// The sentence of a finding, without its values.
#[must_use]
pub const fn message(code: FindingCode) -> &'static str {
    use FindingCode as C;
    match code {
        C::EndpointOk => "host and port are set",
        C::EndpointInvalid => "the host is empty or the port is not valid",
        C::HostUsesVariable => "the host uses a variable, which this check does not expand",
        C::RouteDirect => "no jump host, direct connection",
        C::RouteViaJump => "connects through jump hosts",
        C::RouteProxyCommand => {
            "the route is set by a ProxyCommand or ProxyJump option, which is not followed"
        }
        C::RouteIndirect => {
            "an RD Gateway, a SOCKS proxy or an SSH tunnel is on the route, which is not followed"
        }
        C::RouteInvalid => "the jump host chain cannot be used",
        C::CertificateCheckOff => "certificate checking is turned off",
        C::ComponentOk => "installed",
        C::ComponentMissing => "not installed",
        C::ComponentUnsupported => "installed, but not usable for this connection",
        C::CredentialsPrompt => "asked for when connecting",
        C::CredentialsNone => "no credentials are stored for this connection",
        C::VariableDefined => "the credential variable is defined",
        C::VariableMissing => "the credential variable is not defined",
        C::ScriptNotRun => "a credential script is set; diagnostics does not run it",
        C::VaultOk => "the secret backend answers and has an entry",
        C::VaultEntryUnknown => {
            "the secret backend answers; whether it has an entry cannot be told without reading it"
        }
        C::VaultNoEntry => "the secret backend has no entry for this connection",
        C::VaultLocked => "the secret backend is locked",
        C::VaultClientMissing => "the secret backend client is not installed",
        C::VaultUnavailable => "the secret backend does not answer",
        C::VaultUnknown => "the state of the secret backend could not be checked here",
        C::KeyFileOk => "the key file is there and its permissions are fine",
        C::KeyFileMissing => "the key file does not exist",
        C::KeyFileUnreadable => "the key file cannot be read",
        C::KeyFileLoosePermissions => "other users can read the key file",
        C::AgentOk => "the SSH agent answers",
        C::AgentUnavailable => "the SSH agent is not running or does not answer",
        C::AgentKeyNotLoaded => "the SSH agent has no keys loaded",
        C::DnsOk => "the name resolves",
        C::DnsFailed => "the name does not resolve",
        C::DnsTimeout => "name resolution timed out",
        C::DnsIpLiteral => "the host is an address, nothing to resolve",
        C::DnsByJumpHost => "the jump host resolves this name",
        C::KnownHostKnown => "the host is in known_hosts",
        C::KnownHostUnknown => {
            "the host is not in known_hosts; the first connection will ask to confirm its key"
        }
        C::KnownHostUnreadable => "known_hosts could not be read",
        C::TcpOk => "TCP connection works",
        C::TcpSlow => "TCP connection works but is slow",
        C::TcpRefused => "connection refused, nothing listens on this port",
        C::TcpTimeout => "no answer in time",
        C::TcpUnreachable => "no route to the host",
        C::TcpError => "the connection failed",
        C::BannerOk => "the server answered with the expected banner",
        C::BannerMismatch => "the server did not answer with the expected banner",
        C::BannerMissing => "the server sent no banner",
        C::TlsOk => "TLS handshake works (the certificate is not checked here)",
        C::TlsFailed => "TLS handshake failed",
        C::ProbeOk => "the target answers",
        C::ProbeJumpFailed => "the jump host does not answer",
        C::ProbeTargetFailed => "the jump host answers, but the target does not",
        C::ProbeAuthDenied => "the jump host refused the login",
        C::ProbeHostKey => "the jump host key does not match known_hosts",
        C::ProbeNeedsLogin => {
            "the jump host needs a password, passphrase or confirmation, which a probe does not give"
        }
        C::ProbeToolMissing => "a program the probe needs is not installed",
        C::RouteNotChecked => "this route cannot be checked by diagnostics yet",
        C::ProbeInvalid => "the connection settings cannot be probed",
        C::GatewayOk => "gateway answers",
        C::GatewayDown => "gateway does not answer",
        C::NotRun => "not run",
    }
}

/// What a skipped check says about why.
#[must_use]
pub const fn skip_text(reason: SkipReason) -> &'static str {
    match reason {
        SkipReason::NotApplicable => "not applicable",
        SkipReason::NotSupportedYet => "not available for this route yet",
        SkipReason::Blocked => "blocked by an earlier failure",
        SkipReason::NeedsInteractiveLogin => "needs an interactive login",
        SkipReason::Cancelled => "cancelled",
        SkipReason::TimedOut => "ran out of time",
    }
}

/// The advice for an action.
#[must_use]
pub fn action_text(action: RecommendedAction) -> String {
    match action {
        RecommendedAction::UnlockVault => "Unlock the secret backend.".into(),
        RecommendedAction::InstallComponent(c, channel) => {
            let how = match channel {
                PackageChannel::Flatpak => "in the Flatpak runtime or on the host",
                PackageChannel::Snap => "on the host (the snap needs it outside)",
                PackageChannel::Native => "with your package manager",
            };
            format!("Install the {} {how}.", component_name(c))
        }
        RecommendedAction::EditConnection(f) => {
            use super::model::EditField as E;
            let what = match f {
                E::Host => "host",
                E::Port => "port",
                E::KeyFile => "key file",
                E::JumpHost => "jump host",
                E::CredentialSource => "credential source",
            };
            format!("Check the {what} of the connection.")
        }
        RecommendedAction::FixSshAgent => "Start the SSH agent and load the key.".into(),
        RecommendedAction::ReviewHostKey => "Review the changed host key.".into(),
        RecommendedAction::CheckNetwork => {
            "Check the network, a firewall or a VPN between this computer and the host.".into()
        }
        RecommendedAction::Retry => "Run the checks again.".into(),
    }
}

const fn class_word(class: AddressClass) -> &'static str {
    match class {
        AddressClass::Loopback => "loopback address",
        AddressClass::Private => "private address",
        AddressClass::LinkLocal => "link-local address",
        AddressClass::Public => "public address",
    }
}

/// The values of a finding as text, for what `detail` allows.
///
/// A host is its alias (`target`, `jump-1`) in a safe report, and the cleaned
/// name after the alias in a detailed one.
#[must_use]
pub fn fields_text(fields: &[Field], detail: Detail, who: &Identity) -> String {
    let mut parts: Vec<String> = Vec::new();
    for field in fields
        .iter()
        .filter(|f| f.visible_in(detail) || is_alias(f))
    {
        match field {
            Field::Host(target, host) => parts.push(if detail == Detail::Detailed {
                format!("{target} ({})", clean(&scrub(host, who), 253))
            } else {
                target.to_string()
            }),
            Field::Port(p) => parts.push(format!("port {p}")),
            Field::Millis(ms) => parts.push(format!("{ms} ms")),
            Field::Count(n) => parts.push(format!("{n}")),
            Field::Version(v) => parts.push(clean(v, 40)),
            // The check's own label already names the component.
            Field::Component(_) => {}
            Field::AddressClass(c) => parts.push(class_word(*c).to_string()),
            Field::File(p) => parts.push(clean(&file_name(p), 80)),
            Field::Source(SettingSource::Connection) => parts.push("set on the connection".into()),
            Field::Source(SettingSource::Inherited) => parts.push("inherited".into()),
            Field::CredentialKind(k) => parts.push(clean(k, 20)),
            Field::ConnectionName(_) => {}
            Field::Raw(text) => {
                parts.push(format!("\"{}\"", clean(&scrub(text, who), MAX_FREE_TEXT)));
            }
        }
    }
    parts.join(", ")
}

/// A host is always shown in some form, as its alias; the other hidden fields are not.
const fn is_alias(field: &Field) -> bool {
    matches!(field, Field::Host(..))
}

fn check_line(check: &Check, detail: Detail, who: &Identity) -> String {
    let mut line = format!("  - {}: ", check_label(check.id));
    match (check.status, check.skip) {
        (CheckStatus::Skipped, Some(reason)) => {
            let _ = write!(line, "skipped, {}", skip_text(reason));
        }
        _ => line.push_str(message(check.finding.code)),
    }
    let values = fields_text(&check.finding.fields, detail, who);
    if !values.is_empty() {
        let _ = write!(line, " ({values})");
    }
    if check.status == CheckStatus::Warning {
        line.push_str(" [warning]");
    } else if check.status == CheckStatus::Failed {
        line.push_str(" [FAILED]");
    }
    line
}

/// The report as text to paste into an issue.
#[must_use]
pub fn render(report: &DiagnosticsReport, detail: Detail, who: &Identity) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "RustConn diagnostics report (schema {})",
        report.schema
    );
    let _ = writeln!(
        out,
        "Version: {}   Protocol: {}",
        clean(&report.app_version, 30),
        clean(&report.protocol, 20)
    );
    if detail == Detail::Detailed && !report.connection_name.is_empty() {
        let _ = writeln!(
            out,
            "Connection: {}",
            clean(&scrub(&report.connection_name, who), 80)
        );
    }
    let _ = writeln!(
        out,
        "Result: {} ({} failed, {} warning, {} skipped){}",
        status_word(report.verdict),
        report.count(CheckStatus::Failed),
        report.count(CheckStatus::Warning),
        report.count(CheckStatus::Skipped),
        if report.cancelled { ", cancelled" } else { "" }
    );
    if let Some(primary) = report.primary_check() {
        let values = fields_text(&primary.finding.fields, detail, who);
        let _ = writeln!(
            out,
            "Main cause: {}: {}{}",
            check_label(primary.id),
            message(primary.finding.code),
            if values.is_empty() {
                String::new()
            } else {
                format!(" ({values})")
            }
        );
    }
    for step in &report.steps {
        let _ = writeln!(
            out,
            "\n[{}] {}",
            step_title(step.step),
            status_word(step.status)
        );
        for check in &step.checks {
            let _ = writeln!(out, "{}", check_line(check, detail, who));
        }
    }
    if let Some(action) = report.primary_check().and_then(|c| c.action) {
        let _ = writeln!(out, "\nSuggested: {}", action_text(action));
    }
    let _ = writeln!(
        out,
        "\nTook {} ms. Safe to share: {}.",
        report.duration_ms,
        if detail == Detail::Safe {
            "host names, user names and paths are left out"
        } else {
            "host names are included, check before posting"
        }
    );
    out
}

/// Name of a target for a screen reader or a log line.
#[must_use]
pub fn target_word(target: Target) -> String {
    target.to_string()
}
