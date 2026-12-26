//! The words of the diagnostics dialog, translated.
//!
//! The report text in `rustconn_core::diagnostics::text` is English on purpose,
//! because it is pasted into issues. The dialog shows the same findings in the
//! interface language. Each sentence is a literal here so the extraction of
//! translatable strings finds it; the English of both must say the same thing.

use rustconn_core::diagnostics::model::{
    CheckId, CheckStatus, ComponentId, EditField, FindingCode, PackageChannel, RecommendedAction,
    SkipReason, StepId, Target,
};

use crate::i18n::{i18n, i18n_f};

/// The title of a step.
pub(super) fn step_title(step: StepId) -> String {
    match step {
        StepId::Configuration => i18n("Configuration"),
        StepId::Components => i18n("Required components"),
        StepId::Credentials => i18n("Credentials"),
        StepId::LocalChecks => i18n("Local checks"),
        StepId::RouteChecks => i18n("Route checks"),
    }
}

/// The word that says how a check came out, so colour is never the only sign.
pub(super) fn status_word(status: CheckStatus) -> String {
    match status {
        CheckStatus::Passed => i18n("Passed"),
        CheckStatus::Warning => i18n("Warning"),
        CheckStatus::Failed => i18n("Failed"),
        CheckStatus::Skipped => i18n("Skipped"),
    }
}

/// Why a check did not run.
pub(super) fn skip_text(reason: SkipReason) -> String {
    match reason {
        SkipReason::NotApplicable => i18n("Not applicable"),
        SkipReason::NotSupportedYet => i18n("Not available for this route yet"),
        SkipReason::Blocked => i18n("Blocked by an earlier failure"),
        SkipReason::NeedsInteractiveLogin => i18n("Needs an interactive login"),
        SkipReason::Cancelled => i18n("Cancelled"),
        SkipReason::TimedOut => i18n("Ran out of time"),
    }
}

fn component(id: ComponentId) -> String {
    match id {
        ComponentId::Ssh => i18n("OpenSSH client"),
        ComponentId::EmbeddedRdp => i18n("Embedded RDP client"),
        ComponentId::FreeRdp => i18n("FreeRDP 3 client"),
        ComponentId::VncViewer => i18n("VNC viewer"),
        ComponentId::Browser => i18n("Web browser"),
        ComponentId::EmbeddedWeb => i18n("Embedded web view"),
        ComponentId::Kubectl => i18n("kubectl"),
        ComponentId::AwsCli => i18n("AWS CLI"),
    }
}

/// The name of a check.
pub(super) fn check_label(id: CheckId) -> String {
    match id {
        CheckId::Endpoint => i18n("Host and port"),
        CheckId::JumpRoute => i18n("Jump hosts"),
        CheckId::RouteSettings => i18n("Route settings"),
        CheckId::Component(c) => component(c),
        CheckId::CredentialSource => i18n("Credential source"),
        CheckId::Vault => i18n("Secret backend"),
        CheckId::KeyFile => i18n("Key file"),
        CheckId::SshAgent => i18n("SSH agent"),
        CheckId::Dns(t) => i18n_f("DNS, {}", &[&target(t)]),
        CheckId::KnownHost => "known_hosts".to_string(),
        CheckId::Tcp(t) => i18n_f("TCP, {}", &[&target(t)]),
        CheckId::Banner(t) => i18n_f("Banner, {}", &[&target(t)]),
        CheckId::Tls => i18n("TLS handshake"),
        CheckId::Probe => i18n("Route to the target"),
    }
}

/// `target`, `jump-1`: names, not sentences, so they are not translated.
fn target(t: Target) -> String {
    t.to_string()
}

/// The sentence of a finding.
pub(super) fn finding(code: FindingCode) -> String {
    use FindingCode as C;
    match code {
        C::EndpointOk => i18n("host and port are set"),
        C::EndpointInvalid => i18n("the host is empty or the port is not valid"),
        C::HostUsesVariable => i18n("the host uses a variable, which this check does not expand"),
        C::RouteDirect => i18n("no jump host, direct connection"),
        C::RouteViaJump => i18n("connects through jump hosts"),
        C::RouteProxyCommand => {
            i18n("the route is set by a ProxyCommand or ProxyJump option, which is not followed")
        }
        C::RouteIndirect => i18n(
            "an RD Gateway, a SOCKS proxy or an SSH tunnel is on the route, which is not followed",
        ),
        C::RouteInvalid => i18n("the jump host chain cannot be used"),
        C::CertificateCheckOff => i18n("certificate checking is turned off"),
        C::ComponentOk => i18n("installed"),
        C::ComponentMissing => i18n("not installed"),
        C::ComponentUnsupported => i18n("installed, but not usable for this connection"),
        C::CredentialsPrompt => i18n("asked for when connecting"),
        C::CredentialsNone => i18n("no credentials are stored for this connection"),
        C::VariableDefined => i18n("the credential variable is defined"),
        C::VariableMissing => i18n("the credential variable is not defined"),
        C::ScriptNotRun => i18n("a credential script is set; diagnostics does not run it"),
        C::VaultOk => i18n("the secret backend answers and has an entry"),
        C::VaultEntryUnknown => i18n(
            "the secret backend answers; whether it has an entry cannot be told without reading it",
        ),
        C::VaultNoEntry => i18n("the secret backend has no entry for this connection"),
        C::VaultLocked => i18n("the secret backend is locked"),
        C::VaultClientMissing => i18n("the secret backend client is not installed"),
        C::VaultUnavailable => i18n("the secret backend does not answer"),
        C::VaultUnknown => i18n("the state of the secret backend could not be checked here"),
        C::KeyFileOk => i18n("the key file is there and its permissions are fine"),
        C::KeyFileMissing => i18n("the key file does not exist"),
        C::KeyFileUnreadable => i18n("the key file cannot be read"),
        C::KeyFileLoosePermissions => i18n("other users can read the key file"),
        C::AgentOk => i18n("the SSH agent answers"),
        C::AgentUnavailable => i18n("the SSH agent is not running or does not answer"),
        C::AgentKeyNotLoaded => i18n("the SSH agent has no keys loaded"),
        C::DnsOk => i18n("the name resolves"),
        C::DnsFailed => i18n("the name does not resolve"),
        C::DnsTimeout => i18n("name resolution timed out"),
        C::DnsIpLiteral => i18n("the host is an address, nothing to resolve"),
        C::DnsByJumpHost => i18n("the jump host resolves this name"),
        C::KnownHostKnown => i18n("the host is in known_hosts"),
        C::KnownHostUnknown => {
            i18n("the host is not in known_hosts; the first connection will ask to confirm its key")
        }
        C::KnownHostUnreadable => i18n("known_hosts could not be read"),
        C::TcpOk => i18n("TCP connection works"),
        C::TcpSlow => i18n("TCP connection works but is slow"),
        C::TcpRefused => i18n("connection refused, nothing listens on this port"),
        C::TcpTimeout => i18n("no answer in time"),
        C::TcpUnreachable => i18n("no route to the host"),
        C::TcpError => i18n("the connection failed"),
        C::BannerOk => i18n("the server answered with the expected banner"),
        C::BannerMismatch => i18n("the server did not answer with the expected banner"),
        C::BannerMissing => i18n("the server sent no banner"),
        C::TlsOk => i18n("TLS handshake works (the certificate is not checked here)"),
        C::TlsFailed => i18n("TLS handshake failed"),
        C::ProbeOk => i18n("the target answers"),
        C::ProbeJumpFailed => i18n("the jump host does not answer"),
        C::ProbeTargetFailed => i18n("the jump host answers, but the target does not"),
        C::ProbeAuthDenied => i18n("the jump host refused the login"),
        C::ProbeHostKey => i18n("the jump host key does not match known_hosts"),
        C::ProbeNeedsLogin => i18n(
            "the jump host needs a password, passphrase or confirmation, which a probe does not give",
        ),
        C::ProbeToolMissing => i18n("a program the probe needs is not installed"),
        C::RouteNotChecked => i18n("this route cannot be checked by diagnostics yet"),
        C::ProbeInvalid => i18n("the connection settings cannot be probed"),
        C::GatewayOk => i18n("gateway answers"),
        C::GatewayDown => i18n("gateway does not answer"),
        C::NotRun => i18n("not run"),
    }
}

/// The advice for an action.
pub(super) fn action_text(action: RecommendedAction) -> String {
    match action {
        RecommendedAction::UnlockVault => i18n("Unlock the secret backend."),
        RecommendedAction::InstallComponent(c, channel) => {
            let how = match channel {
                PackageChannel::Flatpak => i18n("in the Flatpak runtime or on the host"),
                PackageChannel::Snap => i18n("on the host (the snap needs it outside)"),
                PackageChannel::Native => i18n("with your package manager"),
            };
            i18n_f("Install the {} {}.", &[&component(c), &how])
        }
        RecommendedAction::EditConnection(f) => {
            let what = match f {
                EditField::Host => i18n("host"),
                EditField::Port => i18n("port"),
                EditField::KeyFile => i18n("key file"),
                EditField::JumpHost => i18n("jump host"),
                EditField::CredentialSource => i18n("credential source"),
            };
            i18n_f("Check the {} of the connection.", &[&what])
        }
        RecommendedAction::FixSshAgent => i18n("Start the SSH agent and load the key."),
        RecommendedAction::ReviewHostKey => i18n("Review the changed host key."),
        RecommendedAction::CheckNetwork => {
            i18n("Check the network, a firewall or a VPN between this computer and the host.")
        }
        RecommendedAction::Retry => i18n("Run the checks again."),
    }
}

/// The label of the button for an action the application can carry out, or
/// `None` for advice with nothing to press.
pub(super) fn action_button(action: RecommendedAction) -> Option<String> {
    match action {
        RecommendedAction::UnlockVault => Some(i18n("Unlock")),
        RecommendedAction::EditConnection(_) => Some(i18n("Edit Connection…")),
        _ => None,
    }
}
