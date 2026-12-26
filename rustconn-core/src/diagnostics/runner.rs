//! The orchestrator: runs the five steps in order and builds the report.
//!
//! A failed check does not stop the run. Components and credentials do not
//! depend on the network, so the person sees everything that is wrong at once,
//! not the first thing. What a failure does block is only what needs its result:
//! no host means no DNS and no dial, no answer from the name means no dial to it.
//!
//! Every wait on the system is raced against the cancel token and the run's
//! deadline. Once either wins, the remaining checks are recorded as skipped with
//! that reason, and what already finished is kept.

use std::collections::HashSet;
use std::net::IpAddr;
use std::time::{Duration, Instant};

use super::classify::{self, Verdict};
use super::env::{BannerKind, DiagnosticsEnv};
use super::model::{
    Check, CheckId, CheckStatus, ComponentId, DiagnosticsEvent, DiagnosticsReport, EditField,
    Field, FindingCode, RecommendedAction, SettingSource, SkipReason, StepId, StepResult, Target,
    aggregate,
};
use crate::config::NetworkSettings;
use crate::connection::gateway_failover::gateway_probes_by;
use crate::connection::jump_chain::{resolve_jump_chain, routes_through_jump_host};
use crate::connection::ssh_inheritance::resolve_ssh_key_path;
use crate::models::{
    Connection, PasswordSource, ProtocolConfig, ProtocolType, SshAuthMethod, SshKeySource,
    WebBrowserMode, ZeroTrustProviderConfig,
};
use crate::secret::CancellationToken;
use crate::ssh_tunnel::has_unmanaged_proxy_route;
use crate::testing::{ProbePlan, TestContext, plan_probe, web_endpoint};

/// One check may take this long unless the caller says otherwise.
pub const DEFAULT_CHECK_TIMEOUT: Duration = Duration::from_secs(10);
/// A whole run may take this long: three jump hosts at the check limit and the rest.
pub const DEFAULT_RUN_TIMEOUT: Duration = Duration::from_secs(60);

/// What the caller can tune.
#[derive(Debug, Clone)]
pub struct DiagnosticsOptions {
    /// Limit of one network check.
    pub check_timeout: Duration,
    /// Limit of the whole run.
    pub run_timeout: Duration,
    /// Names of the variables that are defined, so a credential variable that
    /// is not can be told from one that is. Names only, never values.
    pub defined_variables: HashSet<String>,
    /// The application version, for the report.
    pub app_version: String,
}

impl Default for DiagnosticsOptions {
    fn default() -> Self {
        Self {
            check_timeout: DEFAULT_CHECK_TIMEOUT,
            run_timeout: DEFAULT_RUN_TIMEOUT,
            defined_variables: HashSet::new(),
            app_version: env!("CARGO_PKG_VERSION").to_string(),
        }
    }
}

/// What to diagnose.
#[derive(Debug, Clone, Copy)]
pub struct DiagnosticsRequest<'a> {
    /// The connection, as saved.
    pub connection: &'a Connection,
    /// The connections, groups and network settings its route resolves from.
    pub ctx: TestContext<'a>,
    /// The limits.
    pub options: &'a DiagnosticsOptions,
}

/// How often the cancel token is looked at while a check waits.
const CANCEL_POLL: Duration = Duration::from_millis(50);

/// The sink of progress events.
pub type EventSink<'a> = &'a (dyn Fn(DiagnosticsEvent) + Send + Sync);

/// Runs every step and returns the report.
///
/// Reads the system only through `env`. Changes nothing and sends no password.
pub async fn run(
    request: DiagnosticsRequest<'_>,
    env: &dyn DiagnosticsEnv,
    cancel: &CancellationToken,
    events: EventSink<'_>,
) -> DiagnosticsReport {
    let started = Instant::now();
    let mut runner = Runner::new(request, env, cancel, events, started);
    runner.configuration();
    runner.components().await;
    runner.credentials().await;
    runner.local_checks().await;
    runner.route_checks().await;
    runner.finish(started)
}

struct Runner<'a> {
    req: DiagnosticsRequest<'a>,
    env: &'a dyn DiagnosticsEnv,
    cancel: CancellationToken,
    events: EventSink<'a>,
    deadline: Instant,
    stop: Option<SkipReason>,
    checks: Vec<Check>,
    /// The host and port the connection dials, when it has any.
    endpoint: Option<(String, u16)>,
    /// What stops the network steps before they start.
    network_blocked: Option<SkipReason>,
    /// Jump hosts, nearest the target first, as `[user@]host[:port]`.
    hops: Vec<String>,
    /// Targets whose name did not resolve.
    dns_failed: HashSet<Target>,
}

impl<'a> Runner<'a> {
    fn new(
        req: DiagnosticsRequest<'a>,
        env: &'a dyn DiagnosticsEnv,
        cancel: &CancellationToken,
        events: EventSink<'a>,
        started: Instant,
    ) -> Self {
        let c = req.connection;
        let hops = if routes_through_jump_host(c) && !has_proxy_route(c) {
            resolve_jump_chain(c, req.ctx.connections, req.ctx.groups, req.ctx.network).hops
        } else {
            Vec::new()
        };
        Self {
            deadline: started + req.options.run_timeout,
            req,
            env,
            cancel: cancel.clone(),
            events,
            stop: None,
            checks: Vec::new(),
            endpoint: None,
            network_blocked: None,
            hops,
            dns_failed: HashSet::new(),
        }
    }

    fn emit(&self, event: DiagnosticsEvent) {
        (self.events)(event);
    }

    /// Waits for `fut` unless the run is cancelled or out of time first.
    async fn guarded<T>(&mut self, fut: impl Future<Output = T>) -> Result<T, SkipReason> {
        if let Some(reason) = self.stop {
            return Err(reason);
        }
        if self.cancel.is_cancelled() {
            self.stop = Some(SkipReason::Cancelled);
            return Err(SkipReason::Cancelled);
        }
        let cancel = self.cancel.clone();
        let cancelled = async move {
            loop {
                tokio::time::sleep(CANCEL_POLL).await;
                if cancel.is_cancelled() {
                    break;
                }
            }
        };
        let remaining = self.deadline.saturating_duration_since(Instant::now());
        tokio::select! {
            out = fut => Ok(out),
            () = cancelled => {
                self.stop = Some(SkipReason::Cancelled);
                Err(SkipReason::Cancelled)
            }
            () = tokio::time::sleep(remaining) => {
                self.stop = Some(SkipReason::TimedOut);
                Err(SkipReason::TimedOut)
            }
        }
    }

    fn push(&mut self, check: Check) -> CheckStatus {
        let status = check.status;
        self.emit(DiagnosticsEvent::CheckFinished(check.clone()));
        self.checks.push(check);
        status
    }

    /// Records a check whose answer needs no waiting.
    fn note(&mut self, step: StepId, id: CheckId, verdict: Verdict) -> CheckStatus {
        if let Some(reason) = self.stop {
            return self.skip(step, id, reason);
        }
        self.emit(DiagnosticsEvent::CheckStarted(step, id));
        self.push(from_verdict(step, id, verdict, None))
    }

    /// Records a check that waits on the system.
    async fn check(
        &mut self,
        step: StepId,
        id: CheckId,
        fut: impl Future<Output = Verdict>,
    ) -> CheckStatus {
        if let Some(reason) = self.stop {
            return self.skip(step, id, reason);
        }
        self.emit(DiagnosticsEvent::CheckStarted(step, id));
        let began = Instant::now();
        match self.guarded(fut).await {
            Ok(verdict) => self.push(from_verdict(step, id, verdict, Some(began.elapsed()))),
            Err(reason) => self.skip(step, id, reason),
        }
    }

    /// Records a check that was not run.
    fn skip(&mut self, step: StepId, id: CheckId, reason: SkipReason) -> CheckStatus {
        self.push(Check::skipped(step, id, reason))
    }

    /// Records a check that was not run, with the finding that says why.
    fn skip_with(&mut self, step: StepId, id: CheckId, code: FindingCode, why: SkipReason) {
        let reason = self.stop.unwrap_or(why);
        let verdict = Verdict::skipped(code, reason);
        self.push(from_verdict(step, id, verdict, None));
    }

    fn secs(&self) -> u64 {
        self.req.options.check_timeout.as_secs().max(1)
    }

    // ---------------------------------------------------------------- 1 ---

    fn configuration(&mut self) {
        let step = StepId::Configuration;
        self.emit(DiagnosticsEvent::StepStarted(step));
        let c = self.req.connection;
        let verdict = match endpoint_of(c) {
            Endpoint::None => None,
            Endpoint::Invalid => {
                self.network_blocked = Some(SkipReason::Blocked);
                Some(
                    Verdict::failed(FindingCode::EndpointInvalid)
                        .then(RecommendedAction::EditConnection(EditField::Host)),
                )
            }
            Endpoint::Variable => {
                self.network_blocked = Some(SkipReason::NotSupportedYet);
                Some(Verdict::warning(FindingCode::HostUsesVariable))
            }
            Endpoint::Ok(host, port) => {
                let v = Verdict::passed(FindingCode::EndpointOk).with(Field::Port(port));
                self.endpoint = Some((host, port));
                Some(v)
            }
        };
        if let Some(v) = verdict {
            self.note(step, CheckId::Endpoint, v);
        } else {
            self.skip_with(
                step,
                CheckId::Endpoint,
                FindingCode::NotRun,
                SkipReason::NotApplicable,
            );
        }

        if has_proxy_route(c) {
            self.note(
                step,
                CheckId::RouteSettings,
                Verdict::passed(FindingCode::RouteProxyCommand),
            );
        } else if indirect_route(c) {
            self.note(
                step,
                CheckId::RouteSettings,
                Verdict::passed(FindingCode::RouteIndirect),
            );
        }
        if routes_through_jump_host(c) && !has_proxy_route(c) {
            let verdict = if self.hops.is_empty() {
                Verdict::passed(FindingCode::RouteDirect)
            } else {
                let own = own_jump_host(c);
                let gateways = gateway_probes_by(
                    c,
                    |id| self.req.ctx.connections.iter().find(|x| x.id == id),
                    self.req.ctx.groups,
                    self.req.ctx.network,
                )
                .len();
                let mut v = Verdict::passed(FindingCode::RouteViaJump)
                    .with(Field::Count(
                        u32::try_from(self.hops.len()).unwrap_or(u32::MAX),
                    ))
                    .with(Field::Source(if own {
                        SettingSource::Connection
                    } else {
                        SettingSource::Inherited
                    }));
                if gateways >= 2 {
                    v = v.with(Field::Count(u32::try_from(gateways).unwrap_or(u32::MAX)));
                }
                v
            };
            self.note(step, CheckId::JumpRoute, verdict);
        }
        if let ProtocolConfig::Web(w) = &c.protocol_config
            && w.accept_invalid_certs
        {
            self.note(
                step,
                CheckId::RouteSettings,
                Verdict::warning(FindingCode::CertificateCheckOff),
            );
        }
    }

    // ---------------------------------------------------------------- 2 ---

    async fn components(&mut self) {
        let step = StepId::Components;
        self.emit(DiagnosticsEvent::StepStarted(step));
        let mut wanted: Vec<ComponentId> = Vec::new();
        match &self.req.connection.protocol_config {
            ProtocolConfig::Ssh(_) | ProtocolConfig::Sftp(_) => wanted.push(ComponentId::Ssh),
            ProtocolConfig::Rdp(c) => wanted.push(match c.client_mode {
                crate::models::RdpClientMode::Embedded => ComponentId::EmbeddedRdp,
                crate::models::RdpClientMode::External => ComponentId::FreeRdp,
            }),
            ProtocolConfig::Vnc(c) => {
                if matches!(c.client_mode, crate::models::VncClientMode::External) {
                    wanted.push(ComponentId::VncViewer);
                }
            }
            ProtocolConfig::Web(w) => wanted.push(match w.browser_mode {
                WebBrowserMode::Embedded => ComponentId::EmbeddedWeb,
                _ => ComponentId::Browser,
            }),
            ProtocolConfig::Kubernetes(_) => wanted.push(ComponentId::Kubectl),
            ProtocolConfig::ZeroTrust(z) => {
                if matches!(z.provider_config, ZeroTrustProviderConfig::AwsSsm(_)) {
                    wanted.push(ComponentId::AwsCli);
                }
            }
            _ => {}
        }
        if !self.hops.is_empty() {
            wanted.push(ComponentId::Ssh);
        }
        let mut seen = HashSet::new();
        wanted.retain(|c| seen.insert(*c));
        let channel = self.env.package_channel();
        let env = self.env;
        for id in wanted {
            let state = match self.guarded(env.component(id)).await {
                Ok(state) => state,
                Err(reason) => {
                    self.skip(step, CheckId::Component(id), reason);
                    continue;
                }
            };
            let verdict = classify::component(id, &state, channel);
            self.note(step, CheckId::Component(id), verdict);
        }
    }

    // ---------------------------------------------------------------- 3 ---

    async fn credentials(&mut self) {
        let step = StepId::Credentials;
        self.emit(DiagnosticsEvent::StepStarted(step));
        let c = self.req.connection;
        let ssh_auth = ssh_auth(c);
        if has_credential_source(c.protocol) {
            let source = self.effective_source();
            let (verdict, vault) = self.source_verdict(&source, ssh_auth);
            if let Some(v) = verdict {
                self.note(step, CheckId::CredentialSource, v);
            }
            if vault {
                let env = self.env;
                self.check(step, CheckId::Vault, async move {
                    classify::vault(env.vault_state(c).await)
                })
                .await;
            }
        }
        let Some((auth, key_source)) = ssh_auth else {
            return;
        };
        let wants_file = matches!(auth, SshAuthMethod::PublicKey | SshAuthMethod::SecurityKey)
            || matches!(key_source, SshKeySource::File { .. });
        if wants_file && let Some(path) = resolve_ssh_key_path(c, self.req.ctx.groups) {
            let expanded = path.to_str().map_or_else(
                || path.clone(),
                |p| shellexpand::tilde(p).into_owned().into(),
            );
            let env = self.env;
            self.check(step, CheckId::KeyFile, async move {
                classify::key_file(env.key_file(&expanded).await, &path)
            })
            .await;
        }
        let wants_agent = matches!(auth, SshAuthMethod::Agent)
            || matches!(key_source, SshKeySource::Agent { .. });
        if wants_agent {
            let limit = self.req.options.check_timeout;
            let env = self.env;
            self.check(step, CheckId::SshAgent, async move {
                classify::agent(env.agent_state(limit).await, true)
            })
            .await;
        }
    }

    /// The credential source, walking up the groups for `Inherit`.
    fn effective_source(&self) -> PasswordSource {
        let c = self.req.connection;
        if c.password_source != PasswordSource::Inherit {
            return c.password_source.clone();
        }
        let groups = self.req.ctx.groups;
        let mut at = c.group_id;
        let mut hops = 0;
        while let Some(id) = at {
            let Some(group) = groups.iter().find(|g| g.id == id) else {
                break;
            };
            match &group.password_source {
                Some(PasswordSource::Inherit) | None => at = group.parent_id,
                Some(other) => return other.clone(),
            }
            hops += 1;
            if hops > 64 {
                break;
            }
        }
        PasswordSource::None
    }

    /// The verdict on a credential source, and whether the vault is to be asked.
    fn source_verdict(
        &self,
        source: &PasswordSource,
        ssh_auth: Option<(&SshAuthMethod, &SshKeySource)>,
    ) -> (Option<Verdict>, bool) {
        let kind = |k: &str| Field::CredentialKind(k.to_string());
        match source {
            PasswordSource::Prompt => (
                Some(Verdict::passed(FindingCode::CredentialsPrompt).with(kind("prompt"))),
                false,
            ),
            PasswordSource::Vault => (None, true),
            PasswordSource::Variable(name) => {
                let defined = self.req.options.defined_variables.contains(name);
                let v = if defined {
                    Verdict::passed(FindingCode::VariableDefined)
                } else {
                    Verdict::failed(FindingCode::VariableMissing).then(
                        RecommendedAction::EditConnection(EditField::CredentialSource),
                    )
                };
                (Some(v.with(kind("variable"))), false)
            }
            PasswordSource::Script(_) => (
                Some(Verdict::passed(FindingCode::ScriptNotRun).with(kind("script"))),
                false,
            ),
            PasswordSource::None | PasswordSource::Inherit => {
                // A key or the agent logs in without a stored password.
                let by_key = ssh_auth.is_some_and(|(auth, _)| {
                    !matches!(
                        auth,
                        SshAuthMethod::Password | SshAuthMethod::KeyboardInteractive
                    )
                });
                let needs = matches!(
                    self.req.connection.protocol,
                    ProtocolType::Rdp | ProtocolType::WinRm | ProtocolType::Ssh
                ) && !by_key;
                if needs {
                    (
                        Some(
                            Verdict::warning(FindingCode::CredentialsNone)
                                .with(kind("none"))
                                .then(RecommendedAction::EditConnection(
                                    EditField::CredentialSource,
                                )),
                        ),
                        false,
                    )
                } else {
                    (None, false)
                }
            }
        }
    }

    // ---------------------------------------------------------------- 4 ---

    async fn local_checks(&mut self) {
        let step = StepId::LocalChecks;
        self.emit(DiagnosticsEvent::StepStarted(step));
        let Some((host, port)) = self.endpoint.clone() else {
            return;
        };
        if let Some(reason) = self.network_blocked {
            self.skip_with(
                step,
                CheckId::Dns(Target::Target),
                FindingCode::NotRun,
                reason,
            );
            return;
        }
        if matches!(
            plan_probe(self.req.connection, &self.req.ctx, self.secs()),
            ProbePlan::Skip(_) | ProbePlan::Invalid(_)
        ) {
            return;
        }
        let limit = self.req.options.check_timeout;
        if let Some(outer) = self.hops.last().cloned() {
            let (jump_host, _) = hop_endpoint(&outer);
            self.dns(step, Target::Jump(0), &jump_host, limit).await;
            self.skip_with(
                step,
                CheckId::Dns(Target::Target),
                FindingCode::DnsByJumpHost,
                SkipReason::NotApplicable,
            );
        } else {
            self.dns(step, Target::Target, &host, limit).await;
        }
        if matches!(
            self.req.connection.protocol,
            ProtocolType::Ssh | ProtocolType::Sftp
        ) {
            let env = self.env;
            let host2 = host.clone();
            self.check(step, CheckId::KnownHost, async move {
                classify::known_host(env.known_host(&host2, port, limit).await)
            })
            .await;
        }
    }

    async fn dns(&mut self, step: StepId, target: Target, host: &str, limit: Duration) {
        let id = CheckId::Dns(target);
        if host.parse::<IpAddr>().is_ok() || host.trim_matches(['[', ']']).parse::<IpAddr>().is_ok()
        {
            self.note(
                step,
                id,
                Verdict::passed(FindingCode::DnsIpLiteral)
                    .with(Field::Host(target, host.to_string())),
            );
            return;
        }
        let env = self.env;
        let name = host.to_string();
        let status = self
            .check(step, id, async move {
                let outcome = env.resolve(&name, limit).await;
                classify::dns(&outcome, target, &name)
            })
            .await;
        if status == CheckStatus::Failed {
            self.dns_failed.insert(target);
        }
    }

    // ---------------------------------------------------------------- 5 ---

    async fn route_checks(&mut self) {
        let step = StepId::RouteChecks;
        self.emit(DiagnosticsEvent::StepStarted(step));
        let c = self.req.connection;
        let plan = plan_probe(c, &self.req.ctx, self.secs());
        let limit = self.req.options.check_timeout;
        match plan {
            ProbePlan::Skip(_) => {
                let reason = if c.protocol == ProtocolType::Serial {
                    SkipReason::NotApplicable
                } else {
                    SkipReason::NotSupportedYet
                };
                self.skip_with(step, CheckId::Probe, FindingCode::RouteNotChecked, reason);
            }
            ProbePlan::Invalid(why) => {
                let v = Verdict::failed(FindingCode::ProbeInvalid)
                    .with(Field::Raw(why))
                    .then(RecommendedAction::EditConnection(EditField::Host));
                self.note(step, CheckId::Probe, v);
            }
            _ if self.network_blocked.is_some() => {
                let reason = self.network_blocked.unwrap_or(SkipReason::Blocked);
                self.skip_with(step, CheckId::Probe, FindingCode::NotRun, reason);
            }
            ProbePlan::Tcp { host, port, .. } => {
                self.direct_route(step, &host, port, limit).await;
            }
            ProbePlan::ThroughJump(_) => {
                self.gateways(step, limit).await;
                self.through_jump(step, limit).await;
            }
            ProbePlan::Kubectl { .. } | ProbePlan::AwsSsm { .. } => {
                self.probe(step, limit).await;
            }
        }
    }

    async fn direct_route(&mut self, step: StepId, host: &str, port: u16, limit: Duration) {
        let target = Target::Target;
        if self.dns_failed.contains(&target) {
            self.skip_with(
                step,
                CheckId::Tcp(target),
                FindingCode::NotRun,
                SkipReason::Blocked,
            );
            return;
        }
        let env = self.env;
        let name = host.to_string();
        let status = self
            .check(step, CheckId::Tcp(target), async move {
                classify::tcp(
                    env.tcp_connect(&name, port, limit).await,
                    target,
                    &name,
                    port,
                )
            })
            .await;
        if status == CheckStatus::Failed || status == CheckStatus::Skipped {
            return;
        }
        let c = self.req.connection;
        let kind = match c.protocol {
            ProtocolType::Ssh | ProtocolType::Sftp => Some(BannerKind::Ssh),
            ProtocolType::Vnc => Some(BannerKind::Rfb),
            _ => None,
        };
        if let Some(kind) = kind {
            let name = host.to_string();
            self.check(step, CheckId::Banner(target), async move {
                classify::banner(&env.read_banner(&name, port, kind, limit).await, kind)
            })
            .await;
        } else if is_https(c) {
            let name = host.to_string();
            self.check(step, CheckId::Tls, async move {
                classify::tls(env.tls_handshake(&name, port, limit).await)
            })
            .await;
        }
    }

    /// Candidate gateways of a failover list, each dialled from here.
    async fn gateways(&mut self, step: StepId, limit: Duration) {
        let c = self.req.connection;
        let ctx = self.req.ctx;
        let candidates = gateway_probes_by(
            c,
            |id| ctx.connections.iter().find(|x| x.id == id),
            ctx.groups,
            ctx.network,
        );
        if candidates.len() < 2 {
            return;
        }
        let env = self.env;
        for (i, gateway) in candidates.iter().enumerate() {
            let target = Target::Gateway(u8::try_from(i).unwrap_or(u8::MAX));
            let Some((host, port)) = gateway.entry_point.clone() else {
                continue;
            };
            self.check(step, CheckId::Tcp(target), async move {
                let outcome = env.tcp_connect(&host, port, limit).await;
                let mut v = classify::tcp(outcome, target, &host, port);
                if v.status == CheckStatus::Passed {
                    v.finding.code = FindingCode::GatewayOk;
                } else if v.status == CheckStatus::Failed {
                    v.finding.code = FindingCode::GatewayDown;
                }
                v
            })
            .await;
        }
    }

    async fn through_jump(&mut self, step: StepId, limit: Duration) {
        let env = self.env;
        if let Some(outer) = self.hops.last().cloned() {
            let target = Target::Jump(0);
            let (host, port) = hop_endpoint(&outer);
            if self.dns_failed.contains(&target) {
                self.skip_with(
                    step,
                    CheckId::Tcp(target),
                    FindingCode::NotRun,
                    SkipReason::Blocked,
                );
                self.skip_with(
                    step,
                    CheckId::Probe,
                    FindingCode::NotRun,
                    SkipReason::Blocked,
                );
                return;
            }
            let status = self
                .check(step, CheckId::Tcp(target), async move {
                    classify::tcp(
                        env.tcp_connect(&host, port, limit).await,
                        target,
                        &host,
                        port,
                    )
                })
                .await;
            if status == CheckStatus::Failed {
                self.skip_with(
                    step,
                    CheckId::Probe,
                    FindingCode::NotRun,
                    SkipReason::Blocked,
                );
                return;
            }
        }
        self.probe(step, limit).await;
    }

    async fn probe(&mut self, step: StepId, limit: Duration) {
        let env = self.env;
        let c = self.req.connection;
        let ctx = self.req.ctx;
        self.check(step, CheckId::Probe, async move {
            classify::route_probe(&env.route_probe(c, &ctx, limit).await)
        })
        .await;
    }

    // ---------------------------------------------------------------- end ---

    fn finish(self, started: Instant) -> DiagnosticsReport {
        let steps: Vec<StepResult> = StepId::ALL
            .iter()
            .map(|step| {
                let checks: Vec<Check> = self
                    .checks
                    .iter()
                    .filter(|c| c.step == *step)
                    .cloned()
                    .collect();
                StepResult {
                    step: *step,
                    status: aggregate(checks.iter().map(|c| c.status)),
                    checks,
                }
            })
            .collect();
        let verdict = aggregate(self.checks.iter().map(|c| c.status));
        let primary = [CheckStatus::Failed, CheckStatus::Warning]
            .iter()
            .find_map(|wanted| {
                steps
                    .iter()
                    .flat_map(|s| s.checks.iter())
                    .find(|c| c.status == *wanted)
                    .map(|c| (c.step, c.id))
            });
        let c = self.req.connection;
        self.emit(DiagnosticsEvent::Finished);
        DiagnosticsReport {
            schema: DiagnosticsReport::SCHEMA,
            app_version: self.req.options.app_version.clone(),
            protocol: c.protocol.to_string(),
            connection_name: c.name.clone(),
            steps,
            verdict,
            primary,
            cancelled: self.stop == Some(SkipReason::Cancelled),
            duration_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        }
    }
}

fn from_verdict(step: StepId, id: CheckId, verdict: Verdict, took: Option<Duration>) -> Check {
    let mut check = Check {
        id,
        step,
        status: verdict.status,
        skip: verdict.skip,
        finding: verdict.finding,
        action: verdict.action,
        elapsed_ms: None,
    };
    if let Some(took) = took {
        check = check.timed(took);
    }
    check
}

enum Endpoint {
    /// The protocol has no network address.
    None,
    Invalid,
    Variable,
    Ok(String, u16),
}

fn endpoint_of(c: &Connection) -> Endpoint {
    match c.protocol {
        ProtocolType::Serial | ProtocolType::Kubernetes | ProtocolType::ZeroTrust => {
            return Endpoint::None;
        }
        _ => {}
    }
    // Before `web_endpoint`, which cannot parse `https://x:${PORT}/` and would
    // call a variable in the URL an invalid endpoint.
    if c.host.contains("${") {
        return Endpoint::Variable;
    }
    let (host, port) = if c.protocol == ProtocolType::Web {
        match web_endpoint(&c.host, c.port) {
            Ok(ok) => ok,
            Err(_) => return Endpoint::Invalid,
        }
    } else {
        (c.host.trim().to_string(), c.port)
    };
    if host.is_empty() || port == 0 {
        return Endpoint::Invalid;
    }
    Endpoint::Ok(host, port)
}

fn has_proxy_route(c: &Connection) -> bool {
    match &c.protocol_config {
        ProtocolConfig::Ssh(s) | ProtocolConfig::Sftp(s) => has_unmanaged_proxy_route(s),
        _ => false,
    }
}

/// An RD Gateway, a SOCKS proxy or a tunnel on the route.
fn indirect_route(c: &Connection) -> bool {
    match &c.protocol_config {
        ProtocolConfig::Rdp(r) => r.gateway.is_some(),
        ProtocolConfig::Web(w) => {
            w.tunnel_via.is_some()
                || w.socks_proxy
                    .as_deref()
                    .is_some_and(|p| !p.trim().is_empty())
        }
        _ => false,
    }
}

/// Whether the jump host is set on the connection itself.
fn own_jump_host(c: &Connection) -> bool {
    match &c.protocol_config {
        ProtocolConfig::Ssh(s) | ProtocolConfig::Sftp(s) => {
            s.jump_host_id.is_some() || s.proxy_jump.as_deref().is_some_and(|p| !p.is_empty())
        }
        ProtocolConfig::Rdp(r) => r.jump_host_id.is_some(),
        ProtocolConfig::Vnc(v) => v.jump_host_id.is_some(),
        _ => false,
    }
}

fn ssh_auth(c: &Connection) -> Option<(&SshAuthMethod, &SshKeySource)> {
    match &c.protocol_config {
        ProtocolConfig::Ssh(s) | ProtocolConfig::Sftp(s) => Some((&s.auth_method, &s.key_source)),
        _ => None,
    }
}

const fn has_credential_source(p: ProtocolType) -> bool {
    !matches!(
        p,
        ProtocolType::Serial
            | ProtocolType::Kubernetes
            | ProtocolType::ZeroTrust
            | ProtocolType::Web
    )
}

fn is_https(c: &Connection) -> bool {
    c.protocol == ProtocolType::Web && c.host.trim().to_ascii_lowercase().starts_with("https://")
}

/// Splits `[user@]host[:port]` into host and port (22 when absent).
fn hop_endpoint(spec: &str) -> (String, u16) {
    let (_, host, port) = crate::ssh_tunnel::split_hop(spec);
    (
        host.to_string(),
        port.and_then(|p| p.parse().ok()).unwrap_or(22),
    )
}

/// Network settings with nothing set, for callers that have none.
#[must_use]
pub fn no_network() -> NetworkSettings {
    NetworkSettings::default()
}

#[cfg(test)]
mod hop_endpoint_tests {
    use super::hop_endpoint;

    #[test]
    fn splits_user_host_and_port_of_every_form() {
        assert_eq!(hop_endpoint("me@host:2222"), ("host".into(), 2222));
        assert_eq!(hop_endpoint("host"), ("host".into(), 22));
        assert_eq!(
            hop_endpoint("me@[2001:db8::5]:2200"),
            ("2001:db8::5".into(), 2200)
        );
        assert_eq!(hop_endpoint("me@2001:db8::5"), ("2001:db8::5".into(), 22));
    }
}
