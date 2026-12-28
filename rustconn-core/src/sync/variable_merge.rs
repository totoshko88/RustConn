//! Global variables in Simple Sync.
//!
//! A variable has no id of its own: its name stands in for one, through
//! [`Mergeable::merge_id`]. One that was never edited since `updated_at` exists has
//! no date either, and neither has one that a version before 0.31 wrote to the
//! shared file. Such a copy loses to any deletion and never decides whose value is
//! the current one.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use uuid::Uuid;

use super::tombstone::{SyncEntityType, Tombstone};
use crate::config::merge::Mergeable;
use crate::variables::Variable;

/// How many variables [`merge_shared_variables`] changed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VariableChanges {
    /// Added from the shared file.
    pub created: usize,
    /// Replaced by a newer version.
    pub updated: usize,
    /// Removed because another device deleted them.
    pub deleted: usize,
}

impl VariableChanges {
    /// The number of changes of any kind.
    #[must_use]
    pub const fn total(self) -> usize {
        self.created + self.updated + self.deleted
    }
}

/// Dates the variables of `after` that the user created or changed.
///
/// `before` is the list the user started from. A variable that is the same in both
/// keeps the date it had, or stays without one. For the user's own edits only: a
/// variable that arrives by a sync brings its date along.
pub fn stamp_edited_variables(before: &[Variable], after: &mut [Variable]) {
    let now = Utc::now();
    for variable in after {
        let old = before.iter().find(|old| old.name == variable.name);
        variable.updated_at = old.and_then(|old| old.updated_at);
        if old != Some(&*variable) {
            variable.updated_at = Some(now);
        }
    }
}

/// The ids of the variables that `before` shares and `after` no longer does: those
/// deleted, renamed or made secret. Each needs a [`Tombstone`].
#[must_use]
pub fn unshared_variable_ids(before: &[Variable], after: &[Variable]) -> Vec<Uuid> {
    before
        .iter()
        .filter(|old| !old.is_secret && !after.iter().any(|v| !v.is_secret && v.name == old.name))
        .map(Mergeable::merge_id)
        .collect()
}

/// Merges the variables of the shared file into `local`.
///
/// - A variable deleted after its last edit goes, or is not added. One without a
///   date counts as older than any deletion.
/// - Of two versions the newer one stays, if both have a date. Otherwise `local`
///   keeps its own.
/// - A secret variable of `local` is never touched, and none is taken from `remote`.
#[must_use]
pub fn merge_shared_variables(
    local: &[Variable],
    remote: &[Variable],
    tombstones: &[Tombstone],
) -> (Vec<Variable>, VariableChanges) {
    let mut deleted_at: HashMap<Uuid, DateTime<Utc>> = HashMap::new();
    for tombstone in tombstones {
        if tombstone.entity_type == SyncEntityType::Variable {
            let latest = deleted_at
                .entry(tombstone.id)
                .or_insert(tombstone.deleted_at);
            *latest = tombstone.deleted_at.max(*latest);
        }
    }
    let is_deleted = |v: &Variable| {
        deleted_at
            .get(&v.merge_id())
            .is_some_and(|at| *at > v.merge_stamp())
    };
    let shared: Vec<&Variable> = remote
        .iter()
        .filter(|v| !v.is_secret && !is_deleted(v))
        .collect();

    let mut changes = VariableChanges::default();
    let mut merged: Vec<Variable> = Vec::with_capacity(local.len());
    for own in local {
        if own.is_secret {
            merged.push(own.clone());
            continue;
        }
        let theirs = shared.iter().find(|v| v.name == own.name);
        let deleted = is_deleted(own);
        match theirs {
            // Deleted and created again elsewhere, or edited there later.
            Some(theirs) if deleted || is_newer(theirs, own) => {
                changes.updated += 1;
                merged.push((*theirs).clone());
            }
            _ if deleted => changes.deleted += 1,
            _ => merged.push(own.clone()),
        }
    }
    for theirs in shared {
        if !merged.iter().any(|v| v.name == theirs.name) {
            changes.created += 1;
            merged.push(theirs.clone());
        }
    }
    (merged, changes)
}

/// Whether `a` was edited after `b`, which only two dates can tell.
fn is_newer(a: &Variable, b: &Variable) -> bool {
    a.updated_at.zip(b.updated_at).is_some_and(|(a, b)| a > b)
}

#[cfg(test)]
mod tests {
    use chrono::Duration;

    use super::*;

    /// A variable whose last edit was `edited` hours after a fixed time; without a
    /// date if `None`.
    fn var(name: &str, value: &str, edited: Option<i64>) -> Variable {
        let mut variable = Variable::new(name, value);
        variable.updated_at = edited.map(hour);
        variable
    }

    fn secret(name: &str) -> Variable {
        var(name, "", None).with_secret(true)
    }

    fn hour(hours: i64) -> DateTime<Utc> {
        DateTime::UNIX_EPOCH + Duration::days(20_000) + Duration::hours(hours)
    }

    fn deleted(name: &str, hours: i64) -> Tombstone {
        let id = Variable::new(name, "").merge_id();
        Tombstone::with_deleted_at(SyncEntityType::Variable, id, hour(hours))
    }

    fn changes(created: usize, updated: usize, deleted: usize) -> VariableChanges {
        VariableChanges {
            created,
            updated,
            deleted,
        }
    }

    #[test]
    fn the_newer_value_wins_only_if_both_have_a_date() {
        for (own, theirs, winner) in [
            (Some(1), Some(2), "theirs"),
            (Some(2), Some(1), "own"),
            (Some(1), Some(1), "own"),
            (Some(1), None, "own"),
            (None, Some(2), "own"),
            (None, None, "own"),
        ] {
            let local = [var("v", "own", own)];
            let remote = [var("v", "theirs", theirs)];
            let (merged, count) = merge_shared_variables(&local, &remote, &[]);
            let expected = if winner == "own" { &local } else { &remote };
            assert_eq!(merged, expected, "{own:?} against {theirs:?}");
            assert_eq!(count, changes(0, usize::from(winner == "theirs"), 0));
        }
    }

    #[test]
    fn a_deletion_takes_what_was_not_edited_since() {
        let tombstones = [deleted("v", 5)];
        for (edited, kept) in [
            (None, false),
            (Some(4), false),
            (Some(5), true),
            (Some(6), true),
        ] {
            let copy = [var("v", "x", edited)];
            let kept_copy: &[Variable] = if kept { &copy } else { &[] };

            let (merged, count) = merge_shared_variables(&copy, &[], &tombstones);
            assert_eq!(merged, kept_copy, "ours, {edited:?}");
            assert_eq!(count, changes(0, 0, usize::from(!kept)));

            // The file still has it, as after an export by RustConn 0.30.
            let (merged, count) = merge_shared_variables(&[], &copy, &tombstones);
            assert_eq!(merged, kept_copy, "theirs, {edited:?}");
            assert_eq!(count, changes(usize::from(kept), 0, 0));
        }
        // The latest of several deletions counts, and only one of a variable.
        let twice = [deleted("v", 1), deleted("v", 5), deleted("v", 2)];
        let (merged, _) = merge_shared_variables(&[var("v", "x", Some(4))], &[], &twice);
        assert!(merged.is_empty());
        let mut group = deleted("v", 5);
        group.entity_type = SyncEntityType::Group;
        let (merged, _) = merge_shared_variables(&[var("v", "x", None)], &[], &[group]);
        assert_eq!(merged.len(), 1);
    }

    /// Deleted and created again elsewhere: replaced here, not reported as deleted.
    #[test]
    fn a_variable_created_again_replaces_the_deleted_one() {
        let again = [var("v", "new", Some(6))];
        for old in [None, Some(1)] {
            let local = [var("v", "old", old), var("w", "", None)];
            let (merged, count) = merge_shared_variables(&local, &again, &[deleted("v", 5)]);
            assert_eq!(merged, [again[0].clone(), local[1].clone()]);
            assert_eq!(count, changes(0, 1, 0));
        }
    }

    #[test]
    fn a_secret_variable_is_neither_deleted_replaced_nor_taken() {
        let local = [secret("mine")];
        let remote = [
            var("mine", "plain", Some(9)),
            var("theirs", "x", Some(9)).with_secret(true),
        ];
        let tombstones = [deleted("mine", 5)];
        let (merged, count) = merge_shared_variables(&local, &remote, &tombstones);
        assert_eq!(merged, local);
        assert_eq!(count, changes(0, 0, 0));
    }

    /// The dialog builds every row anew: only the ones that differ get a new date.
    #[test]
    fn only_an_edited_variable_gets_a_new_date() {
        let before = [
            var("same", "1", Some(1)),
            var("undated", "1", None),
            var("value", "1", Some(1)),
            var("secret", "", Some(1)).with_secret(true),
            var("old name", "1", Some(1)),
        ];
        let mut after = [
            var("same", "1", None),
            var("undated", "1", None),
            var("value", "2", None),
            var("secret", "", None),
            var("new name", "1", None),
        ];
        stamp_edited_variables(&before, &mut after);
        assert_eq!(after[0], before[0]);
        assert_eq!(after[1], before[1]);
        for edited in &after[2..] {
            assert!(edited.updated_at > Some(hour(1)), "{}", edited.name);
        }
    }

    #[test]
    fn a_tombstone_is_due_for_what_is_no_longer_shared() {
        let before = [
            var("kept", "1", None),
            var("deleted", "1", None),
            var("renamed", "1", None),
            var("made secret", "1", None),
            secret("deleted secret"),
            secret("made plain"),
        ];
        let after = [
            var("kept", "2", None),
            var("new name", "1", None),
            secret("made secret"),
            var("made plain", "1", None),
        ];
        let ids =
            ["deleted", "renamed", "made secret"].map(|name| Variable::new(name, "").merge_id());
        assert_eq!(unshared_variable_ids(&before, &after), ids);
    }

    #[test]
    fn a_file_of_an_older_version_has_no_dates() {
        let json = r#"{"name":"v","value":"1","is_secret":false,"description":null}"#;
        let old: Variable = serde_json::from_str(json).unwrap();
        assert_eq!(old.updated_at, None);
        assert_eq!(old.merge_stamp(), DateTime::UNIX_EPOCH);
        assert_eq!(serde_json::to_string(&old).unwrap(), json);

        let dated = var("v", "1", Some(3));
        assert_eq!(dated.merge_stamp(), hour(3));
        let json = serde_json::to_string(&dated).unwrap();
        assert_eq!(serde_json::from_str::<Variable>(&json).unwrap(), dated);
    }
}
