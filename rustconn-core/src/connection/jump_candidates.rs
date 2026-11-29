//! Which saved connections a Jump Host picker offers, and how it names them
//! (issue #465).
//!
//! Five places build the same list: the connection editor, the group editor,
//! Settings ▸ Network, the new-connection wizard and the tunnel builder. Each had
//! its own copy of "SSH connections, sorted by name, labelled `name (host)`", and
//! the copies had drifted (one added the user, one skipped the host when it equals
//! the name). One function here keeps them the same, and is where the two rules of
//! the request live: a connection flagged `offer_as_jump_host = false` is left
//! out, and every entry says which group it sits in. A group can decide for
//! the connections beneath it (`ConnectionGroup::offer_as_jump_host`): the
//! nearest group with an explicit choice wins, and a connection's own `false`
//! still hides it.
//!
//! The functions are GUI-free so the rules can be tested without a display.
use crate::models::{Connection, ConnectionGroup, ProtocolType};
use std::collections::HashSet;
use uuid::Uuid;
/// Separator between the levels of a group path and the connection name in a label.
///
/// A single typographic character rather than `/`, which group names may contain.
const PATH_SEPARATOR: &str = " › ";
/// Stands in for the group levels a long label leaves out of its middle.
const ELIDED_GROUPS: &str = "…";
/// Groups nested deeper than this are cut off, as a guard against a parent cycle
/// in a hand-edited file; real hierarchies are a handful of levels.
const MAX_GROUP_DEPTH: usize = 16;
/// A connection a Jump Host picker can offer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JumpHostCandidate {
    /// The connection to store as the gateway.
    pub id: Uuid,
    /// Connection name.
    pub name: String,
    /// Connection host.
    pub host: String,
    /// Names of the groups it sits in, outermost first; empty at the root.
    pub group_path: Vec<String>,
}
impl JumpHostCandidate {
    /// The label the picker shows: `Group › Subgroup › name (host)`.
    ///
    /// The host is left out when it is the name, and the label is cut to
    /// `max_chars` characters with an ellipsis so a long entry cannot stretch the
    /// dialog. The cut falls at the end, so the group and the name, which come
    /// first, are what survives. Type-to-search matches this text, so typing a
    /// group name narrows the list to it.
    ///
    /// Before anything is cut, the middle of a deep group path gives way
    /// (`Prod › … › EU › name (host)`): the outermost group, the innermost ones,
    /// the name and the host survive, and type-to-search matches the label, so
    /// typing the host still finds the entry. Only when that is still too long is
    /// the end cut.
    #[must_use]
    pub fn label(&self, max_chars: usize) -> String {
        let full = self.compose(self.group_path.iter().map(String::as_str));
        if full.chars().count() <= max_chars {
            return full;
        }
        let mut shortest = full;
        if let [outermost, inner @ ..] = self.group_path.as_slice()
            && !inner.is_empty()
        {
            // Keep as many innermost groups as fit, dropping from the middle.
            for kept in (0..inner.len()).rev() {
                let tail = &inner[inner.len() - kept..];
                let elided = self.compose(
                    std::iter::once(outermost.as_str())
                        .chain(std::iter::once(ELIDED_GROUPS))
                        .chain(tail.iter().map(String::as_str)),
                );
                if elided.chars().count() <= max_chars {
                    return elided;
                }
                shortest = elided;
            }
        }
        let mut cut: String = shortest.chars().take(max_chars.saturating_sub(1)).collect();
        cut.push('…');
        cut
    }

    /// `groups › name (host)`, the host left out when it is the name.
    fn compose<'a>(&self, groups: impl Iterator<Item = &'a str>) -> String {
        let mut label = String::new();
        for group in groups {
            label.push_str(group);
            label.push_str(PATH_SEPARATOR);
        }
        label.push_str(&self.name);
        if self.name != self.host {
            label.push_str(" (");
            label.push_str(&self.host);
            label.push(')');
        }
        label
    }
}
/// The connections a Jump Host picker should offer, in the order to show them.
///
/// Only SSH connections qualify: a gateway is reached with `ssh -J`, so an RDP or
/// VNC entry could not serve as one. A connection with `offer_as_jump_host`
/// turned off is left out, and so is one whose groups decline to offer it (see
/// [`group_offers_jump_hosts`]), unless its id is in `keep`: pass the gateways already
/// stored on whatever the picker edits, so opening and saving it does not turn a
/// working gateway into "(None)".
///
/// Ordered by group path and then name, both ignoring case, with connections at
/// the root first, so the entries of one group sit together under the same prefix.
#[must_use]
pub fn jump_host_candidates(
    connections: &[Connection],
    groups: &[ConnectionGroup],
    keep: &[Uuid],
) -> Vec<JumpHostCandidate> {
    let mut candidates: Vec<JumpHostCandidate> = connections
        .iter()
        .filter(|c| c.protocol == ProtocolType::Ssh)
        .filter_map(|c| {
            let (group_path, group_offers) = c
                .group_id
                .map_or_else(|| (Vec::new(), true), |id| group_chain(id, groups));
            let offered = c.offer_as_jump_host && group_offers;
            (offered || keep.contains(&c.id)).then(|| JumpHostCandidate {
                id: c.id,
                name: c.name.clone(),
                host: c.host.clone(),
                group_path,
            })
        })
        .collect();
    candidates.sort_by_cached_key(|c| {
        (
            c.group_path
                .iter()
                .map(|g| g.to_lowercase())
                .collect::<Vec<_>>(),
            c.name.to_lowercase(),
            c.id,
        )
    });
    candidates
}
/// Whether the connections in `group_id` are offered as jump hosts, as far as
/// the groups decide (issue #465).
///
/// The nearest group in the chain, starting with `group_id` itself, whose
/// `offer_as_jump_host` is `Some(_)` decides; when none is set the answer is
/// `true`. A connection's own `offer_as_jump_host = false` is applied on top
/// of this by [`jump_host_candidates`]. A dangling parent or a cycle ends the
/// walk, as for the label.
#[must_use]
pub fn group_offers_jump_hosts(group_id: Uuid, groups: &[ConnectionGroup]) -> bool {
    group_chain(group_id, groups).1
}

/// The label path of `group_id` and whether its groups offer their connections.
fn group_chain(group_id: Uuid, groups: &[ConnectionGroup]) -> (Vec<String>, bool) {
    let mut names = Vec::new();
    let mut offers = None;
    let mut seen = HashSet::new();
    let mut current = Some(group_id);
    while let Some(id) = current {
        if names.len() >= MAX_GROUP_DEPTH || !seen.insert(id) {
            break;
        }
        let Some(group) = groups.iter().find(|g| g.id == id) else {
            break;
        };
        names.push(group.name.clone());
        if offers.is_none() {
            offers = group.offer_as_jump_host;
        }
        current = group.parent_id;
    }
    names.reverse();
    (names, offers.unwrap_or(true))
}
#[cfg(test)]
mod tests {
    use super::*;
    fn ssh(name: &str, host: &str, group: Option<Uuid>) -> Connection {
        let mut conn = Connection::new_ssh(name.to_string(), host.to_string(), 22);
        conn.group_id = group;
        conn
    }
    fn group(name: &str, parent: Option<Uuid>) -> ConnectionGroup {
        let mut group = ConnectionGroup::new(name.to_string());
        group.parent_id = parent;
        group
    }
    fn labels(candidates: &[JumpHostCandidate]) -> Vec<String> {
        candidates.iter().map(|c| c.label(80)).collect()
    }
    /// Issue #465: the parent group is part of every entry.
    #[test]
    fn a_label_names_the_whole_group_path() {
        let prod = group("Prod", None);
        let eu = group("EU", Some(prod.id));
        let conn = ssh("bastion", "10.0.0.1", Some(eu.id));
        let candidates = jump_host_candidates(&[conn], &[prod, eu], &[]);
        assert_eq!(labels(&candidates), ["Prod › EU › bastion (10.0.0.1)"]);
    }
    #[test]
    fn a_root_connection_has_no_group_prefix() {
        let candidates = jump_host_candidates(&[ssh("gw", "gw.example.com", None)], &[], &[]);
        assert_eq!(labels(&candidates), ["gw (gw.example.com)"]);
    }
    /// The host is left out when it is the name, as the old labels did.
    #[test]
    fn the_host_is_not_repeated_when_it_is_the_name() {
        let candidates =
            jump_host_candidates(&[ssh("gw.example.com", "gw.example.com", None)], &[], &[]);
        assert_eq!(labels(&candidates), ["gw.example.com"]);
    }
    /// Issue #465: a connection that opted out is not offered.
    #[test]
    fn an_opted_out_connection_is_left_out() {
        let mut hidden = ssh("db-1", "10.0.0.9", None);
        hidden.offer_as_jump_host = false;
        let shown = ssh("gw", "10.0.0.1", None);
        let candidates = jump_host_candidates(&[hidden, shown], &[], &[]);
        assert_eq!(labels(&candidates), ["gw (10.0.0.1)"]);
    }
    /// A gateway already stored somewhere stays listed for the thing that stores
    /// it, or opening and saving that would silently drop it.
    #[test]
    fn a_stored_gateway_stays_listed_even_when_opted_out() {
        let mut hidden = ssh("db-1", "10.0.0.9", None);
        hidden.offer_as_jump_host = false;
        let id = hidden.id;
        let candidates = jump_host_candidates(&[hidden], &[], &[id]);
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].id, id);
    }
    /// Only SSH can be a gateway, whatever the flag says.
    #[test]
    fn only_ssh_connections_qualify() {
        let rdp = Connection::new_rdp("desk".to_string(), "10.0.0.2".to_string(), 3389);
        let candidates = jump_host_candidates(&[rdp, ssh("gw", "10.0.0.1", None)], &[], &[]);
        assert_eq!(labels(&candidates), ["gw (10.0.0.1)"]);
    }
    /// Entries of one group sit together, roots first, all ignoring case.
    #[test]
    fn candidates_are_ordered_by_group_then_name() {
        let prod = group("Prod", None);
        let dev = group("dev", None);
        let conns = [
            ssh("zeta", "z", Some(prod.id)),
            ssh("Alpha", "a", Some(prod.id)),
            ssh("mid", "m", Some(dev.id)),
            ssh("root-b", "rb", None),
            ssh("Root-a", "ra", None),
        ];
        let candidates = jump_host_candidates(&conns, &[prod, dev], &[]);
        assert_eq!(
            labels(&candidates),
            [
                "Root-a (ra)",
                "root-b (rb)",
                "dev › mid (m)",
                "Prod › Alpha (a)",
                "Prod › zeta (z)",
            ]
        );
    }
    /// A hand-edited file with a parent loop must not hang the picker.
    #[test]
    fn a_group_cycle_terminates() {
        let mut a = group("A", None);
        let mut b = group("B", Some(a.id));
        a.parent_id = Some(b.id);
        b.parent_id = Some(a.id);
        let conn = ssh("gw", "h", Some(a.id));
        let candidates = jump_host_candidates(&[conn], &[a, b], &[]);
        assert_eq!(candidates.len(), 1);
        assert!(candidates[0].group_path.len() <= 2);
    }
    /// A group that no longer exists leaves the entry at the root.
    #[test]
    fn a_dangling_group_is_ignored() {
        let conn = ssh("gw", "h", Some(Uuid::new_v4()));
        let candidates = jump_host_candidates(&[conn], &[], &[]);
        assert_eq!(labels(&candidates), ["gw (h)"]);
    }
    /// The cut keeps the group and the name, which come first, and marks itself.
    #[test]
    fn a_long_label_is_cut_at_the_end() {
        let prod = group("Production", None);
        let conn = ssh(
            "bastion",
            "a-very-long-host-name.internal.example.com",
            Some(prod.id),
        );
        let candidates = jump_host_candidates(&[conn], &[prod], &[]);
        let label = candidates[0].label(24);
        assert_eq!(label.chars().count(), 24);
        assert!(label.starts_with("Production › bastion"));
        assert!(label.ends_with('…'));
    }
    /// A deep path gives up its middle first, so the name and the host, which
    /// type-to-search matches, stay whole.
    #[test]
    fn a_deep_path_loses_its_middle_before_the_host() {
        let top = group("Production", None);
        let region = group("Europe-West", Some(top.id));
        let site = group("Frankfurt-DC2", Some(region.id));
        let rack = group("Rack-14", Some(site.id));
        let conn = ssh("bastion", "10.20.30.40", Some(rack.id));
        let candidates = jump_host_candidates(&[conn], &[top, region, site, rack], &[]);
        let full = candidates[0].label(200);
        assert_eq!(
            full,
            "Production › Europe-West › Frankfurt-DC2 › Rack-14 › bastion (10.20.30.40)"
        );
        // One level goes: the innermost groups are kept as long as they fit.
        // (Keeping two inner levels would be 64 characters.)
        assert_eq!(
            candidates[0].label(60),
            "Production › … › Rack-14 › bastion (10.20.30.40)"
        );
        // Tighter still: only the outermost group and the marker stay.
        assert_eq!(
            candidates[0].label(40),
            "Production › … › bastion (10.20.30.40)"
        );
        // Below that the end is cut, as for a short path.
        let tight = candidates[0].label(20);
        assert_eq!(tight.chars().count(), 20);
        assert!(tight.starts_with("Production › …"));
        assert!(tight.ends_with('…'));
    }
    fn names(candidates: &[JumpHostCandidate]) -> Vec<&str> {
        candidates.iter().map(|c| c.name.as_str()).collect()
    }

    /// Issue #465: a group set to "Don't offer" hides its connections, and
    /// those of its subgroups that do not decide for themselves.
    #[test]
    fn a_declining_group_hides_its_connections() {
        let mut prod = group("Prod", None);
        prod.offer_as_jump_host = Some(false);
        let web = group("Web", Some(prod.id));
        let conns = [
            ssh("db", "h1", Some(prod.id)),
            ssh("web-1", "h2", Some(web.id)),
            ssh("gw", "h3", None),
        ];
        let candidates = jump_host_candidates(&conns, &[prod, web], &[]);
        assert_eq!(names(&candidates), ["gw"]);
    }

    /// The nearest explicit choice wins: a "Bastions" subgroup set to "Offer"
    /// stays listed inside a group set to "Don't offer".
    #[test]
    fn a_nearer_group_overrides_an_outer_one() {
        let mut prod = group("Prod", None);
        prod.offer_as_jump_host = Some(false);
        let mut bastions = group("Bastions", Some(prod.id));
        bastions.offer_as_jump_host = Some(true);
        let inner = group("EU", Some(bastions.id));
        let conns = [
            ssh("db", "h1", Some(prod.id)),
            ssh("bastion", "h2", Some(bastions.id)),
            ssh("eu-gw", "h3", Some(inner.id)),
        ];
        let candidates = jump_host_candidates(&conns, &[prod, bastions, inner], &[]);
        assert_eq!(names(&candidates), ["bastion", "eu-gw"]);
    }

    /// A connection's own "off" is final, whatever its group says.
    #[test]
    fn an_opted_out_connection_stays_hidden_in_an_offering_group() {
        let mut bastions = group("Bastions", None);
        bastions.offer_as_jump_host = Some(true);
        let mut hidden = ssh("db", "h1", Some(bastions.id));
        hidden.offer_as_jump_host = false;
        let conns = [hidden, ssh("gw", "h2", Some(bastions.id))];
        let candidates = jump_host_candidates(&conns, &[bastions], &[]);
        assert_eq!(names(&candidates), ["gw"]);
    }

    /// A gateway already stored stays listed even when its group hides it.
    #[test]
    fn a_stored_gateway_stays_listed_when_its_group_declines() {
        let mut prod = group("Prod", None);
        prod.offer_as_jump_host = Some(false);
        let conn = ssh("db", "h1", Some(prod.id));
        let id = conn.id;
        let candidates = jump_host_candidates(&[conn], &[prod], &[id]);
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].id, id);
        assert_eq!(candidates[0].group_path, ["Prod"]);
    }

    /// No group decides: every SSH connection is offered, as before.
    #[test]
    fn groups_that_inherit_everywhere_change_nothing() {
        let prod = group("Prod", None);
        let web = group("Web", Some(prod.id));
        assert!(group_offers_jump_hosts(
            web.id,
            &[prod.clone(), web.clone()]
        ));
        let conns = [ssh("a", "h1", Some(prod.id)), ssh("b", "h2", Some(web.id))];
        let candidates = jump_host_candidates(&conns, &[prod, web], &[]);
        assert_eq!(names(&candidates), ["a", "b"]);
    }

    /// A parent cycle or a dangling parent ends the walk without hiding the
    /// connection, unless a group that was reached declines.
    #[test]
    fn a_cycle_or_dangling_parent_neither_hangs_nor_hides() {
        let mut a = group("A", None);
        let mut b = group("B", Some(a.id));
        a.parent_id = Some(b.id);
        b.parent_id = Some(a.id);
        let orphan = group("Orphan", Some(Uuid::new_v4()));
        let groups = [a.clone(), b.clone(), orphan.clone()];
        assert!(group_offers_jump_hosts(a.id, &groups));
        assert!(group_offers_jump_hosts(orphan.id, &groups));
        assert!(group_offers_jump_hosts(Uuid::new_v4(), &groups));
        let conns = [ssh("x", "h1", Some(a.id)), ssh("y", "h2", Some(orphan.id))];
        assert_eq!(
            names(&jump_host_candidates(&conns, &groups, &[])),
            ["x", "y"]
        );

        b.offer_as_jump_host = Some(false);
        let groups = [a.clone(), b, orphan];
        assert!(!group_offers_jump_hosts(a.id, &groups));
        assert_eq!(names(&jump_host_candidates(&conns, &groups, &[])), ["y"]);
    }

    /// A label that fits is never elided, however deep its path.
    #[test]
    fn a_label_that_fits_keeps_every_level() {
        let a = group("A", None);
        let b = group("B", Some(a.id));
        let c = group("C", Some(b.id));
        let conn = ssh("gw", "h", Some(c.id));
        let candidates = jump_host_candidates(&[conn], &[a, b, c], &[]);
        assert_eq!(candidates[0].label(60), "A › B › C › gw (h)");
    }
}
