//! Type definitions and utilities for the main window
//!
//! # Type Aliases
//!
//! This module defines shared type aliases used throughout the GUI crate.
//! These aliases use `Rc` (Reference Counted) instead of `Arc` (Atomic Reference Counted)
//! because GTK4 is single-threaded and all GUI operations happen on the main thread.
//!
//! Using `Rc` provides:
//! - Lower overhead (no atomic operations)
//! - Simpler debugging (no Send/Sync bounds)
//! - Explicit single-thread semantics matching GTK's model
//!
//! For interior mutability, `RefCell` is used instead of `Mutex` for the same reasons.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use uuid::Uuid;

use crate::activity_coordinator::ActivityCoordinator;
use crate::monitoring::MonitoringCoordinator;
use crate::sidebar::ConnectionSidebar;
use crate::split_view::SplitViewBridge;
use crate::state::SharedAppState;
use crate::terminal::TerminalNotebook;

/// Maximum number of quick connect history entries to keep (LIFO)
const QUICK_CONNECT_HISTORY_MAX: usize = 15;

/// A quick connect history entry, mirrored to `AppSettings::quick_connect_history`
/// so the "Recent" list survives a restart. Holds no secrets — see
/// [`QuickConnectHistoryItem`](rustconn_core::config::QuickConnectHistoryItem).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuickConnectHistoryEntry {
    /// Protocol index: 0=SSH, 1=RDP, 2=VNC, 3=Telnet
    pub protocol_index: u32,
    /// Protocol display name
    pub protocol_name: String,
    /// Host or IP
    pub host: String,
    /// Port number
    pub port: u16,
    /// Username (if any)
    pub username: Option<String>,
}

impl QuickConnectHistoryEntry {
    /// Creates a new quick connect history entry
    #[must_use]
    pub fn new(protocol_index: u32, host: String, port: u16, username: Option<String>) -> Self {
        let protocol_name = match protocol_index {
            0 => "SSH".to_string(),
            1 => "RDP".to_string(),
            2 => "VNC".to_string(),
            3 => "Telnet".to_string(),
            _ => "SSH".to_string(),
        };
        Self {
            protocol_index,
            protocol_name,
            host,
            port,
            username,
        }
    }

    /// Returns a display string for the history entry
    #[must_use]
    pub fn display_string(&self) -> String {
        let user_part = self
            .username
            .as_ref()
            .map_or(String::new(), |u| format!("{u}@"));
        let default_port = match self.protocol_index {
            0 => 22,   // SSH
            1 => 3389, // RDP
            2 => 5900, // VNC
            3 => 23,   // Telnet
            _ => 0,
        };
        if self.port == default_port {
            format!("{} — {user_part}{}", self.protocol_name, self.host)
        } else {
            format!(
                "{} — {user_part}{}:{}",
                self.protocol_name, self.host, self.port
            )
        }
    }
}

/// Shared Quick Connect history (max 15 entries, LIFO, persisted in settings)
pub type SharedQuickConnectHistory = Rc<RefCell<Vec<QuickConnectHistoryEntry>>>;

impl QuickConnectHistoryEntry {
    /// Converts a persisted `QuickConnectHistoryItem` into a runtime entry
    #[must_use]
    pub fn from_persisted(item: &rustconn_core::config::QuickConnectHistoryItem) -> Self {
        let protocol_index = match item.protocol.as_str() {
            "RDP" => 1,
            "VNC" => 2,
            "Telnet" => 3,
            _ => 0, // SSH default
        };
        Self {
            protocol_index,
            protocol_name: item.protocol.clone(),
            host: item.host.clone(),
            port: item.port,
            username: item.username.clone(),
        }
    }

    /// Converts a runtime entry into a persistable `QuickConnectHistoryItem`
    #[must_use]
    pub fn to_persisted(&self) -> rustconn_core::config::QuickConnectHistoryItem {
        rustconn_core::config::QuickConnectHistoryItem {
            protocol: self.protocol_name.clone(),
            host: self.host.clone(),
            port: self.port,
            username: self.username.clone(),
        }
    }
}

/// Adds an entry to the quick connect history (LIFO, deduplicates, max 15)
pub fn add_to_quick_connect_history(
    history: &SharedQuickConnectHistory,
    entry: QuickConnectHistoryEntry,
) {
    let mut hist = history.borrow_mut();
    // Remove duplicate if exists
    hist.retain(|e| e != &entry);
    // Insert at front (most recent first)
    hist.insert(0, entry);
    // Trim to max
    hist.truncate(QUICK_CONNECT_HISTORY_MAX);
}

/// Loads Quick Connect history from `AppState`'s persisted settings
pub fn load_quick_connect_history(state: &SharedAppState) -> SharedQuickConnectHistory {
    let entries: Vec<QuickConnectHistoryEntry> = state
        .try_borrow()
        .ok()
        .map(|s| {
            s.settings()
                .quick_connect_history
                .iter()
                .map(QuickConnectHistoryEntry::from_persisted)
                .collect()
        })
        .unwrap_or_default();
    Rc::new(RefCell::new(entries))
}

/// Persists the current Quick Connect history into `AppState` settings.
///
/// Logs a warning if saving fails — the runtime history is preserved either way.
pub fn persist_quick_connect_history(history: &SharedQuickConnectHistory, state: &SharedAppState) {
    let items: Vec<rustconn_core::config::QuickConnectHistoryItem> = history
        .borrow()
        .iter()
        .map(QuickConnectHistoryEntry::to_persisted)
        .collect();

    if let Ok(mut state_mut) = state.try_borrow_mut() {
        state_mut.settings_mut().quick_connect_history = items;
        if let Err(e) = state_mut.save_settings() {
            tracing::warn!("Failed to persist Quick Connect history: {e}");
        }
    } else {
        tracing::warn!("Could not borrow AppState mutably to persist Quick Connect history");
    }
}

/// A Quick Connect session and the endpoint it was started for.
struct QuickSession {
    session_id: Uuid,
    protocol: rustconn_core::models::ProtocolType,
    host: String,
    port: u16,
}

thread_local! {
    /// Quick Connect sessions by endpoint, so a link to the same protocol,
    /// host and port focuses the open tab instead of starting a second client
    /// (issue #487). The notebook does not keep a session's port, which is why
    /// this list exists. An entry whose session has closed goes at the next
    /// lookup.
    static QUICK_SESSIONS: RefCell<Vec<QuickSession>> = const { RefCell::new(Vec::new()) };
}

/// Remembers the endpoint a Quick Connect session was started for.
pub fn record_quick_session(
    session_id: Uuid,
    protocol: rustconn_core::models::ProtocolType,
    host: &str,
    port: u16,
) {
    QUICK_SESSIONS.with_borrow_mut(|sessions| {
        sessions.push(QuickSession {
            session_id,
            protocol,
            host: host.to_owned(),
            port,
        });
    });
}

/// Forgets the Quick Connect sessions for which `exists` is false.
pub fn forget_closed_quick_sessions(exists: impl Fn(Uuid) -> bool) {
    QUICK_SESSIONS.with_borrow_mut(|sessions| {
        sessions.retain(|session| exists(session.session_id));
    });
}

/// Whether `session_id` is a Quick Connect session started for the protocol,
/// host and port `link` names.
pub fn quick_session_is_for(
    session_id: Uuid,
    link: &rustconn_core::connection_link::ConnectionLink,
) -> bool {
    QUICK_SESSIONS.with_borrow(|sessions| {
        sessions.iter().any(|session| {
            session.session_id == session_id
                && link.is_for(session.protocol, &session.host, session.port)
        })
    })
}

/// Shared sidebar type
///
/// Uses `Rc` because GTK is single-threaded; no need for `Arc`.
pub type SharedSidebar = Rc<ConnectionSidebar>;

/// Shared terminal notebook type
///
/// Uses `Rc` because GTK is single-threaded; no need for `Arc`.
pub type SharedNotebook = Rc<TerminalNotebook>;

/// Shared split view type (uses new SplitViewBridge implementation)
///
/// Uses `Rc` because GTK is single-threaded; no need for `Arc`.
pub type SharedSplitView = Rc<SplitViewBridge>;

/// Map of session IDs to their split view bridges
///
/// Each session that has been split gets its own independent `SplitViewBridge`.
/// Uses `Rc<RefCell<_>>` for single-threaded interior mutability.
///
/// Each tab maintains its own independent split layout
pub type SessionSplitBridges = Rc<RefCell<HashMap<Uuid, Rc<SplitViewBridge>>>>;

/// Shared monitoring coordinator type
///
/// Uses `Rc` because GTK is single-threaded; no need for `Arc`.
pub type SharedMonitoring = Rc<MonitoringCoordinator>;

/// Shared activity coordinator type for terminal activity/silence detection
///
/// Uses `Rc` because GTK is single-threaded; no need for `Arc`.
pub type SharedActivityCoordinator = Rc<ActivityCoordinator>;

/// Cloneable one-shot notification for the exact session a start creates.
///
/// Clones share one callback. Completion takes the callback out of the
/// `RefCell` before invoking it, so the callback may safely re-enter through a
/// clone. Only the first completion is observed.
#[derive(Clone)]
pub struct SessionStartObserver {
    callback: Rc<RefCell<Option<Box<dyn FnOnce(Uuid)>>>>,
}

impl SessionStartObserver {
    /// Creates an observer that invokes `callback` at most once.
    pub fn new<F>(callback: F) -> Self
    where
        F: FnOnce(Uuid) + 'static,
    {
        Self {
            callback: Rc::new(RefCell::new(Some(Box::new(callback)))),
        }
    }

    /// Completes the observer with the exact UUID of the created session.
    pub fn complete(&self, session_id: Uuid) {
        let callback = self.callback.borrow_mut().take();
        if let Some(callback) = callback {
            callback(session_id);
        }
    }
}

/// Result of starting a connection
///
/// Distinguishes between a synchronously started session, an asynchronous
/// connection attempt (e.g. port check in progress), and a real failure.
/// This prevents the sidebar from flashing "failed" when a port check is
/// still running in the background.
pub enum ConnectionStartResult {
    /// Session was created synchronously — contains the session UUID.
    Started(Uuid),
    /// Connection is being established asynchronously (e.g. port check).
    /// The caller should keep the "connecting" status and not set "failed".
    Pending,
    /// Connection failed to start.
    Failed,
}

/// Returns the protocol string for a connection, including provider info for ZeroTrust
///
/// For ZeroTrust connections, returns "zerotrust:provider" format to enable
/// provider-specific icons in the sidebar.
///
/// Uses the provider enum to determine the provider type for icon display.
#[must_use]
pub fn get_protocol_string(config: &rustconn_core::ProtocolConfig) -> String {
    match config {
        rustconn_core::ProtocolConfig::Ssh(_) => "ssh".to_string(),
        rustconn_core::ProtocolConfig::Rdp(_) => "rdp".to_string(),
        rustconn_core::ProtocolConfig::Vnc(_) => "vnc".to_string(),
        rustconn_core::ProtocolConfig::Spice(_) => "spice".to_string(),
        rustconn_core::ProtocolConfig::Telnet(_) => "telnet".to_string(),
        rustconn_core::ProtocolConfig::WinRm(_) => "winrm".to_string(),
        rustconn_core::ProtocolConfig::Serial(_) => "serial".to_string(),
        rustconn_core::ProtocolConfig::Sftp(_) => "sftp".to_string(),
        rustconn_core::ProtocolConfig::Kubernetes(_) => "kubernetes".to_string(),
        rustconn_core::ProtocolConfig::Mosh(_) => "mosh".to_string(),
        rustconn_core::ProtocolConfig::Web(_) => "web".to_string(),
        rustconn_core::ProtocolConfig::ZeroTrust(zt) => {
            // Use provider enum to determine the provider type
            let provider = match zt.provider {
                rustconn_core::models::ZeroTrustProvider::AwsSsm => "aws",
                rustconn_core::models::ZeroTrustProvider::GcpIap => "gcloud",
                rustconn_core::models::ZeroTrustProvider::AzureBastion => "azure",
                rustconn_core::models::ZeroTrustProvider::AzureSsh => "azure_ssh",
                rustconn_core::models::ZeroTrustProvider::OciBastion => "oci",
                rustconn_core::models::ZeroTrustProvider::CloudflareAccess => "cloudflare",
                rustconn_core::models::ZeroTrustProvider::Teleport => "teleport",
                rustconn_core::models::ZeroTrustProvider::TailscaleSsh => "tailscale",
                rustconn_core::models::ZeroTrustProvider::Boundary => "boundary",
                rustconn_core::models::ZeroTrustProvider::HoopDev => "hoop",
                rustconn_core::models::ZeroTrustProvider::Generic => "generic",
            };
            format!("zerotrust:{provider}")
        }
    }
}

/// Whether `protocol` (as returned by [`get_protocol_string`]) matches any of
/// the `protocol:` / `protocols:` filter names, case-insensitively.
///
/// A name matches the protocol string exactly or as its family prefix, so
/// `zerotrust` matches `zerotrust:aws`, while `zerotrust:aws` still narrows to
/// one provider. Blank names (a trailing comma) match nothing.
#[must_use]
pub fn protocol_matches_filter(protocol: &str, filter_names: &[&str]) -> bool {
    let protocol = protocol.to_lowercase();
    filter_names.iter().any(|name| {
        let name = name.trim().to_lowercase();
        !name.is_empty()
            && (protocol == name
                || protocol
                    .strip_prefix(name.as_str())
                    .is_some_and(|rest| rest.starts_with(':')))
    })
}

#[cfg(test)]
mod quick_session_tests {
    use rustconn_core::models::ProtocolType;
    use uuid::Uuid;

    use super::{forget_closed_quick_sessions, quick_session_is_for, record_quick_session};

    /// A link names the Quick Connect session started for its endpoint, and
    /// an entry is gone once its session has closed.
    #[test]
    fn a_link_names_the_quick_session_of_its_endpoint_until_it_closes() {
        let link =
            rustconn_core::connection_link::parse("telnet://eve.lab:32769").expect("telnet link");
        let console = Uuid::new_v4();
        let other_port = Uuid::new_v4();
        record_quick_session(console, ProtocolType::Telnet, "EVE.lab", 32769);
        record_quick_session(other_port, ProtocolType::Telnet, "eve.lab", 32770);

        assert!(quick_session_is_for(console, &link));
        assert!(!quick_session_is_for(other_port, &link));
        assert!(!quick_session_is_for(Uuid::new_v4(), &link));

        forget_closed_quick_sessions(|id| id != console);
        assert!(!quick_session_is_for(console, &link));
    }
}

#[cfg(test)]
mod protocol_filter_tests {
    use super::protocol_matches_filter;

    #[test]
    fn exact_name_matches_case_insensitively() {
        assert!(protocol_matches_filter("ssh", &["SSH"]));
        assert!(protocol_matches_filter("kubernetes", &["Kubernetes"]));
        assert!(!protocol_matches_filter("ssh", &["rdp"]));
    }

    #[test]
    fn family_name_matches_every_zero_trust_provider() {
        assert!(protocol_matches_filter("zerotrust:aws", &["zerotrust"]));
        assert!(protocol_matches_filter(
            "zerotrust:azure_ssh",
            &["ZeroTrust"]
        ));
        assert!(protocol_matches_filter("zerotrust:aws", &["zerotrust:aws"]));
        assert!(!protocol_matches_filter(
            "zerotrust:aws",
            &["zerotrust:oci"]
        ));
    }

    #[test]
    fn prefix_without_separator_does_not_match() {
        assert!(!protocol_matches_filter("sftp", &["s"]));
        assert!(!protocol_matches_filter("zerotrust:aws", &["zero"]));
    }

    #[test]
    fn multi_list_is_or_and_ignores_blanks() {
        assert!(protocol_matches_filter("mosh", &["SSH", " MOSH "]));
        assert!(!protocol_matches_filter("vnc", &["", " "]));
    }
}

#[cfg(test)]
mod session_start_observer_tests {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    use uuid::Uuid;

    use super::SessionStartObserver;

    #[test]
    fn clones_complete_once_with_the_exact_uuid() {
        let expected = Uuid::from_u128(0x1234);
        let completed_ids = Rc::new(RefCell::new(Vec::new()));
        let completed_ids_for_callback = Rc::clone(&completed_ids);
        let observer = SessionStartObserver::new(move |id| {
            completed_ids_for_callback.borrow_mut().push(id);
        });

        observer.clone().complete(expected);
        observer.complete(Uuid::from_u128(0x5678));

        assert_eq!(&*completed_ids.borrow(), &[expected]);
    }

    #[test]
    fn callback_may_reenter_an_observer_clone() {
        let callback_ran = Rc::new(Cell::new(false));
        let observer_slot = Rc::new(RefCell::new(None::<SessionStartObserver>));
        let slot_for_callback = Rc::clone(&observer_slot);
        let ran_for_callback = Rc::clone(&callback_ran);
        let observer = SessionStartObserver::new(move |_| {
            ran_for_callback.set(true);
            if let Some(observer) = slot_for_callback.borrow().as_ref() {
                observer.complete(Uuid::from_u128(2));
            }
        });
        *observer_slot.borrow_mut() = Some(observer.clone());

        observer.complete(Uuid::from_u128(1));

        assert!(callback_ran.get());
    }
}
