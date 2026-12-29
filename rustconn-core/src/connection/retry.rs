//! Connection retry logic with exponential backoff
//!
//! This module provides retry configuration and utilities for handling
//! transient connection failures with automatic retry and exponential backoff.

use std::time::Duration;

use serde::{Deserialize, Serialize};

/// Default maximum number of retry attempts
pub(super) const DEFAULT_MAX_ATTEMPTS: u32 = 3;

/// Default initial delay between retries in milliseconds
pub(super) const DEFAULT_INITIAL_DELAY_MS: u64 = 1000;

/// Default maximum delay between retries in milliseconds
pub(super) const DEFAULT_MAX_DELAY_MS: u64 = 30_000;

/// Default backoff multiplier (delay doubles each retry)
pub const DEFAULT_BACKOFF_MULTIPLIER: f64 = 2.0;

/// Configuration for connection retry behavior
///
/// Implements exponential backoff with configurable parameters.
/// The delay between retries is calculated as:
/// `min(initial_delay * multiplier^attempt, max_delay)`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RetryConfig {
    /// Maximum number of retry attempts (0 = no retries)
    pub max_attempts: u32,
    /// Initial delay between retries in milliseconds
    pub initial_delay_ms: u64,
    /// Maximum delay between retries in milliseconds
    pub max_delay_ms: u64,
    /// Multiplier for exponential backoff
    pub backoff_multiplier: f64,
    /// Whether retry is enabled
    pub enabled: bool,
}

impl Default for RetryConfig {
    fn default() -> Self {
        Self {
            max_attempts: DEFAULT_MAX_ATTEMPTS,
            initial_delay_ms: DEFAULT_INITIAL_DELAY_MS,
            max_delay_ms: DEFAULT_MAX_DELAY_MS,
            backoff_multiplier: DEFAULT_BACKOFF_MULTIPLIER,
            enabled: true,
        }
    }
}

// Manual Eq implementation: f64 fields use finite values only in practice.
// This is required because Connection derives Eq.
impl Eq for RetryConfig {}

impl RetryConfig {
    /// Creates a new retry configuration with default values
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a retry configuration with no retries (single attempt)
    #[must_use]
    pub fn no_retry() -> Self {
        Self {
            max_attempts: 0,
            enabled: false,
            ..Self::default()
        }
    }

    /// Creates a retry configuration for aggressive retry (more attempts, shorter delays)
    #[must_use]
    pub fn aggressive() -> Self {
        Self {
            max_attempts: 5,
            initial_delay_ms: 500,
            max_delay_ms: 10_000,
            backoff_multiplier: 1.5,
            enabled: true,
        }
    }

    /// Creates a retry configuration for conservative retry (fewer attempts, longer delays)
    #[must_use]
    pub fn conservative() -> Self {
        Self {
            max_attempts: 2,
            initial_delay_ms: 2000,
            max_delay_ms: 60_000,
            backoff_multiplier: 3.0,
            enabled: true,
        }
    }

    /// Sets the maximum number of retry attempts
    #[must_use]
    #[doc(hidden)]
    pub const fn with_max_attempts(mut self, attempts: u32) -> Self {
        self.max_attempts = attempts;
        self
    }

    /// Sets the initial delay between retries
    #[must_use]
    #[doc(hidden)]
    pub const fn with_initial_delay_ms(mut self, delay_ms: u64) -> Self {
        self.initial_delay_ms = delay_ms;
        self
    }

    /// Sets the maximum delay between retries
    #[must_use]
    #[doc(hidden)]
    pub const fn with_max_delay_ms(mut self, delay_ms: u64) -> Self {
        self.max_delay_ms = delay_ms;
        self
    }

    /// Sets the backoff multiplier
    #[must_use]
    #[doc(hidden)]
    pub fn with_backoff_multiplier(mut self, multiplier: f64) -> Self {
        self.backoff_multiplier = multiplier;
        self
    }

    /// Enables or disables retry
    #[must_use]
    pub const fn with_enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Calculates the delay for a given attempt number (0-indexed)
    ///
    /// Returns `None` if retry is disabled or attempt exceeds max_attempts.
    #[must_use]
    pub fn delay_for_attempt(&self, attempt: u32) -> Option<Duration> {
        if !self.enabled || attempt >= self.max_attempts {
            return None;
        }

        // Ensure initial_delay_ms is at least 100ms to prevent zero/tiny delays
        let initial = self.initial_delay_ms.max(100);
        let delay_ms = initial as f64 * self.backoff_multiplier.powi(attempt as i32);
        let capped_delay_ms = (delay_ms as u64).min(self.max_delay_ms.max(initial));

        Some(Duration::from_millis(capped_delay_ms))
    }

    /// Returns whether another retry should be attempted
    #[must_use]
    pub const fn should_retry(&self, attempt: u32) -> bool {
        self.enabled && attempt < self.max_attempts
    }

    /// Returns the total number of attempts (initial + retries)
    #[must_use]
    pub const fn total_attempts(&self) -> u32 {
        if self.enabled {
            self.max_attempts + 1
        } else {
            1
        }
    }
}

/// State tracker for retry operations
///
/// Tracks the current attempt number and provides methods for
/// managing retry state during connection attempts.
#[derive(Debug, Clone)]
pub struct RetryState {
    /// Current attempt number (0-indexed)
    current_attempt: u32,
    /// Configuration for retry behavior
    config: RetryConfig,
    /// Last error message (if any)
    last_error: Option<String>,
}

impl RetryState {
    /// Creates a new retry state with the given configuration
    #[must_use]
    pub fn new(config: RetryConfig) -> Self {
        Self {
            current_attempt: 0,
            config,
            last_error: None,
        }
    }

    /// Creates a new retry state with default configuration
    #[must_use]
    pub fn with_defaults() -> Self {
        Self::new(RetryConfig::default())
    }

    /// Returns the current attempt number (0-indexed)
    #[must_use]
    pub const fn current_attempt(&self) -> u32 {
        self.current_attempt
    }

    /// Returns the current attempt number (1-indexed, for display)
    #[must_use]
    pub const fn attempt_number(&self) -> u32 {
        self.current_attempt + 1
    }

    /// Returns the total number of attempts that will be made
    #[must_use]
    pub const fn total_attempts(&self) -> u32 {
        self.config.total_attempts()
    }

    /// Returns whether another retry should be attempted
    #[must_use]
    pub const fn should_retry(&self) -> bool {
        self.config.should_retry(self.current_attempt)
    }

    /// Returns the delay before the next retry attempt
    #[must_use]
    pub fn next_delay(&self) -> Option<Duration> {
        self.config.delay_for_attempt(self.current_attempt)
    }

    /// Records a failed attempt and advances to the next retry
    ///
    /// Returns `true` if another retry will be attempted, `false` if exhausted.
    pub fn record_failure(&mut self, error: impl Into<String>) -> bool {
        self.last_error = Some(error.into());
        self.current_attempt += 1;
        self.should_retry()
    }

    /// Records a successful attempt
    pub fn record_success(&mut self) {
        self.last_error = None;
    }

    /// Resets the retry state for a new connection attempt
    pub fn reset(&mut self) {
        self.current_attempt = 0;
        self.last_error = None;
    }

    /// Returns the last error message
    #[must_use]
    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    /// Returns the retry configuration
    #[must_use]
    pub const fn config(&self) -> &RetryConfig {
        &self.config
    }

    /// Returns progress as a fraction (0.0 to 1.0)
    #[must_use]
    pub fn progress(&self) -> f64 {
        if self.config.total_attempts() == 0 {
            return 1.0;
        }
        f64::from(self.current_attempt) / f64::from(self.config.total_attempts())
    }
}

/// A reconnected session that ends within this many seconds counts as
/// "short-lived" for [`next_short_lived_streak`].
pub const SHORT_LIVED_RECONNECT_SECS: i64 = 30;

/// Counts consecutive in-place reconnects whose process ended quickly.
///
/// Auto-reconnect waits for the host to answer a port probe, so a host that
/// stays reachable while the session itself keeps failing (a server that
/// accepts the connection and closes it) is reconnected at once, forever. The
/// caller stops auto-reconnecting once this streak reaches the retry
/// configuration's `max_attempts`.
///
/// `was_reconnect` is whether the process that just ended was started by an
/// in-place reconnect; a session's first process always resets the streak, as
/// does any process that lived at least [`SHORT_LIVED_RECONNECT_SECS`].
#[must_use]
pub const fn next_short_lived_streak(
    previous: u32,
    was_reconnect: bool,
    lifetime_secs: i64,
) -> u32 {
    if was_reconnect && lifetime_secs < SHORT_LIVED_RECONNECT_SECS {
        previous.saturating_add(1)
    } else {
        0
    }
}

/// What is known about a session that just ended, when deciding whether to
/// reconnect it by itself.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "independent facts read off one ended session, not a state machine"
)]
pub struct SessionEnd {
    /// The process ended abnormally (not a user's `exit`).
    pub failure: bool,
    /// The host refused the credentials (ssh, WinRM). Reconnecting at once
    /// would repeat the refusal.
    pub auth_failure: bool,
    /// The session died within seconds of starting.
    pub rapid_crash: bool,
    /// Consecutive reconnects have each ended quickly (see
    /// [`next_short_lived_streak`]).
    pub reconnect_loop: bool,
    /// A Zero Trust CLI reported expired cloud credentials.
    pub expired_credentials: bool,
    /// The server ended the session on purpose (a telnet idle timeout). The
    /// host is reachable, so a reconnect would be closed the same way.
    pub server_closed: bool,
}

/// The one answer to "may this ended session be reconnected by itself?".
///
/// The two callers differ on purpose. The unattended sweeps (network change,
/// resume from sleep) fire once on a discrete event, so a refused ssh login
/// does not stop them: one more prompt costs far less than never recovering a
/// dropped session (#217). The poll started when the session ends retries every
/// few seconds, so it also stops on refused credentials.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReconnectVerdict {
    /// The sweeps may reconnect this session.
    pub sweep: bool,
    /// The poll that starts right after the session ended may run.
    pub poll: bool,
}

impl SessionEnd {
    /// Combines the facts into the verdict both callers read.
    #[must_use]
    pub const fn verdict(self) -> ReconnectVerdict {
        let stopped = self.rapid_crash
            || self.reconnect_loop
            || self.expired_credentials
            || self.server_closed;
        let sweep = self.failure && !stopped;
        ReconnectVerdict {
            sweep,
            poll: sweep && !self.auth_failure,
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn short_lived_streak_counts_only_quick_reconnects() {
        use super::next_short_lived_streak;
        assert_eq!(next_short_lived_streak(0, true, 5), 1);
        assert_eq!(next_short_lived_streak(2, true, 5), 3);
        assert_eq!(next_short_lived_streak(2, true, 30), 0);
        assert_eq!(next_short_lived_streak(2, false, 5), 0);
        assert_eq!(next_short_lived_streak(u32::MAX, true, 1), u32::MAX);
    }
    use super::*;

    fn ended() -> SessionEnd {
        SessionEnd {
            failure: true,
            ..SessionEnd::default()
        }
    }

    #[test]
    fn a_plain_failure_is_reconnected_by_both() {
        let v = ended().verdict();
        assert!(v.sweep && v.poll);
    }

    #[test]
    fn a_clean_exit_is_never_reconnected() {
        let v = SessionEnd::default().verdict();
        assert!(!v.sweep && !v.poll);
    }

    #[test]
    fn refused_credentials_stop_the_poll_but_not_the_sweeps() {
        let v = SessionEnd {
            auth_failure: true,
            ..ended()
        }
        .verdict();
        assert!(v.sweep);
        assert!(!v.poll);
    }

    #[test]
    fn crashes_loops_and_expired_logins_stop_both() {
        for end in [
            SessionEnd {
                rapid_crash: true,
                ..ended()
            },
            SessionEnd {
                reconnect_loop: true,
                ..ended()
            },
            SessionEnd {
                expired_credentials: true,
                ..ended()
            },
            SessionEnd {
                server_closed: true,
                ..ended()
            },
        ] {
            let v = end.verdict();
            assert!(!v.sweep && !v.poll, "{end:?}");
        }
    }

    #[test]
    fn test_default_config() {
        let config = RetryConfig::default();
        assert_eq!(config.max_attempts, DEFAULT_MAX_ATTEMPTS);
        assert_eq!(config.initial_delay_ms, DEFAULT_INITIAL_DELAY_MS);
        assert!(config.enabled);
    }

    #[test]
    fn test_no_retry_config() {
        let config = RetryConfig::no_retry();
        assert_eq!(config.max_attempts, 0);
        assert!(!config.enabled);
        assert!(!config.should_retry(0));
    }

    #[test]
    fn test_delay_calculation() {
        let config = RetryConfig::new()
            .with_initial_delay_ms(1000)
            .with_backoff_multiplier(2.0)
            .with_max_delay_ms(10_000);

        // First retry: 1000ms
        assert_eq!(config.delay_for_attempt(0), Some(Duration::from_secs(1)));
        // Second retry: 2000ms
        assert_eq!(config.delay_for_attempt(1), Some(Duration::from_secs(2)));
        // Third retry: 4000ms
        assert_eq!(config.delay_for_attempt(2), Some(Duration::from_secs(4)));
    }

    #[test]
    fn test_delay_capping() {
        let config = RetryConfig::new()
            .with_initial_delay_ms(5000)
            .with_backoff_multiplier(3.0)
            .with_max_delay_ms(10_000)
            .with_max_attempts(5);

        // First retry: 5000ms
        assert_eq!(config.delay_for_attempt(0), Some(Duration::from_secs(5)));
        // Second retry: would be 15000ms, capped to 10000ms
        assert_eq!(config.delay_for_attempt(1), Some(Duration::from_secs(10)));
    }

    #[test]
    fn test_retry_state() {
        let config = RetryConfig::new().with_max_attempts(2);
        let mut state = RetryState::new(config);

        assert_eq!(state.current_attempt(), 0);
        assert_eq!(state.attempt_number(), 1);
        assert!(state.should_retry());

        // First failure
        assert!(state.record_failure("Connection refused"));
        assert_eq!(state.current_attempt(), 1);
        assert!(state.should_retry());

        // Second failure
        assert!(!state.record_failure("Timeout"));
        assert_eq!(state.current_attempt(), 2);
        assert!(!state.should_retry());
    }

    #[test]
    fn test_retry_state_reset() {
        let mut state = RetryState::with_defaults();
        state.record_failure("Error 1");
        state.record_failure("Error 2");

        state.reset();
        assert_eq!(state.current_attempt(), 0);
        assert!(state.last_error().is_none());
    }
}
