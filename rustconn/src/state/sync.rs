//! Cloud Sync operations: sync_now, startup sync, import with credentials.
//!
//! Extracted from `state.rs` as part of ARCH-5 decomposition.

use rustconn_core::import::ImportResult;
use rustconn_core::models::{Connection, ConnectionGroup, ProtocolConfig};
use rustconn_core::sync::{
    FullMergeResult, FullSyncExport, LocalState, SyncEntityType, SyncManager, SyncReport,
    Tombstone, VariableChanges,
};
use rustconn_core::variables::Variable;
use uuid::Uuid;

use super::AppState;

/// Summary of a Simple Sync import: how many entities changed locally.
#[derive(Debug, Default, Clone, Copy)]
pub struct SimpleSyncReport {
    /// Entities created from the remote export.
    pub created: usize,
    /// Entities updated from the remote export.
    pub updated: usize,
    /// Entities deleted via remote tombstones.
    pub deleted: usize,
    /// How many of `deleted` are global variables, which no list shows.
    pub deleted_variables: usize,
    /// Remote changes that could not be applied locally (a create, update or
    /// delete that errored). They stay out of the other counters and are
    /// retried by the next sync.
    pub failed: usize,
}

impl SimpleSyncReport {
    /// Returns `true` if the import changed nothing locally.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.created == 0 && self.updated == 0 && self.deleted == 0
    }

    /// Returns `true` if some remote change could not be applied locally.
    #[must_use]
    pub const fn has_failures(&self) -> bool {
        self.failed > 0
    }
}

/// What an import created, plus the credentials still to be stored.
///
/// Connections, groups and snippets are created synchronously on the main
/// thread (fast, in-memory). The credential entries are handed back for the
/// caller to store in the chosen secret backend on a background task, because
/// that step is slow — several seconds per credential for a CLI-backed backend
/// such as Bitwarden — and must not block the UI.
pub struct ImportOutcome {
    /// Number of connections created.
    pub connections: usize,
    /// Credentials to store, keyed in the `"{name} ({protocol})"` form the
    /// resolver retrieves by. Empty when the import carried no passwords.
    pub credential_entries: Vec<(String, rustconn_core::models::Credentials)>,
}

/// Bookkeeping of one background Simple Sync export.
///
/// Holds the "export running" flag while it lives. Unless [`Self::finish`] says
/// the export succeeded, dropping it sets the dirty flag again, so a failed
/// export, or a worker that panicked and never reported, loses no change.
struct ExportGuard {
    dirty: std::rc::Rc<std::cell::Cell<bool>>,
    in_flight: std::rc::Rc<std::cell::Cell<bool>>,
    succeeded: bool,
}

impl ExportGuard {
    /// Takes the dirty flag and marks an export as running. `None` when nothing
    /// is due or an export is already running; the flag is then left as it is.
    fn begin(
        dirty: &std::rc::Rc<std::cell::Cell<bool>>,
        in_flight: &std::rc::Rc<std::cell::Cell<bool>>,
    ) -> Option<Self> {
        if in_flight.get() || !dirty.replace(false) {
            return None;
        }
        in_flight.set(true);
        Some(Self {
            dirty: dirty.clone(),
            in_flight: in_flight.clone(),
            succeeded: false,
        })
    }

    fn finish(mut self, succeeded: bool) {
        self.succeeded = succeeded;
    }
}

impl Drop for ExportGuard {
    fn drop(&mut self) {
        self.in_flight.set(false);
        if !self.succeeded {
            self.dirty.set(true);
        }
    }
}

/// What `apply_import_updates` did with the ticked updates.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ImportUpdateReport {
    /// Updates written.
    pub applied: usize,
    /// Updates left out because the saved connection changed after the review
    /// or could not be saved.
    pub skipped: usize,
    /// What happened to the copy of `connections.toml` made before updating.
    pub backup: ImportBackup,
}

/// The copy of `connections.toml` taken before an import updates saved
/// connections ([`IMPORT_UPDATE_BACKUP_FILE`] in the configuration directory).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum ImportBackup {
    /// No copy: nothing was updated, or there was no file yet.
    #[default]
    None,
    /// This update made the copy.
    Created,
    /// A copy from an earlier update exists and was kept: it is the oldest
    /// state, as `rustconn-cli import --update` keeps it too.
    KeptOlder,
}

/// File name of the copy taken before the first import update.
pub const IMPORT_UPDATE_BACKUP_FILE: &str = "connections.toml.pre-import-update.bak";

impl AppState {
    /// Gets the sync manager
    pub fn sync_manager(&self) -> &SyncManager {
        &self.sync_manager
    }

    /// Applies the saved-connection updates the user ticked in the import review.
    ///
    /// Keeps a copy of `connections.toml` first (as the CLI's `--update` does) and
    /// writes nothing if that fails. An update is skipped when the saved connection
    /// changed after the review looked at it, so a change made meanwhile (a sync)
    /// is not overwritten by a preview that no longer matches. Returns how many
    /// were applied and how many were skipped.
    ///
    /// # Errors
    ///
    /// Returns the error text when the copy cannot be made.
    pub fn apply_import_updates(
        &mut self,
        updates: Vec<crate::dialogs::ImportUpdate>,
    ) -> Result<ImportUpdateReport, String> {
        if updates.is_empty() {
            return Ok(ImportUpdateReport::default());
        }
        let (_, status) = self
            .config_manager
            .backup_connections_file_status("pre-import-update")
            .map_err(|e| format!("Failed to back up the connections: {e}"))?;
        let mut report = ImportUpdateReport {
            backup: match status {
                rustconn_core::config::BackupStatus::Created => ImportBackup::Created,
                rustconn_core::config::BackupStatus::KeptOlder => ImportBackup::KeptOlder,
                rustconn_core::config::BackupStatus::NothingToBackUp => ImportBackup::None,
            },
            ..ImportUpdateReport::default()
        };
        self.connection_manager.begin_persist_batch();
        for update in updates {
            let id = update.connection.id;
            let unchanged = self
                .connection_manager
                .get_connection(id)
                .is_some_and(|saved| saved.updated_at == update.base_updated_at);
            if !unchanged {
                tracing::warn!(%id, "Import update skipped: the saved connection changed");
                report.skipped += 1;
                continue;
            }
            match self.update_connection(id, update.connection) {
                Ok(()) => report.applied += 1,
                Err(e) => {
                    tracing::warn!(%id, %e, "Import update failed");
                    report.skipped += 1;
                }
            }
        }
        self.connection_manager.end_persist_batch();
        Ok(report)
    }

    /// Gets mutable reference to the sync manager
    pub fn sync_manager_mut(&mut self) -> &mut SyncManager {
        &mut self.sync_manager
    }

    // ========== Cloud Sync Operations ==========

    /// Performs a sync-now operation for a specific group.
    ///
    /// For Master groups: exports to the `.rcn` file.
    /// For Import groups: imports from the `.rcn` file and applies merge results.
    ///
    /// # Errors
    ///
    /// Returns a human-readable error string on failure.
    pub fn sync_now_group(&mut self, group_id: Uuid) -> Result<SyncReport, String> {
        use rustconn_core::sync::settings::SyncMode;

        let group = self
            .connection_manager
            .list_groups()
            .into_iter()
            .find(|g| g.id == group_id)
            .cloned()
            .ok_or_else(|| "Group not found".to_string())?;

        match group.sync_mode {
            SyncMode::Master => {
                let groups: Vec<ConnectionGroup> = self
                    .connection_manager
                    .list_groups()
                    .into_iter()
                    .cloned()
                    .collect();
                let connections: Vec<Connection> = self
                    .connection_manager
                    .list_connections()
                    .into_iter()
                    .cloned()
                    .collect();
                let variables = self.settings.global_variables.clone();
                let app_version = env!("CARGO_PKG_VERSION").to_string();

                let report = self
                    .sync_manager
                    .export_group(group_id, &groups, &connections, &variables, &app_version)
                    .map_err(|e| format!("{e}"))?;

                // Update group sync_file (if not set) and last_synced_at
                let sync_file =
                    rustconn_core::sync::group_export::group_name_to_filename(&group.name);
                if let Err(e) = self.connection_manager.record_group_sync(
                    group_id,
                    chrono::Utc::now(),
                    Some(sync_file),
                ) {
                    tracing::warn!(?e, "Failed to update group after export");
                }

                Ok(report)
            }
            SyncMode::Import => {
                let groups: Vec<ConnectionGroup> = self
                    .connection_manager
                    .list_groups()
                    .into_iter()
                    .cloned()
                    .collect();
                let connections: Vec<Connection> = self
                    .connection_manager
                    .list_connections()
                    .into_iter()
                    .cloned()
                    .collect();
                let local_var_names: std::collections::HashSet<String> = self
                    .settings
                    .global_variables
                    .iter()
                    .map(|v| v.name.clone())
                    .collect();

                let (merge_result, report) = self
                    .sync_manager
                    .import_group(group_id, &groups, &connections, &local_var_names)
                    .map_err(|e| format!("{e}"))?;

                // Apply merge results to local data
                self.apply_group_merge_result(group_id, &merge_result);

                // Update last_synced_at on the group
                let _ =
                    self.connection_manager
                        .record_group_sync(group_id, chrono::Utc::now(), None);

                Ok(report)
            }
            SyncMode::None => Err("Group is not configured for sync".to_string()),
        }
    }

    /// [`Self::sync_now_group`] for the periodic export: a Master group is
    /// written on a worker thread (the sync directory is often a cloud or
    /// network mount), then recorded on the main thread. `on_done` gets the
    /// result on the main thread; the group's `last_synced_at` is only updated
    /// when the write succeeded.
    ///
    /// Any other group mode takes the synchronous path.
    ///
    /// `shared` is this state, for the callback to borrow once the write ends.
    pub fn start_group_export(
        &mut self,
        shared: super::SharedAppState,
        group_id: Uuid,
        on_done: impl FnOnce(Result<SyncReport, String>) + 'static,
    ) {
        use rustconn_core::sync::settings::SyncMode;

        let Some(group) = self.connection_manager.get_group(group_id).cloned() else {
            on_done(Err("Group not found".to_string()));
            return;
        };
        if group.sync_mode != SyncMode::Master {
            on_done(self.sync_now_group(group_id));
            return;
        }
        let groups = self.connection_manager.list_groups_owned();
        let connections = self.connection_manager.list_connections_owned();
        let variables = self.settings.global_variables.clone();
        let mut sync_manager = SyncManager::new(self.sync_manager.settings().clone());
        let sync_file = rustconn_core::sync::group_export::group_name_to_filename(&group.name);
        crate::utils::spawn_blocking_with_callback(
            move || {
                sync_manager
                    .export_group(
                        group_id,
                        &groups,
                        &connections,
                        &variables,
                        env!("CARGO_PKG_VERSION"),
                    )
                    .map_err(|e| format!("{e}"))
            },
            move |result| {
                if let Ok(report) = &result {
                    if let Ok(mut state) = shared.try_borrow_mut() {
                        if let Err(e) = state.connection_manager.record_group_sync(
                            group_id,
                            chrono::Utc::now(),
                            Some(sync_file),
                        ) {
                            tracing::warn!(?e, "Failed to update group after export");
                        }
                        let sync = state.sync_manager.state_mut(group_id);
                        sync.last_synced_at = Some(report.timestamp);
                        sync.last_error = None;
                    } else {
                        tracing::warn!("State busy: group export not recorded");
                    }
                }
                on_done(result);
            },
        );
    }

    /// Applies a `GroupMergeResult` to the local connection manager.
    ///
    /// The changes come from [`rustconn_core::sync::GroupSyncPlan`], the same plan the CLI applies,
    /// so both build the same tree: groups and connections are created in the
    /// subgroup their path names (an existing one included), renamed and moved
    /// in place, and only then is anything deleted — deleting a group
    /// ungroups whatever is still in it, so a kept connection has to be out of
    /// it first. Vault entries whose key the sync moved are migrated last,
    /// from the pre-sync tree to the post-sync one.
    fn apply_group_merge_result(
        &mut self,
        root_group_id: Uuid,
        merge_result: &rustconn_core::sync::GroupMergeResult,
    ) {
        use rustconn_core::sync::GroupSyncPlan;

        let old_groups = self.connection_manager.list_groups_owned();
        let old_connections = self.connection_manager.list_connections_owned();
        let plan = GroupSyncPlan::build(root_group_id, &old_groups, &old_connections, merge_result);
        if plan.is_empty() {
            return;
        }

        self.connection_manager.begin_persist_batch();
        for group in &plan.groups_to_create {
            if let Err(e) = self.connection_manager.create_group_from(group.clone()) {
                tracing::warn!(name = %group.name, ?e, "Failed to create synced group");
            }
        }
        for group in &plan.groups_to_update {
            if let Err(e) = self
                .connection_manager
                .update_group(group.id, group.clone())
            {
                tracing::warn!(id = %group.id, name = %group.name, ?e, "Failed to update synced group");
            }
        }
        for conn in &plan.connections_to_create {
            if let Err(e) = self.connection_manager.create_connection_from(conn.clone()) {
                tracing::warn!(name = %conn.name, ?e, "Failed to create synced connection");
            }
        }
        for conn in &plan.connections_to_update {
            if let Err(e) = self
                .connection_manager
                .update_connection(conn.id, conn.clone())
            {
                tracing::warn!(id = %conn.id, ?e, "Failed to update synced connection");
            }
        }
        for conn_id in &plan.connections_to_delete {
            if let Err(e) = self.connection_manager.delete_connection(*conn_id) {
                tracing::warn!(id = %conn_id, ?e, "Failed to delete synced connection");
            }
        }
        for group_id in &plan.groups_to_delete {
            if let Err(e) = self.connection_manager.delete_group(*group_id) {
                tracing::warn!(id = %group_id, ?e, "Failed to delete synced group");
            }
        }
        self.connection_manager.end_persist_batch();

        // A rename or move on the Master changes the vault key of the
        // connection, and of every connection below a renamed or moved group
        // (KeePass and the keyrings embed the group path). The old keys are
        // taken from the snapshot made before anything above ran; until 0.23
        // they were computed after the groups had already been renamed, so a
        // connection in a renamed group looked up a key that never existed.
        let renamed_groups: Vec<Uuid> = plan
            .groups_to_update
            .iter()
            .filter(|g| {
                old_groups
                    .iter()
                    .find(|old| old.id == g.id)
                    .is_some_and(|old| old.name != g.name || old.parent_id != g.parent_id)
            })
            .map(|g| g.id)
            .collect();
        let moved_connections = plan.connections_to_update.iter().any(|c| {
            old_connections
                .iter()
                .find(|old| old.id == c.id)
                .is_some_and(|old| old.name != c.name || old.group_id != c.group_id)
        });
        if renamed_groups.is_empty() && !moved_connections {
            return;
        }
        let new_groups = self.connection_manager.list_groups_owned();
        let in_tree =
            rustconn_core::models::collect_descendant_group_ids(root_group_id, &new_groups);
        let pairs: Vec<(Connection, Connection)> = old_connections
            .into_iter()
            .filter_map(|old| {
                let new = self.connection_manager.get_connection(old.id)?;
                new.group_id
                    .is_some_and(|g| in_tree.contains(&g))
                    .then(|| (old, new.clone()))
            })
            .collect();
        let live = self.connection_manager.list_connections_owned();
        crate::vault_ops::migrate_vault_entries_after_group_sync(
            &self.settings,
            old_groups,
            new_groups,
            pairs,
            live,
            &renamed_groups,
        );
    }

    /// Runs startup import for all Import groups.
    ///
    /// Returns a list of sync reports for groups that were imported.
    pub fn run_startup_sync(&mut self) -> Vec<SyncReport> {
        let groups: Vec<ConnectionGroup> = self
            .connection_manager
            .list_groups()
            .into_iter()
            .cloned()
            .collect();
        let connections: Vec<Connection> = self
            .connection_manager
            .list_connections()
            .into_iter()
            .cloned()
            .collect();
        let local_var_names: std::collections::HashSet<String> = self
            .settings
            .global_variables
            .iter()
            .map(|v| v.name.clone())
            .collect();

        let results =
            self.sync_manager
                .import_all_on_start(&groups, &connections, &local_var_names);

        let mut reports = Vec::new();
        for (merge_result, report) in &results {
            // By id: group names are not unique, and matching by name applied
            // the result to whichever same-named group was listed first.
            if let Some(group) = groups.iter().find(|g| g.id == report.group_id) {
                self.apply_group_merge_result(group.id, merge_result);

                // Update last_synced_at
                let _ = self
                    .connection_manager
                    .record_group_sync(group.id, report.timestamp, None);
            }
            reports.push(report.clone());
        }

        reports
    }

    // ========== Simple Sync (bidirectional full sync) ==========

    /// Records a deletion tombstone when Simple Sync is enabled, then persists.
    ///
    /// No-op when Simple Sync is disabled, so users who never enable it do not
    /// accumulate tombstones. Call this from local user-initiated deletes only —
    /// not when applying a remote deletion (that would re-broadcast it).
    pub fn record_tombstone(&mut self, entity_type: SyncEntityType, id: Uuid) {
        self.record_tombstones(std::iter::once((entity_type, id)));
    }

    /// Records several deletion tombstones at once (one disk write), when
    /// Simple Sync is enabled. Used by cascade deletes.
    pub fn record_tombstones(&mut self, items: impl IntoIterator<Item = (SyncEntityType, Uuid)>) {
        if !self.settings.sync.simple_sync_enabled {
            return;
        }
        let mut any = false;
        for (entity_type, id) in items {
            self.tombstones.push(Tombstone::new(entity_type, id));
            any = true;
        }
        if any {
            self.persist_tombstones();
            self.simple_sync_dirty.set(true);
        }
    }

    /// Records the global variables that an edit from `before` to `after` takes away
    /// from the other devices: deleted, renamed or made secret.
    pub fn record_variable_tombstones(&mut self, before: &[Variable], after: &[Variable]) {
        let ids = rustconn_core::sync::unshared_variable_ids(before, after);
        self.record_tombstones(ids.into_iter().map(|id| (SyncEntityType::Variable, id)));
    }

    /// The in-memory tombstones united with those on disk, minus expired ones.
    ///
    /// The command line writes `tombstones.toml` without the running GUI knowing,
    /// so the file can hold entries this process never saw. They are united by
    /// [`rustconn_core::sync::adopt_remote_tombstones`], the rule that is used for
    /// the tombstones of other devices. When the file cannot be read, a warning is
    /// logged and the tombstones in memory are returned alone.
    ///
    /// Invariant: every `tombstones.toml` write and every Simple Sync export or
    /// merge snapshot of the GUI holds all tombstones that are on disk at that
    /// moment, except those that are expired under the retention.
    ///
    /// shortcut: only the tombstones are united. The global variables of the GUI
    /// stay as they are in memory, so the GUI still wins over a CLI edit of them
    /// until the settings are loaded again; upgrade when the GUI watches the files.
    fn tombstones_with_disk(&self) -> Vec<Tombstone> {
        let mut merged = self.tombstones.clone();
        match self.config_manager.load_tombstones() {
            Ok(disk) => {
                rustconn_core::sync::adopt_remote_tombstones(
                    &mut merged,
                    &disk,
                    self.retention_days_for_sync(),
                );
            }
            Err(e) => {
                tracing::warn!(error = %e, "Cannot read tombstones from disk, using memory only");
            }
        }
        merged
    }

    /// Persists tombstones to disk (best-effort; logs on failure).
    ///
    /// Reads, unites and writes under one lock
    /// ([`rustconn_core::config::ConfigManager::merge_tombstones`]), so an entry
    /// the CLI writes meanwhile is not lost. On failure the tombstones stay in
    /// memory and the next persist tries again.
    fn persist_tombstones(&mut self) {
        match self
            .config_manager
            .merge_tombstones(&self.tombstones, self.retention_days_for_sync())
        {
            Ok(merged) => self.tombstones = merged,
            Err(e) => tracing::warn!(error = %e, "Failed to save Simple Sync tombstones"),
        }
    }

    /// Returns `true` if Simple Sync is enabled in settings.
    #[must_use]
    pub fn simple_sync_enabled(&self) -> bool {
        self.settings.sync.simple_sync_enabled
    }

    /// Marks local data as changed so the poll loop re-exports. No-op when
    /// Simple Sync is disabled.
    pub fn mark_simple_sync_dirty(&self) {
        if self.settings.sync.simple_sync_enabled {
            self.simple_sync_dirty.set(true);
        }
    }

    /// Starts a Simple Sync export on a worker thread when one is due.
    ///
    /// The data is copied here, on the main thread; serializing and the
    /// fsynced write into the sync directory (often a cloud or network mount,
    /// where a write can take seconds) happen on the worker, and `on_done`
    /// gets the result back on the main thread.
    ///
    /// Does nothing when no export is due or one is already running: the dirty
    /// flag stays set, so a change made meanwhile is exported by the next call.
    /// A failed export, or a worker that dies without a result, sets the flag
    /// again: the change is retried instead of being lost.
    pub fn start_simple_sync_export(&self, on_done: impl FnOnce(Result<(), String>) + 'static) {
        let Some(guard) = ExportGuard::begin(&self.simple_sync_dirty, &self.simple_sync_in_flight)
        else {
            return;
        };
        let job = self.simple_sync_export_job();
        crate::utils::spawn_blocking_with_callback(job, move |result| {
            guard.finish(result.is_ok());
            on_done(result);
        });
    }

    /// Writes the full Simple Sync export (`full-sync.rcn`) from current state.
    ///
    /// Clusters are intentionally excluded: the [`Cluster`](rustconn_core::cluster::Cluster)
    /// model has no `updated_at`, so the UUID merge cannot resolve cluster
    /// conflicts reliably. Connections, groups, templates, snippets, and
    /// non-secret variables are synced.
    ///
    /// Blocks on the write; the periodic export uses
    /// [`Self::start_simple_sync_export`] instead.
    ///
    /// # Errors
    ///
    /// Returns an error string if the export fails (sync directory missing or
    /// not writable).
    pub fn simple_sync_export(&self) -> Result<(), String> {
        self.simple_sync_export_job()()
    }

    /// Copies what a Simple Sync export needs and returns the write as a job
    /// that can run on any thread.
    fn simple_sync_export_job(&self) -> impl FnOnce() -> Result<(), String> + Send + 'static {
        let connections: Vec<Connection> = self.connection_manager.list_connections_owned();
        let groups: Vec<ConnectionGroup> = self.connection_manager.list_groups_owned();
        let templates: Vec<_> = self
            .template_manager
            .list_templates()
            .into_iter()
            .cloned()
            .collect();
        let snippets: Vec<_> = self
            .snippet_manager
            .list_snippets()
            .into_iter()
            .cloned()
            .collect();
        let variables = self.settings.global_variables.clone();
        let tombstones = self.tombstones_with_disk();
        // The export only reads the settings (directory, device identity).
        let sync_manager = SyncManager::new(self.sync_manager.settings().clone());

        move || {
            sync_manager
                .export_simple_sync(
                    connections,
                    groups,
                    templates,
                    snippets,
                    Vec::new(), // clusters excluded (no updated_at)
                    &variables,
                    tombstones,
                    env!("CARGO_PKG_VERSION"),
                )
                .map_err(|e| format!("Simple Sync export failed: {e}"))
        }
    }

    /// Builds the [`LocalState`] snapshot used as merge input.
    fn build_simple_sync_local_state(&self) -> LocalState {
        let connections = self
            .connection_manager
            .list_connections()
            .into_iter()
            .map(|c| (c.id, c.updated_at))
            .collect();
        let groups = self
            .connection_manager
            .list_groups()
            .into_iter()
            .map(|g| (g.id, g.updated_at))
            .collect();
        let templates = self
            .template_manager
            .list_templates()
            .into_iter()
            .map(|t| (t.id, t.updated_at))
            .collect();
        let snippets = self
            .snippet_manager
            .list_snippets()
            .into_iter()
            .map(|s| (s.id, s.updated_at))
            .collect();

        LocalState {
            device_id: self.settings.sync.device_id,
            connections,
            groups,
            templates,
            snippets,
            clusters: std::collections::HashMap::new(), // excluded
            variables: rustconn_core::sync::non_secret_variables(&self.settings.global_variables),
            tombstones: self.tombstones_with_disk(),
            retention_days: self.settings.sync.tombstone_retention_days,
        }
    }

    /// Imports `full-sync.rcn`, merges it into local state, applies the result,
    /// prunes expired tombstones, and re-exports so the merged state and our
    /// tombstones are published back.
    ///
    /// Skips silently (returns an empty report) when the remote file was
    /// written by this same device.
    ///
    /// # Errors
    ///
    /// Returns an error string if reading/parsing the sync file fails.
    pub fn simple_sync_import_and_apply(&mut self) -> Result<SimpleSyncReport, String> {
        let local_state = self.build_simple_sync_local_state();

        let (result, remote) = self
            .sync_manager
            .import_simple_sync(&local_state)
            .map_err(|e| format!("Simple Sync import failed: {e}"))?;

        let (report, publish) = self.apply_simple_sync_import(&result, &remote);
        if publish && let Err(e) = self.simple_sync_export() {
            tracing::warn!(error = %e, "Simple Sync re-export after import failed");
        }
        Ok(report)
    }

    /// Reads `full-sync.rcn` on a worker thread and, if another device wrote it,
    /// merges and applies it on the main thread (the merge runs against the state
    /// as it is then, so an edit made while the file was read is not overwritten).
    /// `on_done` gets `None` when there was nothing to import.
    pub fn start_simple_sync_import(
        &self,
        shared: super::SharedAppState,
        on_done: impl FnOnce(Option<Result<SimpleSyncReport, String>>) + 'static,
    ) {
        let read = self.sync_manager.simple_sync_reader();
        crate::utils::spawn_blocking_with_callback(read, move |read| {
            let outcome = match read {
                Ok(None) => None,
                Ok(Some(remote)) => Some(match shared.try_borrow_mut() {
                    Ok(mut state) => {
                        let local_state = state.build_simple_sync_local_state();
                        let (result, remote) = rustconn_core::sync::SyncManager::merge_simple_sync(
                            &local_state,
                            remote,
                        );
                        let (report, publish) = state.apply_simple_sync_import(&result, &remote);
                        if publish {
                            // The poll loop writes it off the main thread.
                            state.mark_simple_sync_dirty();
                        }
                        Ok(report)
                    }
                    Err(_) => Err("State busy".to_string()),
                }),
                Err(e) => Some(Err(format!("Simple Sync import failed: {e}"))),
            };
            on_done(outcome);
        });
    }

    /// Applies a merged import. The flag says the merged state should be
    /// published back to the shared file.
    fn apply_simple_sync_import(
        &mut self,
        result: &FullMergeResult,
        remote: &FullSyncExport,
    ) -> (SimpleSyncReport, bool) {
        let report = self.apply_simple_sync_result(result, remote);

        // Adopt the remote tombstones into our own set. The Simple Sync file is
        // a single shared `full-sync.rcn` (last-writer-wins): if we re-exported
        // without the deletions another device recorded, a third device would
        // never learn of them. Carrying the union forward guarantees
        // propagation; retention cleanup bounds the set.
        let retention_days = self.retention_days_for_sync();
        let tombstones_changed = rustconn_core::sync::adopt_remote_tombstones(
            &mut self.tombstones,
            &remote.tombstones,
            retention_days,
        );
        if tombstones_changed {
            self.persist_tombstones();
        }

        // Re-export only when the file lacks something we have, or this import
        // changed something: otherwise two devices would ping-pong import↔export
        // forever. Once the data and tombstone sets converge we stop.
        //
        // Not when a remote change failed to apply: the shared file would be
        // overwritten with a state that lacks it, and the other devices would
        // lose it for good. The next sync retries from the unchanged file.
        let unpublished = rustconn_core::sync::has_unpublished_changes(
            &self.build_simple_sync_local_state(),
            remote,
        );
        let publish =
            (!report.is_empty() || tombstones_changed || unpublished) && !report.has_failures();

        (report, publish)
    }

    /// Tombstone retention window (days) from sync settings.
    fn retention_days_for_sync(&self) -> u32 {
        self.settings.sync.tombstone_retention_days
    }

    /// Applies a [`FullMergeResult`] to local data using `remote` as the source
    /// of entity content. Uses the managers directly (not the tombstone-aware
    /// wrappers) so remote-driven deletes do not generate new tombstones.
    fn apply_simple_sync_result(
        &mut self,
        result: &FullMergeResult,
        remote: &FullSyncExport,
    ) -> SimpleSyncReport {
        let mut report = SimpleSyncReport::default();

        // One connection snapshot for the whole apply, not one list clone per
        // entry (D2-01).
        self.connection_manager.begin_persist_batch();

        // Creates: groups first (so connections have their parent present),
        // then connections, templates, snippets.
        for action in &result.to_create {
            match action.entity_type {
                SyncEntityType::Group => {
                    if let Some(g) = remote.groups.iter().find(|g| g.id == action.id) {
                        // Deleted here and restored elsewhere: the trash still has
                        // this device's own fields, and the group leaves it now.
                        let trashed = self.connection_manager.get_trash_group(action.id);
                        let merged = merge_remote_group(g, trashed);
                        match self.connection_manager.create_group_from(merged) {
                            Ok(_) => report.created += 1,
                            Err(e) => {
                                report.failed += 1;
                                tracing::warn!(id = %action.id, error = %e, "Simple Sync: create group failed");
                            }
                        }
                    }
                }
                SyncEntityType::Connection => {
                    if let Some(c) = remote.connections.iter().find(|c| c.id == action.id) {
                        // As for a group above.
                        let trashed = self.connection_manager.get_trash_connection(action.id);
                        let merged = merge_remote_connection(c, trashed);
                        match self.connection_manager.create_connection_from(merged) {
                            Ok(_) => report.created += 1,
                            Err(e) => {
                                report.failed += 1;
                                tracing::warn!(id = %action.id, error = %e, "Simple Sync: create connection failed");
                            }
                        }
                    }
                }
                SyncEntityType::Template => {
                    if let Some(t) = remote.templates.iter().find(|t| t.id == action.id) {
                        match self.template_manager.create_template(t.clone()) {
                            Ok(_) => report.created += 1,
                            Err(e) => {
                                report.failed += 1;
                                tracing::warn!(id = %action.id, error = %e, "Simple Sync: create template failed");
                            }
                        }
                    }
                }
                SyncEntityType::Snippet => {
                    if let Some(s) = remote.snippets.iter().find(|s| s.id == action.id) {
                        match self.snippet_manager.create_snippet_from(s.clone()) {
                            Ok(_) => report.created += 1,
                            Err(e) => {
                                report.failed += 1;
                                tracing::warn!(id = %action.id, error = %e, "Simple Sync: create snippet failed");
                            }
                        }
                    }
                }
                SyncEntityType::Cluster | SyncEntityType::Variable => {}
            }
        }

        // Updates: replace local entity with the newer remote version.
        for action in &result.to_update {
            match action.entity_type {
                SyncEntityType::Group => {
                    if let Some(g) = remote.groups.iter().find(|g| g.id == action.id) {
                        let local = self.connection_manager.get_group(action.id);
                        let merged = merge_remote_group(g, local);
                        match self.connection_manager.update_group(action.id, merged) {
                            Ok(()) => report.updated += 1,
                            Err(e) => {
                                report.failed += 1;
                                tracing::warn!(id = %action.id, error = %e, "Simple Sync: update group failed");
                            }
                        }
                    }
                }
                SyncEntityType::Connection => {
                    if let Some(c) = remote.connections.iter().find(|c| c.id == action.id) {
                        let local = self.connection_manager.get_connection(action.id);
                        let merged_conn = merge_remote_connection(c, local);
                        // Detect name change and migrate credential entry in
                        // the secret backend so the password remains accessible
                        // under the new name-based key (issue #263). The
                        // migration reads the merged copy: the remote one has
                        // this device's backend fields stripped, and would
                        // resolve to the wrong backend.
                        if let Some(local) = local
                            && local.name != c.name
                            && local.password_source == rustconn_core::models::PasswordSource::Vault
                        {
                            let old_name = local.name.clone();
                            let settings = self.settings.clone();
                            let groups: Vec<ConnectionGroup> = self
                                .connection_manager
                                .list_groups()
                                .into_iter()
                                .cloned()
                                .collect();
                            let live = self.connection_manager.list_connections_owned();
                            let updated_conn = merged_conn.clone();
                            let protocol_str =
                                c.protocol_config.protocol_type().as_str().to_lowercase();
                            crate::utils::spawn_blocking_with_callback(
                                move || {
                                    crate::vault_ops::rename_vault_credential(
                                        &settings,
                                        &groups,
                                        &updated_conn,
                                        &old_name,
                                        &protocol_str,
                                        &live,
                                    )
                                },
                                |result| {
                                    if let Err(e) = result {
                                        tracing::error!(
                                            error = %e,
                                            "Simple Sync: credential rename failed after connection name change"
                                        );
                                    }
                                },
                            );
                        }
                        match self
                            .connection_manager
                            .update_connection_from_sync(action.id, merged_conn)
                        {
                            Ok(()) => report.updated += 1,
                            Err(e) => {
                                report.failed += 1;
                                tracing::warn!(id = %action.id, error = %e, "Simple Sync: update connection failed");
                            }
                        }
                    }
                }
                SyncEntityType::Template => {
                    if let Some(t) = remote.templates.iter().find(|t| t.id == action.id) {
                        match self
                            .template_manager
                            .update_template_from_sync(action.id, t.clone())
                        {
                            Ok(()) => report.updated += 1,
                            Err(e) => {
                                report.failed += 1;
                                tracing::warn!(id = %action.id, error = %e, "Simple Sync: update template failed");
                            }
                        }
                    }
                }
                SyncEntityType::Snippet => {
                    if let Some(s) = remote.snippets.iter().find(|s| s.id == action.id) {
                        match self
                            .snippet_manager
                            .update_snippet_from_sync(action.id, s.clone())
                        {
                            Ok(()) => report.updated += 1,
                            Err(e) => {
                                report.failed += 1;
                                tracing::warn!(id = %action.id, error = %e, "Simple Sync: update snippet failed");
                            }
                        }
                    }
                }
                SyncEntityType::Cluster | SyncEntityType::Variable => {}
            }
        }

        // Deletes: remote tombstone wins. Use managers directly so no new local
        // tombstone is created for a deletion that originated elsewhere.
        for action in &result.to_delete {
            let deleted = match action.entity_type {
                SyncEntityType::Connection => {
                    self.connection_manager.delete_connection(action.id).is_ok()
                }
                SyncEntityType::Group => self.connection_manager.delete_group(action.id).is_ok(),
                SyncEntityType::Template => {
                    self.template_manager.delete_template(action.id).is_ok()
                }
                SyncEntityType::Snippet => self.snippet_manager.delete_snippet(action.id).is_ok(),
                SyncEntityType::Cluster | SyncEntityType::Variable => false,
            };
            if deleted {
                report.deleted += 1;
            } else if !matches!(
                action.entity_type,
                SyncEntityType::Cluster | SyncEntityType::Variable
            ) {
                tracing::warn!(id = %action.id, "Simple Sync: delete failed");
                report.failed += 1;
            }
        }

        self.connection_manager.end_persist_batch();

        // Variables: matched by name, and some have no date, so they have rules of
        // their own. The tombstones of this device count too: the shared file may
        // still hold a variable that was deleted here.
        match self.merge_remote_variables(remote) {
            Ok(changes) => {
                report.created += changes.created;
                report.updated += changes.updated;
                report.deleted += changes.deleted;
                report.deleted_variables = changes.deleted;
            }
            Err((not_applied, e)) => {
                tracing::warn!(error = %e, not_applied, "Simple Sync: variables not saved, rolled back");
                report.failed += not_applied;
            }
        }

        report
    }

    /// Merges the variables of the shared file into the local ones; see
    /// [`rustconn_core::sync::merge_shared_variables`].
    ///
    /// Returns what changed, and persists the settings when something did.
    ///
    /// # Errors
    ///
    /// When the settings cannot be saved the variables in memory are put back as
    /// they were, so memory and disk agree, and the error comes back with the
    /// number of variables that could not be applied. The next sync retries.
    fn merge_remote_variables(
        &mut self,
        remote: &FullSyncExport,
    ) -> Result<VariableChanges, (usize, String)> {
        let mut vars = std::mem::take(&mut self.settings.global_variables);
        let tombstones = [&self.tombstones_with_disk()[..], &remote.tombstones].concat();
        let result = adopt_remote_variables(&mut vars, &remote.variables, &tombstones, |merged| {
            // `save_settings` reads `self.settings`, so show it the merged list.
            self.settings.global_variables = merged.to_vec();
            self.save_settings()
        });
        self.settings.global_variables = vars;
        result
    }

    // ========== Import Operations ==========

    /// Imports connections from an import result with automatic group creation
    ///
    /// Creates a parent group for the import source (e.g., "Remmina Import", "SSH Config Import")
    /// and organizes connections into subgroups based on their original grouping.
    ///
    /// Returns an [`ImportOutcome`]: the connection count and the credentials
    /// the caller must still store in the chosen backend (off the main thread).
    ///
    /// # Errors
    /// Returns the error text when the parent import group cannot be created.
    pub fn import_connections_with_source(
        &mut self,
        result: &mut ImportResult,
        source_name: &str,
    ) -> Result<ImportOutcome, String> {
        // A copy never replaces the connection it was exported from, live or in
        // the trash.
        result.renew_used_ids(|id| {
            self.connection_manager.get_connection(id).is_some()
                || self.connection_manager.get_trash_connection(id).is_some()
        });
        let mut imported = 0;
        let mut credential_entries: Vec<(String, rustconn_core::models::Credentials)> =
            Vec::with_capacity(result.credentials.len());

        // Create parent group for this import source
        // Use generate_unique_group_name to handle duplicate names
        let base_group_name = format!("{source_name} Import");
        let parent_group_name = self.generate_unique_group_name(&base_group_name, None);
        let parent_group_id = match self.connection_manager.create_group(parent_group_name) {
            Ok(id) => Some(id),
            Err(_) => {
                // Group might already exist, try to find it
                self.connection_manager
                    .list_groups()
                    .iter()
                    .find(|g| g.name == base_group_name)
                    .map(|g| g.id)
            }
        };

        // Create a map for subgroups - maps OLD group UUID to NEW group UUID
        let mut group_uuid_map: std::collections::HashMap<Uuid, Uuid> =
            std::collections::HashMap::new();
        // Also keep name-based map for Remmina groups
        let mut subgroup_map: std::collections::HashMap<String, Uuid> =
            std::collections::HashMap::new();

        // Import groups from result preserving hierarchy
        // First pass: identify root groups (no parent or parent not in import)
        let imported_group_ids: std::collections::HashSet<Uuid> =
            result.groups.iter().map(|g| g.id).collect();

        // Topological sort: process groups level by level so parents are always
        // created before their children. This prevents hierarchy flattening.
        // Track already-sorted group IDs here (not group_uuid_map, which is only
        // populated later in the creation loop and would be empty during the sort,
        // degrading the sort so deep hierarchies get appended in arbitrary order).
        let mut sorted_ids: std::collections::HashSet<Uuid> =
            std::collections::HashSet::with_capacity(result.groups.len());
        let mut sorted_groups: Vec<&ConnectionGroup> = Vec::with_capacity(result.groups.len());
        let mut remaining: Vec<&ConnectionGroup> = result.groups.iter().collect();
        while !remaining.is_empty() {
            let before_len = remaining.len();
            remaining.retain(|g| {
                let ready = if let Some(pid) = g.parent_id {
                    // Parent not in import → root-level, ready immediately
                    // Parent in import → ready only when parent already sorted
                    !imported_group_ids.contains(&pid) || sorted_ids.contains(&pid)
                } else {
                    true
                };
                if ready {
                    sorted_ids.insert(g.id);
                    sorted_groups.push(g);
                    false // remove from remaining
                } else {
                    true // keep in remaining
                }
            });
            // Guard: break if no progress (circular parent references)
            if remaining.len() == before_len {
                // Append remaining groups as root-level to avoid infinite loop
                for g in &remaining {
                    sorted_ids.insert(g.id);
                }
                sorted_groups.append(&mut remaining);
            }
        }

        // Create groups preserving hierarchy and all fields
        for group in &sorted_groups {
            // Determine the actual parent for this group
            let actual_parent_id = if let Some(orig_parent_id) = group.parent_id {
                // Check if original parent is in the import
                if let Some(&new_parent_id) = group_uuid_map.get(&orig_parent_id) {
                    // Parent was already created, use its new ID
                    Some(new_parent_id)
                } else {
                    // Parent not in import, use import root group
                    parent_group_id
                }
            } else {
                // Root group in import, make it child of import root
                parent_group_id
            };

            let new_group_id = if let Some(parent_id) = actual_parent_id {
                match self
                    .connection_manager
                    .create_group_with_parent(group.name.clone(), parent_id)
                {
                    Ok(id) => Some(id),
                    Err(_) => {
                        // Try to find existing
                        self.connection_manager
                            .get_child_groups(parent_id)
                            .iter()
                            .find(|g| g.name == group.name)
                            .map(|g| g.id)
                    }
                }
            } else {
                self.connection_manager
                    .create_group(group.name.clone())
                    .ok()
            };

            if let Some(new_id) = new_group_id {
                // Copy all fields from the imported group to the newly created one
                if let Some(existing) = self.connection_manager.get_group(new_id) {
                    let mut updated = (*group).clone();
                    updated.parent_id = existing.parent_id;
                    // A second group must not write to, or read from, the
                    // cloud file of the one it was exported from.
                    updated.sync_mode = existing.sync_mode;
                    updated.sync_file = existing.sync_file.clone();
                    updated.last_synced_at = existing.last_synced_at;
                    updated.sync_origin_id = existing.sync_origin_id;
                    if let Err(e) = self.connection_manager.update_group(new_id, updated) {
                        tracing::warn!(group = %group.name, %e, "Failed to update imported group fields");
                    }
                }

                // Map old group UUID to new group UUID
                group_uuid_map.insert(group.id, new_id);
                subgroup_map.insert(group.name.clone(), new_id);
            }
        }

        // Import connections with automatic conflict resolution. One snapshot
        // for the whole batch instead of one list clone per entry (D2-01).
        self.connection_manager.begin_persist_batch();
        for conn in &result.connections {
            let mut connection = conn.clone();

            // Sanitize imported values — strip trailing escape sequences
            // (e.g. literal \n from Remmina INI files)
            connection.name = rustconn_core::import::sanitize_imported_value(&connection.name);
            connection.host = rustconn_core::import::sanitize_imported_value(&connection.host);
            if let Some(ref username) = connection.username {
                let clean = rustconn_core::import::sanitize_imported_value(username);
                connection.username = if clean.is_empty() { None } else { Some(clean) };
            }

            // Check for Remmina group tag (format: "remmina:group_name")
            let remmina_group = connection
                .tags
                .iter()
                .find(|t| t.starts_with("remmina:"))
                .map(|t| t.strip_prefix("remmina:").unwrap_or("").to_string());

            // Remove the remmina group tag from tags
            connection.tags.retain(|t| !t.starts_with("remmina:"));

            // Determine target group
            let target_group_id = if let Some(group_name) = remmina_group {
                // Create subgroup for Remmina group if not exists
                if !subgroup_map.contains_key(&group_name)
                    && let Some(parent_id) = parent_group_id
                    && let Ok(id) = self
                        .connection_manager
                        .create_group_with_parent(group_name.clone(), parent_id)
                {
                    subgroup_map.insert(group_name.clone(), id);
                }
                subgroup_map.get(&group_name).copied()
            } else if let Some(existing_group_id) = connection.group_id {
                // Connection has a group from import - map to new UUID
                group_uuid_map
                    .get(&existing_group_id)
                    .copied()
                    .or(parent_group_id)
            } else {
                // Use parent import group
                parent_group_id
            };

            // Set the group
            connection.group_id = target_group_id;

            // Auto-resolve name conflicts using protocol-aware naming
            if self.connection_exists_by_name(&connection.name) {
                connection.name =
                    self.generate_unique_connection_name(&connection.name, connection.protocol);
            }

            // Import warns about invalid entries and never drops one.
            match self.connection_manager.import_connection(connection) {
                Ok(_) => imported += 1,
                Err(e) => tracing::warn!(name = %conn.name, %e, "Failed to import connection"),
            }
        }
        self.connection_manager.end_persist_batch();

        // Collect imported credentials keyed the way the resolver retrieves
        // them, for the caller to store into the backend the user actually chose.
        //
        // The connection lookup below needs `connection_manager`, so it runs
        // here on the main thread where it is cheap and in-memory. The storage
        // itself (`vault_ops::store_imported_credentials`) is the slow part — for
        // Bitwarden it is several seconds of CLI round trips PER credential — so
        // it must NOT run on this thread: the caller dispatches it to a
        // background task with a progress banner. Storing here used to freeze the
        // UI for the whole batch with no feedback, after an earlier W4 fix had
        // already moved it off the keyring onto the backend-aware `TransferPort`.
        let backend = self.settings().secrets.preferred_backend;
        let groups = self.connection_manager.list_groups_owned();
        for (conn_id, creds) in &result.credentials {
            // The key saving from the editor writes for this connection, in
            // its final group, so the editor's load button and a connect find it.
            let Some(conn) = self.connection_manager.get_connection(*conn_id) else {
                tracing::warn!(
                    connection_id = %conn_id,
                    "Skipping credential store: connection not found"
                );
                continue;
            };
            let Some(lookup_key) = crate::vault_ops::import_store_key(&groups, conn, backend)
            else {
                continue;
            };
            credential_entries.push((lookup_key, creds.clone()));
        }

        // Import smart folders with remapped group IDs
        if !result.smart_folders.is_empty() {
            let mut settings = self.settings().clone();
            for sf in &result.smart_folders {
                let mut folder = sf.clone();
                // Generate new ID to avoid collisions
                folder.id = Uuid::new_v4();
                // Remap filter_group_id to the new group UUID
                if let Some(old_gid) = folder.filter_group_id {
                    folder.filter_group_id = group_uuid_map.get(&old_gid).copied();
                }
                // Skip duplicates by name
                if !settings.smart_folders.iter().any(|f| f.name == folder.name) {
                    settings.smart_folders.push(folder);
                }
            }
            let _ = self.update_settings(settings);
            tracing::info!(count = result.smart_folders.len(), "Imported smart folders");
        }

        Ok(ImportOutcome {
            connections: imported,
            credential_entries,
        })
    }
}

/// `remote` with this device's own copy of the local-only and Group Sync fields
/// that a Simple Sync export strips, so that a content edit made elsewhere never
/// clobbers our SSH paths, UI state, or Master/Import configuration. Without
/// `local` the remote copy is used as is.
fn merge_remote_group(
    remote: &ConnectionGroup,
    local: Option<&ConnectionGroup>,
) -> ConnectionGroup {
    let mut merged = remote.clone();
    if let Some(local) = local {
        merged.expanded = local.expanded;
        merged.sort_order = local.sort_order;
        merged.ssh_key_path.clone_from(&local.ssh_key_path);
        merged.ssh_jump_host_id = local.ssh_jump_host_id;
        merged
            .ssh_fallback_jump_host_ids
            .clone_from(&local.ssh_fallback_jump_host_ids);
        merged.ssh_agent_socket.clone_from(&local.ssh_agent_socket);
        merged
            .kdbx_path_override
            .clone_from(&local.kdbx_path_override);
        merged.secret_backend = local.secret_backend;
        merged.secret_backend_off = local.secret_backend_off;
        merged.sync_mode = local.sync_mode;
        merged.sync_file.clone_from(&local.sync_file);
        merged.last_synced_at = local.last_synced_at;
    }
    merged
}

/// `remote` with this device's own copy of the fields a Simple Sync export
/// strips (issue #411): the KeePass database path, the backend profile and
/// vault entry choices, the port check, the web zoom, the last use, the pin and the
/// window. Without `local` the remote copy is used as is.
fn merge_remote_connection(remote: &Connection, local: Option<&Connection>) -> Connection {
    let mut merged = remote.clone();
    if let Some(local) = local {
        merged
            .kdbx_path_override
            .clone_from(&local.kdbx_path_override);
        merged.secret_backend = local.secret_backend;
        merged.secret_backend_off = local.secret_backend_off;
        merged.vault_entry.clone_from(&local.vault_entry);
        merged.vault_entry_off = local.vault_entry_off;
        merged.skip_port_check = local.skip_port_check;
        merged.last_connected = local.last_connected;
        merged.is_pinned = local.is_pinned;
        merged.pin_order = local.pin_order;
        merged.window_mode = local.window_mode;
        merged.window_geometry = local.window_geometry;
        merged.remember_window_position = local.remember_window_position;
        if let (ProtocolConfig::Web(web), ProtocolConfig::Web(local_web)) =
            (&mut merged.protocol_config, &local.protocol_config)
        {
            web.zoom_level = local_web.zoom_level;
        }
    }
    merged
}

/// Merges the `remote` variables into `local`, without those `tombstones` delete.
///
/// `persist` stores the merged list. If it fails, `local` is put back as it was
/// and the number of variables that could not be applied comes back with the
/// error. The rollback does not look at the error type, so any failure of the
/// save (disk, a locked store) takes the same path.
fn adopt_remote_variables<E>(
    local: &mut Vec<Variable>,
    remote: &[Variable],
    tombstones: &[Tombstone],
    persist: impl FnOnce(&[Variable]) -> Result<(), E>,
) -> Result<VariableChanges, (usize, E)> {
    let (merged, changes) = rustconn_core::sync::merge_shared_variables(local, remote, tombstones);
    if changes.total() == 0 {
        return Ok(changes);
    }
    persist(&merged).map_err(|e| (changes.total(), e))?;
    *local = merged;
    Ok(changes)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    fn flags(dirty: bool) -> (Rc<Cell<bool>>, Rc<Cell<bool>>) {
        (Rc::new(Cell::new(dirty)), Rc::new(Cell::new(false)))
    }

    #[test]
    fn export_guard_does_nothing_when_not_dirty() {
        let (dirty, in_flight) = flags(false);
        assert!(ExportGuard::begin(&dirty, &in_flight).is_none());
        assert!(!in_flight.get());
    }

    #[test]
    fn export_guard_keeps_a_change_made_during_a_running_export() {
        let (dirty, in_flight) = flags(true);
        let guard = ExportGuard::begin(&dirty, &in_flight).expect("export due");
        assert!(!dirty.get() && in_flight.get());
        // An edit while the worker writes: no second export starts, the flag stays.
        dirty.set(true);
        assert!(ExportGuard::begin(&dirty, &in_flight).is_none());
        assert!(dirty.get());
        guard.finish(true);
        assert!(!in_flight.get());
        // The next tick exports the newer change.
        assert!(ExportGuard::begin(&dirty, &in_flight).is_some());
    }

    #[test]
    fn export_guard_restores_dirty_after_failure_or_a_lost_worker() {
        let (dirty, in_flight) = flags(true);
        ExportGuard::begin(&dirty, &in_flight)
            .expect("export due")
            .finish(false);
        assert!(dirty.get() && !in_flight.get());

        // The callback was dropped without running (worker panicked).
        drop(ExportGuard::begin(&dirty, &in_flight).expect("export due"));
        assert!(dirty.get() && !in_flight.get());
    }

    use super::*;
    use rustconn_core::config::ConfigManager;
    use std::path::{Path, PathBuf};

    /// A rename arriving by Simple Sync migrates the password in the backend
    /// the connection uses here. The export clears that choice, so the
    /// migration must read the merged copy, which resolves to this device's
    /// profile, and not the remote one, which resolves to the default.
    #[test]
    fn a_synced_rename_resolves_to_this_devices_backend() {
        let profile = uuid::Uuid::new_v4();
        let mut local = Connection::new_ssh("db".into(), "10.0.0.1".into(), 22);
        local.secret_backend = Some(profile);
        local.kdbx_path_override = Some("/home/u/work.kdbx".into());
        local.vault_entry = Some(rustconn_core::models::VaultEntryRef {
            id: "item".into(),
            name: "Login".into(),
        });
        local.skip_port_check = true;
        let mut remote = local.clone();
        remote.name = "database".into();
        remote.skip_port_check = false;
        remote.secret_backend = None;
        remote.kdbx_path_override = None;
        remote.vault_entry = None;

        let merged = merge_remote_connection(&remote, Some(&local));
        assert_eq!(merged.name, "database");
        assert_eq!(
            rustconn_core::secret::resolve_secret_backend(&merged, &[]),
            Some(profile)
        );
        assert_eq!(merged.kdbx_path_override, local.kdbx_path_override);
        assert_eq!(merged.vault_entry, local.vault_entry);
        assert!(merged.skip_port_check);
        assert_eq!(
            rustconn_core::secret::resolve_secret_backend(&remote, &[]),
            None,
            "the remote copy alone loses the profile"
        );
        assert_eq!(merge_remote_connection(&remote, None), remote);
    }

    /// A change that could not be applied is counted on its own. It is not a
    /// local change (nothing to re-export or reload for it) but it must show.
    #[test]
    fn a_failed_change_is_reported_and_is_not_a_local_change() {
        let report = SimpleSyncReport {
            failed: 2,
            ..SimpleSyncReport::default()
        };
        assert!(report.is_empty());
        assert!(report.has_failures());
        assert!(!SimpleSyncReport::default().has_failures());
    }

    /// A device with Simple Sync on, and the path of the file it shares in `dir`.
    fn simple_sync_device(dir: &Path) -> (AppState, PathBuf) {
        named_device(dir, "config")
    }

    /// Like [`simple_sync_device`], with its configuration in `name`, so that several
    /// devices can share `dir`.
    fn named_device(dir: &Path, name: &str) -> (AppState, PathBuf) {
        let config = ConfigManager::with_config_dir(dir.join(name));
        let mut state = AppState::with_config_manager(config).unwrap();
        state.settings.sync.simple_sync_enabled = true;
        state.settings.sync.sync_dir = Some(dir.to_path_buf());
        state.sync_manager = SyncManager::new(state.settings.sync.clone());
        (state, dir.join("full-sync.rcn"))
    }

    /// Writes the shared file as another device would.
    fn publish(file: &Path, connections: Vec<Connection>, groups: Vec<ConnectionGroup>) {
        FullSyncExport::build(
            "0".into(),
            Uuid::new_v4(),
            "other".into(),
            connections,
            groups,
            Vec::new(),
            Vec::new(),
            Vec::new(),
            &[],
            Vec::new(),
        )
        .to_file(file)
        .unwrap();
    }

    /// An update the user ticked in the import review is applied; one whose saved
    /// connection changed after the review is left alone.
    #[test]
    fn import_updates_skip_a_saved_connection_that_changed_since_the_review() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _guard = rt.enter();
        let temp = tempfile::TempDir::new().unwrap();
        let (mut state, _) = simple_sync_device(temp.path());
        let a = state
            .connection_manager
            .create_connection_from(Connection::new_ssh("a".into(), "10.0.0.1".into(), 22))
            .unwrap();
        let b = state
            .connection_manager
            .create_connection_from(Connection::new_ssh("b".into(), "10.0.0.2".into(), 22))
            .unwrap();
        let update = |id: Uuid, at| {
            let mut connection = state.connection_manager.get_connection(id).unwrap().clone();
            connection.description = Some("from import".into());
            crate::dialogs::ImportUpdate {
                connection,
                base_updated_at: at,
            }
        };
        let a_at = state
            .connection_manager
            .get_connection(a)
            .unwrap()
            .updated_at;
        let ok = update(a, a_at);
        let outdated = update(b, chrono::Utc::now() - chrono::Duration::days(1));

        let report = state.apply_import_updates(vec![ok, outdated]).unwrap();
        assert_eq!((report.applied, report.skipped), (1, 1));
        assert_eq!(
            state
                .connection_manager
                .get_connection(a)
                .unwrap()
                .description
                .as_deref(),
            Some("from import")
        );
        assert_eq!(
            state
                .connection_manager
                .get_connection(b)
                .unwrap()
                .description,
            None
        );
        assert_eq!(
            state.apply_import_updates(Vec::new()).unwrap(),
            ImportUpdateReport::default()
        );
    }

    /// Batch Edit applies every update inside one persist batch; each edit lands
    /// in memory and the closure's result is handed back.
    #[test]
    fn a_persist_batch_applies_every_update_and_returns_the_result() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _guard = rt.enter();
        let temp = tempfile::TempDir::new().unwrap();
        let (mut state, _) = simple_sync_device(temp.path());
        let ids: Vec<Uuid> = (0..3)
            .map(|i| {
                state
                    .connection_manager
                    .create_connection_from(Connection::new_ssh(
                        format!("c{i}"),
                        "10.0.0.1".into(),
                        22,
                    ))
                    .unwrap()
            })
            .collect();
        let done = state.with_persist_batch(|state| {
            ids.iter()
                .filter(|id| {
                    let mut c = state.get_connection(**id).unwrap().clone();
                    c.port = 2222;
                    state.update_connection(**id, c).is_ok()
                })
                .count()
        });
        assert_eq!(done, 3);
        assert!(
            ids.iter()
                .all(|id| state.get_connection(*id).unwrap().port == 2222)
        );
    }

    /// A panic inside the batch must not leave persistence deferred: the drop
    /// guard ends the batch, so the next update reaches `connections.toml`.
    #[test]
    fn a_panic_in_a_persist_batch_does_not_leave_persistence_deferred() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _guard = rt.enter();
        let temp = tempfile::TempDir::new().unwrap();
        let (mut state, _) = simple_sync_device(temp.path());
        let id = state
            .connection_manager
            .create_connection_from(Connection::new_ssh("c".into(), "10.0.0.1".into(), 22))
            .unwrap();
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            state.with_persist_batch(|_| panic!("closure failed"))
        }));
        assert!(panicked.is_err());
        let mut c = state.get_connection(id).unwrap().clone();
        c.port = 3333;
        state.update_connection(id, c).unwrap();
        // The test's own runtime, not `AppState::flush_persistence`: its 5 s
        // timeout fails on a loaded machine running the whole suite.
        rt.block_on(state.connection_manager.flush_persistence())
            .unwrap();
        let saved =
            std::fs::read_to_string(temp.path().join("config").join("connections.toml")).unwrap();
        assert!(
            saved.contains("3333"),
            "update after the panic was not saved: {saved}"
        );
    }

    /// Published with one change missing, the file would lose that change on the
    /// other devices too. It waits for a sync that applies everything.
    #[test]
    fn nothing_is_exported_while_a_change_cannot_be_applied() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _guard = rt.enter();
        let temp = tempfile::TempDir::new().unwrap();
        let (mut state, file) = simple_sync_device(temp.path());
        let mine = Connection::new_ssh("mine".into(), "10.0.0.1".into(), 22);
        let mine = state
            .connection_manager
            .create_connection_from(mine)
            .unwrap();
        let theirs = Connection::new_ssh("theirs".into(), "10.0.0.2".into(), 22);
        let mut broken = Connection::new_ssh(String::new(), "10.0.0.3".into(), 22);
        publish(&file, vec![theirs, broken.clone()], Vec::new());
        let published = std::fs::read(&file).unwrap();

        let report = state.simple_sync_import_and_apply().unwrap();
        assert_eq!((report.created, report.failed), (1, 1));
        assert!(
            std::fs::read(&file).unwrap() == published,
            "the shared file was written"
        );

        broken.name = "repaired".into();
        publish(&file, vec![broken], Vec::new());
        let report = state.simple_sync_import_and_apply().unwrap();
        assert_eq!((report.created, report.failed), (1, 0));
        let exported = FullSyncExport::from_file(&file).unwrap();
        assert_eq!(exported.connections.len(), 3);
        assert!(exported.connections.iter().any(|c| c.id == mine));
    }

    /// Deleted here, restored on another device: the import brings the entry back
    /// with this device's own fields, and its old copy leaves the trash.
    #[test]
    fn an_import_takes_a_restored_entry_out_of_the_trash() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _guard = rt.enter();
        let temp = tempfile::TempDir::new().unwrap();
        let (mut state, file) = simple_sync_device(temp.path());
        let mut conn = Connection::new_ssh("old".into(), "10.0.0.1".into(), 22);
        conn.is_pinned = true;
        let mut group = ConnectionGroup::new("old".into());
        group.ssh_key_path = Some("/home/u/.ssh/work".into());
        let manager = &mut state.connection_manager;
        manager.create_connection_from(conn.clone()).unwrap();
        manager.create_group_from(group.clone()).unwrap();
        state.delete_connection(conn.id).unwrap();
        state.delete_group(group.id).unwrap();

        conn.name = "current".into();
        conn.touch();
        group.name = "current".into();
        group.touch();
        publish(&file, vec![conn.clone()], vec![group.clone()]);
        let report = state.simple_sync_import_and_apply().unwrap();

        assert_eq!((report.created, report.failed), (2, 0));
        assert!(state.trash_entries().is_empty());
        let live = state.get_connection(conn.id).unwrap();
        assert_eq!(live.name, "current");
        assert!(live.is_pinned);
        let live = state.get_group(group.id).unwrap();
        assert_eq!(live.name, "current");
        assert_eq!(live.ssh_key_path, group.ssh_key_path);
    }

    fn var(name: &str, secret: bool) -> Variable {
        let mut v = Variable::new(name, "x");
        v.is_secret = secret;
        v
    }

    /// Two devices each added a variable: both end up with both, and a name
    /// both have keeps its local value.
    #[test]
    fn add_and_add_keeps_both_and_never_overwrites() {
        let mut mine = var("shared", false);
        mine.value = "mine".into();
        let mut local = vec![var("a", false), mine];
        let mut theirs = var("shared", false);
        theirs.value = "theirs".into();
        let remote = vec![theirs, var("b", false), var("s", true)];
        let added = adopt_remote_variables(&mut local, &remote, &[], |_| Ok::<(), String>(()))
            .unwrap()
            .created;
        assert_eq!(added, 1, "only b: shared exists, s is secret");
        let names: Vec<_> = local.iter().map(|v| v.name.as_str()).collect();
        assert_eq!(names, ["a", "shared", "b"]);
        assert_eq!(local[1].value, "mine");
    }

    /// A failed save takes the added variables back out and reports how many
    /// were lost, whatever the error type is.
    #[test]
    fn a_failed_save_rolls_the_variables_back() {
        #[derive(Debug, PartialEq)]
        struct Locked;
        let mut local = vec![var("a", false)];
        let remote = vec![var("b", false), var("c", false)];
        let err = adopt_remote_variables(&mut local, &remote, &[], |_| Err(Locked)).unwrap_err();
        assert_eq!(err, (2, Locked));
        assert_eq!(local, vec![var("a", false)]);
    }

    /// Also when a variable was deleted or replaced: every one is back as it was.
    #[test]
    fn a_failed_save_brings_deleted_and_replaced_variables_back() {
        use rustconn_core::config::merge::Mergeable;
        let dated = |name: &str, value: &str, day| {
            let mut v = Variable::new(name, value);
            v.updated_at = Some(chrono::DateTime::UNIX_EPOCH + chrono::Duration::days(day));
            v
        };
        let before = vec![var("gone", false), dated("edited", "old", 1)];
        let tombstones = [Tombstone::new(
            SyncEntityType::Variable,
            before[0].merge_id(),
        )];
        let remote = vec![dated("edited", "new", 2), var("added", false)];
        let mut local = before.clone();
        let result = adopt_remote_variables(&mut local, &remote, &tombstones, |_| Err("disk"));
        assert_eq!(result, Err((3, "disk")));
        assert_eq!(local, before);
    }

    /// What the application does with the shared file at its start.
    fn start(state: &mut AppState) -> SimpleSyncReport {
        let device = state.settings.sync.device_id;
        if state.sync_manager().should_import_simple_sync(device) {
            state.simple_sync_import_and_apply().unwrap()
        } else {
            SimpleSyncReport::default()
        }
    }

    /// What Save in the Variables dialog does, then the export that follows.
    fn edit(state: &mut AppState, change: impl FnOnce(&mut Vec<Variable>)) {
        let before = state.settings.global_variables.clone();
        let mut after = before.clone();
        change(&mut after);
        rustconn_core::sync::stamp_edited_variables(&before, &mut after);
        state.settings.global_variables = after.clone();
        state.config_manager.save_variables(&after).unwrap();
        state.record_variable_tombstones(&before, &after);
        state.simple_sync_export().unwrap();
    }

    fn values(variables: &[Variable]) -> Vec<(&str, &str)> {
        let mut values: Vec<_> = variables
            .iter()
            .map(|v| (v.name.as_str(), v.value.as_str()))
            .collect();
        values.sort_unstable();
        values
    }

    /// The command line, as a second `ConfigManager` on the directory of `state`.
    fn cli_saves(state: &AppState, tombstones: &[Tombstone]) {
        let cli = ConfigManager::with_config_dir(state.config_manager.config_dir().to_path_buf());
        cli.save_tombstones(tombstones).unwrap();
    }

    fn has(tombstones: &[Tombstone], id: Uuid) -> bool {
        tombstones.iter().any(|t| t.id == id)
    }

    /// T1: a GUI write of tombstones keeps one the command line saved meanwhile.
    #[test]
    fn a_gui_write_keeps_a_tombstone_of_the_command_line() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _guard = rt.enter();
        let temp = tempfile::TempDir::new().unwrap();
        let (mut gui, _) = simple_sync_device(temp.path());
        let (cli_id, gui_id) = (Uuid::new_v4(), Uuid::new_v4());
        cli_saves(&gui, &[Tombstone::new(SyncEntityType::Variable, cli_id)]);

        gui.record_tombstone(SyncEntityType::Connection, gui_id);

        let disk = gui.config_manager.load_tombstones().unwrap();
        assert!(has(&disk, cli_id) && has(&disk, gui_id));
        assert!(has(&gui.tombstones, cli_id));
    }

    /// T2: the export of the GUI carries a tombstone the command line saved.
    #[test]
    fn the_export_carries_a_tombstone_of_the_command_line() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _guard = rt.enter();
        let temp = tempfile::TempDir::new().unwrap();
        let (gui, file) = simple_sync_device(temp.path());
        let cli_id = Uuid::new_v4();
        cli_saves(&gui, &[Tombstone::new(SyncEntityType::Variable, cli_id)]);

        gui.simple_sync_export().unwrap();

        let shared = FullSyncExport::from_file(&file).unwrap();
        assert!(has(&shared.tombstones, cli_id));
        assert!(has(&gui.build_simple_sync_local_state().tombstones, cli_id));
    }

    /// T3: an expired tombstone on disk does not come back, and one that is read
    /// fine does not hide a failure to read: memory stays when the file is broken.
    #[test]
    fn an_expired_tombstone_on_disk_is_not_resurrected() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _guard = rt.enter();
        let temp = tempfile::TempDir::new().unwrap();
        let (mut gui, file) = simple_sync_device(temp.path());
        let (old_id, fresh_id, gui_id) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let retention = gui.settings.sync.tombstone_retention_days;
        let mut old = Tombstone::new(SyncEntityType::Variable, old_id);
        old.deleted_at -= chrono::Duration::days(i64::from(retention) + 1);
        let fresh = Tombstone::new(SyncEntityType::Variable, fresh_id);
        cli_saves(&gui, &[old, fresh]);

        gui.record_tombstone(SyncEntityType::Connection, gui_id);
        let disk = gui.config_manager.load_tombstones().unwrap();
        assert!(!has(&disk, old_id) && !has(&gui.tombstones, old_id));
        assert!(has(&disk, fresh_id) && has(&disk, gui_id));
        gui.simple_sync_export().unwrap();
        assert!(!has(
            &FullSyncExport::from_file(&file).unwrap().tombstones,
            old_id
        ));

        // An unreadable file leaves the memory alone.
        std::fs::write(
            gui.config_manager.config_dir().join("tombstones.toml"),
            "{{ not toml",
        )
        .unwrap();
        assert!(has(&gui.tombstones_with_disk(), gui_id));
    }

    /// The life of a variable on two devices: deleted, created again, edited,
    /// renamed, made secret.
    #[test]
    fn changes_of_a_variable_reach_the_other_device() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _guard = rt.enter();
        let temp = tempfile::TempDir::new().unwrap();
        let (mut a, file) = named_device(temp.path(), "a");
        let (mut b, _) = named_device(temp.path(), "b");
        // From before variables had dates, on both devices.
        for device in [&mut a, &mut b] {
            let old = [Variable::new("x", "1"), Variable::new("y", "1")];
            device.settings.global_variables = old.to_vec();
            device.config_manager.save_variables(&old).unwrap();
        }

        edit(&mut a, |vars| vars.retain(|v| v.name != "x"));
        let report = start(&mut b);
        assert_eq!((report.deleted, report.deleted_variables), (1, 1));
        assert_eq!(values(&b.settings.global_variables), [("y", "1")]);
        // B has written the file; A keeps the deletion and has nothing to add.
        assert!(start(&mut a).is_empty());
        assert_eq!(values(&a.settings.global_variables), [("y", "1")]);

        edit(&mut a, |vars| vars.push(Variable::new("x", "2")));
        assert_eq!(start(&mut b).created, 1);
        assert_eq!(
            values(&b.settings.global_variables),
            [("x", "2"), ("y", "1")]
        );
        edit(&mut b, |vars| vars.last_mut().unwrap().value = "3".into());
        assert_eq!(start(&mut a).updated, 1);
        assert_eq!(
            values(&a.settings.global_variables),
            [("x", "3"), ("y", "1")]
        );
        assert_eq!(a.settings.global_variables, b.settings.global_variables);

        edit(&mut a, |vars| vars.last_mut().unwrap().name = "z".into());
        let report = start(&mut b);
        assert_eq!((report.created, report.deleted), (1, 1));
        assert_eq!(
            values(&b.settings.global_variables),
            [("y", "1"), ("z", "3")]
        );

        // B still has the plain value: it goes, and A keeps its secret one.
        edit(&mut a, |vars| {
            let z = vars.last_mut().unwrap();
            z.is_secret = true;
            z.value.clear();
        });
        assert_eq!(start(&mut b).deleted_variables, 1);
        assert_eq!(values(&b.settings.global_variables), [("y", "1")]);
        start(&mut a);
        assert_eq!(
            values(&a.settings.global_variables),
            [("y", "1"), ("z", "")]
        );
        let shared = FullSyncExport::from_file(&file).unwrap();
        assert_eq!(values(&shared.variables), [("y", "1")]);

        // Deleting the secret one is nobody else's business.
        let tombstones = a.tombstones.len();
        edit(&mut a, |vars| vars.retain(|v| !v.is_secret));
        assert_eq!(a.tombstones.len(), tombstones);

        // What a device holds after a sync is also what it has saved.
        for device in [&a, &b] {
            let saved = device.config_manager.load_variables().unwrap();
            assert_eq!(saved, device.settings.global_variables);
        }
    }

    /// An edit made after the deletion on another device is not lost, whichever
    /// device starts first.
    #[test]
    fn a_later_edit_outlives_a_deletion() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _guard = rt.enter();
        let temp = tempfile::TempDir::new().unwrap();
        let (mut a, _) = named_device(temp.path(), "a");
        let (mut b, _) = named_device(temp.path(), "b");
        for device in [&mut a, &mut b] {
            device.settings.global_variables = vec![Variable::new("x", "1")];
        }
        edit(&mut a, |vars| vars.clear());
        edit(&mut b, |vars| vars[0].value = "2".into());
        // B wrote the file without having seen the deletion.
        assert_eq!(start(&mut a).created, 1);
        assert!(start(&mut b).is_empty());
        for device in [&a, &b] {
            assert_eq!(values(&device.settings.global_variables), [("x", "2")]);
        }
    }

    /// A device with RustConn 0.30.2 knows neither dates nor deletions of variables:
    /// it drops the dates and publishes a variable missing from the file again.
    /// Both devices would write the file at every start if that counted as a change.
    #[test]
    fn a_device_with_an_older_version_does_not_start_an_export_loop() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _guard = rt.enter();
        let temp = tempfile::TempDir::new().unwrap();
        let (mut new, file) = simple_sync_device(temp.path());
        let device = Uuid::new_v4();
        let mut old = old_list();
        let mut old_tombstones = Vec::new();
        let mut start_old = || {
            let shared = FullSyncExport::from_file(&file).unwrap();
            if shared.device_id == device {
                return;
            }
            for v in &shared.variables {
                if !old.iter().any(|own| own.name == v.name) {
                    old.push(Variable::new(&v.name, &v.value));
                }
            }
            rustconn_core::sync::adopt_remote_tombstones(
                &mut old_tombstones,
                &shared.tombstones,
                30,
            );
            if old
                .iter()
                .any(|own| !shared.variables.iter().any(|v| v.name == own.name))
            {
                FullSyncExport::build(
                    "0.30.2".into(),
                    device,
                    "old".into(),
                    Vec::new(),
                    Vec::new(),
                    Vec::new(),
                    Vec::new(),
                    Vec::new(),
                    &old,
                    old_tombstones.clone(),
                )
                .to_file(&file)
                .unwrap();
            }
        };
        new.settings.global_variables = old_list();
        edit(&mut new, |vars| {
            vars.retain(|v| v.name != "x");
            vars[0].value = "2".into();
        });

        start_old();
        let written = std::fs::read(&file).unwrap();
        let shared = FullSyncExport::from_file(&file).unwrap();
        assert_eq!(values(&shared.variables), [("x", "1"), ("y", "1")]);
        for _ in 0..3 {
            assert!(start(&mut new).is_empty());
            start_old();
            assert!(
                std::fs::read(&file).unwrap() == written,
                "the shared file was written again"
            );
        }
        assert_eq!(values(&new.settings.global_variables), [("y", "2")]);
    }

    fn old_list() -> Vec<Variable> {
        vec![Variable::new("x", "1"), Variable::new("y", "1")]
    }

    /// A sync that failed once succeeds on the retry, and a repeat sync is a
    /// no-op that does not even save.
    #[test]
    fn a_repeat_sync_is_idempotent_by_name_and_a_retry_succeeds() {
        let mut local = Vec::new();
        let remote = vec![var("b", false)];
        assert!(adopt_remote_variables(&mut local, &remote, &[], |_| Err("disk")).is_err());
        assert!(local.is_empty());
        assert_eq!(
            adopt_remote_variables(&mut local, &remote, &[], |_| Ok::<(), &str>(()))
                .map(|changes| changes.created),
            Ok(1)
        );
        let again = adopt_remote_variables(&mut local, &remote, &[], |_| -> Result<(), &str> {
            panic!("nothing changed, nothing to save")
        });
        assert_eq!(again, Ok(VariableChanges::default()));
        assert_eq!(local.len(), 1);
    }

    /// A deleted entry that another device restored comes back with what only
    /// this device knows, taken from its copy in the trash.
    #[test]
    fn an_entry_restored_elsewhere_keeps_this_devices_fields() {
        let remote = ConnectionGroup::new("current".into());
        let mut trashed = remote.clone();
        trashed.name = "old".into();
        trashed.ssh_key_path = Some("/home/u/.ssh/work".into());
        trashed.sync_mode = rustconn_core::sync::SyncMode::Master;
        trashed.sync_file = Some("current.rcn".into());
        let merged = merge_remote_group(&remote, Some(&trashed));
        assert_eq!(merged.name, "current");
        assert_eq!(merged.updated_at, remote.updated_at);
        assert_eq!(merged.ssh_key_path, trashed.ssh_key_path);
        assert_eq!(merged.sync_mode, trashed.sync_mode);
        assert_eq!(merged.sync_file, trashed.sync_file);
        assert_eq!(merge_remote_group(&remote, None).ssh_key_path, None);

        let remote = Connection::new_ssh("current".into(), "10.0.0.1".into(), 22);
        let mut trashed = remote.clone();
        trashed.name = "old".into();
        trashed.last_connected = Some(remote.created_at);
        trashed.is_pinned = true;
        let merged = merge_remote_connection(&remote, Some(&trashed));
        assert_eq!(merged.name, "current");
        assert_eq!(merged.updated_at, remote.updated_at);
        assert_eq!(merged.last_connected, trashed.last_connected);
        assert!(merged.is_pinned);
    }
}
