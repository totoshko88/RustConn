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

        fn rename(&self, _db: &Path, _old: &str, _new: &str) -> Result<(), String> {
            Err("not used by these tests".into())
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
}
