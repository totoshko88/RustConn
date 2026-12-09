//! Notices when another process rewrites the connection files.
//!
//! A `rustconn-cli add` (or an editor, or a second instance) replaces
//! `connections.toml`, `groups.toml` or `trash.toml` underneath a running GUI.
//! [`ConfigWatcher`] records that, so the GUI can merge the files in with
//! `ConnectionManager::reload_from_disk` and show the new entries without a
//! restart. The merge on save (see [`super::merge`]) is what keeps those entries
//! from being overwritten; this only makes them visible.

use std::collections::{BTreeSet, HashMap};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};

use crate::error::{ConfigError, ConfigResult};

/// The files a change to which matters. Temp files of an atomic write start with
/// a dot and never match.
const WATCHED_FILES: [&str; 3] = ["connections.toml", "groups.toml", "trash.toml"];

/// Size and hash of a file's bytes. In-process only: the hash is not stable
/// across Rust versions and is never stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Fingerprint {
    len: usize,
    hash: u64,
}

impl Fingerprint {
    fn of(bytes: &[u8]) -> Self {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        bytes.hash(&mut hasher);
        Self {
            len: bytes.len(),
            hash: hasher.finish(),
        }
    }
}

/// What this process last wrote to each watched file, by canonical path.
static OWN_WRITES: Mutex<Option<HashMap<PathBuf, Fingerprint>>> = Mutex::new(None);

/// Records the bytes this process just wrote to `path`, so the watcher can tell
/// its own save from another process's write. Called by `ConfigManager` after
/// each successful write; paths that are not watched files are ignored.
pub(super) fn record_own_write(path: &Path, bytes: &[u8]) {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return;
    };
    if !WATCHED_FILES.contains(&name) {
        return;
    }
    let Ok(canonical) = path.canonicalize() else {
        return;
    };
    OWN_WRITES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get_or_insert_with(HashMap::new)
        .insert(canonical, Fingerprint::of(bytes));
}

fn own_write(path: &Path) -> Option<Fingerprint> {
    OWN_WRITES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()?
        .get(path)
        .copied()
}

fn forget_own_write(path: &Path) {
    if let Some(map) = OWN_WRITES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_mut()
    {
        map.remove(path);
    }
}

/// Events collected by the notify callback until the owner takes them.
#[derive(Default)]
struct Pending {
    /// When the latest relevant event arrived.
    last_event: Option<Instant>,
    /// The watched files that had an event.
    files: BTreeSet<String>,
}

/// Watches the configuration directory for changes to the connection files.
///
/// Cheap by design: the notify callback only stamps the time of the latest
/// change. The owner polls [`Self::take_changed`] from wherever it wants to react
/// (the GTK main loop), which also debounces a burst into one reaction.
///
/// This process's own saves raise events too, since a file cannot tell who wrote
/// it. [`Self::take_changed`] compares each file's bytes with what this process
/// last wrote (see [`record_own_write`]) and does not report a file that still
/// holds exactly those bytes, so a save does not cost a reload of every file.
/// Another process's write, even one right after ours, has different bytes and is
/// reported.
pub struct ConfigWatcher {
    /// Kept alive to keep the watch.
    _watcher: RecommendedWatcher,
    /// The directory watched, canonical.
    dir: PathBuf,
    /// Events not yet taken.
    pending: Arc<Mutex<Pending>>,
    /// The content of each file as of the last time it was reported or found to
    /// be our own write, so an unchanged file is not reported twice.
    seen: Mutex<HashMap<String, Option<Fingerprint>>>,
}

impl ConfigWatcher {
    /// Starts watching `config_dir`.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::Write`] when the directory cannot be watched, for
    /// instance when it does not exist or the inotify limit is reached. The
    /// caller can run without a watcher: saves still merge, only live updates are
    /// lost.
    pub fn new(config_dir: &Path) -> ConfigResult<Self> {
        let pending: Arc<Mutex<Pending>> = Arc::default();
        let sink = Arc::clone(&pending);

        let mut watcher = notify::recommended_watcher(move |res: Result<Event, notify::Error>| {
            let event = match res {
                Ok(event) => event,
                Err(e) => {
                    tracing::warn!(error = %e, "Config watcher error");
                    return;
                }
            };
            if matches!(event.kind, EventKind::Access(_)) {
                return;
            }
            let names: Vec<&str> = event
                .paths
                .iter()
                .filter_map(|path| path.file_name().and_then(|name| name.to_str()))
                .filter(|name| WATCHED_FILES.contains(name))
                .collect();
            if !names.is_empty() {
                let mut pending = sink
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                pending.last_event = Some(Instant::now());
                pending.files.extend(names.into_iter().map(str::to_owned));
            }
        })
        .map_err(|e| ConfigError::Write(format!("Failed to start the config watcher: {e}")))?;

        watcher
            .watch(config_dir, RecursiveMode::NonRecursive)
            .map_err(|e| {
                ConfigError::Write(format!("Failed to watch {}: {e}", config_dir.display()))
            })?;

        Ok(Self {
            _watcher: watcher,
            dir: config_dir
                .canonicalize()
                .unwrap_or_else(|_| config_dir.to_path_buf()),
            pending,
            seen: Mutex::new(HashMap::new()),
        })
    }

    /// Whether a connection file changed and has stayed quiet for `quiet`.
    ///
    /// Returns `true` once per burst of changes: a write is several events (temp
    /// file, rename), and a second process may follow within moments, so waiting
    /// for quiet turns them into one reload. A file that holds the bytes this
    /// process last wrote, or the bytes already reported, does not count.
    ///
    /// Reads the files that had events, once per burst: a hash of a few
    /// megabytes, against the parse and merge a reload costs.
    #[must_use]
    pub fn take_changed(&self, quiet: Duration) -> bool {
        let files = {
            let mut pending = self
                .pending
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            match pending.last_event {
                Some(at) if at.elapsed() >= quiet => {
                    pending.last_event = None;
                    std::mem::take(&mut pending.files)
                }
                _ => return false,
            }
        };
        let mut seen = self
            .seen
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut changed = false;
        for name in files {
            let path = self.dir.join(&name);
            // A file that cannot be read now (gone, or mid-replace) is reported.
            let now = std::fs::read(&path)
                .ok()
                .map(|bytes| Fingerprint::of(&bytes));
            if now.is_some() && now == own_write(&path) {
                seen.insert(name, now);
            } else if seen.get(&name) != Some(&now) {
                seen.insert(name, now);
                changed = true;
                // The file no longer holds our last bytes. Forget them, so a
                // later write of exactly those bytes (a revert, a restored
                // backup) is reported instead of taken for our own save.
                forget_own_write(&path);
            }
        }
        drop(seen);
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Polls `watcher` until it reports a change or `limit` passes.
    fn changed_within(watcher: &ConfigWatcher, limit: Duration) -> bool {
        let deadline = Instant::now() + limit;
        while Instant::now() < deadline {
            if watcher.take_changed(Duration::ZERO) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        false
    }

    #[test]
    fn reports_a_rewrite_of_a_connection_file() {
        let dir = tempfile::tempdir().unwrap();
        let watcher = ConfigWatcher::new(dir.path()).unwrap();

        crate::fs_atomic::atomic_write(
            &dir.path().join("connections.toml"),
            b"connections = []\n",
            crate::fs_atomic::MODE_PRIVATE,
        )
        .unwrap();

        assert!(changed_within(&watcher, Duration::from_secs(5)));
        // One write is several events (temp file, rename) and they do not all
        // land before the first is taken. Let the rest arrive and drain them.
        std::thread::sleep(Duration::from_millis(300));
        let _ = watcher.take_changed(Duration::ZERO);
        // Taken: nothing more to report until the next change.
        std::thread::sleep(Duration::from_millis(300));
        assert!(!watcher.take_changed(Duration::ZERO));
    }

    #[test]
    fn ignores_other_files() {
        let dir = tempfile::tempdir().unwrap();
        let watcher = ConfigWatcher::new(dir.path()).unwrap();

        std::fs::write(dir.path().join("config.toml"), b"x = 1\n").unwrap();
        std::fs::write(dir.path().join(".connections.toml.1.2.3.tmp"), b"x\n").unwrap();

        assert!(!changed_within(&watcher, Duration::from_millis(500)));
    }

    #[test]
    fn waits_for_quiet() {
        let dir = tempfile::tempdir().unwrap();
        let watcher = ConfigWatcher::new(dir.path()).unwrap();

        std::fs::write(dir.path().join("groups.toml"), b"groups = []\n").unwrap();
        // Let the event arrive without taking it. Waited for rather than slept
        // on: under the whole workspace's tests at once (release.sh), macOS
        // FSEvents took longer than a fixed 300 ms, so nothing was pending and
        // the second assertion failed.
        let deadline = Instant::now() + Duration::from_secs(5);
        while watcher.pending.lock().unwrap().last_event.is_none() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(25));
        }

        assert!(!watcher.take_changed(Duration::from_secs(60)));
        assert!(watcher.take_changed(Duration::ZERO));
    }

    fn connection(name: &str) -> crate::models::Connection {
        crate::models::Connection::new(
            name.to_owned(),
            format!("{name}.example.com"),
            22,
            crate::models::ProtocolConfig::Ssh(crate::models::SshConfig::default()),
        )
    }

    /// Lets the events of a write arrive; `take_changed` then sees them all.
    fn settle() {
        std::thread::sleep(Duration::from_millis(400));
    }

    #[test]
    fn own_save_is_not_reported() {
        let dir = tempfile::tempdir().unwrap();
        let manager = super::super::ConfigManager::with_config_dir(dir.path().to_path_buf());
        let watcher = ConfigWatcher::new(dir.path()).unwrap();

        manager.save_connections(&[connection("a")]).unwrap();
        manager
            .save_connections(&[connection("a"), connection("b")])
            .unwrap();
        settle();

        assert!(!watcher.take_changed(Duration::ZERO));
    }

    #[test]
    fn external_write_after_our_save_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let manager = super::super::ConfigManager::with_config_dir(dir.path().to_path_buf());
        let watcher = ConfigWatcher::new(dir.path()).unwrap();

        manager.save_connections(&[connection("a")]).unwrap();
        // Another process replaces the file straight away, inside the same burst.
        crate::fs_atomic::atomic_write(
            &dir.path().join("connections.toml"),
            b"connections = []\n",
            crate::fs_atomic::MODE_PRIVATE,
        )
        .unwrap();
        settle();

        assert!(watcher.take_changed(Duration::ZERO));
        // Reported once.
        settle();
        assert!(!watcher.take_changed(Duration::ZERO));
        // Our next save is ours again.
        manager.save_connections(&[connection("c")]).unwrap();
        settle();
        assert!(!watcher.take_changed(Duration::ZERO));
    }

    #[test]
    fn a_revert_to_our_own_last_bytes_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let manager = super::super::ConfigManager::with_config_dir(dir.path().to_path_buf());
        let watcher = ConfigWatcher::new(dir.path()).unwrap();
        let file = dir.path().join("connections.toml");
        let write = |bytes: &[u8]| {
            crate::fs_atomic::atomic_write(&file, bytes, crate::fs_atomic::MODE_PRIVATE).unwrap();
        };

        manager.save_connections(&[connection("a")]).unwrap();
        let ours = std::fs::read(&file).unwrap();
        settle();
        assert!(!watcher.take_changed(Duration::ZERO));

        write(b"connections = []\n");
        settle();
        assert!(watcher.take_changed(Duration::ZERO));

        // Another process puts our old bytes back (revert, restored backup).
        write(&ours);
        settle();
        assert!(watcher.take_changed(Duration::ZERO));
    }

    #[test]
    fn merged_save_that_took_in_a_foreign_entry_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let manager = super::super::ConfigManager::with_config_dir(dir.path().to_path_buf());
        let base = super::super::merge::shared_base(Vec::new());
        manager
            .save_connections_merged(&base, || Some(vec![connection("mine")]))
            .unwrap();
        let watcher = ConfigWatcher::new(dir.path()).unwrap();

        // Another process adds an entry; our next save merges it into the file.
        let mut theirs = manager.load_connections().unwrap();
        theirs.push(connection("theirs"));
        crate::fs_atomic::atomic_write(
            &dir.path().join("connections.toml"),
            toml::to_string_pretty(&serde_json::json!({ "connections": theirs }))
                .unwrap()
                .as_bytes(),
            crate::fs_atomic::MODE_PRIVATE,
        )
        .unwrap();
        manager
            .save_connections_merged(&base, || Some(vec![connection("mine"), connection("more")]))
            .unwrap();
        settle();

        // Memory lacks "theirs", so the reload must still happen.
        assert!(watcher.take_changed(Duration::ZERO));
    }
}
