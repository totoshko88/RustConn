//! Connection group model for hierarchical organization.

use std::path::PathBuf;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{Environment, PasswordSource, SshAuthMethod};
use crate::sync::SyncMode;

/// A hierarchical group for organizing connections
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectionGroup {
    /// Unique identifier for the group
    pub id: Uuid,
    /// Human-readable name for the group
    pub name: String,
    /// Parent group ID (None for root-level groups)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<Uuid>,
    /// Whether the group is expanded in the UI
    #[serde(default)]
    pub expanded: bool,
    /// Timestamp when the group was created
    pub created_at: DateTime<Utc>,
    /// Timestamp when the group's synced content was last modified.
    ///
    /// Drives Simple Sync conflict resolution (newer wins). Groups loaded from
    /// configurations written before this field existed deserialize to the Unix
    /// epoch (see [`group_updated_at_default`]), so any genuine later edit wins
    /// the merge while two un-edited copies tie and never overwrite each other.
    #[serde(default = "group_updated_at_default")]
    pub updated_at: DateTime<Utc>,
    /// Sort order for manual ordering (lower values appear first)
    #[serde(default)]
    pub sort_order: i32,
    /// Username for inheritance
    #[serde(skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    /// Domain for inheritance
    #[serde(skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
    /// Password source and config for inheritance
    #[serde(skip_serializing_if = "Option::is_none")]
    pub password_source: Option<PasswordSource>,
    /// Per-group KeePass (`.kdbx`) database override for inheritance by child
    /// connections (LOCAL-ONLY, not synced — issue
    /// [#411](https://github.com/totoshko88/RustConn/issues/411)).
    ///
    /// A connection with no `kdbx_path_override` of its own walks its group
    /// chain and uses the nearest group that sets this, before falling back to
    /// the global database in Settings → Secrets. Set it on a top-level
    /// "Corporate" group and every connection beneath it reads from that
    /// database. `None` (the default) means the group adds no override and
    /// inheritance continues to its parent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kdbx_path_override: Option<PathBuf>,
    /// Secret backend for this group's Vault credential and, by inheritance,
    /// for every connection and subgroup beneath it that names none.
    /// `None` (the default) adds no choice and inheritance continues to the
    /// parent, then to Settings → Secrets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret_backend: Option<uuid::Uuid>,
    /// The "Use a Different Backend" switch is off: `secret_backend` is kept
    /// but not used, and the backend comes from the parent chain.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub secret_backend_off: bool,
    /// Environment label for this group and, by inheritance, for every
    /// connection and subgroup beneath it that sets none. `Inherit` (the
    /// default, not written to the file) continues to the parent group.
    #[serde(default, skip_serializing_if = "Environment::is_inherit")]
    pub environment: Environment,
    /// Optional description/notes for the group
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Custom icon for the group (emoji/unicode character or GTK icon name)
    ///
    /// When `None`, the default folder icon is used.
    /// Examples: `"🇺🇦"`, `"🏢"`, `"starred-symbolic"`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// SSH authentication method for inheritance by child connections
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh_auth_method: Option<SshAuthMethod>,
    /// SSH key path for inheritance (LOCAL-ONLY, not synced)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh_key_path: Option<PathBuf>,
    /// SSH ProxyJump for inheritance
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh_proxy_jump: Option<String>,
    /// ID of an SSH connection to use as jump host for all connections in this group.
    /// Takes precedence over `ssh_proxy_jump` text field. (LOCAL-ONLY, not synced)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh_jump_host_id: Option<Uuid>,
    /// Saved jump hosts to try, in order, when `ssh_jump_host_id` is
    /// unreachable. Inherited together with it. (LOCAL-ONLY, not synced)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ssh_fallback_jump_host_ids: Vec<Uuid>,
    /// SSH agent socket override for inheritance (LOCAL-ONLY)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh_agent_socket: Option<String>,
    /// Whether the SSH connections in this group are offered in Jump Host
    /// pickers (issue #465).
    ///
    /// `None` (the default) inherits from the parent group; at the top of the
    /// chain that means "offer". The nearest group with `Some(_)` decides, so a
    /// "Bastions" subgroup set to `Some(true)` stays listed inside a group set
    /// to `Some(false)`. A connection's own `offer_as_jump_host = false` still
    /// hides it whatever its groups say. Synced: it describes the inventory,
    /// not this device.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offer_as_jump_host: Option<bool>,
    /// Cloud Sync mode for this group (None, Master, or Import).
    #[serde(default)]
    pub sync_mode: SyncMode,
    /// Dynamic folder configuration (script-generated connections).
    /// When set, this group's connections are generated by executing the script.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dynamic_folder: Option<super::DynamicFolderConfig>,
    /// Filename in the sync directory (e.g., `"production-servers.rcn"`).
    /// Fixed at first export and never changes even if the group is renamed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync_file: Option<String>,
    /// Timestamp of the last successful sync operation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_synced_at: Option<DateTime<Utc>>,
    /// Expect rules for inheritance by child connections.
    /// Connections with empty `automation.expect_rules` inherit from their group chain.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub expect_rules: Vec<crate::automation::ExpectRule>,
    /// Post-login scripts for inheritance by child connections.
    /// Connections with empty `automation.post_login_scripts` inherit from their group chain.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub post_login_scripts: Vec<String>,
    /// `.rsc` script ids for inheritance by child connections.
    /// Connections with empty `automation.auto_scripts` inherit from their group chain.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub auto_scripts: Vec<String>,
    /// Expected text of the username prompt, for inheritance by child connections.
    /// Connections without their own `automation.username_prompt` inherit from
    /// their group chain (issue #254).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username_prompt: Option<String>,
    /// Expected text of the password prompt, for inheritance by child connections.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password_prompt: Option<String>,
    /// How many seconds auto-login waits for a prompt, for inheritance.
    ///
    /// Connections without their own `automation.login_timeout_secs` inherit
    /// from their group chain. `None` means "inherit further up or use the
    /// default (10 s)".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login_timeout_secs: Option<u32>,
    /// The id this group has on the Group Sync Master it was imported from.
    ///
    /// Set only on groups inside a Group Sync Import tree. Import matches a
    /// remote group on it first, so a group renamed or moved on the Master is
    /// renamed or moved here in place. It is a reference, not an identity: the
    /// group keeps an `id` of its own, because the Master's group can exist on
    /// the same device (a Master importing its own file, or a Simple Sync peer)
    /// and two entities must never share one `id`. Absent in files written
    /// before 0.23, which load with `None` and are linked on the next sync.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync_origin_id: Option<Uuid>,
    /// Terminal colour override for every connection in this group (issue #649).
    ///
    /// A connection's own `theme_override` wins field by field; see
    /// [`crate::connection::theme_inheritance::resolve_theme_override`]. `None`
    /// means "inherit from the parent group or use the global theme".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme_override: Option<super::ConnectionThemeOverride>,
}

/// Default `updated_at` for groups written before edit-tracking existed.
///
/// Returns the Unix epoch so a genuine later edit (which bumps `updated_at` to
/// "now") always wins the Simple Sync merge, while two un-edited legacy copies
/// on different devices tie and never spuriously overwrite each other.
fn group_updated_at_default() -> DateTime<Utc> {
    // 0 is always a valid timestamp; the fallback is unreachable in practice.
    DateTime::from_timestamp(0, 0).unwrap_or_else(Utc::now)
}

impl ConnectionGroup {
    /// Creates a new root-level group
    #[must_use]
    pub fn new(name: String) -> Self {
        let now = Utc::now();
        Self {
            id: Uuid::new_v4(),
            name,
            parent_id: None,
            expanded: true,
            created_at: now,
            updated_at: now,
            sort_order: 0,
            username: None,
            domain: None,
            password_source: None,
            kdbx_path_override: None,
            secret_backend: None,
            secret_backend_off: false,
            environment: Environment::Inherit,
            description: None,
            icon: None,
            ssh_auth_method: None,
            ssh_key_path: None,
            ssh_proxy_jump: None,
            ssh_jump_host_id: None,
            ssh_fallback_jump_host_ids: Vec::new(),
            ssh_agent_socket: None,
            offer_as_jump_host: None,
            sync_mode: SyncMode::None,
            dynamic_folder: None,
            sync_file: None,
            last_synced_at: None,
            expect_rules: Vec::new(),
            post_login_scripts: Vec::new(),
            auto_scripts: Vec::new(),
            username_prompt: None,
            password_prompt: None,
            login_timeout_secs: None,
            sync_origin_id: None,
            theme_override: None,
        }
    }

    /// Creates a new group with a parent
    #[must_use]
    pub fn with_parent(name: String, parent_id: Uuid) -> Self {
        let now = Utc::now();
        Self {
            id: Uuid::new_v4(),
            name,
            parent_id: Some(parent_id),
            expanded: true,
            created_at: now,
            updated_at: now,
            sort_order: 0,
            username: None,
            domain: None,
            password_source: None,
            kdbx_path_override: None,
            secret_backend: None,
            secret_backend_off: false,
            environment: Environment::Inherit,
            description: None,
            icon: None,
            ssh_auth_method: None,
            ssh_key_path: None,
            ssh_proxy_jump: None,
            ssh_jump_host_id: None,
            ssh_fallback_jump_host_ids: Vec::new(),
            ssh_agent_socket: None,
            offer_as_jump_host: None,
            sync_mode: SyncMode::None,
            dynamic_folder: None,
            sync_file: None,
            last_synced_at: None,
            expect_rules: Vec::new(),
            post_login_scripts: Vec::new(),
            auto_scripts: Vec::new(),
            username_prompt: None,
            password_prompt: None,
            login_timeout_secs: None,
            sync_origin_id: None,
            theme_override: None,
        }
    }

    /// Returns true if this is a root-level group
    #[must_use]
    pub const fn is_root(&self) -> bool {
        self.parent_id.is_none()
    }

    /// Updates the `updated_at` timestamp to now.
    ///
    /// Call this on genuine user edits to a group's synced content so Simple
    /// Sync propagates the change. Do not call it for sync bookkeeping (e.g.
    /// `last_synced_at`) — that would churn the merge clock.
    pub fn touch(&mut self) {
        self.updated_at = Utc::now();
    }
}

/// Collects all descendant group IDs from a slice, starting from `root_id`.
///
/// Uses BFS with a parent→children index for O(n) traversal.
/// The returned vector includes `root_id` as the first element.
#[must_use]
pub fn collect_descendant_group_ids(root_id: Uuid, groups: &[ConnectionGroup]) -> Vec<Uuid> {
    use std::collections::HashMap;

    let mut children_index: HashMap<Uuid, Vec<Uuid>> = HashMap::new();
    for group in groups {
        if let Some(parent) = group.parent_id {
            children_index.entry(parent).or_default().push(group.id);
        }
    }

    let mut result = vec![root_id];
    let mut i = 0;
    while i < result.len() {
        let current = result[i];
        if let Some(children) = children_index.get(&current) {
            for &child_id in children {
                if !result.contains(&child_id) {
                    result.push(child_id);
                }
            }
        }
        i += 1;
    }

    result
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A group stored before the group-level Jump Host switch (issue #465) has
    /// no key and inherits, so nothing changes for existing configurations.
    #[test]
    fn a_stored_group_without_the_jump_host_key_inherits() {
        let group = ConnectionGroup::new("Prod".to_string());
        let mut value = serde_json::to_value(&group).expect("serialise");
        value
            .as_object_mut()
            .expect("a group serialises to an object")
            .remove("offer_as_jump_host");
        let restored: ConnectionGroup = serde_json::from_value(value).expect("legacy JSON parses");
        assert_eq!(restored.offer_as_jump_host, None);
    }

    /// "Inherit" stays out of the file; an explicit choice is written and read back.
    #[test]
    fn the_group_jump_host_choice_is_written_only_when_set() {
        let mut group = ConnectionGroup::new("Prod".to_string());
        let inherit = serde_json::to_string(&group).expect("serialise");
        assert!(
            !inherit.contains("offer_as_jump_host"),
            "default leaked into {inherit}"
        );
        for choice in [false, true] {
            group.offer_as_jump_host = Some(choice);
            let json = serde_json::to_string(&group).expect("serialise");
            assert!(
                json.contains(&format!("\"offer_as_jump_host\":{choice}")),
                "{json}"
            );
            let restored: ConnectionGroup = serde_json::from_str(&json).expect("round trip");
            assert_eq!(restored.offer_as_jump_host, Some(choice));
        }
    }
}
