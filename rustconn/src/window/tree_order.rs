//! Sidebar ordering without GTK.
//!
//! Decides which groups and connections appear in the sidebar tree and in what
//! order. `sorting::rebuild_sidebar_sorted` turns the result into rows.
//!
//! Every group and connection is returned, each exactly once (a pinned
//! connection also in Favorites). What a merge or a hand edit left without a
//! place shows at the top level instead of disappearing: a group whose parent
//! no longer exists is a root group, a connection whose group no longer exists
//! is ungrouped, and a cycle of parents (groups that are their own ancestors)
//! is cut at its first group in sidebar order, which becomes a root group with
//! the rest of the cycle nested below it as usual. One warning per rebuild
//! gives the counts. The connection editor's group dropdown places groups the
//! same way (`groups_by_depth`), so that each group has an entry there.
//!
//! The tests keep a one-scan-per-group version (`scan`) as the reference and
//! compare it with the indexed one on the same input.

use std::collections::{HashMap, HashSet};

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
/// `sort_order` first, then the lowercase name, ties in input order. Every
/// group and connection appears once: one whose parent group is missing at
/// the top level, and a cycle of parents cut at the group [`cycle_cuts`]
/// picks. Nothing is cloned; the result borrows from the input slices.
pub(super) fn order_by_index<'a>(
    groups: &[&'a ConnectionGroup],
    conns: &[&'a Connection],
) -> TreeOrder<&'a ConnectionGroup, &'a Connection> {
    fn node<'a>(
        group: &'a ConnectionGroup,
        groups_by_parent: &mut HashMap<Uuid, Vec<&'a ConnectionGroup>>,
        conns_by_group: &mut HashMap<Uuid, Vec<&'a Connection>>,
    ) -> GroupNode<&'a ConnectionGroup, &'a Connection> {
        // Removing the bucket keeps each group visited once and needs no clone.
        let mut child_groups = groups_by_parent.remove(&group.id).unwrap_or_default();
        child_groups.sort_by_cached_key(|g| (g.sort_order, g.name.to_lowercase()));
        let mut connections = conns_by_group.remove(&group.id).unwrap_or_default();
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

    let known: HashSet<Uuid> = groups.iter().map(|g| g.id).collect();
    let cuts = cycle_cuts(groups);

    // A group goes in its parent's bucket or is a root group (see
    // `shown_parent`). Keeping a cut out of its parent's bucket is what ends
    // the cycle.
    let mut root_groups = Vec::new();
    let mut groups_without_parent = 0_usize;
    let mut groups_by_parent: HashMap<Uuid, Vec<&ConnectionGroup>> = HashMap::new();
    for &g in groups {
        if let Some(parent) = shown_parent(g, &known, &cuts) {
            groups_by_parent.entry(parent).or_default().push(g);
        } else {
            if g.parent_id.is_some_and(|parent| !known.contains(&parent)) {
                groups_without_parent += 1;
            }
            root_groups.push(g);
        }
    }
    let mut ungrouped = Vec::new();
    let mut connections_without_group = 0_usize;
    let mut conns_by_group: HashMap<Uuid, Vec<&Connection>> = HashMap::new();
    for &c in conns {
        match c.group_id {
            Some(group) if known.contains(&group) => {
                conns_by_group.entry(group).or_default().push(c);
            }
            Some(_) => {
                connections_without_group += 1;
                ungrouped.push(c);
            }
            None => ungrouped.push(c),
        }
    }
    if groups_without_parent > 0 || connections_without_group > 0 || !cuts.is_empty() {
        tracing::warn!(
            groups_without_parent,
            group_cycles = cuts.len(),
            connections_without_group,
            "Sidebar: groups and connections without a reachable parent group are shown at the top level"
        );
    }

    root_groups.sort_by_cached_key(|g| (g.sort_order, g.name.to_lowercase()));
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

/// Every group once with its depth, each parent before its children, for a
/// flat list such as the connection editor's group dropdown.
///
/// Groups are placed as in the sidebar, so a group whose parent is gone and
/// the group a cycle is cut at have depth 0. Unlike the sidebar, siblings keep
/// their input order.
pub(crate) fn groups_by_depth<'a>(
    groups: &[&'a ConnectionGroup],
) -> Vec<(&'a ConnectionGroup, usize)> {
    fn push<'a>(
        group: &'a ConnectionGroup,
        depth: usize,
        children: &HashMap<Uuid, Vec<&'a ConnectionGroup>>,
        out: &mut Vec<(&'a ConnectionGroup, usize)>,
    ) {
        out.push((group, depth));
        for &child in children.get(&group.id).into_iter().flatten() {
            push(child, depth + 1, children, out);
        }
    }

    let known: HashSet<Uuid> = groups.iter().map(|g| g.id).collect();
    let cuts = cycle_cuts(groups);
    let mut roots = Vec::new();
    let mut children: HashMap<Uuid, Vec<&ConnectionGroup>> = HashMap::new();
    for &g in groups {
        match shown_parent(g, &known, &cuts) {
            Some(parent) => children.entry(parent).or_default().push(g),
            None => roots.push(g),
        }
    }
    let mut out = Vec::with_capacity(groups.len());
    for root in roots {
        push(root, 0, &children, &mut out);
    }
    out
}

/// The group `group` is shown under, or `None` for a root group: one with no
/// parent, with a parent that is not in `known`, or where a cycle is cut.
fn shown_parent(
    group: &ConnectionGroup,
    known: &HashSet<Uuid>,
    cuts: &HashSet<Uuid>,
) -> Option<Uuid> {
    group
        .parent_id
        .filter(|parent| known.contains(parent) && !cuts.contains(&group.id))
}

/// The group each cycle of parents is cut at: of the cycle's groups, the one
/// that sorts first by `sort_order`, lowercase name and input position.
///
/// A group has at most one parent, so following parents from any group either
/// ends (no parent, or one not in `groups`) or runs into exactly one cycle.
/// Each group is walked once: a walk stops at a group an earlier walk finished.
fn cycle_cuts(groups: &[&ConnectionGroup]) -> HashSet<Uuid> {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Walked {
        Not,
        Now,
        Done,
    }

    let position: HashMap<Uuid, usize> =
        groups.iter().enumerate().map(|(i, g)| (g.id, i)).collect();
    let mut walked = vec![Walked::Not; groups.len()];
    let mut walk: Vec<usize> = Vec::new();
    let mut cuts = HashSet::new();
    for start in 0..groups.len() {
        let mut at = start;
        loop {
            match walked[at] {
                Walked::Not => {
                    walked[at] = Walked::Now;
                    walk.push(at);
                    match groups[at].parent_id.and_then(|p| position.get(&p)) {
                        Some(&parent) => at = parent,
                        None => break,
                    }
                }
                // Back at a group of this walk: from there on, the walk is a cycle.
                Walked::Now => {
                    if let Some(from) = walk.iter().position(|&i| i == at)
                        && let Some(&cut) = walk[from..].iter().min_by_key(|&&i| {
                            (groups[i].sort_order, groups[i].name.to_lowercase(), i)
                        })
                    {
                        cuts.insert(groups[cut].id);
                    }
                    break;
                }
                Walked::Done => break,
            }
        }
        for &i in &walk {
            walked[i] = Walked::Done;
        }
        walk.clear();
    }
    cuts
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

    /// The parent of `g`, if it has one that is in `groups`.
    fn parent<'a>(
        groups: &[&'a ConnectionGroup],
        g: &ConnectionGroup,
    ) -> Option<&'a ConnectionGroup> {
        g.parent_id
            .and_then(|id| groups.iter().copied().find(|p| p.id == id))
    }

    /// Where a group of a cycle sorts when the cycle is cut.
    fn cut_rank(groups: &[&ConnectionGroup], g: &ConnectionGroup) -> (i32, String, Option<usize>) {
        (
            g.sort_order,
            g.name.to_lowercase(),
            groups.iter().position(|x| x.id == g.id),
        )
    }

    /// A root group has no parent in `groups`, or is on a cycle of parents and
    /// comes first in it by [`cut_rank`].
    fn is_root(groups: &[&ConnectionGroup], g: &ConnectionGroup) -> bool {
        let Some(mut at) = parent(groups, g) else {
            return true;
        };
        let mut cycle = vec![g];
        for _ in 0..groups.len() {
            if at.id == g.id {
                return cycle
                    .iter()
                    .all(|m| cut_rank(groups, g) <= cut_rank(groups, m));
            }
            cycle.push(at);
            match parent(groups, at) {
                Some(p) => at = p,
                None => return false,
            }
        }
        // Walked into a cycle `g` is not on.
        false
    }

    /// Orders the tree by scanning every group and connection once per group.
    ///
    /// The rules of `order_by_index`, written the slow and obvious way:
    /// `sort_order` first, then the lowercase name, ties in the order of the
    /// input slices; root groups as [`is_root`] says; a connection whose group
    /// is not in `groups` ungrouped. This is the algorithm the sidebar used
    /// before the index was added, extended with those rules, and it clones
    /// what it returns.
    // ponytail: each root check walks the parents with a linear find, so up to
    // O(groups^3); fine below a few hundred groups, which is all a test needs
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
                .filter(|g| g.parent_id == Some(group.id) && !is_root(groups, g))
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
            .filter(|g| is_root(groups, g))
            .map(|g| (*g).clone())
            .collect();
        root_groups.sort_by(group_order);

        let mut ungrouped: Vec<Connection> = conns
            .iter()
            .filter(|c| {
                c.group_id
                    .is_none_or(|id| !groups.iter().any(|g| g.id == id))
            })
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

        /// Gives `group` a parent once both exist, which is how a cycle is made.
        fn set_parent(&mut self, group: Uuid, parent: Uuid) {
            if let Some(g) = self.groups.iter_mut().find(|g| g.id == group) {
                g.parent_id = Some(parent);
            }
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
        // A group whose parent and a connection whose group no longer exist:
        // the group is a root group, with its connection, and the connection
        // is ungrouped.
        let missing = Uuid::new_v4();
        let orphan = f.group("G-orphan", "Orphan", 0, Some(missing));
        f.conn("C-in-orphan", "kept", 0, Some(orphan), None);
        f.conn("C-orphan", "orphaned", 0, Some(missing), None);
        // A cycle of parents, Loop A under Loop B under Loop A, with a group
        // below it: cut at Loop A, first by name, which is a root group with
        // Loop B and the group below nested as usual.
        let loop_a = f.group("G-loop-a", "Loop A", 5, None);
        let loop_b = f.group("G-loop-b", "Loop B", 5, Some(loop_a));
        f.set_parent(loop_a, loop_b);
        let _ = f.group("G-below-loop", "Below", 0, Some(loop_b));
        f.conn("C-loop-a", "in-loop", 0, Some(loop_a), None);
        // A group that is its own parent.
        let own = f.group("G-own-parent", "Own", 6, None);
        f.set_parent(own, own);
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

    /// Asserts that the tree, Favorites aside, holds every group and connection
    /// of the input exactly once.
    fn assert_each_once<G: Borrow<ConnectionGroup>, C: Borrow<Connection>>(
        groups: &[&ConnectionGroup],
        conns: &[&Connection],
        order: &TreeOrder<G, C>,
    ) {
        fn walk<G: Borrow<ConnectionGroup>, C: Borrow<Connection>>(
            node: &GroupNode<G, C>,
            out: &mut Vec<Uuid>,
        ) {
            out.push(node.group.borrow().id);
            node.groups.iter().for_each(|g| walk(g, out));
            out.extend(node.conns.iter().map(|c| c.borrow().id));
        }
        let mut shown = Vec::new();
        order.roots.iter().for_each(|r| walk(r, &mut shown));
        shown.extend(order.ungrouped.iter().map(|c| c.borrow().id));
        shown.sort_unstable();
        let mut input: Vec<Uuid> = groups
            .iter()
            .map(|g| g.id)
            .chain(conns.iter().map(|c| c.id))
            .collect();
        input.sort_unstable();
        assert_eq!(shown, input, "every group and connection, each once");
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
            // sort_order 0: "orphan" before "zeta"; its parent is gone
            "  G-orphan",
            "    C-in-orphan",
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
            // The cycle, cut at Loop A; Loop B, below it, keeps its own child
            "  G-loop-a",
            "    G-loop-b",
            "      G-below-loop",
            "    C-loop-a",
            "  G-own-parent",
            "ungrouped",
            "  U-first",
            "  U-ant",
            // its group is gone
            "  C-orphan",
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
        for _ in 0..300usize {
            let mut g = ConnectionGroup::new(names[next() as usize % names.len()].to_string());
            g.sort_order = (next() % 3) as i32;
            f.labels.insert(g.id, "g");
            f.groups.push(g);
        }
        // Parents are set once every group exists, so a few point forward and
        // close cycles (a group can be its own parent), and a few point at a
        // group that does not exist.
        let n = f.groups.len();
        for i in 0..n {
            let parent = match next() % 20 {
                0..=3 => None,
                4 => Some(Uuid::new_v4()),
                5 => Some(f.groups[next() as usize % n].id),
                _ if i > 0 => Some(f.groups[next() as usize % i].id),
                _ => None,
            };
            f.groups[i].parent_id = parent;
        }
        // And three cycles on purpose, so that a change to the generator cannot
        // leave the cut untested: a group that is its own parent, two that are
        // each other's, and a ring of three. What hangs below them stays there.
        let ids: Vec<Uuid> = f.groups.iter().map(|g| g.id).collect();
        for ring in [&[17][..], &[60, 200], &[5, 150, 280]] {
            for (k, &at) in ring.iter().enumerate() {
                f.groups[at].parent_id = Some(ids[ring[(k + 1) % ring.len()]]);
            }
        }
        for _ in 0..3000usize {
            let mut c = Connection::new_ssh(
                names[next() as usize % names.len()].to_string(),
                "h".to_string(),
                22,
            );
            c.sort_order = (next() % 3) as i32;
            c.group_id = match next() % 14 {
                0 | 1 => None,
                2 => Some(Uuid::new_v4()),
                _ => Some(f.groups[next() as usize % f.groups.len()].id),
            };
            if next() % 11 == 0 {
                c.is_pinned = true;
                c.pin_order = (next() % 3) as i32;
            }
            f.labels.insert(c.id, "c");
            f.conns.push(c);
        }
        let (groups, conns) = f.refs();
        assert!(cycle_cuts(&groups).len() >= 3, "the three rings, at least");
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
        let new = order_by_index(&groups, &conns);
        assert_eq!(ids(&old_refs), ids(&new));
        assert_each_once(&groups, &conns, &new);
    }

    /// Nothing in the data stays out of the tree and nothing shows twice: the
    /// group whose parent is gone is a root group, the connection whose group
    /// is gone is ungrouped, and each cycle is cut at its first group.
    #[test]
    fn orphans_and_cycles_show_once() {
        let f = build();
        let (groups, conns) = f.refs();
        let order = order_by_index(&groups, &conns);
        assert_each_once(&groups, &conns, &order);

        let got = outline(&f, &order);
        let is_root = |label: &str| got.iter().any(|line| *line == format!("  {label}"));
        assert!(is_root("G-orphan"));
        assert!(is_root("G-loop-a"));
        assert!(!is_root("G-loop-b"), "one root per cycle");
        assert!(is_root("G-own-parent"));
        let ungrouped = got
            .iter()
            .position(|line| line == "ungrouped")
            .map_or(&[][..], |at| &got[at..]);
        assert!(ungrouped.iter().any(|line| line == "  C-orphan"));
    }

    /// The connection editor's group dropdown lists every group once, under
    /// the parent the sidebar shows it under, with siblings in input order. A
    /// group left out would make Save move a connection in it to the top level.
    #[test]
    fn the_group_list_places_groups_like_the_sidebar() {
        fn parents(
            node: &GroupNode<&ConnectionGroup, &Connection>,
            parent: Option<Uuid>,
            out: &mut HashMap<Uuid, Option<Uuid>>,
        ) {
            out.insert(node.group.id, parent);
            for child in &node.groups {
                parents(child, Some(node.group.id), out);
            }
        }

        let f = build();
        let (groups, _) = f.refs();
        let list = groups_by_depth(&groups);
        let depth_of = |label: &str| {
            list.iter()
                .find(|(g, _)| f.labels[&g.id] == label)
                .map(|&(_, d)| d)
        };
        assert_eq!(depth_of("G-orphan"), Some(0), "its parent is gone");
        assert_eq!(depth_of("G-loop-a"), Some(0), "the cycle is cut here");
        assert_eq!(depth_of("G-loop-b"), Some(1));
        assert_eq!(depth_of("G-below-loop"), Some(2));
        assert_eq!(depth_of("G-own-parent"), Some(0));

        for seed in 0..=16u64 {
            let (mut groups, conns) = f.refs();
            shuffle(&mut groups, seed);
            let mut shown = HashMap::new();
            for root in &order_by_index(&groups, &conns).roots {
                parents(root, None, &mut shown);
            }
            // An entry's parent is the nearest earlier entry one level up.
            let mut listed = HashMap::new();
            let mut open: Vec<Uuid> = Vec::new();
            let list = groups_by_depth(&groups);
            for &(g, depth) in &list {
                open.truncate(depth);
                assert_eq!(open.len(), depth, "one level deeper at most");
                assert!(listed.insert(g.id, open.last().copied()).is_none());
                open.push(g.id);
            }
            assert_eq!(listed, shown, "every group once, where the sidebar has it");
            let input: Vec<Uuid> = groups.iter().map(|g| g.id).collect();
            let output: Vec<Uuid> = list.iter().map(|(g, _)| g.id).collect();
            for parent in shown.values() {
                let siblings = |ids: &[Uuid]| -> Vec<Uuid> {
                    ids.iter()
                        .copied()
                        .filter(|id| shown[id] == *parent)
                        .collect()
                };
                assert_eq!(siblings(&output), siblings(&input), "input order");
            }
        }
    }
}
