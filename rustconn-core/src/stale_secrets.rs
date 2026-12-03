//! Removes password files that a crashed or killed run left behind.
//!
//! Several launch paths write a short-lived mode-0600 file that holds a
//! password and hand only its path to a child: the SSH askpass secret
//! (`rustconn-askpass-secret-`), the tunnel secret (`rc-tun-secret-`), the VNC
//! `vncpasswd` file, the SPICE `.vv` file and the FreeRDP `/args-from:` file.
//! Each is removed when its guard drops, but a `SIGKILL`, a crash or a power
//! cut skips that. On Linux the directory is `$XDG_RUNTIME_DIR` and goes at
//! logout; on macOS it is `$TMPDIR`, which survives logout, so the file would
//! stay for good.
//!
//! Two sweeps, because two kinds of owner:
//!
//! * [`sweep_dead_owner_files`] is safe from any RustConn process. The askpass
//!   and tunnel secrets are also made by `rustconn-cli`, so a file is only
//!   removed when the process whose id its name carries (`<prefix><pid>-<uuid>`)
//!   no longer exists. A name without an id (written before 0.26.8) has no
//!   known owner and is removed only after a day.
//! * [`sweep_gui_owned_files`] is for the GUI at start-up only. Its files are
//!   made by the single GUI process, so any that were written before this run
//!   started belong to a run that ended. The sweep takes the moment the run
//!   started and leaves every newer file alone, so it may run on a background
//!   thread while the first connection is already being made.
//!   It assumes one GUI per runtime directory: a second RustConn GUI that shares
//!   `$XDG_RUNTIME_DIR` or `$TMPDIR` (another D-Bus session, a dev build with
//!   another app id, Flatpak next to a native install) removes the first run's
//!   files that are older than its own start. Those files are read at viewer
//!   launch, so only a launch in flight is affected.

use std::path::Path;
use std::time::{Duration, SystemTime};

/// Prefix of the SSH askpass secret file.
pub(crate) const ASKPASS_SECRET_PREFIX: &str = "rustconn-askpass-secret-";
/// Prefix of the SSH tunnel secret file.
pub(crate) const TUNNEL_SECRET_PREFIX: &str = "rc-tun-secret-";

/// Prefixes whose file name carries the owner's process id.
const PID_TAGGED: [&str; 2] = [ASKPASS_SECRET_PREFIX, TUNNEL_SECRET_PREFIX];

/// An owner-less file this old is taken to belong to a run that ended long ago.
const LEGACY_MAX_AGE: Duration = Duration::from_hours(24);

/// `(prefix, suffix)` of the files only the GUI process creates.
const GUI_OWNED: [(&str, &str); 3] = [
    ("rustconn-vnc-", ".passwd"),
    ("rustconn-spice-", ".vv"),
    ("rustconn-rdp-", ".args"),
];

/// The file name for a secret file: `<prefix><pid>-<uuid>`.
pub(crate) fn tagged_name(prefix: &str) -> String {
    format!("{prefix}{}-{}", std::process::id(), uuid::Uuid::new_v4())
}

/// Removes pid-tagged secret files whose owner no longer runs. Best effort.
pub fn sweep_dead_owner_files() {
    if let Some(dir) = crate::secret_file_dir() {
        sweep_dead_owners_in(&dir, process_exists, SystemTime::now());
    }
}

/// Removes the GUI's own secret files written before `started`. Best effort.
///
/// `started` is the moment this run began, so what it removes is what an earlier
/// run left. A file made by this run is newer and stays, so the sweep needs no
/// ordering against the first connect. Call once at GUI start-up.
pub fn sweep_gui_owned_files(started: SystemTime) {
    if let Some(dir) = crate::secret_file_dir() {
        sweep_gui_owned_in(&dir, started);
    }
}

/// How far before `started` a file's mtime may be and still count as this run's.
/// A file system stamps with a coarse clock (a few ms on Linux, 2 s on FAT), so
/// a file made just after `started` can carry a slightly earlier time. A file an
/// ended run left within this window is removed at the next start instead.
/// The managed-update sweep uses the same rule.
pub(crate) const MTIME_SLACK: Duration = Duration::from_secs(2);

/// Whether process `pid` exists. A pid that cannot be a process id counts as
/// alive, so a malformed name never gets a file removed.
fn process_exists(pid: u32) -> bool {
    use nix::errno::Errno;
    use nix::sys::signal::kill;
    use nix::unistd::Pid;

    let Ok(raw) = i32::try_from(pid) else {
        return true;
    };
    if raw == 0 {
        return true;
    }
    match kill(Pid::from_raw(raw), None) {
        Ok(()) | Err(Errno::EPERM) => true,
        Err(error) => error != Errno::ESRCH,
    }
}

/// How the part of a name after the prefix reads.
#[derive(Debug, PartialEq, Eq)]
enum Owner {
    /// `<pid>-<uuid>`
    Pid(u32),
    /// A bare uuid, from before the pid was written into the name.
    Legacy,
}

fn owner_of(rest: &str) -> Option<Owner> {
    if uuid::Uuid::parse_str(rest).is_ok() {
        return Some(Owner::Legacy);
    }
    let (pid, id) = rest.split_once('-')?;
    uuid::Uuid::parse_str(id).ok()?;
    pid.parse().ok().map(Owner::Pid)
}

fn sweep_dead_owners_in(dir: &Path, alive: impl Fn(u32) -> bool, now: SystemTime) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let Some(rest) = PID_TAGGED.iter().find_map(|p| name.strip_prefix(p)) else {
            continue;
        };
        let remove = match owner_of(rest) {
            Some(Owner::Pid(pid)) => !alive(pid),
            Some(Owner::Legacy) => entry
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|mtime| now.duration_since(mtime).ok())
                .is_some_and(|age| age > LEGACY_MAX_AGE),
            None => false,
        };
        if remove {
            remove_logged(&entry.path());
        }
    }
}

fn sweep_gui_owned_in(dir: &Path, started: SystemTime) {
    let cutoff = started.checked_sub(MTIME_SLACK).unwrap_or(started);
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if GUI_OWNED
            .iter()
            .any(|(prefix, suffix)| name.starts_with(prefix) && name.ends_with(suffix))
            && entry
                .metadata()
                .and_then(|m| m.modified())
                .is_ok_and(|mtime| mtime < cutoff)
        {
            remove_logged(&entry.path());
        }
    }
}

fn remove_logged(path: &Path) {
    match std::fs::remove_file(path) {
        Ok(()) => tracing::info!(
            path = %path.display(),
            "Removed a secret file left by an earlier run"
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => tracing::warn!(
            path = %path.display(),
            %error,
            "Failed to remove a stale secret file"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(dir: &Path, name: &str) -> std::path::PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, b"x").expect("write");
        path
    }

    fn id() -> String {
        uuid::Uuid::new_v4().to_string()
    }

    #[test]
    fn a_new_name_carries_this_process() {
        let name = tagged_name(ASKPASS_SECRET_PREFIX);
        let rest = name.strip_prefix(ASKPASS_SECRET_PREFIX).expect("prefix");
        assert_eq!(owner_of(rest), Some(Owner::Pid(std::process::id())));
    }

    #[test]
    fn names_are_told_apart() {
        assert_eq!(owner_of(&id()), Some(Owner::Legacy));
        assert_eq!(owner_of(&format!("77-{}", id())), Some(Owner::Pid(77)));
        assert_eq!(owner_of("77-not-a-uuid"), None);
        assert_eq!(owner_of("junk"), None);
    }

    #[test]
    fn only_files_of_dead_owners_go() {
        let dir = tempfile::tempdir().expect("dir");
        let dead = touch(dir.path(), &format!("rc-tun-secret-100-{}", id()));
        let live = touch(dir.path(), &format!("rc-tun-secret-200-{}", id()));
        let askpass = touch(dir.path(), &format!("rustconn-askpass-secret-100-{}", id()));
        let other = touch(dir.path(), &format!("something-else-100-{}", id()));
        let junk = touch(dir.path(), "rc-tun-secret-junk");

        sweep_dead_owners_in(dir.path(), |pid| pid == 200, SystemTime::now());

        assert!(!dead.exists());
        assert!(!askpass.exists());
        assert!(live.exists());
        assert!(other.exists());
        assert!(junk.exists(), "an unreadable name is never removed");
    }

    #[test]
    fn an_owner_less_file_goes_only_when_old() {
        let dir = tempfile::tempdir().expect("dir");
        let legacy = touch(dir.path(), &format!("rc-tun-secret-{}", id()));

        sweep_dead_owners_in(dir.path(), |_| false, SystemTime::now());
        assert!(legacy.exists(), "a fresh file may belong to an old build");

        let later = SystemTime::now() + Duration::from_hours(25);
        sweep_dead_owners_in(dir.path(), |_| false, later);
        assert!(!legacy.exists());
    }

    #[test]
    fn this_process_and_an_absurd_pid_count_as_alive() {
        assert!(process_exists(std::process::id()));
        assert!(process_exists(u32::MAX));
        assert!(process_exists(0));
    }

    #[test]
    fn the_gui_sweep_removes_only_its_own_files() {
        let dir = tempfile::tempdir().expect("dir");
        let vnc = touch(dir.path(), "rustconn-vnc-1.passwd");
        let spice = touch(dir.path(), "rustconn-spice-1.vv");
        let rdp = touch(dir.path(), "rustconn-rdp-1.args");
        let keep = [
            touch(dir.path(), "other-vnc-1.passwd"),
            touch(dir.path(), "rustconn-vnc-1.txt"),
            touch(dir.path(), &format!("rc-tun-secret-{}-{}", 1, id())),
        ];

        sweep_gui_owned_in(dir.path(), SystemTime::now() + Duration::from_secs(60));

        assert!(!vnc.exists() && !spice.exists() && !rdp.exists());
        assert!(keep.iter().all(|p| p.exists()));
    }

    #[test]
    fn a_missing_directory_is_not_an_error() {
        let gone = Path::new("/rustconn-no-such-dir-9d3f");
        sweep_dead_owners_in(gone, |_| false, SystemTime::now());
        sweep_gui_owned_in(gone, SystemTime::now());
    }

    #[test]
    fn the_gui_sweep_keeps_a_file_this_run_made() {
        let dir = tempfile::tempdir().expect("dir");
        let started = SystemTime::now();
        let age = |path: &Path, back: Duration| {
            std::fs::File::options()
                .write(true)
                .open(path)
                .and_then(|f| f.set_modified(started - back))
                .expect("set mtime");
        };
        let old = touch(dir.path(), "rustconn-vnc-old.passwd");
        age(&old, Duration::from_hours(1));
        // Made by this run: stamped at, and a little before, `started`.
        let fresh = touch(dir.path(), "rustconn-spice-new.vv");
        age(&fresh, Duration::ZERO);
        let coarse = touch(dir.path(), "rustconn-rdp-new.args");
        age(&coarse, Duration::from_secs(1));

        sweep_gui_owned_in(dir.path(), started);

        assert!(!old.exists());
        assert!(fresh.exists() && coarse.exists());
    }
}
