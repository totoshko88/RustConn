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
    let mut resolved = connection
        .theme_override
        .clone()
        .unwrap_or(ConnectionThemeOverride {
            background: None,
            foreground: None,
            cursor: None,
        });

    let mut visited = HashSet::new();
    let mut current = connection.group_id;
    while let Some(gid) = current {
        if !visited.insert(gid) {
            break; // Cycle detected
        }
        let Some(group) = groups.iter().find(|g| g.id == gid) else {
            break;
        };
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
        current = group.parent_id;
    }

    (!resolved.is_empty()).then_some(resolved)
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
