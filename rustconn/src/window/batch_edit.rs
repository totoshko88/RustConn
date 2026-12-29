//! Batch edit dialog for multi-selected connections
//!
//! Lets the user change group, tags, and icon for all connections selected
//! in group-operations mode in one pass. Each field has an "apply" check —
//! only checked fields are written, so unrelated settings stay untouched.

use adw::prelude::*;
use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use rustconn_core::models::{Connection, ProtocolConfig};
use uuid::Uuid;

use super::MainWindow;
use crate::alert;
use crate::i18n::{i18n, i18n_f, ni18n_f};
use crate::state::SharedAppState;
use crate::window::operations::SharedSidebar;

/// SSH flags to set on the selection; `None` leaves a flag untouched.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct SshFlagChanges {
    x11_forwarding: Option<bool>,
    agent_forwarding: Option<bool>,
    compression: Option<bool>,
}

impl SshFlagChanges {
    fn is_empty(self) -> bool {
        self == Self::default()
    }
}

/// Connection-level fields applied regardless of protocol.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct ConnectionFieldChanges {
    /// New username; an empty string clears it.
    username: Option<String>,
    port: Option<u16>,
}

impl ConnectionFieldChanges {
    fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// Converts a spin value to a valid TCP port (1..=65535).
fn validated_port(value: f64) -> Option<u16> {
    if value.fract() != 0.0 || !(1.0..=65535.0).contains(&value) {
        return None;
    }
    u16::try_from(value as u32).ok()
}

fn apply_connection_fields(conn: &mut Connection, changes: &ConnectionFieldChanges) {
    if let Some(username) = &changes.username {
        conn.username = (!username.is_empty()).then(|| username.clone());
    }
    if let Some(port) = changes.port {
        conn.port = port;
    }
}

/// Applies the checked SSH flags. Returns `false` (connection untouched) when
/// the connection is not SSH or SFTP, which share one `SshConfig`.
fn apply_ssh_flags(conn: &mut Connection, changes: SshFlagChanges) -> bool {
    let (ProtocolConfig::Ssh(cfg) | ProtocolConfig::Sftp(cfg)) = &mut conn.protocol_config else {
        return false;
    };
    if let Some(v) = changes.x11_forwarding {
        cfg.x11_forwarding = v;
    }
    if let Some(v) = changes.agent_forwarding {
        cfg.agent_forwarding = v;
    }
    if let Some(v) = changes.compression {
        cfg.compression = v;
    }
    true
}

fn plural_count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

fn edit_title(count: usize) -> String {
    ni18n_f(
        "Edit {} Connection",
        "Edit {} Connections",
        plural_count(count),
        &[&count.to_string()],
    )
}

fn will_change_label(count: usize) -> String {
    ni18n_f(
        "Will change {} connection",
        "Will change {} connections",
        plural_count(count),
        &[&count.to_string()],
    )
}

/// How far a selected group expands into the connections below it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GroupDepth {
    /// Only the connections directly inside the group.
    OneLevel,
    /// The connections of the group and of every sub-group below it.
    AllLevels,
}

/// Resolves the sidebar selection to the connections to edit.
///
/// `connections` and `groups` hold `(id, parent group)` pairs. Selected
/// connections always count. Selected groups add their connections only when
/// `expand` is set, so with `None` the result is the connections alone.
/// The result has no duplicates and never holds a connection that is neither
/// selected nor inside a selected group.
fn resolve_targets(
    selected: &[Uuid],
    connections: &[(Uuid, Option<Uuid>)],
    groups: &[(Uuid, Option<Uuid>)],
    expand: Option<GroupDepth>,
) -> Vec<Uuid> {
    let mut out: Vec<Uuid> = Vec::new();
    let mut push = |id: Uuid| {
        if !out.contains(&id) {
            out.push(id);
        }
    };
    for (id, _) in connections {
        if selected.contains(id) {
            push(*id);
        }
    }
    let Some(depth) = expand else {
        return out;
    };
    let mut scope: Vec<Uuid> = groups
        .iter()
        .map(|(id, _)| *id)
        .filter(|id| selected.contains(id))
        .collect();
    if depth == GroupDepth::AllLevels {
        let mut i = 0;
        while i < scope.len() {
            let parent = scope[i];
            for (id, p) in groups {
                if *p == Some(parent) && !scope.contains(id) {
                    scope.push(*id);
                }
            }
            i += 1;
        }
    }
    for (id, group) in connections {
        if group.is_some_and(|g| scope.contains(&g)) {
            push(*id);
        }
    }
    out
}

/// The connections Apply changes, and how many of the selection it leaves out
/// because cloud sync manages them.
#[derive(Debug, Default)]
struct Selection {
    targets: Vec<Uuid>,
    managed: usize,
}

/// Reads the connections and groups from the state and resolves the selection.
///
/// A connection inside a Group Sync Import folder is left out: the next sync
/// overwrites its synced fields and drops a move, which is why the editor
/// shows those fields read-only and the sidebar refuses drops there.
fn resolve_selection(
    state: &SharedAppState,
    selected: &[Uuid],
    expand: Option<GroupDepth>,
) -> Selection {
    let Ok(state_ref) = state.try_borrow() else {
        return Selection::default();
    };
    let connections: Vec<_> = state_ref
        .list_connections()
        .iter()
        .map(|c| (c.id, c.group_id))
        .collect();
    let groups: Vec<_> = state_ref
        .list_groups()
        .iter()
        .map(|g| (g.id, g.parent_id))
        .collect();
    let (targets, managed): (Vec<Uuid>, Vec<Uuid>) =
        resolve_targets(selected, &connections, &groups, expand)
            .into_iter()
            .partition(|id| {
                !state_ref
                    .get_connection(*id)
                    .and_then(|c| c.group_id)
                    .is_some_and(|g| state_ref.is_in_sync_import_subtree(g))
            });
    Selection {
        targets,
        managed: managed.len(),
    }
}

fn managed_label(count: usize) -> String {
    ni18n_f(
        "{} connection managed by cloud sync is left out",
        "{} connections managed by cloud sync are left out",
        plural_count(count),
        &[&count.to_string()],
    )
}

/// Shows the batch edit dialog for the current sidebar selection.
///
/// Selected connections are edited. A selected group is ignored unless the
/// user turns on **Include connections in selected groups**, which adds its
/// connections (one level or all sub-levels). With fewer than two connections
/// in reach an informational alert is shown instead (single items are edited
/// via the regular connection dialog).
pub fn show_batch_edit_dialog(
    window: &gtk4::Window,
    state: &SharedAppState,
    sidebar: &SharedSidebar,
    toast_overlay: &adw::ToastOverlay,
) {
    let selected_ids = sidebar.get_selected_ids();

    let has_group = if let Ok(state_ref) = state.try_borrow() {
        selected_ids
            .iter()
            .any(|id| state_ref.get_group(*id).is_some())
    } else {
        return;
    };
    // The most the selection can reach: groups expanded to all sub-levels
    let reachable = resolve_selection(
        state,
        &selected_ids,
        has_group.then_some(GroupDepth::AllLevels),
    );
    if reachable.targets.len() < 2 {
        alert::show_alert(
            window,
            &i18n("Batch Edit"),
            &i18n("Select two or more connections to edit them together."),
        );
        return;
    }
    let initial_count = resolve_selection(state, &selected_ids, None).targets.len();

    let dialog = adw::Dialog::builder()
        .title(edit_title(initial_count))
        .content_width(480)
        .build();

    let header = adw::HeaderBar::new();
    let cancel_btn = gtk4::Button::builder().label(i18n("Cancel")).build();
    let apply_btn = gtk4::Button::builder()
        .label(i18n("Apply"))
        .css_classes(["suggested-action"])
        .sensitive(false)
        .build();
    header.pack_start(&cancel_btn);
    header.pack_end(&apply_btn);

    let prefs_group = adw::PreferencesGroup::builder()
        .title(i18n("Fields to change"))
        .description(i18n("Only checked fields are applied to the selection"))
        .build();

    // --- Group row -------------------------------------------------------
    let group_check = gtk4::CheckButton::new();
    group_check.set_valign(gtk4::Align::Center);
    group_check.set_tooltip_text(Some(&i18n("Apply group change")));
    group_check.update_property(&[gtk4::accessible::Property::Label(&i18n(
        "Apply group change",
    ))]);

    // Build hierarchical group list: index 0 = "(No Group)"
    let mut group_ids: Vec<Option<Uuid>> = vec![None];
    let mut group_names: Vec<String> = vec![i18n("(No Group)")];
    if let Ok(state_ref) = state.try_borrow() {
        // A move into a Group Sync Import folder is dropped by the next sync.
        let mut paths: Vec<(Uuid, String)> = state_ref
            .list_groups()
            .iter()
            .filter(|g| !state_ref.is_in_sync_import_subtree(g.id))
            .map(|g| {
                let path = state_ref
                    .get_group_path(g.id)
                    .unwrap_or_else(|| g.name.clone());
                (g.id, path)
            })
            .collect();
        paths.sort_by_key(|(_, p)| p.to_lowercase());
        for (id, path) in paths {
            group_ids.push(Some(id));
            group_names.push(path);
        }
    }
    let group_model = gtk4::StringList::new(
        &group_names
            .iter()
            .map(std::string::String::as_str)
            .collect::<Vec<_>>(),
    );
    let group_row = adw::ComboRow::builder()
        .title(i18n("Group"))
        .model(&group_model)
        .build();
    crate::dialogs::widgets::enable_combo_row_search(&group_row);
    group_row.add_prefix(&group_check);
    prefs_group.add(&group_row);

    // --- Tags row ---------------------------------------------------------
    let tags_check = gtk4::CheckButton::new();
    tags_check.set_valign(gtk4::Align::Center);
    tags_check.set_tooltip_text(Some(&i18n("Apply tags change")));
    tags_check.update_property(&[gtk4::accessible::Property::Label(&i18n(
        "Apply tags change",
    ))]);
    let tags_row = adw::EntryRow::builder()
        .title(i18n("Tags (comma-separated, replaces existing)"))
        .build();
    tags_row.add_prefix(&tags_check);
    prefs_group.add(&tags_row);

    // --- Icon row ---------------------------------------------------------
    let icon_check = gtk4::CheckButton::new();
    icon_check.set_valign(gtk4::Align::Center);
    icon_check.set_tooltip_text(Some(&i18n("Apply icon change")));
    icon_check.update_property(&[gtk4::accessible::Property::Label(&i18n(
        "Apply icon change",
    ))]);
    let icon_row = adw::EntryRow::builder()
        .title(i18n("Icon (emoji or GTK icon name, empty clears)"))
        .build();
    icon_row.add_prefix(&icon_check);
    icon_row.add_suffix(&crate::dialogs::icon_picker::button(&icon_row));
    prefs_group.add(&icon_row);

    // --- SSH options -------------------------------------------------------
    let ssh_group = adw::PreferencesGroup::builder()
        .title(i18n("SSH options"))
        .description(i18n("Applied to SSH and SFTP connections only"))
        .build();
    let make_switch = |title: &str, label: &str| {
        let check = gtk4::CheckButton::new();
        check.set_valign(gtk4::Align::Center);
        check.set_tooltip_text(Some(label));
        check.update_property(&[gtk4::accessible::Property::Label(label)]);
        let row = adw::SwitchRow::builder().title(title).build();
        row.add_prefix(&check);
        ssh_group.add(&row);
        (check, row)
    };
    let (x11_check, x11_row) = make_switch(
        &i18n("X11 Forwarding"),
        &i18n("Apply X11 forwarding change"),
    );
    let (agent_check, agent_row) = make_switch(
        &i18n("Agent Forwarding"),
        &i18n("Apply agent forwarding change"),
    );
    let (compression_check, compression_row) =
        make_switch(&i18n("Compression"), &i18n("Apply compression change"));

    // --- Username / Port -------------------------------------------------
    let username_check = gtk4::CheckButton::new();
    username_check.set_valign(gtk4::Align::Center);
    username_check.set_tooltip_text(Some(&i18n("Apply username change")));
    username_check.update_property(&[gtk4::accessible::Property::Label(&i18n(
        "Apply username change",
    ))]);
    let username_row = adw::EntryRow::builder()
        .title(i18n("Username (empty clears)"))
        .build();
    username_row.add_prefix(&username_check);
    prefs_group.add(&username_row);

    let port_check = gtk4::CheckButton::new();
    port_check.set_valign(gtk4::Align::Center);
    port_check.set_tooltip_text(Some(&i18n("Apply port change")));
    port_check.update_property(&[gtk4::accessible::Property::Label(&i18n(
        "Apply port change",
    ))]);
    let port_row = adw::SpinRow::with_range(1.0, 65535.0, 1.0);
    port_row.set_title(&i18n("Port"));
    port_row.set_value(22.0);
    port_row.add_prefix(&port_check);
    prefs_group.add(&port_row);

    // --- Selected groups (only when the selection holds a group) -----------
    let include_row = adw::SwitchRow::builder()
        .title(i18n("Include connections in selected groups"))
        .subtitle(i18n("Off: selected groups are ignored"))
        .build();
    let depth_model = gtk4::StringList::new(&[&i18n("1 level"), &i18n("All sub-levels")]);
    let depth_row = adw::ComboRow::builder()
        .title(i18n("Depth"))
        .model(&depth_model)
        .sensitive(false)
        .build();
    let count_label = gtk4::Label::builder()
        .halign(gtk4::Align::Start)
        .css_classes(["dim-label"])
        .visible(has_group)
        .build();
    let groups_group = adw::PreferencesGroup::builder()
        .title(i18n("Selected groups"))
        .visible(has_group)
        .build();
    groups_group.add(&include_row);
    groups_group.add(&depth_row);

    // The connections that Apply will change, from the current switch state
    let targets = {
        let state = state.clone();
        let selected_ids = selected_ids.clone();
        let include_row = include_row.clone();
        let depth_row = depth_row.clone();
        move || {
            let expand = include_row.is_active().then(|| {
                if depth_row.selected() == 1 {
                    GroupDepth::AllLevels
                } else {
                    GroupDepth::OneLevel
                }
            });
            resolve_selection(&state, &selected_ids, expand)
        }
    };

    // Apply is enabled only when at least one field is checked
    let update_apply_sensitivity = {
        let dialog = dialog.clone();
        let count_label = count_label.clone();
        let targets = targets.clone();
        let apply_btn = apply_btn.clone();
        let group_check = group_check.clone();
        let tags_check = tags_check.clone();
        let icon_check = icon_check.clone();
        let username_check = username_check.clone();
        let port_check = port_check.clone();
        let ssh_checks = [&x11_check, &agent_check, &compression_check].map(Clone::clone);
        move || {
            let selection = targets();
            let count = selection.targets.len();
            dialog.set_title(&edit_title(count));
            if selection.managed > 0 {
                count_label.set_label(&format!(
                    "{}\n{}",
                    will_change_label(count),
                    managed_label(selection.managed)
                ));
                count_label.set_visible(true);
            } else {
                count_label.set_label(&will_change_label(count));
                count_label.set_visible(has_group);
            }
            apply_btn.set_sensitive(
                count > 0
                    && (group_check.is_active()
                        || tags_check.is_active()
                        || icon_check.is_active()
                        || username_check.is_active()
                        || port_check.is_active()
                        || ssh_checks.iter().any(gtk4::CheckButton::is_active)),
            );
        }
    };
    for check in [
        &group_check,
        &tags_check,
        &icon_check,
        &username_check,
        &port_check,
        &x11_check,
        &agent_check,
        &compression_check,
    ] {
        let update = update_apply_sensitivity.clone();
        check.connect_toggled(move |_| update());
    }
    {
        let update = update_apply_sensitivity.clone();
        let depth_sens = depth_row.clone();
        include_row.connect_active_notify(move |row| {
            depth_sens.set_sensitive(row.is_active());
            update();
        });
        let update = update_apply_sensitivity.clone();
        depth_row.connect_selected_notify(move |_| update());
    }
    update_apply_sensitivity();

    let content = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
    content.set_margin_top(12);
    content.set_margin_bottom(12);
    content.set_margin_start(12);
    content.set_margin_end(12);
    content.append(&groups_group);
    content.append(&count_label);
    content.append(&prefs_group);
    content.append(&ssh_group);

    let clamp = adw::Clamp::builder()
        .maximum_size(600)
        .child(&content)
        .build();

    let toolbar_view = adw::ToolbarView::new();
    toolbar_view.add_top_bar(&header);
    toolbar_view.set_content(Some(&clamp));
    dialog.set_child(Some(&toolbar_view));

    // Allow Enter to activate Apply (GNOME HIG: primary action accessible via keyboard)
    dialog.set_default_widget(Some(&apply_btn));

    let dialog_clone = dialog.clone();
    cancel_btn.connect_clicked(move |_| {
        dialog_clone.close();
    });

    let state_clone = state.clone();
    let sidebar_clone = sidebar.clone();
    let dialog_clone = dialog.clone();
    let parent_window = window.clone();
    let toast_overlay = toast_overlay.clone();
    apply_btn.connect_clicked(move |_| {
        let connection_ids = targets().targets;
        // Validate icon before touching any connection
        let icon_text = icon_row.text().trim().to_string();
        if icon_check.is_active()
            && !icon_text.is_empty()
            && let Err(e) = rustconn_core::dialog_utils::validate_icon(&icon_text)
        {
            alert::show_validation_error(&dialog_clone, &i18n(&e.to_string()));
            return;
        }

        let target_group = group_ids
            .get(group_row.selected() as usize)
            .copied()
            .flatten();
        let tags: Vec<String> = tags_row
            .text()
            .split(',')
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(std::string::ToString::to_string)
            .collect();

        let Some(port) = validated_port(port_row.value()) else {
            alert::show_validation_error(&dialog_clone, &i18n("Port must be between 1 and 65535"));
            return;
        };
        let field_changes = ConnectionFieldChanges {
            username: username_check
                .is_active()
                .then(|| username_row.text().trim().to_string()),
            port: port_check.is_active().then_some(port),
        };
        let ssh_changes = SshFlagChanges {
            x11_forwarding: x11_check.is_active().then(|| x11_row.is_active()),
            agent_forwarding: agent_check.is_active().then(|| agent_row.is_active()),
            compression: compression_check
                .is_active()
                .then(|| compression_row.is_active()),
        };

        let other_fields_checked = group_check.is_active()
            || tags_check.is_active()
            || icon_check.is_active()
            || !field_changes.is_empty();

        // Snapshot for Undo, then apply checked fields in one pass
        let mut snapshot = Vec::new();
        let mut updated = 0usize;
        let mut skipped = 0usize;
        if let Ok(mut state_mut) = state_clone.try_borrow_mut() {
            // A group change moves a connection under another jump host. The
            // user's own edit is recorded as the known route (issue #515).
            let route_before = state_mut.remembered_route_snapshot();
            state_mut.with_persist_batch(|state_mut| {
                for conn_id in &connection_ids {
                    let Some(original) = state_mut.get_connection(*conn_id).cloned() else {
                        continue;
                    };
                    // The group is not set on `modified`: a group change goes through
                    // `move_connection_to_group` below, which also moves the Vault
                    // entry whose key depends on the group.
                    let mut modified = original.clone();
                    if tags_check.is_active() {
                        modified.tags.clone_from(&tags);
                    }
                    if icon_check.is_active() {
                        modified.icon = if icon_text.is_empty() {
                            None
                        } else {
                            Some(icon_text.clone())
                        };
                    }
                    if !field_changes.is_empty() {
                        apply_connection_fields(&mut modified, &field_changes);
                    }
                    // Non-SSH connections are skipped only for the SSH-specific fields
                    let ssh_skipped =
                        !ssh_changes.is_empty() && !apply_ssh_flags(&mut modified, ssh_changes);
                    if ssh_skipped {
                        skipped += 1;
                        // Only SSH options were ticked: the connection is unchanged, so
                        // it is neither saved (no new `updated_at`, no sync export) nor
                        // counted as updated.
                        if !other_fields_checked {
                            continue;
                        }
                    }
                    if state_mut.update_connection(*conn_id, modified).is_ok() {
                        let moved = if group_check.is_active() && original.group_id != target_group
                        {
                            state_mut.move_connection_to_group(*conn_id, target_group)
                        } else {
                            Ok(())
                        };
                        if let Err(e) = &moved {
                            tracing::warn!(%conn_id, error = %e, "Batch Edit: group change failed");
                        }
                        let applied = moved.is_ok();
                        snapshot.push(original);
                        updated += usize::from(applied);
                    }
                }
            });
            state_mut.absorb_local_route_change(&route_before);
        }

        let message = if skipped > 0 {
            i18n_f(
                "Updated {}, skipped {} non-SSH",
                &[&updated.to_string(), &skipped.to_string()],
            )
        } else {
            ni18n_f(
                "Updated {} connection",
                "Updated {} connections",
                plural_count(updated),
                &[&updated.to_string()],
            )
        };
        let toast = crate::toast::plain_toast(&message);
        toast.set_button_label(Some(&i18n("Undo")));
        // Longer timeout for bulk operations — give the user more time to notice
        toast.set_timeout(10);
        let undo_state = state_clone.clone();
        let undo_sidebar = sidebar_clone.clone();
        toast.connect_button_clicked(move |_| {
            if let Ok(mut state_mut) = undo_state.try_borrow_mut() {
                let route_before = state_mut.remembered_route_snapshot();
                state_mut.with_persist_batch(|state_mut| {
                    for original in &snapshot {
                        // Restore everything but the group, then move back through
                        // the path that also moves the Vault entry.
                        let current_group =
                            state_mut.get_connection(original.id).map(|c| c.group_id);
                        let mut restored = original.clone();
                        if let Some(group_id) = current_group {
                            restored.group_id = group_id;
                        }
                        let _ = state_mut.update_connection(original.id, restored);
                        if current_group.is_some_and(|group_id| group_id != original.group_id) {
                            let _ =
                                state_mut.move_connection_to_group(original.id, original.group_id);
                        }
                    }
                });
                state_mut.absorb_local_route_change(&route_before);
            }
            MainWindow::reload_sidebar_preserving_state(&undo_state, &undo_sidebar);
        });
        toast_overlay.add_toast(toast);

        // Defer sidebar reload so the dialog closes without jank
        let state = state_clone.clone();
        let sidebar = sidebar_clone.clone();
        let dialog = dialog_clone.clone();
        glib::idle_add_local_once(move || {
            MainWindow::reload_sidebar_preserving_state(&state, &sidebar);
            // Past the discard guard: the edits were applied.
            dialog.force_close();
        });
        let _ = &parent_window;
    });

    let guarded = dialog.downgrade();
    crate::dialogs::widgets::guard_unsaved_changes(&dialog, move || {
        guarded
            .upgrade()
            .and_then(|d| crate::dialogs::widgets::widget_tree_signature(&d))
    });
    dialog.present(Some(window));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_use_the_singular_form_for_one_connection() {
        assert_eq!(edit_title(1), "Edit 1 Connection");
        assert_eq!(edit_title(3), "Edit 3 Connections");
        assert_eq!(will_change_label(1), "Will change 1 connection");
        assert_eq!(will_change_label(0), "Will change 0 connections");
    }

    fn flags(x11: Option<bool>, agent: Option<bool>, comp: Option<bool>) -> SshFlagChanges {
        SshFlagChanges {
            x11_forwarding: x11,
            agent_forwarding: agent,
            compression: comp,
        }
    }

    #[test]
    fn ssh_flags_change_only_checked() {
        let mut c = Connection::new_ssh("a".into(), "h".into(), 22);
        assert!(apply_ssh_flags(&mut c, flags(Some(true), None, Some(true))));
        let ProtocolConfig::Ssh(cfg) = &c.protocol_config else {
            panic!("not ssh")
        };
        assert!(cfg.x11_forwarding && cfg.compression);
        assert!(!cfg.agent_forwarding);
    }

    #[test]
    fn ssh_flags_apply_to_sftp() {
        let mut c = Connection::new_ssh("a".into(), "h".into(), 22);
        if let ProtocolConfig::Ssh(cfg) = c.protocol_config.clone() {
            c.protocol_config = ProtocolConfig::Sftp(cfg);
        }
        assert!(apply_ssh_flags(&mut c, flags(None, Some(true), None)));
    }

    #[test]
    fn ssh_flags_skip_non_ssh() {
        let mut c = Connection::new_rdp("r".into(), "h".into(), 3389);
        let before = c.clone();
        assert!(!apply_ssh_flags(
            &mut c,
            flags(Some(true), Some(true), Some(true))
        ));
        assert_eq!(c.protocol_config, before.protocol_config);
    }

    #[test]
    fn connection_fields_change_only_checked() {
        let mut c = Connection::new_rdp("r".into(), "h".into(), 3389);
        c.username = Some("old".into());
        apply_connection_fields(
            &mut c,
            &ConnectionFieldChanges {
                port: Some(3390),
                ..Default::default()
            },
        );
        assert_eq!((c.port, c.username.as_deref()), (3390, Some("old")));
    }

    #[test]
    fn empty_username_clears() {
        let mut c = Connection::new_ssh("a".into(), "h".into(), 22);
        c.username = Some("old".into());
        apply_connection_fields(
            &mut c,
            &ConnectionFieldChanges {
                username: Some(String::new()),
                ..Default::default()
            },
        );
        assert_eq!(c.username, None);
        assert_eq!(c.port, 22);
    }

    #[test]
    fn port_is_validated() {
        assert_eq!(validated_port(22.0), Some(22));
        assert_eq!(validated_port(65535.0), Some(65535));
        assert_eq!(validated_port(0.0), None);
        assert_eq!(validated_port(65536.0), None);
        assert_eq!(validated_port(22.5), None);
    }

    fn id() -> Uuid {
        Uuid::new_v4()
    }

    /// root(g1) > sub(g2) > deep(g3); connections: a in root, b in sub, c in deep, d elsewhere.
    struct Tree {
        groups: Vec<(Uuid, Option<Uuid>)>,
        conns: Vec<(Uuid, Option<Uuid>)>,
        g: [Uuid; 3],
        c: [Uuid; 4],
    }

    fn tree() -> Tree {
        let g = [id(), id(), id()];
        let other = id();
        let c = [id(), id(), id(), id()];
        Tree {
            groups: vec![
                (g[0], None),
                (g[1], Some(g[0])),
                (g[2], Some(g[1])),
                (other, None),
            ],
            conns: vec![
                (c[0], Some(g[0])),
                (c[1], Some(g[1])),
                (c[2], Some(g[2])),
                (c[3], Some(other)),
            ],
            g,
            c,
        }
    }

    #[test]
    fn groups_are_ignored_without_expansion() {
        let t = tree();
        let sel = [t.g[0], t.c[3]];
        assert_eq!(
            resolve_targets(&sel, &t.conns, &t.groups, None),
            vec![t.c[3]]
        );
    }

    #[test]
    fn one_level_takes_direct_children_only() {
        let t = tree();
        let out = resolve_targets(&[t.g[0]], &t.conns, &t.groups, Some(GroupDepth::OneLevel));
        assert_eq!(out, vec![t.c[0]]);
    }

    #[test]
    fn all_levels_takes_every_descendant_and_nothing_else() {
        let t = tree();
        let mut out = resolve_targets(&[t.g[0]], &t.conns, &t.groups, Some(GroupDepth::AllLevels));
        out.sort();
        let mut want = vec![t.c[0], t.c[1], t.c[2]];
        want.sort();
        assert_eq!(out, want);
        assert!(!out.contains(&t.c[3]));
    }

    #[test]
    fn a_parent_cycle_terminates_without_duplicates() {
        let (g1, g2, c) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let groups = [(g1, Some(g2)), (g2, Some(g1))];
        let conns = [(c, Some(g2))];
        let out = resolve_targets(&[g1], &conns, &groups, Some(GroupDepth::AllLevels));
        assert_eq!(out, vec![c]);
    }

    #[test]
    fn selected_connection_inside_selected_group_counts_once() {
        let t = tree();
        let out = resolve_targets(
            &[t.g[1], t.c[2], t.c[1]],
            &t.conns,
            &t.groups,
            Some(GroupDepth::AllLevels),
        );
        assert_eq!(out.len(), 2);
    }
}
