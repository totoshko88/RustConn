//! Sorting and drag-drop operations for main window
//!
//! This module contains functions for sorting connections and handling
//! drag-drop reordering operations.

use std::rc::Rc;

use rustconn_core::models::{Connection, ConnectionGroup};
use uuid::Uuid;

use super::tree_order::{self, GroupNode};
use super::types::get_protocol_string;
use crate::i18n::{i18n, i18n_f};
use crate::sidebar::{ConnectionItem, ConnectionSidebar, PINNED_GROUP_ID};
use crate::state::SharedAppState;

/// Type alias for shared sidebar reference
pub type SharedSidebar = Rc<ConnectionSidebar>;

/// Builds a sidebar row for `conn`, carrying over the live state the sidebar holds.
///
/// A rebuild throws every `ConnectionItem` away and makes new ones, so state that
/// only ever arrived through a property setter is lost with the old objects. The
/// status was already read back from the sidebar's own map; the recording dot,
/// the external-viewer emblem and the split marker were not restored at all, so
/// any reload — a rename, a duplicate, a pin toggle, a re-sort, a drag-drop —
/// silently cleared all three for every connection.
///
/// `in_favorites` marks the copy shown inside the Favorites group. It only hides
/// the star emblem there, where every row is a favorite by definition; the row
/// still carries `conn.is_pinned`, so its context menu offers **Remove from
/// Favorites** like the copy at the connection's real place. Passing `false`
/// for `is_pinned` instead used to make that menu say **Add to Favorites**.
pub(super) fn build_connection_item(
    sidebar: &SharedSidebar,
    conn: &rustconn_core::models::Connection,
    groups: &[&ConnectionGroup],
    in_favorites: bool,
) -> ConnectionItem {
    let id = conn.id.to_string();
    let protocol = get_protocol_string(&conn.protocol_config);
    let status = sidebar
        .get_connection_status(&id)
        .unwrap_or_else(|| "disconnected".to_string());
    let item = ConnectionItem::new_connection_full_with_icon(
        &id,
        &conn.name,
        &protocol,
        &conn.host,
        &status,
        conn.is_pinned,
        conn.icon.as_deref().unwrap_or(""),
    );
    item.set_in_favorites(in_favorites);
    item.set_environment(
        rustconn_core::models::effective_environment_with(&conn.environment, conn.group_id, |id| {
            groups.iter().copied().find(|g| g.id == id)
        })
        .as_stored(),
    );
    item.set_description(conn.description.as_deref().unwrap_or(""));
    item.set_browser_tunnel(rustconn_core::ssh_tunnel::supports_browser_tunnel(conn));
    item.set_wol_configured(conn.has_wol_config());
    if let Some(indicators) = sidebar.row_indicators(&id) {
        item.set_is_recording(indicators.recording);
        item.set_external_session(indicators.external_session);
        item.set_split_color(indicators.split_color);
    }
    item
}

/// Toggles group operations mode for multi-select
pub fn toggle_group_operations_mode(sidebar: &SharedSidebar, enabled: bool) {
    sidebar.set_group_operations_mode(enabled);
}

/// Sorts connections alphabetically and updates `sort_order`
///
/// If a group is selected, only sorts connections within that group.
/// Otherwise, sorts all groups and connections globally.
pub fn sort_connections(state: &SharedAppState, sidebar: &SharedSidebar) {
    // Check if a group is selected
    let selected_group_id = sidebar.get_selected_item().and_then(|item| {
        if item.is_group() {
            Uuid::parse_str(&item.id()).ok()
        } else {
            None
        }
    });

    // Perform the appropriate sort operation
    if let Some(group_id) = selected_group_id {
        // Sort only the selected group
        if let Ok(mut state_mut) = state.try_borrow_mut()
            && let Err(e) = state_mut.sort_group(group_id)
        {
            tracing::error!(%e, "Failed to sort group");
        }
    } else {
        // Sort all groups and connections
        if let Ok(mut state_mut) = state.try_borrow_mut()
            && let Err(e) = state_mut.sort_all()
        {
            tracing::error!(%e, "Failed to sort all");
        }
    }

    // Save expanded groups before rebuild so open groups stay open
    let expanded = sidebar.get_expanded_groups();

    // Rebuild the sidebar to reflect the new sort order
    rebuild_sidebar_sorted(state, sidebar);

    // Restore expanded groups
    sidebar.apply_expanded_groups(&expanded);
}

/// Sorts connections by recent usage (most recently used first)
pub fn sort_recent(state: &SharedAppState, sidebar: &SharedSidebar) {
    // Sort all connections by last_connected timestamp
    if let Ok(mut state_mut) = state.try_borrow_mut()
        && let Err(e) = state_mut.sort_by_recent()
    {
        tracing::error!(%e, "Failed to sort by recent");
    }

    // Save expanded groups before rebuild so open groups stay open
    let expanded = sidebar.get_expanded_groups();

    // Rebuild the sidebar to reflect the new sort order
    rebuild_sidebar_sorted(state, sidebar);

    // Restore expanded groups
    sidebar.apply_expanded_groups(&expanded);
}

/// Rebuilds the sidebar with sorted items
pub fn rebuild_sidebar_sorted(state: &SharedAppState, sidebar: &SharedSidebar) {
    // A GTK signal can reach here while a caller further up still holds the
    // state mutably: saving Settings changed `gtk-im-module`, GTK emitted
    // signals at once, a handler rebuilt the sidebar, and the borrow below
    // aborted the app (issue #486). Rebuild once that caller has returned; the
    // store keeps its rows until then. Checked before `remove_all`, which would
    // otherwise leave the sidebar empty.
    if state.try_borrow().is_err() {
        tracing::warn!("State busy, sidebar rebuild deferred to idle");
        let state = state.clone();
        let sidebar = sidebar.clone();
        gtk4::glib::idle_add_local_once(move || rebuild_sidebar_sorted(&state, &sidebar));
        return;
    }

    // Every rebuild path funnels through here, so clear the search cache once at
    // this choke point; otherwise direct callers (`sort_connections`,
    // `sort_recent`, `handle_drag_drop`) would leave a stale filter result.
    sidebar.invalidate_search_cache();
    // The same choke point carries a folder renamed or moved, and a connection
    // moved or edited, to the open tabs' titles (issue #597). Only queued here:
    // the retitle runs on the next idle, once the caller's borrows are gone.
    super::detach_actions::request_tab_retitle(sidebar.widget());

    let store = sidebar.store();

    // Rebuild store with sorted items (groups first, then ungrouped). The store
    // is emptied before the state is borrowed: its listeners run right away.
    let trash_expanded = sidebar.trash_expanded();
    store.remove_all();

    let state_ref = state.borrow();
    let groups = state_ref.list_groups();
    let connections = state_ref.list_connections();
    let order = tree_order::order_by_index(&groups, &connections);

    // If no connections exist, the list will be empty
    // The empty state is shown via CSS/placeholder in the list view
    if connections.is_empty() && order.roots.is_empty() {
        // Store is empty - list view will show nothing
        // Empty state is handled by the main window layout. The Trash row still
        // shows: deleting the last connection is when Undo is most needed.
        sidebar.set_trash_row(&state_ref.trash_entries(), trash_expanded);
        return;
    }

    // Add pinned connections as a virtual "Favorites" group at the top.
    // The same connection is also added below at its real place, so a pinned row
    // exists twice in the store — see `ConnectionSidebar::update_items_with_id`.
    //
    // The star emoji sets this synthetic group apart from ordinary folders, which
    // carry the plain folder icon. Its children are built with `in_favorites`
    // so the star emblem does not repeat on every row inside a group that is, by
    // definition, entirely favorites — the emblem's job is to mark a favorite at
    // its real place elsewhere in the tree.
    if !order.favorites.is_empty() {
        let favorites_item =
            ConnectionItem::new_group_with_icon(PINNED_GROUP_ID, &i18n("Favorites"), "⭐");
        for conn in &order.favorites {
            favorites_item.add_child(&build_connection_item(sidebar, conn, &groups, true));
        }
        store.append(&favorites_item);
    }

    // Add sorted groups with their sorted children
    for node in &order.roots {
        let group = &node.group;
        let icon = group.icon.as_deref().unwrap_or("");
        let sync_mode_str = match group.sync_mode {
            rustconn_core::sync::SyncMode::None => "none",
            rustconn_core::sync::SyncMode::Master => "master",
            rustconn_core::sync::SyncMode::Import => "import",
        };
        // Look up sync error from SyncManager state
        let sync_error = state_ref
            .sync_manager()
            .state()
            .get(&group.id)
            .and_then(|s| s.last_error.as_deref())
            .unwrap_or("");
        let group_item = ConnectionItem::new_group_full_with_dynamic(
            &group.id.to_string(),
            &group.name,
            icon,
            sync_mode_str,
            sync_error,
            true, // root groups
            group.dynamic_folder.is_some(),
        );
        group_item.set_environment(
            rustconn_core::models::effective_environment_with(
                &group.environment,
                group.parent_id,
                |id| groups.iter().copied().find(|g| g.id == id),
            )
            .as_stored(),
        );
        add_sorted_group_children(sidebar, &group_item, node, &groups);
        store.append(&group_item);
    }

    // Add sorted ungrouped connections
    for conn in &order.ungrouped {
        store.append(&build_connection_item(sidebar, conn, &groups, false));
    }

    // The virtual Trash row closes the tree, and only exists while the trash
    // holds something.
    sidebar.set_trash_row(&state_ref.trash_entries(), trash_expanded);

    // Refresh Smart Folders section with current filter evaluation
    let smart_folders = state_ref.settings().smart_folders.clone();
    // Without smart folders nothing is evaluated, so skip cloning every
    // connection; the call below still runs so stale rows are cleared.
    let all_connections: Vec<_> = if smart_folders.is_empty() {
        Vec::new()
    } else {
        state_ref.list_connections_owned()
    };
    drop(state_ref);
    sidebar.refresh_smart_folders(&smart_folders, &all_connections);
}

/// Recursively adds the ordered children of a group: child groups first, then
/// connections.
fn add_sorted_group_children(
    sidebar: &SharedSidebar,
    parent_item: &ConnectionItem,
    node: &GroupNode<&ConnectionGroup, &Connection>,
    groups: &[&ConnectionGroup],
) {
    for child in &node.groups {
        let child_group = &child.group;
        let icon = child_group.icon.as_deref().unwrap_or("");
        let child_item = ConnectionItem::new_group_full_with_dynamic(
            &child_group.id.to_string(),
            &child_group.name,
            icon,
            "none",
            "",
            false,
            child_group.dynamic_folder.is_some(),
        );
        child_item.set_environment(
            rustconn_core::models::effective_environment_with(
                &child_group.environment,
                child_group.parent_id,
                |id| groups.iter().copied().find(|g| g.id == id),
            )
            .as_stored(),
        );
        add_sorted_group_children(sidebar, &child_item, child, groups);
        parent_item.add_child(&child_item);
    }

    for conn in &node.conns {
        parent_item.add_child(&build_connection_item(sidebar, conn, groups, false));
    }
}

/// Handles drag-drop operations for reordering connections
///
/// Data format: "`item_type:item_id:target_id:target_is_group:position`"
/// where position is "before", "after", or "into"
pub fn handle_drag_drop(state: &SharedAppState, sidebar: &SharedSidebar, data: &str) {
    let parts: Vec<&str> = data.split(':').collect();
    if parts.len() != 5 {
        return;
    }

    let item_type = parts[0];
    let item_id = parts[1];
    let target_id = parts[2];
    let target_is_group = parts[3] == "true";
    let position = parts[4]; // "before", "after", or "into"

    // Parse UUIDs
    let Ok(item_uuid) = Uuid::parse_str(item_id) else {
        tracing::debug!(item_id, "Drag-drop ignored: source ID is not a UUID");
        return;
    };
    let Ok(target_uuid) = Uuid::parse_str(target_id) else {
        // Favorites is a virtual group with no UUID and nothing to move into:
        // pinning is what puts a connection there. Said out loud because the
        // drop otherwise looked accepted and did nothing.
        if target_id == PINNED_GROUP_ID {
            tracing::debug!(
                "Drag-drop into Favorites ignored: it is a virtual group — pin the \
                 connection instead"
            );
        } else {
            tracing::debug!(target_id, "Drag-drop ignored: target ID is not a UUID");
        }
        return;
    };

    // Handle based on item type
    match item_type {
        "conn" => {
            // Moving a connection
            if target_is_group {
                // Target is a group - move connection into it
                if position == "into" {
                    // Block drops INTO Import groups (sync-managed)
                    {
                        let state_ref = state.borrow();
                        if let Some(group) = state_ref.get_group(target_uuid)
                            && group.sync_mode == rustconn_core::sync::SyncMode::Import
                        {
                            tracing::warn!("Rejected drag-drop into Import group '{}'", group.name);
                            return;
                        }
                    }
                    // Drop INTO group - move to the group
                    if let Ok(mut state_mut) = state.try_borrow_mut()
                        && let Err(e) =
                            state_mut.move_connection_to_group(item_uuid, Some(target_uuid))
                    {
                        tracing::error!(%e, "Failed to move connection to group");
                        return;
                    }
                } else {
                    // Drop BEFORE/AFTER group - move to parent of that group (or root)
                    let parent_group_id = {
                        let state_ref = state.borrow();
                        state_ref.get_group(target_uuid).and_then(|g| g.parent_id)
                    };

                    if let Ok(mut state_mut) = state.try_borrow_mut()
                        && let Err(e) =
                            state_mut.move_connection_to_group(item_uuid, parent_group_id)
                    {
                        tracing::error!(%e, "Failed to move connection");
                        return;
                    }
                }
            } else {
                // Target is a connection - reorder relative to it
                // Get the target connection's group
                let target_group_id = {
                    let state_ref = state.borrow();
                    state_ref
                        .get_connection(target_uuid)
                        .and_then(|c| c.group_id)
                };

                if let Ok(mut state_mut) = state.try_borrow_mut() {
                    // First move to the same group as target
                    if let Err(e) = state_mut.move_connection_to_group(item_uuid, target_group_id) {
                        tracing::error!(%e, "Failed to move connection");
                        return;
                    }

                    // Then reorder within the group
                    if let Err(e) =
                        state_mut.reorder_connection(item_uuid, target_uuid, position == "before")
                    {
                        tracing::error!(%e, "Failed to reorder connection");
                        return;
                    }
                }
            }
        }
        "group" => {
            // Moving a group — may reparent it, reorder it, or both
            if !move_dropped_group(state, item_uuid, target_uuid, target_is_group, position) {
                return;
            }
        }
        _ => return,
    }

    // Save tree state before rebuild, with the dropped item as the selection:
    // the selection follows what was moved, at its new place, as in a file
    // manager, so a keyboard user carries on from the item they moved. Keeping
    // the old selection could leave a different row highlighted when the drag
    // started on an unselected row, and clearing it lost the keyboard position
    // (PR #459 cleared it). An item dropped
    // into a collapsed group has no row, and then nothing is selected. Expanded
    // groups and the scroll position are restored as before; the drop happened
    // in view, so the moved row stays in view.
    let mut tree_state = sidebar.save_state();
    tree_state.selected_id = Some(item_uuid);

    // Rebuild sidebar to reflect changes
    rebuild_sidebar_sorted(state, sidebar);

    // Restore tree state after rebuild
    sidebar.restore_state(&tree_state);

    // An item dropped into a collapsed group has no visible row, so the drop
    // looks like it did nothing. Say where it went.
    if target_is_group && position == "into" {
        let hidden_in = {
            let state_ref = state.borrow();
            hidden_target_name(target_uuid, &tree_state.expanded_groups, |id| {
                state_ref
                    .get_group(id)
                    .map(|g| (g.name.clone(), g.parent_id))
            })
        };
        if let Some(name) = hidden_in {
            crate::toast::show_info_toast_on_active_window(&i18n_f(
                "Moved into the collapsed group “{}”",
                &[&name],
            ));
        }
    }
}

/// The name of `target` when a drop into it leaves the item out of sight: the
/// group, or one of its ancestors, is collapsed. `lookup` gives a group's name
/// and parent. The walk is bounded so a parent cycle in a hand-edited file ends.
fn hidden_target_name(
    target: Uuid,
    expanded: &std::collections::HashSet<Uuid>,
    lookup: impl Fn(Uuid) -> Option<(String, Option<Uuid>)>,
) -> Option<String> {
    let (name, mut parent) = lookup(target)?;
    let mut collapsed = !expanded.contains(&target);
    for _ in 0..64 {
        let Some(id) = parent else { break };
        if !expanded.contains(&id) {
            collapsed = true;
        }
        parent = lookup(id).and_then(|(_, p)| p);
    }
    collapsed.then_some(name)
}

/// Returns `true` when `group_id` is an Import folder or sits inside one.
///
/// Import folders and everything under them are recreated from the synced
/// source on the next sync run, so a manual move there would silently revert.
fn is_in_import_subtree(
    state_ref: &std::cell::Ref<crate::state::AppState>,
    group_id: Uuid,
) -> bool {
    let mut current = Some(group_id);
    // A corrupted parent chain must not spin forever; no real tree is this deep.
    for _ in 0..64 {
        let Some(id) = current else { return false };
        let Some(group) = state_ref.get_group(id) else {
            return false;
        };
        if group.sync_mode == rustconn_core::sync::SyncMode::Import {
            return true;
        }
        current = group.parent_id;
    }
    tracing::warn!(%group_id, "Folder parent chain too deep, treating as unmanaged");
    false
}

/// Applies a dropped folder, returning `true` when the sidebar needs a rebuild.
///
/// Dropping a folder on the middle band of another folder nests it inside that
/// folder; dropping it on a folder's top/bottom edge, or on a connection, makes
/// it a sibling at that level instead. A single drop can require both a
/// reparent and a reorder, and they must run in that order because
/// `reorder_group` only accepts folders that already share a parent.
fn move_dropped_group(
    state: &SharedAppState,
    group_id: Uuid,
    target_uuid: Uuid,
    target_is_group: bool,
    position: &str,
) -> bool {
    let nest_into_target = target_is_group && position == "into";

    let (current_parent, new_parent) = {
        // A drop arrives from a GTK callback, where another handler may still
        // hold the state — try_borrow keeps that a no-op instead of a panic.
        let Ok(state_ref) = state.try_borrow() else {
            tracing::warn!("State busy, folder drop ignored");
            return false;
        };
        let Some(dragged) = state_ref.get_group(group_id) else {
            tracing::warn!(%group_id, "Dragged folder no longer exists");
            return false;
        };
        let current_parent = dragged.parent_id;
        let dragged_name = dragged.name.clone();

        // Import folders mirror a synced source: the next sync run recreates
        // their place in the tree, so neither the folder itself nor anything
        // inside it may be reorganised by hand.
        if is_in_import_subtree(&state_ref, group_id) {
            tracing::warn!(group = %dragged_name, "Rejected move of an Import folder");
            drop(state_ref);
            crate::toast::show_error_toast_on_active_window(&i18n(
                "Imported folders are managed by sync and their structure cannot be changed",
            ));
            return false;
        }

        let new_parent = if nest_into_target {
            Some(target_uuid)
        } else if target_is_group {
            state_ref.get_group(target_uuid).and_then(|g| g.parent_id)
        } else {
            // Dropped on a connection — join the folder that holds it.
            state_ref
                .get_connection(target_uuid)
                .and_then(|c| c.group_id)
        };
        // The destination must not belong to an Import tree either — a folder
        // nested there would be dropped again by the next sync run.
        if new_parent.is_some_and(|p| is_in_import_subtree(&state_ref, p)) {
            tracing::warn!(group = %dragged_name, "Rejected folder drop into an Import subtree");
            drop(state_ref);
            crate::toast::show_error_toast_on_active_window(&i18n(
                "Imported folders are managed by sync and their structure cannot be changed",
            ));
            return false;
        }
        // A folder cannot land inside itself, and nesting it under one of its own
        // descendants would cut the whole subtree out of the tree.
        if new_parent == Some(group_id)
            || new_parent.is_some_and(|p| super::groups::is_descendant_of(&state_ref, p, group_id))
        {
            drop(state_ref);
            crate::toast::show_error_toast_on_active_window(&i18n(
                "Cannot move a folder into one of its own subfolders",
            ));
            return false;
        }
        (current_parent, new_parent)
    };

    if current_parent != new_parent {
        let Ok(mut state_mut) = state.try_borrow_mut() else {
            tracing::warn!("State busy, folder drop ignored");
            return false;
        };
        if let Err(e) = state_mut.move_group_to_parent(group_id, new_parent) {
            tracing::error!(%e, "Failed to reparent folder");
            return false;
        }
    }

    // Edge drops also carry a position among the siblings.
    if target_is_group
        && !nest_into_target
        && let Ok(mut state_mut) = state.try_borrow_mut()
        && let Err(e) = state_mut.reorder_group(group_id, target_uuid, position == "before")
    {
        // Non-fatal: the folder already sits at the requested level, only the
        // order among its siblings stays as it was.
        tracing::warn!(%e, "Failed to reorder folder after drop");
    }

    true
}

/// Refreshes only the virtual Trash row, keeping the rest of the tree (and the
/// selection) as it is. For changes that touch the trash alone, such as
/// emptying it.
pub fn refresh_trash_row(state: &SharedAppState, sidebar: &SharedSidebar) {
    let entries = state.borrow().trash_entries();
    sidebar.set_trash_row(&entries, sidebar.trash_expanded());
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashMap, HashSet};

    fn tree() -> (HashMap<Uuid, (String, Option<Uuid>)>, Uuid, Uuid) {
        let outer = Uuid::new_v4();
        let inner = Uuid::new_v4();
        let mut groups = HashMap::new();
        groups.insert(outer, ("Prod".to_string(), None));
        groups.insert(inner, ("EU".to_string(), Some(outer)));
        (groups, outer, inner)
    }

    #[test]
    fn a_collapsed_target_is_named() {
        let (groups, outer, _) = tree();
        let name = hidden_target_name(outer, &HashSet::new(), |id| groups.get(&id).cloned());
        assert_eq!(name.as_deref(), Some("Prod"));
    }

    #[test]
    fn an_expanded_target_says_nothing() {
        let (groups, outer, inner) = tree();
        let open = HashSet::from([outer, inner]);
        assert_eq!(
            hidden_target_name(inner, &open, |id| groups.get(&id).cloned()),
            None
        );
    }

    #[test]
    fn a_collapsed_ancestor_hides_an_expanded_target() {
        let (groups, _, inner) = tree();
        let open = HashSet::from([inner]);
        assert_eq!(
            hidden_target_name(inner, &open, |id| groups.get(&id).cloned()).as_deref(),
            Some("EU")
        );
    }

    #[test]
    fn a_parent_cycle_ends() {
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        let lookup = |id: Uuid| {
            if id == a {
                Some(("A".to_string(), Some(b)))
            } else {
                Some(("B".to_string(), Some(a)))
            }
        };
        let open = HashSet::from([a, b]);
        assert_eq!(hidden_target_name(a, &open, lookup), None);
    }
}
