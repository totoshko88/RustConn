//! Dynamic folder model for script-generated connections.
//!
//! A dynamic folder executes a user-defined script that returns a JSON array
//! of connection definitions. The connections are read-only and refreshed
//! on demand or at a configurable interval.

use std::path::PathBuf;
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// A dynamic folder configuration attached to a [`super::ConnectionGroup`].
///
/// When a group has a `DynamicFolderConfig`, its child connections are generated
/// by executing `script` and parsing the JSON output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DynamicFolderConfig {
    /// Shell script or command to execute (run via `sh -c`)
    pub script: String,

    /// Optional working directory for the script
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub working_directory: Option<PathBuf>,

    /// Auto-refresh interval in seconds (None = manual only)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_interval_secs: Option<u64>,

    /// Maximum time to wait for the script to complete
    #[serde(default = "DynamicFolderConfig::default_timeout_secs")]
    pub timeout_secs: u64,

    /// Timestamp of the last successful refresh
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_refreshed_at: Option<DateTime<Utc>>,

    /// Error message from the last failed refresh (cleared on success)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,

    /// List the guests of a Proxmox VE host instead of running `script`.
    ///
    /// When set, a refresh runs the Proxmox discovery over SSH with the
    /// folder's credentials and `script` is not used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxmox: Option<ProxmoxSource>,

    /// The ordinary connections a refresh made from `standalone` entries.
    ///
    /// A later refresh removes those whose entry is gone; the others are left
    /// as the user edited them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub standalone_connections: Vec<uuid::Uuid>,
}

/// The Proxmox VE host a dynamic folder lists the guests of.
///
/// The key or password comes from the folder the configuration belongs to,
/// so it is entered once and reaches both the discovery and every guest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProxmoxSource {
    /// Host name or address of a node of the cluster
    pub host: String,

    /// SSH port of the host
    #[serde(default = "ProxmoxSource::default_port")]
    pub port: u16,

    /// SSH user; `pct` and `qm` need `root`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,

    /// Whether a VM the host reaches over SSH is opened through the host as
    /// jump host. When off, such a VM is only tried directly from this
    /// computer.
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub ssh_through_host: bool,

    /// Whether a VM with no SSH route falls back to its serial console
    /// (`qm terminal`). When off, its connection only says how to reach it.
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub serial_fallback: bool,
}

/// Helper for serde defaults.
const fn default_true() -> bool {
    true
}

/// `skip_serializing_if` helper: leaves the default (`true`) out of the file.
#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "signature fixed by serde's skip_serializing_if"
)]
const fn is_true(value: &bool) -> bool {
    *value
}

/// Why a Proxmox VE host or user cannot be used.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProxmoxSourceError {
    /// No host was given.
    #[error("The Proxmox host is empty")]
    EmptyHost,
    /// The field starts with "-", which ssh would read as an option.
    #[error("The Proxmox {0} must not start with \"-\"")]
    LeadingDash(&'static str),
    /// The field holds whitespace or a control character.
    #[error("The Proxmox {0} must not contain spaces or control characters")]
    BadCharacter(&'static str),
}

/// Checks one field that ends up in ssh's destination.
fn check_login_field(field: &'static str, value: &str) -> Result<(), ProxmoxSourceError> {
    if value.starts_with('-') {
        return Err(ProxmoxSourceError::LeadingDash(field));
    }
    if value.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(ProxmoxSourceError::BadCharacter(field));
    }
    Ok(())
}

impl ProxmoxSource {
    /// Checks that the host and the user can only be read as a destination.
    ///
    /// The source comes from the folder's config, which can be edited by hand
    /// or imported, so this runs before every refresh as well as where the
    /// user types it.
    ///
    /// # Errors
    ///
    /// Returns which field is wrong: an empty host, or a host or user that
    /// starts with "-" or holds whitespace or a control character.
    pub fn validate(&self) -> Result<(), ProxmoxSourceError> {
        if self.host.is_empty() {
            return Err(ProxmoxSourceError::EmptyHost);
        }
        check_login_field("host", &self.host)?;
        if let Some(user) = &self.username {
            check_login_field("user", user)?;
        }
        Ok(())
    }

    /// A source for `host` with the default port and routes.
    #[must_use]
    pub fn new(host: impl Into<String>, port: u16, username: Option<String>) -> Self {
        Self {
            host: host.into(),
            port,
            username,
            ssh_through_host: true,
            serial_fallback: true,
        }
    }

    /// The SSH port used when none is set.
    #[must_use]
    pub const fn default_port() -> u16 {
        22
    }
}

impl DynamicFolderConfig {
    /// Creates a new dynamic folder config with the given script
    #[must_use]
    pub fn new(script: String) -> Self {
        Self {
            script,
            working_directory: None,
            refresh_interval_secs: None,
            timeout_secs: Self::default_timeout_secs(),
            last_refreshed_at: None,
            last_error: None,
            proxmox: None,
            standalone_connections: Vec::new(),
        }
    }

    /// Takes from `existing` the state its refreshes keep, which no editor
    /// shows: the last run, its error and the standalone connections it
    /// tracks. A folder saved from the editor without the last one never
    /// removes a standalone connection whose entry has gone.
    pub fn keep_refresh_state(&mut self, existing: &Self) {
        self.last_refreshed_at = existing.last_refreshed_at;
        self.last_error.clone_from(&existing.last_error);
        self.standalone_connections
            .clone_from(&existing.standalone_connections);
    }

    /// Default script timeout: 30 seconds
    #[must_use]
    pub const fn default_timeout_secs() -> u64 {
        30
    }

    /// Returns the refresh interval as a `Duration`, if configured
    #[must_use]
    pub fn refresh_interval(&self) -> Option<Duration> {
        self.refresh_interval_secs.map(Duration::from_secs)
    }

    /// Returns the timeout as a `Duration`
    #[must_use]
    pub fn timeout(&self) -> Duration {
        Duration::from_secs(self.timeout_secs)
    }
}

/// A single connection entry returned by a dynamic folder script.
///
/// Scripts output a JSON array of these objects. Only `name` and `host`
/// are required; everything else has sensible defaults.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DynamicConnectionEntry {
    /// Connection display name (required)
    pub name: String,

    /// Hostname or IP address (required)
    pub host: String,

    /// Port number (defaults to protocol default)
    #[serde(default)]
    pub port: Option<u16>,

    /// Protocol: "ssh", "rdp", "vnc", "telnet", etc. (default: "ssh")
    #[serde(default = "DynamicConnectionEntry::default_protocol")]
    pub protocol: String,

    /// Username for authentication
    #[serde(default)]
    pub username: Option<String>,

    /// Sub-group path within the dynamic folder (e.g. "web-servers/production")
    #[serde(default)]
    pub group: Option<String>,

    /// Tags for filtering
    #[serde(default)]
    pub tags: Vec<String>,

    /// Optional description
    #[serde(default)]
    pub description: Option<String>,

    /// Full protocol-specific configuration, in the native RustConn
    /// [`ProtocolConfig`](super::ProtocolConfig) shape (issue
    /// [#410](https://github.com/totoshko88/RustConn/issues/410)).
    ///
    /// When present it is the base configuration the generated connection is
    /// built from, so a script can set anything the connection editor can — an
    /// SSH `startup_command` (e.g. `tmux new-session -A -s my-session`), an
    /// `auth_method`, RDP display options, and so on — instead of being limited
    /// to host/port/username. The JSON is the same tagged shape the config file
    /// uses, e.g. `{"type": "Ssh", "startup_command": "...", "auth_method":
    /// "agent"}`.
    ///
    /// When absent (the default, and every entry written before this field
    /// existed), the connection is built from the protocol defaults exactly as
    /// before. When present, its tag decides the protocol; the `protocol`
    /// string is then only used to warn on a mismatch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocol_config: Option<super::ProtocolConfig>,

    /// Take the password (and, for SSH, the key) from the dynamic folder
    /// instead of leaving the connection without credentials.
    ///
    /// Off by default, so every entry written before this field existed is
    /// built as before. When on, the connection's password source is
    /// `Inherit` and an SSH key source left at its default becomes `Inherit`,
    /// so credentials set once on the folder reach every generated connection.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub inherit_credentials: bool,

    /// Icon of the generated connection, as in the connection editor's
    /// **Icon** field: an icon name such as `computer-symbolic` or an emoji.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,

    /// Icon of the sub-folder the entry lands in (the last segment of its
    /// `group` path). A sub-folder that already has an icon keeps it, so one
    /// the user picked is never overwritten.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_icon: Option<String>,
    /// Whether the connection is listed in the Jump Host pickers. Unset keeps
    /// the default (listed); a script whose connections are no gateway (a
    /// guest console, say) sets `false`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offer_as_jump_host: Option<bool>,

    /// A stable identity for the entry, such as a guest id. When set, the
    /// connection's id comes from it (and the folder) instead of from the
    /// name, host and protocol, so a connection whose address or name changes
    /// between refreshes is still the same connection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stable_id: Option<String>,

    /// The `name` of another entry in the same output to use as this SSH
    /// connection's jump host. Resolved to that entry's connection on each
    /// refresh; a name no entry has is ignored with a warning.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jump_host: Option<String>,

    /// Automation of the connection (expect rules and the rest of the
    /// editor's **Automation** tab), in the native
    /// [`AutomationConfig`](super::AutomationConfig) shape.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub automation: Option<super::AutomationConfig>,

    /// Make an ordinary connection instead of a generated one.
    ///
    /// The first refresh that lists the entry creates the connection; later
    /// ones leave it as the user edits it (startup command, credentials,
    /// automation and the rest) and remove it once the entry is no longer
    /// listed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub standalone: bool,
}

impl DynamicConnectionEntry {
    fn default_protocol() -> String {
        "ssh".to_string()
    }
}

/// Result of executing a dynamic folder script
#[derive(Debug, Clone)]
pub struct DynamicFolderResult {
    /// Successfully parsed connection entries
    pub entries: Vec<DynamicConnectionEntry>,

    /// Warnings encountered during parsing (non-fatal)
    pub warnings: Vec<String>,

    /// Execution duration
    pub duration: Duration,

    /// Whether the source could not say which standalone entries are gone
    /// (a Proxmox host whose node list could not be read): the refresh then
    /// keeps the standalone connections it made before instead of deleting
    /// the ones missing from `entries`.
    pub keep_unlisted_standalone: bool,
}

#[cfg(test)]
mod tests {
    use super::{DynamicFolderConfig, ProxmoxSource, ProxmoxSourceError};

    /// Edit Group builds a fresh config on Save; the standalone connections a
    /// refresh tracks must survive it, or the folder forgets to remove them.
    #[test]
    fn a_saved_folder_keeps_its_refresh_state() {
        let mut existing = DynamicFolderConfig::new("old".into());
        existing.last_refreshed_at = Some(chrono::Utc::now());
        existing.last_error = Some("failed".into());
        existing.standalone_connections = vec![uuid::Uuid::new_v4()];
        let mut edited = DynamicFolderConfig::new("new".into());
        edited.keep_refresh_state(&existing);
        assert_eq!(edited.last_refreshed_at, existing.last_refreshed_at);
        assert_eq!(edited.last_error, existing.last_error);
        assert_eq!(
            edited.standalone_connections,
            existing.standalone_connections
        );
        assert_eq!(edited.script, "new");
    }

    #[test]
    fn a_proxmox_host_or_user_cannot_pass_for_an_ssh_option() {
        let source =
            |host: &str, user: Option<&str>| ProxmoxSource::new(host, 22, user.map(str::to_string));
        assert_eq!(source("pve.lan", Some("root")).validate(), Ok(()));
        assert_eq!(source("192.0.2.10", None).validate(), Ok(()));
        assert_eq!(
            source("", Some("root")).validate(),
            Err(ProxmoxSourceError::EmptyHost)
        );
        assert_eq!(
            source("-oProxyCommand=x", Some("root")).validate(),
            Err(ProxmoxSourceError::LeadingDash("host"))
        );
        assert_eq!(
            source("pve.lan", Some("-lroot")).validate(),
            Err(ProxmoxSourceError::LeadingDash("user"))
        );
        assert_eq!(
            source("pve.lan\n-o", Some("root")).validate(),
            Err(ProxmoxSourceError::BadCharacter("host"))
        );
        assert_eq!(
            source("pve.lan", Some("root user")).validate(),
            Err(ProxmoxSourceError::BadCharacter("user"))
        );
    }
}
