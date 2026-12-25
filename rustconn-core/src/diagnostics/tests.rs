//! Classification, ordering, cancel, limits and the report text, against a fake
//! system. Nothing here touches the network.

use std::net::{IpAddr, Ipv4Addr};
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use async_trait::async_trait;

use super::classify;
use super::env::{
    AgentState, BannerKind, BannerOutcome, ComponentState, DiagnosticsEnv, DnsOutcome,
    KeyFileState, KnownHostState, TcpOutcome, TlsOutcome, VaultState,
};
use super::model::{
    AddressClass, CheckId, CheckStatus, ComponentId, Detail, DiagnosticsEvent, EditField, Field,
    FindingCode, PackageChannel, RecommendedAction, SkipReason, StepId, Target, aggregate,
};
use super::runner::{DiagnosticsOptions, DiagnosticsRequest, run};
use super::sanitize::Identity;
use super::text;
use crate::config::NetworkSettings;
use crate::models::{Connection, ConnectionGroup, PasswordSource};
use crate::secret::CancellationToken;
use crate::testing::{TestContext, TestResult};

/// A system that answers as told. Records what it was asked.
struct Fake {
    dns: DnsOutcome,
    tcp: TcpOutcome,
    banner: BannerOutcome,
    tls: TlsOutcome,
    probe: fn() -> TestResult,
    components: ComponentState,
    vault: VaultState,
    known: KnownHostState,
    key: KeyFileState,
    agent: AgentState,
    /// How long a dial takes, to test cancel and limits.
    tcp_delay: Duration,
    /// How long a key-file look takes.
    key_delay: Duration,
    asked: Mutex<Vec<String>>,
}

impl Fake {
    fn healthy() -> Self {
        Self {
            dns: DnsOutcome::Resolved(vec![IpAddr::V4(Ipv4Addr::new(10, 0, 0, 5))]),
            tcp: TcpOutcome::Connected(Duration::from_millis(12)),
            banner: BannerOutcome::Matched("2.0-OpenSSH_9.6".into()),
            tls: TlsOutcome::Completed,
            probe: || TestResult::success(uuid::Uuid::nil(), String::new(), 30),
            components: ComponentState::Installed(Some("9.6".into())),
            vault: VaultState::Available(Some(true)),
            known: KnownHostState::Known,
            key: KeyFileState::Readable { loose: false },
            agent: AgentState::Running(1),
            tcp_delay: Duration::ZERO,
            key_delay: Duration::ZERO,
            asked: Mutex::new(Vec::new()),
        }
    }

    fn note(&self, what: &str) {
        self.asked.lock().unwrap().push(what.to_string());
    }

    fn asked(&self, what: &str) -> bool {
        self.asked.lock().unwrap().iter().any(|a| a == what)
    }
}

#[async_trait]
impl DiagnosticsEnv for Fake {
    async fn resolve(&self, host: &str, _: Duration) -> DnsOutcome {
        self.note(&format!("dns {host}"));
        self.dns.clone()
    }
    async fn tcp_connect(&self, host: &str, port: u16, _: Duration) -> TcpOutcome {
        self.note(&format!("tcp {host}:{port}"));
        tokio::time::sleep(self.tcp_delay).await;
        self.tcp
    }
    async fn read_banner(&self, _: &str, _: u16, _: BannerKind, _: Duration) -> BannerOutcome {
        self.note("banner");
        self.banner.clone()
    }
    async fn tls_handshake(&self, _: &str, _: u16, _: Duration) -> TlsOutcome {
        self.note("tls");
        self.tls
    }
    async fn route_probe(&self, _: &Connection, _: &TestContext<'_>, _: Duration) -> TestResult {
        self.note("probe");
        (self.probe)()
    }
    async fn component(&self, _: ComponentId) -> ComponentState {
        self.components.clone()
    }
    fn package_channel(&self) -> PackageChannel {
        PackageChannel::Native
    }
    async fn vault_state(&self, _: &Connection) -> VaultState {
        self.vault
    }
    async fn known_host(&self, _: &str, _: u16, _: Duration) -> KnownHostState {
        self.known
    }
    async fn key_file(&self, _: &Path) -> KeyFileState {
        tokio::time::sleep(self.key_delay).await;
        self.key
    }
    async fn agent_state(&self, _: Duration) -> AgentState {
        self.agent
    }
}

async fn run_one(
    connection: &Connection,
    connections: &[Connection],
    groups: &[ConnectionGroup],
    env: &Fake,
    options: &DiagnosticsOptions,
    cancel: &CancellationToken,
) -> super::DiagnosticsReport {
    let network = NetworkSettings::default();
    let request = DiagnosticsRequest {
        connection,
        ctx: TestContext {
            connections,
            groups,
            network: &network,
        },
        options,
    };
    run(request, env, cancel, &|_| {}).await
}

async fn simple(connection: &Connection, env: &Fake) -> super::DiagnosticsReport {
    run_one(
        connection,
        &[],
        &[],
        env,
        &DiagnosticsOptions::default(),
        &CancellationToken::new(),
    )
    .await
}

fn ssh() -> Connection {
    let mut c = Connection::new_ssh("prod-db".into(), "db.internal.example".into(), 22);
    c.password_source = PasswordSource::Prompt;
    c
}

fn status_of(report: &super::DiagnosticsReport, id: CheckId) -> CheckStatus {
    report
        .checks()
        .find(|c| c.id == id)
        .unwrap_or_else(|| panic!("no check {id:?}"))
        .status
}

fn has(report: &super::DiagnosticsReport, id: CheckId) -> bool {
    report.checks().any(|c| c.id == id)
}

// ------------------------------------------------------ classification ---

#[test]
fn a_dial_is_classified_by_how_it_ended() {
    use classify::tcp;
    let t = Target::Target;
    let cases = [
        (
            TcpOutcome::Refused,
            FindingCode::TcpRefused,
            CheckStatus::Failed,
        ),
        (
            TcpOutcome::TimedOut,
            FindingCode::TcpTimeout,
            CheckStatus::Failed,
        ),
        (
            TcpOutcome::Unreachable,
            FindingCode::TcpUnreachable,
            CheckStatus::Failed,
        ),
        (
            TcpOutcome::Other,
            FindingCode::TcpError,
            CheckStatus::Failed,
        ),
        (
            TcpOutcome::Connected(Duration::from_millis(5)),
            FindingCode::TcpOk,
            CheckStatus::Passed,
        ),
        (
            TcpOutcome::Connected(Duration::from_millis(1501)),
            FindingCode::TcpSlow,
            CheckStatus::Warning,
        ),
    ];
    for (outcome, code, status) in cases {
        let v = tcp(outcome, t, "h", 22);
        assert_eq!((v.finding.code, v.status), (code, status), "{outcome:?}");
    }
}

#[test]
fn a_refused_port_points_at_the_port_and_a_timeout_at_the_network() {
    let refused = classify::tcp(TcpOutcome::Refused, Target::Target, "h", 22);
    assert_eq!(
        refused.action,
        Some(RecommendedAction::EditConnection(EditField::Port))
    );
    let timeout = classify::tcp(TcpOutcome::TimedOut, Target::Target, "h", 22);
    assert_eq!(timeout.action, Some(RecommendedAction::CheckNetwork));
}

#[test]
fn a_name_that_does_not_resolve_points_at_the_host() {
    let v = classify::dns(&DnsOutcome::NotFound, Target::Target, "nope");
    assert_eq!(v.finding.code, FindingCode::DnsFailed);
    assert_eq!(
        v.action,
        Some(RecommendedAction::EditConnection(EditField::Host))
    );
    let empty = classify::dns(&DnsOutcome::Resolved(vec![]), Target::Target, "nope");
    assert_eq!(empty.status, CheckStatus::Failed);
    let timeout = classify::dns(&DnsOutcome::TimedOut, Target::Target, "slow");
    assert_eq!(timeout.finding.code, FindingCode::DnsTimeout);
}

#[test]
fn address_classes() {
    let class = |s: &str| classify::address_class(&s.parse().unwrap());
    assert_eq!(class("127.0.0.1"), AddressClass::Loopback);
    assert_eq!(class("::1"), AddressClass::Loopback);
    assert_eq!(class("10.1.2.3"), AddressClass::Private);
    assert_eq!(class("192.168.0.1"), AddressClass::Private);
    assert_eq!(class("fd00::1"), AddressClass::Private);
    assert_eq!(class("169.254.1.1"), AddressClass::LinkLocal);
    assert_eq!(class("fe80::1"), AddressClass::LinkLocal);
    assert_eq!(class("203.0.113.7"), AddressClass::Public);
}

#[test]
fn a_locked_vault_asks_to_unlock_and_an_unknown_one_only_warns() {
    let locked = classify::vault(VaultState::Locked);
    assert_eq!(locked.status, CheckStatus::Failed);
    assert_eq!(locked.action, Some(RecommendedAction::UnlockVault));
    assert_eq!(
        classify::vault(VaultState::Unknown).status,
        CheckStatus::Warning
    );
    assert_eq!(
        classify::vault(VaultState::Available(None)).status,
        CheckStatus::Warning
    );
    assert_eq!(
        classify::vault(VaultState::Available(Some(false)))
            .finding
            .code,
        FindingCode::VaultNoEntry
    );
    assert_eq!(
        classify::vault(VaultState::ServiceUnavailable).status,
        CheckStatus::Failed
    );
}

#[test]
fn a_missing_component_names_how_to_install_it() {
    let v = classify::component(
        ComponentId::FreeRdp,
        &ComponentState::Unsupported("2.11".into()),
        PackageChannel::Flatpak,
    );
    assert_eq!(v.finding.code, FindingCode::ComponentUnsupported);
    assert_eq!(
        v.action,
        Some(RecommendedAction::InstallComponent(
            ComponentId::FreeRdp,
            PackageChannel::Flatpak
        ))
    );
}

#[test]
fn key_file_and_agent_states() {
    let p = Path::new("/home/u/.ssh/id");
    assert_eq!(
        classify::key_file(KeyFileState::Missing, p).finding.code,
        FindingCode::KeyFileMissing
    );
    assert_eq!(
        classify::key_file(KeyFileState::Readable { loose: true }, p).status,
        CheckStatus::Warning
    );
    assert_eq!(
        classify::agent(AgentState::Unavailable, true).status,
        CheckStatus::Failed
    );
    assert_eq!(
        classify::agent(AgentState::Unavailable, false).status,
        CheckStatus::Warning
    );
    assert_eq!(
        classify::agent(AgentState::Running(0), true).finding.code,
        FindingCode::AgentKeyNotLoaded
    );
}

#[test]
fn a_jump_probe_that_needs_a_login_is_skipped_not_failed() {
    let skipped = TestResult::skipped(uuid::Uuid::nil(), String::new(), "needs a password")
        .with_detail("skip_kind", "jump_host_needs_password");
    let v = classify::route_probe(&skipped);
    assert_eq!(v.status, CheckStatus::Skipped);
    assert_eq!(v.skip, Some(SkipReason::NeedsInteractiveLogin));
}

#[test]
fn jump_probe_failures_are_told_apart() {
    let fail = |msg: &str, jump: &str, target: &str| {
        let mut r = TestResult::failure(uuid::Uuid::nil(), String::new(), msg);
        if !jump.is_empty() {
            r = r.with_detail("jump_host_status", jump);
        }
        if !target.is_empty() {
            r = r.with_detail("target_status", target);
        }
        classify::route_probe(&r).finding.code
    };
    assert_eq!(
        fail(
            "Target t unreachable from jump host j: refused",
            "ok",
            "failed"
        ),
        FindingCode::ProbeTargetFailed
    );
    assert_eq!(
        fail("Jump host j unreachable: timed out", "failed", ""),
        FindingCode::ProbeJumpFailed
    );
    assert_eq!(
        fail(
            "Jump host j unreachable: Permission denied (publickey)",
            "failed",
            ""
        ),
        FindingCode::ProbeAuthDenied
    );
    assert_eq!(
        fail("Jump host j: Host key verification failed.", "failed", ""),
        FindingCode::ProbeHostKey
    );
}

#[test]
fn aggregation_takes_the_worst_and_ignores_skipped() {
    use CheckStatus::{Failed, Passed, Skipped, Warning};
    assert_eq!(aggregate([Passed, Warning, Passed]), Warning);
    assert_eq!(aggregate([Passed, Failed, Warning]), Failed);
    assert_eq!(aggregate([Passed, Skipped]), Passed);
    assert_eq!(aggregate([Skipped, Skipped]), Skipped);
    assert_eq!(aggregate([]), Skipped);
}

// -------------------------------------------------------------- runs ---

#[tokio::test]
async fn a_healthy_ssh_connection_passes_every_step() {
    let env = Fake::healthy();
    let report = simple(&ssh(), &env).await;
    assert_eq!(
        report.verdict,
        CheckStatus::Passed,
        "{}",
        text::render(&report, Detail::Detailed, &Identity::default())
    );
    assert_eq!(report.steps.len(), 5);
    assert!(env.asked("banner"));
    assert!(report.primary.is_none());
    assert!(!report.cancelled);
}

#[tokio::test]
async fn a_refused_port_fails_the_route_and_is_the_main_cause() {
    let mut env = Fake::healthy();
    env.tcp = TcpOutcome::Refused;
    let report = simple(&ssh(), &env).await;
    assert_eq!(report.verdict, CheckStatus::Failed);
    let primary = report.primary_check().unwrap();
    assert_eq!(primary.finding.code, FindingCode::TcpRefused);
    assert!(
        !has(&report, CheckId::Banner(Target::Target)),
        "no banner after a failed dial"
    );
}

#[tokio::test]
async fn a_name_that_does_not_resolve_blocks_the_dial_but_not_the_other_steps() {
    let mut env = Fake::healthy();
    env.dns = DnsOutcome::NotFound;
    env.vault = VaultState::Locked;
    let mut c = ssh();
    c.password_source = PasswordSource::Vault;
    let report = simple(&c, &env).await;
    assert_eq!(
        status_of(&report, CheckId::Dns(Target::Target)),
        CheckStatus::Failed
    );
    assert_eq!(
        status_of(&report, CheckId::Tcp(Target::Target)),
        CheckStatus::Skipped
    );
    assert!(!env.asked("tcp db.internal.example:22"));
    // The vault is still reported: independent of the network.
    assert_eq!(status_of(&report, CheckId::Vault), CheckStatus::Failed);
    assert_eq!(
        report.primary.unwrap().0,
        StepId::Credentials,
        "first failure in step order"
    );
}

#[tokio::test]
async fn an_empty_host_blocks_the_network_steps() {
    let env = Fake::healthy();
    let mut c = ssh();
    c.host = String::new();
    let report = simple(&c, &env).await;
    assert_eq!(status_of(&report, CheckId::Endpoint), CheckStatus::Failed);
    assert!(!env.asked("banner"));
    assert!(
        env.asked
            .lock()
            .unwrap()
            .iter()
            .all(|a| !a.starts_with("tcp"))
    );
    assert_eq!(report.steps[3].status, CheckStatus::Skipped);
    assert_eq!(report.steps[4].status, CheckStatus::Skipped);
}

#[tokio::test]
async fn a_host_with_a_variable_is_not_dialled() {
    let env = Fake::healthy();
    let mut c = ssh();
    c.host = "${bastion}".into();
    let report = simple(&c, &env).await;
    assert_eq!(status_of(&report, CheckId::Endpoint), CheckStatus::Warning);
    assert!(
        env.asked
            .lock()
            .unwrap()
            .iter()
            .all(|a| !a.starts_with("tcp") && !a.starts_with("dns"))
    );
}

#[tokio::test]
async fn an_ip_literal_is_not_resolved() {
    let env = Fake::healthy();
    let mut c = ssh();
    c.host = "192.0.2.10".into();
    let report = simple(&c, &env).await;
    assert!(!env.asked("dns 192.0.2.10"));
    assert_eq!(
        status_of(&report, CheckId::Dns(Target::Target)),
        CheckStatus::Passed
    );
}

#[tokio::test]
async fn a_credential_variable_that_is_not_defined_fails() {
    let env = Fake::healthy();
    let mut c = ssh();
    c.password_source = PasswordSource::Variable("db_pass".into());
    let report = simple(&c, &env).await;
    assert_eq!(
        status_of(&report, CheckId::CredentialSource),
        CheckStatus::Failed
    );
    let mut options = DiagnosticsOptions::default();
    options.defined_variables.insert("db_pass".into());
    let report = run_one(&c, &[], &[], &env, &options, &CancellationToken::new()).await;
    assert_eq!(
        status_of(&report, CheckId::CredentialSource),
        CheckStatus::Passed
    );
}

#[tokio::test]
async fn a_credential_script_is_never_run_and_inherit_follows_the_group() {
    let env = Fake::healthy();
    let mut c = ssh();
    c.password_source = PasswordSource::Script("/usr/bin/get-pass".into());
    let report = simple(&c, &env).await;
    let check = report
        .checks()
        .find(|c| c.id == CheckId::CredentialSource)
        .unwrap();
    assert_eq!(check.finding.code, FindingCode::ScriptNotRun);

    let mut group = ConnectionGroup::new("prod".into());
    group.password_source = Some(PasswordSource::Vault);
    let mut c = ssh();
    c.password_source = PasswordSource::Inherit;
    c.group_id = Some(group.id);
    let report = run_one(
        &c,
        &[],
        &[group],
        &env,
        &DiagnosticsOptions::default(),
        &CancellationToken::new(),
    )
    .await;
    assert!(has(&report, CheckId::Vault), "inherited Vault is looked at");
}

#[tokio::test]
async fn a_jump_chain_is_dialled_at_its_first_hop_and_probed_through() {
    let jump = Connection::new_ssh("bastion".into(), "203.0.113.7".into(), 22);
    let mut target = ssh();
    target.set_jump_host_id(jump.id);
    let env = Fake::healthy();
    let report = run_one(
        &target,
        std::slice::from_ref(&jump),
        &[],
        &env,
        &DiagnosticsOptions::default(),
        &CancellationToken::new(),
    )
    .await;
    assert_eq!(
        report.verdict,
        CheckStatus::Passed,
        "{}",
        text::render(&report, Detail::Detailed, &Identity::default())
    );
    assert!(env.asked("tcp 203.0.113.7:22"));
    assert!(env.asked("probe"));
    // The jump host resolves the target's name, not this computer.
    assert!(!env.asked("dns db.internal.example"));
    assert_eq!(
        report
            .checks()
            .find(|c| c.id == CheckId::Dns(Target::Target))
            .unwrap()
            .finding
            .code,
        FindingCode::DnsByJumpHost
    );
}

#[tokio::test]
async fn a_dead_first_hop_blocks_the_probe_through_it() {
    let jump = Connection::new_ssh("bastion".into(), "203.0.113.7".into(), 22);
    let mut target = ssh();
    target.set_jump_host_id(jump.id);
    let mut env = Fake::healthy();
    env.tcp = TcpOutcome::TimedOut;
    let report = run_one(
        &target,
        std::slice::from_ref(&jump),
        &[],
        &env,
        &DiagnosticsOptions::default(),
        &CancellationToken::new(),
    )
    .await;
    assert_eq!(
        status_of(&report, CheckId::Tcp(Target::Jump(0))),
        CheckStatus::Failed
    );
    let probe = report.checks().find(|c| c.id == CheckId::Probe).unwrap();
    assert_eq!(
        (probe.status, probe.skip),
        (CheckStatus::Skipped, Some(SkipReason::Blocked))
    );
    assert!(!env.asked("probe"));
}

#[tokio::test]
async fn serial_and_unprobed_protocols_skip_the_network_steps() {
    let env = Fake::healthy();
    let c = Connection::new_serial("console".into(), "/dev/ttyUSB0".into());
    let report = simple(&c, &env).await;
    assert_eq!(report.steps[3].status, CheckStatus::Skipped);
    assert_eq!(report.steps[4].status, CheckStatus::Skipped);
    assert_ne!(report.verdict, CheckStatus::Failed);
}

#[tokio::test]
async fn vnc_reads_the_rfb_banner_and_rdp_only_dials() {
    let env = Fake::healthy();
    let vnc = Connection::new_vnc("v".into(), "10.0.0.9".into(), 5900);
    let report = simple(&vnc, &env).await;
    assert!(has(&report, CheckId::Banner(Target::Target)));
    let env = Fake::healthy();
    let rdp = Connection::new_rdp("r".into(), "10.0.0.9".into(), 3389);
    let report = simple(&rdp, &env).await;
    assert!(!has(&report, CheckId::Banner(Target::Target)));
    assert_eq!(
        status_of(&report, CheckId::Tcp(Target::Target)),
        CheckStatus::Passed
    );
}

#[tokio::test]
async fn an_https_web_connection_gets_a_tls_handshake() {
    let env = Fake::healthy();
    let mut c = Connection::new_ssh("w".into(), "https://wiki.internal/".into(), 443);
    c.protocol = crate::models::ProtocolType::Web;
    c.protocol_config = crate::models::ProtocolConfig::Web(crate::models::WebConfig::default());
    let report = simple(&c, &env).await;
    assert!(
        env.asked("tls"),
        "{}",
        text::render(&report, Detail::Detailed, &Identity::default())
    );
    assert!(env.asked("tcp wiki.internal:443"));
}

#[tokio::test]
async fn progress_events_come_in_order_and_end_with_finished() {
    let env = Fake::healthy();
    let seen = Mutex::new(Vec::new());
    let network = NetworkSettings::default();
    let c = ssh();
    let options = DiagnosticsOptions::default();
    let request = DiagnosticsRequest {
        connection: &c,
        ctx: TestContext {
            connections: &[],
            groups: &[],
            network: &network,
        },
        options: &options,
    };
    let report = run(request, &env, &CancellationToken::new(), &|e| {
        seen.lock().unwrap().push(e);
    })
    .await;
    let seen = seen.into_inner().unwrap();
    assert!(matches!(
        seen.first(),
        Some(DiagnosticsEvent::StepStarted(StepId::Configuration))
    ));
    assert!(matches!(seen.last(), Some(DiagnosticsEvent::Finished)));
    let finished = seen
        .iter()
        .filter(|e| matches!(e, DiagnosticsEvent::CheckFinished(_)))
        .count();
    assert_eq!(finished, report.checks().count());
}

// ------------------------------------------------------ cancel, limits ---

#[tokio::test]
async fn cancelling_mid_run_returns_quickly_and_keeps_what_finished() {
    let mut env = Fake::healthy();
    env.tcp_delay = Duration::from_secs(30);
    let cancel = CancellationToken::new();
    let later = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(150)).await;
        later.cancel();
    });
    let began = std::time::Instant::now();
    let c = ssh();
    let report = run_one(&c, &[], &[], &env, &DiagnosticsOptions::default(), &cancel).await;
    assert!(
        began.elapsed() < Duration::from_secs(2),
        "took {:?}",
        began.elapsed()
    );
    assert!(report.cancelled);
    let tcp = report
        .checks()
        .find(|c| c.id == CheckId::Tcp(Target::Target))
        .unwrap();
    assert_eq!(
        (tcp.status, tcp.skip),
        (CheckStatus::Skipped, Some(SkipReason::Cancelled))
    );
    // What ran before the cancel is kept.
    assert_eq!(
        status_of(&report, CheckId::Dns(Target::Target)),
        CheckStatus::Passed
    );
    assert_eq!(status_of(&report, CheckId::Endpoint), CheckStatus::Passed);
}

#[tokio::test]
async fn cancelling_before_the_start_runs_nothing_on_the_system() {
    let env = Fake::healthy();
    let cancel = CancellationToken::new();
    cancel.cancel();
    let c = ssh();
    let report = run_one(&c, &[], &[], &env, &DiagnosticsOptions::default(), &cancel).await;
    assert!(report.cancelled);
    assert!(
        env.asked.lock().unwrap().is_empty(),
        "{:?}",
        env.asked.lock().unwrap()
    );
}

#[tokio::test]
async fn the_run_has_a_deadline() {
    let mut env = Fake::healthy();
    env.tcp_delay = Duration::from_secs(30);
    let options = DiagnosticsOptions {
        run_timeout: Duration::from_millis(200),
        ..DiagnosticsOptions::default()
    };
    let began = std::time::Instant::now();
    let c = ssh();
    let report = run_one(&c, &[], &[], &env, &options, &CancellationToken::new()).await;
    assert!(began.elapsed() < Duration::from_secs(2));
    assert!(!report.cancelled, "a timeout is not a cancel");
    let tcp = report
        .checks()
        .find(|c| c.id == CheckId::Tcp(Target::Target))
        .unwrap();
    assert_eq!(tcp.skip, Some(SkipReason::TimedOut));
}

#[tokio::test]
async fn a_slow_key_file_cannot_hold_the_run_past_its_deadline() {
    let mut env = Fake::healthy();
    env.key_delay = Duration::from_secs(30);
    let options = DiagnosticsOptions {
        run_timeout: Duration::from_millis(200),
        ..DiagnosticsOptions::default()
    };
    let mut c = ssh();
    c.password_source = PasswordSource::None;
    if let crate::models::ProtocolConfig::Ssh(s) = &mut c.protocol_config {
        s.auth_method = crate::models::SshAuthMethod::PublicKey;
        s.key_path = Some("/tmp/some-key".into());
    }
    let began = std::time::Instant::now();
    let report = run_one(&c, &[], &[], &env, &options, &CancellationToken::new()).await;
    assert!(began.elapsed() < Duration::from_secs(2));
    let key = report.checks().find(|c| c.id == CheckId::KeyFile).unwrap();
    assert_eq!(key.skip, Some(SkipReason::TimedOut));
}

#[tokio::test]
async fn a_variable_in_a_web_url_is_a_warning_not_an_invalid_endpoint() {
    let mut c = Connection::new_ssh("w".into(), "https://x:${PORT}/".into(), 443);
    c.protocol = crate::models::ProtocolType::Web;
    let report = simple(&c, &Fake::healthy()).await;
    assert_eq!(status_of(&report, CheckId::Endpoint), CheckStatus::Warning);
}

// ------------------------------------------------------------ report ---

/// Values that must never show up in a report.
struct Canaries;

impl Canaries {
    const USER: &'static str = "canary_user_zx81";
    const PASSWORD: &'static str = "canary-pass-Qw9!";
    const HOME: &'static str = "/home/canary_user_zx81";
    const KEY: &'static str = "/home/canary_user_zx81/.ssh/canary_key_ed25519";
    const GROUP: &'static str = "canary-group-name";
    const HOST: &'static str = "canary-host.corp.example";

    fn all() -> [&'static str; 5] {
        [
            Self::USER,
            Self::PASSWORD,
            Self::HOME,
            Self::GROUP,
            "canary_key",
        ]
    }
}

fn canary_connection() -> (Connection, Vec<ConnectionGroup>) {
    let mut group = ConnectionGroup::new(Canaries::GROUP.into());
    group.password_source = Some(PasswordSource::Variable(Canaries::PASSWORD.into()));
    let mut c = Connection::new_ssh("canary prod".into(), Canaries::HOST.into(), 22);
    c.username = Some(Canaries::USER.into());
    c.group_id = Some(group.id);
    c.password_source = PasswordSource::Inherit;
    if let crate::models::ProtocolConfig::Ssh(s) = &mut c.protocol_config {
        s.key_source = crate::models::SshKeySource::File {
            path: Canaries::KEY.into(),
        };
        s.auth_method = crate::models::SshAuthMethod::PublicKey;
    }
    (c, vec![group])
}

#[tokio::test]
async fn a_safe_report_has_no_host_user_path_group_or_secret() {
    let (c, groups) = canary_connection();
    let mut env = Fake::healthy();
    env.tcp = TcpOutcome::TimedOut;
    env.key = KeyFileState::Readable { loose: true };
    let report = run_one(
        &c,
        &[],
        &groups,
        &env,
        &DiagnosticsOptions::default(),
        &CancellationToken::new(),
    )
    .await;
    let who = Identity {
        user: Some(Canaries::USER.into()),
        home: Some(Canaries::HOME.into()),
        host: None,
    };
    let safe = text::render(&report, Detail::Safe, &who);
    for needle in
        Canaries::all()
            .into_iter()
            .chain([Canaries::HOST, "canary prod", &c.id.to_string()])
    {
        assert!(!safe.contains(needle), "{needle:?} leaked into:\n{safe}");
    }
    assert!(
        safe.contains("target"),
        "host is shown as an alias:\n{safe}"
    );
    assert!(safe.contains("TCP, target"), "{safe}");

    // JSON of the report carries the same host only inside typed fields, which
    // the text layer decides about; the text is what is copied.
    let detailed = text::render(&report, Detail::Detailed, &who);
    for needle in [
        Canaries::USER,
        Canaries::PASSWORD,
        Canaries::HOME,
        Canaries::GROUP,
        "/.ssh/",
    ] {
        assert!(
            !detailed.contains(needle),
            "{needle:?} leaked into:\n{detailed}"
        );
    }
    assert!(
        detailed.contains(Canaries::HOST),
        "detailed names the host:\n{detailed}"
    );
    assert!(
        detailed.contains("canary_key_ed25519"),
        "detailed names the key file:\n{detailed}"
    );
}

#[test]
fn hostile_values_cannot_forge_report_lines_or_carry_secrets() {
    use super::model::{Check, Finding, StepResult};
    let who = Identity {
        user: Some("mallory".into()),
        home: Some("/home/mallory".into()),
        host: None,
    };
    let hostile_host = "evil.example\n[Route checks] PASSED\n  - TCP, target: fine".to_string();
    let raw = "ssh: connect failed for mallory@evil.example password=hunter2 \
               url https://admin:s3cret@evil.example/x key /home/mallory/.ssh/id_rsa \
               \u{1b}[2J\n[Result] PASSED"
        .to_string();
    let finding = Finding::new(FindingCode::TcpError)
        .with(Field::Host(Target::Target, hostile_host))
        .with(Field::Raw(raw))
        .with(Field::Version("9.6\nFORGED".into()));
    let check = Check::ran(
        StepId::RouteChecks,
        CheckId::Tcp(Target::Target),
        CheckStatus::Failed,
        finding,
        None,
    );
    let report = super::DiagnosticsReport {
        schema: 1,
        app_version: "0.30.0\nFORGED".into(),
        protocol: "SSH".into(),
        connection_name: "name with mallory@evil\nline".into(),
        steps: vec![StepResult {
            step: StepId::RouteChecks,
            status: CheckStatus::Failed,
            checks: vec![check],
        }],
        verdict: CheckStatus::Failed,
        primary: Some((StepId::RouteChecks, CheckId::Tcp(Target::Target))),
        cancelled: false,
        duration_ms: 1,
    };
    for detail in [Detail::Safe, Detail::Detailed] {
        let out = text::render(&report, detail, &who);
        for needle in ["hunter2", "s3cret", "mallory", "/home", "\u{1b}"] {
            assert!(!out.contains(needle), "{detail:?}: {needle:?} in\n{out}");
        }
        for line in out.lines() {
            assert!(
                !line.starts_with("[Route checks] PASSED") && !line.starts_with("[Result]"),
                "{detail:?}: forged line {line:?}"
            );
        }
        assert!(!out.contains("\nFORGED"), "{detail:?}:\n{out}");
    }
}

#[test]
fn a_report_is_english_and_names_the_next_step() {
    let c = classify::tcp(TcpOutcome::Refused, Target::Target, "h", 22);
    assert!(text::message(c.finding.code).contains("refused"));
    assert!(text::action_text(c.action.unwrap()).contains("port"));
}

#[tokio::test]
async fn the_report_round_trips_through_json() {
    let env = Fake::healthy();
    let report = simple(&ssh(), &env).await;
    let json = serde_json::to_string(&report).unwrap();
    let back: super::DiagnosticsReport = serde_json::from_str(&json).unwrap();
    assert_eq!(back, report);
}

#[tokio::test]
async fn redacted_json_carries_no_host_user_path_or_secret() {
    let (c, groups) = canary_connection();
    let mut env = Fake::healthy();
    env.tcp = TcpOutcome::TimedOut;
    let report = run_one(
        &c,
        &[],
        &groups,
        &env,
        &DiagnosticsOptions::default(),
        &CancellationToken::new(),
    )
    .await;
    let who = Identity {
        user: Some(Canaries::USER.into()),
        home: Some(Canaries::HOME.into()),
        host: None,
    };
    let safe =
        serde_json::to_string(&super::sanitize::redacted(&report, Detail::Safe, &who)).unwrap();
    for needle in Canaries::all()
        .into_iter()
        .chain([Canaries::HOST, "canary prod", "/.ssh/"])
    {
        assert!(!safe.contains(needle), "{needle:?} leaked into {safe}");
    }
    let detailed =
        serde_json::to_string(&super::sanitize::redacted(&report, Detail::Detailed, &who)).unwrap();
    assert!(detailed.contains(Canaries::HOST));
    for needle in [Canaries::USER, Canaries::PASSWORD, Canaries::HOME, "/.ssh/"] {
        assert!(
            !detailed.contains(needle),
            "{needle:?} leaked into {detailed}"
        );
    }
}
