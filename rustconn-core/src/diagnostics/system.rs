//! The real [`DiagnosticsEnv`]: DNS, TCP, banners, TLS, programs and files.
//!
//! Everything here is a read. A banner is read and not answered, a TLS
//! handshake is not followed by a request, `ssh-keygen -F` only looks, and a
//! key file is stat-ed and opened for reading but never read. The one probe
//! that starts a program with a network effect is [`SystemEnv::route_probe`],
//! which is the connection test's own `ssh -W` run with `BatchMode=yes` and no
//! password.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::time::timeout;

use super::env::{
    AgentState, BannerKind, BannerOutcome, ComponentState, DiagnosticsEnv, DnsOutcome,
    KeyFileState, KnownHostState, TcpOutcome, TlsOutcome, VaultState,
};
use super::model::{ComponentId, PackageChannel};
use crate::connection::connect_tcp;
use crate::models::Connection;
use crate::protocol::{
    FreeRdpProbe, FreeRdpSelection, parse_freerdp_version, select_freerdp_client,
};
use crate::testing::{ConnectionTester, TestContext, TestResult};

/// Answers a connection's vault state; the application knows whether its
/// secret backend is unlocked, the command line does not.
pub type VaultProbe = Arc<dyn Fn(&Connection) -> VaultState + Send + Sync>;

/// Overrides how a component is found; the GUI has a cached FreeRDP probe and
/// knows whether the embedded client was built in.
pub type ComponentProbe = Arc<dyn Fn(ComponentId) -> Option<ComponentState> + Send + Sync>;

/// The system this process runs on.
#[derive(Clone, Default)]
pub struct SystemEnv {
    vault: Option<VaultProbe>,
    components: Option<ComponentProbe>,
}

impl std::fmt::Debug for SystemEnv {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SystemEnv")
            .field("vault", &self.vault.is_some())
            .field("components", &self.components.is_some())
            .finish()
    }
}

impl SystemEnv {
    /// An environment that cannot tell a vault's state and finds components
    /// itself, as the command line does.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Lets the application answer for the secret backend.
    #[must_use]
    pub fn with_vault_probe(mut self, probe: VaultProbe) -> Self {
        self.vault = Some(probe);
        self
    }

    /// Lets the application answer for the components it knows better.
    #[must_use]
    pub fn with_component_probe(mut self, probe: ComponentProbe) -> Self {
        self.components = Some(probe);
        self
    }
}

/// The names a component may be installed under, preferred first.
fn binaries(id: ComponentId) -> &'static [&'static str] {
    match id {
        ComponentId::Ssh => &["ssh"],
        ComponentId::VncViewer => &["vncviewer", "xtigervncviewer", "tigervnc", "remote-viewer"],
        ComponentId::Browser => &["xdg-open", "firefox", "chromium", "google-chrome"],
        ComponentId::Kubectl => &["kubectl"],
        ComponentId::AwsCli => &["aws"],
        ComponentId::FreeRdp => &["xfreerdp3", "sdl-freerdp3", "wlfreerdp3", "xfreerdp"],
        ComponentId::EmbeddedRdp | ComponentId::EmbeddedWeb => &[],
    }
}

fn installed(binary: &str) -> bool {
    crate::which::find_in_path(binary).is_some() || crate::which::find_on_host(binary).is_some()
}

/// How long `--version` may take before the program is treated as silent.
const VERSION_LIMIT: Duration = Duration::from_secs(3);

/// The first line a program prints for `--version` style arguments, trimmed.
///
/// Runs on the runtime with a time limit and `kill_on_drop`, so a hung binary
/// can neither outlive a Cancel nor block the run.
async fn version_line(binary: &str, args: &[&str]) -> Option<String> {
    let path = crate::which::find_in_path(binary)?;
    let mut command = tokio::process::Command::new(path);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let out = timeout(VERSION_LIMIT, command.output()).await.ok()?.ok()?;
    // `ssh -V` prints to standard error.
    let text = if out.stdout.is_empty() {
        out.stderr
    } else {
        out.stdout
    };
    String::from_utf8_lossy(&text)
        .lines()
        .next()
        .map(|l| super::sanitize::clean(l, 60))
        .filter(|l| !l.is_empty())
}

async fn freerdp_state() -> ComponentState {
    let candidates = binaries(ComponentId::FreeRdp);
    // The selection takes a synchronous probe, so the versions are read first.
    let mut versions: Vec<(&str, Option<String>)> = Vec::new();
    for binary in candidates.iter().copied().filter(|b| installed(b)) {
        versions.push((binary, version_line(binary, &["--version"]).await));
    }
    let line_of = |binary: &str| {
        versions
            .iter()
            .find(|(b, _)| *b == binary)
            .and_then(|(_, line)| line.clone())
    };
    let selection = select_freerdp_client(candidates.iter().copied(), |binary| {
        if !installed(binary) {
            return FreeRdpProbe::Missing;
        }
        FreeRdpProbe::Installed(line_of(binary).and_then(|line| parse_freerdp_version(&line)))
    });
    match selection {
        FreeRdpSelection::Supported(binary) => ComponentState::Installed(line_of(&binary)),
        FreeRdpSelection::Unsupported(found) => ComponentState::Unsupported(
            found
                .version
                .map_or_else(|| "unknown version".to_string(), |v| format!("{v:?}")),
        ),
        FreeRdpSelection::NotInstalled => ComponentState::Missing,
    }
}

fn io_outcome(error: &std::io::Error) -> TcpOutcome {
    use std::io::ErrorKind as K;
    match error.kind() {
        K::ConnectionRefused => return TcpOutcome::Refused,
        K::TimedOut | K::WouldBlock => return TcpOutcome::TimedOut,
        K::NetworkUnreachable | K::HostUnreachable | K::NetworkDown => {
            return TcpOutcome::Unreachable;
        }
        _ => {}
    }
    // ENETUNREACH 101, EHOSTUNREACH 113 on Linux; other platforms say it in words.
    if matches!(error.raw_os_error(), Some(101 | 113)) {
        return TcpOutcome::Unreachable;
    }
    let text = error.to_string().to_ascii_lowercase();
    if text.contains("lookup address")
        || text.contains("name or service")
        || text.contains("no such host")
        || text.contains("resolve")
    {
        TcpOutcome::DnsFailed
    } else {
        TcpOutcome::Other
    }
}

/// The first word of `text`, limited to what a version token holds. Whatever
/// follows the first space is the free-form comment of the banner (often a
/// host name), which the Safe report must not carry.
fn version_token(raw: &str) -> String {
    raw.split_whitespace()
        .next()
        .unwrap_or_default()
        .chars()
        .take(40)
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        .collect()
}

fn known_hosts_file() -> Option<PathBuf> {
    // Not `get_flatpak_known_hosts_path`: that one creates the directory.
    crate::flatpak::get_flatpak_ssh_dir()
        .or_else(|| dirs::home_dir().map(|h| h.join(".ssh")))
        .map(|d| d.join("known_hosts"))
}

#[async_trait]
impl DiagnosticsEnv for SystemEnv {
    async fn resolve(&self, host: &str, limit: Duration) -> DnsOutcome {
        let host = host.trim_matches(['[', ']']).to_string();
        match timeout(limit, tokio::net::lookup_host((host.as_str(), 0))).await {
            Ok(Ok(addrs)) => {
                let list: Vec<_> = addrs.map(|a| a.ip()).collect();
                if list.is_empty() {
                    DnsOutcome::NotFound
                } else {
                    DnsOutcome::Resolved(list)
                }
            }
            Ok(Err(_)) => DnsOutcome::NotFound,
            Err(_) => DnsOutcome::TimedOut,
        }
    }

    async fn tcp_connect(&self, host: &str, port: u16, limit: Duration) -> TcpOutcome {
        let began = Instant::now();
        match timeout(limit, connect_tcp(host, port, false)).await {
            Ok(Ok(_stream)) => TcpOutcome::Connected(began.elapsed()),
            Ok(Err(e)) => io_outcome(&e),
            Err(_) => TcpOutcome::TimedOut,
        }
    }

    async fn read_banner(
        &self,
        host: &str,
        port: u16,
        kind: BannerKind,
        limit: Duration,
    ) -> BannerOutcome {
        let stream = match timeout(limit, connect_tcp(host, port, false)).await {
            Ok(Ok(s)) => s,
            Ok(Err(_)) => return BannerOutcome::Failed,
            Err(_) => return BannerOutcome::TimedOut,
        };
        // Read only. Answering would start a handshake the server logs.
        let (reader, _writer) = stream.into_split();
        let mut line = String::new();
        let mut reader = BufReader::new(reader).take(255);
        match timeout(limit, reader.read_line(&mut line)).await {
            Ok(Ok(0)) => BannerOutcome::Closed,
            Ok(Ok(_)) => {
                let prefix = match kind {
                    BannerKind::Ssh => "SSH-",
                    BannerKind::Rfb => "RFB ",
                };
                line.strip_prefix(prefix)
                    .map_or(BannerOutcome::Mismatch, |rest| {
                        BannerOutcome::Matched(version_token(rest.trim_end()))
                    })
            }
            Ok(Err(_)) => BannerOutcome::Failed,
            Err(_) => BannerOutcome::TimedOut,
        }
    }

    async fn tls_handshake(&self, host: &str, port: u16, limit: Duration) -> TlsOutcome {
        use tokio_rustls::rustls::pki_types::ServerName;
        let Ok(name) = ServerName::try_from(host.trim_matches(['[', ']']).to_string()) else {
            return TlsOutcome::Failed;
        };
        let stream = match timeout(limit, connect_tcp(host, port, false)).await {
            Ok(Ok(s)) => s,
            Ok(Err(_)) => return TlsOutcome::Failed,
            Err(_) => return TlsOutcome::TimedOut,
        };
        let connector = tokio_rustls::TlsConnector::from(Arc::new(tls::client_config()));
        match timeout(limit, connector.connect(name, stream)).await {
            Ok(Ok(_)) => TlsOutcome::Completed,
            Ok(Err(_)) => TlsOutcome::Failed,
            Err(_) => TlsOutcome::TimedOut,
        }
    }

    async fn route_probe(
        &self,
        connection: &Connection,
        ctx: &TestContext<'_>,
        limit: Duration,
    ) -> TestResult {
        // shortcut: the gateway failover inside runs on a blocking thread that a
        // cancel cannot stop; it ends by its own limits. Split `test_connection_in`
        // when a second caller needs the pieces.
        ConnectionTester::with_timeout(limit)
            .test_connection_in(connection, ctx)
            .await
    }

    async fn component(&self, id: ComponentId) -> ComponentState {
        if let Some(state) = self.components.as_ref().and_then(|probe| probe(id)) {
            return state;
        }
        match id {
            ComponentId::EmbeddedRdp => {
                if cfg!(feature = "rdp-embedded") {
                    ComponentState::Installed(None)
                } else {
                    ComponentState::Missing
                }
            }
            ComponentId::EmbeddedWeb => {
                if cfg!(feature = "web-embedded") {
                    ComponentState::Installed(None)
                } else {
                    ComponentState::Missing
                }
            }
            ComponentId::FreeRdp => freerdp_state().await,
            ComponentId::Ssh => {
                if installed("ssh") {
                    ComponentState::Installed(version_line("ssh", &["-V"]).await)
                } else {
                    ComponentState::Missing
                }
            }
            other => {
                if binaries(other).iter().any(|b| installed(b)) {
                    ComponentState::Installed(None)
                } else {
                    ComponentState::Missing
                }
            }
        }
    }

    fn package_channel(&self) -> PackageChannel {
        if crate::flatpak::is_flatpak() {
            PackageChannel::Flatpak
        } else if crate::snap::is_snap() {
            PackageChannel::Snap
        } else {
            PackageChannel::Native
        }
    }

    async fn vault_state(&self, connection: &Connection) -> VaultState {
        self.vault
            .as_ref()
            .map_or(VaultState::Unknown, |probe| probe(connection))
    }

    async fn known_host(&self, host: &str, port: u16, limit: Duration) -> KnownHostState {
        // `exists()` is a blocking stat; keep it off the runtime so a hung
        // file system cannot hold the run past its cancel and deadline.
        let file = tokio::task::spawn_blocking(|| known_hosts_file().filter(|f| f.exists()))
            .await
            .ok()
            .flatten();
        let Some(file) = file else {
            return KnownHostState::Unknown;
        };
        let Some(keygen) = crate::which::find_in_path("ssh-keygen") else {
            return KnownHostState::Unreadable;
        };
        let entry = if port == 22 {
            host.trim_matches(['[', ']']).to_string()
        } else {
            format!("[{}]:{port}", host.trim_matches(['[', ']']))
        };
        let mut command = tokio::process::Command::new(keygen);
        command
            .arg("-F")
            .arg(entry)
            .arg("-f")
            .arg(file)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let Ok(mut child) = command.spawn() else {
            return KnownHostState::Unreadable;
        };
        match timeout(limit, child.wait()).await {
            Ok(Ok(status)) if status.success() => KnownHostState::Known,
            Ok(Ok(status)) if status.code() == Some(1) => KnownHostState::Unknown,
            _ => KnownHostState::Unreadable,
        }
    }

    async fn key_file(&self, path: &Path) -> KeyFileState {
        let path = path.to_path_buf();
        // Blocking file-system calls run off the runtime so `guarded` can
        // still cancel or time out the check.
        tokio::task::spawn_blocking(move || key_file_state(&path))
            .await
            .unwrap_or(KeyFileState::Unreadable)
    }

    async fn agent_state(&self, limit: Duration) -> AgentState {
        let manager = crate::ssh_agent::SshAgentManager::from_env();
        let status = tokio::task::spawn_blocking(move || manager.get_status_timeout(limit)).await;
        match status {
            Ok(Ok(status)) if status.running => AgentState::Running(status.keys.len()),
            _ => AgentState::Unavailable,
        }
    }
}

/// Looks at a key file without opening it, so a FIFO or device cannot block.
fn key_file_state(path: &Path) -> KeyFileState {
    let Ok(meta) = std::fs::metadata(path) else {
        return KeyFileState::Missing;
    };
    // Not a regular file: not a usable key, and opening a FIFO would block.
    if !meta.is_file() || std::fs::File::open(path).is_err() {
        return KeyFileState::Unreadable;
    }
    #[cfg(unix)]
    let loose = {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o077 != 0
    };
    #[cfg(not(unix))]
    let loose = {
        let _ = meta;
        false
    };
    KeyFileState::Readable { loose }
}

/// A TLS client that completes any handshake. The probe asks whether the
/// server speaks TLS, not whether it is trusted: core has no root store.
#[allow(
    deprecated,
    reason = "rustls 0.23.48 deprecates the ring provider constructor"
)]
mod tls {
    use std::sync::Arc;

    use tokio_rustls::rustls::client::danger::{
        HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier,
    };
    use tokio_rustls::rustls::crypto::ring;
    use tokio_rustls::rustls::pki_types::{CertificateDer, ServerName, UnixTime};
    use tokio_rustls::rustls::{ClientConfig, DigitallySignedStruct, SignatureScheme};

    #[derive(Debug)]
    struct AcceptAny;

    impl ServerCertVerifier for AcceptAny {
        fn verify_server_cert(
            &self,
            _end_entity: &CertificateDer<'_>,
            _intermediates: &[CertificateDer<'_>],
            _server_name: &ServerName<'_>,
            _ocsp_response: &[u8],
            _now: UnixTime,
        ) -> Result<ServerCertVerified, tokio_rustls::rustls::Error> {
            Ok(ServerCertVerified::assertion())
        }

        fn verify_tls12_signature(
            &self,
            message: &[u8],
            cert: &CertificateDer<'_>,
            dss: &DigitallySignedStruct,
        ) -> Result<HandshakeSignatureValid, tokio_rustls::rustls::Error> {
            tokio_rustls::rustls::crypto::verify_tls12_signature(
                message,
                cert,
                dss,
                &ring::default_provider().signature_verification_algorithms,
            )
        }

        fn verify_tls13_signature(
            &self,
            message: &[u8],
            cert: &CertificateDer<'_>,
            dss: &DigitallySignedStruct,
        ) -> Result<HandshakeSignatureValid, tokio_rustls::rustls::Error> {
            tokio_rustls::rustls::crypto::verify_tls13_signature(
                message,
                cert,
                dss,
                &ring::default_provider().signature_verification_algorithms,
            )
        }

        fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
            ring::default_provider()
                .signature_verification_algorithms
                .supported_schemes()
        }
    }

    #[allow(
        deprecated,
        reason = "rustls 0.23.48 deprecates the ring provider constructor"
    )]
    pub(super) fn client_config() -> ClientConfig {
        ClientConfig::builder_with_provider(Arc::new(ring::default_provider()))
            .with_safe_default_protocol_versions()
            .expect("the ring provider supports the default protocol versions")
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AcceptAny))
            .with_no_client_auth()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncWriteExt;
    use tokio::net::TcpListener;

    const LIMIT: Duration = Duration::from_secs(3);

    async fn listener_sending(bytes: &'static [u8]) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                socket.write_all(bytes).await.ok();
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        });
        port
    }

    #[tokio::test]
    async fn an_open_port_connects_and_a_closed_one_is_refused() {
        let env = SystemEnv::new();
        let port = listener_sending(b"").await;
        assert!(matches!(
            env.tcp_connect("127.0.0.1", port, LIMIT).await,
            TcpOutcome::Connected(_)
        ));
        let closed = {
            let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
            l.local_addr().unwrap().port()
        };
        assert_eq!(
            env.tcp_connect("127.0.0.1", closed, LIMIT).await,
            TcpOutcome::Refused
        );
    }

    #[tokio::test]
    async fn localhost_resolves_and_an_invalid_name_does_not() {
        let env = SystemEnv::new();
        assert!(matches!(
            env.resolve("localhost", LIMIT).await,
            DnsOutcome::Resolved(_)
        ));
        assert_eq!(
            env.resolve("no-such-host.invalid", LIMIT).await,
            DnsOutcome::NotFound
        );
    }

    #[tokio::test]
    async fn banners_are_read_and_judged() {
        let env = SystemEnv::new();
        let ssh = listener_sending(b"SSH-2.0-OpenSSH_9.6\r\n").await;
        assert_eq!(
            env.read_banner("127.0.0.1", ssh, BannerKind::Ssh, LIMIT)
                .await,
            BannerOutcome::Matched("2.0-OpenSSH_9.6".into())
        );
        assert_eq!(
            env.read_banner("127.0.0.1", ssh, BannerKind::Rfb, LIMIT)
                .await,
            BannerOutcome::Mismatch
        );
        let rfb = listener_sending(b"RFB 003.008\n").await;
        assert_eq!(
            env.read_banner("127.0.0.1", rfb, BannerKind::Rfb, LIMIT)
                .await,
            BannerOutcome::Matched("003.008".into())
        );
        let silent = listener_sending(b"").await;
        assert_eq!(
            env.read_banner("127.0.0.1", silent, BannerKind::Ssh, LIMIT)
                .await,
            BannerOutcome::Closed
        );
    }

    #[test]
    fn the_banner_comment_is_not_part_of_the_version_token() {
        assert_eq!(
            version_token("2.0-OpenSSH_9.6 host.example"),
            "2.0-OpenSSH_9.6"
        );
        assert_eq!(version_token(""), "");
    }

    #[tokio::test]
    async fn a_hostile_banner_is_reduced_to_a_version_token() {
        let env = SystemEnv::new();
        let port = listener_sending(b"SSH-2.0-x\x1b[2J password=hunter2 \n").await;
        let BannerOutcome::Matched(token) = env
            .read_banner("127.0.0.1", port, BannerKind::Ssh, LIMIT)
            .await
        else {
            panic!("banner not matched");
        };
        assert!(!token.contains(' ') && !token.contains('\u{1b}') && !token.contains('='));
    }

    #[tokio::test]
    async fn a_plain_socket_is_not_tls_and_a_silent_one_times_out() {
        let env = SystemEnv::new();
        let plain = listener_sending(b"HTTP/1.1 400 Bad Request\r\n\r\n").await;
        assert_eq!(
            env.tls_handshake("127.0.0.1", plain, LIMIT).await,
            TlsOutcome::Failed
        );
        let silent = {
            let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = l.local_addr().unwrap().port();
            tokio::spawn(async move {
                let _held = l.accept().await;
                tokio::time::sleep(Duration::from_secs(5)).await;
            });
            port
        };
        assert_eq!(
            env.tls_handshake("127.0.0.1", silent, Duration::from_millis(300))
                .await,
            TlsOutcome::TimedOut
        );
    }

    /// A FIFO without a writer would block `open`; it is reported, not opened.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_fifo_key_path_does_not_block() {
        let dir = tempfile::tempdir().unwrap();
        let fifo = dir.path().join("k");
        let made = std::process::Command::new("mkfifo").arg(&fifo).status();
        if !made.is_ok_and(|s| s.success()) {
            return;
        }
        let state = tokio::time::timeout(Duration::from_secs(5), SystemEnv::new().key_file(&fifo))
            .await
            .expect("key_file must not block on a FIFO");
        assert_eq!(state, KeyFileState::Unreadable);
    }

    #[tokio::test]
    async fn key_files_are_looked_at_not_read() {
        let dir = tempfile::tempdir().unwrap();
        let env = SystemEnv::new();
        let key = dir.path().join("id");
        assert_eq!(env.key_file(&key).await, KeyFileState::Missing);
        std::fs::write(&key, b"not a key").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600)).unwrap();
            assert_eq!(
                env.key_file(&key).await,
                KeyFileState::Readable { loose: false }
            );
            std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o644)).unwrap();
            assert_eq!(
                env.key_file(&key).await,
                KeyFileState::Readable { loose: true }
            );
        }
    }

    #[test]
    fn a_vault_nobody_answers_for_is_unknown() {
        let env = SystemEnv::new();
        let c = Connection::new_ssh("a".into(), "h".into(), 22);
        let state = futures::executor::block_on(env.vault_state(&c));
        assert_eq!(state, VaultState::Unknown);
        let env = SystemEnv::new().with_vault_probe(Arc::new(|_| VaultState::Locked));
        assert_eq!(
            futures::executor::block_on(env.vault_state(&c)),
            VaultState::Locked
        );
    }

    #[tokio::test]
    async fn a_whole_run_against_loopback_reads_the_banner() {
        use crate::diagnostics::model::{CheckId, CheckStatus, Target};
        use crate::diagnostics::{DiagnosticsOptions, DiagnosticsRequest, run};
        use crate::secret::CancellationToken;
        let port = listener_sending(b"SSH-2.0-OpenSSH_9.6\r\n").await;
        let mut c = Connection::new_ssh("local".into(), "127.0.0.1".into(), port);
        c.password_source = crate::models::PasswordSource::Prompt;
        let network = crate::config::NetworkSettings::default();
        let options = DiagnosticsOptions::default();
        let report = run(
            DiagnosticsRequest {
                connection: &c,
                ctx: TestContext {
                    connections: &[],
                    groups: &[],
                    network: &network,
                },
                options: &options,
            },
            &SystemEnv::new(),
            &CancellationToken::new(),
            &|_| {},
        )
        .await;
        let banner = report
            .checks()
            .find(|c| c.id == CheckId::Banner(Target::Target))
            .expect("banner check");
        assert_eq!(banner.status, CheckStatus::Passed);
    }
}
