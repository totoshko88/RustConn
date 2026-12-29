//! Connection manager for CRUD operations
//!
//! This module provides the `ConnectionManager` which handles creating, reading,
//! updating, and deleting connections with persistence through `ConfigManager`.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use chrono::Utc;
use tokio::sync::{mpsc, watch};
use uuid::Uuid;

use super::knock::SpaConfig;
use super::spa_vault;
use crate::config::ConfigManager;
use crate::config::merge::{SharedBase, merge_three_way, same_entries, shared_base, try_lock_base};
use crate::error::{ConfigError, ConfigResult};
use crate::models::{
    Connection, ConnectionGroup, Environment, ProtocolConfig, WindowMode,
    effective_environment_with,
};
use crate::monitoring::MonitoringOverride;
use crate::sync::SyncMode;

/// Tuple containing validation/creation, timestamp
type TrashEntry<T> = (T, chrono::DateTime<Utc>);
/// Trash data: connection trash entries + group trash entries
type TrashData = (
    Vec<TrashEntry<Connection>>,
    Vec<TrashEntry<ConnectionGroup>>,
);

/// What this process last saw on disk, per file.
///
/// Shared with the persistence workers: a save merges against it (so a
/// connection another process wrote is not overwritten) and then moves it
/// forward. See [`crate::config::merge`].
#[derive(Debug, Clone)]
struct DiskBases {
    connections: SharedBase<Connection>,
    groups: SharedBase<ConnectionGroup>,
    trash_connections: SharedBase<TrashEntry<Connection>>,
    trash_groups: SharedBase<TrashEntry<ConnectionGroup>>,
}

impl DiskBases {
    fn new(
        connections: Vec<Connection>,
        groups: Vec<ConnectionGroup>,
        trash_connections: Vec<TrashEntry<Connection>>,
        trash_groups: Vec<TrashEntry<ConnectionGroup>>,
    ) -> Self {
        Self {
            connections: shared_base(connections),
            groups: shared_base(groups),
            trash_connections: shared_base(trash_connections),
            trash_groups: shared_base(trash_groups),
        }
    }
}

/// Which lists a [`ConnectionManager::reload_from_disk`] changed in memory.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent facts about one reload (which list changed, whether it ran), not a state machine"
)]
pub struct ReloadOutcome {
    /// Connections were added, removed or replaced.
    pub connections_changed: bool,
    /// Groups were added, removed or replaced.
    pub groups_changed: bool,
    /// Trashed connections or groups changed.
    pub trash_changed: bool,
    /// A save was in progress, so nothing was reloaded; try again later.
    pub skipped: bool,
}

impl ReloadOutcome {
    /// Whether anything in memory changed, so a view of it needs rebuilding.
    #[must_use]
    pub const fn any_changed(self) -> bool {
        self.connections_changed || self.groups_changed || self.trash_changed
    }
}

/// Manager for connection CRUD operations
///
/// Provides in-memory storage with persistence through `ConfigManager`.
/// Supports hierarchical group organization and search/filtering.
#[derive(Debug)]
pub struct ConnectionManager {
    /// In-memory connection storage indexed by ID
    connections: HashMap<Uuid, Connection>,
    /// In-memory group storage indexed by ID
    groups: HashMap<Uuid, ConnectionGroup>,
    /// Configuration manager for persistence
    config_manager: ConfigManager,

    // Debounced Persistence — watch channels replace Arc<Mutex<Option<Vec>>>+Notify
    conn_tx: watch::Sender<Option<Vec<Connection>>>,
    group_tx: watch::Sender<Option<Vec<ConnectionGroup>>>,
    trash_tx: watch::Sender<Option<TrashData>>,

    /// The on-disk state last seen; see [`DiskBases`].
    bases: DiskBases,

    // Trash
    trash_connections: HashMap<Uuid, TrashEntry<Connection>>,
    trash_groups: HashMap<Uuid, TrashEntry<ConnectionGroup>>,

    // Sort Optimization
    is_sorted: bool,

    /// Set while [`Self::begin_persist_batch`] is active: `persist_connections` only records that
    /// a snapshot is due instead of cloning the whole list per mutation.
    persist_deferred: AtomicBool,
    /// A snapshot was requested while `persist_deferred` was set.
    persist_pending: AtomicBool,

    // Cloud Sync — optional channel to notify SyncManager of Master group changes
    export_tx: Option<mpsc::UnboundedSender<Uuid>>,
}

impl ConnectionManager {
    /// Initializes debouncing primitives and spawns background workers
    #[expect(
        clippy::type_complexity,
        reason = "internal helper signature documents the exact tuple layout used by the caller; aliasing would obscure the data flow"
    )] // Internal initialization helper, complexity is expected
    fn init_persistence(
        config_manager: ConfigManager,
        bases: &DiskBases,
    ) -> (
        watch::Sender<Option<Vec<Connection>>>,
        watch::Sender<Option<Vec<ConnectionGroup>>>,
        watch::Sender<Option<TrashData>>,
    ) {
        let (conn_tx, conn_rx) = watch::channel(None);
        let (group_tx, group_rx) = watch::channel(None);
        let (trash_tx, trash_rx) = watch::channel(None);

        // Spawn connection persistence worker
        // Every save merges with the file on disk (see `crate::config::merge`),
        // so what another process wrote in between is not overwritten.
        let config_c = config_manager.clone();
        let conn_base = Arc::clone(&bases.connections);
        tokio::spawn(Self::debounce_worker(
            conn_rx,
            move |rx: watch::Receiver<Option<Vec<Connection>>>| {
                let cfg = config_c.clone();
                let base = Arc::clone(&conn_base);
                async move {
                    if let Err(e) = cfg
                        .save_connections_merged_async(base, move || rx.borrow().clone())
                        .await
                    {
                        tracing::error!("Failed to persist connections: {}", e);
                    }
                }
            },
        ));

        // Spawn group persistence worker
        let config_g = config_manager.clone();
        let group_base = Arc::clone(&bases.groups);
        tokio::spawn(Self::debounce_worker(
            group_rx,
            move |rx: watch::Receiver<Option<Vec<ConnectionGroup>>>| {
                let cfg = config_g.clone();
                let base = Arc::clone(&group_base);
                async move {
                    if let Err(e) = cfg
                        .save_groups_merged_async(base, move || rx.borrow().clone())
                        .await
                    {
                        tracing::error!("Failed to persist groups: {}", e);
                    }
                }
            },
        ));

        // Spawn trash persistence worker
        let config_t = config_manager;
        let trash_conn_base = Arc::clone(&bases.trash_connections);
        let trash_group_base = Arc::clone(&bases.trash_groups);
        tokio::spawn(Self::debounce_worker(
            trash_rx,
            move |rx: watch::Receiver<Option<TrashData>>| {
                let cfg = config_t.clone();
                let base_connections = Arc::clone(&trash_conn_base);
                let base_groups = Arc::clone(&trash_group_base);
                async move {
                    if let Err(e) = cfg
                        .save_trash_merged_async(base_connections, base_groups, move || {
                            rx.borrow().clone()
                        })
                        .await
                    {
                        tracing::error!("Failed to persist trash: {}", e);
                    }
                }
            },
        ));

        (conn_tx, group_tx, trash_tx)
    }

    /// Generic debounce worker: waits for watch channel changes, debounces
    /// for 2 seconds of inactivity, then calls the save function.
    ///
    /// `save_fn` gets a receiver rather than the value: the save reads the latest
    /// snapshot itself, once it holds the merge base, so the snapshot and the base
    /// agree even when a reload ran after the debounce expired.
    async fn debounce_worker<T, F, Fut>(mut rx: watch::Receiver<Option<T>>, save_fn: F)
    where
        T: Clone + Send + Sync + 'static,
        F: Fn(watch::Receiver<Option<T>>) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send,
    {
        loop {
            // Wait for a change
            if rx.changed().await.is_err() {
                // Sender dropped, exit worker
                break;
            }

            // Debounce loop: keep waiting while new changes arrive
            loop {
                tokio::select! {
                    result = rx.changed() => {
                        if result.is_err() {
                            return;
                        }
                        // New change arrived, restart debounce timer
                    }
                    () = tokio::time::sleep(Duration::from_secs(2)) => {
                        // 2s of silence, proceed to save
                        break;
                    }
                }
            }

            // Mark the latest value seen; the save reads it again under the lock.
            let pending = rx.borrow_and_update().is_some();
            if pending {
                save_fn(rx.clone()).await;
            }
        }
    }

    /// Creates a new `ConnectionManager` with the given `ConfigManager`
    ///
    /// Loads existing connections and groups from storage.
    ///
    /// # Errors
    ///
    /// Returns an error if loading from storage fails.
    pub fn new(config_manager: ConfigManager) -> ConfigResult<Self> {
        let connections_vec = config_manager.load_connections()?;
        let groups_vec = config_manager.load_groups()?;
        let (trash_connections_vec, trash_groups_vec) = config_manager.load_trash()?;

        // What was just read is what is on disk, so it is the merge base.
        let bases = DiskBases::new(
            connections_vec.clone(),
            groups_vec.clone(),
            trash_connections_vec.clone(),
            trash_groups_vec.clone(),
        );

        let connections = connections_vec.into_iter().map(|c| (c.id, c)).collect();
        let groups = groups_vec.into_iter().map(|g| (g.id, g)).collect();

        let mut trash_connections = HashMap::with_capacity(trash_connections_vec.len());
        for (conn, time) in trash_connections_vec {
            trash_connections.insert(conn.id, (conn, time));
        }

        let mut trash_groups = HashMap::with_capacity(trash_groups_vec.len());
        for (group, time) in trash_groups_vec {
            trash_groups.insert(group.id, (group, time));
        }

        let (conn_tx, group_tx, trash_tx) = Self::init_persistence(config_manager.clone(), &bases);

        Ok(Self {
            connections,
            groups,
            config_manager,
            conn_tx,
            group_tx,
            trash_tx,
            bases,

            trash_connections,
            trash_groups,
            is_sorted: false,
            persist_deferred: AtomicBool::new(false),
            persist_pending: AtomicBool::new(false),
            export_tx: None,
        })
    }

    /// Creates a new `ConnectionManager` with empty storage (for testing)
    #[cfg(test)]
    #[must_use]
    pub fn new_empty(config_manager: ConfigManager) -> Self {
        let bases = DiskBases::new(Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let (conn_tx, group_tx, trash_tx) = Self::init_persistence(config_manager.clone(), &bases);

        Self {
            connections: HashMap::new(),
            groups: HashMap::new(),
            config_manager,
            conn_tx,
            group_tx,
            trash_tx,
            bases,

            trash_connections: HashMap::new(),
            trash_groups: HashMap::new(),
            is_sorted: true,
            persist_deferred: AtomicBool::new(false),
            persist_pending: AtomicBool::new(false),
            export_tx: None,
        }
    }

    // ========== Sort Order Helpers ==========

    /// Returns the next available `sort_order` for a connection in the given group.
    ///
    /// Computes `max(sort_order) + 1` among existing connections in the group,
    /// or `0` if the group is empty.
    fn next_connection_sort_order(&self, group_id: Option<Uuid>) -> i32 {
        self.connections
            .values()
            .filter(|c| c.group_id == group_id)
            .map(|c| c.sort_order)
            .max()
            .map_or(0, |max| max + 1)
    }

    /// Returns the next available `sort_order` for a group under the given parent.
    ///
    /// Computes `max(sort_order) + 1` among sibling groups,
    /// or `0` if there are no siblings.
    fn next_group_sort_order(&self, parent_id: Option<Uuid>) -> i32 {
        self.groups
            .values()
            .filter(|g| g.parent_id == parent_id)
            .map(|g| g.sort_order)
            .max()
            .map_or(0, |max| max + 1)
    }

    // ========== Connection CRUD Operations ==========

    /// Creates a new connection and persists it
    ///
    /// # Arguments
    ///
    /// * `name` - Human-readable name for the connection
    /// * `host` - Remote host address
    /// * `port` - Remote port number
    /// * `protocol_config` - Protocol-specific configuration
    ///
    /// # Returns
    ///
    /// The UUID of the newly created connection
    ///
    /// # Errors
    ///
    /// Returns an error if validation fails or persistence fails.
    pub fn create_connection(
        &mut self,
        name: String,
        host: String,
        port: u16,
        protocol_config: ProtocolConfig,
    ) -> ConfigResult<Uuid> {
        let mut connection = Connection::new(name, host, port, protocol_config);
        // Append to end of target group to preserve existing order
        connection.sort_order = self.next_connection_sort_order(connection.group_id);
        ConfigManager::validate_connection(&connection)?;

        // Intern strings for memory efficiency

        let id = connection.id;
        self.connections.insert(id, connection);
        self.is_sorted = false;
        self.persist_connections()?;
        self.notify_sync_export(self.connections.get(&id).and_then(|c| c.group_id));

        Ok(id)
    }

    /// Creates a connection from an existing Connection object
    ///
    /// Useful for importing connections or restoring from backup.
    ///
    /// # Errors
    ///
    /// Returns an error if validation fails or persistence fails.
    pub fn create_connection_from(&mut self, connection: Connection) -> ConfigResult<Uuid> {
        ConfigManager::validate_connection(&connection)?;
        self.insert_connection(connection)
    }

    /// Adds an imported connection without validating it.
    ///
    /// Import reports validation problems as warnings
    /// ([`ImportResult::with_validation_warnings`](crate::import::ImportResult::with_validation_warnings))
    /// and never drops an entry, so the connection is stored as it came.
    ///
    /// # Errors
    ///
    /// Returns an error if persistence fails.
    pub fn import_connection(&mut self, connection: Connection) -> ConfigResult<Uuid> {
        self.insert_connection(connection)
    }

    fn insert_connection(&mut self, connection: Connection) -> ConfigResult<Uuid> {
        let id = connection.id;
        let mut connection = connection;
        // Append to end of target group to preserve existing order
        connection.sort_order = self.next_connection_sort_order(connection.group_id);
        self.connections.insert(id, connection);
        self.is_sorted = false;
        self.persist_connections()?;
        // The entry is back, by a sync or an import. Its old copy could otherwise
        // be restored over it.
        if self.trash_connections.remove(&id).is_some() {
            self.persist_trash()?;
        }
        self.notify_sync_export(self.connections.get(&id).and_then(|c| c.group_id));

        Ok(id)
    }

    /// Updates an existing connection
    ///
    /// Preserves the original ID and creation timestamp.
    ///
    /// # Errors
    ///
    /// Returns an error if the connection doesn't exist, validation fails,
    /// or persistence fails.
    pub fn update_connection(&mut self, id: Uuid, mut updated: Connection) -> ConfigResult<()> {
        updated.touch();
        self.update_connection_from_sync(id, updated)
    }

    /// [`Self::update_connection`] for a version that Simple Sync brought: it keeps
    /// the `updated_at` of the device that made the change.
    ///
    /// That time decides which version wins. Stamped with the time of the import,
    /// an old version would replace a later change made on the other device.
    ///
    /// # Errors
    ///
    /// Same as [`Self::update_connection`].
    pub fn update_connection_from_sync(
        &mut self,
        id: Uuid,
        mut updated: Connection,
    ) -> ConfigResult<()> {
        let existing = self
            .connections
            .get(&id)
            .ok_or_else(|| ConfigError::Validation {
                field: "id".to_string(),
                reason: format!("Connection with ID {id} not found"),
            })?;

        // Preserve original ID and creation timestamp
        updated.id = existing.id;
        updated.created_at = existing.created_at;

        // Preserve fields that the edit dialog does not expose
        updated.last_connected = existing.last_connected;
        updated.key_sequence = existing.key_sequence.clone();
        updated.window_geometry = existing.window_geometry;
        updated.is_pinned = existing.is_pinned;
        updated.pin_order = existing.pin_order;
        // Fields the editor has no widget for. It builds a fresh `Connection`
        // that holds their defaults, so a default value means "not supplied"
        // and the stored one stays. A caller that sets a non-default value (a
        // sync apply) wins.
        // ponytail: an update cannot reset these to their default; the CLI
        // writes the file directly, so only `update_connection` callers see this.
        if updated.window_mode == WindowMode::default() {
            updated.window_mode = existing.window_mode;
        }
        updated.remember_window_position |= existing.remember_window_position;
        updated.is_dynamic |= existing.is_dynamic;
        if updated.automation.post_login_scripts.is_empty() {
            updated.automation.post_login_scripts = existing.automation.post_login_scripts.clone();
        }
        preserve_hidden_protocol_fields(&existing.protocol_config, &mut updated.protocol_config);
        // The connection editor builds a fresh `Connection`, which would drop
        // the Group Sync link to the Master's copy and turn the next sync's
        // rename on the Master back into a delete + create. A caller that
        // sets a link of its own (the sync apply) keeps it.
        if updated.sync_origin_id.is_none() {
            updated.sync_origin_id = existing.sync_origin_id;
        }

        // group_id is always taken from the updated connection — callers must set it explicitly
        // (None means "root/ungrouped", not "unchanged")
        let old_group = existing.group_id;
        let group_changed = old_group != updated.group_id;
        if group_changed {
            // Moving to a new group — append to end so it doesn't collide with
            // existing sort_order values in the target group
            updated.sort_order = self.next_connection_sort_order(updated.group_id);
        } else {
            // Staying in the same group — keep original position
            updated.sort_order = existing.sort_order;
        }

        ConfigManager::validate_connection(&updated)?;

        // Intern strings for memory efficiency

        self.connections.insert(id, updated);
        self.is_sorted = false;
        self.persist_connections()?;
        self.notify_sync_export(self.connections.get(&id).and_then(|c| c.group_id));
        if group_changed {
            self.notify_sync_export(old_group);
        }

        Ok(())
    }

    /// Clears the plaintext SPA keys that [`spa_vault::move_keys_to_vault`] confirmed
    /// in the secret store and sets the `*_key_in_vault` flags (F-08).
    ///
    /// Covers live and trashed connections. Before the first change it copies
    /// `connections.toml` to `connections.toml.pre-spa-vault.bak`; if that copy
    /// fails nothing is changed and the keys stay in the file. A key edited
    /// since the move started is left alone. Returns how many connections changed.
    ///
    /// # Errors
    ///
    /// Returns an error if the backup cannot be written or saving fails.
    pub fn apply_spa_vault_move(&mut self, moved: &[spa_vault::MovedKeys]) -> ConfigResult<usize> {
        let touches = |cfg: &Option<SpaConfig>, m: &spa_vault::MovedKeys| {
            cfg.as_ref().is_some_and(|c| m.would_change(c))
        };
        let any = moved.iter().any(|m| {
            touches(
                &self
                    .connections
                    .get(&m.id)
                    .and_then(|c| c.spa_config.clone()),
                m,
            ) || touches(
                &self
                    .trash_connections
                    .get(&m.id)
                    .and_then(|(c, _)| c.spa_config.clone()),
                m,
            )
        });
        if !any {
            return Ok(0);
        }
        let backup = self
            .config_manager
            .backup_connections_file("pre-spa-vault")?;
        tracing::info!(backup = %backup.display(), "Backed up connections.toml before moving SPA keys to the vault");

        let (mut live, mut trashed) = (0, 0);
        for m in moved {
            if let Some(cfg) = self
                .connections
                .get_mut(&m.id)
                .and_then(|c| c.spa_config.as_mut())
                && m.apply_to(cfg)
            {
                live += 1;
                let group = self.connections.get(&m.id).and_then(|c| c.group_id);
                self.notify_sync_export(group);
            }
            if let Some(cfg) = self
                .trash_connections
                .get_mut(&m.id)
                .and_then(|(c, _)| c.spa_config.as_mut())
                && m.apply_to(cfg)
            {
                trashed += 1;
            }
        }
        if live > 0 {
            self.persist_connections()?;
        }
        if trashed > 0 {
            self.persist_trash()?;
        }
        Ok(live + trashed)
    }

    /// Clears the `*_key_in_vault` flags named by `flags` on a live connection
    /// whose vault entry did not arrive (a failed duplicate), so the flag never
    /// claims a key the vault does not hold. Returns whether anything changed.
    ///
    /// # Errors
    /// Returns an error if saving fails.
    pub fn clear_spa_vault_flags(
        &mut self,
        id: Uuid,
        flags: spa_vault::VaultFlags,
    ) -> ConfigResult<bool> {
        let Some(cfg) = self
            .connections
            .get_mut(&id)
            .and_then(|c| c.spa_config.as_mut())
        else {
            return Ok(false);
        };
        let changed =
            (flags.rijndael && cfg.rijndael_key_in_vault) || (flags.hmac && cfg.hmac_key_in_vault);
        cfg.rijndael_key_in_vault &= !flags.rijndael;
        cfg.hmac_key_in_vault &= !flags.hmac;
        if changed {
            self.persist_connections()?;
        }
        Ok(changed)
    }

    /// Directory that holds `connections.toml` and its backups.
    #[must_use]
    pub fn config_dir(&self) -> std::path::PathBuf {
        self.config_manager.config_dir().to_path_buf()
    }

    /// Connections, live and trashed, that still hold a plaintext SPA key.
    #[must_use]
    pub fn connections_with_plaintext_spa_keys(&self) -> Vec<Connection> {
        self.connections
            .values()
            .chain(self.trash_connections.values().map(|(c, _)| c))
            .filter(|c| spa_vault::has_plaintext_keys(c))
            .cloned()
            .collect()
    }

    /// Sets the pinned (favorite) state of a connection and persists it.
    ///
    /// This is the dedicated write path for pinning. It exists separately from
    /// [`update_connection`](Self::update_connection), which deliberately
    /// preserves `is_pinned`/`pin_order` so that editing an unrelated field via
    /// the connection dialog cannot clear the favorite — a preservation that
    /// would otherwise discard the very change this method makes.
    ///
    /// When pinning, `order` positions the connection among favorites (lower
    /// first). When unpinning, `order` is ignored and `pin_order` is reset to 0.
    ///
    /// `is_pinned`/`pin_order` are local-only fields, so this does not trigger a
    /// sync export.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::Validation`] if no connection has the given ID, or
    /// a persistence error if saving fails.
    pub fn set_pin(&mut self, id: Uuid, pinned: bool, order: i32) -> ConfigResult<()> {
        let connection = self
            .connections
            .get_mut(&id)
            .ok_or_else(|| ConfigError::Validation {
                field: "id".to_string(),
                reason: format!("Connection with ID {id} not found"),
            })?;
        connection.set_pinned(pinned, order);
        self.persist_connections()?;
        Ok(())
    }

    /// Toggles the pinned (favorite) state of a connection and persists it.
    ///
    /// See [`set_pin`](Self::set_pin) for why pinning does not go through
    /// [`update_connection`](Self::update_connection). When pinning, the
    /// connection is appended after existing favorites via `pin_order`; when
    /// unpinning, `pin_order` is reset to 0.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::Validation`] if no connection has the given ID, or
    /// a persistence error if saving fails.
    pub fn toggle_pin(&mut self, id: Uuid) -> ConfigResult<()> {
        let currently_pinned = self
            .connections
            .get(&id)
            .ok_or_else(|| ConfigError::Validation {
                field: "id".to_string(),
                reason: format!("Connection with ID {id} not found"),
            })?
            .is_pinned;
        let order = if currently_pinned {
            0
        } else {
            self.next_pin_order()
        };
        self.set_pin(id, !currently_pinned, order)
    }

    /// Computes `max(pin_order) + 1` among pinned connections, or `0` if none.
    ///
    /// New favorites append to the end of the list rather than colliding at 0.
    fn next_pin_order(&self) -> i32 {
        self.connections
            .values()
            .filter(|c| c.is_pinned)
            .map(|c| c.pin_order)
            .max()
            .map_or(0, |max| max.saturating_add(1))
    }

    /// Deletes a connection by ID (moves to trash)
    ///
    /// # Errors
    ///
    /// Returns an error if the connection doesn't exist or persistence fails.
    pub fn delete_connection(&mut self, id: Uuid) -> ConfigResult<()> {
        if let Some(conn) = self.connections.remove(&id) {
            let group_id = conn.group_id;
            self.trash_connections.insert(id, (conn, Utc::now()));
            self.is_sorted = false;
            self.persist_connections()?;
            self.persist_trash()?;
            self.notify_sync_export(group_id);
            Ok(())
        } else {
            Err(ConfigError::Validation {
                field: "id".to_string(),
                reason: format!("Connection with ID {id} not found"),
            })
        }
    }

    /// Restores a connection from trash
    ///
    /// If its group is gone for good (purged from the trash), the connection is
    /// restored at the root level, as [`Self::restore_group`] does for a
    /// missing parent: a `group_id` that names no group is listed nowhere in
    /// the sidebar. A group that is still in the trash is kept: the connection
    /// reappears when the group is restored, with its group path, and so with
    /// the vault key its password is stored under.
    ///
    /// # Errors
    ///
    /// Returns an error if the connection is not in trash.
    pub fn restore_connection(&mut self, id: Uuid) -> ConfigResult<()> {
        if let Some((mut conn, _)) = self.trash_connections.remove(&id) {
            if let Some(group_id) = conn.group_id
                && !self.groups.contains_key(&group_id)
                && !self.trash_groups.contains_key(&group_id)
            {
                conn.group_id = None;
            }
            // Newer than the deletion, or Simple Sync would delete it again.
            conn.touch();
            let group_id = conn.group_id;
            self.connections.insert(id, conn);
            self.is_sorted = false;
            self.persist_connections()?;
            self.persist_trash()?;
            self.notify_sync_export(group_id);
            Ok(())
        } else {
            Err(ConfigError::Validation {
                field: "id".to_string(),
                reason: format!("Connection with ID {id} not found in trash"),
            })
        }
    }

    /// Gets a connection by ID
    #[must_use]
    pub fn get_connection(&self, id: Uuid) -> Option<&Connection> {
        self.connections.get(&id)
    }

    /// Gets a mutable reference to a connection by ID
    pub fn get_connection_mut(&mut self, id: Uuid) -> Option<&mut Connection> {
        self.connections.get_mut(&id)
    }

    /// Lists all connections
    #[must_use]
    pub fn list_connections(&self) -> Vec<&Connection> {
        self.connections.values().collect()
    }

    /// Returns an owned copy of all connections in a single allocation
    ///
    /// More efficient than `list_connections().into_iter().cloned().collect()`
    /// because it avoids the intermediate `Vec<&Connection>`.
    #[must_use]
    pub fn list_connections_owned(&self) -> Vec<Connection> {
        let mut connections = Vec::with_capacity(self.connections.len());
        connections.extend(self.connections.values().cloned());
        connections
    }

    /// Gets all connections in a specific group
    #[must_use]
    pub fn get_by_group(&self, group_id: Uuid) -> Vec<&Connection> {
        self.connections
            .values()
            .filter(|c| c.group_id == Some(group_id))
            .collect()
    }

    /// Gets all connections without a group (root level)
    #[must_use]
    pub fn get_ungrouped(&self) -> Vec<&Connection> {
        self.connections
            .values()
            .filter(|c| c.group_id.is_none())
            .collect()
    }

    /// Returns the total number of connections
    #[must_use]
    pub fn connection_count(&self) -> usize {
        self.connections.len()
    }

    // ========== Monitoring Overrides ==========

    /// Counts the connections that switch monitoring on or off themselves.
    ///
    /// A connection that only overrides the polling interval still follows the
    /// global switch, so it is not counted.
    #[must_use]
    pub fn monitoring_override_count(&self) -> usize {
        self.connections
            .values()
            .filter(|c| c.monitoring_override() != MonitoringOverride::Inherit)
            .count()
    }

    /// Makes every connection follow the global monitoring switch.
    ///
    /// Clears each connection's own on/off value through
    /// [`Connection::reset_monitoring_override`], which keeps an interval
    /// override and touches only the connections it changes. The list is then
    /// persisted once, as the bulk sort operations do. Monitoring settings are
    /// not part of a group sync export, so no export is announced.
    ///
    /// Returns how many connections changed.
    ///
    /// # Errors
    ///
    /// Returns an error if persistence fails.
    pub fn clear_monitoring_overrides(&mut self) -> ConfigResult<usize> {
        let mut cleared = 0;
        for conn in self.connections.values_mut() {
            if conn.reset_monitoring_override() {
                cleared += 1;
            }
        }
        if cleared > 0 {
            self.persist_connections()?;
        }
        Ok(cleared)
    }

    // ========== Group CRUD Operations ==========

    /// Creates a new root-level group
    ///
    /// # Errors
    ///
    /// Returns an error if validation fails or persistence fails.
    pub fn create_group(&mut self, name: String) -> ConfigResult<Uuid> {
        let mut group = ConnectionGroup::new(name);
        // Append to end of root groups to preserve existing order
        group.sort_order = self.next_group_sort_order(None);
        ConfigManager::validate_group(&group)?;

        let id = group.id;
        self.groups.insert(id, group);
        self.is_sorted = false;
        self.persist_groups()?;

        Ok(id)
    }

    /// Creates a new group with a parent
    ///
    /// # Errors
    ///
    /// Returns an error if the parent doesn't exist, validation fails,
    /// or persistence fails.
    pub fn create_group_with_parent(
        &mut self,
        name: String,
        parent_id: Uuid,
    ) -> ConfigResult<Uuid> {
        // Verify parent exists
        if !self.groups.contains_key(&parent_id) {
            return Err(ConfigError::Validation {
                field: "parent_id".to_string(),
                reason: format!("Parent group with ID {parent_id} not found"),
            });
        }

        let mut group = ConnectionGroup::with_parent(name, parent_id);
        // Append to end of sibling groups to preserve existing order
        group.sort_order = self.next_group_sort_order(Some(parent_id));
        ConfigManager::validate_group(&group)?;

        let id = group.id;
        self.groups.insert(id, group);
        self.is_sorted = false;
        self.persist_groups()?;
        // A subgroup made inside a Cloud Sync Master tree is part of what the
        // Master exports; without this it waited for an unrelated change.
        self.notify_sync_export(Some(id));

        Ok(id)
    }

    /// Creates a group from an existing [`ConnectionGroup`], preserving its ID.
    ///
    /// Used by Simple Sync, which matches entities by UUID and therefore must
    /// keep the remote group's identifier intact (unlike [`Self::create_group`],
    /// which mints a fresh ID).
    ///
    /// # Errors
    ///
    /// Returns an error if validation fails or persistence fails.
    pub fn create_group_from(&mut self, group: ConnectionGroup) -> ConfigResult<Uuid> {
        ConfigManager::validate_group(&group)?;

        let id = group.id;
        self.groups.insert(id, group);
        self.is_sorted = false;
        self.persist_groups()?;
        // As in `insert_connection`.
        if self.trash_groups.remove(&id).is_some() {
            self.persist_trash()?;
        }
        self.notify_sync_export(Some(id));

        Ok(id)
    }

    /// Checks whether a sibling group with the same name already exists.
    ///
    /// Two groups are siblings when they share the same `parent_id` (including
    /// both being root-level, i.e. `parent_id == None`).
    ///
    /// # Arguments
    ///
    /// * `name` — the name to check (case-insensitive)
    /// * `parent_id` — the parent under which to look for siblings
    /// * `exclude_id` — optional group ID to exclude (useful during rename)
    #[must_use]
    pub fn sibling_group_name_exists(
        &self,
        name: &str,
        parent_id: Option<Uuid>,
        exclude_id: Option<Uuid>,
    ) -> bool {
        self.groups.values().any(|g| {
            g.parent_id == parent_id
                && g.name.eq_ignore_ascii_case(name)
                && exclude_id != Some(g.id)
        })
    }

    /// Updates an existing group
    ///
    /// Preserves the original ID and creation timestamp.
    ///
    /// # Errors
    ///
    /// Returns an error if the group doesn't exist, validation fails,
    /// or persistence fails.
    pub fn update_group(&mut self, id: Uuid, mut updated: ConnectionGroup) -> ConfigResult<()> {
        let existing = self
            .groups
            .get(&id)
            .ok_or_else(|| ConfigError::Validation {
                field: "id".to_string(),
                reason: format!("Group with ID {id} not found"),
            })?;

        // Preserve original ID and creation timestamp
        updated.id = existing.id;
        updated.created_at = existing.created_at;
        // Same reason as in `update_connection`: a caller that rebuilt the
        // group must not silently drop its Group Sync link.
        if updated.sync_origin_id.is_none() {
            updated.sync_origin_id = existing.sync_origin_id;
        }

        let old_parent = existing.parent_id;
        let parent_changed = old_parent != updated.parent_id;

        ConfigManager::validate_group(&updated)?;

        self.groups.insert(id, updated);
        self.is_sorted = false;
        self.persist_groups()?;
        self.notify_sync_export(Some(id));
        if parent_changed {
            self.notify_sync_export(old_parent);
        }

        Ok(())
    }

    /// Records that the Cloud Sync group `id` was exported or imported at `at`,
    /// with the file it uses when it has none yet.
    ///
    /// Not [`Self::update_group`]: that one asks for an export of a Master group,
    /// so recording an export would ask for the next one, without end.
    ///
    /// # Errors
    ///
    /// Returns an error if the group doesn't exist or persistence fails.
    pub fn record_group_sync(
        &mut self,
        id: Uuid,
        at: chrono::DateTime<Utc>,
        sync_file: Option<String>,
    ) -> ConfigResult<()> {
        let group = self
            .groups
            .get_mut(&id)
            .ok_or_else(|| ConfigError::Validation {
                field: "id".to_string(),
                reason: format!("Group with ID {id} not found"),
            })?;
        group.last_synced_at = Some(at);
        if group.sync_file.is_none() {
            group.sync_file = sync_file;
        }
        self.persist_groups()
    }

    /// Deletes a group by ID
    ///
    /// Connections in the deleted group will have their `group_id` set to None.
    /// Child groups will be moved to the deleted group's parent.
    ///
    /// # Errors
    ///
    /// Returns an error if the group doesn't exist or persistence fails.
    /// Deletes a group by ID (moves to trash)
    ///
    /// Connections in the deleted group will have their `group_id` set to None.
    /// Child groups will be moved to the deleted group's parent.
    ///
    /// # Errors
    ///
    /// Returns an error if the group doesn't exist or persistence fails.
    pub fn delete_group(&mut self, id: Uuid) -> ConfigResult<()> {
        // The environment the group gives its members, read while it and its
        // parents are still in the map. Members and child groups that only
        // inherited it keep it as their own value, so removing the group does
        // not silently drop a Production guardrail.
        let inherited = effective_environment_with(&Environment::Inherit, Some(id), |gid| {
            self.groups.get(&gid)
        });
        let group = self
            .groups
            .remove(&id)
            .ok_or_else(|| ConfigError::Validation {
                field: "id".to_string(),
                reason: format!("Group with ID {id} not found"),
            })?;

        let parent_id = group.parent_id;

        // Move connections in this group to ungrouped
        for conn in self.connections.values_mut() {
            if conn.group_id == Some(id) {
                conn.group_id = None;
                if conn.environment.is_inherit() {
                    conn.environment = inherited.clone();
                }
                conn.touch();
            }
        }

        // Move child groups to the deleted group's parent
        for child_group in self.groups.values_mut() {
            if child_group.parent_id == Some(id) {
                child_group.parent_id = parent_id;
                // Its new parent chain no longer includes the deleted group.
                if child_group.environment.is_inherit() && !group.environment.is_inherit() {
                    child_group.environment = group.environment.clone();
                }
            }
        }

        self.trash_groups.insert(id, (group, Utc::now()));
        self.is_sorted = false;
        self.persist_groups()?;
        self.persist_connections()?;
        self.persist_trash()?;
        self.notify_sync_export(parent_id);

        Ok(())
    }

    /// Deletes a group and all connections within it (cascade delete)
    ///
    /// Moves all affected groups and connections to trash.
    ///
    /// # Errors
    ///
    /// Returns an error if the group doesn't exist or persistence fails.
    pub fn delete_group_cascade(&mut self, id: Uuid) -> ConfigResult<()> {
        let parent_id = self
            .groups
            .get(&id)
            .ok_or_else(|| ConfigError::Validation {
                field: "id".to_string(),
                reason: format!("Group with ID {id} not found"),
            })?
            .parent_id;

        // Collect all groups to delete (this group and all descendants)
        let groups_to_delete = self.collect_descendant_groups(id);

        // Collect connections to delete
        let connections_to_delete: Vec<Uuid> = self
            .connections
            .iter()
            .filter(|(_, conn)| {
                conn.group_id
                    .is_some_and(|gid| groups_to_delete.contains(&gid))
            })
            .map(|(id, _)| *id)
            .collect();

        // Move connections to trash
        for conn_id in connections_to_delete {
            if let Some(conn) = self.connections.remove(&conn_id) {
                self.trash_connections.insert(conn_id, (conn, Utc::now()));
            }
        }

        // Move groups to trash
        for group_id in &groups_to_delete {
            if let Some(group) = self.groups.remove(group_id) {
                self.trash_groups.insert(*group_id, (group, Utc::now()));
            }
        }

        self.is_sorted = false;
        self.persist_groups()?;
        self.persist_connections()?;
        self.persist_trash()?;
        self.notify_sync_export(parent_id);

        Ok(())
    }

    /// Restores a group from trash
    ///
    /// If the parent group no longer exists, the group is restored at the root level.
    ///
    /// # Errors
    ///
    /// Returns an error if the group is not in trash.
    pub fn restore_group(&mut self, id: Uuid) -> ConfigResult<()> {
        if let Some((mut group, _)) = self.trash_groups.remove(&id) {
            // Check if parent still exists
            if let Some(parent_id) = group.parent_id
                && !self.groups.contains_key(&parent_id)
            {
                // Parent deleted, promote to root
                group.parent_id = None;
            }

            // Newer than the deletion, or Simple Sync would delete it again.
            group.touch();
            self.groups.insert(id, group);
            self.is_sorted = false;
            self.persist_groups()?;
            self.persist_trash()?;
            self.notify_sync_export(Some(id));
            Ok(())
        } else {
            Err(ConfigError::Validation {
                field: "id".to_string(),
                reason: format!("Group with ID {id} not found in trash"),
            })
        }
    }

    /// Returns all trashed connections (for credential cleanup before permanent deletion).
    #[must_use]
    pub fn list_trash_connections(&self) -> Vec<&Connection> {
        self.trash_connections.values().map(|(c, _)| c).collect()
    }

    /// Returns all trashed groups (for credential cleanup before permanent deletion).
    #[must_use]
    pub fn list_trash_groups(&self) -> Vec<&ConnectionGroup> {
        self.trash_groups.values().map(|(g, _)| g).collect()
    }

    /// Returns a trashed connection by ID, if it is in the trash.
    ///
    /// Callers need the stored connection to derive its vault lookup key before
    /// the trash entry is purged.
    #[must_use]
    pub fn get_trash_connection(&self, id: Uuid) -> Option<&Connection> {
        self.trash_connections.get(&id).map(|(c, _)| c)
    }

    /// Returns a trashed group by ID, if it is in the trash.
    #[must_use]
    pub fn get_trash_group(&self, id: Uuid) -> Option<&ConnectionGroup> {
        self.trash_groups.get(&id).map(|(g, _)| g)
    }

    /// Permanently removes one connection from the trash.
    ///
    /// Returns `true` when an entry was removed, `false` when the ID was not in
    /// the trash (already restored or already purged).
    ///
    /// # Errors
    ///
    /// Returns an error if persistence fails.
    pub fn purge_trash_connection(&mut self, id: Uuid) -> ConfigResult<bool> {
        if self.trash_connections.remove(&id).is_none() {
            return Ok(false);
        }
        self.persist_trash()?;
        Ok(true)
    }

    /// Permanently removes one group from the trash.
    ///
    /// Returns `true` when an entry was removed, `false` when the ID was not in
    /// the trash.
    ///
    /// # Errors
    ///
    /// Returns an error if persistence fails.
    pub fn purge_trash_group(&mut self, id: Uuid) -> ConfigResult<bool> {
        if self.trash_groups.remove(&id).is_none() {
            return Ok(false);
        }
        self.persist_trash()?;
        Ok(true)
    }

    /// Permanently deletes all items in trash
    ///
    /// # Errors
    ///
    /// Returns an error if persistence fails.
    pub fn empty_trash(&mut self) -> ConfigResult<()> {
        self.trash_connections.clear();
        self.trash_groups.clear();
        self.persist_trash()?;
        Ok(())
    }

    /// Collects a group and all its descendant groups
    fn collect_descendant_groups(&self, group_id: Uuid) -> Vec<Uuid> {
        // Build parent → children index for O(n) traversal instead of O(n²)
        let mut children_index: HashMap<Uuid, Vec<Uuid>> =
            HashMap::with_capacity(self.groups.len());
        for (id, group) in &self.groups {
            if let Some(parent) = group.parent_id {
                children_index.entry(parent).or_default().push(*id);
            }
        }

        let mut result = vec![group_id];
        let mut visited = std::collections::HashSet::new();
        visited.insert(group_id);
        let mut to_process = vec![group_id];

        while let Some(current_id) = to_process.pop() {
            if let Some(children) = children_index.get(&current_id) {
                for &child_id in children {
                    if visited.insert(child_id) {
                        result.push(child_id);
                        to_process.push(child_id);
                    }
                }
            }
        }

        result
    }

    /// Counts connections in a group (including child groups)
    #[must_use]
    pub fn count_connections_in_group(&self, group_id: Uuid) -> usize {
        let groups = self.collect_descendant_groups(group_id);
        self.connections
            .values()
            .filter(|conn| conn.group_id.is_some_and(|gid| groups.contains(&gid)))
            .count()
    }

    /// Moves a group to a new parent
    ///
    /// # Arguments
    ///
    /// * `group_id` - The group to move
    /// * `new_parent_id` - The new parent (None for root level)
    ///
    /// # Errors
    ///
    /// Returns an error if the group doesn't exist, the new parent doesn't exist,
    /// or the move would create a cycle.
    pub fn move_group(&mut self, group_id: Uuid, new_parent_id: Option<Uuid>) -> ConfigResult<()> {
        // Verify group exists
        if !self.groups.contains_key(&group_id) {
            return Err(ConfigError::Validation {
                field: "group_id".to_string(),
                reason: format!("Group with ID {group_id} not found"),
            });
        }

        // Verify new parent exists (if specified)
        if let Some(parent_id) = new_parent_id {
            if !self.groups.contains_key(&parent_id) {
                return Err(ConfigError::Validation {
                    field: "new_parent_id".to_string(),
                    reason: format!("Parent group with ID {parent_id} not found"),
                });
            }

            // Check for cycles
            if self.would_create_cycle(group_id, parent_id) {
                return Err(ConfigError::Validation {
                    field: "new_parent_id".to_string(),
                    reason: "Moving group would create a cycle in the hierarchy".to_string(),
                });
            }
        }

        // Reject if the destination already has a child with the same name
        let group_name = self.groups[&group_id].name.clone();
        if self.sibling_group_name_exists(&group_name, new_parent_id, Some(group_id)) {
            return Err(ConfigError::Validation {
                field: "name".to_string(),
                reason: format!("Destination already contains a folder named '{group_name}'"),
            });
        }

        // Perform the move
        let mut old_parent = None;
        if let Some(group) = self.groups.get_mut(&group_id) {
            old_parent = std::mem::replace(&mut group.parent_id, new_parent_id);
            // Reparenting is synced content — bump the merge clock.
            group.touch();
        }

        // Reparenting invalidates the alphabetical layout, so clear the flag;
        // otherwise a later `sort_all()` would short-circuit on `is_sorted`.
        self.mark_unsorted();

        self.persist_groups()?;
        self.notify_sync_export(Some(group_id));
        self.notify_sync_export(old_parent);
        Ok(())
    }

    /// Moves a connection to a different group
    ///
    /// # Arguments
    ///
    /// * `connection_id` - The connection to move
    /// * `group_id` - The target group (None for ungrouped)
    ///
    /// # Errors
    ///
    /// Returns an error if the connection or group doesn't exist.
    pub fn move_connection_to_group(
        &mut self,
        connection_id: Uuid,
        group_id: Option<Uuid>,
    ) -> ConfigResult<()> {
        // Verify group exists (if specified)
        if let Some(gid) = group_id
            && !self.groups.contains_key(&gid)
        {
            return Err(ConfigError::Validation {
                field: "group_id".to_string(),
                reason: format!("Group with ID {gid} not found"),
            });
        }

        // Calculate the new sort_order (append to end of target group)
        let new_sort_order = self
            .connections
            .values()
            .filter(|c| c.group_id == group_id && c.id != connection_id)
            .map(|c| c.sort_order)
            .max()
            .map_or(0, |max| max + 1);

        let conn =
            self.connections
                .get_mut(&connection_id)
                .ok_or_else(|| ConfigError::Validation {
                    field: "connection_id".to_string(),
                    reason: format!("Connection with ID {connection_id} not found"),
                })?;

        let old_group = std::mem::replace(&mut conn.group_id, group_id);
        conn.sort_order = new_sort_order;
        conn.touch();

        // Reparenting invalidates the alphabetical layout, so clear the flag;
        // otherwise a later `sort_all()` would short-circuit on `is_sorted`.
        self.mark_unsorted();

        self.persist_connections()?;
        self.notify_sync_export(group_id);
        self.notify_sync_export(old_group);
        Ok(())
    }

    /// Gets a group by ID
    #[must_use]
    pub fn get_group(&self, id: Uuid) -> Option<&ConnectionGroup> {
        self.groups.get(&id)
    }

    /// Lists all groups
    #[must_use]
    pub fn list_groups(&self) -> Vec<&ConnectionGroup> {
        self.groups.values().collect()
    }

    /// Returns an owned copy of all groups in a single allocation
    ///
    /// More efficient than `list_groups().into_iter().cloned().collect()`
    /// because it avoids the intermediate `Vec<&ConnectionGroup>`.
    #[must_use]
    pub fn list_groups_owned(&self) -> Vec<ConnectionGroup> {
        let mut groups = Vec::with_capacity(self.groups.len());
        groups.extend(self.groups.values().cloned());
        groups
    }

    /// Gets all root-level groups
    #[must_use]
    pub fn get_root_groups(&self) -> Vec<&ConnectionGroup> {
        self.groups
            .values()
            .filter(|g| g.parent_id.is_none())
            .collect()
    }

    /// Gets all child groups of a parent
    #[must_use]
    pub fn get_child_groups(&self, parent_id: Uuid) -> Vec<&ConnectionGroup> {
        self.groups
            .values()
            .filter(|g| g.parent_id == Some(parent_id))
            .collect()
    }

    /// Returns the total number of groups
    #[must_use]
    pub fn group_count(&self) -> usize {
        self.groups.len()
    }

    // ========== Search and Filtering ==========

    /// Searches connections by query string
    ///
    /// Matches against name, host, tags, and group path.
    /// Case-insensitive matching.
    ///
    /// # Arguments
    ///
    /// * `query` - The search query string
    ///
    /// # Returns
    ///
    /// A vector of references to matching connections
    #[must_use]
    pub fn search(&self, query: &str) -> Vec<&Connection> {
        let query_lower = query.to_lowercase();

        self.connections
            .values()
            .filter(|conn| {
                // Match name
                if conn.name.to_lowercase().contains(&query_lower) {
                    return true;
                }

                // Match host
                if conn.host.to_lowercase().contains(&query_lower) {
                    return true;
                }

                // Match tags
                if conn
                    .tags
                    .iter()
                    .any(|tag| tag.to_lowercase().contains(&query_lower))
                {
                    return true;
                }

                // Match group path
                if let Some(group_id) = conn.group_id
                    && let Some(path) = self.get_group_path(group_id)
                    && path.to_lowercase().contains(&query_lower)
                {
                    return true;
                }

                false
            })
            .collect()
    }

    /// Filters connections by tag
    ///
    /// Returns all connections that have the specified tag.
    /// Case-insensitive matching.
    #[must_use]
    pub fn filter_by_tag(&self, tag: &str) -> Vec<&Connection> {
        self.connections
            .values()
            .filter(|conn| conn.tags.iter().any(|t| eq_ignore_case(t, tag)))
            .collect()
    }

    /// Filters connections by multiple tags (AND logic)
    ///
    /// Returns connections that have ALL specified tags.
    #[must_use]
    pub fn filter_by_tags(&self, tags: &[String]) -> Vec<&Connection> {
        self.connections
            .values()
            .filter(|conn| {
                tags.iter()
                    .all(|wanted| conn.tags.iter().any(|t| eq_ignore_case(t, wanted)))
            })
            .collect()
    }

    /// Gets all unique tags across all connections
    #[must_use]
    pub fn get_all_tags(&self) -> Vec<String> {
        let mut tags: Vec<String> = self
            .connections
            .values()
            .flat_map(|c| c.tags.clone())
            .collect();

        tags.sort();
        tags.dedup();
        tags
    }

    // ========== Group Path Utilities ==========

    /// Gets the full path of a group (e.g., "Production/Web Servers")
    #[must_use]
    pub fn get_group_path(&self, group_id: Uuid) -> Option<String> {
        let mut path_parts = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut current_id = Some(group_id);

        // Walk up the hierarchy. A cycle of parents, which merging two
        // processes' group lists can leave behind, ends the walk.
        while let Some(id) = current_id {
            if !seen.insert(id) {
                break;
            }
            if let Some(group) = self.groups.get(&id) {
                path_parts.push(group.name.clone());
                current_id = group.parent_id;
            } else {
                break;
            }
        }

        if path_parts.is_empty() {
            None
        } else {
            path_parts.reverse();
            Some(path_parts.join("/"))
        }
    }

    /// Checks if moving a group would create a cycle
    fn would_create_cycle(&self, group_id: Uuid, new_parent_id: Uuid) -> bool {
        // A cycle would be created if new_parent_id is a descendant of group_id
        // (or is group_id itself)
        if group_id == new_parent_id {
            return true;
        }

        let mut seen = std::collections::HashSet::new();
        let mut current_id = Some(new_parent_id);
        while let Some(id) = current_id {
            if id == group_id {
                return true;
            }
            // A cycle the data already has, without `group_id` on it, ends
            // the walk (see `get_group_path`).
            if !seen.insert(id) {
                return false;
            }
            current_id = self.groups.get(&id).and_then(|g| g.parent_id);
        }

        false
    }

    /// Validates that the group hierarchy is acyclic
    ///
    /// Returns true if the hierarchy is valid (no cycles).
    #[must_use]
    pub fn validate_hierarchy(&self) -> bool {
        for group in self.groups.values() {
            let mut visited = std::collections::HashSet::new();
            let mut current_id = Some(group.id);

            while let Some(id) = current_id {
                if !visited.insert(id) {
                    // We've seen this ID before - cycle detected
                    return false;
                }
                current_id = self.groups.get(&id).and_then(|g| g.parent_id);
            }
        }

        true
    }

    // ========== Cloud Sync Export Trigger ==========

    /// Wires up the export channel so that Master group changes are
    /// forwarded to [`SyncManager`](crate::sync::SyncManager).
    ///
    /// The sender should come from
    /// [`SyncManager::create_export_channel`](crate::sync::SyncManager::create_export_channel).
    pub fn set_export_sender(&mut self, tx: mpsc::UnboundedSender<Uuid>) {
        self.export_tx = Some(tx);
    }

    /// Checks whether the given group belongs to a Master sync tree and,
    /// if so, sends the root group's ID through the export channel.
    ///
    /// The walk is: `group_id` → parent → … → root. If the root has
    /// `sync_mode == Master`, its ID is sent to the export channel so
    /// that [`SyncManager`](crate::sync::SyncManager) can schedule a
    /// debounced export.
    fn notify_sync_export(&self, group_id: Option<Uuid>) {
        let Some(ref tx) = self.export_tx else {
            return;
        };
        let Some(start_id) = group_id else {
            return;
        };

        // Walk up to the root group
        let mut current_id = start_id;
        let mut visited = std::collections::HashSet::new();
        loop {
            if !visited.insert(current_id) {
                // Cycle detected — bail out
                return;
            }
            let Some(group) = self.groups.get(&current_id) else {
                return;
            };
            if let Some(parent_id) = group.parent_id {
                current_id = parent_id;
            } else {
                // Reached root
                if group.sync_mode == SyncMode::Master
                    && let Err(e) = tx.send(current_id)
                {
                    tracing::warn!(
                        %current_id,
                        "Sync export channel closed: {e}"
                    );
                }
                return;
            }
        }
    }

    // ========== Persistence ==========

    /// Starts deferring connection persistence until
    /// [`Self::end_persist_batch`].
    ///
    /// Each mutation otherwise sends a clone of the whole connection list to
    /// the persistence worker, so importing N entries costs O(N²) on the
    /// calling (GTK) thread. In-memory state, trash and group persistence are
    /// unchanged; only the snapshot is held back. Calls must be paired and do
    /// not nest.
    pub fn begin_persist_batch(&mut self) {
        self.persist_deferred.store(true, Ordering::Relaxed);
    }

    /// Ends [`Self::begin_persist_batch`] and sends ONE snapshot if any
    /// mutation asked for one meanwhile.
    pub fn end_persist_batch(&mut self) {
        self.persist_deferred.store(false, Ordering::Relaxed);
        if self.persist_pending.swap(false, Ordering::Relaxed) {
            // `persist_connections` cannot fail: it only hands over a snapshot.
            let _ = self.persist_connections();
        }
    }

    /// Persists all connections to storage asynchronously
    /// Persists all connections to storage asynchronously (debounced)
    fn persist_connections(&self) -> ConfigResult<()> {
        if self.persist_deferred.load(Ordering::Relaxed) {
            self.persist_pending.store(true, Ordering::Relaxed);
            return Ok(());
        }
        // Send latest snapshot via watch channel; worker will debounce and save
        self.conn_tx
            .send_replace(Some(self.list_connections_owned()));

        Ok(())
    }

    /// Persists all groups to storage asynchronously (debounced)
    fn persist_groups(&self) -> ConfigResult<()> {
        // Send latest snapshot via watch channel; worker will debounce and save
        self.group_tx.send_replace(Some(self.list_groups_owned()));

        Ok(())
    }

    /// Merges what other processes wrote to disk into memory.
    ///
    /// The files are read, merged by id with what is in memory against what this
    /// process last saw (see [`crate::config::merge`]), and memory is replaced
    /// when the result differs. Call it when `connections.toml`, `groups.toml` or
    /// `trash.toml` changed under this process, for instance after a
    /// `rustconn-cli add`. The returned [`ReloadOutcome`] says which lists
    /// changed, so a view of them can be rebuilt.
    ///
    /// When memory changes, the merged state is queued for saving too: a snapshot
    /// queued earlier predates the reload, and saving it would undo the merge.
    ///
    /// Never waits for a disk write: when a save is in progress the call returns
    /// [`ReloadOutcome::skipped`] and the caller tries again.
    ///
    /// # Errors
    ///
    /// Returns an error if a file exists but cannot be parsed; memory is left as
    /// it was.
    pub fn reload_from_disk(&mut self) -> ConfigResult<ReloadOutcome> {
        let (
            Some(mut base_conns),
            Some(mut base_groups),
            Some(mut trash_conn_base),
            Some(mut trash_group_base),
        ) = (
            try_lock_base(&self.bases.connections),
            try_lock_base(&self.bases.groups),
            try_lock_base(&self.bases.trash_connections),
            try_lock_base(&self.bases.trash_groups),
        )
        else {
            return Ok(ReloadOutcome {
                skipped: true,
                ..ReloadOutcome::default()
            });
        };

        let theirs_conns = self.config_manager.load_connections()?;
        let theirs_groups = self.config_manager.load_groups()?;
        let (theirs_trash_conns, theirs_trash_groups) = self.config_manager.load_trash()?;

        let mut outcome = ReloadOutcome::default();

        let mine = self.list_connections_owned();
        let merged = merge_three_way(&base_conns, &mine, &theirs_conns);
        if !same_entries(&merged, &mine) {
            self.connections = merged.into_iter().map(|c| (c.id, c)).collect();
            self.is_sorted = false;
            outcome.connections_changed = true;
        }
        *base_conns = theirs_conns;

        let mine = self.list_groups_owned();
        let merged = merge_three_way(&base_groups, &mine, &theirs_groups);
        if !same_entries(&merged, &mine) {
            self.groups = merged.into_iter().map(|g| (g.id, g)).collect();
            outcome.groups_changed = true;
        }
        *base_groups = theirs_groups;

        let mine: Vec<_> = self.trash_connections.values().cloned().collect();
        let merged = merge_three_way(&trash_conn_base, &mine, &theirs_trash_conns);
        if !same_entries(&merged, &mine) {
            self.trash_connections = merged.into_iter().map(|e| (e.0.id, e)).collect();
            outcome.trash_changed = true;
        }
        *trash_conn_base = theirs_trash_conns;

        let mine: Vec<_> = self.trash_groups.values().cloned().collect();
        let merged = merge_three_way(&trash_group_base, &mine, &theirs_trash_groups);
        if !same_entries(&merged, &mine) {
            self.trash_groups = merged.into_iter().map(|e| (e.0.id, e)).collect();
            outcome.trash_changed = true;
        }
        *trash_group_base = theirs_trash_groups;

        // Still holding the bases, so a save cannot slip in between the new
        // bases and the snapshots that match them.
        if outcome.connections_changed {
            self.persist_connections()?;
        }
        if outcome.groups_changed {
            self.persist_groups()?;
        }
        if outcome.trash_changed {
            self.persist_trash()?;
        }

        Ok(outcome)
    }

    /// Persists trash asynchronously (debounced)
    fn persist_trash(&self) -> ConfigResult<()> {
        let connections: Vec<_> = self.trash_connections.values().cloned().collect();
        let groups: Vec<_> = self.trash_groups.values().cloned().collect();

        // Send latest snapshot via watch channel; worker will debounce and save
        self.trash_tx.send_replace(Some((connections, groups)));

        Ok(())
    }

    /// Flushes any pending persistence operations immediately
    ///
    /// This should be called before application exit to ensure all data is saved.
    ///
    /// All three files are attempted even when one fails, and each pending
    /// snapshot is cleared only after its write succeeds. Both matter on the
    /// shutdown path, which is the main caller: the previous version took each
    /// snapshot out of its `watch` channel *before* awaiting the write, then used
    /// `?`, so a failure on `connections.toml` discarded that snapshot **and**
    /// returned before groups and trash were written at all — three files lost to
    /// one error, with a single `tracing::error!` to show for it.
    ///
    /// # Errors
    /// Returns the first `ConfigError` encountered, after attempting all three.
    pub async fn flush_persistence(&self) -> ConfigResult<()> {
        let mut first_error = None;

        // `borrow()` rather than `send_replace(None)`: a snapshot that failed to
        // write stays in the channel, so a later flush — or the debounce worker —
        // can still get it to disk.
        let pending_conns = self.conn_tx.borrow().clone();
        if let Some(conns) = pending_conns {
            match self
                .config_manager
                .save_connections_merged_async(Arc::clone(&self.bases.connections), move || {
                    Some(conns)
                })
                .await
            {
                Ok(()) => {
                    self.conn_tx.send_replace(None);
                }
                Err(e) => {
                    tracing::error!(%e, "Failed to flush connections");
                    first_error = Some(e);
                }
            }
        }

        let pending_groups = self.group_tx.borrow().clone();
        if let Some(groups) = pending_groups {
            match self
                .config_manager
                .save_groups_merged_async(Arc::clone(&self.bases.groups), move || Some(groups))
                .await
            {
                Ok(()) => {
                    self.group_tx.send_replace(None);
                }
                Err(e) => {
                    tracing::error!(%e, "Failed to flush groups");
                    first_error = first_error.or(Some(e));
                }
            }
        }

        let pending_trash = self.trash_tx.borrow().clone();
        if let Some((conns, groups)) = pending_trash {
            match self
                .config_manager
                .save_trash_merged_async(
                    Arc::clone(&self.bases.trash_connections),
                    Arc::clone(&self.bases.trash_groups),
                    move || Some((conns, groups)),
                )
                .await
            {
                Ok(()) => {
                    self.trash_tx.send_replace(None);
                }
                Err(e) => {
                    tracing::error!(%e, "Failed to flush trash");
                    first_error = first_error.or(Some(e));
                }
            }
        }

        match first_error {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    /// Reloads connections and groups from storage
    ///
    /// # Errors
    ///
    /// Returns an error if loading fails.
    pub fn reload(&mut self) -> ConfigResult<()> {
        let connections_vec = self.config_manager.load_connections()?;
        let groups_vec = self.config_manager.load_groups()?;

        self.connections = connections_vec.into_iter().map(|c| (c.id, c)).collect();

        self.groups = groups_vec.into_iter().map(|g| (g.id, g)).collect();

        Ok(())
    }

    // ========== Sorting Operations ==========

    /// Sorts connections within a specific group alphabetically by name
    ///
    /// Updates the `sort_order` field for each connection in the group.
    /// Connections in other groups are not affected.
    ///
    /// # Arguments
    ///
    /// * `group_id` - The ID of the group to sort
    ///
    /// # Errors
    ///
    /// Returns an error if the group doesn't exist or persistence fails.
    pub fn sort_group(&mut self, group_id: Uuid) -> ConfigResult<()> {
        // Verify group exists
        if !self.groups.contains_key(&group_id) {
            return Err(ConfigError::Validation {
                field: "group_id".to_string(),
                reason: format!("Group with ID {group_id} not found"),
            });
        }

        // Get connections in this group and sort them
        let mut group_connections: Vec<_> = self
            .connections
            .values()
            .filter(|c| c.group_id == Some(group_id))
            .map(|c| c.id)
            .collect();

        // Sort by name (case-insensitive). sort_by_cached_key computes each
        // lowercase key once instead of on every comparator call.
        group_connections.sort_by_cached_key(|id| {
            self.connections
                .get(id)
                .map(|c| c.name.to_lowercase())
                .unwrap_or_default()
        });

        // Update sort_order for each connection
        for (idx, conn_id) in group_connections.iter().enumerate() {
            if let Some(conn) = self.connections.get_mut(conn_id) {
                #[expect(
                    clippy::cast_possible_wrap,
                    reason = "value range fits the target signed type by construction in this code path"
                )]
                {
                    conn.sort_order = idx as i32;
                }
                conn.touch();
            }
        }

        // Reordering a group invalidates the "fully alphabetically sorted"
        // assumption, so clear the flag; otherwise a later `sort_all()` would
        // short-circuit on its `is_sorted` guard and silently do nothing.
        self.is_sorted = false;

        self.persist_connections()?;
        Ok(())
    }

    /// Clears the `is_sorted` optimisation guard so the next `sort_all()` re-sorts
    /// instead of short-circuiting. Call from every path that reorders or reparents.
    fn mark_unsorted(&mut self) {
        self.is_sorted = false;
    }

    /// Sorts all groups and their connections alphabetically
    ///
    /// This method:
    /// 1. Sorts root-level groups alphabetically
    /// 2. Sorts connections within each group alphabetically
    /// 3. Sorts ungrouped connections alphabetically
    ///
    /// # Errors
    ///
    /// Returns an error if persistence fails.
    pub fn sort_all(&mut self) -> ConfigResult<()> {
        if self.is_sorted {
            return Ok(());
        }

        // Sort root groups
        let mut root_groups: Vec<_> = self
            .groups
            .values()
            .filter(|g| g.parent_id.is_none())
            .map(|g| g.id)
            .collect();

        Self::sort_ids_by_name(&mut root_groups, &self.groups, |g| &g.name);
        for (idx, group_id) in root_groups.iter().enumerate() {
            if let Some(group) = self.groups.get_mut(group_id) {
                #[expect(
                    clippy::cast_possible_wrap,
                    reason = "value range fits the target signed type by construction in this code path"
                )]
                {
                    group.sort_order = idx as i32;
                }
            }
        }

        // Sort connections within each group (including nested groups)
        let all_group_ids: Vec<Uuid> = self.groups.keys().copied().collect();
        for group_id in all_group_ids {
            // Sort child groups within this group
            let mut child_groups: Vec<_> = self
                .groups
                .values()
                .filter(|g| g.parent_id == Some(group_id))
                .map(|g| g.id)
                .collect();

            Self::sort_ids_by_name(&mut child_groups, &self.groups, |g| &g.name);
            for (idx, child_id) in child_groups.iter().enumerate() {
                if let Some(group) = self.groups.get_mut(child_id) {
                    #[expect(
                        clippy::cast_possible_wrap,
                        reason = "value range fits the target signed type by construction in this code path"
                    )]
                    {
                        group.sort_order = idx as i32;
                    }
                }
            }

            // Sort connections in this group
            let mut group_connections: Vec<_> = self
                .connections
                .values()
                .filter(|c| c.group_id == Some(group_id))
                .map(|c| c.id)
                .collect();

            Self::sort_ids_by_name(&mut group_connections, &self.connections, |c| &c.name);
            for (idx, conn_id) in group_connections.iter().enumerate() {
                if let Some(conn) = self.connections.get_mut(conn_id) {
                    #[expect(
                        clippy::cast_possible_wrap,
                        reason = "value range fits the target signed type by construction in this code path"
                    )]
                    {
                        conn.sort_order = idx as i32;
                    }
                    conn.touch();
                }
            }
        }

        // Sort ungrouped connections
        let mut ungrouped: Vec<_> = self
            .connections
            .values()
            .filter(|c| c.group_id.is_none())
            .map(|c| c.id)
            .collect();

        Self::sort_ids_by_name(&mut ungrouped, &self.connections, |c| &c.name);
        for (idx, conn_id) in ungrouped.iter().enumerate() {
            if let Some(conn) = self.connections.get_mut(conn_id) {
                #[expect(
                    clippy::cast_possible_wrap,
                    reason = "value range fits the target signed type by construction in this code path"
                )]
                {
                    conn.sort_order = idx as i32;
                }
                conn.touch();
            }
        }

        self.is_sorted = true;
        self.persist_groups()?;
        self.persist_connections()?;
        Ok(())
    }

    /// Sorts a list of IDs by the lowercase name of the corresponding item in the map.
    ///
    /// Uses `sort_by_cached_key` to avoid repeated `to_lowercase()` allocations
    /// during comparisons (O(n) allocations instead of O(n log n)).
    fn sort_ids_by_name<T>(ids: &mut [Uuid], map: &HashMap<Uuid, T>, get_name: fn(&T) -> &str) {
        ids.sort_by_cached_key(|id| {
            map.get(id)
                .map(|v| get_name(v).to_lowercase())
                .unwrap_or_default()
        });
    }

    /// Updates the `last_connected` timestamp for a connection
    ///
    /// Sets the `last_connected` field to the current time. This should be called
    /// when a connection is initiated.
    ///
    /// # Arguments
    ///
    /// * `connection_id` - The ID of the connection to update
    ///
    /// # Errors
    ///
    /// Returns an error if the connection doesn't exist or persistence fails.
    pub fn update_last_connected(&mut self, connection_id: Uuid) -> ConfigResult<()> {
        let conn =
            self.connections
                .get_mut(&connection_id)
                .ok_or_else(|| ConfigError::Validation {
                    field: "connection_id".to_string(),
                    reason: format!("Connection with ID {connection_id} not found"),
                })?;

        conn.last_connected = Some(Utc::now());
        conn.touch();

        self.persist_connections()?;
        Ok(())
    }

    /// Sorts all connections by `last_connected` timestamp (most recent first)
    ///
    /// Connections with a `last_connected` timestamp are sorted in descending order
    /// (most recently used first). Connections without a timestamp are placed at
    /// the end, sorted alphabetically by name.
    ///
    /// # Errors
    ///
    /// Returns an error if persistence fails.
    pub fn sort_by_recent(&mut self) -> ConfigResult<()> {
        // Get all connection IDs
        let mut conn_ids: Vec<Uuid> = self.connections.keys().copied().collect();

        // Sort by last_connected descending, then by name for those without timestamp
        conn_ids.sort_by(|a, b| {
            let conn_a = self.connections.get(a);
            let conn_b = self.connections.get(b);

            match (
                conn_a.and_then(|c| c.last_connected),
                conn_b.and_then(|c| c.last_connected),
            ) {
                // Both have timestamps - sort descending (most recent first)
                (Some(time_a), Some(time_b)) => time_b.cmp(&time_a),
                // Only a has timestamp - a comes first
                (Some(_), None) => std::cmp::Ordering::Less,
                // Only b has timestamp - b comes first
                (None, Some(_)) => std::cmp::Ordering::Greater,
                // Neither has timestamp - sort by name
                (None, None) => {
                    let name_a = conn_a.map(|c| c.name.to_lowercase()).unwrap_or_default();
                    let name_b = conn_b.map(|c| c.name.to_lowercase()).unwrap_or_default();
                    name_a.cmp(&name_b)
                }
            }
        });

        // Update sort_order for all connections
        for (idx, conn_id) in conn_ids.iter().enumerate() {
            if let Some(conn) = self.connections.get_mut(conn_id) {
                #[expect(
                    clippy::cast_possible_wrap,
                    reason = "value range fits the target signed type by construction in this code path"
                )]
                {
                    conn.sort_order = idx as i32;
                }
                conn.touch();
            }
        }

        // Sorting by recency reorders connections away from the alphabetical
        // layout, so clear the flag; otherwise a subsequent `sort_all()` would
        // return early on its `is_sorted` guard and the sidebar would stay in
        // recency order (the reported "A-Z does nothing" bug).
        self.is_sorted = false;

        self.persist_connections()?;
        Ok(())
    }

    // ========== Drag-Drop Reordering Operations ==========

    /// Reorders a connection to be positioned after another connection
    ///
    /// Both connections must be in the same group. The source connection
    /// will be placed immediately after the target connection in sort order.
    ///
    /// # Arguments
    ///
    /// * `connection_id` - The connection to move
    /// * `target_id` - The connection to position after
    ///
    /// # Errors
    ///
    /// Returns an error if either connection doesn't exist, they're in different
    /// groups, or persistence fails.
    pub fn reorder_connection(&mut self, connection_id: Uuid, target_id: Uuid) -> ConfigResult<()> {
        self.reorder_connection_relative(connection_id, target_id, false)
    }

    /// Reorders a connection to be positioned immediately before another one.
    ///
    /// The counterpart of [`Self::reorder_connection`], for a drop on the upper
    /// half of a row.
    ///
    /// # Errors
    ///
    /// Returns an error if either connection doesn't exist, they're in different
    /// groups, or persistence fails.
    pub fn reorder_connection_before(
        &mut self,
        connection_id: Uuid,
        target_id: Uuid,
    ) -> ConfigResult<()> {
        self.reorder_connection_relative(connection_id, target_id, true)
    }

    /// Places `connection_id` next to `target_id`, before it or after it.
    fn reorder_connection_relative(
        &mut self,
        connection_id: Uuid,
        target_id: Uuid,
        before: bool,
    ) -> ConfigResult<()> {
        // Verify both connections exist
        let source_group = self
            .connections
            .get(&connection_id)
            .ok_or_else(|| ConfigError::Validation {
                field: "connection_id".to_string(),
                reason: format!("Connection with ID {connection_id} not found"),
            })?
            .group_id;

        let target_group = self
            .connections
            .get(&target_id)
            .ok_or_else(|| ConfigError::Validation {
                field: "target_id".to_string(),
                reason: format!("Connection with ID {target_id} not found"),
            })?
            .group_id;

        // Verify they're in the same group
        if source_group != target_group {
            return Err(ConfigError::Validation {
                field: "group_id".to_string(),
                reason: "Connections must be in the same group for reordering".to_string(),
            });
        }

        // Get target's sort_order
        let target_sort_order = self.connections.get(&target_id).map_or(0, |c| c.sort_order);

        // Get all connections in the same group, sorted by sort_order
        let mut group_connections: Vec<_> = self
            .connections
            .values()
            .filter(|c| c.group_id == source_group && c.id != connection_id)
            .map(|c| (c.id, c.sort_order))
            .collect();

        group_connections.sort_by_key(|(_, order)| *order);

        // Find the position to insert (before or after target)
        let insert_pos = group_connections
            .iter()
            .position(|(id, _)| *id == target_id)
            .map_or(group_connections.len(), |p| p + usize::from(!before));

        // Insert the source connection at the new position
        group_connections.insert(insert_pos, (connection_id, target_sort_order));

        // Update sort_order for all connections in the group
        for (idx, (conn_id, _)) in group_connections.iter().enumerate() {
            if let Some(conn) = self.connections.get_mut(conn_id) {
                #[expect(
                    clippy::cast_possible_wrap,
                    reason = "value range fits the target signed type by construction in this code path"
                )]
                {
                    conn.sort_order = idx as i32;
                }
                conn.touch();
            }
        }

        // Reordering invalidates the alphabetical layout, so clear the flag;
        // otherwise a later `sort_all()` would short-circuit on `is_sorted`.
        self.mark_unsorted();

        self.persist_connections()?;
        Ok(())
    }

    /// Reorders a group to be positioned after another group
    ///
    /// Both groups must be at the same level (same parent). The source group
    /// will be placed immediately after the target group in sort order.
    ///
    /// # Arguments
    ///
    /// * `group_id` - The group to move
    /// * `target_id` - The group to position after
    ///
    /// # Errors
    ///
    /// Returns an error if either group doesn't exist, they have different
    /// parents, or persistence fails.
    pub fn reorder_group(&mut self, group_id: Uuid, target_id: Uuid) -> ConfigResult<()> {
        self.reorder_group_relative(group_id, target_id, false)
    }

    /// Reorders a group to be positioned immediately before another group.
    ///
    /// The counterpart of [`Self::reorder_group`], for a drop on the top edge of
    /// a folder row.
    ///
    /// # Errors
    ///
    /// Returns an error if either group doesn't exist, they have different
    /// parents, or persistence fails.
    pub fn reorder_group_before(&mut self, group_id: Uuid, target_id: Uuid) -> ConfigResult<()> {
        self.reorder_group_relative(group_id, target_id, true)
    }

    /// Places `group_id` next to `target_id`, before it or after it.
    fn reorder_group_relative(
        &mut self,
        group_id: Uuid,
        target_id: Uuid,
        before: bool,
    ) -> ConfigResult<()> {
        // Verify both groups exist
        let source_parent = self
            .groups
            .get(&group_id)
            .ok_or_else(|| ConfigError::Validation {
                field: "group_id".to_string(),
                reason: format!("Group with ID {group_id} not found"),
            })?
            .parent_id;

        let target_parent = self
            .groups
            .get(&target_id)
            .ok_or_else(|| ConfigError::Validation {
                field: "target_id".to_string(),
                reason: format!("Group with ID {target_id} not found"),
            })?
            .parent_id;

        // Verify they have the same parent
        if source_parent != target_parent {
            return Err(ConfigError::Validation {
                field: "parent_id".to_string(),
                reason: "Groups must have the same parent for reordering".to_string(),
            });
        }

        // Get target's sort_order
        let target_sort_order = self.groups.get(&target_id).map_or(0, |g| g.sort_order);

        // Get all sibling groups, sorted by sort_order
        let mut sibling_groups: Vec<_> = self
            .groups
            .values()
            .filter(|g| g.parent_id == source_parent && g.id != group_id)
            .map(|g| (g.id, g.sort_order))
            .collect();

        sibling_groups.sort_by_key(|(_, order)| *order);

        // Find the position to insert (before or after target)
        let insert_pos = sibling_groups
            .iter()
            .position(|(id, _)| *id == target_id)
            .map_or(sibling_groups.len(), |p| p + usize::from(!before));

        // Insert the source group at the new position
        sibling_groups.insert(insert_pos, (group_id, target_sort_order));

        // Update sort_order for all sibling groups
        for (idx, (gid, _)) in sibling_groups.iter().enumerate() {
            if let Some(group) = self.groups.get_mut(gid) {
                #[expect(
                    clippy::cast_possible_wrap,
                    reason = "value range fits the target signed type by construction in this code path"
                )]
                {
                    group.sort_order = idx as i32;
                }
            }
        }

        // Reordering invalidates the alphabetical layout, so clear the flag;
        // otherwise a later `sort_all()` would short-circuit on `is_sorted`.
        self.mark_unsorted();

        self.persist_groups()?;
        Ok(())
    }

    // ========== Connection Naming Operations ==========

    /// Generates a unique name for a connection
    ///
    /// If the base name already exists, appends a protocol suffix (e.g., "server (RDP)").
    /// If that still exists, appends a numeric suffix (e.g., "server (RDP) 2").
    ///
    /// # Arguments
    ///
    /// * `base_name` - The desired name for the connection
    /// * `protocol` - The protocol type for the connection
    ///
    /// # Returns
    ///
    /// A unique name that doesn't conflict with existing connections
    #[must_use]
    pub fn generate_unique_name(
        &self,
        base_name: &str,
        protocol: crate::models::ProtocolType,
    ) -> String {
        // Check if base name is unique
        if !self.name_exists(base_name, None) {
            return base_name.to_string();
        }

        // Try with protocol suffix
        let name_with_protocol = format!("{base_name} ({protocol})");
        if !self.name_exists(&name_with_protocol, None) {
            return name_with_protocol;
        }

        // Try with numeric suffix
        let mut counter = 2u32;
        loop {
            let name_with_number = format!("{name_with_protocol} {counter}");
            if !self.name_exists(&name_with_number, None) {
                return name_with_number;
            }
            counter += 1;
            // Safety limit to prevent infinite loop
            if counter > 1000 {
                // Fall back to UUID suffix
                return format!("{} ({})", base_name, uuid::Uuid::new_v4());
            }
        }
    }

    /// Checks if a connection name already exists
    ///
    /// # Arguments
    ///
    /// * `name` - The name to check
    /// * `exclude_id` - Optional ID to exclude from the check (for updates)
    ///
    /// # Returns
    ///
    /// `true` if a connection with this name exists (excluding the specified ID)
    #[must_use]
    pub fn name_exists(&self, name: &str, exclude_id: Option<Uuid>) -> bool {
        self.connections
            .values()
            .any(|c| c.name.eq_ignore_ascii_case(name) && (exclude_id != Some(c.id)))
    }

    /// Checks if a name needs deduplication
    ///
    /// # Arguments
    ///
    /// * `name` - The name to check
    /// * `exclude_id` - Optional ID to exclude from the check
    ///
    /// # Returns
    ///
    /// `true` if the name conflicts with an existing connection
    #[must_use]
    pub fn needs_deduplication(&self, name: &str, exclude_id: Option<Uuid>) -> bool {
        self.name_exists(name, exclude_id)
    }

    /// Normalizes a connection name by removing auto-generated suffixes if the base name is now unique
    ///
    /// Auto-generated suffixes follow the pattern:
    /// - " (PROTOCOL)" - e.g., " (SSH)", " (RDP)", " (VNC)"
    /// - " (PROTOCOL) N" - e.g., " (SSH) 2", " (RDP) 3"
    ///
    /// # Arguments
    ///
    /// * `name` - The current name of the connection
    /// * `connection_id` - The ID of the connection being renamed (to exclude from uniqueness check)
    ///
    /// # Returns
    ///
    /// The normalized name with suffix removed if the base name is now unique,
    /// otherwise returns the original name
    #[must_use]
    pub fn normalize_name(&self, name: &str, connection_id: Uuid) -> String {
        // Try to extract base name by removing auto-generated suffixes
        if let Some(base_name) = Self::extract_base_name(name) {
            // Check if the base name is now unique (excluding this connection)
            if !self.name_exists(&base_name, Some(connection_id)) {
                return base_name;
            }
        }

        // Return original name if no normalization possible
        name.to_string()
    }

    /// Extracts the base name from a potentially suffixed name
    ///
    /// Handles patterns like:
    /// - "server (SSH)" -> "server"
    /// - "server (RDP) 2" -> "server"
    /// - "server" -> None (no suffix to remove)
    fn extract_base_name(name: &str) -> Option<String> {
        // Pattern: "base (PROTOCOL) N" or "base (PROTOCOL)"
        let protocols = ["SSH", "RDP", "VNC", "SPICE", "Zero Trust"];

        for protocol in protocols {
            // Check for " (PROTOCOL) N" pattern
            let suffix_with_number = format!(" ({protocol}) ");
            if let Some(pos) = name.find(&suffix_with_number) {
                // Verify the rest is a number
                let after_suffix = &name[pos + suffix_with_number.len()..];
                if after_suffix.chars().all(|c| c.is_ascii_digit()) && !after_suffix.is_empty() {
                    return Some(name[..pos].to_string());
                }
            }

            // Check for " (PROTOCOL)" pattern at the end
            let suffix = format!(" ({protocol})");
            if name.ends_with(&suffix) {
                return Some(name[..name.len() - suffix.len()].to_string());
            }
        }

        None
    }
}

/// Case-insensitive string equality without allocating.
///
/// Used by the tag filters, which compare a user's tag against every tag on
/// every connection. The previous `a.to_lowercase() == b.to_lowercase()`
/// allocated a `String` per tag per call; this compares the two
/// `char::to_lowercase` expansions directly. Unicode-aware (so `"Ä" == "ä"`),
/// unlike `eq_ignore_ascii_case`, matching the old `to_lowercase` behaviour.
fn eq_ignore_case(a: &str, b: &str) -> bool {
    let mut a_lower = a.chars().flat_map(char::to_lowercase);
    let mut b_lower = b.chars().flat_map(char::to_lowercase);
    loop {
        match (a_lower.next(), b_lower.next()) {
            (Some(x), Some(y)) if x == y => {}
            (None, None) => return true,
            _ => return false,
        }
    }
}

/// Keeps the `protocol_config` fields the connection editor has no widget for.
///
/// The editor rebuilds the whole config, so these come back as defaults: MOSH
/// `custom_args`, the `username` of Cloudflare Access / Teleport / Tailscale,
/// RDP `script_paste_via_clipboard` (always rebuilt as `true`) and a Kubernetes
/// shell outside the editor's four choices. A default value means "not
/// supplied" and the stored one stays.
// ponytail: an update cannot reset these to their default; the CLI writes the
// file directly, so only `update_connection` callers see this.
fn preserve_hidden_protocol_fields(existing: &ProtocolConfig, updated: &mut ProtocolConfig) {
    use crate::models::ZeroTrustProviderConfig as Zt;
    match (existing, updated) {
        (ProtocolConfig::Mosh(old), ProtocolConfig::Mosh(new)) => {
            if new.custom_args.is_empty() {
                new.custom_args.clone_from(&old.custom_args);
            }
        }
        (ProtocolConfig::Rdp(old), ProtocolConfig::Rdp(new)) => {
            new.script_paste_via_clipboard &= old.script_paste_via_clipboard;
        }
        (ProtocolConfig::Kubernetes(old), ProtocolConfig::Kubernetes(new)) => {
            const EDITOR_SHELLS: [&str; 4] = ["/bin/sh", "/bin/bash", "/bin/ash", "/bin/zsh"];
            if new.shell == "/bin/sh" && !EDITOR_SHELLS.contains(&old.shell.as_str()) {
                new.shell.clone_from(&old.shell);
            }
        }
        (ProtocolConfig::ZeroTrust(old), ProtocolConfig::ZeroTrust(new)) => {
            match (&old.provider_config, &mut new.provider_config) {
                (Zt::CloudflareAccess(o), Zt::CloudflareAccess(n)) if n.username.is_none() => {
                    n.username.clone_from(&o.username);
                }
                (Zt::Teleport(o), Zt::Teleport(n)) if n.username.is_none() => {
                    n.username.clone_from(&o.username);
                }
                (Zt::TailscaleSsh(o), Zt::TailscaleSsh(n)) if n.username.is_none() => {
                    n.username.clone_from(&o.username);
                }
                _ => {}
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;
    use crate::models::{ProtocolConfig, SshConfig};

    fn create_test_manager() -> (ConnectionManager, TempDir) {
        let temp_dir = TempDir::new().unwrap();
        let config_manager = ConfigManager::with_config_dir(temp_dir.path().to_path_buf());
        let manager = ConnectionManager::new_empty(config_manager);
        (manager, temp_dir)
    }

    /// A manager that loaded `initial` from disk, as the GUI does at startup, and
    /// the `ConfigManager` another process (the CLI) would write through.
    fn loaded_manager(initial: &[Connection]) -> (ConnectionManager, ConfigManager, TempDir) {
        let temp_dir = TempDir::new().unwrap();
        let other_process = ConfigManager::with_config_dir(temp_dir.path().to_path_buf());
        other_process.save_connections(initial).unwrap();
        let manager = ConnectionManager::new(other_process.clone()).unwrap();
        (manager, other_process, temp_dir)
    }

    fn saved_names(config: &ConfigManager) -> Vec<String> {
        let mut names: Vec<String> = config
            .load_connections()
            .unwrap()
            .into_iter()
            .map(|c| c.name)
            .collect();
        names.sort();
        names
    }

    #[tokio::test]
    async fn import_connection_keeps_an_invalid_entry_that_create_connection_from_rejects() {
        let (mut manager, _temp) = create_test_manager();
        let bad = Connection::new_ssh(String::new(), String::new(), 0);

        assert!(manager.create_connection_from(bad.clone()).is_err());
        let id = manager.import_connection(bad).unwrap();

        let stored = manager.get_connection(id).unwrap();
        assert_eq!((stored.port, stored.host.as_str()), (0, ""));
    }

    fn ssh(name: &str) -> Connection {
        Connection::new_ssh(name.to_string(), "h".to_string(), 22)
    }

    /// D2-01: a batch sends one snapshot with every entry, none before the end.
    #[tokio::test]
    async fn persist_batch_sends_one_snapshot_at_the_end() {
        let (mut manager, _temp) = create_test_manager();
        manager.begin_persist_batch();
        for i in 0..5 {
            manager.import_connection(ssh(&format!("c{i}"))).unwrap();
            assert!(manager.conn_tx.borrow().is_none(), "snapshot sent early");
        }
        manager.end_persist_batch();
        let sent = manager.conn_tx.borrow().clone().expect("snapshot sent");
        assert_eq!(sent.len(), 5);
        assert_eq!(manager.list_connections().len(), 5);
    }

    /// An empty batch must not send a snapshot, and later edits persist again.
    #[tokio::test]
    async fn persist_batch_without_changes_sends_nothing_and_ends_cleanly() {
        let (mut manager, _temp) = create_test_manager();
        manager.begin_persist_batch();
        manager.end_persist_batch();
        assert!(manager.conn_tx.borrow().is_none());
        manager.import_connection(ssh("after")).unwrap();
        assert_eq!(manager.conn_tx.borrow().as_ref().map(Vec::len), Some(1));
    }

    /// The reported bug: the GUI held a stale list, a `rustconn-cli add` wrote
    /// the file, and the GUI's next save replaced it, dropping the new entry.
    #[tokio::test]
    async fn a_save_keeps_a_connection_another_process_added() {
        let a = ssh("a");
        let (mut manager, other_process, _temp) = loaded_manager(std::slice::from_ref(&a));

        other_process
            .save_connections(&[a, ssh("from-cli")])
            .unwrap();
        manager.create_connection_from(ssh("from-gui")).unwrap();
        manager.flush_persistence().await.unwrap();

        assert_eq!(
            saved_names(&other_process),
            ["a", "from-cli", "from-gui"],
            "the entry the other process added must survive the save"
        );
    }

    #[tokio::test]
    async fn a_group_another_process_added_survives_a_save() {
        let (mut manager, other_process, _temp) = loaded_manager(&[]);

        other_process
            .save_groups(&[ConnectionGroup::new("from-cli".to_string())])
            .unwrap();
        manager.create_group("from-gui".to_string()).unwrap();
        manager.flush_persistence().await.unwrap();

        let mut names: Vec<_> = other_process
            .load_groups()
            .unwrap()
            .into_iter()
            .map(|g| g.name)
            .collect();
        names.sort();
        assert_eq!(names, ["from-cli", "from-gui"]);
    }

    #[tokio::test]
    async fn reload_applies_what_another_process_added_and_removed() {
        let a = ssh("a");
        let b = ssh("b");
        let (mut manager, other_process, _temp) = loaded_manager(&[a.clone(), b]);

        other_process
            .save_connections(&[a, ssh("from-cli")])
            .unwrap();
        let outcome = manager.reload_from_disk().unwrap();

        assert!(outcome.connections_changed);
        assert!(!outcome.skipped);
        let mut names: Vec<_> = manager
            .list_connections()
            .iter()
            .map(|c| c.name.clone())
            .collect();
        names.sort();
        assert_eq!(names, ["a", "from-cli"]);

        // The removal must not be undone by the next save.
        manager.flush_persistence().await.unwrap();
        assert_eq!(saved_names(&other_process), ["a", "from-cli"]);
    }

    #[tokio::test]
    async fn reload_keeps_a_local_edit_that_is_not_saved_yet() {
        let a = ssh("a");
        let (mut manager, other_process, _temp) = loaded_manager(std::slice::from_ref(&a));

        let mut edited = a.clone();
        edited.name = "a-edited".to_string();
        manager.update_connection(a.id, edited).unwrap();
        other_process
            .save_connections(&[a, ssh("from-cli")])
            .unwrap();

        manager.reload_from_disk().unwrap();
        manager.flush_persistence().await.unwrap();

        assert_eq!(saved_names(&other_process), ["a-edited", "from-cli"]);
    }

    #[tokio::test]
    async fn a_local_deletion_is_not_undone_by_a_stale_file() {
        let a = ssh("a");
        let b = ssh("b");
        let (mut manager, other_process, _temp) = loaded_manager(&[a, b.clone()]);

        manager.delete_connection(b.id).unwrap();
        manager.flush_persistence().await.unwrap();

        assert_eq!(saved_names(&other_process), ["a"]);
        assert_eq!(
            manager.get_trash_connection(b.id).map(|c| c.name.as_str()),
            Some("b")
        );
    }

    /// A subgroup made inside a Master tree has to reach the export; it used to
    /// wait for some other change to the tree.
    #[tokio::test]
    async fn a_subgroup_in_a_master_tree_is_announced_for_export() {
        let (mut manager, _temp) = create_test_manager();
        let mut master = ConnectionGroup::new("master".to_string());
        master.sync_mode = SyncMode::Master;
        let master_id = manager.create_group_from(master).unwrap();
        let middle = manager
            .create_group_with_parent("middle".to_string(), master_id)
            .unwrap();

        let (tx, mut rx) = mpsc::unbounded_channel();
        manager.set_export_sender(tx);
        manager
            .create_group_with_parent("leaf".to_string(), middle)
            .unwrap();

        assert_eq!(rx.try_recv().ok(), Some(master_id));
    }

    #[tokio::test]
    async fn reload_with_nothing_new_changes_nothing() {
        let a = ssh("a");
        let (mut manager, _other_process, _temp) = loaded_manager(std::slice::from_ref(&a));

        let outcome = manager.reload_from_disk().unwrap();

        assert!(!outcome.any_changed());
        assert!(!outcome.skipped);
        assert_eq!(manager.connection_count(), 1);
    }

    /// Every change inside a Master tree asks for an export of it, a removal or a
    /// move out of it included, and recording that export asks for no other.
    #[tokio::test]
    async fn changes_in_a_master_tree_ask_for_an_export() {
        let (mut manager, _temp) = create_test_manager();
        let mut root = ConnectionGroup::new("Team".to_string());
        root.sync_mode = SyncMode::Master;
        let root = manager.create_group_from(root).unwrap();
        let sub = manager
            .create_group_with_parent("Web".to_string(), root)
            .unwrap();
        let other = manager.create_group("Local".to_string()).unwrap();
        let conn = manager
            .create_connection_from(Connection::new_ssh("srv".into(), "host".into(), 22))
            .unwrap();

        let (tx, mut rx) = mpsc::unbounded_channel();
        manager.set_export_sender(tx);
        let mut asked = || {
            let mut any = false;
            while let Ok(id) = rx.try_recv() {
                assert_eq!(id, root);
                any = true;
            }
            any
        };

        manager.move_connection_to_group(conn, Some(sub)).unwrap();
        assert!(asked(), "moved in");
        manager.move_connection_to_group(conn, None).unwrap();
        assert!(asked(), "moved out");
        let mut edited = manager.get_connection(conn).unwrap().clone();
        edited.group_id = Some(sub);
        manager.update_connection(conn, edited.clone()).unwrap();
        assert!(asked(), "edited into the group");
        edited.group_id = Some(other);
        manager.update_connection(conn, edited).unwrap();
        assert!(asked(), "edited out of the group");

        manager.move_group(sub, Some(other)).unwrap();
        assert!(asked(), "subgroup moved out");
        manager.move_group(sub, Some(root)).unwrap();
        assert!(asked(), "subgroup moved in");
        manager.delete_group(sub).unwrap();
        assert!(asked(), "subgroup deleted");
        manager.restore_group(sub).unwrap();
        assert!(asked(), "subgroup restored");
        manager.delete_group_cascade(sub).unwrap();
        assert!(asked(), "subgroup deleted with its connections");

        manager
            .record_group_sync(root, Utc::now(), Some("team.rcn".to_string()))
            .unwrap();
        assert!(!asked(), "recording an export asked for another one");
        let group = manager.get_group(root).unwrap();
        assert!(group.last_synced_at.is_some());
        assert_eq!(group.sync_file.as_deref(), Some("team.rcn"));
    }

    #[tokio::test]
    async fn a_synced_version_keeps_its_time_and_a_restored_entry_gets_a_new_one() {
        let (mut manager, _temp) = create_test_manager();
        let id = manager
            .create_connection_from(Connection::new_ssh("srv".into(), "host".into(), 22))
            .unwrap();
        let mut remote = manager.get_connection(id).unwrap().clone();
        remote.host = "other".into();
        remote.updated_at = Utc::now() - chrono::Duration::hours(1);
        manager
            .update_connection_from_sync(id, remote.clone())
            .unwrap();
        let stored = manager.get_connection(id).unwrap();
        assert_eq!(stored.host, "other");
        assert_eq!(stored.updated_at, remote.updated_at);

        let group = manager.create_group("g".to_string()).unwrap();
        manager.delete_connection(id).unwrap();
        manager.delete_group(group).unwrap();
        let deleted_at = Utc::now();
        manager.restore_connection(id).unwrap();
        manager.restore_group(group).unwrap();
        assert!(manager.get_connection(id).unwrap().updated_at >= deleted_at);
        assert!(manager.get_group(group).unwrap().updated_at >= deleted_at);
    }

    #[tokio::test]
    async fn test_create_connection() {
        let (mut manager, _temp) = create_test_manager();

        let id = manager
            .create_connection(
                "Test Server".to_string(),
                "example.com".to_string(),
                22,
                ProtocolConfig::Ssh(SshConfig::default()),
            )
            .unwrap();

        assert_eq!(manager.connection_count(), 1);
        let conn = manager.get_connection(id).unwrap();
        assert_eq!(conn.name, "Test Server");
        assert_eq!(conn.host, "example.com");
        assert_eq!(conn.port, 22);
        // Issue #352: a new connection follows the global monitoring switch.
        assert!(conn.monitoring_config.is_none());
        assert_eq!(manager.monitoring_override_count(), 0);
    }

    /// The connection editor rebuilds a `Connection` from its widgets, and
    /// the group editor may rebuild a group; saving either must not drop the
    /// Group Sync link an import recorded, or the next rename on the Master
    /// would be a delete + create again.
    #[tokio::test]
    async fn editing_keeps_the_group_sync_link() {
        let (mut manager, _temp) = create_test_manager();
        let origin = Uuid::new_v4();

        let mut conn = Connection::new_ssh("a".to_string(), "h".to_string(), 22);
        conn.sync_origin_id = Some(origin);
        let conn_id = manager.create_connection_from(conn).unwrap();
        let rebuilt = Connection::new_ssh("a2".to_string(), "h".to_string(), 22);
        manager.update_connection(conn_id, rebuilt).unwrap();
        assert_eq!(
            manager.get_connection(conn_id).unwrap().sync_origin_id,
            Some(origin)
        );

        let mut group = ConnectionGroup::new("g".to_string());
        group.sync_origin_id = Some(origin);
        let group_id = manager.create_group_from(group).unwrap();
        manager
            .update_group(group_id, ConnectionGroup::new("g2".to_string()))
            .unwrap();
        assert_eq!(
            manager.get_group(group_id).unwrap().sync_origin_id,
            Some(origin)
        );
    }

    /// The trash is the Undo buffer, not a sidebar folder: everything the
    /// sidebar lists comes from `list_connections`/`list_groups`, which must
    /// never include trashed items, also after a restart with a non-empty
    /// `trash.toml`. The sidebar's Trash row is built separately, from the trash lists.
    #[tokio::test]
    async fn trashed_items_stay_out_of_live_lists_after_restart() {
        let temp = TempDir::new().unwrap();
        let cfg = || ConfigManager::with_config_dir(temp.path().to_path_buf());
        let mut manager = ConnectionManager::new(cfg()).unwrap();
        let conn = manager
            .create_connection(
                "Gone".to_string(),
                "gone.example.com".to_string(),
                22,
                ProtocolConfig::Ssh(SshConfig::default()),
            )
            .unwrap();
        let group = manager.create_group("GoneGroup".to_string()).unwrap();
        manager.delete_connection(conn).unwrap();
        manager.delete_group(group).unwrap();
        manager.flush_persistence().await.unwrap();

        let reloaded = ConnectionManager::new(cfg()).unwrap();
        assert!(reloaded.list_connections().iter().all(|c| c.id != conn));
        assert!(reloaded.list_groups().iter().all(|g| g.id != group));
        assert!(reloaded.get_trash_connection(conn).is_some());
        assert!(reloaded.get_trash_group(group).is_some());
    }

    /// Another device restores an entry this one has in the trash, and Simple Sync
    /// creates it here again. Left in the trash, the old copy could be restored
    /// over the current one and, dated now, win on every other device.
    #[tokio::test]
    async fn an_entry_that_comes_back_leaves_the_trash() {
        let temp = TempDir::new().unwrap();
        let cfg = || ConfigManager::with_config_dir(temp.path().to_path_buf());
        let mut manager = ConnectionManager::new(cfg()).unwrap();
        let conn = Connection::new_ssh("old".into(), "old.example.com".into(), 22);
        let conn_id = manager.create_connection_from(conn.clone()).unwrap();
        let group = ConnectionGroup::new("old".into());
        let group_id = manager.create_group_from(group.clone()).unwrap();
        manager.delete_connection(conn_id).unwrap();
        manager.delete_group(group_id).unwrap();
        manager.flush_persistence().await.unwrap();

        let name = "current".to_string();
        manager
            .create_connection_from(Connection {
                name: name.clone(),
                ..conn
            })
            .unwrap();
        manager
            .create_group_from(ConnectionGroup { name, ..group })
            .unwrap();
        manager.flush_persistence().await.unwrap();

        let mut reloaded = ConnectionManager::new(cfg()).unwrap();
        for manager in [&mut manager, &mut reloaded] {
            assert!(manager.restore_connection(conn_id).is_err());
            assert!(manager.restore_group(group_id).is_err());
            assert_eq!(manager.get_connection(conn_id).unwrap().name, "current");
            assert_eq!(manager.get_group(group_id).unwrap().name, "current");
        }
    }

    #[tokio::test]
    async fn purge_trash_connection_removes_only_the_named_entry() {
        let (mut manager, _temp) = create_test_manager();

        let keep = manager
            .create_connection(
                "Keep".to_string(),
                "keep.example.com".to_string(),
                22,
                ProtocolConfig::Ssh(SshConfig::default()),
            )
            .unwrap();
        let purge = manager
            .create_connection(
                "Purge".to_string(),
                "purge.example.com".to_string(),
                22,
                ProtocolConfig::Ssh(SshConfig::default()),
            )
            .unwrap();

        manager.delete_connection(keep).unwrap();
        manager.delete_connection(purge).unwrap();
        assert_eq!(manager.list_trash_connections().len(), 2);

        // The purge needs the stored connection to derive its vault key.
        assert_eq!(
            manager.get_trash_connection(purge).map(|c| c.name.as_str()),
            Some("Purge")
        );

        assert!(manager.purge_trash_connection(purge).unwrap());
        assert!(manager.get_trash_connection(purge).is_none());
        assert!(manager.get_trash_connection(keep).is_some());

        // Restoring the untouched entry must still work.
        manager.restore_connection(keep).unwrap();
        assert!(manager.get_connection(keep).is_some());
    }

    #[tokio::test]
    async fn purge_trash_connection_is_a_no_op_after_restore() {
        // This is the Undo path: the entry is out of the trash by the time the
        // toast dismisses, so the purge must not fail or touch anything.
        let (mut manager, _temp) = create_test_manager();

        let id = manager
            .create_connection(
                "Test Server".to_string(),
                "example.com".to_string(),
                22,
                ProtocolConfig::Ssh(SshConfig::default()),
            )
            .unwrap();

        manager.delete_connection(id).unwrap();
        manager.restore_connection(id).unwrap();

        assert!(!manager.purge_trash_connection(id).unwrap());
        assert!(manager.get_connection(id).is_some());
    }

    #[tokio::test]
    async fn purge_trash_group_removes_only_the_named_entry() {
        let (mut manager, _temp) = create_test_manager();

        let group_id = manager.create_group("Doomed".to_string()).unwrap();
        manager.delete_group(group_id).unwrap();

        assert_eq!(
            manager.get_trash_group(group_id).map(|g| g.name.as_str()),
            Some("Doomed")
        );
        assert!(manager.purge_trash_group(group_id).unwrap());
        assert!(manager.get_trash_group(group_id).is_none());
        assert!(!manager.purge_trash_group(group_id).unwrap());
    }

    /// Delete Permanently… on a cascade-deleted group leaves its connections in
    /// the trash. Restoring one must bring it back at the root, not under a
    /// group id that no longer exists (the sidebar would list it nowhere).
    #[tokio::test]
    async fn restore_connection_after_its_group_was_purged_lands_at_root() {
        let (mut manager, _temp) = create_test_manager();

        let group_id = manager.create_group("Doomed".to_string()).unwrap();
        let conn_id = manager
            .create_connection(
                "Child".to_string(),
                "child.example.com".to_string(),
                22,
                ProtocolConfig::Ssh(SshConfig::default()),
            )
            .unwrap();
        manager
            .move_connection_to_group(conn_id, Some(group_id))
            .unwrap();
        manager.delete_group_cascade(group_id).unwrap();
        assert_eq!(
            manager
                .get_trash_connection(conn_id)
                .and_then(|c| c.group_id),
            Some(group_id)
        );

        assert!(manager.purge_trash_group(group_id).unwrap());
        manager.restore_connection(conn_id).unwrap();

        let restored = manager.get_connection(conn_id).unwrap();
        assert_eq!(restored.group_id, None);
        assert!(manager.get_ungrouped().iter().any(|c| c.id == conn_id));
    }

    /// Restoring a child before its still-trashed group must keep the group:
    /// moving it to the root would also drop the group path from its vault
    /// key, and its saved password could no longer be found.
    #[tokio::test]
    async fn restore_connection_before_its_trashed_group_keeps_the_group() {
        let (mut manager, _temp) = create_test_manager();

        let group_id = manager.create_group("Trashed".to_string()).unwrap();
        let conn_id = manager
            .create_connection(
                "Child".to_string(),
                "child.example.com".to_string(),
                22,
                ProtocolConfig::Ssh(SshConfig::default()),
            )
            .unwrap();
        manager
            .move_connection_to_group(conn_id, Some(group_id))
            .unwrap();
        manager.delete_group_cascade(group_id).unwrap();

        manager.restore_connection(conn_id).unwrap();
        assert_eq!(
            manager.get_connection(conn_id).unwrap().group_id,
            Some(group_id)
        );

        manager.restore_group(group_id).unwrap();
        assert!(manager.get_group(group_id).is_some());
        assert_eq!(
            manager.get_connection(conn_id).unwrap().group_id,
            Some(group_id)
        );
    }

    #[tokio::test]
    async fn restore_connection_keeps_a_live_group() {
        let (mut manager, _temp) = create_test_manager();

        let group_id = manager.create_group("Alive".to_string()).unwrap();
        let conn_id = manager
            .create_connection(
                "Child".to_string(),
                "child.example.com".to_string(),
                22,
                ProtocolConfig::Ssh(SshConfig::default()),
            )
            .unwrap();
        manager
            .move_connection_to_group(conn_id, Some(group_id))
            .unwrap();
        manager.delete_connection(conn_id).unwrap();
        manager.restore_connection(conn_id).unwrap();

        assert_eq!(
            manager.get_connection(conn_id).unwrap().group_id,
            Some(group_id)
        );
    }

    #[tokio::test]
    async fn test_update_connection() {
        let (mut manager, _temp) = create_test_manager();

        let id = manager
            .create_connection(
                "Test Server".to_string(),
                "example.com".to_string(),
                22,
                ProtocolConfig::Ssh(SshConfig::default()),
            )
            .unwrap();

        let mut updated = manager.get_connection(id).unwrap().clone();
        updated.name = "Updated Server".to_string();
        updated.host = "new.example.com".to_string();

        manager.update_connection(id, updated).unwrap();

        let conn = manager.get_connection(id).unwrap();
        assert_eq!(conn.name, "Updated Server");
        assert_eq!(conn.host, "new.example.com");
    }

    /// Editing only the name must keep the protocol fields the editor cannot show.
    #[tokio::test]
    async fn update_keeps_protocol_fields_the_editor_has_no_widget_for() {
        use crate::models::{
            TeleportConfig, ZeroTrustConfig, ZeroTrustProvider, ZeroTrustProviderConfig,
        };
        let (mut manager, _temp) = create_test_manager();

        let mut mosh = Connection::new_mosh("m".into(), "h".into(), 22);
        if let ProtocolConfig::Mosh(c) = &mut mosh.protocol_config {
            c.custom_args = vec!["--local".into()];
        }
        let mut rdp = Connection::new_rdp("r".into(), "h".into(), 3389);
        if let ProtocolConfig::Rdp(c) = &mut rdp.protocol_config {
            c.script_paste_via_clipboard = false;
        }
        let mut k8s = Connection::new_kubernetes("k".into());
        if let ProtocolConfig::Kubernetes(c) = &mut k8s.protocol_config {
            c.shell = "/usr/bin/fish".into();
        }
        let mut zt = Connection::new_ssh("z".into(), "h".into(), 22);
        zt.protocol_config = ProtocolConfig::ZeroTrust(ZeroTrustConfig {
            provider: ZeroTrustProvider::Teleport,
            provider_config: ZeroTrustProviderConfig::Teleport(TeleportConfig {
                host: "h".into(),
                username: Some("root".into()),
                cluster: None,
            }),
            custom_args: Vec::new(),
        });

        for stored in [mosh, rdp, k8s, zt] {
            let id = manager.create_connection_from(stored.clone()).unwrap();
            // What the editor sends back: the hidden fields at their defaults.
            let mut edited = stored.clone();
            match &mut edited.protocol_config {
                ProtocolConfig::Mosh(c) => c.custom_args.clear(),
                ProtocolConfig::Rdp(c) => c.script_paste_via_clipboard = true,
                ProtocolConfig::Kubernetes(c) => c.shell = "/bin/sh".into(),
                ProtocolConfig::ZeroTrust(ZeroTrustConfig {
                    provider_config: ZeroTrustProviderConfig::Teleport(t),
                    ..
                }) => t.username = None,
                _ => unreachable!(),
            }
            edited.name = "renamed".into();
            manager.update_connection(id, edited).unwrap();
            assert_eq!(
                manager.get_connection(id).unwrap().protocol_config,
                stored.protocol_config
            );
        }
    }

    #[tokio::test]
    async fn test_delete_connection() {
        let (mut manager, _temp) = create_test_manager();

        let id = manager
            .create_connection(
                "Test Server".to_string(),
                "example.com".to_string(),
                22,
                ProtocolConfig::Ssh(SshConfig::default()),
            )
            .unwrap();

        assert_eq!(manager.connection_count(), 1);
        manager.delete_connection(id).unwrap();
        assert_eq!(manager.connection_count(), 0);
        assert!(manager.get_connection(id).is_none());
    }

    #[tokio::test]
    async fn test_create_group() {
        let (mut manager, _temp) = create_test_manager();

        let id = manager.create_group("Production".to_string()).unwrap();

        assert_eq!(manager.group_count(), 1);
        let group = manager.get_group(id).unwrap();
        assert_eq!(group.name, "Production");
        assert!(group.parent_id.is_none());
    }

    #[tokio::test]
    async fn test_create_group_with_parent() {
        let (mut manager, _temp) = create_test_manager();

        let parent_id = manager.create_group("Production".to_string()).unwrap();
        let child_id = manager
            .create_group_with_parent("Web Servers".to_string(), parent_id)
            .unwrap();

        let child = manager.get_group(child_id).unwrap();
        assert_eq!(child.parent_id, Some(parent_id));
    }

    #[tokio::test]
    async fn test_delete_group_moves_connections() {
        let (mut manager, _temp) = create_test_manager();

        let group_id = manager.create_group("Production".to_string()).unwrap();
        let conn_id = manager
            .create_connection(
                "Test Server".to_string(),
                "example.com".to_string(),
                22,
                ProtocolConfig::Ssh(SshConfig::default()),
            )
            .unwrap();

        manager
            .move_connection_to_group(conn_id, Some(group_id))
            .unwrap();
        assert_eq!(
            manager.get_connection(conn_id).unwrap().group_id,
            Some(group_id)
        );

        manager.delete_group(group_id).unwrap();
        assert!(manager.get_connection(conn_id).unwrap().group_id.is_none());
    }

    #[tokio::test]
    async fn delete_group_keeps_the_effective_environment_on_members() {
        use crate::models::effective_environment;

        let (mut manager, _temp) = create_test_manager();
        let top = manager.create_group("Top".to_string()).unwrap();
        let mid = manager
            .create_group_with_parent("Mid".to_string(), top)
            .unwrap();
        let sub = manager
            .create_group_with_parent("Sub".to_string(), mid)
            .unwrap();
        let mut top_group = manager.get_group(top).unwrap().clone();
        top_group.environment = Environment::Production;
        manager.update_group(top, top_group).unwrap();
        let in_mid = manager
            .create_connection(
                "a".into(),
                "h".into(),
                22,
                ProtocolConfig::Ssh(SshConfig::default()),
            )
            .unwrap();
        manager.move_connection_to_group(in_mid, Some(mid)).unwrap();

        // Deleting the middle group: the connection is ungrouped, the child
        // group moves under `top`; both keep Production.
        manager.delete_group(mid).unwrap();
        let groups = manager.list_groups_owned();
        let conn = manager.get_connection(in_mid).unwrap();
        assert_eq!(
            effective_environment(conn, &groups),
            Environment::Production
        );
        assert_eq!(
            crate::models::effective_group_environment(sub, &groups),
            Environment::Production
        );

        // Deleting the Production group itself: the child group keeps it.
        manager.delete_group(top).unwrap();
        let groups = manager.list_groups_owned();
        assert_eq!(
            crate::models::effective_group_environment(sub, &groups),
            Environment::Production
        );
    }

    #[tokio::test]
    async fn delete_group_without_environment_changes_nothing() {
        let (mut manager, _temp) = create_test_manager();
        let g = manager.create_group("Plain".to_string()).unwrap();
        let c = manager
            .create_connection(
                "a".into(),
                "h".into(),
                22,
                ProtocolConfig::Ssh(SshConfig::default()),
            )
            .unwrap();
        manager.move_connection_to_group(c, Some(g)).unwrap();
        manager.delete_group(g).unwrap();
        assert!(manager.get_connection(c).unwrap().environment.is_inherit());
    }

    #[tokio::test]
    async fn test_move_group_prevents_cycle() {
        let (mut manager, _temp) = create_test_manager();

        let parent_id = manager.create_group("Parent".to_string()).unwrap();
        let child_id = manager
            .create_group_with_parent("Child".to_string(), parent_id)
            .unwrap();

        // Try to make parent a child of child (would create cycle)
        let result = manager.move_group(parent_id, Some(child_id));
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_search_by_name() {
        let (mut manager, _temp) = create_test_manager();

        manager
            .create_connection(
                "Production Server".to_string(),
                "prod.example.com".to_string(),
                22,
                ProtocolConfig::Ssh(SshConfig::default()),
            )
            .unwrap();

        manager
            .create_connection(
                "Development Server".to_string(),
                "dev.example.com".to_string(),
                22,
                ProtocolConfig::Ssh(SshConfig::default()),
            )
            .unwrap();

        let results = manager.search("production");
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].name, "Production Server");
    }

    #[tokio::test]
    async fn test_search_by_host() {
        let (mut manager, _temp) = create_test_manager();

        manager
            .create_connection(
                "Server 1".to_string(),
                "prod.example.com".to_string(),
                22,
                ProtocolConfig::Ssh(SshConfig::default()),
            )
            .unwrap();

        let results = manager.search("prod.example");
        assert_eq!(results.len(), 1);
    }

    #[tokio::test]
    async fn test_filter_by_tag() {
        let (mut manager, _temp) = create_test_manager();

        let id = manager
            .create_connection(
                "Server".to_string(),
                "example.com".to_string(),
                22,
                ProtocolConfig::Ssh(SshConfig::default()),
            )
            .unwrap();

        // Add tags
        if let Some(conn) = manager.get_connection_mut(id) {
            conn.tags = vec!["production".to_string(), "web".to_string()];
        }

        let results = manager.filter_by_tag("production");
        assert_eq!(results.len(), 1);

        let results = manager.filter_by_tag("staging");
        assert_eq!(results.len(), 0);
    }

    #[tokio::test]
    async fn test_get_group_path() {
        let (mut manager, _temp) = create_test_manager();

        let root_id = manager.create_group("Production".to_string()).unwrap();
        let child_id = manager
            .create_group_with_parent("Web Servers".to_string(), root_id)
            .unwrap();
        let grandchild_id = manager
            .create_group_with_parent("Frontend".to_string(), child_id)
            .unwrap();

        let path = manager.get_group_path(grandchild_id).unwrap();
        assert_eq!(path, "Production/Web Servers/Frontend");
    }

    /// A cycle of parents, which merging two processes' group lists can
    /// produce and the sidebar shows, must not hang a walk up the hierarchy.
    #[tokio::test]
    async fn group_walks_stop_at_a_parent_cycle() {
        let (mut manager, _temp) = create_test_manager();
        let a = manager.create_group("A".to_string()).unwrap();
        let b = manager
            .create_group_with_parent("B".to_string(), a)
            .unwrap();
        let other = manager.create_group("Other".to_string()).unwrap();
        // A under B under A, which no move through the manager allows.
        manager.groups.get_mut(&a).unwrap().parent_id = Some(b);

        assert_eq!(manager.get_group_path(b).as_deref(), Some("A/B"));
        assert!(!manager.would_create_cycle(other, b));
        assert!(manager.would_create_cycle(a, b));
    }

    #[tokio::test]
    async fn test_validate_hierarchy() {
        let (mut manager, _temp) = create_test_manager();

        manager.create_group("Root".to_string()).unwrap();
        assert!(manager.validate_hierarchy());
    }

    // ========== Connection Naming Tests ==========

    #[tokio::test]
    async fn test_generate_unique_name_no_conflict() {
        let (manager, _temp) = create_test_manager();

        let name = manager.generate_unique_name("server", crate::models::ProtocolType::Ssh);
        assert_eq!(name, "server");
    }

    #[tokio::test]
    async fn test_generate_unique_name_with_protocol_suffix() {
        let (mut manager, _temp) = create_test_manager();

        // Create a connection with the base name
        manager
            .create_connection(
                "server".to_string(),
                "example.com".to_string(),
                22,
                ProtocolConfig::Ssh(SshConfig::default()),
            )
            .unwrap();

        // Generate unique name for RDP connection with same base name
        let name = manager.generate_unique_name("server", crate::models::ProtocolType::Rdp);
        assert_eq!(name, "server (RDP)");
    }

    #[tokio::test]
    async fn test_generate_unique_name_with_numeric_suffix() {
        let (mut manager, _temp) = create_test_manager();

        // Create connections with base name and protocol suffix
        manager
            .create_connection(
                "server".to_string(),
                "example.com".to_string(),
                22,
                ProtocolConfig::Ssh(SshConfig::default()),
            )
            .unwrap();

        manager
            .create_connection(
                "server (SSH)".to_string(),
                "example2.com".to_string(),
                22,
                ProtocolConfig::Ssh(SshConfig::default()),
            )
            .unwrap();

        // Generate unique name - should get numeric suffix
        let name = manager.generate_unique_name("server", crate::models::ProtocolType::Ssh);
        assert_eq!(name, "server (SSH) 2");
    }

    #[tokio::test]
    async fn test_name_exists() {
        let (mut manager, _temp) = create_test_manager();

        let id = manager
            .create_connection(
                "Test Server".to_string(),
                "example.com".to_string(),
                22,
                ProtocolConfig::Ssh(SshConfig::default()),
            )
            .unwrap();

        // Name should exist
        assert!(manager.name_exists("Test Server", None));
        // Case insensitive
        assert!(manager.name_exists("test server", None));
        // Different name should not exist
        assert!(!manager.name_exists("Other Server", None));
        // Should not exist when excluding the connection
        assert!(!manager.name_exists("Test Server", Some(id)));
    }

    #[tokio::test]
    async fn test_normalize_name_removes_protocol_suffix() {
        let (mut manager, _temp) = create_test_manager();

        // Create a connection with protocol suffix
        let id = manager
            .create_connection(
                "server (SSH)".to_string(),
                "example.com".to_string(),
                22,
                ProtocolConfig::Ssh(SshConfig::default()),
            )
            .unwrap();

        // Base name "server" is now unique, so suffix should be removed
        let normalized = manager.normalize_name("server (SSH)", id);
        assert_eq!(normalized, "server");
    }

    #[tokio::test]
    async fn test_normalize_name_removes_numeric_suffix() {
        let (mut manager, _temp) = create_test_manager();

        // Create a connection with numeric suffix
        let id = manager
            .create_connection(
                "server (SSH) 2".to_string(),
                "example.com".to_string(),
                22,
                ProtocolConfig::Ssh(SshConfig::default()),
            )
            .unwrap();

        // Base name "server" is now unique, so suffix should be removed
        let normalized = manager.normalize_name("server (SSH) 2", id);
        assert_eq!(normalized, "server");
    }

    #[tokio::test]
    async fn test_normalize_name_keeps_suffix_when_conflict() {
        let (mut manager, _temp) = create_test_manager();

        // Create two connections
        manager
            .create_connection(
                "server".to_string(),
                "example.com".to_string(),
                22,
                ProtocolConfig::Ssh(SshConfig::default()),
            )
            .unwrap();

        let id2 = manager
            .create_connection(
                "server (SSH)".to_string(),
                "example2.com".to_string(),
                22,
                ProtocolConfig::Ssh(SshConfig::default()),
            )
            .unwrap();

        // Base name "server" is taken, so suffix should be kept
        let normalized = manager.normalize_name("server (SSH)", id2);
        assert_eq!(normalized, "server (SSH)");
    }

    #[test]
    fn test_extract_base_name() {
        // Test protocol suffix extraction
        assert_eq!(
            ConnectionManager::extract_base_name("server (SSH)"),
            Some("server".to_string())
        );
        assert_eq!(
            ConnectionManager::extract_base_name("server (RDP)"),
            Some("server".to_string())
        );
        assert_eq!(
            ConnectionManager::extract_base_name("server (VNC)"),
            Some("server".to_string())
        );
        assert_eq!(
            ConnectionManager::extract_base_name("server (SPICE)"),
            Some("server".to_string())
        );

        // Test numeric suffix extraction
        assert_eq!(
            ConnectionManager::extract_base_name("server (SSH) 2"),
            Some("server".to_string())
        );
        assert_eq!(
            ConnectionManager::extract_base_name("server (RDP) 10"),
            Some("server".to_string())
        );

        // Test no suffix
        assert_eq!(ConnectionManager::extract_base_name("server"), None);
        assert_eq!(ConnectionManager::extract_base_name("my server name"), None);

        // Test partial matches that shouldn't extract
        assert_eq!(
            ConnectionManager::extract_base_name("server (custom)"),
            None
        );
    }

    #[tokio::test]
    async fn test_debounced_persistence_and_flush() {
        use tokio::time::Duration;
        let (mut manager, temp_dir) = create_test_manager();

        // Create a connection
        let _id = manager
            .create_connection(
                "Debounced Connection".to_string(),
                "192.168.1.100".to_string(),
                22,
                ProtocolConfig::Ssh(SshConfig::default()),
            )
            .unwrap();

        let file_path = temp_dir.path().join("connections.toml");

        // Wait a bit (less than 2s)
        tokio::time::sleep(Duration::from_millis(100)).await;

        // Check file content - should NOT contain the new connection yet
        if file_path.exists() {
            let content = tokio::fs::read_to_string(&file_path).await.unwrap();
            assert!(
                !content.contains("Debounced Connection"),
                "Should be debounced"
            );
        }

        // Flush persistence
        manager.flush_persistence().await.unwrap();

        // Now it MUST ensure persistence
        assert!(file_path.exists(), "File should exist after flush");
        let content = tokio::fs::read_to_string(&file_path).await.unwrap();
        assert!(
            content.contains("Debounced Connection"),
            "Should persist after flush"
        );
    }

    /// Regression: pinning through the dedicated path is visible afterwards.
    ///
    /// The bug was that pinning went through `update_connection`, whose
    /// preservation block reset `is_pinned` to the old value, so the Favorites
    /// group never appeared. `toggle_pin` must actually flip and persist it.
    #[tokio::test]
    async fn toggle_pin_is_visible_in_the_connection_list() {
        let (mut manager, _temp) = create_test_manager();

        let id = manager
            .create_connection(
                "Pinnable".to_string(),
                "example.com".to_string(),
                22,
                ProtocolConfig::Ssh(SshConfig::default()),
            )
            .unwrap();
        assert!(!manager.get_connection(id).unwrap().is_pinned);

        manager.toggle_pin(id).unwrap();
        assert!(
            manager.get_connection(id).unwrap().is_pinned,
            "toggle_pin must set is_pinned so the Favorites group renders"
        );
        assert!(
            manager.list_connections().iter().any(|c| c.is_pinned),
            "a pinned connection must appear in the list the sidebar filters"
        );

        manager.toggle_pin(id).unwrap();
        let conn = manager.get_connection(id).unwrap();
        assert!(!conn.is_pinned, "toggling again must unpin");
        assert_eq!(conn.pin_order, 0, "unpinning resets pin_order");
    }

    /// Editing an unrelated field must not clear the favorite.
    ///
    /// This is why `update_connection` preserves `is_pinned` and pinning has its
    /// own path: the two requirements coexist rather than fight.
    #[tokio::test]
    async fn update_connection_preserves_pin_state() {
        let (mut manager, _temp) = create_test_manager();

        let id = manager
            .create_connection(
                "Edited".to_string(),
                "example.com".to_string(),
                22,
                ProtocolConfig::Ssh(SshConfig::default()),
            )
            .unwrap();
        manager.toggle_pin(id).unwrap();
        assert!(manager.get_connection(id).unwrap().is_pinned);

        // Simulate the edit dialog: it does not expose pin state, so the
        // Connection it submits has is_pinned == false by default.
        let mut edited = manager.get_connection(id).unwrap().clone();
        edited.is_pinned = false;
        edited.pin_order = 0;
        edited.host = "renamed.example.com".to_string();
        manager.update_connection(id, edited).unwrap();

        let conn = manager.get_connection(id).unwrap();
        assert_eq!(conn.host, "renamed.example.com", "the edit must apply");
        assert!(
            conn.is_pinned,
            "editing an unrelated field must not clear the favorite"
        );
    }

    /// The editor builds a fresh `Connection` with defaults for the fields it
    /// has no widget for (`window_mode`, `remember_window_position`,
    /// `is_dynamic`, `post_login_scripts`); an edit must not reset them.
    #[tokio::test]
    async fn update_connection_preserves_fields_without_editor_widgets() {
        let (mut manager, _temp) = create_test_manager();
        let id = manager
            .create_connection(
                "Original".to_string(),
                "example.com".to_string(),
                22,
                ProtocolConfig::Ssh(SshConfig::default()),
            )
            .unwrap();
        let mut stored = manager.get_connection(id).unwrap().clone();
        stored.window_mode = WindowMode::External;
        stored.remember_window_position = true;
        stored.is_dynamic = true;
        stored.automation.post_login_scripts = vec!["echo hi".to_string()];
        manager.update_connection(id, stored.clone()).unwrap();

        // Editor-style update: fresh Connection, only the name differs.
        let mut fresh = Connection::new(
            "Renamed".to_string(),
            stored.host.clone(),
            stored.port,
            stored.protocol_config,
        );
        fresh.id = id;
        manager.update_connection(id, fresh).unwrap();

        let after = manager.get_connection(id).unwrap();
        assert_eq!(after.name, "Renamed");
        assert_eq!(after.window_mode, WindowMode::External);
        assert!(after.remember_window_position);
        assert!(after.is_dynamic);
        assert_eq!(after.automation.post_login_scripts, ["echo hi"]);
    }

    /// New favorites append after existing ones rather than colliding at 0.
    #[tokio::test]
    async fn toggle_pin_assigns_increasing_pin_order() {
        let (mut manager, _temp) = create_test_manager();

        let first = manager
            .create_connection(
                "First".to_string(),
                "a.example.com".to_string(),
                22,
                ProtocolConfig::Ssh(SshConfig::default()),
            )
            .unwrap();
        let second = manager
            .create_connection(
                "Second".to_string(),
                "b.example.com".to_string(),
                22,
                ProtocolConfig::Ssh(SshConfig::default()),
            )
            .unwrap();

        manager.toggle_pin(first).unwrap();
        manager.toggle_pin(second).unwrap();

        let first_order = manager.get_connection(first).unwrap().pin_order;
        let second_order = manager.get_connection(second).unwrap().pin_order;
        assert!(
            first_order < second_order,
            "the second favorite must sort after the first ({first_order} < {second_order})"
        );
    }

    fn add_with_monitoring(
        manager: &mut ConnectionManager,
        name: &str,
        monitoring_config: Option<crate::monitoring::MonitoringConfig>,
    ) -> Uuid {
        let mut conn = Connection::new_ssh(name.to_string(), format!("{name}.example.com"), 22);
        conn.monitoring_config = monitoring_config;
        manager.create_connection_from(conn).unwrap()
    }

    /// Issue #352: the reset clears only the on/off value, keeps intervals,
    /// leaves connections that already follow the switch alone, and reaches disk.
    #[tokio::test]
    async fn clear_monitoring_overrides_resets_only_the_switch_and_persists() {
        use crate::monitoring::MonitoringConfig;

        let (mut manager, temp_dir) = create_test_manager();
        let switched_off = add_with_monitoring(
            &mut manager,
            "off",
            Some(MonitoringConfig {
                enabled: Some(false),
                interval_secs: Some(15),
            }),
        );
        let switched_on = add_with_monitoring(
            &mut manager,
            "on",
            Some(MonitoringConfig {
                enabled: Some(true),
                interval_secs: None,
            }),
        );
        let interval_only = add_with_monitoring(
            &mut manager,
            "interval",
            Some(MonitoringConfig {
                enabled: None,
                interval_secs: Some(30),
            }),
        );
        let inherits = add_with_monitoring(&mut manager, "inherits", None);
        assert_eq!(manager.monitoring_override_count(), 2);

        let untouched_at = manager.get_connection(interval_only).unwrap().updated_at;
        assert_eq!(manager.clear_monitoring_overrides().unwrap(), 2);
        assert_eq!(manager.monitoring_override_count(), 0);
        assert_eq!(
            manager.get_connection(interval_only).unwrap().updated_at,
            untouched_at,
            "a connection that already follows the switch is not touched"
        );
        assert_eq!(
            manager.clear_monitoring_overrides().unwrap(),
            0,
            "a second reset finds nothing to do"
        );

        manager.flush_persistence().await.unwrap();
        let reloaded = ConfigManager::with_config_dir(temp_dir.path().to_path_buf())
            .load_connections()
            .unwrap();
        let stored = |id: Uuid| {
            reloaded
                .iter()
                .find(|c| c.id == id)
                .map(|c| c.monitoring_config.clone())
        };
        assert_eq!(
            stored(switched_off),
            Some(Some(MonitoringConfig {
                enabled: None,
                interval_secs: Some(15),
            })),
            "the interval override survives the reset"
        );
        assert_eq!(stored(switched_on), Some(None));
        assert_eq!(
            stored(interval_only),
            Some(Some(MonitoringConfig {
                enabled: None,
                interval_secs: Some(30),
            }))
        );
        assert_eq!(stored(inherits), Some(None));
    }

    #[test]
    fn eq_ignore_case_matches_to_lowercase_semantics() {
        // ASCII case folding.
        assert!(eq_ignore_case("Prod", "prod"));
        assert!(eq_ignore_case("WEB", "web"));
        // Unicode case folding, where eq_ignore_ascii_case would wrongly differ.
        assert!(eq_ignore_case("Ä", "ä"));
        assert!(eq_ignore_case("Київ", "київ"));
        // Different lengths and different content must not match.
        assert!(!eq_ignore_case("prod", "production"));
        assert!(!eq_ignore_case("prod", "stage"));
        assert!(eq_ignore_case("", ""));
        assert!(!eq_ignore_case("", "x"));
    }

    #[tokio::test]
    async fn filter_by_tag_is_case_insensitive() {
        let (mut manager, _temp) = create_test_manager();
        let mut conn = Connection::new_ssh("srv".to_string(), "h".to_string(), 22);
        conn.tags = vec!["Production".to_string(), "Київ".to_string()];
        manager.create_connection_from(conn).unwrap();

        assert_eq!(manager.filter_by_tag("production").len(), 1);
        assert_eq!(manager.filter_by_tag("PRODUCTION").len(), 1);
        assert_eq!(manager.filter_by_tag("київ").len(), 1);
        assert_eq!(manager.filter_by_tag("missing").len(), 0);
        assert_eq!(
            manager
                .filter_by_tags(&["production".to_string(), "київ".to_string()])
                .len(),
            1
        );
        assert_eq!(
            manager
                .filter_by_tags(&["production".to_string(), "missing".to_string()])
                .len(),
            0
        );
    }

    #[tokio::test]
    async fn clear_spa_vault_flags_unflags_only_the_named_keys() {
        use crate::connection::knock::SpaConfig;
        let mut conn = ssh("spa-dup");
        let mut cfg = SpaConfig::new();
        cfg.rijndael_key_in_vault = true;
        cfg.hmac_key_in_vault = true;
        conn.spa_config = Some(cfg);
        let id = conn.id;
        let (mut manager, config, _dir) = loaded_manager(std::slice::from_ref(&conn));
        let only_hmac = spa_vault::VaultFlags {
            rijndael: false,
            hmac: true,
        };
        assert!(manager.clear_spa_vault_flags(id, only_hmac).unwrap());
        // Repeating changes nothing.
        assert!(!manager.clear_spa_vault_flags(id, only_hmac).unwrap());
        manager.flush_persistence().await.unwrap();
        let reread = config.load_connections().unwrap();
        let cfg = reread[0].spa_config.as_ref().unwrap();
        assert!(cfg.rijndael_key_in_vault && !cfg.hmac_key_in_vault);
        // No SPA config or unknown id: nothing happens.
        assert!(
            !manager
                .clear_spa_vault_flags(Uuid::new_v4(), only_hmac)
                .unwrap()
        );
    }

    #[tokio::test]
    async fn spa_vault_move_backs_up_then_clears_the_file() {
        use crate::connection::knock::SpaConfig;
        let mut conn = ssh("spa-host");
        let mut cfg = SpaConfig::new();
        cfg.rijndael_key_ref = Some("PLAIN-RIJ".to_string());
        cfg.hmac_key_ref = Some("PLAIN-HMAC".to_string());
        conn.spa_config = Some(cfg);
        let id = conn.id;
        let (mut manager, config, dir) = loaded_manager(std::slice::from_ref(&conn));
        let moved = [spa_vault::MovedKeys::for_test(
            id,
            "PLAIN-RIJ",
            "PLAIN-HMAC",
        )];

        assert_eq!(manager.connections_with_plaintext_spa_keys().len(), 1);
        assert_eq!(manager.apply_spa_vault_move(&moved).unwrap(), 1);
        manager.flush_persistence().await.unwrap();

        let backup = dir.path().join("connections.toml.pre-spa-vault.bak");
        let backed_up = std::fs::read_to_string(&backup).unwrap();
        assert!(backed_up.contains("PLAIN-RIJ") && backed_up.contains("PLAIN-HMAC"));
        let now = std::fs::read_to_string(dir.path().join("connections.toml")).unwrap();
        assert!(!now.contains("PLAIN-"), "{now}");
        let reread = config.load_connections().unwrap();
        let cfg = reread[0].spa_config.as_ref().unwrap();
        assert!(cfg.rijndael_key_in_vault && cfg.hmac_key_in_vault);

        // Second run: nothing to do, backup untouched.
        assert!(manager.connections_with_plaintext_spa_keys().is_empty());
        assert_eq!(manager.apply_spa_vault_move(&moved).unwrap(), 0);
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), backed_up);
    }
}
