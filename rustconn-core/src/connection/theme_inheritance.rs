//! Terminal colour inheritance resolution (issue #649).
//!
//! A connection's terminal colours come from its own `theme_override`, then
//! from the nearest group up the parent chain that sets each colour, and
//! finally from the global terminal theme (the caller's base theme).
//!
//! The three colours (background, foreground, cursor) are resolved
//! independently: a connection that sets only a background still inherits the
//! group's foreground.
//!
//! Cycle detection via `HashSet<Uuid>` ensures termination even with
//! malformed `parent_id` chains.

use std::collections::HashSet;

use uuid::Uuid;

use crate::models::{Connection, ConnectionGroup, ConnectionThemeOverride};

/// Resolves the effective terminal colour override for a connection.
///
/// Returns `None` when neither the connection nor any group in its chain sets
/// a colour, so the global theme applies unchanged.
#[must_use]
pub fn resolve_theme_override(
    connection: &Connection,
    groups: &[ConnectionGroup],
) -> Option<ConnectionThemeOverride> {
    resolve_theme_override_with(connection, |id| groups.iter().find(|g| g.id == id))
}

/// [`resolve_theme_override`] with groups looked up by id, so a caller that
/// keeps them in a map does not copy them into a slice for every tab.
#[must_use]
pub fn resolve_theme_override_with<'a>(
    connection: &Connection,
    group: impl Fn(Uuid) -> Option<&'a ConnectionGroup>,
) -> Option<ConnectionThemeOverride> {
    let mut resolved = connection
        .theme_override
        .clone()
        .unwrap_or(ConnectionThemeOverride {
            background: None,
            foreground: None,
            cursor: None,
        });

    for group in group_chain(connection.group_id, group) {
        if let Some(theme) = &group.theme_override {
            if resolved.background.is_none() {
                resolved.background.clone_from(&theme.background);
            }
            if resolved.foreground.is_none() {
                resolved.foreground.clone_from(&theme.foreground);
            }
            if resolved.cursor.is_none() {
                resolved.cursor.clone_from(&theme.cursor);
            }
        }
    }

    (!resolved.is_empty()).then_some(resolved)
}

/// The nearest group, from `group_id` up, that sets at least one terminal
/// colour: the group a connection there takes its colours from first.
///
/// `None` when no group in the chain sets one.
#[must_use]
pub fn theme_source_group<'a>(
    group_id: Option<Uuid>,
    group: impl Fn(Uuid) -> Option<&'a ConnectionGroup>,
) -> Option<&'a ConnectionGroup> {
    group_chain(group_id, group).find(|g| g.theme_override.as_ref().is_some_and(|t| !t.is_empty()))
}

/// Walks from `start` up the parent chain, stopping at a missing group or at
/// the first group seen twice (a malformed cycle of `parent_id`s).
fn group_chain<'a>(
    start: Option<Uuid>,
    group: impl Fn(Uuid) -> Option<&'a ConnectionGroup>,
) -> impl Iterator<Item = &'a ConnectionGroup> {
    let mut visited = HashSet::new();
    let mut current = start;
    std::iter::from_fn(move || {
        let gid = current?;
        if !visited.insert(gid) {
            return None;
        }
        let found = group(gid)?;
        current = found.parent_id;
        Some(found)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::ProtocolConfig;

    fn theme(bg: Option<&str>, fg: Option<&str>) -> ConnectionThemeOverride {
        ConnectionThemeOverride {
            background: bg.map(str::to_owned),
            foreground: fg.map(str::to_owned),
            cursor: None,
        }
    }

    fn conn_in(group: Option<uuid::Uuid>) -> Connection {
        let mut c = Connection::new(
            "c".into(),
            "h".into(),
            22,
            ProtocolConfig::Ssh(crate::models::SshConfig::default()),
        );
        c.group_id = group;
        c
    }

    #[test]
    fn connection_theme_wins_over_group() {
        let mut g = ConnectionGroup::new("g".into());
        g.theme_override = Some(theme(Some("#111111"), None));
        let mut c = conn_in(Some(g.id));
        c.theme_override = Some(theme(Some("#222222"), None));
        let r = resolve_theme_override(&c, &[g]).unwrap();
        assert_eq!(r.background.as_deref(), Some("#222222"));
    }

    #[test]
    fn nearest_group_wins_over_parent() {
        let mut parent = ConnectionGroup::new("p".into());
        parent.theme_override = Some(theme(Some("#111111"), None));
        let mut child = ConnectionGroup::with_parent("c".into(), parent.id);
        child.theme_override = Some(theme(Some("#222222"), None));
        let c = conn_in(Some(child.id));
        let r = resolve_theme_override(&c, &[parent, child]).unwrap();
        assert_eq!(r.background.as_deref(), Some("#222222"));
    }

    #[test]
    fn parent_group_theme_inherited_through_unthemed_subgroup() {
        let mut parent = ConnectionGroup::new("p".into());
        parent.theme_override = Some(theme(Some("#111111"), Some("#eeeeee")));
        let child = ConnectionGroup::with_parent("c".into(), parent.id);
        let c = conn_in(Some(child.id));
        let r = resolve_theme_override(&c, &[parent, child]).unwrap();
        assert_eq!(r.background.as_deref(), Some("#111111"));
        assert_eq!(r.foreground.as_deref(), Some("#eeeeee"));
    }

    #[test]
    fn colours_resolve_independently() {
        let mut g = ConnectionGroup::new("g".into());
        g.theme_override = Some(theme(Some("#111111"), Some("#eeeeee")));
        let mut c = conn_in(Some(g.id));
        c.theme_override = Some(theme(Some("#222222"), None));
        let r = resolve_theme_override(&c, &[g]).unwrap();
        assert_eq!(r.background.as_deref(), Some("#222222"));
        assert_eq!(r.foreground.as_deref(), Some("#eeeeee"));
    }

    #[test]
    fn nothing_set_means_global_theme() {
        let g = ConnectionGroup::new("g".into());
        let c = conn_in(Some(g.id));
        assert!(resolve_theme_override(&c, &[g]).is_none());
        assert!(resolve_theme_override(&conn_in(None), &[]).is_none());
    }

    #[test]
    fn theme_source_is_the_nearest_group_that_sets_a_colour() {
        let mut parent = ConnectionGroup::new("p".into());
        parent.theme_override = Some(theme(Some("#111111"), None));
        let mut child = ConnectionGroup::with_parent("c".into(), parent.id);
        child.theme_override = Some(theme(None, None));
        let groups = [parent.clone(), child.clone()];
        let lookup = |id| groups.iter().find(|g: &&ConnectionGroup| g.id == id);
        let source = theme_source_group(Some(child.id), lookup).map(|g| g.id);
        assert_eq!(source, Some(parent.id));
        assert!(theme_source_group(None, lookup).is_none());
    }

    #[test]
    fn theme_source_cycle_without_a_theme_terminates() {
        let mut a = ConnectionGroup::new("a".into());
        let b = ConnectionGroup::with_parent("b".into(), a.id);
        a.parent_id = Some(b.id);
        let groups = [a.clone(), b];
        let lookup = |id| groups.iter().find(|g: &&ConnectionGroup| g.id == id);
        assert!(theme_source_group(Some(a.id), lookup).is_none());
    }

    #[test]
    fn group_cycle_terminates() {
        let mut a = ConnectionGroup::new("a".into());
        let mut b = ConnectionGroup::with_parent("b".into(), a.id);
        a.parent_id = Some(b.id);
        b.theme_override = Some(theme(Some("#333333"), None));
        let c = conn_in(Some(a.id));
        let r = resolve_theme_override(&c, &[a, b]).unwrap();
        assert_eq!(r.background.as_deref(), Some("#333333"));
    }

    #[test]
    fn group_theme_round_trips_and_old_file_loads() {
        let mut g = ConnectionGroup::new("g".into());
        let plain = serde_json::to_value(&g).unwrap();
        assert!(plain.get("theme_override").is_none());
        let restored: ConnectionGroup = serde_json::from_value(plain).unwrap();
        assert!(restored.theme_override.is_none());
        g.theme_override = Some(theme(Some("#111111"), None));
        let back: ConnectionGroup =
            serde_json::from_str(&serde_json::to_string(&g).unwrap()).unwrap();
        assert_eq!(back.theme_override, g.theme_override);
    }
}
