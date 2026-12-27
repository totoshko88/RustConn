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
use crate::i18n::{i18n, i18n_f};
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

/// Shows the batch edit dialog for the current sidebar selection.
///
/// Only connection items are edited; selected groups are ignored. With
/// fewer than two connections selected an informational alert is shown
/// instead (single items are edited via the regular connection dialog).
pub fn show_batch_edit_dialog(
    window: &gtk4::Window,
    state: &SharedAppState,
    sidebar: &SharedSidebar,
    toast_overlay: &adw::ToastOverlay,
) {
    let selected_ids = sidebar.get_selected_ids();

    // Keep only connections (selection may include groups)
    let connection_ids: Vec<Uuid> = if let Ok(state_ref) = state.try_borrow() {
        selected_ids
            .iter()
            .filter(|id| state_ref.get_connection(**id).is_some())
            .copied()
            .collect()
    } else {
        return;
    };

    if connection_ids.len() < 2 {
        alert::show_alert(
            window,
            &i18n("Batch Edit"),
            &i18n("Select two or more connections to edit them together."),
        );
        return;
    }

    let dialog = adw::Dialog::builder()
        .title(i18n_f(
            "Edit {} Connections",
            &[&connection_ids.len().to_string()],
        ))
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
        let mut paths: Vec<(Uuid, String)> = state_ref
            .list_groups()
            .iter()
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

    // Apply is enabled only when at least one field is checked
    let update_apply_sensitivity = {
        let apply_btn = apply_btn.clone();
        let group_check = group_check.clone();
        let tags_check = tags_check.clone();
        let icon_check = icon_check.clone();
        let username_check = username_check.clone();
        let port_check = port_check.clone();
        let ssh_checks = [&x11_check, &agent_check, &compression_check].map(Clone::clone);
        move || {
            apply_btn.set_sensitive(
                group_check.is_active()
                    || tags_check.is_active()
                    || icon_check.is_active()
                    || username_check.is_active()
                    || port_check.is_active()
                    || ssh_checks.iter().any(gtk4::CheckButton::is_active),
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

    let content = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
    content.set_margin_top(12);
    content.set_margin_bottom(12);
    content.set_margin_start(12);
    content.set_margin_end(12);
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
                    let moved = if group_check.is_active() && original.group_id != target_group {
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
            state_mut.absorb_local_route_change(&route_before);
        }

        let message = if skipped > 0 {
            i18n_f(
                "Updated {}, skipped {} non-SSH",
                &[&updated.to_string(), &skipped.to_string()],
            )
        } else {
            i18n_f("Updated {} connections", &[&updated.to_string()])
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
                for original in &snapshot {
                    // Restore everything but the group, then move back through
                    // the path that also moves the Vault entry.
                    let current_group = state_mut.get_connection(original.id).map(|c| c.group_id);
                    let mut restored = original.clone();
                    if let Some(group_id) = current_group {
                        restored.group_id = group_id;
                    }
                    let _ = state_mut.update_connection(original.id, restored);
                    if current_group.is_some_and(|group_id| group_id != original.group_id) {
                        let _ = state_mut.move_connection_to_group(original.id, original.group_id);
                    }
                }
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
            dialog.close();
        });
        let _ = &parent_window;
    });

    dialog.present(Some(window));
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
