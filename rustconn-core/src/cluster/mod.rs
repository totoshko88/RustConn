//! Cluster management for `RustConn`
//!
//! This module provides cluster functionality for managing multiple connections
//! as a group, including broadcast mode for sending input to all sessions simultaneously.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::config::ConfigManager;
use crate::config::merge::{SharedBase, shared_base};
use crate::error::ConfigResult;

/// Errors related to cluster operations
#[derive(Debug, Error)]
pub enum ClusterError {
    /// Cluster not found
    #[error("Cluster not found: {0}")]
    NotFound(Uuid),

    /// Cluster already exists
    #[error("Cluster already exists: {0}")]
    AlreadyExists(String),

    /// Invalid cluster configuration
    #[error("Invalid cluster configuration: {0}")]
    InvalidConfig(String),

    /// The auto-membership pattern is not a valid regular expression
    #[error("Invalid auto-membership pattern: {0}")]
    InvalidPattern(#[source] regex::Error),
}

/// A compiled cluster auto-membership rule.
///
/// The single definition of what an auto-membership pattern means, shared by
/// [`Cluster::resolve_members`], the GUI's live preview and its save-time
/// validation so the three cannot drift apart:
///
/// - surrounding whitespace is ignored, and a blank pattern is "no rule";
/// - the pattern is a [`regex`] crate expression, matched against the
///   connection's **name** and, separately, its **host** — either is enough;
/// - matching is **unanchored** (`web` matches `prod-web1`; use `^…$` to pin
///   it) and **case-sensitive** (prefix `(?i)` to ignore case), i.e. plain
///   `regex` semantics with nothing added.
#[derive(Debug, Clone)]
pub struct AutoMembership {
    re: regex::Regex,
}

impl AutoMembership {
    /// Compiles a pattern, returning `Ok(None)` when it is blank.
    ///
    /// # Errors
    /// Returns [`ClusterError::InvalidPattern`] when the trimmed pattern is not
    /// a valid regular expression.
    pub fn parse(pattern: &str) -> ClusterResult<Option<Self>> {
        let pattern = pattern.trim();
        if pattern.is_empty() {
            return Ok(None);
        }
        regex::Regex::new(pattern)
            .map(|re| Some(Self { re }))
            .map_err(ClusterError::InvalidPattern)
    }

    /// Returns `true` when the rule matches the connection name or host.
    #[must_use]
    pub fn matches(&self, name: &str, host: &str) -> bool {
        self.re.is_match(name) || self.re.is_match(host)
    }
}

/// Result type alias for cluster operations
pub type ClusterResult<T> = std::result::Result<T, ClusterError>;

/// A cluster of connections that can be managed together
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cluster {
    /// Unique identifier for this cluster
    pub id: Uuid,
    /// Display name for the cluster
    pub name: String,
    /// IDs of connections that belong to this cluster
    pub connection_ids: Vec<Uuid>,
    /// Whether broadcast mode is enabled by default
    pub broadcast_enabled: bool,
    /// Optional regular expression for automatic membership. When set, any
    /// connection whose name OR host matches is included in the cluster's
    /// resolved members in addition to the explicit `connection_ids` — so a rule
    /// like `^prod-web\d+` auto-collects every matching host for
    /// mass-connect/broadcast. `None` (the default) means explicit membership
    /// only. Read-widening: it never removes an explicit member and never
    /// mutates `connection_ids`. Matching semantics are [`AutoMembership`]'s.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_membership: Option<String>,
    /// When the cluster last changed; the newer edit wins when two processes
    /// edit the same cluster (see [`crate::config::merge`]).
    ///
    /// A file written before this field existed has none: the time it is read
    /// stands in, and the next save writes it. An older `RustConn` ignores the
    /// field and drops it on its next save, which is harmless.
    #[serde(default = "Utc::now")]
    pub updated_at: DateTime<Utc>,
}

impl Cluster {
    /// Marks the cluster as changed now.
    pub fn touch(&mut self) {
        self.updated_at = Utc::now();
    }

    /// Creates a new cluster with the given name
    #[must_use]
    pub fn new(name: String) -> Self {
        Self {
            id: Uuid::new_v4(),
            name,
            connection_ids: Vec::new(),
            broadcast_enabled: false,
            auto_membership: None,
            updated_at: Utc::now(),
        }
    }

    /// Creates a new cluster with specific ID (for deserialization)
    #[must_use]
    pub fn with_id(id: Uuid, name: String) -> Self {
        Self {
            id,
            name,
            connection_ids: Vec::new(),
            broadcast_enabled: false,
            auto_membership: None,
            updated_at: Utc::now(),
        }
    }

    /// Adds a connection to the cluster
    pub fn add_connection(&mut self, connection_id: Uuid) {
        if !self.connection_ids.contains(&connection_id) {
            self.connection_ids.push(connection_id);
            self.touch();
        }
    }

    /// Removes a connection from the cluster
    pub fn remove_connection(&mut self, connection_id: Uuid) {
        let before = self.connection_ids.len();
        self.connection_ids.retain(|id| *id != connection_id);
        if self.connection_ids.len() != before {
            self.touch();
        }
    }

    /// Returns true if the cluster contains the given connection
    #[must_use]
    pub fn contains_connection(&self, connection_id: Uuid) -> bool {
        self.connection_ids.contains(&connection_id)
    }

    /// Returns the number of connections in the cluster
    #[must_use]
    pub fn connection_count(&self) -> usize {
        self.connection_ids.len()
    }

    /// Returns true if the cluster has no connections
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.connection_ids.is_empty()
    }

    /// Resolves the cluster's effective membership: the explicit
    /// [`Self::connection_ids`] plus every connection whose name OR host matches
    /// the [`Self::auto_membership`] regex, de-duplicated and preserving order
    /// (explicit members first, then regex matches in `connections` order).
    ///
    /// This is **read-widening only** — it never mutates `connection_ids` and
    /// never drops an explicit member. An absent or invalid regex yields just the
    /// explicit members (an invalid pattern is logged and ignored rather than
    /// panicking, so a bad rule can never break a mass-connect). The regex is
    /// compiled once per call; matching follows [`AutoMembership`].
    ///
    /// Takes any iterator of borrowed connections, so a caller holding them in
    /// a map does not have to clone the whole list first.
    #[must_use]
    pub fn resolve_members<'a>(
        &self,
        connections: impl IntoIterator<Item = &'a crate::Connection>,
    ) -> Vec<Uuid> {
        let mut members = self.connection_ids.clone();

        let rule = match AutoMembership::parse(self.auto_membership.as_deref().unwrap_or("")) {
            Ok(Some(rule)) => rule,
            Ok(None) => return members,
            Err(e) => {
                tracing::warn!(
                    cluster = %self.name,
                    error = %e,
                    "cluster auto-membership regex is invalid; using explicit members only"
                );
                return members;
            }
        };

        let explicit: std::collections::HashSet<Uuid> =
            self.connection_ids.iter().copied().collect();
        for conn in connections {
            if explicit.contains(&conn.id) {
                continue; // already an explicit member, keep it once
            }
            if rule.matches(&conn.name, &conn.host) {
                members.push(conn.id);
            }
        }
        members
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cluster_creation() {
        let cluster = Cluster::new("Test Cluster".to_string());
        assert!(!cluster.id.is_nil());
        assert_eq!(cluster.name, "Test Cluster");
        assert!(cluster.connection_ids.is_empty());
        assert!(!cluster.broadcast_enabled);
    }

    #[test]
    fn test_cluster_add_remove_connection() {
        let mut cluster = Cluster::new("Test".to_string());
        let conn_id = Uuid::new_v4();

        cluster.add_connection(conn_id);
        assert!(cluster.contains_connection(conn_id));
        assert_eq!(cluster.connection_count(), 1);

        // Adding same connection again should not duplicate
        cluster.add_connection(conn_id);
        assert_eq!(cluster.connection_count(), 1);

        cluster.remove_connection(conn_id);
        assert!(!cluster.contains_connection(conn_id));
        assert!(cluster.is_empty());
    }
}

/// Manager for stored cluster definitions
#[derive(Debug, Default)]
pub struct ClusterManager {
    /// Stored cluster definitions
    clusters: HashMap<Uuid, Cluster>,
    /// What this manager last saw on disk, for the merge in [`Self::save`].
    base: SharedBase<Cluster>,
}

impl ClusterManager {
    /// Creates a new cluster manager
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a cluster definition
    pub fn add_cluster(&mut self, cluster: Cluster) {
        self.clusters.insert(cluster.id, cluster);
    }

    /// Removes a cluster definition
    pub fn remove_cluster(&mut self, cluster_id: Uuid) -> Option<Cluster> {
        self.clusters.remove(&cluster_id)
    }

    /// Gets a cluster by ID
    #[must_use]
    pub fn get_cluster(&self, cluster_id: Uuid) -> Option<&Cluster> {
        self.clusters.get(&cluster_id)
    }

    /// Gets a mutable reference to a cluster
    pub fn get_cluster_mut(&mut self, cluster_id: Uuid) -> Option<&mut Cluster> {
        self.clusters.get_mut(&cluster_id)
    }

    /// Updates an existing cluster
    ///
    /// # Errors
    /// Returns an error if the cluster is not found
    pub fn update_cluster(&mut self, cluster_id: Uuid, updated: Cluster) -> ClusterResult<()> {
        if !self.clusters.contains_key(&cluster_id) {
            return Err(ClusterError::NotFound(cluster_id));
        }
        let mut updated = updated;
        updated.touch();
        self.clusters.insert(cluster_id, updated);
        Ok(())
    }

    /// Returns all clusters
    #[must_use]
    pub fn get_all_clusters(&self) -> Vec<&Cluster> {
        self.clusters.values().collect()
    }

    /// Returns the number of clusters
    #[must_use]
    pub fn cluster_count(&self) -> usize {
        self.clusters.len()
    }

    /// Loads clusters from a vector (for persistence)
    ///
    /// What is loaded is also what [`Self::save`] merges against.
    pub fn load_clusters(&mut self, clusters: Vec<Cluster>) {
        self.base = shared_base(clusters.clone());
        self.clusters = clusters.into_iter().map(|c| (c.id, c)).collect();
    }

    /// Saves the clusters, merged with what another process wrote since they
    /// were loaded (see [`ConfigManager::save_clusters_merged`]), and takes the
    /// merged list in.
    ///
    /// # Errors
    ///
    /// Returns an error if the file cannot be read, serialized, locked or written.
    pub fn save(&mut self, config: &ConfigManager) -> ConfigResult<()> {
        let mine = self.clusters_to_vec();
        if let Some(merged) = config.save_clusters_merged(&self.base, || Some(mine))? {
            self.clusters = merged.into_iter().map(|c| (c.id, c)).collect();
        }
        Ok(())
    }

    /// Returns all clusters as a vector (for persistence)
    #[must_use]
    pub fn clusters_to_vec(&self) -> Vec<Cluster> {
        self.clusters.values().cloned().collect()
    }
}

#[cfg(test)]
mod manager_tests {
    use super::*;

    #[test]
    fn test_cluster_manager_creation() {
        let manager = ClusterManager::new();
        assert!(manager.get_all_clusters().is_empty());
    }

    #[test]
    fn test_cluster_manager_add_remove_cluster() {
        let mut manager = ClusterManager::new();
        let cluster = Cluster::new("Test".to_string());
        let cluster_id = cluster.id;

        manager.add_cluster(cluster);
        assert!(manager.get_cluster(cluster_id).is_some());

        let removed = manager.remove_cluster(cluster_id);
        assert!(removed.is_some());
        assert!(manager.get_cluster(cluster_id).is_none());
    }

    #[test]
    fn resolve_members_without_pattern_returns_explicit_only() {
        let mut cluster = Cluster::new("c".to_string());
        let a = Uuid::new_v4();
        cluster.add_connection(a);
        let conns = vec![crate::Connection::new_ssh(
            "prod-web1".to_string(),
            "prod-web1.example.com".to_string(),
            22,
        )];
        // No auto_membership -> only the explicit member, regardless of conns.
        assert_eq!(cluster.resolve_members(&conns), vec![a]);
    }

    #[test]
    fn resolve_members_matches_name_or_host_by_regex() {
        let mut cluster = Cluster::new("c".to_string());
        cluster.auto_membership = Some(r"^prod-web\d+".to_string());
        let web1 = crate::Connection::new_ssh("prod-web1".into(), "10.0.0.1".into(), 22);
        let web2 = crate::Connection::new_ssh("box".into(), "prod-web2".into(), 22);
        let db = crate::Connection::new_ssh("prod-db1".into(), "10.0.0.9".into(), 22);
        let conns = vec![web1.clone(), web2.clone(), db];
        let members = cluster.resolve_members(&conns);
        // web1 (name match) and web2 (host match) included; db excluded.
        assert!(members.contains(&web1.id));
        assert!(members.contains(&web2.id));
        assert_eq!(members.len(), 2);
    }

    #[test]
    fn resolve_members_dedups_explicit_and_matched() {
        let mut cluster = Cluster::new("c".to_string());
        let web1 = crate::Connection::new_ssh("prod-web1".into(), "10.0.0.1".into(), 22);
        cluster.add_connection(web1.id); // explicit AND would match the regex
        cluster.auto_membership = Some(r"^prod-web".to_string());
        let members = cluster.resolve_members(std::slice::from_ref(&web1));
        assert_eq!(
            members,
            vec![web1.id],
            "explicit member must not be duplicated"
        );
    }

    #[test]
    fn resolve_members_invalid_regex_falls_back_to_explicit() {
        let mut cluster = Cluster::new("c".to_string());
        let a = Uuid::new_v4();
        cluster.add_connection(a);
        cluster.auto_membership = Some("[invalid(".to_string()); // unbalanced
        let conns = vec![crate::Connection::new_ssh(
            "prod-web1".into(),
            "h".into(),
            22,
        )];
        // Invalid regex must not panic and must not add matches.
        assert_eq!(cluster.resolve_members(&conns), vec![a]);
    }

    #[test]
    fn auto_membership_pattern_is_trimmed() {
        // The editor saves the trimmed text; the matcher must agree with it so
        // the live preview and the connect-time result are the same set.
        let rule = AutoMembership::parse("  ^prod-web  ").unwrap().unwrap();
        assert!(rule.matches("prod-web1", "10.0.0.1"));
        assert!(AutoMembership::parse("   ").unwrap().is_none());
        assert!(AutoMembership::parse("").unwrap().is_none());
    }

    #[test]
    fn auto_membership_is_unanchored_and_case_sensitive() {
        let rule = AutoMembership::parse("web").unwrap().unwrap();
        assert!(
            rule.matches("prod-web1", "x"),
            "unanchored: substring match"
        );
        assert!(!rule.matches("PROD-WEB1", "X"), "case-sensitive by default");
        let ci = AutoMembership::parse("(?i)web").unwrap().unwrap();
        assert!(ci.matches("PROD-WEB1", "X"), "(?i) opts into ignoring case");
    }

    #[test]
    fn auto_membership_invalid_pattern_is_an_error() {
        assert!(matches!(
            AutoMembership::parse("[invalid("),
            Err(ClusterError::InvalidPattern(_))
        ));
    }

    #[test]
    fn auto_membership_absent_not_serialized() {
        let cluster = Cluster::new("c".to_string());
        let json = serde_json::to_string(&cluster).unwrap();
        assert!(!json.contains("auto_membership"));
    }

    #[test]
    fn cluster_without_auto_membership_field_still_loads() {
        // Backward compat: a cluster written before the field existed.
        let json = r#"{"id":"00000000-0000-0000-0000-000000000000","name":"c","connection_ids":[],"broadcast_enabled":false}"#;
        let cluster: Cluster = serde_json::from_str(json).unwrap();
        assert!(cluster.auto_membership.is_none());
    }

    // ---- Two writers on one directory (the GUI and `rustconn-cli`) ----

    use crate::config::ConfigManager;

    /// A process's view: its config handle and the clusters it loaded.
    fn open(dir: &tempfile::TempDir) -> (ConfigManager, ClusterManager) {
        let config = ConfigManager::with_config_dir(dir.path().to_path_buf());
        let mut manager = ClusterManager::new();
        manager.load_clusters(config.load_clusters().unwrap());
        (config, manager)
    }

    fn on_disk(dir: &tempfile::TempDir) -> Vec<String> {
        let mut names: Vec<String> = ConfigManager::with_config_dir(dir.path().to_path_buf())
            .load_clusters()
            .unwrap()
            .into_iter()
            .map(|c| c.name)
            .collect();
        names.sort();
        names
    }

    fn stale_save_keeps_both_additions(encrypt: bool) {
        let dir = tempfile::TempDir::new().unwrap();
        if encrypt {
            ConfigManager::with_config_dir(dir.path().to_path_buf())
                .set_app_lock(
                    &secrecy::SecretString::from("password one".to_string()),
                    5,
                    true,
                    true,
                )
                .unwrap();
        }
        let (gui_config, mut gui) = open(&dir);
        let (cli_config, mut cli) = open(&dir);
        cli.add_cluster(Cluster::new("from-cli".into()));
        cli.save(&cli_config).unwrap();
        gui.add_cluster(Cluster::new("from-gui".into()));
        gui.save(&gui_config).unwrap();
        assert_eq!(on_disk(&dir), ["from-cli", "from-gui"]);
        assert_eq!(gui.cluster_count(), 2);
        if encrypt {
            let raw = std::fs::read_to_string(dir.path().join("clusters.toml")).unwrap();
            assert!(raw.starts_with("RUSTCONN-ENCRYPTED-"), "{raw}");
        }
    }

    #[test]
    fn add_and_add_from_two_writers_both_survive() {
        stale_save_keeps_both_additions(false);
    }

    #[test]
    fn add_and_add_from_two_writers_both_survive_encrypted() {
        stale_save_keeps_both_additions(true);
    }

    #[test]
    fn edit_and_edit_of_one_cluster_keeps_the_newer() {
        let dir = tempfile::TempDir::new().unwrap();
        let (config, mut seed) = open(&dir);
        let cluster = Cluster::new("c".into());
        let id = cluster.id;
        seed.add_cluster(cluster);
        seed.save(&config).unwrap();
        let (gui_config, mut gui) = open(&dir);
        let (cli_config, mut cli) = open(&dir);

        let mut edit = cli.get_cluster(id).unwrap().clone();
        edit.name = "c-cli".into();
        cli.update_cluster(id, edit).unwrap();
        cli.save(&cli_config).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
        let mut edit = gui.get_cluster(id).unwrap().clone();
        edit.name = "c-gui".into();
        gui.update_cluster(id, edit).unwrap();
        gui.save(&gui_config).unwrap();

        assert_eq!(on_disk(&dir), ["c-gui"]);
    }

    #[test]
    fn an_edit_on_the_other_side_is_not_undone_by_a_stale_save() {
        let dir = tempfile::TempDir::new().unwrap();
        let (config, mut seed) = open(&dir);
        let cluster = Cluster::new("c".into());
        let id = cluster.id;
        seed.add_cluster(cluster);
        seed.save(&config).unwrap();
        let (gui_config, mut gui) = open(&dir);
        let (cli_config, mut cli) = open(&dir);

        let member = Uuid::new_v4();
        let mut edit = cli.get_cluster(id).unwrap().clone();
        edit.add_connection(member);
        cli.update_cluster(id, edit).unwrap();
        cli.save(&cli_config).unwrap();
        gui.add_cluster(Cluster::new("other".into()));
        gui.save(&gui_config).unwrap();

        assert!(gui.get_cluster(id).unwrap().contains_connection(member));
        assert_eq!(on_disk(&dir), ["c", "other"]);
    }

    #[test]
    fn delete_here_beats_an_edit_there_and_edit_here_beats_a_delete_there() {
        let dir = tempfile::TempDir::new().unwrap();
        let (config, mut seed) = open(&dir);
        let first = Cluster::new("s".into());
        let second = Cluster::new("t".into());
        let (first_id, second_id) = (first.id, second.id);
        seed.add_cluster(first);
        seed.add_cluster(second);
        seed.save(&config).unwrap();

        let (gui_config, mut gui) = open(&dir);
        let (cli_config, mut cli) = open(&dir);
        // GUI deletes "s" after the CLI edited it: the delete stands.
        let mut edit = cli.get_cluster(first_id).unwrap().clone();
        edit.name = "s-edited".into();
        cli.update_cluster(first_id, edit).unwrap();
        cli.save(&cli_config).unwrap();
        gui.remove_cluster(first_id);
        gui.save(&gui_config).unwrap();
        assert_eq!(on_disk(&dir), ["t"]);

        // CLI edits "t" after the GUI deleted it: the edit is kept.
        let (gui_config, mut gui) = open(&dir);
        let (cli_config, mut cli) = open(&dir);
        gui.remove_cluster(second_id);
        gui.save(&gui_config).unwrap();
        let mut edit = cli.get_cluster(second_id).unwrap().clone();
        edit.name = "t-edited".into();
        cli.update_cluster(second_id, edit).unwrap();
        cli.save(&cli_config).unwrap();
        assert_eq!(on_disk(&dir), ["t-edited"]);
    }

    #[test]
    fn a_cluster_adopted_from_the_other_side_can_be_deleted() {
        let dir = tempfile::TempDir::new().unwrap();
        let (gui_config, mut gui) = open(&dir);
        let (cli_config, mut cli) = open(&dir);
        let cluster = Cluster::new("c".into());
        let id = cluster.id;
        cli.add_cluster(cluster);
        cli.save(&cli_config).unwrap();
        gui.add_cluster(Cluster::new("g".into()));
        gui.save(&gui_config).unwrap();
        gui.remove_cluster(id);
        gui.save(&gui_config).unwrap();
        assert_eq!(on_disk(&dir), ["g"]);
    }

    #[test]
    fn concurrent_writers_lose_nothing() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().to_path_buf();
        let handles: Vec<_> = (0..4)
            .map(|writer| {
                let path = path.clone();
                std::thread::spawn(move || {
                    let config = ConfigManager::with_config_dir(path);
                    let mut manager = ClusterManager::new();
                    manager.load_clusters(config.load_clusters().unwrap());
                    for n in 0..5 {
                        manager.add_cluster(Cluster::new(format!("w{writer}-{n}")));
                        manager.save(&config).unwrap();
                    }
                })
            })
            .collect();
        for handle in handles {
            handle.join().unwrap();
        }
        assert_eq!(on_disk(&dir).len(), 20);
    }

    /// An old file has no `updated_at`; it loads, and the first save stamps it.
    #[test]
    fn an_old_file_without_updated_at_loads_and_is_stamped_on_save() {
        let dir = tempfile::TempDir::new().unwrap();
        std::fs::write(
            dir.path().join("clusters.toml"),
            "[[clusters]]\nid = \"6f1f0b3e-9d0a-4c52-8f43-0b7a6a3e2c11\"\nname = \"old\"\nconnection_ids = []\nbroadcast_enabled = false\n",
        )
        .unwrap();
        let (config, mut manager) = open(&dir);
        assert_eq!(manager.cluster_count(), 1);
        manager.add_cluster(Cluster::new("new".into()));
        manager.save(&config).unwrap();
        let raw = std::fs::read_to_string(dir.path().join("clusters.toml")).unwrap();
        assert_eq!(raw.matches("updated_at").count(), 2, "{raw}");
        assert_eq!(on_disk(&dir), ["new", "old"]);
    }
}
