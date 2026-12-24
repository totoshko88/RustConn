//! Remembers where each connection last actually went, to catch a silent
//! re-point of a shared connection.
//!
//! In a shared, synced catalog (group sync, a team `.rcn`), a user who may
//! *edit* a connection but not *reveal* its password can change where it points
//! — its host, port, account or jump host — to a machine of their own, then
//! wait for someone else to connect with the stored secret. The saved password
//! then travels to the attacker's machine.
//!
//! This module records, **on this computer only**, the route each connection
//! took the last time it connected successfully. Before a later connection it
//! compares the current route against the remembered one and reports a change,
//! so the user is asked before a moved connection carries their credentials
//! somewhere new. The record is deliberately local — kept out of the synced
//! catalog — because the same person who could re-point the connection could
//! also edit a record that travelled with it.
//!
//! It is a warning, not encryption: it cannot stop a determined change, only
//! make a silent one visible. A local-only catalog and a personal PostgreSQL
//! database have no third party between the user and the catalog, so a caller
//! may skip the check there; that policy lives in the GUI, not here.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::config::ConfigManager;
use crate::error::{ConfigError, ConfigResult};

/// The routing-relevant fields of a connection: where it goes and who it
/// authenticates as, plus the bastion in front of it.
///
/// Everything here is compared verbatim. `password_source` and `jump` are
/// stored as already-resolved strings so the record does not depend on model
/// enums whose representation may change; a change in any field is a change in
/// route.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Route {
    /// Target host as configured.
    pub host: String,
    /// Target port.
    pub port: u16,
    /// Account name, or empty when none is set.
    #[serde(default)]
    pub username: String,
    /// A stable description of where the password comes from (e.g. `vault`,
    /// `prompt`, `variable:NAME`), so re-pointing the credential is caught.
    #[serde(default)]
    pub password_source: String,
    /// The effective bastion in front of the target, as an opaque resolved
    /// string (the `-J` value, or a jump-host id), or empty when direct.
    #[serde(default)]
    pub jump: String,
}

/// The outcome of comparing a connection's current route to what was last
/// remembered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RouteVerdict {
    /// No route was remembered for this connection — the first connection is
    /// recorded silently, with nothing to warn about.
    FirstSeen,
    /// The current route matches the remembered one.
    Unchanged,
    /// The route differs from the one last connected to. Carries the previous
    /// route so the caller can show "was → now".
    Changed(Box<Route>),
}

/// A local, per-connection record of last-known routes.
///
/// Keyed by connection id. Persisted as JSON in the configuration directory, never
/// in the synced catalog.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RoutingMemory {
    #[serde(default)]
    routes: HashMap<Uuid, Route>,
}

/// Where the file was before it moved to the configuration directory, where App Lock
/// can encrypt it: `<data dir>/rustconn/connection-routes.json`. Belongs to the
/// default configuration directory only.
fn legacy_path(config: &ConfigManager) -> Option<PathBuf> {
    let default_dir = dirs::config_dir()?.join("rustconn");
    (config.config_dir() == default_dir)
        .then(dirs::data_dir)
        .flatten()
        .map(|dir| dir.join("rustconn").join(ConfigManager::ROUTES_FILE_NAME))
}

impl RoutingMemory {
    /// Loads the routing memory from the configuration directory.
    ///
    /// A missing file is not an error — it yields an empty memory, which is the
    /// correct state for a fresh install where every connection is first-seen.
    /// A corrupt file is treated the same way rather than failing a connection.
    #[must_use]
    pub fn load(config: &ConfigManager) -> Self {
        Self::load_or_move(config, legacy_path(config).as_deref())
    }

    /// [`Self::load`], taking over the file at `legacy` if there is none yet.
    fn load_or_move(config: &ConfigManager, legacy: Option<&Path>) -> Self {
        let parse = |json: &str| serde_json::from_str(json).unwrap_or_default();
        let path = config.config_dir().join(ConfigManager::ROUTES_FILE_NAME);
        match config.read_private_file(&path) {
            Ok(Some(json)) => return parse(&json),
            Ok(None) => {}
            Err(e) => {
                tracing::warn!(error = %e, "Could not read the connection routing memory");
                return Self::default();
            }
        }
        let Some((legacy, json)) =
            legacy.and_then(|old| Some((old, std::fs::read_to_string(old).ok()?)))
        else {
            return Self::default();
        };
        // The old file goes only once the new one is written.
        let moved = config
            .write_private_file(&path, &json)
            .map_err(std::io::Error::other)
            .and_then(|()| std::fs::remove_file(legacy));
        if let Err(e) = moved {
            tracing::warn!(error = %e, "Could not move the connection routing memory");
        }
        parse(&json)
    }

    /// Writes the routing memory to the configuration directory.
    ///
    /// # Errors
    ///
    /// Returns an error if the file cannot be serialized or written.
    pub fn save(&self, config: &ConfigManager) -> ConfigResult<()> {
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| ConfigError::Serialize(e.to_string()))?;
        config.write_private_file(
            &config.config_dir().join(ConfigManager::ROUTES_FILE_NAME),
            &json,
        )
    }

    /// Compares `current` against the remembered route for `id`.
    ///
    /// Returns [`RouteVerdict::FirstSeen`] when nothing is remembered,
    /// [`RouteVerdict::Unchanged`] when it matches, or
    /// [`RouteVerdict::Changed`] with the previous route otherwise. Does not
    /// mutate; call [`Self::remember`] after a successful connection.
    #[must_use]
    pub fn check(&self, id: Uuid, current: &Route) -> RouteVerdict {
        match self.routes.get(&id) {
            None => RouteVerdict::FirstSeen,
            Some(previous) if previous == current => RouteVerdict::Unchanged,
            Some(previous) => RouteVerdict::Changed(Box::new(previous.clone())),
        }
    }

    /// Records `route` as the last-known route for `id`.
    ///
    /// Call only after a connection actually succeeds, so a failed attempt
    /// cannot launder a re-point into the record.
    pub fn remember(&mut self, id: Uuid, route: Route) {
        self.routes.insert(id, route);
    }

    /// Whether a route is remembered for `id`.
    #[must_use]
    pub fn knows(&self, id: Uuid) -> bool {
        self.routes.contains_key(&id)
    }

    /// Moves the remembered route of each connection that a local edit moved.
    ///
    /// `before` and `after` are the routes the configuration resolved to just
    /// before and just after a change the user made on this computer. A record
    /// is replaced only when it equals `before[id]`, so a re-point that arrived
    /// another way (sync, import, a hand-edited file) still differs and still
    /// asks. Returns how many records changed.
    pub fn absorb_local_change(
        &mut self,
        before: &HashMap<Uuid, Route>,
        after: &HashMap<Uuid, Route>,
    ) -> usize {
        let mut changed = 0;
        for (id, remembered) in &mut self.routes {
            if let (Some(b), Some(a)) = (before.get(id), after.get(id))
                && remembered == b
                && a != b
            {
                remembered.clone_from(a);
                changed += 1;
            }
        }
        changed
    }

    /// Drops the remembered route for `id` (e.g. when the connection is
    /// deleted). A no-op when none is stored.
    pub fn forget(&mut self, id: Uuid) {
        self.routes.remove(&id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn route(host: &str, jump: &str) -> Route {
        Route {
            host: host.to_string(),
            port: 22,
            username: "me".to_string(),
            password_source: "vault".to_string(),
            jump: jump.to_string(),
        }
    }

    fn map(id: Uuid, r: Route) -> HashMap<Uuid, Route> {
        HashMap::from([(id, r)])
    }

    #[test]
    fn a_local_jump_host_change_is_absorbed() {
        let id = Uuid::new_v4();
        let mut mem = RoutingMemory::default();
        mem.remember(id, route("host", "old-bastion"));
        let before = map(id, route("host", "old-bastion"));
        let after = map(id, route("host", "new-bastion"));
        assert_eq!(mem.absorb_local_change(&before, &after), 1);
        assert_eq!(
            mem.check(id, &route("host", "new-bastion")),
            RouteVerdict::Unchanged
        );
    }

    #[test]
    fn a_re_point_that_arrived_before_the_local_edit_still_asks() {
        let id = Uuid::new_v4();
        let mut mem = RoutingMemory::default();
        mem.remember(id, route("host", "bastion"));
        // Sync already moved the host; the user then changed the global jump host.
        let before = map(id, route("attacker", "bastion"));
        let after = map(id, route("attacker", "new-bastion"));
        assert_eq!(mem.absorb_local_change(&before, &after), 0);
        assert!(matches!(
            mem.check(id, &route("attacker", "new-bastion")),
            RouteVerdict::Changed(_)
        ));
    }

    #[test]
    fn a_connection_never_connected_stays_first_seen() {
        let id = Uuid::new_v4();
        let mut mem = RoutingMemory::default();
        let before = map(id, route("host", "old"));
        let after = map(id, route("host", "new"));
        assert_eq!(mem.absorb_local_change(&before, &after), 0);
        assert_eq!(
            mem.check(id, &route("host", "new")),
            RouteVerdict::FirstSeen
        );
    }

    #[test]
    fn an_edit_that_moves_nothing_changes_nothing() {
        let id = Uuid::new_v4();
        let mut mem = RoutingMemory::default();
        mem.remember(id, route("host", "bastion"));
        let same = map(id, route("host", "bastion"));
        assert_eq!(mem.absorb_local_change(&same, &same), 0);
        assert_eq!(
            mem.check(id, &route("host", "bastion")),
            RouteVerdict::Unchanged
        );
    }

    #[test]
    fn a_connection_missing_from_either_snapshot_is_left_alone() {
        let id = Uuid::new_v4();
        let mut mem = RoutingMemory::default();
        mem.remember(id, route("host", "old"));
        let before = map(id, route("host", "old"));
        assert_eq!(mem.absorb_local_change(&before, &HashMap::new()), 0);
        assert_eq!(mem.absorb_local_change(&HashMap::new(), &before), 0);
    }

    #[test]
    fn first_connection_is_first_seen() {
        let mem = RoutingMemory::default();
        assert_eq!(
            mem.check(Uuid::nil(), &route("host.example.com", "")),
            RouteVerdict::FirstSeen
        );
    }

    #[test]
    fn same_route_is_unchanged() {
        let mut mem = RoutingMemory::default();
        let id = Uuid::new_v4();
        let r = route("host.example.com", "");
        mem.remember(id, r.clone());
        assert_eq!(mem.check(id, &r), RouteVerdict::Unchanged);
    }

    #[test]
    fn a_changed_host_is_reported_with_the_previous_route() {
        let mut mem = RoutingMemory::default();
        let id = Uuid::new_v4();
        mem.remember(id, route("old.example.com", ""));
        let verdict = mem.check(id, &route("new.example.com", ""));
        match verdict {
            RouteVerdict::Changed(prev) => assert_eq!(prev.host, "old.example.com"),
            other => panic!("expected Changed, got {other:?}"),
        }
    }

    #[test]
    fn a_changed_jump_host_is_a_change() {
        let mut mem = RoutingMemory::default();
        let id = Uuid::new_v4();
        mem.remember(id, route("host.example.com", "bastion-a"));
        assert!(matches!(
            mem.check(id, &route("host.example.com", "bastion-b")),
            RouteVerdict::Changed(_)
        ));
    }

    #[test]
    fn a_changed_credential_source_is_a_change() {
        let mut mem = RoutingMemory::default();
        let id = Uuid::new_v4();
        let mut before = route("host.example.com", "");
        before.password_source = "vault".to_string();
        mem.remember(id, before);
        let mut after = route("host.example.com", "");
        after.password_source = "prompt".to_string();
        assert!(matches!(mem.check(id, &after), RouteVerdict::Changed(_)));
    }

    #[test]
    fn remember_overwrites_and_clears_the_change() {
        let mut mem = RoutingMemory::default();
        let id = Uuid::new_v4();
        mem.remember(id, route("old.example.com", ""));
        // Accept the new route (user confirmed) and record it.
        mem.remember(id, route("new.example.com", ""));
        assert_eq!(
            mem.check(id, &route("new.example.com", "")),
            RouteVerdict::Unchanged
        );
    }

    #[test]
    fn forget_removes_the_record() {
        let mut mem = RoutingMemory::default();
        let id = Uuid::new_v4();
        mem.remember(id, route("host.example.com", ""));
        mem.forget(id);
        assert_eq!(
            mem.check(id, &route("host.example.com", "")),
            RouteVerdict::FirstSeen
        );
    }

    fn config() -> (ConfigManager, tempfile::TempDir) {
        let dir = tempfile::TempDir::new().unwrap();
        (
            ConfigManager::with_config_dir(dir.path().join("config")),
            dir,
        )
    }

    #[test]
    fn save_and_load_roundtrip() {
        let (config, _dir) = config();
        let mut mem = RoutingMemory::default();
        let id = Uuid::new_v4();
        mem.remember(id, route("host.example.com", "bastion"));
        mem.save(&config).unwrap();

        let loaded = RoutingMemory::load(&config);
        assert_eq!(
            loaded.check(id, &route("host.example.com", "bastion")),
            RouteVerdict::Unchanged
        );
    }

    #[test]
    fn a_missing_file_loads_empty() {
        let (config, _dir) = config();
        let mem = RoutingMemory::load(&config);
        assert_eq!(
            mem.check(Uuid::nil(), &route("h", "")),
            RouteVerdict::FirstSeen
        );
    }

    /// Forgetting the routes in the move would drop a warning the user relies on.
    #[test]
    fn the_file_in_the_data_directory_is_moved_once() {
        let (config, dir) = config();
        let id = Uuid::new_v4();
        let mut mem = RoutingMemory::default();
        mem.remember(id, route("host.example.com", ""));
        let legacy = dir.path().join("legacy.json");
        std::fs::write(&legacy, serde_json::to_string(&mem).unwrap()).unwrap();

        for _ in 0..2 {
            let loaded = RoutingMemory::load_or_move(&config, Some(&legacy));
            assert_eq!(
                loaded.check(id, &route("host.example.com", "")),
                RouteVerdict::Unchanged
            );
            assert!(!legacy.exists());
        }

        // A file that is already there wins over one an older version left later.
        std::fs::write(&legacy, "{}").unwrap();
        let loaded = RoutingMemory::load_or_move(&config, Some(&legacy));
        assert_ne!(
            loaded.check(id, &route("host.example.com", "")),
            RouteVerdict::FirstSeen
        );
        assert!(legacy.exists());
    }
}
