//! Configuration manager for TOML file operations
//!
//! This module provides the `ConfigManager` which handles loading and saving
//! configuration files for connections, groups, snippets, and application settings.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use super::app_lock::AppLock;
use super::merge::{Mergeable, SharedBase, merge_three_way};
use super::settings::AppSettings;
use super::version_skew::{self, Existing, RUNNING_VERSION, is_newer_than_running};
use crate::cluster::Cluster;
use crate::error::{ConfigError, ConfigResult};
use crate::models::{
    Connection, ConnectionGroup, ConnectionHistoryEntry, ConnectionTemplate, Snippet,
    WorkspaceProfile,
};
use crate::sync::tombstone::Tombstone;

/// File names for configuration files
pub(super) const CONNECTIONS_FILE: &str = "connections.toml";
const GROUPS_FILE: &str = "groups.toml";
const SNIPPETS_FILE: &str = "snippets.toml";
const CLUSTERS_FILE: &str = "clusters.toml";
const TEMPLATES_FILE: &str = "templates.toml";
const HISTORY_FILE: &str = "history.toml";
const TRASH_FILE: &str = "trash.toml";
const WORKSPACE_PROFILES_FILE: &str = "workspace_profiles.toml";
const TOMBSTONES_FILE: &str = "tombstones.toml";
pub(super) const CONFIG_FILE: &str = "config.toml";
/// The secret backend profiles, apart from `config.toml`: see
/// [`super::settings::BackendProfilesFile`].
const PROFILES_FILE: &str = "secret_backends.toml";
/// The App Lock, apart from `config.toml`: see [`crate::config::app_lock`].
pub(super) const APP_LOCK_FILE: &str = "app_lock.toml";
/// The settings needed before the unlock, when `config.toml` is encrypted: see
/// [`super::encryption::startup_ui_file`].
pub(super) const EARLY_UI_FILE: &str = "early_ui.toml";

/// The files in the configuration directory that say something about the user's
/// connections: the ones the App Lock can encrypt (see [`super::encryption`]).
pub(super) const DATA_FILES: &[&str] = &[
    CONNECTIONS_FILE,
    GROUPS_FILE,
    SNIPPETS_FILE,
    CLUSTERS_FILE,
    TEMPLATES_FILE,
    HISTORY_FILE,
    TRASH_FILE,
    WORKSPACE_PROFILES_FILE,
    TOMBSTONES_FILE,
    CONFIG_FILE,
    PROFILES_FILE,
    SESSION_RESTORE_FILE,
    ROUTES_FILE,
];
/// The sessions to reopen at the next start, by connection name.
const SESSION_RESTORE_FILE: &str = "session_restore.json";
/// The last route of each connection: host, port and user name.
const ROUTES_FILE: &str = "connection-routes.json";

/// How long a config write waits for the `.lock` another *process* holds.
///
/// Bounded on purpose. `save_settings` runs synchronously on the GTK main
/// thread, so an unbounded `flock(LOCK_EX)` there is an unbounded UI freeze —
/// and a stale lock is easy to come by: a `rustconn-cli` stopped in a debugger,
/// a second instance wedged on a hung network filesystem. Generous next to the
/// work it protects (serialize a few hundred KB, fsync, rename).
const LOCK_WAIT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// Poll interval while waiting for the lock.
///
/// `File::try_lock` offers no timed acquire, so the wait is a poll. Short enough that the
/// ordinary case — a lock held for the length of one fsync — is barely delayed.
const LOCK_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(25);

/// Serializes config writes inside this process.
///
/// `flock(2)` is held per *open file description*, so two `acquire_lock()` calls
/// contend even on the same thread — and the app has four independent writers:
/// the three debounce workers in [`crate::connection::ConnectionManager`]
/// (connections, groups, trash), the history flusher on its own thread, and the
/// synchronous `save_settings` calls from GTK callbacks. A single connect starts
/// two of those 2-second debounces at the same instant, so they woke together
/// and one found the lock taken — which is what produced a steady stream of
/// "waiting for another rustconn instance" with no other instance running.
///
/// Taking this first means the in-process writers queue instead of racing, and
/// the `flock` below is left doing the job it is actually for: keeping *other
/// processes* out. Held only inside [`ConfigManager::write_locked`], which does
/// not call itself, so it cannot deadlock against itself.
static CONFIG_WRITE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The trash as it is stored: trashed connections and trashed groups, each with
/// the time it was trashed.
pub type TrashLists = (
    Vec<(Connection, chrono::DateTime<chrono::Utc>)>,
    Vec<(ConnectionGroup, chrono::DateTime<chrono::Utc>)>,
);

/// Marked config files a newer `RustConn` wrote, by path, with the version that wrote each.
type NewerFiles = std::collections::BTreeMap<PathBuf, String>;

/// Wrapper for serializing a list of connections
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
struct ConnectionsFile<'a> {
    /// Version of the `RustConn` that wrote the file; see [`AppSettings::written_by`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    written_by: Option<String>,
    #[serde(default)]
    connections: std::borrow::Cow<'a, [Connection]>,
}

/// The `written_by` line of a connections file rendered on its own.
#[derive(serde::Serialize)]
struct ConnectionsHeader<'a> {
    written_by: &'a str,
}

/// Wrapper for serializing a list of groups
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
struct GroupsFile<'a> {
    /// Version of the `RustConn` that wrote the file; see [`AppSettings::written_by`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    written_by: Option<String>,
    #[serde(default)]
    groups: std::borrow::Cow<'a, [ConnectionGroup]>,
}

/// A file wrapper that records which `RustConn` version wrote it.
trait Marked {
    /// The `written_by` marker as loaded.
    fn marker(&self) -> Option<&str>;
}

impl Marked for ConnectionsFile<'_> {
    fn marker(&self) -> Option<&str> {
        self.written_by.as_deref()
    }
}

impl Marked for GroupsFile<'_> {
    fn marker(&self) -> Option<&str> {
        self.written_by.as_deref()
    }
}

impl Marked for SnippetsFile<'_> {
    fn marker(&self) -> Option<&str> {
        self.written_by.as_deref()
    }
}

impl Marked for ClustersFile<'_> {
    fn marker(&self) -> Option<&str> {
        self.written_by.as_deref()
    }
}

impl Marked for TemplatesFile<'_> {
    fn marker(&self) -> Option<&str> {
        self.written_by.as_deref()
    }
}

impl Marked for WorkspaceProfilesFile<'_> {
    fn marker(&self) -> Option<&str> {
        self.written_by.as_deref()
    }
}

impl Marked for HistoryFile<'_> {
    fn marker(&self) -> Option<&str> {
        self.written_by.as_deref()
    }
}

impl Marked for TombstonesFile<'_> {
    fn marker(&self) -> Option<&str> {
        self.written_by.as_deref()
    }
}

impl Marked for TrashFile<'_> {
    fn marker(&self) -> Option<&str> {
        self.written_by.as_deref()
    }
}

/// Wrapper for serializing a list of snippets
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
struct SnippetsFile<'a> {
    /// Version of the `RustConn` that wrote the file; see [`AppSettings::written_by`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    written_by: Option<String>,
    #[serde(default)]
    snippets: std::borrow::Cow<'a, [Snippet]>,
}

/// Wrapper for serializing a list of clusters
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
struct ClustersFile<'a> {
    /// Version of the `RustConn` that wrote the file; see [`AppSettings::written_by`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    written_by: Option<String>,
    #[serde(default)]
    clusters: std::borrow::Cow<'a, [Cluster]>,
}

/// Wrapper for serializing a list of templates
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
struct TemplatesFile<'a> {
    /// Version of the `RustConn` that wrote the file; see [`AppSettings::written_by`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    written_by: Option<String>,
    #[serde(default)]
    templates: std::borrow::Cow<'a, [ConnectionTemplate]>,
}

/// Wrapper for serializing connection history
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
struct HistoryFile<'a> {
    /// Version of the `RustConn` that wrote the file; see [`AppSettings::written_by`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    written_by: Option<String>,
    #[serde(default)]
    entries: std::borrow::Cow<'a, [ConnectionHistoryEntry]>,
}

/// Wrapper for serializing Simple Sync tombstones
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
struct TombstonesFile<'a> {
    /// Version of the `RustConn` that wrote the file; see [`AppSettings::written_by`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    written_by: Option<String>,
    #[serde(default)]
    tombstones: std::borrow::Cow<'a, [Tombstone]>,
}

/// Wrapper for serializing trash (deleted items)
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub(super) struct TrashFile<'a> {
    /// Version of the `RustConn` that wrote the file; see [`AppSettings::written_by`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    written_by: Option<String>,
    #[serde(default)]
    pub connections: std::borrow::Cow<'a, [(Connection, chrono::DateTime<chrono::Utc>)]>,
    #[serde(default)]
    pub groups: std::borrow::Cow<'a, [(ConnectionGroup, chrono::DateTime<chrono::Utc>)]>,
}

/// Wrapper for serializing workspace profiles
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
struct WorkspaceProfilesFile<'a> {
    /// Version of the `RustConn` that wrote the file; see [`AppSettings::written_by`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    written_by: Option<String>,
    #[serde(default)]
    profiles: std::borrow::Cow<'a, [WorkspaceProfile]>,
}

/// What [`ConfigManager::backup_connections_file_status`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackupStatus {
    /// A new copy of the current file was made.
    Created,
    /// A copy was already there and is kept as it is; it holds an older state.
    KeptOlder,
    /// There is no `connections.toml`, so nothing was copied.
    NothingToBackUp,
}

/// Configuration manager for `RustConn`
///
/// Handles loading and saving configuration files in TOML format.
/// Configuration is stored in `~/.config/rustconn/` by default.
#[derive(Debug, Clone)]
pub struct ConfigManager {
    /// Base directory for configuration files
    config_dir: PathBuf,
    /// Whether `ensure_config_dir()` has already succeeded (avoids repeated syscalls)
    dir_ensured: std::sync::Arc<AtomicBool>,
    /// Do not overwrite either settings file if startup could not preserve it.
    settings_write_blocked: std::sync::Arc<AtomicBool>,
    /// Marked files this process loaded that a newer `RustConn` wrote and that
    /// have not been backed up yet.
    ///
    /// Shared across clones like `dir_ensured`, because a file is rarely saved
    /// through the handle that loaded it: `ConnectionManager` saves on debounce
    /// workers that hold clones of their own. [`Self::write_locked`] takes a file
    /// out of here the first time it overwrites it, after copying it aside.
    newer_files: std::sync::Arc<std::sync::Mutex<NewerFiles>>,
    /// Files whose `written_by` marker this process has already read, by a load
    /// or by [`Self::probe_unseen_marker`].
    ///
    /// Shared across clones for the same reason as `newer_files`. A save of a
    /// path not in here reads the marker on disk first, once, so a file that was
    /// never loaded still gets its backup.
    marker_seen: std::sync::Arc<std::sync::Mutex<std::collections::BTreeSet<PathBuf>>>,
    /// The global variables this handle last read from or wrote to `config.toml`,
    /// or `None` before it has done either.
    ///
    /// The base of the by-name merge in [`Self::save_settings`]. Shared across
    /// clones, like the fields above, because the handle that loads the settings
    /// is rarely the one that saves them.
    variables_base: std::sync::Arc<std::sync::Mutex<Option<Vec<crate::variables::Variable>>>>,
}

/// The configuration directory chosen for this process, if any.
static CONFIG_DIR_OVERRIDE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Makes this process use `dir` as its RustConn configuration directory.
///
/// Meant for `--config-dir` at startup, before anything reads a configuration
/// file. Returns `false` when a directory was already chosen; the first call
/// wins, so a later one cannot move the directory under a running program.
pub fn set_config_dir_override(dir: PathBuf) -> bool {
    CONFIG_DIR_OVERRIDE.set(dir).is_ok()
}

/// The directory [`set_config_dir_override`] chose, else the non-empty
/// `RUSTCONN_CONFIG_DIR` environment variable, else `None`.
#[must_use]
pub fn config_dir_override() -> Option<PathBuf> {
    if let Some(dir) = CONFIG_DIR_OVERRIDE.get() {
        return Some(dir.clone());
    }
    std::env::var_os("RUSTCONN_CONFIG_DIR")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
}

/// The RustConn configuration directory: the override of
/// [`config_dir_override`], else `<user config dir>/rustconn`.
///
/// Everything that keeps a file beside `config.toml` resolves its directory
/// here, so a run with another directory does not write into the default one.
#[must_use]
pub fn rustconn_config_dir() -> Option<PathBuf> {
    config_dir_override().or_else(|| dirs::config_dir().map(|dir| dir.join("rustconn")))
}

impl ConfigManager {
    /// File name of the application settings, for [`Self::quarantine_unreadable`].
    pub const SETTINGS_FILE_NAME: &str = CONFIG_FILE;
    /// File name of the saved clusters, for [`Self::quarantine_unreadable`].
    pub const CLUSTERS_FILE_NAME: &str = CLUSTERS_FILE;
    /// File name of the connection history, for [`Self::quarantine_unreadable`].
    pub const HISTORY_FILE_NAME: &str = HISTORY_FILE;
    /// File name of the Simple Sync tombstones, for [`Self::quarantine_unreadable`].
    pub const TOMBSTONES_FILE_NAME: &str = TOMBSTONES_FILE;
    /// File name of the session snapshot, for [`Self::read_private_file`].
    pub const SESSION_RESTORE_FILE_NAME: &str = SESSION_RESTORE_FILE;
    /// File name of the routing memory, for [`Self::read_private_file`].
    pub const ROUTES_FILE_NAME: &str = ROUTES_FILE;

    /// Creates a new `ConfigManager` with the default configuration directory
    ///
    /// The default directory is `~/.config/rustconn/`, unless
    /// [`set_config_dir_override`] or the `RUSTCONN_CONFIG_DIR` environment
    /// variable names another (see [`rustconn_config_dir`]).
    ///
    /// # Errors
    ///
    /// Returns an error if the home directory cannot be determined.
    pub fn new() -> ConfigResult<Self> {
        let config_dir = rustconn_config_dir()
            .ok_or_else(|| ConfigError::NotFound(PathBuf::from("~/.config")))?;
        Ok(Self {
            config_dir,
            dir_ensured: std::sync::Arc::new(AtomicBool::new(false)),
            settings_write_blocked: std::sync::Arc::default(),
            newer_files: std::sync::Arc::default(),
            marker_seen: std::sync::Arc::default(),
            variables_base: std::sync::Arc::default(),
        })
    }

    /// Creates a new `ConfigManager` with a custom configuration directory
    ///
    /// This is useful for testing or non-standard configurations.
    #[must_use]
    pub fn with_config_dir(config_dir: PathBuf) -> Self {
        Self {
            config_dir,
            dir_ensured: std::sync::Arc::new(AtomicBool::new(false)),
            settings_write_blocked: std::sync::Arc::default(),
            newer_files: std::sync::Arc::default(),
            marker_seen: std::sync::Arc::default(),
            variables_base: std::sync::Arc::default(),
        }
    }

    /// Returns the configuration directory path
    #[must_use]
    pub fn config_dir(&self) -> &Path {
        &self.config_dir
    }

    /// Ensures the configuration directory exists
    ///
    /// Creates the directory and any parent directories if they don't exist.
    ///
    /// # Errors
    ///
    /// Returns an error if the directory cannot be created.
    pub fn ensure_config_dir(&self) -> ConfigResult<()> {
        // Fast path: directory already ensured in this process lifetime
        if self.dir_ensured.load(Ordering::Relaxed) {
            return Ok(());
        }

        let created = !self.config_dir.exists();
        if created {
            fs::create_dir_all(&self.config_dir).map_err(|e| {
                ConfigError::Write(format!(
                    "Failed to create config directory {}: {}",
                    self.config_dir.display(),
                    e
                ))
            })?;
        }

        // Restrict directory permissions to owner-only (0700), but only on a
        // directory RustConn made or one that already holds its `config.toml`:
        // `--config-dir` can name any folder of the user's, which is not ours
        // to chmod.
        #[cfg(unix)]
        if created || self.config_dir.join(CONFIG_FILE).is_file() {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&self.config_dir, fs::Permissions::from_mode(0o700)).map_err(
                |e| {
                    ConfigError::Write(format!(
                        "Failed to set permissions on {}: {}",
                        self.config_dir.display(),
                        e
                    ))
                },
            )?;
        }

        self.dir_ensured.store(true, Ordering::Relaxed);
        Ok(())
    }

    /// Acquires an exclusive advisory lock on the configuration directory.
    ///
    /// Returns the lock file handle, which holds the lock until dropped. When the
    /// lock is held elsewhere this waits for it, but only up to
    /// [`LOCK_WAIT_TIMEOUT`] — it used to block forever, which on the GTK main
    /// thread means a frozen window with no way out.
    ///
    /// Callers that write should go through [`Self::write_locked`], which also
    /// takes [`CONFIG_WRITE_LOCK`] so this process's own writers do not contend
    /// here.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::Lock`] if the lock file cannot be created, if
    /// locking fails outright, or if the lock is still held after
    /// [`LOCK_WAIT_TIMEOUT`].
    pub fn acquire_lock(&self) -> ConfigResult<fs::File> {
        self.ensure_config_dir()?;
        let lock_path = self.config_dir.join(".lock");
        let lock_file = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&lock_path)
            .map_err(|e| {
                ConfigError::Lock(format!(
                    "Failed to open lock file {}: {}",
                    lock_path.display(),
                    e
                ))
            })?;

        if lock_file.try_lock().is_ok() {
            return Ok(lock_file);
        }

        // Busy. Poll to a deadline rather than blocking indefinitely. The message
        // no longer claims another *instance* holds it: with CONFIG_WRITE_LOCK in
        // front of every write, reaching here does mean another process, but this
        // function is public and says only what it can actually observe.
        tracing::info!(
            lock = %lock_path.display(),
            timeout_secs = LOCK_WAIT_TIMEOUT.as_secs(),
            "Config lock is held elsewhere; waiting"
        );
        let deadline = std::time::Instant::now() + LOCK_WAIT_TIMEOUT;
        loop {
            std::thread::sleep(LOCK_POLL_INTERVAL);
            if lock_file.try_lock().is_ok() {
                return Ok(lock_file);
            }
            if std::time::Instant::now() >= deadline {
                return Err(ConfigError::Lock(format!(
                    "timed out after {}s waiting for the config lock on {}; \
                     another process may be holding it",
                    LOCK_WAIT_TIMEOUT.as_secs(),
                    lock_path.display()
                )));
            }
        }
    }

    /// Writes `content` to `path` atomically, holding both write locks.
    ///
    /// The single place config bytes reach the disk: temp file, owner-only
    /// permissions, fsync, rename. [`Self::save_toml_file`] and
    /// [`Self::save_toml_file_async`] both funnel through here, which is how the
    /// two stay in step — they used to be separate copies of this sequence, each
    /// commented "matches the other". Being the one place is also why the backup
    /// of a file a newer `RustConn` wrote happens here: see
    /// [`Self::back_up_newer_file`].
    fn write_locked(&self, path: &Path, content: &str) -> ConfigResult<()> {
        self.with_write_lock(|manager| manager.write_unlocked(path, content))
    }

    /// Runs `body` holding both write locks.
    ///
    /// For a read-merge-write, which must not let another writer in between its
    /// read and its write. `body` may call [`Self::write_unlocked`] but never
    /// [`Self::write_locked`] or anything else that takes the locks again.
    pub(super) fn with_write_lock<R>(
        &self,
        body: impl FnOnce(&Self) -> ConfigResult<R>,
    ) -> ConfigResult<R> {
        // In-process writers queue here; see CONFIG_WRITE_LOCK. The guard holds
        // `()`, so a poisoned mutex carries no invalid state and recovering is
        // strictly better than propagating a panic from an unrelated writer.
        let _serialized = CONFIG_WRITE_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        // Advisory lock against other processes (released on drop)
        let _lock = self.acquire_lock()?;

        body(self)
    }

    /// The write itself, for a caller already inside [`Self::with_write_lock`].
    fn write_unlocked(&self, path: &Path, content: &str) -> ConfigResult<()> {
        self.write_unlocked_as(path, content, true)
    }

    /// [`Self::write_unlocked`], saying whether `content` is purely this
    /// process's own state. A merged save that took entries in from the file is
    /// not: the config watcher must still report it, so the reload brings those
    /// entries into memory.
    fn write_unlocked_as(&self, path: &Path, content: &str, own: bool) -> ConfigResult<()> {
        // A file a newer RustConn wrote is copied aside before this process first
        // replaces it. Under both locks, so the copy holds exactly the bytes the
        // rename below replaces; a copy that fails fails this write.
        self.back_up_newer_file(path)?;

        // Encrypted when the App Lock says so; refused when this process must not
        // replace the file.
        let content = self.protect(path, content)?;
        // Owner-only from creation, fsynced, temp removed on failure.
        super::encryption::write(path, content.as_bytes())?;
        // Lets the config watcher tell this save from another process's write.
        if own {
            super::watch::record_own_write(path, content.as_bytes());
        }
        Ok(())
    }

    // ========== Version Skew ==========

    /// Returns the marked files this process loaded that a newer `RustConn` wrote.
    ///
    /// Each entry is a file's path and the version that wrote it, in path order.
    /// A file drops out once this process has backed it up on the way to its
    /// first overwrite, or has loaded it again with a marker that is not newer.
    #[must_use]
    pub fn newer_version_files(&self) -> Vec<(PathBuf, String)> {
        self.lock_newer_files()
            .iter()
            .map(|(path, version)| (path.clone(), version.clone()))
            .collect()
    }

    /// Copies an unreadable config file aside before a fallback lets a save replace it.
    ///
    /// `file_name` names a file in the configuration directory, such as
    /// [`Self::SETTINGS_FILE_NAME`]. The copy is `<file>.unreadable-<UTC
    /// timestamp>` beside it, byte for byte and owner-only. Call this before
    /// falling back to defaults after a [`ConfigError::Deserialize`]: the next
    /// routine save writes that fallback over the file. An earlier copy holding
    /// the same bytes is returned instead of a new one.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::Validation`] if `file_name` is not a plain file
    /// name, [`ConfigError::Parse`] if the file cannot be read, and
    /// [`ConfigError::Write`] if the copy cannot be written.
    pub fn quarantine_unreadable(&self, file_name: &str) -> ConfigResult<PathBuf> {
        let mut components = Path::new(file_name).components();
        let plain = matches!(
            (components.next(), components.next()),
            (Some(std::path::Component::Normal(_)), None)
        );
        if !plain {
            return Err(ConfigError::Validation {
                field: "file_name".to_string(),
                reason: format!("{file_name:?} is not a plain file name"),
            });
        }
        version_skew::quarantine_file(&self.config_dir.join(file_name))
    }

    /// Locks the newer-version flags; see the `newer_files` field.
    ///
    /// A poisoned lock is recovered: every change to the map is one insert or
    /// one remove, so a panic elsewhere cannot leave it half-updated.
    fn lock_newer_files(&self) -> std::sync::MutexGuard<'_, NewerFiles> {
        self.newer_files
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Records whether the file at `path` was written by a newer `RustConn`.
    ///
    /// A newer marker flags the file for [`Self::back_up_newer_file`] and is
    /// logged once. Anything else — this version, an older one, no marker, or a
    /// marker that is not a plain release — clears a flag left by an earlier load
    /// of the same file: what is on disk now holds nothing newer.
    fn note_written_by(&self, path: &Path, written_by: Option<&str>) {
        self.lock_marker_seen().insert(path.to_path_buf());
        let Some(version) = written_by.filter(|v| is_newer_than_running(v)) else {
            self.lock_newer_files().remove(path);
            return;
        };
        let first_sighting = self
            .lock_newer_files()
            .insert(path.to_path_buf(), version.to_owned())
            .is_none();
        if first_sighting {
            tracing::warn!(
                file = %path.display(),
                written_by = version,
                running = RUNNING_VERSION,
                "Config file was written by a newer RustConn; backed up before the first save"
            );
        }
    }

    /// Locks the set of files whose marker was read; see the `marker_seen` field.
    ///
    /// A poisoned lock is recovered for the same reason as
    /// [`Self::lock_newer_files`]: every change is one insert.
    fn lock_marker_seen(&self) -> std::sync::MutexGuard<'_, std::collections::BTreeSet<PathBuf>> {
        self.marker_seen
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Reads the marker of a file this process is about to save without having loaded it.
    ///
    /// The backup used to depend on a load in the same process having flagged
    /// the file, so a save with no load before it — `rustconn-cli history
    /// clear` writes an empty history without reading the old one — replaced a
    /// newer `RustConn`'s file with no copy. Runs once per path per process:
    /// after it, either the marker has been noted or this process's own write
    /// has replaced it. A file that is missing, unreadable or not TOML has no
    /// marker to go by and is left unflagged, as a load would leave it.
    fn probe_unseen_marker(&self, path: &Path) {
        if !self.lock_marker_seen().insert(path.to_path_buf()) {
            return;
        }
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
            Err(e) => {
                tracing::warn!(
                    file = %path.display(),
                    error = %e,
                    "Could not read a config file's version marker before replacing it"
                );
                return;
            }
        };
        if let Ok(plain) = self.decrypt(path, bytes)
            && let Ok(written_by) = version_skew::probe_written_by(&plain)
        {
            self.note_written_by(path, written_by.as_deref());
        }
    }

    /// Copies a flagged file to `<file>.<version>.bak` before its first overwrite here.
    ///
    /// Runs inside [`Self::write_locked`] with both locks held, so the copy holds
    /// exactly the bytes about to be replaced, and only for a file flagged as
    /// written by a newer `RustConn` — by one of this process's loads or, for a
    /// file it never loaded, by [`Self::probe_unseen_marker`]. Once the copy is
    /// on disk the flag is cleared: one backup per file per process, however many
    /// saves follow. An existing backup of the same name is replaced; it holds an
    /// older state of what that same version wrote.
    ///
    /// The version is read again from the bytes on disk. Another process may have
    /// rewritten the file since it was loaded; if this or an older version did,
    /// nothing newer is left to protect, and copying it would overwrite a good
    /// backup with a worse one.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::Write`] if the file cannot be read or the copy
    /// cannot be written. The flag stays set, so the next save tries again: a
    /// newer version's file is never overwritten without its copy.
    fn back_up_newer_file(&self, path: &Path) -> ConfigResult<()> {
        self.probe_unseen_marker(path);

        // Bound on its own line so the guard is dropped before anything below
        // takes the lock again.
        let flagged = self.lock_newer_files().get(path).cloned();
        let Some(flagged) = flagged else {
            return Ok(());
        };

        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            // Gone since it was loaded: there is nothing left to copy.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                self.lock_newer_files().remove(path);
                return Ok(());
            }
            Err(e) => {
                return Err(ConfigError::Write(format!(
                    "Failed to read {} to back it up: {e}",
                    path.display()
                )));
            }
        };

        // The copy keeps the file as it is on disk, encrypted if it was.
        let on_disk = self
            .decrypt(path, bytes.clone())
            .ok()
            .and_then(|plain| version_skew::probe_written_by(&plain).ok());
        let version = match on_disk {
            Some(Some(on_disk)) if is_newer_than_running(&on_disk) => on_disk,
            // Rewritten since by this version or an older one.
            Some(_) => {
                self.lock_newer_files().remove(path);
                return Ok(());
            }
            // No longer TOML at all: keep it anyway, under the version flagged.
            None => flagged,
        };

        let mut backup_name = path.file_name().unwrap_or_default().to_os_string();
        backup_name.push(format!(".{version}.bak"));
        let backup = path.with_file_name(backup_name);

        version_skew::write_owner_only(&backup, &bytes, Existing::Replace).map_err(|e| {
            ConfigError::Write(format!(
                "Failed to back up {} to {}: {e}",
                path.display(),
                backup.display()
            ))
        })?;
        self.lock_newer_files().remove(path);

        tracing::info!(
            file = %path.display(),
            backup = %backup.display(),
            written_by = %version,
            "Backed up a config file written by a newer RustConn before changing it"
        );
        Ok(())
    }

    /// Ensures the logs directory exists
    ///
    /// # Errors
    ///
    /// Returns an error if the directory cannot be created.
    pub fn ensure_logs_dir(&self) -> ConfigResult<PathBuf> {
        let logs_dir = self.config_dir.join("logs");
        if !logs_dir.exists() {
            fs::create_dir_all(&logs_dir).map_err(|e| {
                ConfigError::Write(format!(
                    "Failed to create logs directory {}: {}",
                    logs_dir.display(),
                    e
                ))
            })?;
        }
        Ok(logs_dir)
    }

    // ========== Connections ==========

    /// Loads connections from the configuration file
    ///
    /// Returns an empty vector if the file doesn't exist.
    ///
    /// # Errors
    ///
    /// Returns an error if the file exists but cannot be parsed.
    pub fn load_connections(&self) -> ConfigResult<Vec<Connection>> {
        let connections = self.read_connections()?;
        warn_invalid("connection", &Self::validate_connections(&connections));
        Ok(connections)
    }

    /// Reads the connections file without the validation warnings
    /// [`Self::load_connections`] logs.
    ///
    /// For the read inside [`Self::save_connections_merged`], which only looks
    /// for what another process wrote. The load before it has warned about
    /// the file already, and a `rustconn-cli` command, which loads and then
    /// saves, would otherwise print each warning twice.
    fn read_connections(&self) -> ConfigResult<Vec<Connection>> {
        let path = self.config_dir.join(CONNECTIONS_FILE);
        let file: ConnectionsFile = self.load_marked_toml_file(&path)?;
        Ok(file.connections.into_owned())
    }

    /// Copies `connections.toml` to `connections.toml.<tag>.bak` (owner-only)
    /// before the SPA key move rewrites it (F-08).
    ///
    /// See [`Self::backup_connections_file_status`], which also says whether a
    /// copy was made.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::Write`] if the file cannot be read or the copy
    /// cannot be written; the caller must then leave the file alone.
    pub fn backup_connections_file(&self, tag: &str) -> ConfigResult<PathBuf> {
        self.backup_connections_file_status(tag)
            .map(|(backup, _)| backup)
    }

    /// Copies `connections.toml` to `connections.toml.<tag>.bak` (owner-only) and
    /// says what happened to it.
    ///
    /// The copy is written to a temporary file, synced, and linked into place, so
    /// an interrupted write never leaves a truncated `.bak`. An existing copy is
    /// kept, not replaced: it is the oldest state, and a later run must not
    /// overwrite it with a half-migrated file. A missing `connections.toml` needs
    /// no copy.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::Write`] if the file cannot be read or the copy
    /// cannot be written; the caller must then leave the file alone.
    pub fn backup_connections_file_status(
        &self,
        tag: &str,
    ) -> ConfigResult<(PathBuf, BackupStatus)> {
        let path = self.config_dir.join(CONNECTIONS_FILE);
        let backup = self
            .config_dir
            .join(format!("{CONNECTIONS_FILE}.{tag}.bak"));
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok((backup, BackupStatus::NothingToBackUp));
            }
            Err(e) => {
                return Err(ConfigError::Write(format!(
                    "Failed to read {} to back it up: {e}",
                    path.display()
                )));
            }
        };
        let fail = |e: std::io::Error| {
            ConfigError::Write(format!(
                "Failed to back up {} to {}: {e}",
                path.display(),
                backup.display()
            ))
        };
        let tmp = self.config_dir.join(format!(
            "{CONNECTIONS_FILE}.{tag}.bak.{}.tmp",
            std::process::id()
        ));
        // A leftover of an earlier run with this process id; it is never a backup.
        let _ = fs::remove_file(&tmp);
        version_skew::write_owner_only(&tmp, &bytes, Existing::Refuse).map_err(|e| {
            let _ = fs::remove_file(&tmp);
            fail(e)
        })?;
        // `hard_link` fails if the target exists, so a copy is never replaced.
        let linked = fs::hard_link(&tmp, &backup);
        let _ = fs::remove_file(&tmp);
        match linked {
            Ok(()) => Ok((backup, BackupStatus::Created)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                Ok((backup, BackupStatus::KeptOlder))
            }
            Err(e) => Err(fail(e)),
        }
    }

    /// Saves connections to the configuration file
    ///
    /// Creates the configuration directory if it doesn't exist.
    ///
    /// # Errors
    ///
    /// Returns an error if the file cannot be written.
    pub fn save_connections(&self, connections: &[Connection]) -> ConfigResult<()> {
        self.ensure_config_dir()?;
        let path = self.config_dir.join(CONNECTIONS_FILE);
        let content = Self::render_connections(connections)?;
        self.write_locked(&path, &content)
    }

    /// Saves connections to the configuration file asynchronously
    ///
    /// Creates the configuration directory if it doesn't exist.
    ///
    /// # Errors
    ///
    /// Returns an error if the file cannot be written.
    pub async fn save_connections_async(&self, connections: &[Connection]) -> ConfigResult<()> {
        self.ensure_config_dir()?;
        let path = self.config_dir.join(CONNECTIONS_FILE);
        let content = Self::render_connections(connections)?;
        let manager = self.clone();
        tokio::task::spawn_blocking(move || manager.write_locked(&path, &content))
            .await
            .map_err(|e| ConfigError::Write(format!("Config write task failed: {e}")))?
    }

    // ========== Groups ==========

    /// Loads connection groups from the configuration file
    ///
    /// Returns an empty vector if the file doesn't exist.
    ///
    /// # Errors
    ///
    /// Returns an error if the file exists but cannot be parsed.
    pub fn load_groups(&self) -> ConfigResult<Vec<ConnectionGroup>> {
        let groups = self.read_groups()?;
        warn_invalid("group", &Self::validate_groups(&groups));
        Ok(groups)
    }

    /// Reads the groups file without the validation warnings
    /// [`Self::load_groups`] logs; see [`Self::read_connections`].
    fn read_groups(&self) -> ConfigResult<Vec<ConnectionGroup>> {
        let path = self.config_dir.join(GROUPS_FILE);
        let file: GroupsFile = self.load_marked_toml_file(&path)?;
        Ok(file.groups.into_owned())
    }

    /// Saves connection groups to the configuration file
    ///
    /// Creates the configuration directory if it doesn't exist.
    ///
    /// # Errors
    ///
    /// Returns an error if the file cannot be written.
    pub fn save_groups(&self, groups: &[ConnectionGroup]) -> ConfigResult<()> {
        self.ensure_config_dir()?;
        let path = self.config_dir.join(GROUPS_FILE);
        let file = GroupsFile {
            written_by: Some(RUNNING_VERSION.to_owned()),
            groups: std::borrow::Cow::Borrowed(groups),
        };
        self.save_toml_file(&path, &file)
    }

    /// Saves connection groups to the configuration file asynchronously
    ///
    /// Creates the configuration directory if it doesn't exist.
    ///
    /// # Errors
    ///
    /// Returns an error if the file cannot be written.
    pub async fn save_groups_async(&self, groups: &[ConnectionGroup]) -> ConfigResult<()> {
        self.ensure_config_dir()?;
        let path = self.config_dir.join(GROUPS_FILE);
        let file = GroupsFile {
            written_by: Some(RUNNING_VERSION.to_owned()),
            groups: std::borrow::Cow::Borrowed(groups),
        };
        self.save_toml_file_async(&path, &file).await
    }

    // ========== Merged saves ==========

    /// Saves the connections after merging them with what is on disk now.
    ///
    /// [`Self::save_connections`] replaces the file with the caller's list, which
    /// drops anything another process (a `rustconn-cli add`) wrote since this one
    /// loaded. This takes the write locks and `base`, asks `mine` for the list to
    /// save, reads the file, merges the two against `base` (see
    /// [`super::merge::merge_three_way`]) and writes the result unless it equals
    /// the file. On success `base` becomes the list that was saved: the state this
    /// process has acted on.
    ///
    /// `mine` runs once `base` is held, so the list it returns and `base` agree
    /// even when a reload ran just before. It may return `None` when there is
    /// nothing to save, and then nothing is written.
    ///
    /// A file that cannot be read is replaced by the list, as a plain save does.
    ///
    /// # Errors
    ///
    /// Returns an error if the file cannot be serialized, locked or written.
    pub fn save_connections_merged(
        &self,
        base: &SharedBase<Connection>,
        mine: impl FnOnce() -> Option<Vec<Connection>>,
    ) -> ConfigResult<()> {
        self.ensure_config_dir()?;
        let path = self.config_dir.join(CONNECTIONS_FILE);
        self.merge_save_list(
            &path,
            base,
            mine,
            Self::read_connections,
            Self::render_connections,
            false,
        )
        .map(|_| ())
    }

    /// Like [`Self::save_connections_merged`], off the async runtime's threads.
    ///
    /// # Errors
    ///
    /// Returns an error as [`Self::save_connections_merged`] does, or
    /// [`ConfigError::Write`] if the blocking task could not be joined.
    pub async fn save_connections_merged_async(
        &self,
        base: SharedBase<Connection>,
        mine: impl FnOnce() -> Option<Vec<Connection>> + Send + 'static,
    ) -> ConfigResult<()> {
        let manager = self.clone();
        tokio::task::spawn_blocking(move || manager.save_connections_merged(&base, mine))
            .await
            .map_err(|e| ConfigError::Write(format!("Config write task failed: {e}")))?
    }

    /// Saves the groups after merging them with the file; see
    /// [`Self::save_connections_merged`].
    ///
    /// # Errors
    ///
    /// Returns an error if the file cannot be serialized, locked or written.
    pub fn save_groups_merged(
        &self,
        base: &SharedBase<ConnectionGroup>,
        mine: impl FnOnce() -> Option<Vec<ConnectionGroup>>,
    ) -> ConfigResult<()> {
        self.ensure_config_dir()?;
        let path = self.config_dir.join(GROUPS_FILE);
        self.merge_save_list(
            &path,
            base,
            mine,
            Self::read_groups,
            |merged| {
                Self::render_toml(&GroupsFile {
                    written_by: Some(RUNNING_VERSION.to_owned()),
                    groups: std::borrow::Cow::Borrowed(merged),
                })
            },
            false,
        )
        .map(|_| ())
    }

    /// Like [`Self::save_groups_merged`], off the async runtime's threads.
    ///
    /// # Errors
    ///
    /// Returns an error as [`Self::save_groups_merged`] does, or
    /// [`ConfigError::Write`] if the blocking task could not be joined.
    pub async fn save_groups_merged_async(
        &self,
        base: SharedBase<ConnectionGroup>,
        mine: impl FnOnce() -> Option<Vec<ConnectionGroup>> + Send + 'static,
    ) -> ConfigResult<()> {
        let manager = self.clone();
        tokio::task::spawn_blocking(move || manager.save_groups_merged(&base, mine))
            .await
            .map_err(|e| ConfigError::Write(format!("Config write task failed: {e}")))?
    }

    /// Serializes `file` as the pretty TOML every config file uses.
    pub(super) fn render_toml<T: serde::Serialize>(file: &T) -> ConfigResult<String> {
        toml::to_string_pretty(file)
            .map_err(|e| ConfigError::Serialize(format!("Failed to serialize: {e}")))
    }

    /// Renders the connections file: the version marker, then one
    /// `[[connections]]` table per connection.
    ///
    /// `toml::to_string_pretty` takes time quadratic in the number of array
    /// entries (about 300 ms at 5 000 connections, 1.4 s at 10 000), so each
    /// connection is rendered on its own and the pieces are joined. The result
    /// parses to the same value as rendering the whole file at once.
    fn render_connections(connections: &[Connection]) -> ConfigResult<String> {
        let file = |written_by: Option<&str>, connections: &[Connection]| {
            Self::render_toml(&ConnectionsFile {
                written_by: written_by.map(str::to_owned),
                connections: std::borrow::Cow::Borrowed(connections),
            })
        };
        if connections.is_empty() {
            return file(Some(RUNNING_VERSION), connections);
        }
        // `written_by` alone, without the empty `connections = []` the wrapper adds.
        let mut out = Self::render_toml(&ConnectionsHeader {
            written_by: RUNNING_VERSION,
        })?;
        for connection in connections {
            out.push('\n');
            out.push_str(&file(None, std::slice::from_ref(connection))?);
        }
        Ok(out)
    }

    /// The read-merge-write behind the `save_*_merged` methods.
    ///
    /// `base` stays locked from before `mine` runs to after the write, so a reload
    /// that looks at it (see `ConnectionManager::reload_from_disk`) either sees
    /// the state before this save or the one after, never between.
    fn merge_save_list<T: Mergeable>(
        &self,
        path: &Path,
        base: &SharedBase<T>,
        mine: impl FnOnce() -> Option<Vec<T>>,
        read: impl FnOnce(&Self) -> ConfigResult<Vec<T>>,
        render: impl FnOnce(&[T]) -> ConfigResult<String>,
        adopt: bool,
    ) -> ConfigResult<Option<Vec<T>>> {
        let mut base_guard = base
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(mine) = mine() else {
            return Ok(None);
        };

        let merged = self.with_write_lock(|manager| {
            let theirs = match read(manager) {
                Ok(theirs) => Some(theirs),
                Err(e) => {
                    tracing::warn!(
                        file = %path.display(),
                        error = %e,
                        "Could not read the file to merge with; replacing it with this process's copy"
                    );
                    None
                }
            };
            let merged = match &theirs {
                Some(theirs) => merge_three_way(&base_guard, &mine, theirs),
                None => mine.clone(),
            };
            // An unchanged file is left alone: a rewrite would wake every
            // watcher for nothing.
            if theirs.as_deref() == Some(merged.as_slice()) && path.exists() {
                return Ok(merged);
            }
            let content = render(&merged)?;
            manager.write_unlocked_as(path, &content, merged == mine)?;
            Ok(merged)
        })?;

        // A caller that takes the merged list into memory has now seen all of
        // it, so that is its base; one that does not has only acted on `mine`.
        *base_guard = if adopt { merged.clone() } else { mine };
        drop(base_guard);
        Ok(Some(merged))
    }

    /// Saves the trash after merging it with the file; see
    /// [`Self::save_connections_merged`]. `mine` returns the trashed connections
    /// and the trashed groups.
    ///
    /// # Errors
    ///
    /// Returns an error if the file cannot be serialized, locked or written.
    pub fn save_trash_merged(
        &self,
        base_connections: &SharedBase<(Connection, chrono::DateTime<chrono::Utc>)>,
        base_groups: &SharedBase<(ConnectionGroup, chrono::DateTime<chrono::Utc>)>,
        mine: impl FnOnce() -> Option<TrashLists>,
    ) -> ConfigResult<()> {
        self.ensure_config_dir()?;
        let path = self.config_dir.join(TRASH_FILE);
        let mut base_conn_guard = base_connections
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut base_group_guard = base_groups
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some((connections, groups)) = mine() else {
            return Ok(());
        };

        self.with_write_lock(|manager| {
            let theirs = manager.load_trash().ok();
            let (merged_connections, merged_groups) = match &theirs {
                Some((their_conns, their_groups)) => (
                    merge_three_way(&base_conn_guard, &connections, their_conns),
                    merge_three_way(&base_group_guard, &groups, their_groups),
                ),
                None => (connections.clone(), groups.clone()),
            };
            if let Some((their_conns, their_groups)) = &theirs
                && *their_conns == merged_connections
                && *their_groups == merged_groups
                && path.exists()
            {
                return Ok(());
            }
            let content = Self::render_toml(&TrashFile {
                written_by: Some(RUNNING_VERSION.to_owned()),
                connections: std::borrow::Cow::Borrowed(merged_connections.as_slice()),
                groups: std::borrow::Cow::Borrowed(merged_groups.as_slice()),
            })?;
            let own = merged_connections == connections && merged_groups == groups;
            manager.write_unlocked_as(&path, &content, own)
        })?;

        *base_conn_guard = connections;
        *base_group_guard = groups;
        drop(base_conn_guard);
        drop(base_group_guard);
        Ok(())
    }

    /// Like [`Self::save_trash_merged`], off the async runtime's threads.
    ///
    /// # Errors
    ///
    /// Returns an error as [`Self::save_trash_merged`] does, or
    /// [`ConfigError::Write`] if the blocking task could not be joined.
    pub async fn save_trash_merged_async(
        &self,
        base_connections: SharedBase<(Connection, chrono::DateTime<chrono::Utc>)>,
        base_groups: SharedBase<(ConnectionGroup, chrono::DateTime<chrono::Utc>)>,
        mine: impl FnOnce() -> Option<TrashLists> + Send + 'static,
    ) -> ConfigResult<()> {
        let manager = self.clone();
        tokio::task::spawn_blocking(move || {
            manager.save_trash_merged(&base_connections, &base_groups, mine)
        })
        .await
        .map_err(|e| ConfigError::Write(format!("Config write task failed: {e}")))?
    }

    // ========== Snippets ==========

    /// Loads snippets from the configuration file
    ///
    /// Returns an empty vector if the file doesn't exist.
    ///
    /// # Errors
    ///
    /// Returns an error if the file exists but cannot be parsed.
    pub fn load_snippets(&self) -> ConfigResult<Vec<Snippet>> {
        let path = self.config_dir.join(SNIPPETS_FILE);
        let snippets = self
            .load_marked_toml_file::<SnippetsFile>(&path)?
            .snippets
            .into_owned();
        warn_invalid("snippet", &Self::validate_snippets(&snippets));
        Ok(snippets)
    }

    /// Saves the snippets after merging them with the file; see
    /// [`Self::save_connections_merged`].
    ///
    /// Unlike the connection saves it returns the merged list, so the caller can
    /// take in what another process added, and `base` becomes that list.
    /// `None` is returned when `mine` had nothing to save.
    ///
    /// # Errors
    ///
    /// Returns an error if the file cannot be serialized, locked or written.
    pub fn save_snippets_merged(
        &self,
        base: &SharedBase<Snippet>,
        mine: impl FnOnce() -> Option<Vec<Snippet>>,
    ) -> ConfigResult<Option<Vec<Snippet>>> {
        self.ensure_config_dir()?;
        let path = self.config_dir.join(SNIPPETS_FILE);
        self.merge_save_list(
            &path,
            base,
            mine,
            |manager| {
                Ok(manager
                    .load_marked_toml_file::<SnippetsFile>(&path)?
                    .snippets
                    .into_owned())
            },
            |merged| {
                Self::render_toml(&SnippetsFile {
                    written_by: Some(RUNNING_VERSION.to_owned()),
                    snippets: std::borrow::Cow::Borrowed(merged),
                })
            },
            true,
        )
    }

    /// Saves snippets to the configuration file
    ///
    /// Creates the configuration directory if it doesn't exist.
    ///
    /// # Errors
    ///
    /// Returns an error if the file cannot be written.
    pub fn save_snippets(&self, snippets: &[Snippet]) -> ConfigResult<()> {
        self.ensure_config_dir()?;
        let path = self.config_dir.join(SNIPPETS_FILE);
        let file = SnippetsFile {
            written_by: Some(RUNNING_VERSION.to_owned()),
            snippets: std::borrow::Cow::Borrowed(snippets),
        };
        self.save_toml_file(&path, &file)
    }

    // ========== Clusters ==========

    /// Loads clusters from the configuration file
    ///
    /// Returns an empty vector if the file doesn't exist.
    ///
    /// # Errors
    ///
    /// Returns an error if the file exists but cannot be parsed.
    pub fn load_clusters(&self) -> ConfigResult<Vec<Cluster>> {
        let path = self.config_dir.join(CLUSTERS_FILE);
        let clusters = self
            .load_marked_toml_file::<ClustersFile>(&path)?
            .clusters
            .into_owned();
        warn_invalid("cluster", &Self::validate_clusters(&clusters));
        Ok(clusters)
    }

    /// Saves the clusters after merging them with the file; see
    /// [`Self::save_snippets_merged`].
    ///
    /// # Errors
    ///
    /// Returns an error if the file cannot be serialized, locked or written.
    pub fn save_clusters_merged(
        &self,
        base: &SharedBase<Cluster>,
        mine: impl FnOnce() -> Option<Vec<Cluster>>,
    ) -> ConfigResult<Option<Vec<Cluster>>> {
        self.ensure_config_dir()?;
        let path = self.config_dir.join(CLUSTERS_FILE);
        self.merge_save_list(
            &path,
            base,
            mine,
            |manager| {
                Ok(manager
                    .load_marked_toml_file::<ClustersFile>(&path)?
                    .clusters
                    .into_owned())
            },
            |merged| {
                Self::render_toml(&ClustersFile {
                    written_by: Some(RUNNING_VERSION.to_owned()),
                    clusters: std::borrow::Cow::Borrowed(merged),
                })
            },
            true,
        )
    }

    /// Saves clusters to the configuration file
    ///
    /// Creates the configuration directory if it doesn't exist.
    ///
    /// # Errors
    ///
    /// Returns an error if the file cannot be written.
    pub fn save_clusters(&self, clusters: &[Cluster]) -> ConfigResult<()> {
        self.ensure_config_dir()?;
        let path = self.config_dir.join(CLUSTERS_FILE);
        let file = ClustersFile {
            written_by: Some(RUNNING_VERSION.to_owned()),
            clusters: std::borrow::Cow::Borrowed(clusters),
        };
        self.save_toml_file(&path, &file)
    }

    // ========== Templates ==========

    /// Loads templates from the configuration file
    ///
    /// Returns an empty vector if the file doesn't exist.
    ///
    /// # Errors
    ///
    /// Returns an error if the file exists but cannot be parsed.
    pub fn load_templates(&self) -> ConfigResult<Vec<ConnectionTemplate>> {
        let path = self.config_dir.join(TEMPLATES_FILE);
        let templates = self
            .load_marked_toml_file::<TemplatesFile>(&path)?
            .templates
            .into_owned();
        warn_invalid("template", &Self::validate_templates(&templates));
        Ok(templates)
    }

    /// Saves the templates after merging them with the file; see
    /// [`Self::save_snippets_merged`].
    ///
    /// # Errors
    ///
    /// Returns an error if the file cannot be serialized, locked or written.
    pub fn save_templates_merged(
        &self,
        base: &SharedBase<ConnectionTemplate>,
        mine: impl FnOnce() -> Option<Vec<ConnectionTemplate>>,
    ) -> ConfigResult<Option<Vec<ConnectionTemplate>>> {
        self.ensure_config_dir()?;
        let path = self.config_dir.join(TEMPLATES_FILE);
        self.merge_save_list(
            &path,
            base,
            mine,
            |manager| {
                Ok(manager
                    .load_marked_toml_file::<TemplatesFile>(&path)?
                    .templates
                    .into_owned())
            },
            |merged| {
                Self::render_toml(&TemplatesFile {
                    written_by: Some(RUNNING_VERSION.to_owned()),
                    templates: std::borrow::Cow::Borrowed(merged),
                })
            },
            true,
        )
    }

    /// Saves templates to the configuration file
    ///
    /// Creates the configuration directory if it doesn't exist.
    ///
    /// # Errors
    ///
    /// Returns an error if the file cannot be written.
    pub fn save_templates(&self, templates: &[ConnectionTemplate]) -> ConfigResult<()> {
        self.ensure_config_dir()?;
        let path = self.config_dir.join(TEMPLATES_FILE);
        let file = TemplatesFile {
            written_by: Some(RUNNING_VERSION.to_owned()),
            templates: std::borrow::Cow::Borrowed(templates),
        };
        self.save_toml_file(&path, &file)
    }

    // ========== Workspace Profiles ==========

    /// Loads workspace profiles from the configuration file
    ///
    /// Returns an empty vector if the file doesn't exist.
    ///
    /// # Errors
    ///
    /// Returns an error if the file exists but cannot be parsed.
    pub fn load_workspace_profiles(&self) -> ConfigResult<Vec<WorkspaceProfile>> {
        let path = self.config_dir.join(WORKSPACE_PROFILES_FILE);
        self.load_marked_toml_file::<WorkspaceProfilesFile>(&path)
            .map(|f| f.profiles.into_owned())
    }

    /// Saves workspace profiles to the configuration file
    ///
    /// Creates the configuration directory if it doesn't exist.
    ///
    /// # Errors
    ///
    /// Returns an error if the file cannot be written.
    pub fn save_workspace_profiles(&self, profiles: &[WorkspaceProfile]) -> ConfigResult<()> {
        self.ensure_config_dir()?;
        let path = self.config_dir.join(WORKSPACE_PROFILES_FILE);
        let file = WorkspaceProfilesFile {
            written_by: Some(RUNNING_VERSION.to_owned()),
            profiles: std::borrow::Cow::Borrowed(profiles),
        };
        self.save_toml_file(&path, &file)
    }

    // ========== Connection History ==========

    /// Loads connection history from the configuration file
    ///
    /// Returns an empty list if the file doesn't exist.
    ///
    /// # Errors
    ///
    /// Returns an error if the file exists but cannot be parsed.
    pub fn load_history(&self) -> ConfigResult<Vec<ConnectionHistoryEntry>> {
        let path = self.config_dir.join(HISTORY_FILE);
        self.load_marked_toml_file::<HistoryFile>(&path)
            .map(|f| f.entries.into_owned())
    }

    /// Saves connection history to the configuration file
    ///
    /// Creates the configuration directory if it doesn't exist.
    ///
    /// # Errors
    ///
    /// Returns an error if the file cannot be written.
    pub fn save_history(&self, entries: &[ConnectionHistoryEntry]) -> ConfigResult<()> {
        self.ensure_config_dir()?;
        let path = self.config_dir.join(HISTORY_FILE);
        let file = HistoryFile {
            written_by: Some(RUNNING_VERSION.to_owned()),
            entries: std::borrow::Cow::Borrowed(entries),
        };
        self.save_toml_file(&path, &file)
    }

    // ========== Simple Sync Tombstones ==========

    /// Loads Simple Sync tombstones from the configuration file.
    ///
    /// Returns an empty list if the file doesn't exist.
    ///
    /// # Errors
    ///
    /// Returns an error if the file exists but cannot be parsed.
    pub fn load_tombstones(&self) -> ConfigResult<Vec<Tombstone>> {
        let path = self.config_dir.join(TOMBSTONES_FILE);
        self.load_marked_toml_file::<TombstonesFile>(&path)
            .map(|f| f.tombstones.into_owned())
    }

    /// Saves Simple Sync tombstones to the configuration file.
    ///
    /// Creates the configuration directory if it doesn't exist.
    ///
    /// # Errors
    ///
    /// Returns an error if the file cannot be written.
    pub fn save_tombstones(&self, tombstones: &[Tombstone]) -> ConfigResult<()> {
        self.ensure_config_dir()?;
        let path = self.config_dir.join(TOMBSTONES_FILE);
        let file = TombstonesFile {
            written_by: Some(RUNNING_VERSION.to_owned()),
            tombstones: std::borrow::Cow::Borrowed(tombstones),
        };
        self.save_toml_file(&path, &file)
    }

    /// Unites `mine` with the tombstones on disk and writes the result, all under
    /// the write locks, and returns it.
    ///
    /// The read and the write are one step, so a tombstone another process (the
    /// GUI or the CLI) wrote in between is not lost to a stale read. The union and
    /// the retention are those of [`crate::sync::adopt_remote_tombstones`].
    /// [`Self::save_tombstones`] stays the plain overwrite.
    ///
    /// # Errors
    ///
    /// Returns an error if the lock cannot be taken, the file cannot be parsed or
    /// the result cannot be written.
    pub fn merge_tombstones(
        &self,
        mine: &[Tombstone],
        retention_days: u32,
    ) -> ConfigResult<Vec<Tombstone>> {
        self.ensure_config_dir()?;
        let path = self.config_dir.join(TOMBSTONES_FILE);
        self.with_write_lock(|manager| {
            let mut merged = mine.to_vec();
            let disk = manager.load_tombstones()?;
            crate::sync::adopt_remote_tombstones(&mut merged, &disk, retention_days);
            let file = TombstonesFile {
                written_by: Some(RUNNING_VERSION.to_owned()),
                tombstones: std::borrow::Cow::Borrowed(&merged),
            };
            manager.write_unlocked(&path, &Self::render_toml(&file)?)?;
            Ok(merged)
        })
    }

    // ========== Trash ==========

    /// Loads trash (deleted items) from the configuration file
    ///
    /// # Errors
    ///
    /// Returns an error if the file exists but cannot be parsed.
    #[expect(
        clippy::type_complexity,
        reason = "internal helper signature documents the exact tuple layout used by the caller; aliasing would obscure the data flow"
    )]
    pub fn load_trash(
        &self,
    ) -> ConfigResult<(
        Vec<(Connection, chrono::DateTime<chrono::Utc>)>,
        Vec<(ConnectionGroup, chrono::DateTime<chrono::Utc>)>,
    )> {
        let path = self.config_dir.join(TRASH_FILE);
        let file = self.load_marked_toml_file::<TrashFile>(&path)?;
        Ok((file.connections.into_owned(), file.groups.into_owned()))
    }

    /// Saves trash items to the configuration file asynchronously
    ///
    /// # Errors
    ///
    /// Returns an error if the file cannot be written.
    pub async fn save_trash_async(
        &self,
        connections: &[(Connection, chrono::DateTime<chrono::Utc>)],
        groups: &[(ConnectionGroup, chrono::DateTime<chrono::Utc>)],
    ) -> ConfigResult<()> {
        self.ensure_config_dir()?;
        let path = self.config_dir.join(TRASH_FILE);
        let file = TrashFile {
            written_by: Some(RUNNING_VERSION.to_owned()),
            connections: std::borrow::Cow::Borrowed(connections),
            groups: std::borrow::Cow::Borrowed(groups),
        };
        self.save_toml_file_async(&path, &file).await
    }

    // ========== Application Settings ==========

    /// Loads application settings from the configuration file
    ///
    /// Returns default settings if the file doesn't exist. A file a newer
    /// `RustConn` wrote is flagged, so the first save backs it up before
    /// replacing it.
    ///
    /// # Errors
    ///
    /// Returns an error if the file exists but cannot be parsed.
    pub fn load_settings(&self) -> ConfigResult<AppSettings> {
        let mut settings = self.load_main_settings()?;
        self.load_profiles_into(&mut settings.secrets)?;
        settings.secrets.normalize_profiles(&self.config_dir);
        Ok(settings)
    }

    pub(super) fn load_main_settings(&self) -> ConfigResult<AppSettings> {
        let settings = self.read_main_settings()?;
        *self.lock_variables_base() = Some(settings.global_variables.clone());
        Ok(settings)
    }

    /// [`Self::load_main_settings`] without taking the variables as the base of
    /// the next merged save.
    fn read_main_settings(&self) -> ConfigResult<AppSettings> {
        let path = self.config_dir.join(CONFIG_FILE);
        let mut settings: AppSettings = self.load_toml_file(&path)?;
        self.note_written_by(&path, settings.written_by.as_deref());
        // `[terminal] log_timestamps` moved to `[logging]`: carry a value an older
        // file still has over. The legacy field is never written, so the next
        // save drops it and `[logging]` is then the only source.
        settings.logging.log_timestamps |= std::mem::take(&mut settings.terminal.log_timestamps);
        Ok(settings)
    }

    fn lock_variables_base(
        &self,
    ) -> std::sync::MutexGuard<'_, Option<Vec<crate::variables::Variable>>> {
        self.variables_base
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Loads both settings files independently, preserving unreadable files before falling back.
    ///
    /// The returned paths identify the exact copies startup can show the user.
    #[must_use]
    pub fn load_startup_settings(&self) -> (AppSettings, Vec<PathBuf>) {
        let mut kept = Vec::new();
        let mut recover = |name| match self.quarantine_unreadable(name) {
            Ok(copy) => {
                tracing::warn!(file = name, kept_as = %copy.display(), "Preserved unreadable settings file");
                kept.push(copy);
            }
            Err(error) => {
                self.settings_write_blocked.store(true, Ordering::Release);
                tracing::warn!(file = name, %error, "Cannot preserve settings; refusing subsequent saves");
            }
        };
        // Encrypted under another password is not unreadable: nothing to put aside,
        // and every save is refused anyway.
        let mut recover = |name, error: &ConfigError| {
            if matches!(error, ConfigError::Locked(_)) {
                tracing::error!(file = name, %error, "Settings are locked; using defaults without saving them");
            } else {
                recover(name);
            }
        };
        let mut settings = self.load_main_settings().unwrap_or_else(|e| {
            recover(CONFIG_FILE, &e);
            AppSettings::default()
        });
        if let Err(e) = self.load_profiles_into(&mut settings.secrets) {
            recover(PROFILES_FILE, &e);
        }
        settings.secrets.normalize_profiles(&self.config_dir);
        (settings, kept)
    }

    /// Reads the backend profiles from [`PROFILES_FILE`] into `secrets`.
    ///
    /// Without that file the profiles stay as `config.toml` had them: the
    /// next save moves them into the file (a configuration written before
    /// profiles had a file of their own). With it, the file wins.
    fn load_profiles_into(
        &self,
        secrets: &mut super::settings::SecretSettings,
    ) -> ConfigResult<()> {
        let path = self.config_dir.join(PROFILES_FILE);
        if !path
            .try_exists()
            .map_err(|e| ConfigError::Parse(format!("Failed to inspect {}: {e}", path.display())))?
        {
            return Ok(());
        }
        let file: super::settings::BackendProfilesFile = self.load_toml_file(&path)?;
        if !secrets.backend_profiles.is_empty() {
            tracing::warn!(
                "config.toml also lists secret backend profiles; the ones in {PROFILES_FILE} are used"
            );
        }
        secrets.default_profile_name = file.default_profile_name;
        secrets.backend_profiles = file.backend_profiles;
        Ok(())
    }

    /// Saves application settings to the configuration file
    ///
    /// Creates the configuration directory if it doesn't exist. The file records
    /// this version in [`AppSettings::written_by`]; `settings` itself is left
    /// untouched.
    ///
    /// # Errors
    ///
    /// Returns an error if the file cannot be written, or
    /// [`ConfigError::RestoredPendingRestart`] (nothing is written) when a backup
    /// was restored in this process and the application has not restarted.
    pub fn save_settings(&self, settings: &AppSettings) -> ConfigResult<()> {
        if self.settings_write_blocked.load(Ordering::Acquire) {
            return Err(ConfigError::Write(
                "An unreadable settings file could not be backed up".into(),
            ));
        }
        if self.settings_frozen_by_restore() {
            tracing::warn!(
                dir = %self.config_dir.display(),
                "Settings not saved: a backup was restored in this run, restart to apply it"
            );
            return Err(ConfigError::RestoredPendingRestart);
        }
        self.ensure_config_dir()?;
        let path = self.config_dir.join(CONFIG_FILE);
        // Stamped on a copy, never on `settings`: the caller's value keeps the
        // marker it was loaded with, so a save cannot make two in-memory settings
        // compare unequal and send a "settings changed" check round again.
        let mut stamped = AppSettings {
            written_by: Some(RUNNING_VERSION.to_owned()),
            ..settings.clone()
        };
        // The profiles go to their own file, written first: if writing
        // `config.toml` then fails, the profiles it no longer lists are kept.
        let profiles = stamped.secrets.take_profiles();
        let profiles_path = self.config_dir.join(PROFILES_FILE);
        // Under one lock, so the variables merged in are the ones the file holds
        // when it is replaced.
        self.with_write_lock(|manager| {
            manager.merge_variables_from_disk(&mut stamped.global_variables);
            if !profiles.is_empty() || profiles_path.exists() {
                manager.write_unlocked(&profiles_path, &Self::render_toml(&profiles)?)?;
            }
            manager.write_unlocked(&path, &Self::render_toml(&stamped)?)
        })?;
        // What this process has now acted on; see `merge_variables_from_disk`.
        *self.lock_variables_base() = Some(settings.global_variables.clone());
        self.sync_early_ui(&stamped)
    }

    /// Merges `variables` with the ones `config.toml` holds now, by name, against
    /// what this handle last read or wrote (see [`super::merge::merge_three_way`]).
    ///
    /// A variable another process added or edited since then is kept, a delete
    /// made here is honoured, and a delete made there applies when the variable
    /// is unchanged here. There are no tombstones: the last-seen list is enough
    /// within one process pair (Simple Sync has its own). A handle that never read
    /// the settings has no base, and `variables` is saved as it is; so is a file
    /// that cannot be read.
    ///
    /// Called with the write locks held.
    fn merge_variables_from_disk(&self, variables: &mut Vec<crate::variables::Variable>) {
        let Some(base) = self.lock_variables_base().clone() else {
            return;
        };
        let path = self.config_dir.join(CONFIG_FILE);
        match self.load_toml_file::<AppSettings>(&path) {
            Ok(theirs) => {
                *variables = merge_three_way(&base, variables, &theirs.global_variables);
            }
            Err(e) => tracing::warn!(
                file = %path.display(),
                error = %e,
                "Could not read the settings to merge variables with; saving this process's copy"
            ),
        }
    }

    /// True when [`Self::restore_from_archive`] wrote files into this directory
    /// during this process. The running application still holds the settings it
    /// loaded before the restore, so saving them would overwrite the restored
    /// `[secrets]` and `[[global_variables]]` (issue #470).
    fn settings_frozen_by_restore(&self) -> bool {
        RESTORED_DIRS
            .lock()
            .is_ok_and(|dirs| dirs.contains(&self.config_dir))
    }

    // ========== Global Variables ==========

    /// Loads global variables from the settings file
    ///
    /// Returns an empty vector if no variables are configured.
    ///
    /// # Errors
    ///
    /// Returns an error if the settings file cannot be read.
    pub fn load_variables(&self) -> ConfigResult<Vec<crate::variables::Variable>> {
        let settings = self.load_settings()?;
        Ok(settings.global_variables)
    }

    /// Saves global variables to the settings file
    ///
    /// # Errors
    ///
    /// Returns an error if the settings file cannot be written.
    pub fn save_variables(&self, variables: &[crate::variables::Variable]) -> ConfigResult<()> {
        // Not `load_settings`: that would make what is on disk now the base of the
        // merge, hiding whatever another process wrote since this handle loaded.
        let mut settings = self.read_main_settings()?;
        self.load_profiles_into(&mut settings.secrets)?;
        settings.secrets.normalize_profiles(&self.config_dir);
        settings.global_variables = variables.to_vec();
        self.save_settings(&settings)
    }

    // ========== App Lock ==========

    /// Loads the App Lock, or `None` when none is set.
    ///
    /// Looks at every data file, so it is for startup and unlock, not for each save.
    ///
    /// # Errors
    ///
    /// Returns an error if the lock exists but cannot be read or parsed, or
    /// [`ConfigError::Locked`] if files are encrypted and `app_lock.toml` has no key
    /// for them. The caller must then stay locked: a missing or damaged file is not
    /// an open one.
    pub fn load_app_lock(&self) -> ConfigResult<Option<AppLock>> {
        let stored = self.read_app_lock();
        if !matches!(&stored, Ok(Some(lock)) if lock.encrypts()) {
            self.check_no_lock_is_missing()?;
        }
        stored
    }

    /// Reads `app_lock.toml` alone.
    pub(super) fn read_app_lock(&self) -> ConfigResult<Option<AppLock>> {
        let path = self.config_dir.join(APP_LOCK_FILE);
        match fs::read_to_string(&path) {
            Ok(content) => Self::parse_toml(&content, &path).map(Some),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(ConfigError::Parse(format!(
                "Failed to read {}: {e}",
                path.display()
            ))),
        }
    }

    /// Writes `app_lock.toml`, which is never encrypted itself. Call it holding
    /// the write lock.
    pub(super) fn write_app_lock(&self, lock: &AppLock) -> ConfigResult<()> {
        let content = Self::render_toml(lock)?;
        super::encryption::write(&self.config_dir.join(APP_LOCK_FILE), content.as_bytes())
    }

    /// Deletes `app_lock.toml`; fine if there is none.
    pub(super) fn delete_app_lock(&self) -> ConfigResult<()> {
        let path = self.config_dir.join(APP_LOCK_FILE);
        match fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(ConfigError::Write(format!(
                "Failed to delete {}: {e}",
                path.display()
            ))),
            _ => Ok(()),
        }
    }

    // ========== Generic TOML Operations ==========

    /// Loads and parses a TOML file
    ///
    /// Returns the default value if the file doesn't exist.
    fn load_toml_file<T>(&self, path: &Path) -> ConfigResult<T>
    where
        T: serde::de::DeserializeOwned + Default,
    {
        match self.read_private_file(path)? {
            Some(content) => Self::parse_toml(&content, path),
            None => Ok(T::default()),
        }
    }

    /// Loads a TOML file that records which `RustConn` wrote it, flagging a newer one.
    ///
    /// The marker comes from the parsed file. When the full parse fails, a probe
    /// that reads nothing but the marker runs on the same text, so a file this
    /// version cannot read is still recognised as a newer one's — and the caller
    /// still gets the full parse's error, which says what is wrong, not the
    /// probe's.
    fn load_marked_toml_file<T>(&self, path: &Path) -> ConfigResult<T>
    where
        T: serde::de::DeserializeOwned + Default + Marked,
    {
        let Some(content) = self.read_private_file(path)? else {
            return Ok(T::default());
        };

        match Self::parse_toml::<T>(&content, path) {
            Ok(file) => {
                self.note_written_by(path, file.marker());
                Ok(file)
            }
            Err(e) => {
                if let Ok(written_by) = version_skew::probe_written_by(content.as_bytes()) {
                    self.note_written_by(path, written_by.as_deref());
                }
                Err(e)
            }
        }
    }

    /// Parses TOML content with validation
    fn parse_toml<T>(content: &str, path: &Path) -> ConfigResult<T>
    where
        T: serde::de::DeserializeOwned,
    {
        toml::from_str(content).map_err(|e| {
            ConfigError::Deserialize(format!("Failed to parse {}: {}", path.display(), e))
        })
    }

    /// Saves data to a TOML file with atomic write (temp file + rename).
    ///
    /// Acquires an exclusive advisory lock before writing to prevent
    /// concurrent modifications from other processes (GUI + CLI).
    fn save_toml_file<T>(&self, path: &Path, data: &T) -> ConfigResult<()>
    where
        T: serde::Serialize,
    {
        let content = toml::to_string_pretty(data)
            .map_err(|e| ConfigError::Serialize(format!("Failed to serialize: {e}")))?;

        self.write_locked(path, &content)
    }

    /// Saves data to a TOML file from async context, without blocking the runtime.
    ///
    /// The write itself is [`Self::write_locked`] on a blocking-pool thread. It
    /// used to be a second, hand-maintained copy of that sequence built out of
    /// `tokio::fs`, which looked asynchronous but opened with a synchronous
    /// `flock(LOCK_EX)` — parking a runtime worker for as long as another writer's
    /// fsync took, and making the caller's `tokio::time::timeout` useless: a timer
    /// only fires when the future yields, and a future stuck in a syscall never
    /// does. `spawn_blocking` puts the blocking work where blocking work belongs
    /// and restores the yield point the timeout needs.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::Serialize`] if `data` cannot be rendered as TOML,
    /// [`ConfigError::Write`] if the blocking task could not be joined, or
    /// whatever [`Self::write_locked`] reports.
    async fn save_toml_file_async<T>(&self, path: &Path, data: &T) -> ConfigResult<()>
    where
        T: serde::Serialize + Sync,
    {
        let content = toml::to_string_pretty(data)
            .map_err(|e| ConfigError::Serialize(format!("Failed to serialize: {e}")))?;

        // Owned copies: `spawn_blocking` needs 'static + Send.
        let path = path.to_path_buf();
        let manager = self.clone();
        tokio::task::spawn_blocking(move || manager.write_locked(&path, &content))
            .await
            .map_err(|e| ConfigError::Write(format!("Config write task failed: {e}")))?
    }

    // ========== Validation ==========

    /// Validates a connection configuration
    ///
    /// # Errors
    ///
    /// Returns an error if the connection is invalid.
    pub fn validate_connection(connection: &Connection) -> ConfigResult<()> {
        use crate::models::ProtocolConfig;

        if connection.name.trim().is_empty() {
            return Err(ConfigError::Validation {
                field: "name".to_string(),
                reason: "Connection name cannot be empty".to_string(),
            });
        }

        // Host and port are optional for Zero Trust connections
        // (the target is defined in the provider config), Serial connections
        // (the target is a local device path, not a network host), and Kubernetes
        // connections (the target is a pod/container, not a network host).
        let is_zerotrust = matches!(connection.protocol_config, ProtocolConfig::ZeroTrust(_));
        let is_serial = matches!(connection.protocol_config, ProtocolConfig::Serial(_));
        let is_kubernetes = matches!(connection.protocol_config, ProtocolConfig::Kubernetes(_));
        let skip_host_port = is_zerotrust || is_serial || is_kubernetes;

        if !skip_host_port && connection.host.trim().is_empty() {
            return Err(ConfigError::Validation {
                field: "host".to_string(),
                reason: "Host cannot be empty".to_string(),
            });
        }

        if !skip_host_port && connection.port == 0 {
            return Err(ConfigError::Validation {
                field: "port".to_string(),
                reason: "Port must be greater than 0".to_string(),
            });
        }

        Ok(())
    }

    /// Validates a connection group
    ///
    /// # Errors
    ///
    /// Returns an error if the group is invalid.
    pub fn validate_group(group: &ConnectionGroup) -> ConfigResult<()> {
        if group.name.trim().is_empty() {
            return Err(ConfigError::Validation {
                field: "name".to_string(),
                reason: "Group name cannot be empty".to_string(),
            });
        }

        Ok(())
    }

    /// Validates a snippet
    ///
    /// # Errors
    ///
    /// Returns an error if the snippet is invalid.
    pub fn validate_snippet(snippet: &Snippet) -> ConfigResult<()> {
        if snippet.name.trim().is_empty() {
            return Err(ConfigError::Validation {
                field: "name".to_string(),
                reason: "Snippet name cannot be empty".to_string(),
            });
        }

        if snippet.command.trim().is_empty() {
            return Err(ConfigError::Validation {
                field: "command".to_string(),
                reason: "Snippet command cannot be empty".to_string(),
            });
        }

        Ok(())
    }

    /// Validates a cluster
    ///
    /// # Errors
    ///
    /// Returns an error if the cluster is invalid.
    pub fn validate_cluster(cluster: &Cluster) -> ConfigResult<()> {
        if cluster.name.trim().is_empty() {
            return Err(ConfigError::Validation {
                field: "name".to_string(),
                reason: "Cluster name cannot be empty".to_string(),
            });
        }

        Ok(())
    }

    /// Validates all connections and returns errors for invalid ones
    #[must_use]
    pub fn validate_connections(connections: &[Connection]) -> Vec<(usize, ConfigError)> {
        connections
            .iter()
            .enumerate()
            .filter_map(|(i, conn)| Self::validate_connection(conn).err().map(|e| (i, e)))
            .collect()
    }

    /// Validates all groups and returns errors for invalid ones
    #[must_use]
    pub fn validate_groups(groups: &[ConnectionGroup]) -> Vec<(usize, ConfigError)> {
        groups
            .iter()
            .enumerate()
            .filter_map(|(i, group)| Self::validate_group(group).err().map(|e| (i, e)))
            .collect()
    }

    /// Validates all snippets and returns errors for invalid ones
    #[must_use]
    pub fn validate_snippets(snippets: &[Snippet]) -> Vec<(usize, ConfigError)> {
        snippets
            .iter()
            .enumerate()
            .filter_map(|(i, snippet)| Self::validate_snippet(snippet).err().map(|e| (i, e)))
            .collect()
    }

    /// Validates all clusters and returns errors for invalid ones
    #[must_use]
    pub fn validate_clusters(clusters: &[Cluster]) -> Vec<(usize, ConfigError)> {
        clusters
            .iter()
            .enumerate()
            .filter_map(|(i, cluster)| Self::validate_cluster(cluster).err().map(|e| (i, e)))
            .collect()
    }

    /// Validates a template
    ///
    /// # Errors
    ///
    /// Returns an error if the template is invalid.
    pub fn validate_template(template: &ConnectionTemplate) -> ConfigResult<()> {
        if template.name.trim().is_empty() {
            return Err(ConfigError::Validation {
                field: "name".to_string(),
                reason: "Template name cannot be empty".to_string(),
            });
        }

        Ok(())
    }

    /// Validates all templates and returns errors for invalid ones
    #[must_use]
    pub fn validate_templates(templates: &[ConnectionTemplate]) -> Vec<(usize, ConfigError)> {
        templates
            .iter()
            .enumerate()
            .filter_map(|(i, template)| Self::validate_template(template).err().map(|e| (i, e)))
            .collect()
    }

    // ========== Backup / Restore ==========

    /// Files included in a settings backup archive.
    const BACKUP_FILES: &[&str] = &[
        CONNECTIONS_FILE,
        GROUPS_FILE,
        SNIPPETS_FILE,
        CLUSTERS_FILE,
        TEMPLATES_FILE,
        HISTORY_FILE,
        CONFIG_FILE,
        PROFILES_FILE,
    ];

    /// What an encrypted backup needs besides [`Self::BACKUP_FILES`]. Restored only
    /// together with files they open, so a plain backup carries no lock to a computer
    /// whose user never set one.
    const BACKUP_LOCK_FILES: &[&str] = &[APP_LOCK_FILE, EARLY_UI_FILE];

    /// Creates a ZIP backup of all configuration files.
    ///
    /// Only files that exist on disk are included, as they are: encrypted files
    /// stay encrypted, and `app_lock.toml`, which opens them, goes with them. The
    /// archive can be restored with [`Self::restore_from_archive`].
    ///
    /// # Errors
    ///
    /// Returns an error if the archive cannot be created or written.
    pub fn backup_to_archive(&self, dest: &Path) -> ConfigResult<u32> {
        let file = fs::File::create(dest).map_err(|e| {
            ConfigError::Write(format!(
                "Failed to create backup file {}: {e}",
                dest.display()
            ))
        })?;
        let mut zip = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);

        let mut names = Self::BACKUP_FILES.to_vec();
        if self.read_app_lock()?.is_some_and(|lock| lock.encrypts()) {
            names.extend(Self::BACKUP_LOCK_FILES);
        }
        let mut count = 0u32;
        for name in &names {
            let path = self.config_dir.join(name);
            if path.exists() {
                let content = fs::read(&path).map_err(|e| {
                    ConfigError::Parse(format!("Failed to read {}: {e}", path.display()))
                })?;
                zip.start_file(*name, options).map_err(|e| {
                    ConfigError::Write(format!("Failed to add {name} to archive: {e}"))
                })?;
                std::io::Write::write_all(&mut zip, &content).map_err(|e| {
                    ConfigError::Write(format!("Failed to write {name} to archive: {e}"))
                })?;
                count += 1;
            }
        }

        zip.finish()
            .map_err(|e| ConfigError::Write(format!("Failed to finalize backup archive: {e}")))?;

        tracing::info!(path = %dest.display(), files = count, "Settings backup created");
        Ok(count)
    }

    /// Restores configuration files from a ZIP backup archive.
    ///
    /// Only known configuration file names are extracted; unknown entries
    /// are silently skipped. Existing files are overwritten.
    ///
    /// An encrypted backup made under this directory's App Lock is restored like
    /// any other. One made under another password is written as it is when no App
    /// Lock is set here, and brings its lock with it: this process can then no
    /// longer read or save the files, and the next start asks for that password.
    ///
    /// # Errors
    ///
    /// Returns an error if the archive cannot be read or files cannot be written,
    /// or [`ConfigError::Locked`] (nothing is written) for a backup under another
    /// password while an App Lock is set here.
    pub fn restore_from_archive(&self, src: &Path) -> ConfigResult<u32> {
        self.ensure_config_dir()?;

        let file = fs::File::open(src).map_err(|e| {
            ConfigError::Parse(format!("Failed to open backup file {}: {e}", src.display()))
        })?;
        let mut archive = zip::ZipArchive::new(file).map_err(|e| {
            ConfigError::Deserialize(format!("Invalid backup archive {}: {e}", src.display()))
        })?;

        let allowed: std::collections::HashSet<&str> = Self::BACKUP_FILES
            .iter()
            .chain(Self::BACKUP_LOCK_FILES)
            .copied()
            .collect();

        let mut entries = Vec::new();
        for i in 0..archive.len() {
            let mut entry = archive.by_index(i).map_err(|e| {
                ConfigError::Parse(format!("Failed to read archive entry {i}: {e}"))
            })?;
            let Some(name) = entry.enclosed_name() else {
                continue;
            };
            let name_str = name.to_string_lossy();
            if !allowed.contains(name_str.as_ref()) {
                continue;
            }
            let mut content = Vec::new();
            std::io::Read::read_to_end(&mut entry, &mut content).map_err(|e| {
                ConfigError::Parse(format!("Failed to read {name_str} from archive: {e}"))
            })?;
            entries.push((name_str.into_owned(), content));
        }

        // Decided for the whole archive before the first write.
        let as_encrypted = self.restore_as_encrypted(&entries)?;
        if as_encrypted {
            // The lock first: stopping halfway must not leave files nothing opens.
            entries.sort_by_key(|(name, _)| name != APP_LOCK_FILE);
        } else {
            entries.retain(|(name, _)| Self::BACKUP_FILES.contains(&name.as_str()));
        }
        let mut count = 0u32;
        for (name, content) in entries {
            let dest_path = self.config_dir.join(&name);
            // The backup files are all RustConn's own config files (text), so
            // decode to UTF-8 and route through the atomic write path (temp file +
            // owner-only perms + fsync + rename) instead of a bare fs::write. A
            // raw write left a half-written config on disk if the process died
            // mid-restore, and skipped the 0600 permissioning that every other
            // config write gets.
            if as_encrypted {
                self.with_write_lock(|manager| {
                    manager.back_up_newer_file(&dest_path)?;
                    super::encryption::write(&dest_path, &content)
                })?;
            } else {
                let mut content = self.decrypt(&dest_path, content)?;
                let text = String::from_utf8(std::mem::take(&mut *content)).map_err(|e| {
                    ConfigError::Deserialize(format!("Backup entry {name} is not valid UTF-8: {e}"))
                })?;
                self.write_locked(&dest_path, &text)?;
            }
            count += 1;
            // ponytail: frozen until restart, no live reload; see issue #470.
            // Only config.toml holds what the stale in-memory settings would
            // overwrite; the other files are merged on save.
            if (name == CONFIG_FILE || name == PROFILES_FILE)
                && let Ok(mut dirs) = RESTORED_DIRS.lock()
            {
                dirs.insert(self.config_dir.clone());
            }
        }

        if !as_encrypted
            && let Err(e) = self
                .load_main_settings()
                .and_then(|settings| self.sync_early_ui(&settings))
        {
            tracing::warn!(error = %e, "The restored language and renderer apply one start later");
        }

        tracing::info!(path = %src.display(), files = count, "Settings restored from backup");
        Ok(count)
    }
}

/// Config directories restored from a backup in this process. Keyed by
/// directory so unit tests, which share one process, do not freeze each other.
static RESTORED_DIRS: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

/// Logs the entries a `validate_*` pass flagged. Warning only: the loaded data
/// is never filtered, so a config that an older version wrote (an empty name, a
/// port of 0) still opens exactly as it was saved and the user can fix it.
fn warn_invalid(kind: &str, problems: &[(usize, ConfigError)]) {
    for (index, error) in problems {
        tracing::warn!(kind, index, %error, "Loaded {kind} fails validation; kept unchanged");
    }
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;
    use crate::models::{ProtocolConfig, SshConfig};

    fn create_test_manager() -> (ConfigManager, TempDir) {
        let temp_dir = TempDir::new().unwrap();
        let manager = ConfigManager::with_config_dir(temp_dir.path().to_path_buf());
        (manager, temp_dir)
    }

    #[test]
    fn connections_backup_is_made_once_and_the_older_copy_is_kept() {
        let (manager, _temp) = create_test_manager();
        let file = manager.config_dir().join(CONNECTIONS_FILE);
        let (backup, status) = manager.backup_connections_file_status("t").unwrap();
        assert_eq!(status, BackupStatus::NothingToBackUp);
        assert!(!backup.exists());

        fs::write(&file, "first").unwrap();
        let (backup, status) = manager.backup_connections_file_status("t").unwrap();
        assert_eq!(status, BackupStatus::Created);
        assert_eq!(fs::read_to_string(&backup).unwrap(), "first");

        fs::write(&file, "second").unwrap();
        let (_, status) = manager.backup_connections_file_status("t").unwrap();
        assert_eq!(status, BackupStatus::KeptOlder);
        assert_eq!(fs::read_to_string(&backup).unwrap(), "first");
        let names: Vec<_> = fs::read_dir(manager.config_dir())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.contains(".tmp"))
            .collect();
        assert!(names.is_empty(), "no temporary file is left: {names:?}");
    }

    #[test]
    fn a_failed_connections_backup_leaves_no_partial_copy() {
        let (manager, _temp) = create_test_manager();
        let file = manager.config_dir().join(CONNECTIONS_FILE);
        fs::write(&file, "data").unwrap();
        // A directory in the place of the copy makes the link fail.
        let backup = manager
            .config_dir()
            .join(format!("{CONNECTIONS_FILE}.t.bak"));
        fs::create_dir(&backup).unwrap();
        let (_, status) = manager.backup_connections_file_status("t").unwrap();
        // The target exists, so it is reported as kept and nothing else is left.
        assert_eq!(status, BackupStatus::KeptOlder);
        let leftovers = fs::read_dir(manager.config_dir())
            .unwrap()
            .filter(|e| {
                e.as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .ends_with(".tmp")
            })
            .count();
        assert_eq!(leftovers, 0);
    }

    fn many_connections(n: usize) -> Vec<Connection> {
        (0..n)
            .map(|i| {
                let mut c = Connection::new(
                    format!("host \"{i}\" \u{43f}\u{440}\u{438}\u{43a}\u{43b}\u{430}\u{434}\n#x"),
                    format!("h{i}.example.com"),
                    22,
                    ProtocolConfig::Ssh(SshConfig::default()),
                );
                c.tags = vec![format!("t{}", i % 7), "common".to_owned()];
                c
            })
            .collect()
    }

    #[test]
    fn render_connections_parses_like_a_whole_file_render() {
        for n in [0, 1, 2, 50, 3000] {
            let conns = many_connections(n);
            let whole = ConfigManager::render_toml(&ConnectionsFile {
                written_by: Some(RUNNING_VERSION.to_owned()),
                connections: std::borrow::Cow::Borrowed(&conns),
            })
            .unwrap();
            let joined = ConfigManager::render_connections(&conns).unwrap();
            let whole: toml::Value = toml::from_str(&whole).unwrap();
            let joined: toml::Value = toml::from_str(&joined).unwrap();
            assert_eq!(whole, joined, "n = {n}");
        }
    }

    #[test]
    fn saved_connections_keep_the_marker_and_round_trip() {
        let (manager, temp) = create_test_manager();
        let conns = many_connections(120);
        manager.save_connections(&conns).unwrap();

        let text = fs::read_to_string(temp.path().join(CONNECTIONS_FILE)).unwrap();
        assert!(text.starts_with(&format!("written_by = \"{RUNNING_VERSION}\"\n")));
        assert_eq!(text.matches("[[connections]]").count(), 120);

        let loaded = manager.load_connections().unwrap();
        assert_eq!(loaded.len(), conns.len());
        for (a, b) in conns.iter().zip(&loaded) {
            assert_eq!(a.id, b.id);
            assert_eq!(a.name, b.name);
            assert_eq!(a.host, b.host);
            assert_eq!(a.tags, b.tags);
        }
        // The marker is read back, so a newer-version file is still detected.
        assert!(manager.newer_version_files().is_empty());
    }

    #[test]
    fn test_invalid_entries_load_unchanged() {
        let (manager, temp) = create_test_manager();

        // Name, host and port that validation rejects, as an old config may hold.
        let mut conn = Connection::new(
            String::new(),
            String::new(),
            0,
            ProtocolConfig::Ssh(SshConfig::default()),
        );
        conn.name = String::new();
        let group = ConnectionGroup::new(String::new());
        manager
            .save_connections(std::slice::from_ref(&conn))
            .unwrap();
        manager.save_groups(std::slice::from_ref(&group)).unwrap();

        let conns_file = temp.path().join(CONNECTIONS_FILE);
        let groups_file = temp.path().join(GROUPS_FILE);
        let before = (
            fs::read(&conns_file).unwrap(),
            fs::read(&groups_file).unwrap(),
        );

        assert_eq!(
            ConfigManager::validate_connections(&[conn.clone()]).len(),
            1
        );
        let loaded = manager.load_connections().unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].id, conn.id);
        assert!(loaded[0].name.is_empty() && loaded[0].port == 0);
        let loaded_groups = manager.load_groups().unwrap();
        assert_eq!(loaded_groups.len(), 1);
        assert_eq!(loaded_groups[0].id, group.id);

        // Loading must not rewrite or remove anything on disk.
        assert_eq!(fs::read(&conns_file).unwrap(), before.0);
        assert_eq!(fs::read(&groups_file).unwrap(), before.1);
    }

    #[cfg(unix)]
    #[test]
    fn ensure_config_dir_leaves_a_foreign_directory_alone() {
        use std::os::unix::fs::PermissionsExt;
        let temp = TempDir::new().unwrap();
        let foreign = temp.path().join("shared");
        fs::create_dir(&foreign).unwrap();
        fs::set_permissions(&foreign, fs::Permissions::from_mode(0o755)).unwrap();
        ConfigManager::with_config_dir(foreign.clone())
            .ensure_config_dir()
            .unwrap();
        let mode = |p: &std::path::Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&foreign), 0o755);

        let fresh = temp.path().join("fresh");
        ConfigManager::with_config_dir(fresh.clone())
            .ensure_config_dir()
            .unwrap();
        assert_eq!(mode(&fresh), 0o700);

        fs::write(foreign.join("config.toml"), "").unwrap();
        ConfigManager::with_config_dir(foreign.clone())
            .ensure_config_dir()
            .unwrap();
        assert_eq!(mode(&foreign), 0o700);
    }

    #[test]
    fn test_ensure_config_dir() {
        let (manager, _temp) = create_test_manager();
        assert!(manager.ensure_config_dir().is_ok());
        assert!(manager.config_dir().exists());
    }

    #[test]
    fn test_load_empty_connections() {
        let (manager, _temp) = create_test_manager();
        let connections = manager.load_connections().unwrap();
        assert!(connections.is_empty());
    }

    #[test]
    fn test_save_and_load_connections() {
        let (manager, _temp) = create_test_manager();

        let conn = Connection::new(
            "Test Server".to_string(),
            "example.com".to_string(),
            22,
            ProtocolConfig::Ssh(SshConfig::default()),
        );

        manager
            .save_connections(std::slice::from_ref(&conn))
            .unwrap();
        let loaded = manager.load_connections().unwrap();

        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].name, conn.name);
        assert_eq!(loaded[0].host, conn.host);
        assert_eq!(loaded[0].port, conn.port);
    }

    #[tokio::test]
    async fn test_save_connections_async() {
        let (manager, _temp) = create_test_manager();

        let conn = Connection::new(
            "Test Async".to_string(),
            "async.example.com".to_string(),
            22,
            ProtocolConfig::Ssh(SshConfig::default()),
        );

        manager
            .save_connections_async(std::slice::from_ref(&conn))
            .await
            .unwrap();
        let loaded = manager.load_connections().unwrap();

        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].name, "Test Async");
    }

    #[test]
    fn test_save_and_load_groups() {
        let (manager, _temp) = create_test_manager();

        let group = ConnectionGroup::new("Production".to_string());

        manager.save_groups(std::slice::from_ref(&group)).unwrap();
        let loaded = manager.load_groups().unwrap();

        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].name, group.name);
    }

    #[test]
    fn test_save_and_load_snippets() {
        let (manager, _temp) = create_test_manager();

        let snippet = Snippet::new("List files".to_string(), "ls -la".to_string());

        manager
            .save_snippets(std::slice::from_ref(&snippet))
            .unwrap();
        let loaded = manager.load_snippets().unwrap();

        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].name, snippet.name);
        assert_eq!(loaded[0].command, snippet.command);
    }

    #[test]
    fn test_save_and_load_settings() {
        let (manager, _temp) = create_test_manager();

        let mut settings = AppSettings::default();
        settings.terminal.font_size = 14;
        settings.logging.enabled = true;

        manager.save_settings(&settings).unwrap();
        let loaded = manager.load_settings().unwrap();

        assert_eq!(loaded.terminal.font_size, 14);
        assert!(loaded.logging.enabled);
    }

    #[test]
    fn test_validate_connection_empty_name() {
        let conn = Connection::new(
            String::new(),
            "example.com".to_string(),
            22,
            ProtocolConfig::Ssh(SshConfig::default()),
        );

        let result = ConfigManager::validate_connection(&conn);
        assert!(result.is_err());
    }

    #[test]
    fn test_validate_connection_empty_host() {
        let conn = Connection::new(
            "Test".to_string(),
            String::new(),
            22,
            ProtocolConfig::Ssh(SshConfig::default()),
        );

        let result = ConfigManager::validate_connection(&conn);
        assert!(result.is_err());
    }

    #[test]
    fn test_validate_group_empty_name() {
        let mut group = ConnectionGroup::new("Test".to_string());
        group.name = String::new();

        let result = ConfigManager::validate_group(&group);
        assert!(result.is_err());
    }

    #[test]
    fn test_validate_snippet_empty_command() {
        let mut snippet = Snippet::new("Test".to_string(), "ls".to_string());
        snippet.command = String::new();

        let result = ConfigManager::validate_snippet(&snippet);
        assert!(result.is_err());
    }

    #[test]
    fn test_save_and_load_clusters() {
        use uuid::Uuid;

        use crate::cluster::Cluster;

        let (manager, _temp) = create_test_manager();

        let mut cluster = Cluster::new("Production Servers".to_string());
        cluster.add_connection(Uuid::new_v4());
        cluster.add_connection(Uuid::new_v4());
        cluster.broadcast_enabled = true;

        manager
            .save_clusters(std::slice::from_ref(&cluster))
            .unwrap();
        let loaded = manager.load_clusters().unwrap();

        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].name, cluster.name);
        assert_eq!(loaded[0].id, cluster.id);
        assert_eq!(loaded[0].connection_ids.len(), 2);
        assert!(loaded[0].broadcast_enabled);
    }

    /// Two writers each add a different tombstone; neither may drop the other's.
    /// The second manager holds the file lock while the first one's merge starts,
    /// writes its tombstone, and lets go: a merge that read the file before taking
    /// the lock would save a list without it.
    #[test]
    fn merge_tombstones_keeps_a_tombstone_written_while_it_waits_for_the_lock() {
        use uuid::Uuid;

        use crate::sync::tombstone::{SyncEntityType, Tombstone};

        let (manager, temp) = create_test_manager();
        let other = ConfigManager::with_config_dir(temp.path().to_path_buf());
        let mine = Tombstone::new(SyncEntityType::Variable, Uuid::new_v4());
        let theirs = Tombstone::new(SyncEntityType::Variable, Uuid::new_v4());

        let guard = other.acquire_lock().unwrap();
        let handle = {
            let mine = vec![mine.clone()];
            let dir = temp.path().to_path_buf();
            std::thread::spawn(move || {
                ConfigManager::with_config_dir(dir).merge_tombstones(&mine, 90)
            })
        };
        // Long enough for the merge to have started and reached the lock.
        std::thread::sleep(std::time::Duration::from_millis(300));
        let file = TombstonesFile {
            written_by: Some(RUNNING_VERSION.to_owned()),
            tombstones: std::borrow::Cow::Borrowed(std::slice::from_ref(&theirs)),
        };
        other
            .write_unlocked(
                &temp.path().join(TOMBSTONES_FILE),
                &ConfigManager::render_toml(&file).unwrap(),
            )
            .unwrap();
        drop(guard);
        handle.join().unwrap().unwrap();

        let on_disk = manager.load_tombstones().unwrap();
        assert_eq!(on_disk.len(), 2);
        assert!(on_disk.iter().any(|t| t.id == mine.id));
        assert!(on_disk.iter().any(|t| t.id == theirs.id));
    }

    #[test]
    fn merge_tombstones_from_many_threads_keeps_every_tombstone() {
        use uuid::Uuid;

        use crate::sync::tombstone::{SyncEntityType, Tombstone};

        let (manager, temp) = create_test_manager();
        let ids: Vec<Uuid> = (0..8).map(|_| Uuid::new_v4()).collect();
        let handles: Vec<_> = ids
            .iter()
            .map(|id| {
                let dir = temp.path().to_path_buf();
                let t = Tombstone::new(SyncEntityType::Variable, *id);
                std::thread::spawn(move || {
                    ConfigManager::with_config_dir(dir)
                        .merge_tombstones(&[t], 90)
                        .unwrap();
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        let on_disk = manager.load_tombstones().unwrap();
        for id in ids {
            assert!(on_disk.iter().any(|t| t.id == id));
        }
    }

    #[test]
    fn test_save_and_load_tombstones() {
        use uuid::Uuid;

        use crate::sync::tombstone::{SyncEntityType, Tombstone};

        let (manager, _temp) = create_test_manager();

        // Empty when no file exists.
        assert!(manager.load_tombstones().unwrap().is_empty());

        let conn_id = Uuid::new_v4();
        let group_id = Uuid::new_v4();
        let tombstones = vec![
            Tombstone::new(SyncEntityType::Connection, conn_id),
            Tombstone::new(SyncEntityType::Group, group_id),
        ];

        manager.save_tombstones(&tombstones).unwrap();
        let loaded = manager.load_tombstones().unwrap();

        assert_eq!(loaded.len(), 2);
        assert!(
            loaded
                .iter()
                .any(|t| t.entity_type == SyncEntityType::Connection && t.id == conn_id)
        );
        assert!(
            loaded
                .iter()
                .any(|t| t.entity_type == SyncEntityType::Group && t.id == group_id)
        );
    }

    #[test]
    fn test_validate_cluster_empty_name() {
        use crate::cluster::Cluster;

        let mut cluster = Cluster::new("Test".to_string());
        cluster.name = String::new();

        let result = ConfigManager::validate_cluster(&cluster);
        assert!(result.is_err());
    }

    #[test]
    fn test_validate_cluster_whitespace_name() {
        use crate::cluster::Cluster;

        let mut cluster = Cluster::new("Test".to_string());
        cluster.name = "   ".to_string();

        let result = ConfigManager::validate_cluster(&cluster);
        assert!(result.is_err());
    }

    #[test]
    fn test_acquire_lock_exclusive() {
        let (manager, _temp) = create_test_manager();
        manager.ensure_config_dir().unwrap();

        // First lock should succeed
        let lock1 = manager.acquire_lock();
        assert!(lock1.is_ok());

        // Second lock from same process should block or fail with try_lock
        let lock_path = manager.config_dir().join(".lock");
        let lock_file2 = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&lock_path)
            .unwrap();
        // try_lock_exclusive should fail because lock1 is held
        assert!(lock_file2.try_lock().is_err());

        // Drop lock1 — now lock2 should succeed
        drop(lock1);
        assert!(lock_file2.try_lock().is_ok());
    }

    #[test]
    fn test_concurrent_save_with_lock() {
        use std::sync::Arc;
        use std::thread;

        let temp_dir = TempDir::new().unwrap();
        let config_dir = temp_dir.path().to_path_buf();

        let manager1 = ConfigManager::with_config_dir(config_dir.clone());
        let manager2 = ConfigManager::with_config_dir(config_dir);

        manager1.ensure_config_dir().unwrap();

        let m1 = Arc::new(manager1);
        let m2 = Arc::new(manager2);

        let m1_clone = Arc::clone(&m1);
        let m2_clone = Arc::clone(&m2);

        // Two threads saving connections concurrently — no lost updates
        let handle1 = thread::spawn(move || {
            let conn = Connection::new(
                "Server A".to_string(),
                "a.example.com".to_string(),
                22,
                ProtocolConfig::Ssh(SshConfig::default()),
            );
            m1_clone
                .save_connections(std::slice::from_ref(&conn))
                .unwrap();
        });

        let handle2 = thread::spawn(move || {
            let conn = Connection::new(
                "Server B".to_string(),
                "b.example.com".to_string(),
                22,
                ProtocolConfig::Ssh(SshConfig::default()),
            );
            m2_clone
                .save_connections(std::slice::from_ref(&conn))
                .unwrap();
        });

        handle1.join().unwrap();
        handle2.join().unwrap();

        // One of the two writes wins — file is valid TOML with exactly 1 connection
        let loaded = m1.load_connections().unwrap();
        assert_eq!(loaded.len(), 1);
        assert!(loaded[0].name == "Server A" || loaded[0].name == "Server B");
    }

    #[test]
    fn test_backup_restore_round_trip() {
        let (manager, temp) = create_test_manager();

        let conn = Connection::new(
            "Backup Me".to_string(),
            "backup.example.com".to_string(),
            2222,
            ProtocolConfig::Ssh(SshConfig::default()),
        );
        manager
            .save_connections(std::slice::from_ref(&conn))
            .unwrap();

        // Back up, then delete the on-disk connections file.
        let archive = temp.path().join("backup.zip");
        let backed_up = manager.backup_to_archive(&archive).unwrap();
        assert!(backed_up >= 1, "at least the connections file is backed up");

        let conn_file = manager.config_dir().join(CONNECTIONS_FILE);
        std::fs::remove_file(&conn_file).unwrap();
        assert!(manager.load_connections().unwrap().is_empty());

        // Restore goes through the atomic write path; content must come back
        // intact and no leftover .tmp file must remain.
        let restored = manager.restore_from_archive(&archive).unwrap();
        assert!(restored >= 1);
        let loaded = manager.load_connections().unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].name, "Backup Me");
        assert!(
            !conn_file.with_extension("tmp").exists(),
            "atomic restore must not leave a .tmp file behind"
        );
    }

    #[test]
    fn stale_settings_save_after_restore_keeps_restored_secrets() {
        use crate::variables::Variable;
        let (manager, temp) = create_test_manager();
        let mut original = AppSettings::default();
        original.secrets.kdbx_enabled = true;
        original.global_variables = vec![Variable::new_secret("api", "")];
        manager.save_settings(&original).unwrap();
        let archive = temp.path().join("backup.zip");
        manager.backup_to_archive(&archive).unwrap();

        // Another device: empty directory, restore, then a stale save.
        let (device_b, _temp_b) = create_test_manager();
        device_b.restore_from_archive(&archive).unwrap();
        let refused = device_b.save_settings(&AppSettings::default());
        assert!(
            matches!(refused, Err(ConfigError::RestoredPendingRestart)),
            "a refused save must be an error callers can show: {refused:?}"
        );
        assert!(matches!(
            device_b.save_variables(&[]),
            Err(ConfigError::RestoredPendingRestart)
        ));

        let loaded = device_b.load_settings().unwrap();
        assert!(loaded.secrets.kdbx_enabled);
        assert_eq!(loaded.global_variables.len(), 1);
    }

    #[test]
    fn restoring_an_archive_without_config_toml_does_not_freeze_settings() {
        let (source, temp) = create_test_manager();
        source
            .save_connections(&[Connection::new(
                "Only".to_string(),
                "only.example.com".to_string(),
                22,
                ProtocolConfig::Ssh(SshConfig::default()),
            )])
            .unwrap();
        // No config.toml was ever saved in `source`, so the archive has none.
        let archive = temp.path().join("backup.zip");
        source.backup_to_archive(&archive).unwrap();

        let (target, _t) = create_test_manager();
        assert_eq!(target.restore_from_archive(&archive).unwrap(), 1);
        let mut settings = AppSettings::default();
        settings.secrets.kdbx_enabled = true;
        target.save_settings(&settings).unwrap();
        assert!(target.load_settings().unwrap().secrets.kdbx_enabled);
    }

    #[test]
    fn settings_save_in_a_directory_never_restored_still_works() {
        let (restored, temp) = create_test_manager();
        restored.save_settings(&AppSettings::default()).unwrap();
        let archive = temp.path().join("backup.zip");
        restored.backup_to_archive(&archive).unwrap();
        restored.restore_from_archive(&archive).unwrap();

        let (other, _t) = create_test_manager();
        let mut settings = AppSettings::default();
        settings.secrets.kdbx_enabled = true;
        other.save_settings(&settings).unwrap();
        assert!(other.load_settings().unwrap().secrets.kdbx_enabled);
    }

    // ========== Version skew ==========

    /// Names of the `.bak` files in `dir`, sorted.
    fn backups_in(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| Path::new(name).extension().is_some_and(|ext| ext == "bak"))
            .collect();
        names.sort();
        names
    }

    /// A file from before the marker existed is not "newer", and saving it backs
    /// nothing up.
    #[test]
    fn an_unmarked_file_loads_unflagged_and_saves_without_a_backup() {
        let (manager, _temp) = create_test_manager();
        let path = manager.config_dir().join(CONFIG_FILE);
        fs::write(&path, "[terminal]\nfont_size = 13\n").unwrap();

        let settings = manager.load_settings().unwrap();
        assert_eq!(settings.written_by, None);
        assert_eq!(settings.terminal.font_size, 13);
        assert!(manager.newer_version_files().is_empty());

        manager.save_settings(&settings).unwrap();
        assert!(backups_in(manager.config_dir()).is_empty());
    }

    /// `[terminal] log_timestamps` moved to `[logging]`: an older file's value
    /// survives the load, and the next save writes it only under `[logging]`.
    #[test]
    fn legacy_terminal_log_timestamps_migrates_to_logging() {
        let (manager, _temp) = create_test_manager();
        let path = manager.config_dir().join(CONFIG_FILE);
        fs::write(&path, "[terminal]\nlog_timestamps = true\n").unwrap();

        let settings = manager.load_settings().unwrap();
        assert!(settings.logging.log_timestamps);
        assert!(!settings.terminal.log_timestamps);

        manager.save_settings(&settings).unwrap();
        let saved = fs::read_to_string(&path).unwrap();
        let table: toml::Table = saved.parse().unwrap();
        assert!(table["terminal"].get("log_timestamps").is_none());
        assert_eq!(table["logging"]["log_timestamps"].as_bool(), Some(true));

        // Turning it off afterwards sticks: nothing is left to migrate.
        let mut off = manager.load_settings().unwrap();
        off.logging.log_timestamps = false;
        manager.save_settings(&off).unwrap();
        assert!(!manager.load_settings().unwrap().logging.log_timestamps);
    }

    /// A file without either key still loads with the switch off.
    #[test]
    fn missing_log_timestamps_defaults_off() {
        let (manager, _temp) = create_test_manager();
        let path = manager.config_dir().join(CONFIG_FILE);
        fs::write(&path, "[logging]\nenabled = true\n").unwrap();
        assert!(!manager.load_settings().unwrap().logging.log_timestamps);
    }

    /// A newer version's file is copied byte for byte before the first save, and
    /// only before the first.
    #[test]
    fn a_newer_file_is_backed_up_once_before_the_first_save() {
        let (manager, _temp) = create_test_manager();
        let path = manager.config_dir().join(CONFIG_FILE);
        let original = "written_by = \"99.0.0\"\n\n[terminal]\nfont_size = 13\n";
        fs::write(&path, original).unwrap();

        let settings = manager.load_settings().unwrap();
        let flagged = vec![(path, "99.0.0".to_string())];
        assert_eq!(manager.newer_version_files(), flagged);

        // Through a clone, the way ConnectionManager's debounce workers save.
        let worker = manager.clone();
        worker.save_settings(&settings).unwrap();
        let backup = manager.config_dir().join("config.toml.99.0.0.bak");
        assert_eq!(fs::read(&backup).unwrap(), original.as_bytes());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&backup).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        assert!(manager.newer_version_files().is_empty());

        manager.save_settings(&settings).unwrap();
        let backups = backups_in(manager.config_dir());
        assert_eq!(backups, ["config.toml.99.0.0.bak"]);
        assert_eq!(fs::read(&backup).unwrap(), original.as_bytes());
    }

    /// A save stamps the running version on the file, not on the caller's value,
    /// and a marker from this version or an older one is not flagged.
    #[test]
    fn saves_stamp_the_running_version_and_older_markers_are_not_flagged() {
        let (manager, _temp) = create_test_manager();
        let path = manager.config_dir().join(CONFIG_FILE);
        let settings = AppSettings::default();

        manager.save_settings(&settings).unwrap();
        assert_eq!(settings.written_by, None);
        let reloaded = manager.load_settings().unwrap();
        assert_eq!(reloaded.written_by.as_deref(), Some(RUNNING_VERSION));

        for marker in ["0.0.1", RUNNING_VERSION] {
            fs::write(&path, format!("written_by = \"{marker}\"\n")).unwrap();
            let loaded = manager.load_settings().unwrap();
            assert_eq!(loaded.written_by.as_deref(), Some(marker));
            assert!(manager.newer_version_files().is_empty(), "{marker}");
        }
        manager.save_settings(&settings).unwrap();
        assert!(backups_in(manager.config_dir()).is_empty());
    }

    /// The marker line is the only change to what a save writes.
    #[test]
    fn a_save_writes_what_it_did_before_plus_the_marker_line() {
        let (manager, _temp) = create_test_manager();
        let mut settings = AppSettings::default();
        settings.terminal.font_size = 15;
        settings.logging.enabled = true;
        // `written_by` is `None` here, so it is skipped: the file as written
        // before the marker existed.
        let unmarked = toml::to_string_pretty(&settings).unwrap();

        manager.save_settings(&settings).unwrap();

        let saved = fs::read_to_string(manager.config_dir().join(CONFIG_FILE)).unwrap();
        let marker_line = format!("written_by = \"{RUNNING_VERSION}\"\n");
        assert_eq!(saved.matches(&marker_line).count(), 1, "{saved}");
        assert_eq!(saved.replacen(&marker_line, "", 1), unmarked);
    }

    /// A value this version does not know fails the load, and the file can be
    /// kept aside, byte for byte and owner-only, before defaults replace it.
    #[test]
    fn an_unknown_enum_value_fails_the_load_and_the_file_can_be_kept_aside() {
        let (manager, _temp) = create_test_manager();
        let path = manager.config_dir().join(CONFIG_FILE);
        let content = "[secrets]\npreferred_backend = \"future_backend\"\n";
        fs::write(&path, content).unwrap();

        let error = manager.load_settings().unwrap_err();
        assert!(matches!(error, ConfigError::Deserialize(_)), "{error}");

        let name = ConfigManager::SETTINGS_FILE_NAME;
        let kept = manager.quarantine_unreadable(name).unwrap();
        assert_eq!(kept.parent(), Some(manager.config_dir()));
        let kept_name = kept.file_name().unwrap().to_string_lossy().into_owned();
        assert!(
            kept_name.starts_with("config.toml.unreadable-"),
            "{kept_name}"
        );
        assert_eq!(fs::read(&kept).unwrap(), content.as_bytes());
        assert_eq!(fs::read(&path).unwrap(), content.as_bytes());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&kept).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }

        // The same bytes on the next start reuse the copy instead of adding one.
        let again = manager.quarantine_unreadable(name).unwrap();
        assert_eq!(again, kept);
    }

    /// `quarantine_unreadable` only ever copies a file in the config directory.
    #[test]
    fn quarantine_takes_only_a_plain_file_name() {
        let (manager, _temp) = create_test_manager();
        for name in ["../config.toml", "/etc/passwd", "sub/config.toml", ""] {
            let result = manager.quarantine_unreadable(name);
            assert!(
                matches!(result, Err(ConfigError::Validation { .. })),
                "{name:?}"
            );
        }
    }

    /// `connections.toml` is flagged by its marker even when this version cannot
    /// parse it, and the probe never hides the full parse's error.
    #[test]
    fn a_newer_connections_file_is_flagged_and_an_unknown_protocol_still_fails() {
        let (manager, _temp) = create_test_manager();
        let path = manager.config_dir().join(CONNECTIONS_FILE);
        let conn = Connection::new(
            "Probe".to_string(),
            "probe.example.com".to_string(),
            22,
            ProtocolConfig::Ssh(SshConfig::default()),
        );
        manager
            .save_connections(std::slice::from_ref(&conn))
            .unwrap();
        let ours = fs::read_to_string(&path).unwrap();
        let our_marker = format!("written_by = \"{RUNNING_VERSION}\"");
        assert!(ours.contains(&our_marker), "{ours}");

        // Readable, from a newer version: it loads, and it is flagged.
        let newer = ours.replacen(&our_marker, "written_by = \"99.0.0\"", 1);
        fs::write(&path, &newer).unwrap();
        assert_eq!(manager.load_connections().unwrap().len(), 1);
        let flagged = vec![(path.clone(), "99.0.0".to_string())];
        assert_eq!(manager.newer_version_files(), flagged);

        // Not readable by this version: still flagged, and the load fails with
        // the full parse's error.
        let unknown = newer.replacen("type = \"Ssh\"", "type = \"Teleport\"", 1);
        assert_ne!(unknown, newer, "the fixture must carry the protocol tag");
        fs::write(&path, &unknown).unwrap();
        let fresh = ConfigManager::with_config_dir(manager.config_dir().to_path_buf());
        let error = fresh.load_connections().unwrap_err();
        assert!(matches!(error, ConfigError::Deserialize(_)), "{error}");
        assert!(error.to_string().contains("Teleport"), "{error}");
        assert_eq!(fresh.newer_version_files(), flagged);
    }

    /// A flagged file that another process has since rewritten from this version
    /// holds nothing newer, so it is not copied under the newer version's name.
    #[test]
    fn a_file_rewritten_since_by_this_version_is_not_backed_up() {
        let (manager, _temp) = create_test_manager();
        let path = manager.config_dir().join(CONFIG_FILE);
        fs::write(&path, "written_by = \"99.0.0\"\n").unwrap();
        let settings = manager.load_settings().unwrap();

        fs::write(&path, format!("written_by = \"{RUNNING_VERSION}\"\n")).unwrap();
        manager.save_settings(&settings).unwrap();

        assert!(backups_in(manager.config_dir()).is_empty());
        assert!(manager.newer_version_files().is_empty());
    }

    /// A backup that cannot be written stops the save: the newer file stays as
    /// it was, and stays flagged for the next attempt.
    #[test]
    fn a_failed_backup_aborts_the_write() {
        let (manager, _temp) = create_test_manager();
        let path = manager.config_dir().join(CONFIG_FILE);
        let original = "written_by = \"99.0.0\"\n";
        fs::write(&path, original).unwrap();
        let settings = manager.load_settings().unwrap();
        // A directory where the backup has to go makes the copy fail.
        fs::create_dir(manager.config_dir().join("config.toml.99.0.0.bak")).unwrap();

        let error = manager.save_settings(&settings).unwrap_err();

        assert!(matches!(error, ConfigError::Write(_)), "{error}");
        assert_eq!(fs::read_to_string(&path).unwrap(), original);
        assert_eq!(manager.newer_version_files().len(), 1);
    }

    /// A save with no load before it — `rustconn-cli history clear` writes an
    /// empty history straight away — still backs up a newer version's file,
    /// once: the marker on disk is read before the first overwrite.
    #[test]
    fn a_save_without_a_load_still_backs_up_a_newer_file() {
        let (manager, _temp) = create_test_manager();
        let path = manager.config_dir().join(HISTORY_FILE);
        let original = "written_by = \"99.0.0\"\n\n[[entries]]\nfuture_field = 1\n";
        fs::write(&path, original).unwrap();

        manager.save_history(&[]).unwrap();

        let backup = manager.config_dir().join("history.toml.99.0.0.bak");
        assert_eq!(fs::read_to_string(&backup).unwrap(), original);
        assert!(manager.newer_version_files().is_empty());
        let ours = fs::read_to_string(&path).unwrap();
        assert!(
            ours.contains(&format!("written_by = \"{RUNNING_VERSION}\"")),
            "{ours}"
        );

        // The next save overwrites this version's own file: no second copy, and
        // the first one still holds what the newer version wrote.
        manager.save_history(&[]).unwrap();
        assert_eq!(
            backups_in(manager.config_dir()),
            ["history.toml.99.0.0.bak"]
        );
        assert_eq!(fs::read_to_string(&backup).unwrap(), original);
    }

    /// The probe flags only a newer marker: a file this or an older version
    /// wrote, or one with no marker, is replaced without a copy.
    #[test]
    fn a_save_without_a_load_copies_nothing_that_is_not_newer() {
        for existing in [
            format!("written_by = \"{RUNNING_VERSION}\"\n"),
            "written_by = \"0.0.1\"\n".to_string(),
            String::new(),
            "not toml [".to_string(),
        ] {
            let (manager, _temp) = create_test_manager();
            fs::write(manager.config_dir().join(HISTORY_FILE), &existing).unwrap();

            manager.save_history(&[]).unwrap();

            assert!(backups_in(manager.config_dir()).is_empty(), "{existing:?}");
            assert!(manager.newer_version_files().is_empty(), "{existing:?}");
        }
    }

    /// Restoring writes the archived bytes as they are; the marker is not
    /// stamped again.
    #[test]
    fn restore_writes_the_archived_bytes_as_they_are() {
        let (manager, temp) = create_test_manager();
        let path = manager.config_dir().join(CONFIG_FILE);
        let archived = "written_by = \"0.0.1\"\n\n[terminal]\nfont_size = 13\n";
        fs::write(&path, archived).unwrap();
        let archive = temp.path().join("backup.zip");
        manager.backup_to_archive(&archive).unwrap();
        fs::remove_file(&path).unwrap();

        manager.restore_from_archive(&archive).unwrap();

        assert_eq!(fs::read_to_string(&path).unwrap(), archived);
    }

    /// The forward-compat marker now covers the secondary collection files, not
    /// just connections/groups/settings. Clusters stands in for the group:
    /// SnippetsFile, ClustersFile, TemplatesFile and WorkspaceProfilesFile all
    /// gained the same `written_by` field, stamp and marked loader.
    #[test]
    fn clusters_carry_the_version_marker_and_a_newer_one_is_flagged() {
        use crate::cluster::Cluster;

        let (manager, _temp) = create_test_manager();
        let path = manager.config_dir().join(CLUSTERS_FILE);

        // A save stamps the running version.
        manager
            .save_clusters(&[Cluster::new("DC Fleet".to_string())])
            .unwrap();
        let on_disk = fs::read_to_string(&path).unwrap();
        assert!(
            on_disk.contains(&format!("written_by = \"{RUNNING_VERSION}\"")),
            "save must stamp the running version: {on_disk}"
        );

        // An older/same marker is not flagged, and the file still loads.
        for marker in ["0.0.1", RUNNING_VERSION] {
            fs::write(&path, format!("written_by = \"{marker}\"\nclusters = []\n")).unwrap();
            assert!(manager.load_clusters().unwrap().is_empty());
            assert!(
                manager.newer_version_files().is_empty(),
                "marker {marker} must not be flagged as newer"
            );
        }

        // A newer marker is flagged on load and backed up before the next save
        // overwrites it — the whole point of the forward-compat coverage.
        let newer = "written_by = \"99.0.0\"\nclusters = []\n";
        fs::write(&path, newer).unwrap();
        let _ = manager.load_clusters().unwrap();
        assert_eq!(
            manager.newer_version_files(),
            vec![(path.clone(), "99.0.0".to_string())]
        );
        manager.save_clusters(&[]).unwrap();
        let backup = manager.config_dir().join("clusters.toml.99.0.0.bak");
        assert_eq!(
            fs::read_to_string(&backup).unwrap(),
            newer,
            "the newer file must be backed up before being overwritten"
        );

        // A legacy file with no marker at all still loads (serde-default).
        fs::write(&path, "clusters = []\n").unwrap();
        assert!(manager.load_clusters().unwrap().is_empty());
    }

    /// The bookkeeping files (history, tombstones, trash) gained the marker too.
    /// Tombstones stands in for the group.
    #[test]
    fn tombstones_carry_the_version_marker_and_a_newer_one_is_flagged() {
        let (manager, _temp) = create_test_manager();
        let path = manager.config_dir().join(TOMBSTONES_FILE);

        // A save stamps the running version.
        manager.save_tombstones(&[]).unwrap();
        let on_disk = fs::read_to_string(&path).unwrap();
        assert!(
            on_disk.contains(&format!("written_by = \"{RUNNING_VERSION}\"")),
            "save must stamp the running version: {on_disk}"
        );

        // A newer marker is flagged on load and backed up before the next save.
        let newer = "written_by = \"99.0.0\"\ntombstones = []\n";
        fs::write(&path, newer).unwrap();
        let _ = manager.load_tombstones().unwrap();
        assert_eq!(
            manager.newer_version_files(),
            vec![(path.clone(), "99.0.0".to_string())]
        );
        manager.save_tombstones(&[]).unwrap();
        let backup = manager.config_dir().join("tombstones.toml.99.0.0.bak");
        assert_eq!(
            fs::read_to_string(&backup).unwrap(),
            newer,
            "the newer file must be backed up before being overwritten"
        );

        // A legacy file with no marker at all still loads.
        fs::write(&path, "tombstones = []\n").unwrap();
        assert!(manager.load_tombstones().unwrap().is_empty());
    }

    fn work_profile(manager: &ConfigManager) -> crate::config::SecretBackendProfile {
        crate::config::SecretBackendProfile::new(
            "Work".to_owned(),
            crate::config::SecretBackendType::Bitwarden,
            manager.config_dir(),
        )
    }

    #[test]
    fn profiles_are_saved_in_their_own_file() {
        let (manager, _temp) = create_test_manager();
        let mut settings = AppSettings::default();
        settings.secrets.default_profile_name = Some("Home".to_owned());
        settings
            .secrets
            .backend_profiles
            .push(work_profile(&manager));
        manager.save_settings(&settings).unwrap();

        let config = fs::read_to_string(manager.config_dir().join(CONFIG_FILE)).unwrap();
        assert!(!config.contains("backend_profiles"), "{config}");
        assert!(!config.contains("default_profile_name"), "{config}");
        assert!(manager.config_dir().join(PROFILES_FILE).is_file());

        let loaded = manager.load_settings().unwrap();
        assert_eq!(
            loaded.secrets.backend_profiles,
            settings.secrets.backend_profiles
        );
        assert_eq!(loaded.secrets.default_profile_name.as_deref(), Some("Home"));
    }

    #[test]
    fn startup_preserves_the_unreadable_file_and_loads_the_other() {
        for damaged in [CONFIG_FILE, PROFILES_FILE] {
            let (manager, _temp) = create_test_manager();
            let mut settings = AppSettings::default();
            settings.terminal.font_size = 23;
            settings
                .secrets
                .backend_profiles
                .push(work_profile(&manager));
            manager.save_settings(&settings).unwrap();
            fs::write(manager.config_dir().join(damaged), b"[broken").unwrap();
            assert!(manager.load_settings().is_err());
            let (loaded, copies) = manager.load_startup_settings();
            assert_eq!(copies.len(), 1);
            manager.save_settings(&loaded).unwrap();
            assert_eq!(fs::read(&copies[0]).unwrap(), b"[broken");
            let reloaded = manager.load_settings().unwrap();
            if damaged == CONFIG_FILE {
                assert_eq!(
                    reloaded.secrets.backend_profiles,
                    settings.secrets.backend_profiles
                );
            } else {
                assert_eq!(reloaded.terminal.font_size, 23);
            }
        }
    }
    #[test]
    fn failed_startup_backup_blocks_later_settings_writes() {
        let (manager, _temp) = create_test_manager();
        manager.save_settings(&AppSettings::default()).unwrap();
        fs::create_dir(manager.config_dir().join(PROFILES_FILE)).unwrap();
        let path = manager.config_dir().join(CONFIG_FILE);
        let before = fs::read(&path).unwrap();
        let other = manager.clone();
        let (mut fallback, copies) = manager.load_startup_settings();
        assert!(copies.is_empty());
        fallback.terminal.font_size = 23;
        assert!(manager.save_settings(&fallback).is_err());
        assert!(other.save_settings(&fallback).is_err());
        assert_eq!(fs::read(path).unwrap(), before);
    }

    /// What an older version does to `config.toml` cannot touch the profiles.
    #[test]
    fn rewriting_config_toml_keeps_the_profiles() {
        let (manager, _temp) = create_test_manager();
        let mut settings = AppSettings::default();
        settings
            .secrets
            .backend_profiles
            .push(work_profile(&manager));
        manager.save_settings(&settings).unwrap();

        fs::write(
            manager.config_dir().join(CONFIG_FILE),
            "[terminal]\nfont_size = 13\n",
        )
        .unwrap();
        let loaded = manager.load_settings().unwrap();
        assert_eq!(
            loaded.secrets.backend_profiles,
            settings.secrets.backend_profiles
        );
    }

    #[test]
    fn profiles_listed_in_config_toml_move_to_their_file_on_save() {
        let (manager, _temp) = create_test_manager();
        let mut legacy = AppSettings::default();
        legacy.secrets.backend_profiles.push(work_profile(&manager));
        let text = toml::to_string_pretty(&legacy).unwrap();
        fs::write(manager.config_dir().join(CONFIG_FILE), text).unwrap();

        let loaded = manager.load_settings().unwrap();
        assert_eq!(
            loaded.secrets.backend_profiles,
            legacy.secrets.backend_profiles
        );
        manager.save_settings(&loaded).unwrap();

        let config = fs::read_to_string(manager.config_dir().join(CONFIG_FILE)).unwrap();
        assert!(!config.contains("backend_profiles"), "{config}");
        let again = manager.load_settings().unwrap();
        assert_eq!(
            again.secrets.backend_profiles,
            legacy.secrets.backend_profiles
        );
    }

    #[test]
    fn removing_the_last_profile_is_saved() {
        let (manager, _temp) = create_test_manager();
        let mut settings = AppSettings::default();
        settings
            .secrets
            .backend_profiles
            .push(work_profile(&manager));
        manager.save_settings(&settings).unwrap();
        settings.secrets.backend_profiles.clear();
        manager.save_settings(&settings).unwrap();
        assert!(
            manager
                .load_settings()
                .unwrap()
                .secrets
                .backend_profiles
                .is_empty()
        );
    }

    #[test]
    fn a_profile_loaded_with_a_foreign_data_dir_gets_its_own() {
        let (manager, _temp) = create_test_manager();
        let mut settings = AppSettings::default();
        let mut profile = work_profile(&manager);
        let id = profile.id;
        profile.settings.bitwarden_data_dir = Some(PathBuf::from("/home/someone/important"));
        settings.secrets.backend_profiles.push(profile);
        manager.save_settings(&settings).unwrap();

        let loaded = manager.load_settings().unwrap();
        assert_eq!(
            loaded.secrets.backend_profiles[0]
                .settings
                .bitwarden_data_dir,
            Some(manager.config_dir().join("bitwarden").join(id.to_string()))
        );
    }

    #[test]
    fn only_a_profiles_own_data_dir_is_removed() {
        use crate::config::{SecretBackendProfile, remove_profile_data_dir};
        let (manager, _temp) = create_test_manager();
        let root = manager.config_dir();
        let id = uuid::Uuid::new_v4();
        let own = SecretBackendProfile::data_dir(root, id);
        fs::create_dir_all(own.join("data")).unwrap();
        fs::write(own.join("data").join("data.json"), "{}").unwrap();
        remove_profile_data_dir(root, id).unwrap();
        assert!(!own.exists());
        // Nothing there is nothing to remove.
        remove_profile_data_dir(root, id).unwrap();

        #[cfg(unix)]
        {
            // A link in its place pointing elsewhere is refused, and the
            // directory it points at is kept.
            let elsewhere = root.join("keep-me");
            fs::create_dir_all(&elsewhere).unwrap();
            let linked = uuid::Uuid::new_v4();
            std::os::unix::fs::symlink(&elsewhere, SecretBackendProfile::data_dir(root, linked))
                .unwrap();
            assert!(remove_profile_data_dir(root, linked).is_err());
            assert!(elsewhere.is_dir());
        }
    }

    // ---- Global variables: two writers (GUI and `rustconn-cli`), merged by name ----

    mod variables_race {
        use super::*;
        use crate::variables::Variable;

        fn dir_with(encrypt: bool) -> tempfile::TempDir {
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
            dir
        }

        fn handle(dir: &tempfile::TempDir) -> ConfigManager {
            ConfigManager::with_config_dir(dir.path().to_path_buf())
        }

        /// What `rustconn-cli variable set` does.
        fn cli_set(config: &ConfigManager, name: &str, value: &str) {
            let mut variables = config.load_variables().unwrap();
            let var = Variable::new(name, value);
            match variables.iter().position(|v| v.name == name) {
                Some(at) => variables[at] = var,
                None => variables.push(var),
            }
            config.save_variables(&variables).unwrap();
        }

        /// What `rustconn-cli variable delete` does.
        fn cli_delete(config: &ConfigManager, name: &str) {
            let mut variables = config.load_variables().unwrap();
            variables.retain(|v| v.name != name);
            config.save_variables(&variables).unwrap();
        }

        fn on_disk(dir: &tempfile::TempDir) -> Vec<(String, String)> {
            let mut vars: Vec<_> = handle(dir)
                .load_settings()
                .unwrap()
                .global_variables
                .iter()
                .map(|v| (v.name.clone(), v.value.clone()))
                .collect();
            vars.sort();
            vars
        }

        fn pair(name: &str, value: &str) -> (String, String) {
            (name.to_owned(), value.to_owned())
        }

        fn add_and_add(encrypt: bool) {
            let dir = dir_with(encrypt);
            let gui = handle(&dir);
            let mut gui_settings = gui.load_settings().unwrap();
            // The CLI adds a variable after the GUI loaded.
            cli_set(&handle(&dir), "FROM_CLI", "1");
            gui_settings
                .global_variables
                .push(Variable::new("FROM_GUI", "2"));
            gui.save_settings(&gui_settings).unwrap();
            assert_eq!(
                on_disk(&dir),
                [pair("FROM_CLI", "1"), pair("FROM_GUI", "2")]
            );
            if encrypt {
                let raw = fs::read_to_string(dir.path().join("config.toml")).unwrap();
                assert!(raw.starts_with("RUSTCONN-ENCRYPTED-"), "{raw}");
            }
        }

        #[test]
        fn add_and_add_from_gui_settings_and_cli_both_survive() {
            add_and_add(false);
        }

        #[test]
        fn add_and_add_from_gui_settings_and_cli_both_survive_encrypted() {
            add_and_add(true);
        }

        #[test]
        fn add_and_add_through_save_variables_both_survive() {
            let dir = dir_with(false);
            let gui = handle(&dir);
            let gui_vars = gui.load_variables().unwrap();
            cli_set(&handle(&dir), "FROM_CLI", "1");
            let mut gui_vars = gui_vars;
            gui_vars.push(Variable::new("FROM_GUI", "2"));
            gui.save_variables(&gui_vars).unwrap();
            assert_eq!(
                on_disk(&dir),
                [pair("FROM_CLI", "1"), pair("FROM_GUI", "2")]
            );
        }

        #[test]
        fn an_edit_there_is_not_undone_by_a_stale_save() {
            let dir = dir_with(false);
            cli_set(&handle(&dir), "X", "old");
            let gui = handle(&dir);
            let mut gui_settings = gui.load_settings().unwrap();
            cli_set(&handle(&dir), "X", "edited-by-cli");
            // The GUI saves something unrelated with its stale copy of X.
            gui_settings.ui.language = "uk".to_owned();
            gui.save_settings(&gui_settings).unwrap();
            assert_eq!(on_disk(&dir), [pair("X", "edited-by-cli")]);
        }

        #[test]
        fn edit_and_edit_of_one_variable_keeps_this_process() {
            let dir = dir_with(false);
            cli_set(&handle(&dir), "X", "old");
            let gui = handle(&dir);
            let mut gui_settings = gui.load_settings().unwrap();
            cli_set(&handle(&dir), "X", "cli");
            gui_settings.global_variables[0].value = "gui".to_owned();
            gui.save_settings(&gui_settings).unwrap();
            assert_eq!(on_disk(&dir), [pair("X", "gui")]);
        }

        #[test]
        fn delete_here_is_honoured_and_an_edit_beats_a_delete_there() {
            let dir = dir_with(false);
            cli_set(&handle(&dir), "A", "1");
            cli_set(&handle(&dir), "B", "1");
            // GUI deletes A while the CLI edited it.
            let gui = handle(&dir);
            let mut vars = gui.load_variables().unwrap();
            cli_set(&handle(&dir), "A", "edited");
            vars.retain(|v| v.name != "A");
            gui.save_variables(&vars).unwrap();
            assert_eq!(on_disk(&dir), [pair("B", "1")]);

            // CLI edits B after the GUI deleted it.
            let cli = handle(&dir);
            let mut vars = cli.load_variables().unwrap();
            cli_delete(&handle(&dir), "B");
            vars[0].value = "edited".to_owned();
            cli.save_variables(&vars).unwrap();
            assert_eq!(on_disk(&dir), [pair("B", "edited")]);
        }

        #[test]
        fn a_delete_there_applies_when_unchanged_here_and_needs_no_tombstone() {
            let dir = dir_with(false);
            cli_set(&handle(&dir), "A", "1");
            cli_set(&handle(&dir), "B", "1");
            let gui = handle(&dir);
            let mut settings = gui.load_settings().unwrap();
            cli_delete(&handle(&dir), "A");
            settings.ui.language = "uk".to_owned();
            gui.save_settings(&settings).unwrap();
            assert_eq!(on_disk(&dir), [pair("B", "1")]);
            assert!(!dir.path().join("tombstones.toml").exists());
        }

        /// A handle that never loaded has no base: it replaces, as before.
        #[test]
        fn a_handle_that_never_loaded_replaces_the_variables() {
            let dir = dir_with(false);
            cli_set(&handle(&dir), "A", "1");
            let fresh = handle(&dir);
            let settings = AppSettings {
                global_variables: vec![Variable::new("ONLY", "x")],
                ..AppSettings::default()
            };
            fresh.save_settings(&settings).unwrap();
            assert_eq!(on_disk(&dir), [pair("ONLY", "x")]);
        }

        #[test]
        fn concurrent_writers_lose_nothing() {
            let dir = dir_with(false);
            let path = dir.path().to_path_buf();
            let handles: Vec<_> = (0..4)
                .map(|writer| {
                    let path = path.clone();
                    std::thread::spawn(move || {
                        for n in 0..5 {
                            cli_set(
                                &ConfigManager::with_config_dir(path.clone()),
                                &format!("w{writer}_{n}"),
                                "x",
                            );
                        }
                    })
                })
                .collect();
            for handle in handles {
                handle.join().unwrap();
            }
            assert_eq!(on_disk(&dir).len(), 20);
        }
    }
}
