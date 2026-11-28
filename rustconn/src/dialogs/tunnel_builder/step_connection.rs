//! Step 1: Connection & Name page for the Tunnel Builder wizard
//!
//! Provides SSH connection selection, tunnel name input, jump host override,
//! and a live `TunnelPathDiagram` preview. Both the connection and jump-host
//! pickers are type-to-search `DropDown`s (same pattern as the connection
//! editor), so a long connection list filters as the user types.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk4::prelude::*;
use gtk4::{Box as GtkBox, DropDown, Orientation, StringList};
use libadwaita as adw;
use rustconn_core::models::{Connection, ProtocolConfig, ProtocolType};
use uuid::Uuid;

use super::TunnelPathDiagram;
use crate::i18n::i18n;
use crate::state::SharedAppState;

/// Step 1 page — Connection & Name selection
///
/// Displays tunnel name entry, SSH connection picker with type-to-search,
/// jump host override, "New SSH Connection" button, and a live path diagram.
#[expect(dead_code, reason = "Fields kept for GTK widget lifecycle")]
pub struct StepConnectionPage {
    pub page: adw::NavigationPage,
    state: SharedAppState,
    // Widgets
    name_row: adw::EntryRow,
    connection_dropdown: DropDown,
    jump_host_dropdown: DropDown,
    new_connection_btn: gtk4::Button,
    next_button: gtk4::Button,
    diagram: TunnelPathDiagram,
    // Empty state
    empty_state: adw::StatusPage,
    content_box: GtkBox,
    // Data
    /// SSH connection IDs in dropdown-model order
    connection_ids: Rc<RefCell<Vec<Uuid>>>,
    /// All SSH connections (cached on page creation / refresh)
    all_ssh_connections: Rc<RefCell<Vec<Connection>>>,
    /// Jump host IDs (first entry = None for "(None)")
    jump_host_ids: Rc<RefCell<Vec<Option<Uuid>>>>,
    // Callbacks
    on_next: Rc<RefCell<Option<Box<dyn Fn()>>>>,
    on_new_connection: Rc<RefCell<Option<Box<dyn Fn()>>>>,
}

impl StepConnectionPage {
    /// Creates the Step 1 page
    #[must_use]
    pub fn new(state: SharedAppState) -> Self {
        let on_next: Rc<RefCell<Option<Box<dyn Fn()>>>> = Rc::new(RefCell::new(None));
        let on_new_connection: Rc<RefCell<Option<Box<dyn Fn()>>>> = Rc::new(RefCell::new(None));
        let connection_ids: Rc<RefCell<Vec<Uuid>>> = Rc::new(RefCell::new(Vec::new()));
        let all_ssh_connections: Rc<RefCell<Vec<Connection>>> = Rc::new(RefCell::new(Vec::new()));
        let jump_host_ids: Rc<RefCell<Vec<Option<Uuid>>>> = Rc::new(RefCell::new(Vec::new()));

        // Main content
        let content_box = GtkBox::new(Orientation::Vertical, 12);
        content_box.set_margin_top(12);
        content_box.set_margin_bottom(12);
        content_box.set_margin_start(12);
        content_box.set_margin_end(12);

        // === General group (tunnel name) ===
        let general_group = adw::PreferencesGroup::builder()
            .title(i18n("General"))
            .build();

        let name_row = adw::EntryRow::builder().title(i18n("Tunnel Name")).build();
        general_group.add(&name_row);
        content_box.append(&general_group);

        // === SSH Connection group ===
        let connection_group = adw::PreferencesGroup::builder()
            .title(i18n("SSH Connection"))
            .build();

        // Type-to-search DropDown for the target connection. GTK handles the
        // filtering internally once an expression is installed, so there is no
        // separate search entry or per-keystroke model rebuild. It is added to
        // the group as a full-width widget rather than as the suffix of a
        // titled ActionRow: connection display strings ("name (user@host)") are
        // long, and a long suffix crushes the row title down to a one-char-wide
        // column that wraps vertically. The group's own "SSH Connection" title
        // already labels it, so no per-row title is needed.
        let connection_dropdown = DropDown::new(
            Some(StringList::new(&[] as &[&str])),
            gtk4::Expression::NONE,
        );
        connection_dropdown.set_hexpand(true);
        crate::dialogs::widgets::enable_string_search(&connection_dropdown);
        connection_group.add(&connection_dropdown);
        content_box.append(&connection_group);

        // Jump host override
        let jump_host_group = adw::PreferencesGroup::builder()
            .title(i18n("Jump Host"))
            .description(i18n("Override bastion/proxy host"))
            .build();

        // Full-width in its group for the same reason as the connection
        // picker: a long jump-host name as an ActionRow suffix would crush the
        // row title. The group title ("Jump Host") + description already label
        // it, so a per-row title is redundant.
        let jump_host_dropdown = DropDown::new(
            Some(StringList::new(&[i18n("(None)").as_str()])),
            gtk4::Expression::NONE,
        );
        jump_host_dropdown.set_selected(0);
        jump_host_dropdown.set_hexpand(true);
        crate::dialogs::widgets::enable_string_search(&jump_host_dropdown);
        // The group title is not the dropdown's label, so name it for Orca.
        jump_host_dropdown
            .update_property(&[gtk4::accessible::Property::Label(&i18n("Jump Host"))]);
        jump_host_group.add(&jump_host_dropdown);

        // "New SSH Connection" button
        let new_connection_btn = gtk4::Button::builder()
            .label(i18n("New SSH Connection"))
            .css_classes(["flat"])
            .build();
        new_connection_btn.set_tooltip_text(Some(&i18n("Create a new SSH connection")));
        new_connection_btn.update_property(&[gtk4::accessible::Property::Label(&i18n(
            "Create a new SSH connection",
        ))]);

        let btn_box = GtkBox::new(Orientation::Horizontal, 0);
        btn_box.set_margin_top(6);
        btn_box.set_halign(gtk4::Align::Start);
        btn_box.append(&new_connection_btn);

        content_box.append(&jump_host_group);
        content_box.append(&btn_box);

        // === Path Preview ===
        let diagram = TunnelPathDiagram::new();
        diagram.hide_status();

        let diagram_box = GtkBox::new(Orientation::Vertical, 0);
        diagram_box.set_margin_top(12);
        diagram_box.append(diagram.widget());
        content_box.append(&diagram_box);

        // === Empty state (shown when no SSH connections exist) ===
        let empty_state = adw::StatusPage::builder()
            .icon_name("network-server-symbolic")
            .title(i18n("No SSH connections available"))
            .description(i18n("Create an SSH connection first to set up a tunnel"))
            .vexpand(true)
            .visible(false)
            .build();

        let empty_btn = gtk4::Button::builder()
            .label(i18n("New SSH Connection"))
            .css_classes(["suggested-action", "pill"])
            .halign(gtk4::Align::Center)
            .build();
        empty_state.set_child(Some(&empty_btn));

        // === Layout assembly ===
        let outer_box = GtkBox::new(Orientation::Vertical, 0);
        outer_box.append(&content_box);
        outer_box.append(&empty_state);

        let clamp = adw::Clamp::builder()
            .maximum_size(600)
            .child(&outer_box)
            .build();

        let scrolled = gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .vscrollbar_policy(gtk4::PolicyType::Automatic)
            .child(&clamp)
            .vexpand(true)
            .build();

        // Footer with Next button
        let footer = GtkBox::new(Orientation::Horizontal, 12);
        footer.set_margin_top(6);
        footer.set_margin_bottom(6);
        footer.set_margin_start(12);
        footer.set_margin_end(12);

        let spacer = GtkBox::new(Orientation::Horizontal, 0);
        spacer.set_hexpand(true);
        footer.append(&spacer);

        let next_button = gtk4::Button::with_label(&i18n("Next"));
        next_button.add_css_class("suggested-action");
        next_button.set_receives_default(true);
        next_button.set_sensitive(false);
        footer.append(&next_button);

        let toolbar_view = adw::ToolbarView::new();
        toolbar_view.add_top_bar(&adw::HeaderBar::new());
        toolbar_view.set_content(Some(&scrolled));
        toolbar_view.add_bottom_bar(&footer);

        let page = adw::NavigationPage::builder()
            .title(i18n("New Tunnel"))
            .child(&toolbar_view)
            .build();

        // === Wire signals ===

        // Next button
        let on_next_clone = on_next.clone();
        next_button.connect_clicked(move |_| {
            if let Some(ref cb) = *on_next_clone.borrow() {
                cb();
            }
        });

        // "New SSH Connection" button (main)
        let on_new_conn_clone = on_new_connection.clone();
        new_connection_btn.connect_clicked(move |_| {
            if let Some(ref cb) = *on_new_conn_clone.borrow() {
                cb();
            }
        });

        // "New SSH Connection" button (empty state)
        let on_new_conn_clone2 = on_new_connection.clone();
        empty_btn.connect_clicked(move |_| {
            if let Some(ref cb) = *on_new_conn_clone2.borrow() {
                cb();
            }
        });

        let page_obj = Self {
            page,
            state,
            name_row,
            connection_dropdown,
            jump_host_dropdown,
            new_connection_btn,
            next_button,
            diagram,
            empty_state,
            content_box,
            connection_ids,
            all_ssh_connections,
            jump_host_ids,
            on_next,
            on_new_connection,
        };

        // Load initial data
        page_obj.refresh_connections();

        // Wire validation on name change
        let next_btn_v = page_obj.next_button.clone();
        let conn_ids_v = page_obj.connection_ids.clone();
        let conn_dd_v = page_obj.connection_dropdown.clone();
        let name_row_v = page_obj.name_row.clone();
        page_obj.name_row.connect_changed(move |_| {
            let name_valid = Self::validate_name(&name_row_v);
            let conn_valid = Self::validate_connection(&conn_dd_v, &conn_ids_v);
            next_btn_v.set_sensitive(name_valid && conn_valid);
        });

        // Wire validation + diagram update on connection selection change
        let next_btn_c = page_obj.next_button.clone();
        let conn_ids_c = page_obj.connection_ids.clone();
        let name_row_c = page_obj.name_row.clone();
        let diagram_c = page_obj.diagram.clone();
        let state_c = page_obj.state.clone();
        let jump_host_ids_c = page_obj.jump_host_ids.clone();
        let jump_host_dd_c = page_obj.jump_host_dropdown.clone();
        page_obj
            .connection_dropdown
            .connect_selected_notify(move |dd| {
                let name_valid = Self::validate_name(&name_row_c);
                let conn_valid = Self::validate_connection(dd, &conn_ids_c);
                next_btn_c.set_sensitive(name_valid && conn_valid);

                // Update diagram with new connection
                let bastion = Self::resolve_bastion_from_widgets(
                    &state_c,
                    &jump_host_dd_c,
                    &jump_host_ids_c,
                    dd,
                    &conn_ids_c,
                );
                let target = Self::resolve_target_from_widgets(&state_c, dd, &conn_ids_c);
                diagram_c.update(None, bastion.as_deref(), target.as_deref(), None, None);
            });

        // Wire diagram update on jump host selection change
        let diagram_j = page_obj.diagram.clone();
        let state_j = page_obj.state.clone();
        let jump_host_ids_j = page_obj.jump_host_ids.clone();
        let conn_dd_j = page_obj.connection_dropdown.clone();
        let conn_ids_j = page_obj.connection_ids.clone();
        page_obj
            .jump_host_dropdown
            .connect_selected_notify(move |jh_dd| {
                let bastion = Self::resolve_bastion_from_widgets(
                    &state_j,
                    jh_dd,
                    &jump_host_ids_j,
                    &conn_dd_j,
                    &conn_ids_j,
                );
                let target = Self::resolve_target_from_widgets(&state_j, &conn_dd_j, &conn_ids_j);
                diagram_j.update(None, bastion.as_deref(), target.as_deref(), None, None);
            });

        page_obj
    }

    /// Registers a callback for the "Next" button
    pub fn connect_next<F: Fn() + 'static>(&self, f: F) {
        *self.on_next.borrow_mut() = Some(Box::new(f));
    }

    /// Registers a callback for the "New SSH Connection" button
    pub fn connect_new_connection<F: Fn() + 'static>(&self, f: F) {
        *self.on_new_connection.borrow_mut() = Some(Box::new(f));
    }

    /// Pre-populates the page with an existing connection (edit mode)
    pub fn set_connection(&self, conn: &Connection) {
        // Find the connection in the list and select it
        let ids = self.connection_ids.borrow();
        if let Some(idx) = ids.iter().position(|id| *id == conn.id) {
            self.connection_dropdown.set_selected(idx as u32);
        }
    }

    /// Sets the tunnel name
    pub fn set_tunnel_name(&self, name: &str) {
        self.name_row.set_text(name);
    }

    /// Sets the page title (e.g., "Edit Tunnel" in edit mode)
    pub fn set_title(&self, title: &str) {
        self.page.set_title(title);
    }

    /// Returns the selected SSH connection ID, if any
    #[must_use]
    pub fn selected_connection_id(&self) -> Option<Uuid> {
        let idx = self.connection_dropdown.selected() as usize;
        let ids = self.connection_ids.borrow();
        ids.get(idx).copied()
    }

    /// Returns the entered tunnel name
    #[must_use]
    pub fn tunnel_name(&self) -> String {
        self.name_row.text().trim().to_string()
    }

    /// Returns the selected bastion/jump host connection, if any
    #[must_use]
    pub fn bastion_connection(&self) -> Option<Connection> {
        // First check manual jump host override
        let jump_idx = self.jump_host_dropdown.selected() as usize;
        let jh_ids_ref = self.jump_host_ids.borrow();
        if let Some(Some(bastion_id)) = jh_ids_ref.get(jump_idx) {
            let state_ref = self.state.borrow();
            return state_ref.get_connection(*bastion_id).cloned();
        }

        // Then check selected connection's jump_host_id
        if let Some(conn_id) = self.selected_connection_id() {
            let state_ref = self.state.borrow();
            if let Some(conn) = state_ref.get_connection(conn_id)
                && let ProtocolConfig::Ssh(ref ssh_cfg) = conn.protocol_config
                && let Some(jh_id) = ssh_cfg.jump_host_id
            {
                return state_ref.get_connection(jh_id).cloned();
            }
        }

        None
    }

    /// Refreshes the connection lists from state
    pub fn refresh_connections(&self) {
        let ssh_connections = {
            let state_ref = self.state.borrow();
            let mut conns: Vec<Connection> = state_ref
                .list_connections()
                .into_iter()
                .filter(|c| c.protocol == ProtocolType::Ssh)
                .cloned()
                .collect();
            conns.sort_by_key(|c| c.name.to_lowercase());
            conns
        };

        let is_empty = ssh_connections.is_empty();
        *self.all_ssh_connections.borrow_mut() = ssh_connections;

        // Show/hide empty state. The footer's Next button is hidden together
        // with the content so the empty-state CTA is the page's only visible
        // suggested action (GNOME HIG: one primary action per page).
        self.empty_state.set_visible(is_empty);
        self.content_box.set_visible(!is_empty);
        self.next_button.set_visible(!is_empty);

        self.populate_connections();
        self.populate_jump_hosts(&[]);
    }

    /// Populates the connection DropDown with all SSH connections
    fn populate_connections(&self) {
        let all = self.all_ssh_connections.borrow();
        let mut ids = Vec::with_capacity(all.len());
        let mut names = Vec::with_capacity(all.len());

        for conn in all.iter() {
            ids.push(conn.id);
            let display = if let Some(ref user) = conn.username {
                format!("{} ({}@{})", conn.name, user, conn.host)
            } else {
                format!("{} ({})", conn.name, conn.host)
            };
            names.push(display);
        }

        let strings: Vec<&str> = names.iter().map(String::as_str).collect();
        let model = StringList::new(&strings);
        self.connection_dropdown.set_model(Some(&model));
        if !ids.is_empty() {
            self.connection_dropdown.set_selected(0);
        }
        *self.connection_ids.borrow_mut() = ids;
    }

    /// Populates the jump host DropDown with "(None)" + the SSH connections that
    /// can serve as a gateway, each named with its group (issue #465)
    ///
    /// `keep` names gateways to list even if their connection opted out of the
    /// pickers: the one a tunnel being edited already routes through.
    fn populate_jump_hosts(&self, keep: &[Uuid]) {
        let all_conns = self.all_ssh_connections.borrow();
        let groups = self.state.borrow().list_groups_owned();
        let (ids, names): (Vec<Option<Uuid>>, Vec<String>) =
            crate::dialogs::widgets::jump_host_choices(&all_conns, &groups, keep)
                .into_iter()
                .unzip();
        let strings: Vec<&str> = names.iter().map(String::as_str).collect();
        let model = StringList::new(&strings);
        self.jump_host_dropdown.set_model(Some(&model));
        self.jump_host_dropdown.set_selected(0);
        *self.jump_host_ids.borrow_mut() = ids;
    }

    /// Validates the tunnel name (1–128 chars)
    fn validate_name(name_row: &adw::EntryRow) -> bool {
        let text = name_row.text();
        let trimmed = text.trim();
        let len = trimmed.len();
        let valid = (1..=128).contains(&len);

        if !valid && !trimmed.is_empty() {
            name_row.add_css_class("error");
        } else {
            name_row.remove_css_class("error");
        }

        valid
    }

    /// Validates that a connection is selected
    fn validate_connection(dropdown: &DropDown, connection_ids: &Rc<RefCell<Vec<Uuid>>>) -> bool {
        let ids = connection_ids.borrow();
        let idx = dropdown.selected() as usize;
        idx < ids.len()
    }

    /// Updates the embedded diagram with current selections
    pub fn update_diagram(&self) {
        let bastion_label = self.resolve_bastion_label();
        let target_label = self.resolve_target_label();

        self.diagram.update(
            None, // local_port not known at step 1
            bastion_label.as_deref(),
            target_label.as_deref(),
            None, // target_port not known at step 1
            None, // direction not known at step 1
        );
    }

    /// Resolves the bastion host label from jump host override or connection's jump_host_id/proxy_jump
    fn resolve_bastion_label(&self) -> Option<String> {
        // First check manual jump host override
        let jump_idx = self.jump_host_dropdown.selected() as usize;
        let jh_ids_ref = self.jump_host_ids.borrow();
        if let Some(Some(bastion_id)) = jh_ids_ref.get(jump_idx) {
            let state_ref = self.state.borrow();
            if let Some(bastion_conn) = state_ref.get_connection(*bastion_id) {
                return Some(format!("{} ({})", bastion_conn.name, bastion_conn.host));
            }
        }

        // Then check selected connection's jump_host_id or proxy_jump
        if let Some(conn_id) = self.selected_connection_id() {
            let state_ref = self.state.borrow();
            if let Some(conn) = state_ref.get_connection(conn_id)
                && let ProtocolConfig::Ssh(ref ssh_cfg) = conn.protocol_config
            {
                // Check jump_host_id first
                if let Some(jh_id) = ssh_cfg.jump_host_id
                    && let Some(jh_conn) = state_ref.get_connection(jh_id)
                {
                    return Some(format!("{} ({})", jh_conn.name, jh_conn.host));
                }
                // Fall back to proxy_jump string
                if let Some(ref pj) = ssh_cfg.proxy_jump {
                    return Some(pj.clone());
                }
            }
        }

        None
    }

    /// Resolves the target host label from the selected connection
    fn resolve_target_label(&self) -> Option<String> {
        if let Some(conn_id) = self.selected_connection_id() {
            let state_ref = self.state.borrow();
            if let Some(conn) = state_ref.get_connection(conn_id) {
                return Some(conn.host.clone());
            }
        }
        None
    }

    /// Sets the jump host override to a specific connection ID
    pub fn set_jump_host(&self, connection_id: Option<Uuid>) {
        let Some(target_id) = connection_id else {
            self.jump_host_dropdown.set_selected(0);
            return;
        };
        let listed = self.jump_host_ids.borrow().contains(&Some(target_id));
        if !listed {
            // The gateway opted out of the pickers; list it anyway, or the tunnel
            // would silently lose it.
            self.populate_jump_hosts(&[target_id]);
        }
        let position = self
            .jump_host_ids
            .borrow()
            .iter()
            .position(|id| *id == Some(target_id));
        if let Some(idx) = position {
            self.jump_host_dropdown.set_selected(idx as u32);
        }
    }

    /// Resolves bastion label from widget state (static version for signal closures)
    fn resolve_bastion_from_widgets(
        state: &SharedAppState,
        jump_host_dropdown: &DropDown,
        jump_host_ids: &Rc<RefCell<Vec<Option<Uuid>>>>,
        conn_dropdown: &DropDown,
        conn_ids: &Rc<RefCell<Vec<Uuid>>>,
    ) -> Option<String> {
        // First check manual jump host override
        let jump_idx = jump_host_dropdown.selected() as usize;
        let jh_ids = jump_host_ids.borrow();
        if let Some(Some(bastion_id)) = jh_ids.get(jump_idx) {
            let state_ref = state.borrow();
            if let Some(bastion_conn) = state_ref.get_connection(*bastion_id) {
                return Some(bastion_conn.host.clone());
            }
        }

        // Then check selected connection's jump_host_id or proxy_jump
        let idx = conn_dropdown.selected() as usize;
        let ids = conn_ids.borrow();
        if let Some(conn_id) = ids.get(idx) {
            let state_ref = state.borrow();
            if let Some(conn) = state_ref.get_connection(*conn_id)
                && let ProtocolConfig::Ssh(ref ssh_cfg) = conn.protocol_config
            {
                if let Some(jh_id) = ssh_cfg.jump_host_id
                    && let Some(jh_conn) = state_ref.get_connection(jh_id)
                {
                    return Some(jh_conn.host.clone());
                }
                if let Some(ref pj) = ssh_cfg.proxy_jump {
                    return Some(pj.clone());
                }
            }
        }

        None
    }

    /// Resolves target host label from widget state (static version for signal closures)
    fn resolve_target_from_widgets(
        state: &SharedAppState,
        conn_dropdown: &DropDown,
        conn_ids: &Rc<RefCell<Vec<Uuid>>>,
    ) -> Option<String> {
        let idx = conn_dropdown.selected() as usize;
        let ids = conn_ids.borrow();
        if let Some(conn_id) = ids.get(idx) {
            let state_ref = state.borrow();
            if let Some(conn) = state_ref.get_connection(*conn_id) {
                return Some(conn.host.clone());
            }
        }
        None
    }
}
