//! Group hierarchy methods for the main window
//!
//! This module contains methods for managing connection groups,
//! including move to group dialog and related functionality.

use std::rc::Rc;

use adw::prelude::*;
use gtk4::prelude::*;
use gtk4::{Button, Label, Orientation, glib};
use libadwaita as adw;
use uuid::Uuid;

use super::MainWindow;
use crate::alert;
use crate::i18n::{i18n, i18n_f};
use crate::sidebar::ConnectionSidebar;
use crate::state::SharedAppState;

/// Type alias for shared sidebar
pub type SharedSidebar = Rc<ConnectionSidebar>;

/// Shows the move to group dialog for the selected item (connection or group)
#[expect(
    clippy::too_many_lines,
    reason = "long match/dispatch over many enum variants; splitting per variant only relocates the boilerplate"
)]
pub fn show_move_to_group_dialog(
    window: &gtk4::Window,
    state: &SharedAppState,
    sidebar: &SharedSidebar,
) {
    // Get selected item using sidebar's method
    let Some(conn_item) = sidebar.get_selected_item() else {
        return;
    };

    let id_str = conn_item.id();
    let Ok(item_id) = Uuid::parse_str(&id_str) else {
        return;
    };
    let item_name = conn_item.name();
    let is_group = conn_item.is_group();

    // Get current parent group
    let state_ref = state.borrow();
    let current_parent_id = if is_group {
        state_ref.get_group(item_id).and_then(|g| g.parent_id)
    } else {
        state_ref.get_connection(item_id).and_then(|c| c.group_id)
    };
    drop(state_ref);

    // Create dialog
    let move_dialog = adw::Dialog::builder()
        .title(i18n("Move"))
        .content_width(450)
        .build();

    let header = adw::HeaderBar::new();
    let move_btn = Button::builder()
        .label(i18n("Move"))
        .css_classes(["suggested-action"])
        .build();
    crate::dialogs::widgets::dialog_pack_action(&header, &move_btn);

    let content = gtk4::Box::new(Orientation::Vertical, 12);
    content.set_margin_top(12);
    content.set_margin_bottom(12);
    content.set_margin_start(12);
    content.set_margin_end(12);

    let info_label = Label::builder()
        .label(i18n_f("Move '{}' to:", &[&item_name]))
        .halign(gtk4::Align::Start)
        .build();
    content.append(&info_label);

    // Group dropdown with hierarchical sorting
    let state_ref = state.borrow();
    let groups: Vec<_> = state_ref
        .list_groups()
        .iter()
        .map(|g| (*g).clone())
        .collect();

    // Build paths for all groups, excluding the item itself and its descendants if it's a group
    let mut group_paths: Vec<(Uuid, String)> = groups
        .iter()
        .filter(|g| {
            if is_group {
                // Exclude the group itself and its descendants
                g.id != item_id && !is_descendant_of(&state_ref, g.id, item_id)
            } else {
                true
            }
        })
        .map(|g| {
            let path = state_ref
                .get_group_path(g.id)
                .unwrap_or_else(|| g.name.clone());
            (g.id, path)
        })
        .collect();
    drop(state_ref);

    // Sort by path (hierarchical + alphabetical)
    group_paths.sort_by_key(|a| a.1.to_lowercase());

    let mut group_ids: Vec<Option<Uuid>> = vec![None];
    let first_option = if is_group {
        i18n("(Root Level)")
    } else {
        i18n("(Ungrouped)")
    };
    let mut strings: Vec<String> = vec![first_option];
    let mut current_index = 0u32;

    for (id, path) in &group_paths {
        strings.push(path.clone());
        group_ids.push(Some(*id));

        if current_parent_id == Some(*id) {
            {
                current_index = (group_ids.len() - 1) as u32;
            }
        }
    }

    let string_list = gtk4::StringList::new(
        &strings
            .iter()
            .map(std::string::String::as_str)
            .collect::<Vec<_>>(),
    );
    let group_dropdown = gtk4::DropDown::builder()
        .model(&string_list)
        .selected(current_index)
        .hexpand(true)
        .build();
    crate::dialogs::widgets::enable_string_search(&group_dropdown);

    content.append(&group_dropdown);

    // Use ToolbarView for proper adw::Window layout
    let toolbar_view = adw::ToolbarView::new();
    toolbar_view.add_top_bar(&header);
    toolbar_view.set_content(Some(&content));
    move_dialog.set_child(Some(&toolbar_view));

    // Connect move
    let state_clone = state.clone();
    let sidebar_clone = sidebar.clone();
    let window_clone = move_dialog.clone();
    let parent_window = window.clone();
    move_btn.connect_clicked(move |_| {
        let selected_idx = group_dropdown.selected() as usize;
        let target_parent_id = if selected_idx < group_ids.len() {
            group_ids[selected_idx]
        } else {
            None
        };

        let result = if let Ok(mut state_mut) = state_clone.try_borrow_mut() {
            if is_group {
                state_mut.move_group_to_parent(item_id, target_parent_id)
            } else {
                state_mut.move_connection_to_group(item_id, target_parent_id)
            }
        } else {
            Err("Cannot access state".to_string())
        };

        match result {
            Ok(()) => {
                // Defer sidebar reload to prevent UI freeze
                let state = state_clone.clone();
                let sidebar = sidebar_clone.clone();
                let window = window_clone.clone();
                glib::idle_add_local_once(move || {
                    MainWindow::reload_sidebar_preserving_state(&state, &sidebar);
                    window.close();
                });
            }
            Err(e) => {
                alert::show_error(&parent_window, &i18n("Error Moving Item"), &e);
            }
        }
    });

    move_dialog.present(Some(window));
}

/// Checks if a group is a descendant of another group
pub(super) fn is_descendant_of(
    state: &std::cell::Ref<crate::state::AppState>,
    group_id: Uuid,
    potential_ancestor: Uuid,
) -> bool {
    let mut current_id = state.get_group(group_id).and_then(|g| g.parent_id);
    // A cycle of parents, which the sidebar shows (see `tree_order`), ends the
    // walk instead of looping on the GTK thread.
    let mut seen = std::collections::HashSet::new();
    while let Some(parent_id) = current_id {
        if parent_id == potential_ancestor {
            return true;
        }
        if !seen.insert(parent_id) {
            return false;
        }
        current_id = state.get_group(parent_id).and_then(|g| g.parent_id);
    }
    false
}
