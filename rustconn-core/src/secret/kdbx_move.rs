//! The order in which a KeePass entry moves between databases, as data and a
//! small store trait, so it can be tested without a database.
//!
//! The one rule worth a module: the old entry is deleted only once the new one
//! is known to exist, so a failure at any step leaves the credential readable
//! where it was.

use std::path::Path;

use secrecy::{ExposeSecret, SecretString};

/// What an edit does with a KeePass entry, given the database it was in and
/// the one it now belongs to.
#[derive(Debug, PartialEq, Eq)]
pub enum KdbxMovePlan {
    /// Same database: rename in place.
    Rename,
    /// Another database: copy, then delete the old entry.
    Copy,
    /// Another database that cannot be written: the entry stays.
    KeepOld,
}

/// Decides how an entry moves from database `from` to database `to`.
#[must_use]
pub fn kdbx_move_plan(from: &Path, to: &Path, read_only: bool) -> KdbxMovePlan {
    if from == to {
        KdbxMovePlan::Rename
    } else if read_only {
        KdbxMovePlan::KeepOld
    } else {
        KdbxMovePlan::Copy
    }
}

/// The three database operations a cross-database move needs, so the order
/// they run in can be tested without a database.
pub trait EntryStore {
    /// Reads the password of `name` in `db`, `None` when there is no such entry.
    ///
    /// # Errors
    ///
    /// The message of the failure when the database cannot be opened or read.
    fn read(&self, db: &Path, name: &str) -> Result<Option<SecretString>, String>;
    /// Writes `password` under `name` in `db`.
    ///
    /// # Errors
    ///
    /// The message of the failure when the entry cannot be written.
    fn save(&self, db: &Path, name: &str, password: &SecretString) -> Result<(), String>;
    /// Removes `name` from `db`.
    ///
    /// # Errors
    ///
    /// The message of the failure when the entry cannot be removed.
    fn delete(&self, db: &Path, name: &str) -> Result<(), String>;
    /// Renames `old_name` to `new_name` inside `db`.
    ///
    /// # Errors
    ///
    /// The message of the failure when the entry cannot be renamed.
    fn rename(&self, db: &Path, old_name: &str, new_name: &str) -> Result<(), String>;
}

/// What [`copy_then_delete`] did with one entry.
#[derive(Debug, PartialEq, Eq)]
pub enum CopyOutcome {
    /// Written to the new database and removed from the old one.
    Moved,
    /// The old entry had no password: nothing to move.
    NothingToMove,
    /// Written, but the old entry could not be removed.
    CopiedOldKept(String),
    /// The new database already held a different password: both stay.
    DifferentKept,
}

/// Copies `old_name` in `from` to `new_name` in `to`, then deletes the old entry.
///
/// The old entry is deleted only once the new one is known to exist, so
/// a failure at any step leaves the credential readable where it was. An entry
/// already in `to` is kept; the old one is then deleted only when it holds the
/// same password, otherwise both stay and [`CopyOutcome::DifferentKept`] says
/// so. Both lookups are exact: a legacy fallback hit must never stand in for
/// the entry at the new path.
///
/// # Errors
///
/// The message of the first step that failed; nothing was deleted by then.
pub fn copy_then_delete(
    store: &dyn EntryStore,
    from: &Path,
    to: &Path,
    old_name: &str,
    new_name: &str,
) -> Result<CopyOutcome, String> {
    let Some(password) = store.read(from, old_name)? else {
        return Ok(CopyOutcome::NothingToMove);
    };
    // Reading the target first proves it can be opened with the settings'
    // unlock factors before anything is written.
    match store.read(to, new_name)? {
        None => store.save(to, new_name, &password)?,
        Some(existing) if existing.expose_secret() != password.expose_secret() => {
            return Ok(CopyOutcome::DifferentKept);
        }
        Some(_) => {}
    }
    Ok(match store.delete(from, old_name) {
        Ok(()) => CopyOutcome::Moved,
        Err(e) => CopyOutcome::CopiedOldKept(e),
    })
}

/// [`EntryStore`] over the real `.kdbx` databases, with the unlock factors of
/// the settings it was built from.
///
/// Shared by the GUI and the CLI so both move a KeePass entry the same way.
pub struct KdbxEntryStore<'a> {
    settings: &'a crate::config::SecretSettings,
    username: &'a str,
    url: Option<String>,
}

impl<'a> KdbxEntryStore<'a> {
    /// A store whose `save` writes `username` and `url` into the new entry.
    #[must_use]
    pub const fn new(
        settings: &'a crate::config::SecretSettings,
        username: &'a str,
        url: Option<String>,
    ) -> Self {
        Self {
            settings,
            username,
            url,
        }
    }
}

impl EntryStore for KdbxEntryStore<'_> {
    /// Exact path only: the fallback reader also matches legacy names, which
    /// may belong to another connection.
    fn read(&self, db: &Path, name: &str) -> Result<Option<SecretString>, String> {
        let s = self.settings;
        super::KeePassStatus::get_password_from_kdbx_exact(
            db,
            s.kdbx_password.as_ref(),
            s.kdbx_key_file.as_deref().map(Path::new),
            &format!("RustConn/{name}"),
            s.kdbx_yubikey_slot.as_deref(),
        )
        .map_err(|e| format!("KeePass error in '{}': {e}", db.display()))
    }

    fn save(&self, db: &Path, name: &str, password: &SecretString) -> Result<(), String> {
        let s = self.settings;
        super::KeePassStatus::save_password_to_kdbx(
            db,
            s.kdbx_password.as_ref(),
            s.kdbx_key_file.as_deref().map(Path::new),
            name,
            self.username,
            password,
            self.url.as_deref(),
            s.kdbx_yubikey_slot.as_deref(),
            s.kdbx_read_only,
        )
        .map_err(|e| format!("KeePass error in '{}': {e}", db.display()))
    }

    fn delete(&self, db: &Path, name: &str) -> Result<(), String> {
        let s = self.settings;
        super::KeePassStatus::delete_entry_from_kdbx(
            db,
            s.kdbx_password.as_ref(),
            s.kdbx_key_file.as_deref().map(Path::new),
            &format!("RustConn/{name}"),
            s.kdbx_yubikey_slot.as_deref(),
            s.kdbx_read_only,
        )
        .map_err(|e| format!("KeePass error in '{}': {e}", db.display()))
    }

    fn rename(&self, db: &Path, old_name: &str, new_name: &str) -> Result<(), String> {
        let s = self.settings;
        super::KeePassStatus::rename_entry_in_kdbx(
            db,
            s.kdbx_password.as_ref(),
            s.kdbx_key_file.as_deref().map(Path::new),
            &format!("RustConn/{old_name}"),
            &format!("RustConn/{new_name}"),
            s.kdbx_yubikey_slot.as_deref(),
            s.kdbx_read_only,
        )
        .map_err(|e| format!("KeePass error in '{}': {e}", db.display()))
    }
}

/// What [`apply_kdbx_move`] did with one entry.
#[derive(Debug, PartialEq, Eq)]
pub enum KdbxMoveReport {
    /// Renamed inside its database.
    Renamed,
    /// Copied to the new database and removed from the old one.
    Moved,
    /// There was no password stored: nothing to move.
    NothingToMove,
    /// The new database is read-only: the entry stays in the old one.
    ReadOnlyKept,
    /// The new database already held a different password: both stay.
    DifferentKept,
    /// Copied, but the old entry could not be removed.
    CopiedOldKept(String),
}

/// Moves one KeePass entry as the plan in [`kdbx_move_plan`] says, never
/// deleting the old entry before the new one is known to exist.
///
/// `old_name` and `new_name` have no `RustConn/` prefix. A rename first looks
/// for the old entry and does nothing when there is none: a connection without
/// a stored password is normal, and `keepassxc-cli mv` of a missing entry fails.
///
/// # Errors
///
/// The message of the first step that failed; the old entry is untouched.
pub fn apply_kdbx_move(
    store: &dyn EntryStore,
    from: &Path,
    to: &Path,
    old_name: &str,
    new_name: &str,
    read_only: bool,
) -> Result<KdbxMoveReport, String> {
    match kdbx_move_plan(from, to, read_only) {
        KdbxMovePlan::Rename => {
            if store.read(from, old_name)?.is_none() {
                return Ok(KdbxMoveReport::NothingToMove);
            }
            store.rename(from, old_name, new_name)?;
            Ok(KdbxMoveReport::Renamed)
        }
        KdbxMovePlan::KeepOld => Ok(KdbxMoveReport::ReadOnlyKept),
        KdbxMovePlan::Copy => {
            copy_then_delete(store, from, to, old_name, new_name).map(|o| match o {
                CopyOutcome::Moved => KdbxMoveReport::Moved,
                CopyOutcome::NothingToMove => KdbxMoveReport::NothingToMove,
                CopyOutcome::CopiedOldKept(e) => KdbxMoveReport::CopiedOldKept(e),
                CopyOutcome::DifferentKept => KdbxMoveReport::DifferentKept,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    const OLD: &str = "/vault/old.kdbx";
    const NEW: &str = "/vault/new.kdbx";

    /// An in-memory pair of databases that records every call in order.
    #[derive(Default)]
    struct Fake {
        entries: RefCell<Vec<(String, String, String)>>,
        calls: RefCell<Vec<String>>,
        fail_read_on: Option<&'static str>,
        fail_save: bool,
        fail_delete: bool,
    }

    impl Fake {
        fn with(db: &str, name: &str, password: &str) -> Self {
            let fake = Self::default();
            fake.entries
                .borrow_mut()
                .push((db.into(), name.into(), password.into()));
            fake
        }

        fn has(&self, db: &str, name: &str) -> Option<String> {
            self.entries
                .borrow()
                .iter()
                .find(|(d, n, _)| d == db && n == name)
                .map(|(_, _, p)| p.clone())
        }
    }

    impl EntryStore for Fake {
        fn read(&self, db: &Path, name: &str) -> Result<Option<SecretString>, String> {
            let db = db.to_string_lossy();
            self.calls.borrow_mut().push(format!("read {db}"));
            if self.fail_read_on == Some(db.as_ref()) {
                return Err("cannot unlock".into());
            }
            Ok(self.has(db.as_ref(), name).map(SecretString::from))
        }

        fn save(&self, db: &Path, name: &str, password: &SecretString) -> Result<(), String> {
            self.calls
                .borrow_mut()
                .push(format!("save {}", db.to_string_lossy()));
            if self.fail_save {
                return Err("disk full".into());
            }
            self.entries.borrow_mut().push((
                db.to_string_lossy().into_owned(),
                name.into(),
                password.expose_secret().to_string(),
            ));
            Ok(())
        }

        fn delete(&self, db: &Path, name: &str) -> Result<(), String> {
            self.calls
                .borrow_mut()
                .push(format!("delete {}", db.to_string_lossy()));
            if self.fail_delete {
                return Err("locked".into());
            }
            let db = db.to_string_lossy();
            self.entries
                .borrow_mut()
                .retain(|(d, n, _)| !(d == db.as_ref() && n == name));
            Ok(())
        }

        fn rename(&self, db: &Path, _old: &str, _new: &str) -> Result<(), String> {
            self.calls
                .borrow_mut()
                .push(format!("rename {}", db.to_string_lossy()));
            Ok(())
        }
    }

    fn run(fake: &Fake) -> Result<CopyOutcome, String> {
        copy_then_delete(
            fake,
            Path::new(OLD),
            Path::new(NEW),
            "A/db (ssh)",
            "B/db (ssh)",
        )
    }

    #[test]
    fn plan_renames_in_the_same_database_and_copies_across() {
        let (old, new) = (Path::new(OLD), Path::new(NEW));
        assert_eq!(kdbx_move_plan(old, old, false), KdbxMovePlan::Rename);
        assert_eq!(kdbx_move_plan(old, new, false), KdbxMovePlan::Copy);
    }

    #[test]
    fn plan_keeps_the_entry_when_a_read_only_database_is_involved() {
        let (old, new) = (Path::new(OLD), Path::new(NEW));
        assert_eq!(kdbx_move_plan(old, new, true), KdbxMovePlan::KeepOld);
        // Same database: the rename itself reports the read-only refusal.
        assert_eq!(kdbx_move_plan(old, old, true), KdbxMovePlan::Rename);
    }

    #[test]
    fn the_old_entry_goes_only_after_the_new_one_is_saved() {
        let fake = Fake::with(OLD, "A/db (ssh)", "pw");
        assert_eq!(run(&fake), Ok(CopyOutcome::Moved));
        assert_eq!(
            *fake.calls.borrow(),
            [
                format!("read {OLD}"),
                format!("read {NEW}"),
                format!("save {NEW}"),
                format!("delete {OLD}")
            ]
        );
        assert_eq!(fake.has(NEW, "B/db (ssh)").as_deref(), Some("pw"));
        assert_eq!(fake.has(OLD, "A/db (ssh)"), None);
    }

    #[test]
    fn a_failed_save_deletes_nothing() {
        let mut fake = Fake::with(OLD, "A/db (ssh)", "pw");
        fake.fail_save = true;
        assert_eq!(run(&fake), Err("disk full".to_string()));
        assert_eq!(fake.has(OLD, "A/db (ssh)").as_deref(), Some("pw"));
        assert!(!fake.calls.borrow().iter().any(|c| c.starts_with("delete")));
    }

    #[test]
    fn a_target_that_cannot_be_opened_is_not_written_and_keeps_the_old_entry() {
        let mut fake = Fake::with(OLD, "A/db (ssh)", "pw");
        fake.fail_read_on = Some(NEW);
        assert_eq!(run(&fake), Err("cannot unlock".to_string()));
        assert_eq!(fake.has(OLD, "A/db (ssh)").as_deref(), Some("pw"));
        assert!(!fake.calls.borrow().iter().any(|c| c.starts_with("save")));
    }

    #[test]
    fn the_same_password_already_in_the_new_database_lets_the_old_entry_go() {
        let fake = Fake::with(OLD, "A/db (ssh)", "pw");
        fake.entries
            .borrow_mut()
            .push((NEW.into(), "B/db (ssh)".into(), "pw".into()));
        assert_eq!(run(&fake), Ok(CopyOutcome::Moved));
        assert_eq!(fake.has(NEW, "B/db (ssh)").as_deref(), Some("pw"));
        assert_eq!(fake.has(OLD, "A/db (ssh)"), None);
        assert!(!fake.calls.borrow().iter().any(|c| c.starts_with("save")));
    }

    #[test]
    fn a_different_password_in_the_new_database_keeps_both_entries() {
        let fake = Fake::with(OLD, "A/db (ssh)", "old");
        fake.entries
            .borrow_mut()
            .push((NEW.into(), "B/db (ssh)".into(), "other".into()));
        assert_eq!(run(&fake), Ok(CopyOutcome::DifferentKept));
        assert_eq!(fake.has(NEW, "B/db (ssh)").as_deref(), Some("other"));
        assert_eq!(fake.has(OLD, "A/db (ssh)").as_deref(), Some("old"));
        assert!(!fake.calls.borrow().iter().any(|c| c.starts_with("delete")));
    }

    #[test]
    fn a_legacy_entry_in_the_target_is_not_the_entry_at_the_new_path() {
        // The real reader is exact; the fake models a database whose only
        // match is a legacy name, which an exact read does not see.
        let fake = Fake::with(OLD, "A/db (ssh)", "pw");
        fake.entries
            .borrow_mut()
            .push((NEW.into(), "B/db".into(), "someone else's".into()));
        assert_eq!(run(&fake), Ok(CopyOutcome::Moved));
        assert_eq!(fake.has(NEW, "B/db (ssh)").as_deref(), Some("pw"));
        assert_eq!(fake.has(NEW, "B/db").as_deref(), Some("someone else's"));
        assert_eq!(fake.has(OLD, "A/db (ssh)"), None);
    }

    #[test]
    fn an_entry_that_was_never_stored_moves_nothing() {
        let fake = Fake::default();
        assert_eq!(run(&fake), Ok(CopyOutcome::NothingToMove));
        assert_eq!(*fake.calls.borrow(), [format!("read {OLD}")]);
    }

    #[test]
    fn a_failed_delete_leaves_both_copies_and_says_so() {
        let mut fake = Fake::with(OLD, "A/db (ssh)", "pw");
        fake.fail_delete = true;
        assert_eq!(run(&fake), Ok(CopyOutcome::CopiedOldKept("locked".into())));
        assert_eq!(fake.has(NEW, "B/db (ssh)").as_deref(), Some("pw"));
        assert_eq!(fake.has(OLD, "A/db (ssh)").as_deref(), Some("pw"));
    }

    fn apply(fake: &Fake, to: &str, read_only: bool) -> Result<KdbxMoveReport, String> {
        apply_kdbx_move(
            fake,
            Path::new(OLD),
            Path::new(to),
            "A/db (ssh)",
            "B/db (ssh)",
            read_only,
        )
    }

    #[test]
    fn apply_copies_across_databases_and_deletes_only_after_the_save() {
        let fake = Fake::with(OLD, "A/db (ssh)", "pw");
        assert_eq!(apply(&fake, NEW, false), Ok(KdbxMoveReport::Moved));
        assert_eq!(fake.has(NEW, "B/db (ssh)").as_deref(), Some("pw"));
        assert_eq!(fake.has(OLD, "A/db (ssh)"), None);
    }

    #[test]
    fn apply_with_a_failed_save_keeps_the_old_entry() {
        let mut fake = Fake::with(OLD, "A/db (ssh)", "pw");
        fake.fail_save = true;
        assert!(apply(&fake, NEW, false).is_err());
        assert_eq!(fake.has(OLD, "A/db (ssh)").as_deref(), Some("pw"));
        assert!(!fake.calls.borrow().iter().any(|c| c.starts_with("delete")));
    }

    #[test]
    fn apply_to_a_read_only_database_touches_nothing() {
        let fake = Fake::with(OLD, "A/db (ssh)", "pw");
        assert_eq!(apply(&fake, NEW, true), Ok(KdbxMoveReport::ReadOnlyKept));
        assert!(fake.calls.borrow().is_empty());
        assert_eq!(fake.has(OLD, "A/db (ssh)").as_deref(), Some("pw"));
    }

    #[test]
    fn apply_renames_in_place_only_an_entry_that_exists() {
        let fake = Fake::with(OLD, "A/db (ssh)", "pw");
        assert_eq!(apply(&fake, OLD, false), Ok(KdbxMoveReport::Renamed));
        assert_eq!(
            *fake.calls.borrow(),
            [format!("read {OLD}"), format!("rename {OLD}")]
        );
        let empty = Fake::default();
        assert_eq!(apply(&empty, OLD, false), Ok(KdbxMoveReport::NothingToMove));
        assert!(!empty.calls.borrow().iter().any(|c| c.starts_with("rename")));
    }
}
