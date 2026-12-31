//! Host online check module
//!
//! Provides async TCP port probing to check if a remote host is reachable.
//! Used for "Check if online" feature and WoL + auto-connect integration.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use thiserror::Error;
use tokio::time::timeout;

use crate::connection::connect_tcp;
use crate::models::Connection;
use crate::wol::WolConfig;

/// Default TCP connect timeout in seconds
const DEFAULT_TIMEOUT_SECS: u64 = 3;

/// Default polling interval in seconds
const DEFAULT_POLL_INTERVAL_SECS: u64 = 5;

/// Maximum polling duration in seconds (10 minutes)
const MAX_POLL_DURATION_SECS: u64 = 600;

/// Host check error types
#[derive(Debug, Error)]
pub enum HostCheckError {
    /// DNS resolution failed
    #[error("DNS resolution failed for {host}: {source}")]
    DnsResolution {
        /// Hostname that failed to resolve
        host: String,
        /// Underlying error
        source: std::io::Error,
    },
    /// Connection timed out
    #[error("Connection to {host}:{port} timed out after {timeout_secs}s")]
    Timeout {
        /// Target host
        host: String,
        /// Target port
        port: u16,
        /// Timeout duration
        timeout_secs: u64,
    },
    /// Connection refused or unreachable
    #[error("Host {host}:{port} is unreachable: {source}")]
    Unreachable {
        /// Target host
        host: String,
        /// Target port
        port: u16,
        /// Underlying error
        source: std::io::Error,
    },
    /// Polling was cancelled
    #[error("Host check cancelled")]
    Cancelled,
    /// I/O or runtime error
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// Result type for host check operations
pub type HostCheckResult<T> = Result<T, HostCheckError>;

/// Status of a host
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[doc(hidden)]
pub enum HostStatus {
    /// Host is reachable (TCP connect succeeded)
    Online,
    /// Host is not reachable
    Offline,
    /// Check is in progress
    Checking,
}

/// Whether a poll may open a TCP connection to the target port.
///
/// A probe connects and closes without speaking the protocol. A server that
/// counts such a close as a failed login (TigerVNC blacklists the client after
/// five) must not be probed; the real connection attempt is the only check.
/// [`Connection::probe_mode`](crate::models::Connection::probe_mode) decides.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProbeMode {
    /// Open a TCP connection to the port and close it.
    #[default]
    Probe,
    /// Never touch the port. The poll waits instead and then reports the host
    /// as ready, so the caller starts the real connection.
    Skip,
}

/// Configuration for host online check
#[derive(Debug, Clone)]
pub struct HostCheckConfig {
    /// Target hostname or IP
    pub host: String,
    /// Target port to probe
    pub port: u16,
    /// TCP connect timeout in seconds
    pub timeout_secs: u64,
    /// Polling interval in seconds (for continuous monitoring)
    pub poll_interval_secs: u64,
    /// Maximum polling duration in seconds (0 = no limit)
    pub max_poll_duration_secs: u64,
    /// Whether the port may be probed at all
    pub probe: ProbeMode,
    /// Seconds [`poll_until_online`] waits before reporting ready when
    /// `probe` is [`ProbeMode::Skip`]
    pub unprobed_wait_secs: u64,
}

impl Default for HostCheckConfig {
    fn default() -> Self {
        Self {
            host: String::new(),
            port: 22,
            timeout_secs: DEFAULT_TIMEOUT_SECS,
            poll_interval_secs: DEFAULT_POLL_INTERVAL_SECS,
            max_poll_duration_secs: MAX_POLL_DURATION_SECS,
            probe: ProbeMode::Probe,
            unprobed_wait_secs: 0,
        }
    }
}

impl HostCheckConfig {
    /// Creates a new config for the given host and port
    #[must_use]
    pub fn new(host: impl Into<String>, port: u16) -> Self {
        Self {
            host: host.into(),
            port,
            ..Default::default()
        }
    }

    /// Sets the TCP connect timeout
    #[must_use]
    pub const fn with_timeout_secs(mut self, secs: u64) -> Self {
        self.timeout_secs = secs;
        self
    }

    /// Sets the polling interval
    #[must_use]
    pub const fn with_poll_interval_secs(mut self, secs: u64) -> Self {
        self.poll_interval_secs = secs;
        self
    }

    /// Sets the maximum polling duration
    #[must_use]
    pub const fn with_max_poll_duration_secs(mut self, secs: u64) -> Self {
        self.max_poll_duration_secs = secs;
        self
    }

    /// Sets whether the port may be probed
    #[must_use]
    pub const fn with_probe_mode(mut self, probe: ProbeMode) -> Self {
        self.probe = probe;
        self
    }

    /// Sets the wait used instead of probing
    #[must_use]
    pub const fn with_unprobed_wait_secs(mut self, secs: u64) -> Self {
        self.unprobed_wait_secs = secs;
        self
    }

    /// The poll that follows a Wake-on-LAN packet for `connection`.
    ///
    /// Probes every 5 s for up to 300 s, except for a connection that must not
    /// be probed (VNC): that one waits the connection's own `wait_seconds`
    /// ("seconds to wait after sending the packet before attempting
    /// connection") and then reports ready.
    #[must_use]
    pub fn after_wake(connection: &Connection, wol: &WolConfig) -> Self {
        Self::new(&connection.host, connection.port)
            .with_timeout_secs(3)
            .with_poll_interval_secs(5)
            .with_max_poll_duration_secs(300)
            .with_probe_mode(connection.probe_mode())
            .with_unprobed_wait_secs(u64::from(wol.wait_seconds))
    }
}

/// Waits `total`, checking `cancel` at least once a second.
async fn wait_unprobed(total: Duration, cancel: &AtomicBool) -> HostCheckResult<()> {
    let deadline = tokio::time::Instant::now() + total;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(HostCheckError::Cancelled);
        }
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        if left.is_zero() {
            return Ok(());
        }
        tokio::time::sleep(left.min(Duration::from_secs(1))).await;
    }
}

/// Performs a single TCP connect probe to check if a host:port is reachable.
///
/// Returns `Ok(true)` if the connection succeeded, `Ok(false)` if it timed out
/// or was refused.
///
/// # Errors
///
/// Returns an error only for DNS resolution failures.
pub async fn check_host_online(host: &str, port: u16, timeout_secs: u64) -> HostCheckResult<bool> {
    let connect_timeout = Duration::from_secs(timeout_secs.max(1));

    match timeout(connect_timeout, connect_tcp(host, port, false)).await {
        Ok(Ok(_stream)) => Ok(true),
        Ok(Err(e)) => {
            // Connection refused, network unreachable, etc.
            if e.kind() == std::io::ErrorKind::Other
                || e.to_string().contains("resolve")
                || e.to_string().contains("dns")
            {
                Err(HostCheckError::DnsResolution {
                    host: host.to_string(),
                    source: e,
                })
            } else {
                Ok(false)
            }
        }
        Err(_elapsed) => Ok(false), // Timeout = offline
    }
}

/// Polls a host until it comes online or the maximum duration is reached.
///
/// Calls `on_status` with each probe result. Returns `true` if the host
/// came online within the time limit, `false` if it didn't.
///
/// With [`ProbeMode::Skip`] nothing is probed: the poll waits
/// `unprobed_wait_secs` and returns `true`, "go ahead and connect".
///
/// # Arguments
///
/// * `config` - Host check configuration
/// * `cancel` - Cancellation token (set to `true` to stop polling)
/// * `on_status` - Callback invoked after each probe with `(is_online, elapsed_secs)`
///
/// # Errors
///
/// Returns an error if DNS resolution fails or polling is cancelled.
pub async fn poll_until_online<F>(
    config: &HostCheckConfig,
    cancel: &std::sync::atomic::AtomicBool,
    on_status: F,
) -> HostCheckResult<bool>
where
    F: Fn(bool, u64),
{
    if config.probe == ProbeMode::Skip {
        // No connection to the port: the caller's real attempt is the check.
        wait_unprobed(Duration::from_secs(config.unprobed_wait_secs), cancel).await?;
        on_status(true, config.unprobed_wait_secs);
        return Ok(true);
    }

    let start = std::time::Instant::now();
    let poll_interval = Duration::from_secs(config.poll_interval_secs.max(1));
    let max_duration = if config.max_poll_duration_secs == 0 {
        Duration::from_secs(u64::MAX)
    } else {
        Duration::from_secs(config.max_poll_duration_secs)
    };

    loop {
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(HostCheckError::Cancelled);
        }

        let elapsed = start.elapsed();
        if elapsed >= max_duration {
            on_status(false, elapsed.as_secs());
            return Ok(false);
        }

        let is_online = check_host_online(&config.host, config.port, config.timeout_secs).await?;
        on_status(is_online, elapsed.as_secs());

        if is_online {
            return Ok(true);
        }

        tokio::time::sleep(poll_interval).await;
    }
}

/// Polls a host until it comes online using exponential backoff from a `RetryConfig`.
///
/// Each probe attempt uses the delay calculated by `RetryConfig::delay_for_attempt`.
/// Returns `true` if the host came online within the configured attempts,
/// `false` if all attempts were exhausted.
///
/// # Arguments
///
/// * `host` - Target hostname or IP
/// * `port` - Target port to probe
/// * `probe` - Whether the port may be probed. With [`ProbeMode::Skip`] nothing
///   is connected: the poll waits the first backoff delay and returns `true`,
///   so the caller's real connection attempt is the check. That attempt is
///   bounded by the caller's reconnect-loop guard, not by this function
/// * `retry_config` - Retry configuration with backoff parameters
/// * `cancel` - Cancellation token (set to `true` to stop polling)
/// * `on_attempt` - Callback invoked after each probe with `(attempt, is_online)`
///
/// # Errors
///
/// Returns an error if DNS resolution fails, polling is cancelled, or I/O fails.
pub async fn poll_until_online_with_backoff<F>(
    host: &str,
    port: u16,
    probe: ProbeMode,
    retry_config: &crate::connection::RetryConfig,
    cancel: &std::sync::atomic::AtomicBool,
    on_attempt: F,
) -> HostCheckResult<bool>
where
    F: Fn(u32, bool),
{
    use crate::connection::RetryState;

    if probe == ProbeMode::Skip {
        let Some(delay) = retry_config.delay_for_attempt(0) else {
            return Ok(false);
        };
        wait_unprobed(delay, cancel).await?;
        on_attempt(1, true);
        return Ok(true);
    }

    let mut state = RetryState::new(retry_config.clone());

    // Initial check before any retries
    if cancel.load(std::sync::atomic::Ordering::Relaxed) {
        return Err(HostCheckError::Cancelled);
    }

    let is_online = check_host_online(host, port, 3).await?;
    on_attempt(0, is_online);
    if is_online {
        return Ok(true);
    }

    // Retry loop with exponential backoff
    loop {
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(HostCheckError::Cancelled);
        }

        let Some(delay) = state.next_delay() else {
            // No more retries available
            return Ok(false);
        };

        tokio::time::sleep(delay).await;

        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(HostCheckError::Cancelled);
        }

        let is_online = check_host_online(host, port, 3).await?;
        let attempt = state.attempt_number();
        on_attempt(attempt, is_online);

        if is_online {
            state.record_success();
            return Ok(true);
        }

        if !state.record_failure("Host offline") {
            // All retries exhausted
            return Ok(false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_host_check_config_default() {
        let config = HostCheckConfig::default();
        assert_eq!(config.timeout_secs, DEFAULT_TIMEOUT_SECS);
        assert_eq!(config.poll_interval_secs, DEFAULT_POLL_INTERVAL_SECS);
        assert_eq!(config.max_poll_duration_secs, MAX_POLL_DURATION_SECS);
    }

    #[test]
    fn test_host_check_config_builder() {
        let config = HostCheckConfig::new("example.com", 22)
            .with_timeout_secs(5)
            .with_poll_interval_secs(10)
            .with_max_poll_duration_secs(300);
        assert_eq!(config.host, "example.com");
        assert_eq!(config.port, 22);
        assert_eq!(config.timeout_secs, 5);
        assert_eq!(config.poll_interval_secs, 10);
        assert_eq!(config.max_poll_duration_secs, 300);
    }

    #[test]
    fn test_host_status_equality() {
        assert_eq!(HostStatus::Online, HostStatus::Online);
        assert_ne!(HostStatus::Online, HostStatus::Offline);
    }

    /// Binds a loopback listener, or `None` in a sandbox without loopback.
    async fn listener() -> Option<(tokio::net::TcpListener, u16)> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.ok()?;
        let port = listener.local_addr().ok()?.port();
        Some((listener, port))
    }

    /// True when something connected to `listener` within a short window.
    async fn was_connected(listener: &tokio::net::TcpListener) -> bool {
        timeout(Duration::from_millis(300), listener.accept())
            .await
            .is_ok()
    }

    #[tokio::test]
    async fn poll_with_skip_never_connects_to_the_port() {
        let Some((listener, port)) = listener().await else {
            return;
        };
        let config = HostCheckConfig::new("127.0.0.1", port).with_probe_mode(ProbeMode::Skip);
        let cancel = AtomicBool::new(false);
        let online = poll_until_online(&config, &cancel, |_, _| {}).await;
        assert!(matches!(online, Ok(true)));
        assert!(!was_connected(&listener).await, "the port was probed");
    }

    #[tokio::test]
    async fn poll_with_probe_connects_to_the_port() {
        let Some((listener, port)) = listener().await else {
            return;
        };
        let config = HostCheckConfig::new("127.0.0.1", port);
        let cancel = AtomicBool::new(false);
        let online = poll_until_online(&config, &cancel, |_, _| {}).await;
        assert!(matches!(online, Ok(true)));
        assert!(was_connected(&listener).await, "no probe reached the port");
    }

    #[tokio::test]
    async fn backoff_poll_with_skip_never_connects_to_the_port() {
        let Some((listener, port)) = listener().await else {
            return;
        };
        let retry = crate::connection::RetryConfig::new();
        let cancel = AtomicBool::new(false);
        let online = poll_until_online_with_backoff(
            "127.0.0.1",
            port,
            ProbeMode::Skip,
            &retry,
            &cancel,
            |_, _| {},
        )
        .await;
        assert!(matches!(online, Ok(true)));
        assert!(!was_connected(&listener).await, "the port was probed");
    }

    #[tokio::test]
    async fn backoff_poll_with_probe_connects_to_the_port() {
        let Some((listener, port)) = listener().await else {
            return;
        };
        let retry = crate::connection::RetryConfig::new();
        let cancel = AtomicBool::new(false);
        let online = poll_until_online_with_backoff(
            "127.0.0.1",
            port,
            ProbeMode::Probe,
            &retry,
            &cancel,
            |_, _| {},
        )
        .await;
        assert!(matches!(online, Ok(true)));
        assert!(was_connected(&listener).await, "no probe reached the port");
    }

    #[tokio::test]
    async fn backoff_poll_with_skip_and_retry_disabled_gives_up() {
        let retry = crate::connection::RetryConfig::new().with_enabled(false);
        let cancel = AtomicBool::new(false);
        let online = poll_until_online_with_backoff(
            "127.0.0.1",
            1,
            ProbeMode::Skip,
            &retry,
            &cancel,
            |_, _| {},
        )
        .await;
        assert!(matches!(online, Ok(false)));
    }

    #[tokio::test]
    async fn unprobed_wait_waits_and_honours_cancel() {
        let cancel = AtomicBool::new(false);
        let start = std::time::Instant::now();
        assert!(
            wait_unprobed(Duration::from_millis(120), &cancel)
                .await
                .is_ok()
        );
        assert!(start.elapsed() >= Duration::from_millis(100));

        cancel.store(true, Ordering::Relaxed);
        assert!(matches!(
            wait_unprobed(Duration::from_secs(60), &cancel).await,
            Err(HostCheckError::Cancelled)
        ));
    }

    #[test]
    fn after_wake_waits_instead_of_probing_vnc() {
        let wol =
            WolConfig::new(crate::wol::MacAddress::new([1, 2, 3, 4, 5, 6])).with_wait_seconds(45);
        let vnc = Connection::new_vnc("t".into(), "h".into(), 5900);
        let config = HostCheckConfig::after_wake(&vnc, &wol);
        assert_eq!(config.probe, ProbeMode::Skip);
        assert_eq!(config.unprobed_wait_secs, 45);
        assert_eq!((config.host.as_str(), config.port), ("h", 5900));
    }

    #[test]
    fn after_wake_keeps_probing_other_protocols() {
        let wol = WolConfig::new(crate::wol::MacAddress::new([1, 2, 3, 4, 5, 6]));
        for conn in [
            Connection::new_ssh("t".into(), "h".into(), 22),
            Connection::new_rdp("t".into(), "h".into(), 3389),
        ] {
            let config = HostCheckConfig::after_wake(&conn, &wol);
            assert_eq!(config.probe, ProbeMode::Probe);
            assert_eq!(config.poll_interval_secs, 5);
            assert_eq!(config.max_poll_duration_secs, 300);
        }
    }

    #[tokio::test]
    async fn test_check_host_offline() {
        // Connect to a port that's almost certainly not listening
        let result = check_host_online("127.0.0.1", 19999, 1).await;
        assert!(result.is_ok());
        assert!(!result.unwrap_or(true)); // Should be offline
    }
}
