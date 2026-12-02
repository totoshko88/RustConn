//! Sidebar ordering without GTK.
//!
//! Decides which groups and connections appear in the sidebar tree and in what
//! order. `sorting::rebuild_sidebar_sorted` turns the result into rows.
//!
//! Only the connections and groups that can be reached from a root group, plus
//! the ungrouped connections, are returned. A group whose parent no longer
//! exists and a connection whose group no longer exists are never visited, so
//! they stay out of the sidebar.
//!
//! The tests keep the earlier one-scan-per-group version (`scan`) as the
//! reference and compare it with the indexed one on the same input.

use std::collections::HashMap;

use rustconn_core::models::{Connection, ConnectionGroup};
use uuid::Uuid;

/// A group with its ordered child groups and connections.
pub(super) struct GroupNode<G, C> {
    pub group: G,
    /// Child groups, shown before the connections.
    pub groups: Vec<Self>,
    pub conns: Vec<C>,
}

/// The ordered sidebar tree: Favorites, root groups, then ungrouped connections.
pub(super) struct TreeOrder<G, C> {
    /// Every pinned connection, wherever it lives, ordered by `pin_order`.
    pub favorites: Vec<C>,
    pub roots: Vec<GroupNode<G, C>>,
    pub ungrouped: Vec<C>,
}

/// Orders the tree with one index over the groups and one over the connections.
///
/// `sort_order` first, then the lowercase name,
/// ties in input order, and anything not reachable from a root group left out.
/// Nothing is cloned; the result borrows from the input slices.
pub(super) fn order_by_index<'a>(
    groups: &[&'a ConnectionGroup],
    conns: &[&'a Connection],
) -> TreeOrder<&'a ConnectionGroup, &'a Connection> {
    fn node<'a>(
        group: &'a ConnectionGroup,
        groups_by_parent: &mut HashMap<Option<Uuid>, Vec<&'a ConnectionGroup>>,
        conns_by_group: &mut HashMap<Option<Uuid>, Vec<&'a Connection>>,
    ) -> GroupNode<&'a ConnectionGroup, &'a Connection> {
        // Removing the bucket keeps each group visited once and needs no clone.
        let mut child_groups = groups_by_parent.remove(&Some(group.id)).unwrap_or_default();
        child_groups.sort_by_cached_key(|g| (g.sort_order, g.name.to_lowercase()));
        let mut connections = conns_by_group.remove(&Some(group.id)).unwrap_or_default();
        connections.sort_by_cached_key(|c| (c.sort_order, c.name.to_lowercase()));
        GroupNode {
            group,
            groups: child_groups
                .into_iter()
                .map(|g| node(g, groups_by_parent, conns_by_group))
                .collect(),
            conns: connections,
        }
    }

    let mut groups_by_parent: HashMap<Option<Uuid>, Vec<&ConnectionGroup>> = HashMap::new();
    for g in groups {
        groups_by_parent.entry(g.parent_id).or_default().push(g);
    }
    let mut conns_by_group: HashMap<Option<Uuid>, Vec<&Connection>> = HashMap::new();
    for c in conns {
        conns_by_group.entry(c.group_id).or_default().push(c);
    }

    let mut root_groups = groups_by_parent.remove(&None).unwrap_or_default();
    root_groups.sort_by_cached_key(|g| (g.sort_order, g.name.to_lowercase()));
    let mut ungrouped = conns_by_group.remove(&None).unwrap_or_default();
    ungrouped.sort_by_cached_key(|c| (c.sort_order, c.name.to_lowercase()));
    let mut favorites: Vec<&Connection> = conns.iter().filter(|c| c.is_pinned).copied().collect();
    favorites.sort_by_cached_key(|c| (c.pin_order, c.name.to_lowercase()));

    TreeOrder {
        favorites,
        roots: root_groups
            .into_iter()
            .map(|g| node(g, &mut groups_by_parent, &mut conns_by_group))
            .collect(),
        ungrouped,
    }
}

#[cfg(test)]
mod scan {
    use std::cmp::Ordering;

    use rustconn_core::models::{Connection, ConnectionGroup};

    use super::{GroupNode, TreeOrder};

    /// The reference ordering, kept to check the indexed one against.
    fn group_order(a: &ConnectionGroup, b: &ConnectionGroup) -> Ordering {
        match a.sort_order.cmp(&b.sort_order) {
            Ordering::Equal => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
            other => other,
        }
    }

    fn connection_order(a: &Connection, b: &Connection) -> Ordering {
        match a.sort_order.cmp(&b.sort_order) {
            Ordering::Equal => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
            other => other,
        }
    }

    fn pin_order(a: &Connection, b: &Connection) -> Ordering {
        match a.pin_order.cmp(&b.pin_order) {
            Ordering::Equal => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
            other => other,
        }
    }

    /// Orders the tree by scanning every group and connection once per group.
    ///
    /// `sort_order` first, then the lowercase name; ties keep the order of the
    /// input slices. This is the algorithm the sidebar used before the index was
    /// added, and it clones what it returns.
    // ponytail: O(groups x (groups + connections)) scans; fine below a few hundred groups
    pub(super) fn order_by_scan(
        groups: &[&ConnectionGroup],
        conns: &[&Connection],
    ) -> TreeOrder<ConnectionGroup, Connection> {
        fn children(
            groups: &[&ConnectionGroup],
            conns: &[&Connection],
            group: &ConnectionGroup,
        ) -> GroupNode<ConnectionGroup, Connection> {
            let mut child_groups: Vec<ConnectionGroup> = groups
                .iter()
                .filter(|g| g.parent_id == Some(group.id))
                .map(|g| (*g).clone())
                .collect();
            child_groups.sort_by(group_order);
            let mut connections: Vec<Connection> = conns
                .iter()
                .filter(|c| c.group_id == Some(group.id))
                .map(|c| (*c).clone())
                .collect();
            connections.sort_by(connection_order);
            GroupNode {
                group: group.clone(),
                groups: child_groups
                    .iter()
                    .map(|g| children(groups, conns, g))
                    .collect(),
                conns: connections,
            }
        }

        let mut root_groups: Vec<ConnectionGroup> = groups
            .iter()
            .filter(|g| g.parent_id.is_none())
            .map(|g| (*g).clone())
            .collect();
        root_groups.sort_by(group_order);

        let mut ungrouped: Vec<Connection> = conns
            .iter()
            .filter(|c| c.group_id.is_none())
            .map(|c| (*c).clone())
            .collect();
        ungrouped.sort_by(connection_order);

        let mut favorites: Vec<Connection> = conns
            .iter()
            .filter(|c| c.is_pinned)
            .map(|c| (*c).clone())
            .collect();
        favorites.sort_by(pin_order);

        TreeOrder {
            favorites,
            roots: root_groups
                .iter()
                .map(|g| children(groups, conns, g))
                .collect(),
            ungrouped,
        }
    }
}

#[cfg(test)]
pub(super) mod fixture {
    //! A tree that exercises every ordering rule, shared by the ordering tests.

    use std::collections::HashMap;

    use rustconn_core::models::{Connection, ConnectionGroup};
    use uuid::Uuid;

    /// Groups and connections plus a unique label for each id.
    pub struct Fixture {
        pub groups: Vec<ConnectionGroup>,
        pub conns: Vec<Connection>,
        pub labels: HashMap<Uuid, &'static str>,
    }

    impl Fixture {
        fn group(
            &mut self,
            label: &'static str,
            name: &str,
            sort_order: i32,
            parent: Option<Uuid>,
        ) -> Uuid {
            let mut g = ConnectionGroup::new(name.to_string());
            g.sort_order = sort_order;
            g.parent_id = parent;
            let id = g.id;
            self.labels.insert(id, label);
            self.groups.push(g);
            id
        }

        fn conn(
            &mut self,
            label: &'static str,
            name: &str,
            sort_order: i32,
            group: Option<Uuid>,
            pin: Option<i32>,
        ) {
            let mut c = Connection::new_ssh(name.to_string(), "host".to_string(), 22);
            c.sort_order = sort_order;
            c.group_id = group;
            if let Some(p) = pin {
                c.is_pinned = true;
                c.pin_order = p;
            }
            self.labels.insert(c.id, label);
            self.conns.push(c);
        }
    }

    /// The fixture, built in a fixed slice order so that ties are repeatable.
    pub fn build() -> Fixture {
        let mut f = Fixture {
            groups: Vec::new(),
            conns: Vec::new(),
            labels: HashMap::new(),
        };
        // Root groups: different sort_order, equal sort_order with different
        // names, names that differ only in case, and non-ASCII lowercase.
        let _ = f.group("R-beta", "Beta", 1, None);
        let _ = f.group("R-alpha-lower", "alpha", 1, None);
        let _ = f.group("R-alpha-upper", "Alpha", 1, None);
        let _ = f.group("R-first", "zeta", 0, None);
        let _ = f.group("R-umlaut", "Ärger", 1, None);
        let _ = f.group("R-zebra", "zebra", 1, None);
        let _ = f.group("R-empty", "Empty", 2, None);
        // Three levels, with groups before connections.
        let prod = f.group("R-prod", "Prod", 3, None);
        let eu = f.group("G-eu", "EU", 0, Some(prod));
        let de = f.group("G-de", "DE", 0, Some(eu));
        let us = f.group("G-us", "US", 0, Some(prod));
        f.conn("C-prod-b", "b-prod", 0, Some(prod), None);
        f.conn("C-prod-a", "a-prod", 0, Some(prod), None);
        f.conn("C-eu-1", "eu1", 0, Some(eu), None);
        f.conn("C-de-pinned", "de-pinned", 0, Some(de), Some(0));
        f.conn("C-de-plain", "de-plain", 0, Some(de), None);
        // Reversed names against ascending sort_order, and the reverse.
        let rev = f.group("R-rev", "Reversed", 4, None);
        f.conn("C-rev-c", "c", 1, Some(rev), None);
        f.conn("C-rev-b", "b", 2, Some(rev), None);
        f.conn("C-rev-a", "a", 3, Some(rev), None);
        let rev2 = f.group("G-rev2", "Ascending", 0, Some(rev));
        f.conn("C-rev2-c", "c", 3, Some(rev2), None);
        f.conn("C-rev2-b", "b", 2, Some(rev2), None);
        f.conn("C-rev2-a", "a", 1, Some(rev2), None);
        let _ = us;
        // Ungrouped, with equal sort_order, case-only names and two pins that
        // share a pin_order (the name decides).
        f.conn("U-server-b", "Server", 0, None, None);
        f.conn("U-server-a", "server", 0, None, None);
        f.conn("U-zed", "zed", 0, None, Some(1));
        f.conn("U-ant", "Ant", 0, None, Some(1));
        f.conn("U-first", "zzz", -1, None, None);
        // Grouped pinned connections, one with an equal pin_order.
        f.conn("C-umlaut-pin", "Ärger-pin", 0, Some(prod), Some(1));
        // Orphans: no group, no parent. Neither may appear.
        let missing = Uuid::new_v4();
        let _ = f.group("G-orphan", "Orphan", 0, Some(missing));
        f.conn("C-orphan", "orphaned", 0, Some(missing), None);
        f
    }

    impl Fixture {
        /// The input slices in the order they are stored.
        pub fn refs(&self) -> (Vec<&ConnectionGroup>, Vec<&Connection>) {
            (self.groups.iter().collect(), self.conns.iter().collect())
        }
    }
}

#[cfg(test)]
mod tests {
    use std::borrow::Borrow;

    use super::fixture::{Fixture, build};
    use super::scan::order_by_scan;
    use super::*;

    /// One line per group or connection, indented by depth.
    pub(super) fn outline<G: Borrow<ConnectionGroup>, C: Borrow<Connection>>(
        f: &Fixture,
        order: &TreeOrder<G, C>,
    ) -> Vec<String> {
        fn walk<G: Borrow<ConnectionGroup>, C: Borrow<Connection>>(
            f: &Fixture,
            node: &GroupNode<G, C>,
            depth: usize,
            out: &mut Vec<String>,
        ) {
            let pad = "  ".repeat(depth);
            out.push(format!("{pad}{}", f.labels[&node.group.borrow().id]));
            for g in &node.groups {
                walk(f, g, depth + 1, out);
            }
            for c in &node.conns {
                out.push(format!("{pad}  {}", f.labels[&c.borrow().id]));
            }
        }
        let mut out = vec!["favorites".to_string()];
        out.extend(
            order
                .favorites
                .iter()
                .map(|c| format!("  {}", f.labels[&c.borrow().id])),
        );
        out.push("roots".to_string());
        for r in &order.roots {
            walk(f, r, 1, &mut out);
        }
        out.push("ungrouped".to_string());
        out.extend(
            order
                .ungrouped
                .iter()
                .map(|c| format!("  {}", f.labels[&c.borrow().id])),
        );
        out
    }

    #[test]
    fn the_scan_orders_the_fixture() {
        let f = build();
        let (groups, conns) = f.refs();
        let got = outline(&f, &order_by_scan(&groups, &conns));
        let want = [
            "favorites",
            "  C-de-pinned",
            // pin_order 1 for all three: the lowercase name decides, and "ä" sorts after "z"
            "  U-ant",
            "  U-zed",
            "  C-umlaut-pin",
            "roots",
            "  R-first",
            // sort_order 1: lowercase names alpha = alpha (input order), beta, zebra, ärger
            "  R-alpha-lower",
            "  R-alpha-upper",
            "  R-beta",
            "  R-zebra",
            "  R-umlaut",
            "  R-empty",
            "  R-prod",
            "    G-eu",
            "      G-de",
            "        C-de-pinned",
            "        C-de-plain",
            "      C-eu-1",
            "    G-us",
            "    C-prod-a",
            "    C-prod-b",
            "    C-umlaut-pin",
            "  R-rev",
            "    G-rev2",
            "      C-rev2-a",
            "      C-rev2-b",
            "      C-rev2-c",
            "    C-rev-c",
            "    C-rev-b",
            "    C-rev-a",
            "ungrouped",
            "  U-first",
            "  U-ant",
            "  U-server-b",
            "  U-server-a",
            "  U-zed",
        ];
        assert_eq!(got, want);
    }

    /// Old and new orders computed live over the same slices, as id outlines.
    fn same_order(f: &Fixture, groups: &[&ConnectionGroup], conns: &[&Connection]) {
        let old = outline(f, &order_by_scan(groups, conns));
        let new = outline(f, &order_by_index(groups, conns));
        assert_eq!(old, new);
    }

    /// Deterministic shuffle (xorshift), so a failure repeats.
    fn shuffle<T>(items: &mut [T], mut seed: u64) {
        for i in (1..items.len()).rev() {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            items.swap(i, (seed % (i as u64 + 1)) as usize);
        }
    }

    #[test]
    fn the_index_orders_the_fixture_like_the_scan() {
        let f = build();
        let (groups, conns) = f.refs();
        same_order(&f, &groups, &conns);
        let want = outline(&f, &order_by_scan(&groups, &conns));
        assert_eq!(outline(&f, &order_by_index(&groups, &conns)), want);
    }

    /// Exact ties (equal sort_order and equal lowercase name) keep the input
    /// order in both, so the two agree for every input order, which is what
    /// `HashMap` iteration in the real state hands them.
    #[test]
    fn ties_follow_input_order_in_both() {
        let f = build();
        for seed in 1..=64u64 {
            let (mut groups, mut conns) = f.refs();
            shuffle(&mut groups, seed);
            shuffle(&mut conns, seed.wrapping_mul(7919));
            same_order(&f, &groups, &conns);
        }
        let (mut groups, mut conns) = f.refs();
        groups.reverse();
        conns.reverse();
        same_order(&f, &groups, &conns);
    }

    fn as_refs(
        n: &GroupNode<ConnectionGroup, Connection>,
    ) -> GroupNode<&ConnectionGroup, &Connection> {
        GroupNode {
            group: &n.group,
            groups: n.groups.iter().map(as_refs).collect(),
            conns: n.conns.iter().collect(),
        }
    }

    #[test]
    fn a_large_random_tree_orders_alike() {
        // Many equal sort_order values and a small name pool force ties.
        let mut f = Fixture {
            groups: Vec::new(),
            conns: Vec::new(),
            labels: std::collections::HashMap::new(),
        };
        let names = ["alpha", "Alpha", "beta", "Ärger", "zebra", "a", "B"];
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for i in 0..300usize {
            let mut g = ConnectionGroup::new(names[next() as usize % names.len()].to_string());
            g.sort_order = (next() % 3) as i32;
            if i > 0 && next() % 5 != 0 {
                g.parent_id = Some(f.groups[next() as usize % i].id);
            }
            f.labels.insert(g.id, "g");
            f.groups.push(g);
        }
        for _ in 0..3000usize {
            let mut c = Connection::new_ssh(
                names[next() as usize % names.len()].to_string(),
                "h".to_string(),
                22,
            );
            c.sort_order = (next() % 3) as i32;
            if next() % 7 != 0 {
                c.group_id = Some(f.groups[next() as usize % f.groups.len()].id);
            }
            if next() % 11 == 0 {
                c.is_pinned = true;
                c.pin_order = (next() % 3) as i32;
            }
            f.labels.insert(c.id, "c");
            f.conns.push(c);
        }
        let (groups, conns) = f.refs();
        // Labels are not unique here, so compare by id.
        let ids = |o: &TreeOrder<&ConnectionGroup, &Connection>| -> Vec<Uuid> {
            fn walk(n: &GroupNode<&ConnectionGroup, &Connection>, out: &mut Vec<Uuid>) {
                out.push(n.group.id);
                n.groups.iter().for_each(|g| walk(g, out));
                out.extend(n.conns.iter().map(|c| c.id));
            }
            let mut out: Vec<Uuid> = o.favorites.iter().map(|c| c.id).collect();
            o.roots.iter().for_each(|r| walk(r, &mut out));
            out.extend(o.ungrouped.iter().map(|c| c.id));
            out
        };
        let old = order_by_scan(&groups, &conns);
        let old_refs = TreeOrder {
            favorites: old.favorites.iter().collect(),
            roots: old.roots.iter().map(as_refs).collect(),
            ungrouped: old.ungrouped.iter().collect(),
        };
        assert_eq!(ids(&old_refs), ids(&order_by_index(&groups, &conns)));
    }

    #[test]
    fn orphans_stay_out() {
        let f = build();
        let (groups, conns) = f.refs();
        let got = outline(&f, &order_by_scan(&groups, &conns));
        assert!(
            !got.iter()
                .any(|l| l.contains("orphan") || l.contains("G-orphan"))
        );
    }
}
