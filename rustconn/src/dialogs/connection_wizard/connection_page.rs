//! Step 2: Connection details page
//!
//! Adaptive form that changes fields based on the selected protocol.
//! Includes Jump Host dropdown for protocols that support SSH tunneling.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use adw::prelude::*;
use gtk4::prelude::*;
use gtk4::{Box as GtkBox, Button, DropDown, Orientation, ScrolledWindow, StringList};
use libadwaita as adw;
use rustconn_core::models::ProtocolType;
use uuid::Uuid;

use crate::i18n::{i18n, i18n_f};
use crate::state::SharedAppState;

/// Marks `row` with the libadwaita error style while its value is not usable,
/// and tells assistive technology the same through the Invalid state.
fn mark_invalid(row: &adw::EntryRow, invalid: bool) {
    if invalid {
        row.add_css_class("error");
        row.upcast_ref::<gtk4::Widget>()
            .update_state(&[gtk4::accessible::State::Invalid(
                gtk4::AccessibleInvalidState::True,
            )]);
    } else {
        row.remove_css_class("error");
        row.upcast_ref::<gtk4::Widget>()
            .reset_state(gtk4::AccessibleState::Invalid);
    }
}

/// Connection details page — Step 2 of the wizard
#[expect(dead_code, reason = "Fields kept for GTK widget lifecycle")]
pub struct ConnectionPage {
    pub page: adw::NavigationPage,
    state: SharedAppState,
    // Shared widgets
    pub(super) name_row: adw::EntryRow,
    pub(super) host_row: adw::EntryRow,
    pub(super) port_row: adw::SpinRow,
    pub(super) username_row: adw::EntryRow,
    pub(super) domain_row: adw::EntryRow,
    /// Row wrapping [`Self::jump_host_dropdown`]; visibility is toggled per
    /// protocol on this row, the dropdown carries the model and selection.
    jump_host_row: adw::ActionRow,
    jump_host_dropdown: DropDown,
    /// SPICE unix socket path; empty means a network connection.
    spice_socket_row: adw::EntryRow,
    // Serial-specific
    device_row: adw::EntryRow,
    baud_row: adw::ComboRow,
    // Kubernetes-specific
    k8s_context_row: adw::EntryRow,
    k8s_namespace_row: adw::EntryRow,
    k8s_pod_row: adw::EntryRow,
    k8s_container_row: adw::EntryRow,
    // Zero Trust-specific
    zt_provider_row: adw::ComboRow,
    zt_command_row: adw::EntryRow,
    /// Custom Command: keep a local shell open once the command has finished.
    zt_keep_shell_row: adw::SwitchRow,
    zt_field1_row: adw::EntryRow,
    zt_field2_row: adw::EntryRow,
    zt_field3_row: adw::EntryRow,
    // Web-specific
    url_row: adw::EntryRow,
    // Info label
    info_label: gtk4::Label,
    // Groups
    connection_group: adw::PreferencesGroup,
    serial_group: adw::PreferencesGroup,
    k8s_group: adw::PreferencesGroup,
    zt_group: adw::PreferencesGroup,
    web_group: adw::PreferencesGroup,
    // Template grid for Custom Command mode
    templates_group: GtkBox,
    templates_flow: gtk4::FlowBox,
    // Navigation
    next_button: Button,
    on_next: Rc<RefCell<Option<Box<dyn Fn()>>>>,
    on_advanced: Rc<RefCell<Option<Box<dyn Fn()>>>>,
    // Jump host data
    jump_host_ids: Rc<RefCell<Vec<Option<Uuid>>>>,
    /// Destination group; position indexes [`Self::group_ids`], `None` is root.
    group_dropdown: DropDown,
    group_ids: Rc<Vec<Option<Uuid>>>,
    // Current protocol
    current_protocol: Rc<RefCell<Option<ProtocolType>>>,
    /// Whether the page is in Custom Command mode (see
    /// [`Self::set_custom_command_mode`]).
    custom_command: Rc<Cell<bool>>,
    /// Shows the Host, Port and Username rows the command needs and
    /// revalidates the page.
    sync_command_rows: Rc<dyn Fn()>,
}

impl ConnectionPage {
    /// Creates the connection details page
    #[must_use]
    pub fn new(state: SharedAppState) -> Self {
        let on_next: Rc<RefCell<Option<Box<dyn Fn()>>>> = Rc::new(RefCell::new(None));
        let on_advanced: Rc<RefCell<Option<Box<dyn Fn()>>>> = Rc::new(RefCell::new(None));
        let current_protocol: Rc<RefCell<Option<ProtocolType>>> = Rc::new(RefCell::new(None));

        let content_box = GtkBox::new(Orientation::Vertical, 12);
        content_box.set_margin_top(12);
        content_box.set_margin_bottom(12);
        content_box.set_margin_start(12);
        content_box.set_margin_end(12);

        let clamp = adw::Clamp::builder()
            .maximum_size(520)
            .child(&content_box)
            .build();

        // Info label (for MOSH/SFTP subtitles)
        let info_label = gtk4::Label::builder()
            .wrap(true)
            .css_classes(["dim-label"])
            .halign(gtk4::Align::Start)
            .visible(false)
            .build();
        content_box.append(&info_label);

        // === Connection group ===
        let connection_group = adw::PreferencesGroup::builder()
            .title(i18n("Connection"))
            .build();

        let name_row = adw::EntryRow::builder().title(i18n("Name")).build();
        name_row.set_tooltip_text(Some(&i18n("Optional — auto-generated if empty")));
        connection_group.add(&name_row);

        let host_row = adw::EntryRow::builder().title(i18n("Host")).build();
        connection_group.add(&host_row);

        let port_adj = gtk4::Adjustment::new(22.0, 1.0, 65535.0, 1.0, 10.0, 0.0);
        let port_row = adw::SpinRow::builder()
            .title(i18n("Port"))
            .adjustment(&port_adj)
            .build();
        connection_group.add(&port_row);

        let current_user = std::env::var("USER")
            .or_else(|_| std::env::var("LOGNAME"))
            .unwrap_or_default();
        let username_row = adw::EntryRow::builder().title(i18n("Username")).build();
        if !current_user.is_empty() {
            username_row.set_tooltip_text(Some(&i18n_f("Default: {}", &[&current_user])));
        }
        username_row.set_visible(false);
        connection_group.add(&username_row);

        let domain_row = adw::EntryRow::builder()
            .title(i18n("Domain"))
            .visible(false)
            .build();
        connection_group.add(&domain_row);

        // Jump Host: a DropDown (not a ComboRow) so type-to-search filters a
        // long connection list, matching the connection-editor pickers.
        let jump_host_dropdown = DropDown::new(
            Some(StringList::new(&[i18n("(None)").as_str()])),
            gtk4::Expression::NONE,
        );
        jump_host_dropdown.set_selected(0);
        jump_host_dropdown.set_valign(gtk4::Align::Center);
        jump_host_dropdown.set_size_request(200, -1);
        jump_host_dropdown.set_hexpand(false);
        crate::dialogs::widgets::enable_string_search(&jump_host_dropdown);
        // A row suffix is not labelled by the row title, so name it for Orca.
        jump_host_dropdown
            .update_property(&[gtk4::accessible::Property::Label(&i18n("Jump Host"))]);

        let jump_host_row = adw::ActionRow::builder()
            .title(i18n("Jump Host"))
            .subtitle(i18n("Connect via SSH tunnel"))
            .visible(false)
            .build();
        jump_host_row.add_suffix(&jump_host_dropdown);
        connection_group.add(&jump_host_row);

        // SPICE only. Same wording as the Advanced dialog's socket field; the
        // row stays empty for a network connection.
        let spice_socket_row = adw::EntryRow::builder()
            .title(i18n("Socket Path"))
            .tooltip_text(i18n("Path to SPICE unix socket file"))
            .visible(false)
            .build();
        connection_group.add(&spice_socket_row);

        // Group: the same list and widget as the connection editor's Group
        // row, so a DropDown with type-to-search. Shown for every protocol;
        // `connection_group` is visible on each branch of this page.
        let group_choices = {
            let state_ref = state.borrow();
            crate::dialogs::widgets::group_choices(&state_ref.list_groups_owned())
        };
        let (group_ids, group_names): (Vec<Option<Uuid>>, Vec<String>) =
            group_choices.into_iter().unzip();
        let group_strs: Vec<&str> = group_names.iter().map(String::as_str).collect();
        let group_dropdown =
            DropDown::new(Some(StringList::new(&group_strs)), gtk4::Expression::NONE);
        group_dropdown.set_selected(0);
        group_dropdown.set_valign(gtk4::Align::Center);
        crate::dialogs::widgets::enable_string_search(&group_dropdown);
        let group_row = adw::ActionRow::builder().title(i18n("Group")).build();
        group_row.add_suffix(&group_dropdown);
        // A row suffix is not labelled by the row title, so name it for Orca.
        crate::utils::set_labelled_by(&group_dropdown, &group_row);
        connection_group.add(&group_row);
        let group_ids = Rc::new(group_ids);

        content_box.append(&connection_group);
        // Why a Custom Command value is refused: the red row alone does not
        // say it, and the rule was only in a tooltip.
        let command_error = gtk4::Label::builder()
            .wrap(true)
            .xalign(0.0)
            .visible(false)
            .css_classes(["error"])
            .build();
        content_box.append(&command_error);

        // === Serial group ===
        let serial_group = adw::PreferencesGroup::builder()
            .title(i18n("Serial Connection"))
            .visible(false)
            .build();

        let device_row = adw::EntryRow::builder()
            .title(i18n("Device"))
            .text("/dev/ttyUSB0")
            .build();
        serial_group.add(&device_row);

        let baud_model = StringList::new(&[
            "9600", "19200", "38400", "57600", "115200", "230400", "460800",
        ]);
        let baud_row = adw::ComboRow::builder()
            .title(i18n("Baud Rate"))
            .model(&baud_model)
            .selected(4)
            .build();
        serial_group.add(&baud_row);

        content_box.append(&serial_group);

        // === Kubernetes group ===
        let k8s_group = adw::PreferencesGroup::builder()
            .title(i18n("Kubernetes"))
            .visible(false)
            .build();

        let k8s_context_row = adw::EntryRow::builder().title(i18n("Context")).build();
        k8s_context_row.set_tooltip_text(Some(&i18n("Leave empty for current context")));
        k8s_group.add(&k8s_context_row);

        let k8s_namespace_row = adw::EntryRow::builder()
            .title(i18n("Namespace"))
            .text("default")
            .build();
        k8s_group.add(&k8s_namespace_row);

        let k8s_pod_row = adw::EntryRow::builder().title(i18n("Pod")).build();
        k8s_group.add(&k8s_pod_row);

        let k8s_container_row = adw::EntryRow::builder().title(i18n("Container")).build();
        k8s_container_row.set_tooltip_text(Some(&i18n("Leave empty for first container")));
        k8s_group.add(&k8s_container_row);

        content_box.append(&k8s_group);

        // === Zero Trust group ===
        let zt_group = adw::PreferencesGroup::builder()
            .title(i18n("Zero Trust"))
            .visible(false)
            .build();

        let zt_provider_strs: Vec<String> = vec![
            i18n("Custom Command"),
            "AWS SSM".to_string(),
            "GCP IAP".to_string(),
            "Azure Bastion".to_string(),
            "Azure SSH".to_string(),
            "Cloudflare Access".to_string(),
            "Teleport".to_string(),
            "Tailscale SSH".to_string(),
            "Boundary".to_string(),
            "Hoop.dev".to_string(),
        ];
        let zt_refs: Vec<&str> = zt_provider_strs.iter().map(String::as_str).collect();
        let zt_provider_model = StringList::new(&zt_refs);
        let zt_provider_row = adw::ComboRow::builder()
            .title(i18n("Provider"))
            .subtitle(i18n("Run any command for connection"))
            .model(&zt_provider_model)
            .selected(0)
            .build();
        zt_group.add(&zt_provider_row);

        let zt_command_row = adw::EntryRow::builder().title(i18n("Command")).build();
        // A template placeholder only resolves once the matching variable
        // exists, so say where it comes from (#151). The CLI example itself is
        // literal — intentionally not wrapped in i18n().
        zt_command_row.set_tooltip_text(Some(&format!(
            "cloudflared access ssh --hostname ...\n\n{}",
            i18n(
                "Placeholders such as ${id} are taken from the local variables on the Data tab; ${host}, ${port}, ${username} and ${name} come from the connection itself",
            )
        )));
        zt_group.add(&zt_command_row);

        let zt_keep_shell_row = adw::SwitchRow::builder()
            .title(i18n("Keep Shell Open"))
            .subtitle(i18n(
                "Run the command in a local shell that stays open afterwards",
            ))
            .build();
        zt_group.add(&zt_keep_shell_row);
        // The switch belongs to the command, so it shows and hides with it.
        zt_command_row
            .bind_property("visible", &zt_keep_shell_row, "visible")
            .sync_create()
            .build();

        let zt_field1_row = adw::EntryRow::builder().visible(false).build();
        zt_group.add(&zt_field1_row);
        let zt_field2_row = adw::EntryRow::builder().visible(false).build();
        zt_group.add(&zt_field2_row);
        let zt_field3_row = adw::EntryRow::builder().visible(false).build();
        zt_group.add(&zt_field3_row);

        content_box.append(&zt_group);

        // === Web group ===
        let web_group = adw::PreferencesGroup::builder()
            .title(i18n("Web Bookmark"))
            .visible(false)
            .build();

        let url_row = adw::EntryRow::builder()
            .title(i18n("URL"))
            .text("https://")
            .build();
        web_group.add(&url_row);

        content_box.append(&web_group);

        // Create next_button early so template buttons can reference it
        let next_button = Button::with_label(&i18n("Next"));
        next_button.add_css_class("suggested-action");
        next_button.set_sensitive(false);

        // Custom Command mode: the command decides which of Host, Port and
        // Username the user is asked for, and what must be valid to go on.
        let custom_command = Rc::new(Cell::new(false));
        let revalidate: Rc<dyn Fn()> = {
            let next_btn_v = next_button.clone();
            let host_row_v = host_row.clone();
            let username_row_v = username_row.clone();
            let command_row_v = zt_command_row.clone();
            let socket_row_v = spice_socket_row.clone();
            let current_protocol_v = current_protocol.clone();
            let custom_v = custom_command.clone();
            let command_error_v = command_error.clone();
            Rc::new(move || {
                let proto = *current_protocol_v.borrow();
                if custom_v.get() && proto == Some(ProtocolType::ZeroTrust) {
                    let command = command_row_v.text();
                    let mut valid = true;
                    let mut reasons = Vec::new();
                    if rustconn_core::dialog_utils::command_uses_placeholder(&command, "host") {
                        let ok =
                            rustconn_core::dialog_utils::validate_command_host(&host_row_v.text())
                                .is_ok();
                        let shown = !ok && !host_row_v.text().trim().is_empty();
                        mark_invalid(&host_row_v, shown);
                        if shown {
                            reasons.push(i18n(
                                "The host must be a plain host name or IP address: letters, digits, dots, hyphens and colons, not starting with a hyphen.",
                            ));
                        }
                        valid &= ok;
                    }
                    if rustconn_core::dialog_utils::command_uses_placeholder(&command, "username") {
                        let ok = rustconn_core::dialog_utils::validate_command_username(
                            &username_row_v.text(),
                        )
                        .is_ok();
                        let shown = !ok && !username_row_v.text().trim().is_empty();
                        mark_invalid(&username_row_v, shown);
                        if shown {
                            reasons.push(i18n(
                                "The username may only contain letters, digits, dots, hyphens and underscores, up to 64 characters, not starting with a hyphen.",
                            ));
                        }
                        valid &= ok;
                    }
                    command_error_v.set_text(&reasons.join("\n"));
                    command_error_v.set_visible(!reasons.is_empty());
                    next_btn_v.set_sensitive(valid);
                } else {
                    command_error_v.set_visible(false);
                    next_btn_v.set_sensitive(super::details_valid(
                        proto,
                        &host_row_v.text(),
                        &socket_row_v.text(),
                    ));
                }
            })
        };
        let sync_command_rows: Rc<dyn Fn()> = {
            let command_row_v = zt_command_row.clone();
            let host_row_v = host_row.clone();
            let port_row_v = port_row.clone();
            let username_row_v = username_row.clone();
            let custom_v = custom_command.clone();
            let revalidate_v = revalidate.clone();
            let current_user = current_user.clone();
            let auto_port = Cell::new(0.0_f64);
            Rc::new(move || {
                if custom_v.get() {
                    let command = command_row_v.text();
                    let uses = |name| {
                        rustconn_core::dialog_utils::command_uses_placeholder(&command, name)
                    };
                    let (uses_host, uses_port, uses_user) =
                        (uses("host"), uses("port"), uses("username"));
                    // A default port follows the template until the user edits it.
                    let default_port =
                        rustconn_core::dialog_utils::default_port_for_command(&command);
                    if uses_port {
                        if let Some(port) = default_port
                            && (!port_row_v.is_visible()
                                || (port_row_v.value() - auto_port.get()).abs() < f64::EPSILON)
                        {
                            port_row_v.set_value(f64::from(port));
                            auto_port.set(f64::from(port));
                        }
                    } else if port_row_v.is_visible() {
                        port_row_v.set_value(22.0);
                    }
                    if uses_user && !username_row_v.is_visible() && username_row_v.text().is_empty()
                    {
                        username_row_v.set_text(&current_user);
                    }
                    // A row that is not needed any more must not leave its
                    // value in the saved connection.
                    if !uses_host {
                        host_row_v.set_text("");
                    }
                    if !uses_user {
                        username_row_v.set_text("");
                    }
                    host_row_v.set_tooltip_text(Some(&i18n(
                        "A plain host name or IP address: letters, digits, dots, hyphens and colons",
                    )));
                    host_row_v.set_visible(uses_host);
                    port_row_v.set_visible(uses_port);
                    username_row_v.set_visible(uses_user);
                    if !uses_host {
                        mark_invalid(&host_row_v, false);
                    }
                    if !uses_user {
                        mark_invalid(&username_row_v, false);
                    }
                }
                revalidate_v();
            })
        };

        // === Templates grid (for Custom Command mode) ===
        #[expect(
            clippy::items_after_statements,
            reason = "local helper introduced inline next to its only call site; hoisting would scatter related logic"
        )]
        const MAX_GRID_SLOTS: usize = 7;
        // Use a plain GtkBox instead of PreferencesGroup to avoid ListBoxRow
        // wrapping which intercepts button clicks.
        let templates_group = GtkBox::new(Orientation::Vertical, 6);
        templates_group.set_visible(false);
        templates_group.set_margin_top(12);

        let templates_header = gtk4::Label::builder()
            .label(i18n("Templates"))
            .halign(gtk4::Align::Start)
            .css_classes(["heading"])
            .build();
        templates_group.append(&templates_header);

        let templates_flow = gtk4::FlowBox::builder()
            .homogeneous(true)
            .min_children_per_line(2)
            .max_children_per_line(4)
            .selection_mode(gtk4::SelectionMode::None)
            .row_spacing(6)
            .column_spacing(6)
            .activate_on_single_click(false)
            .build();

        // Populate: user ZeroTrust templates first, then predefined to fill 7 slots
        let zt_cmd_for_flow = zt_command_row.clone();
        let zt_keep_for_flow = zt_keep_shell_row.clone();
        let name_row_for_flow = name_row.clone();
        let revalidate_for_flow = revalidate.clone();

        let mut slots_used = 0usize;

        // 1) User templates (ZeroTrust protocol = Custom Command)
        {
            let state_ref = state.borrow();
            let user_zt_templates: Vec<_> = state_ref
                .get_all_templates()
                .into_iter()
                .filter(|t| t.protocol == ProtocolType::ZeroTrust)
                .collect();

            for user_tpl in user_zt_templates.iter().take(MAX_GRID_SLOTS) {
                let icon_str = user_tpl.icon.clone().unwrap_or_default();
                let tpl_name = user_tpl.name.clone();
                // Extract command from ZeroTrust config
                let (cmd_str, keep_shell) = Self::template_command(user_tpl);

                if cmd_str.is_empty() {
                    continue;
                }

                let btn = Self::create_user_template_button(&icon_str, &tpl_name);
                let zt_cmd_clone = zt_cmd_for_flow.clone();
                let zt_keep_clone = zt_keep_for_flow.clone();
                let name_row_clone = name_row_for_flow.clone();
                let revalidate_clone = revalidate_for_flow.clone();
                let icon_for_cb = Self::stored_user_icon(&icon_str);
                let name_for_cb = tpl_name.clone();
                btn.connect_clicked(move |_| {
                    zt_cmd_clone.set_text(&cmd_str);
                    zt_keep_clone.set_active(keep_shell);
                    if name_row_clone.text().is_empty() {
                        name_row_clone.set_text(&name_for_cb);
                    }
                    if !icon_for_cb.is_empty() {
                        name_row_clone.set_widget_name(&format!("tpl-icon:{icon_for_cb}"));
                    }
                    revalidate_clone();
                });
                templates_flow.append(&btn);
                slots_used += 1;
            }
        }

        // 2) Fill remaining slots with predefined templates
        let remaining = MAX_GRID_SLOTS.saturating_sub(slots_used);
        for predefined in rustconn_core::PREDEFINED_TEMPLATES.iter().take(remaining) {
            let btn = Self::create_template_button(predefined);
            let cmd = predefined.command;
            let tpl_name = predefined.name;
            let tpl_icon = Self::stored_icon(predefined.icon_name(), predefined.icon);
            let zt_cmd_clone = zt_cmd_for_flow.clone();
            let zt_keep_clone = zt_keep_for_flow.clone();
            let keep_shell = predefined.keep_shell;
            let name_row_clone = name_row_for_flow.clone();
            let revalidate_clone = revalidate_for_flow.clone();
            btn.connect_clicked(move |_| {
                zt_cmd_clone.set_text(cmd);
                zt_keep_clone.set_active(keep_shell);
                if name_row_clone.text().is_empty() {
                    name_row_clone.set_text(tpl_name);
                }
                name_row_clone.set_widget_name(&format!("tpl-icon:{tpl_icon}"));
                revalidate_clone();
            });
            templates_flow.append(&btn);
        }

        // 3) "More…" button — shows popover with all templates
        let more_btn = Self::create_more_templates_button();
        let zt_cmd_for_more = zt_command_row.clone();
        let zt_keep_for_more = zt_keep_shell_row.clone();
        let name_row_for_more = name_row.clone();
        let revalidate_for_more = revalidate.clone();
        let state_for_more = state.clone();
        more_btn.connect_clicked(move |btn| {
            Self::show_all_templates_popover(
                btn,
                &zt_cmd_for_more,
                &zt_keep_for_more,
                &name_row_for_more,
                &revalidate_for_more,
                &state_for_more,
            );
        });
        templates_flow.append(&more_btn);

        templates_group.append(&templates_flow);
        content_box.append(&templates_group);

        // === Footer (sticky bottom bar) ===
        let footer = GtkBox::new(Orientation::Horizontal, 12);
        footer.set_margin_top(6);
        footer.set_margin_bottom(6);
        footer.set_margin_start(12);
        footer.set_margin_end(12);

        let advanced_btn = Button::with_label(&i18n("Advanced…"));
        advanced_btn.add_css_class("flat");
        advanced_btn.add_css_class("dim-label");
        advanced_btn.set_tooltip_text(Some(&i18n("Open full connection editor")));
        advanced_btn.update_property(&[gtk4::accessible::Property::Label(&i18n(
            "Open full connection editor",
        ))]);
        footer.append(&advanced_btn);

        let spacer = GtkBox::new(Orientation::Horizontal, 0);
        spacer.set_hexpand(true);
        footer.append(&spacer);

        footer.append(&next_button);

        let scrolled = ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .vscrollbar_policy(gtk4::PolicyType::Automatic)
            .child(&clamp)
            .vexpand(true)
            .build();

        let toolbar_view = adw::ToolbarView::new();
        toolbar_view.add_top_bar(&adw::HeaderBar::new());
        toolbar_view.set_content(Some(&scrolled));
        toolbar_view.add_bottom_bar(&footer);

        let page = adw::NavigationPage::builder()
            .title(i18n("Connection Details"))
            .child(&toolbar_view)
            .build();

        // Wire Next button
        let on_next_clone = on_next.clone();
        next_button.connect_clicked(move |_| {
            if let Some(ref cb) = *on_next_clone.borrow() {
                cb();
            }
        });

        // Wire Advanced button
        let on_advanced_clone = on_advanced.clone();
        advanced_btn.connect_clicked(move |_| {
            if let Some(ref cb) = *on_advanced_clone.borrow() {
                cb();
            }
        });

        // Validation
        let revalidate_host = revalidate.clone();
        host_row.connect_changed(move |_| revalidate_host());
        let revalidate_user = revalidate.clone();
        username_row.connect_changed(move |_| revalidate_user());
        let revalidate_socket = revalidate.clone();
        spice_socket_row.connect_changed(move |_| revalidate_socket());
        let sync_for_command = sync_command_rows.clone();
        zt_command_row.connect_changed(move |_| sync_for_command());

        // URL validation for Web protocol
        let next_btn_url = next_button.clone();
        let current_protocol_url = current_protocol.clone();
        url_row.connect_changed(move |row| {
            let proto = *current_protocol_url.borrow();
            if proto == Some(ProtocolType::Web) {
                let url = row.text();
                let url_trimmed = url.trim();
                let valid = url_trimmed
                    .strip_prefix("https://")
                    .or_else(|| url_trimmed.strip_prefix("http://"))
                    .is_some_and(|rest| !rest.is_empty());
                next_btn_url.set_sensitive(valid);
                if valid || url_trimmed.is_empty() {
                    row.remove_css_class("error");
                } else {
                    row.add_css_class("error");
                }
            }
        });

        // ZT provider change
        let zt_cmd = zt_command_row.clone();
        let zt_f1 = zt_field1_row.clone();
        let zt_f2 = zt_field2_row.clone();
        let zt_f3 = zt_field3_row.clone();
        zt_provider_row.connect_selected_notify(move |row| {
            Self::update_zt_fields(row.selected(), &zt_cmd, &zt_f1, &zt_f2, &zt_f3);
        });

        let jump_host_ids = Rc::new(RefCell::new(Vec::new()));

        Self {
            page,
            state,
            name_row,
            host_row,
            port_row,
            username_row,
            domain_row,
            jump_host_row,
            jump_host_dropdown,
            spice_socket_row,
            device_row,
            baud_row,
            k8s_context_row,
            k8s_namespace_row,
            k8s_pod_row,
            k8s_container_row,
            zt_provider_row,
            zt_command_row,
            zt_keep_shell_row,
            zt_field1_row,
            zt_field2_row,
            zt_field3_row,
            url_row,
            info_label,
            connection_group,
            serial_group,
            k8s_group,
            zt_group,
            web_group,
            templates_group,
            templates_flow,
            next_button,
            on_next,
            on_advanced,
            jump_host_ids,
            group_dropdown,
            group_ids,
            current_protocol,
            custom_command,
            sync_command_rows,
        }
    }

    /// Configure the page for a specific protocol
    pub fn configure_for_protocol(&self, protocol: ProtocolType) {
        *self.current_protocol.borrow_mut() = Some(protocol);
        self.custom_command.set(false);
        // A previous Custom Command may have hidden or marked these rows.
        self.host_row.set_visible(true);
        self.host_row.set_tooltip_text(None);
        self.port_row.set_visible(true);
        mark_invalid(&self.host_row, false);
        mark_invalid(&self.username_row, false);

        self.zt_keep_shell_row.set_active(false);

        // Hide all groups
        self.connection_group.set_visible(false);
        self.serial_group.set_visible(false);
        self.k8s_group.set_visible(false);
        self.zt_group.set_visible(false);
        self.web_group.set_visible(false);
        self.templates_group.set_visible(false);
        self.info_label.set_visible(false);
        self.username_row.set_visible(false);
        self.domain_row.set_visible(false);
        self.jump_host_row.set_visible(false);
        self.spice_socket_row.set_visible(false);

        match protocol {
            ProtocolType::Ssh | ProtocolType::Mosh | ProtocolType::Sftp => {
                self.connection_group.set_visible(true);
                self.username_row.set_visible(true);
                self.jump_host_row.set_visible(true);
                self.port_row.set_value(22.0);
                if protocol == ProtocolType::Mosh {
                    self.info_label.set_visible(true);
                    self.info_label
                        .set_label(&i18n("Uses SSH for handshake, then switches to UDP"));
                } else if protocol == ProtocolType::Sftp {
                    self.info_label.set_visible(true);
                    self.info_label
                        .set_label(&i18n("File browser over SSH connection"));
                }
                self.populate_jump_hosts();
            }
            ProtocolType::Rdp => {
                self.connection_group.set_visible(true);
                self.username_row.set_visible(true);
                self.domain_row.set_visible(true);
                self.jump_host_row.set_visible(true);
                self.port_row.set_value(3389.0);
                self.populate_jump_hosts();
            }
            ProtocolType::Vnc | ProtocolType::Spice => {
                self.connection_group.set_visible(true);
                self.jump_host_row.set_visible(true);
                self.spice_socket_row
                    .set_visible(protocol == ProtocolType::Spice);
                self.port_row.set_value(5900.0);
                self.populate_jump_hosts();
            }
            ProtocolType::Telnet => {
                self.connection_group.set_visible(true);
                self.port_row.set_value(23.0);
            }
            ProtocolType::WinRm => {
                self.connection_group.set_visible(true);
                self.username_row.set_visible(true);
                self.domain_row.set_visible(true);
                self.jump_host_row.set_visible(true);
                self.port_row.set_value(5985.0);
                self.populate_jump_hosts();
            }
            ProtocolType::Serial => {
                self.connection_group.set_visible(true);
                self.host_row.set_visible(false);
                self.port_row.set_visible(false);
                self.serial_group.set_visible(true);
                self.next_button.set_sensitive(true);
            }
            ProtocolType::Kubernetes => {
                self.connection_group.set_visible(true);
                self.host_row.set_visible(false);
                self.port_row.set_visible(false);
                self.k8s_group.set_visible(true);
                self.next_button.set_sensitive(true);
            }
            ProtocolType::ZeroTrust => {
                self.connection_group.set_visible(true);
                self.host_row.set_visible(false);
                self.port_row.set_visible(false);
                self.zt_group.set_visible(true);
                // Restore the full provider picker: a prior "Custom Command"
                // card selection in the same wizard session runs
                // set_custom_command_mode(), which hides the provider dropdown
                // and retitles the group. The "Zero Trust" card must always
                // offer the provider list (AWS, Tailscale, …) like the Advanced
                // editor, so re-assert it here. The templates grid is a
                // Custom-Command-only affordance and was hidden above.
                self.zt_group.set_title(&i18n("Zero Trust"));
                self.zt_provider_row.set_visible(true);
                // Open on a real provider (AWS SSM = index 1) rather than the
                // "Custom Command" entry (index 0), so the card lands on
                // provider mode instead of a bare command field.
                self.zt_provider_row.set_selected(1);
                self.next_button.set_sensitive(true);
                Self::update_zt_fields(
                    1,
                    &self.zt_command_row,
                    &self.zt_field1_row,
                    &self.zt_field2_row,
                    &self.zt_field3_row,
                );
            }
            ProtocolType::Web => {
                self.connection_group.set_visible(true);
                self.host_row.set_visible(false);
                self.port_row.set_visible(false);
                self.web_group.set_visible(true);
                // Validate current URL value
                let url = self.url_row.text();
                let url_trimmed = url.trim();
                let valid = url_trimmed
                    .strip_prefix("https://")
                    .or_else(|| url_trimmed.strip_prefix("http://"))
                    .is_some_and(|rest| !rest.is_empty());
                self.next_button.set_sensitive(valid);
                if valid || url_trimmed.is_empty() {
                    self.url_row.remove_css_class("error");
                } else {
                    self.url_row.add_css_class("error");
                }
            }
        }

        let title = i18n_f("{} Connection", &[&protocol.to_string()]);
        self.page.set_title(&title);
    }

    /// Opens the Zero Trust form on `provider` (a provider card of the first
    /// page). Call after `configure_for_protocol(ZeroTrust)`; the row's change
    /// handler shows that provider's fields.
    pub fn select_zt_provider(&self, provider: rustconn_core::models::ZeroTrustProvider) {
        if let Some(index) = super::zt_wizard_index(provider) {
            self.zt_provider_row.set_selected(index);
        }
    }

    /// Configure for "Custom Command" shortcut — shows Name + Command fields
    /// without the provider dropdown. Called after `configure_for_protocol(ZeroTrust)`.
    pub fn set_custom_command_mode(&self) {
        // Show Name field from connection group
        self.connection_group.set_visible(true);
        self.domain_row.set_visible(false);
        self.jump_host_row.set_visible(false);
        // Host, Port and Username appear only when the command uses them.
        self.custom_command.set(true);
        (self.sync_command_rows)();
        // ZT group: only command row, rename to "Custom Command"
        self.zt_group.set_title(&i18n("Custom Command"));
        self.zt_group.set_description(None);
        // Reset the provider to "Custom Command" (index 0 → Generic): the
        // ZeroTrust arm of configure_for_protocol now defaults to AWS SSM, and
        // the hidden dropdown's selection is what collect_partial reads, so
        // without this the Custom Command card would persist a real provider.
        self.zt_provider_row.set_selected(0);
        self.zt_provider_row.set_visible(false);
        self.zt_command_row.set_visible(true);
        self.zt_field1_row.set_visible(false);
        self.zt_field2_row.set_visible(false);
        self.zt_field3_row.set_visible(false);
        // Show templates grid
        self.templates_group.set_visible(true);
        self.page.set_title(&i18n("Custom Command"));
    }

    fn populate_jump_hosts(&self) {
        let state_ref = self.state.borrow();
        let choices = crate::dialogs::widgets::jump_host_choices(
            &state_ref.list_connections_owned(),
            &state_ref.list_groups_owned(),
            &[],
        );
        drop(state_ref);
        let (ids, names): (Vec<Option<Uuid>>, Vec<String>) = choices.into_iter().unzip();

        let strings: Vec<&str> = names.iter().map(String::as_str).collect();
        let model = StringList::new(&strings);
        self.jump_host_dropdown.set_model(Some(&model));
        self.jump_host_dropdown.set_selected(0);
        *self.jump_host_ids.borrow_mut() = ids;
    }

    fn update_zt_fields(
        idx: u32,
        command_row: &adw::EntryRow,
        field1: &adw::EntryRow,
        field2: &adw::EntryRow,
        field3: &adw::EntryRow,
    ) {
        command_row.set_visible(false);
        field1.set_visible(false);
        field2.set_visible(false);
        field3.set_visible(false);

        match idx {
            0 => command_row.set_visible(true),
            1 => {
                field1.set_visible(true);
                field1.set_title(&i18n("Target ID"));
                field2.set_visible(true);
                field2.set_title(&i18n("Region"));
                field3.set_visible(true);
                field3.set_title(&i18n("Profile"));
            }
            2 => {
                field1.set_visible(true);
                field1.set_title(&i18n("Instance"));
                field2.set_visible(true);
                field2.set_title(&i18n("Zone"));
                field3.set_visible(true);
                field3.set_title(&i18n("Project"));
            }
            3 => {
                field1.set_visible(true);
                field1.set_title(&i18n("Resource ID"));
                field2.set_visible(true);
                field2.set_title(&i18n("Resource Group"));
                field3.set_visible(true);
                field3.set_title(&i18n("Bastion Name"));
            }
            4 => {
                field1.set_visible(true);
                field1.set_title(&i18n("VM Name"));
                field2.set_visible(true);
                field2.set_title(&i18n("Resource Group"));
            }
            5 => {
                field1.set_visible(true);
                field1.set_title(&i18n("Hostname"));
            }
            6 => {
                field1.set_visible(true);
                field1.set_title(&i18n("Host"));
                field2.set_visible(true);
                field2.set_title(&i18n("Cluster"));
            }
            7 => {
                field1.set_visible(true);
                field1.set_title(&i18n("Host"));
            }
            8 => {
                field1.set_visible(true);
                field1.set_title(&i18n("Target ID"));
                field2.set_visible(true);
                field2.set_title(&i18n("Address"));
            }
            9 => {
                field1.set_visible(true);
                field1.set_title(&i18n("Connection Name"));
                field2.set_visible(true);
                field2.set_title(&i18n("Gateway URL"));
            }
            _ => {}
        }
    }

    /// Fills the protocol-specific rows (Serial, Kubernetes, Zero Trust, Web)
    /// and the jump host from an existing connection. Call after
    /// [`Self::configure_for_protocol`], which resets them.
    pub fn restore_partial(&self, partial: &super::PartialConnection) {
        const BAUD_RATES: [u32; 7] = [9600, 19_200, 38_400, 57_600, 115_200, 230_400, 460_800];
        if let Some(ref device) = partial.serial_device {
            self.device_row.set_text(device);
        }
        if let Some(ref socket) = partial.spice_unix_socket_path {
            self.spice_socket_row
                .set_text(&socket.display().to_string());
        }
        if let Some(baud) = partial.serial_baud
            && let Some(index) = BAUD_RATES.iter().position(|b| *b == baud)
        {
            self.baud_row
                .set_selected(u32::try_from(index).unwrap_or(0));
        }
        let set = |row: &adw::EntryRow, value: &Option<String>| {
            if let Some(value) = value {
                row.set_text(value);
            }
        };
        set(&self.k8s_context_row, &partial.k8s_context);
        set(&self.k8s_namespace_row, &partial.k8s_namespace);
        set(&self.k8s_pod_row, &partial.k8s_pod);
        set(&self.k8s_container_row, &partial.k8s_container);
        if let Some(provider) = partial.zt_provider
            && let Some(index) = super::ZT_WIZARD_PROVIDERS
                .iter()
                .position(|p| *p == provider)
        {
            self.zt_provider_row
                .set_selected(u32::try_from(index).unwrap_or(0));
        }
        set(&self.zt_command_row, &partial.zt_command);
        self.zt_keep_shell_row.set_active(partial.zt_keep_shell);
        set(&self.zt_field1_row, &partial.zt_field1);
        set(&self.zt_field2_row, &partial.zt_field2);
        set(&self.zt_field3_row, &partial.zt_field3);
        set(&self.url_row, &partial.url);
        if let Some(jump) = partial.jump_host_id
            && let Some(index) = self
                .jump_host_ids
                .borrow()
                .iter()
                .position(|id| *id == Some(jump))
        {
            self.jump_host_dropdown
                .set_selected(u32::try_from(index).unwrap_or(0));
        }
    }

    /// Selects `group` in the Group row; root when it is `None` or not listed.
    pub fn select_group(&self, group: Option<Uuid>) {
        let index = self
            .group_ids
            .iter()
            .position(|id| *id == group)
            .unwrap_or(0);
        self.group_dropdown
            .set_selected(u32::try_from(index).unwrap_or(0));
    }

    /// The group the connection goes into; `None` is the root.
    #[must_use]
    pub fn selected_group(&self) -> Option<Uuid> {
        let idx = self.group_dropdown.selected() as usize;
        self.group_ids.get(idx).copied().flatten()
    }

    #[must_use]
    pub fn selected_jump_host(&self) -> Option<Uuid> {
        let idx = self.jump_host_dropdown.selected() as usize;
        self.jump_host_ids.borrow().get(idx).copied().flatten()
    }

    #[must_use]
    pub fn host(&self) -> String {
        self.host_row.text().trim().to_string()
    }

    #[must_use]
    pub fn port(&self) -> u16 {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "value range fits the target type and is non-negative by construction in this code path"
        )]
        let p = self.port_row.value() as u16;
        p
    }

    #[must_use]
    pub fn name(&self) -> String {
        self.name_row.text().trim().to_string()
    }

    #[must_use]
    pub fn username(&self) -> Option<String> {
        let t = self.username_row.text().trim().to_string();
        if t.is_empty() { None } else { Some(t) }
    }

    #[must_use]
    pub fn domain(&self) -> Option<String> {
        let t = self.domain_row.text().trim().to_string();
        if t.is_empty() { None } else { Some(t) }
    }

    /// SPICE unix socket path typed in the wizard, `None` when the row is blank.
    #[must_use]
    pub fn spice_socket_path(&self) -> Option<PathBuf> {
        super::socket_path_from_text(&self.spice_socket_row.text())
    }

    #[must_use]
    pub fn serial_device(&self) -> String {
        self.device_row.text().trim().to_string()
    }

    #[must_use]
    pub fn serial_baud(&self) -> u32 {
        const BAUD_RATES: [u32; 7] = [9600, 19_200, 38_400, 57_600, 115_200, 230_400, 460_800];
        BAUD_RATES
            .get(self.baud_row.selected() as usize)
            .copied()
            .unwrap_or(115_200)
    }

    #[must_use]
    pub fn k8s_context(&self) -> Option<String> {
        let t = self.k8s_context_row.text().trim().to_string();
        if t.is_empty() { None } else { Some(t) }
    }

    #[must_use]
    pub fn k8s_namespace(&self) -> String {
        let t = self.k8s_namespace_row.text().trim().to_string();
        if t.is_empty() {
            "default".to_string()
        } else {
            t
        }
    }

    #[must_use]
    pub fn k8s_pod(&self) -> String {
        self.k8s_pod_row.text().trim().to_string()
    }

    #[must_use]
    pub fn k8s_container(&self) -> Option<String> {
        let t = self.k8s_container_row.text().trim().to_string();
        if t.is_empty() { None } else { Some(t) }
    }

    #[must_use]
    pub fn zt_provider_index(&self) -> u32 {
        self.zt_provider_row.selected()
    }

    #[must_use]
    pub fn zt_command(&self) -> Option<String> {
        let t = self.zt_command_row.text().trim().to_string();
        if t.is_empty() { None } else { Some(t) }
    }

    #[must_use]
    pub fn zt_keep_shell(&self) -> bool {
        self.zt_keep_shell_row.is_active()
    }

    #[must_use]
    pub fn zt_fields(&self) -> (Option<String>, Option<String>, Option<String>) {
        let f = |row: &adw::EntryRow| -> Option<String> {
            let t = row.text().trim().to_string();
            if t.is_empty() { None } else { Some(t) }
        };
        (
            f(&self.zt_field1_row),
            f(&self.zt_field2_row),
            f(&self.zt_field3_row),
        )
    }

    #[must_use]
    pub fn url(&self) -> String {
        self.url_row.text().trim().to_string()
    }

    pub fn connect_next<F: Fn() + 'static>(&self, f: F) {
        *self.on_next.borrow_mut() = Some(Box::new(f));
    }

    pub fn connect_advanced<F: Fn() + 'static>(&self, f: F) {
        *self.on_advanced.borrow_mut() = Some(Box::new(f));
    }

    /// Creates a button for a user-defined template (from Manage Templates)
    fn create_user_template_button(icon: &str, name: &str) -> Button {
        let vbox = GtkBox::new(Orientation::Vertical, 4);
        vbox.set_halign(gtk4::Align::Center);
        vbox.set_margin_top(12);
        vbox.set_margin_bottom(12);

        // A built-in template's emoji, saved with a user template, is drawn as
        // its symbolic icon so the grid stays monochrome.
        let mapped = rustconn_core::symbolic_icon_for_glyph(icon);
        let icon = mapped.unwrap_or(icon);
        if rustconn_core::dialog_utils::is_glyph_icon(icon) {
            // Emoji icon of the user's own choice
            let emoji_label = gtk4::Label::builder()
                .label(icon)
                .css_classes(["title-2"])
                .build();
            vbox.append(&emoji_label);
        } else if !icon.is_empty() {
            // GTK icon name, falling back to the generic template icon when the
            // active theme does not carry it.
            let img = gtk4::Image::from_icon_name(crate::icon_render::theme_icon_or(
                icon,
                "system-run-symbolic",
            ));
            img.set_pixel_size(24);
            vbox.append(&img);
        } else {
            // Fallback: system-run
            let img = gtk4::Image::from_icon_name("system-run-symbolic");
            img.set_pixel_size(24);
            vbox.append(&img);
        }

        let name_label = gtk4::Label::builder()
            .label(name)
            .css_classes(["caption"])
            .ellipsize(gtk4::pango::EllipsizeMode::End)
            .max_width_chars(12)
            .build();
        vbox.append(&name_label);

        Button::builder()
            .child(&vbox)
            .css_classes(["flat"])
            .tooltip_text(name)
            .width_request(90)
            .height_request(70)
            .build()
    }

    /// Creates a template button with emoji icon + name for the flow grid
    fn create_template_button(predefined: &rustconn_core::PredefinedTemplate) -> Button {
        let vbox = GtkBox::new(Orientation::Vertical, 4);
        vbox.set_halign(gtk4::Align::Center);
        vbox.set_margin_top(12);
        vbox.set_margin_bottom(12);

        let img = gtk4::Image::from_icon_name(crate::icon_render::theme_icon_or(
            predefined.icon_name(),
            rustconn_core::GENERIC_TEMPLATE_ICON,
        ));
        img.set_pixel_size(24);
        vbox.append(&img);

        let name_label = gtk4::Label::builder()
            .label(predefined.name)
            .css_classes(["caption"])
            .ellipsize(gtk4::pango::EllipsizeMode::End)
            .max_width_chars(12)
            .build();
        vbox.append(&name_label);

        let btn = Button::builder()
            .child(&vbox)
            .css_classes(["flat"])
            .tooltip_text(i18n(predefined.description))
            .width_request(90)
            .height_request(70)
            .build();
        btn.update_property(&[gtk4::accessible::Property::Label(&i18n(
            predefined.description,
        ))]);
        btn
    }

    /// Creates the "More…" button for the flow grid — shows all predefined templates
    fn create_more_templates_button() -> Button {
        let vbox = GtkBox::new(Orientation::Vertical, 4);
        vbox.set_halign(gtk4::Align::Center);
        vbox.set_margin_top(12);
        vbox.set_margin_bottom(12);

        let icon = gtk4::Image::from_icon_name("view-more-symbolic");
        icon.set_pixel_size(24);
        vbox.append(&icon);

        let label = gtk4::Label::builder()
            .label(i18n("More…"))
            .css_classes(["caption"])
            .build();
        vbox.append(&label);

        let btn = Button::builder()
            .child(&vbox)
            .css_classes(["flat"])
            .tooltip_text(i18n("Browse all predefined templates"))
            .width_request(90)
            .height_request(70)
            .build();
        btn.update_property(&[gtk4::accessible::Property::Label(&i18n(
            "Browse all predefined templates",
        ))]);
        btn
    }

    /// The icon a connection gets from a built-in template: the symbolic name
    /// when the theme draws it, the emoji otherwise.
    fn stored_icon(name: &str, emoji: &str) -> String {
        if crate::icon_render::theme_has_icon(name) {
            name.to_string()
        } else {
            emoji.to_string()
        }
    }

    /// The same for a user template: a built-in's emoji becomes its symbolic
    /// icon, anything else is kept as the user stored it.
    fn stored_user_icon(icon: &str) -> String {
        rustconn_core::symbolic_icon_for_glyph(icon)
            .map_or_else(|| icon.to_string(), |name| Self::stored_icon(name, icon))
    }

    /// Returns the template icon stored by a template button click, if any.
    /// Format: "tpl-icon:fa-brands-docker-symbolic" stored in name_row widget_name.
    #[must_use]
    pub fn selected_template_icon(&self) -> Option<String> {
        let wname = self.name_row.widget_name();
        wname
            .strip_prefix("tpl-icon:")
            .map(|s| s.to_string())
            .filter(|s| !s.is_empty())
    }

    /// Opens the popover with every template, filtered by the search entry
    /// above the list. Built on click, never while the wizard is constructed.
    /// The command and the keep-shell choice a user's Custom Command template
    /// carries; empty when it is not a Custom Command.
    fn template_command(tpl: &rustconn_core::models::ConnectionTemplate) -> (String, bool) {
        if let rustconn_core::models::ProtocolConfig::ZeroTrust(ref zt) = tpl.protocol_config
            && let rustconn_core::models::ZeroTrustProviderConfig::Generic(ref g) =
                zt.provider_config
        {
            (g.command_template.clone(), g.keep_shell_open)
        } else {
            (String::new(), false)
        }
    }

    fn show_all_templates_popover(
        parent_btn: &Button,
        zt_cmd_row: &adw::EntryRow,
        zt_keep_row: &adw::SwitchRow,
        name_row: &adw::EntryRow,
        revalidate: &Rc<dyn Fn()>,
        state: &SharedAppState,
    ) {
        let popover = gtk4::Popover::new();
        popover.set_parent(parent_btn);

        let scrolled = ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .vscrollbar_policy(gtk4::PolicyType::Automatic)
            .max_content_height(350)
            .propagate_natural_height(true)
            .build();

        let content = GtkBox::new(Orientation::Vertical, 8);
        content.set_margin_top(6);
        content.set_margin_bottom(12);
        content.set_margin_start(12);
        content.set_margin_end(12);

        let new_flow = || {
            gtk4::FlowBox::builder()
                .homogeneous(true)
                .min_children_per_line(3)
                .max_children_per_line(5)
                .selection_mode(gtk4::SelectionMode::None)
                .activate_on_single_click(false)
                .row_spacing(4)
                .column_spacing(4)
                .build()
        };
        // One entry per heading: its flow of buttons and, per button, the text
        // the search looks in (name, category, description).
        let mut sections: Vec<TemplateSection> = Vec::new();

        // === User templates section ===
        let state_ref = state.borrow();
        let user_zt_templates: Vec<_> = state_ref
            .get_all_templates()
            .into_iter()
            .filter(|t| t.protocol == ProtocolType::ZeroTrust)
            .collect();
        drop(state_ref);

        if !user_zt_templates.is_empty() {
            let user_header = gtk4::Label::builder()
                .label(i18n("Your Templates"))
                .halign(gtk4::Align::Start)
                .css_classes(["heading"])
                .margin_top(4)
                .build();
            content.append(&user_header);
            let user_flow = new_flow();
            let mut haystacks = Vec::new();

            for user_tpl in &user_zt_templates {
                let icon_str = user_tpl.icon.clone().unwrap_or_default();
                let tpl_name = user_tpl.name.clone();
                let (cmd_str, keep_shell) = Self::template_command(user_tpl);

                if cmd_str.is_empty() {
                    continue;
                }

                let btn = Self::create_user_template_button(&icon_str, &tpl_name);
                let zt_clone = zt_cmd_row.clone();
                let keep_clone = zt_keep_row.clone();
                let name_clone = name_row.clone();
                let revalidate_clone = revalidate.clone();
                let popover_clone = popover.clone();
                let icon_for_cb = Self::stored_user_icon(&icon_str);
                let name_for_cb = tpl_name.clone();
                btn.connect_clicked(move |_| {
                    zt_clone.set_text(&cmd_str);
                    keep_clone.set_active(keep_shell);
                    if name_clone.text().is_empty() {
                        name_clone.set_text(&name_for_cb);
                    }
                    if !icon_for_cb.is_empty() {
                        name_clone.set_widget_name(&format!("tpl-icon:{icon_for_cb}"));
                    }
                    revalidate_clone();
                    popover_clone.popdown();
                });
                haystacks.push(format!("{} {}", tpl_name, i18n("Your Templates")));
                user_flow.append(&btn);
            }

            content.append(&user_flow);
            sections.push(TemplateSection::new(user_header, user_flow, haystacks));
        }

        // === Predefined templates by category ===
        for category in rustconn_core::TemplateCategory::all() {
            let templates = rustconn_core::templates_by_category(*category);
            if templates.is_empty() {
                continue;
            }

            // Category header
            let category_name = i18n(category.display_name());
            let header = gtk4::Label::builder()
                .label(&category_name)
                .halign(gtk4::Align::Start)
                .css_classes(["heading"])
                .margin_top(4)
                .build();
            content.append(&header);

            // Template buttons in a flow
            let flow = new_flow();
            let mut haystacks = Vec::new();

            for tpl in &templates {
                let btn = Self::create_template_button(tpl);
                let cmd = tpl.command;
                let tpl_name = tpl.name;
                let tpl_icon = Self::stored_icon(tpl.icon_name(), tpl.icon);
                let zt_clone = zt_cmd_row.clone();
                let keep_clone = zt_keep_row.clone();
                let keep_shell = tpl.keep_shell;
                let name_clone = name_row.clone();
                let revalidate_clone = revalidate.clone();
                let popover_clone = popover.clone();
                btn.connect_clicked(move |_| {
                    zt_clone.set_text(cmd);
                    keep_clone.set_active(keep_shell);
                    if name_clone.text().is_empty() {
                        name_clone.set_text(tpl_name);
                    }
                    name_clone.set_widget_name(&format!("tpl-icon:{tpl_icon}"));
                    revalidate_clone();
                    popover_clone.popdown();
                });
                haystacks.push(format!(
                    "{} {} {}",
                    tpl.name,
                    category_name,
                    i18n(tpl.description)
                ));
                flow.append(&btn);
            }

            content.append(&flow);
            sections.push(TemplateSection::new(header, flow, haystacks));
        }

        // Shown instead of the sections when the search matches nothing.
        let no_results = adw::StatusPage::builder()
            .icon_name("edit-find-symbolic")
            .title(i18n("No Results"))
            .description(i18n("No template matches your search."))
            .css_classes(["compact"])
            .visible(false)
            .build();
        content.append(&no_results);

        let search = gtk4::SearchEntry::builder()
            .placeholder_text(i18n("Search templates…"))
            .build();
        search.update_property(&[gtk4::accessible::Property::Label(&i18n("Search templates"))]);
        search.set_margin_top(12);
        search.set_margin_start(12);
        search.set_margin_end(12);

        let sections = Rc::new(sections);
        // Applies the query and returns the button of the first match.
        let filter: Rc<dyn Fn() -> Option<Button>> = {
            let search = search.clone();
            let sections = sections.clone();
            let no_results = no_results.clone();
            Rc::new(move || {
                let query = search.text();
                let mut first = None;
                for section in sections.iter() {
                    let found = section.apply(&query);
                    if first.is_none() {
                        first = found;
                    }
                }
                no_results.set_visible(first.is_none());
                first
            })
        };
        let filter_changed = filter.clone();
        search.connect_search_changed(move |_| {
            filter_changed();
        });
        // Enter takes the first match; the filter runs again first because
        // search-changed is delayed.
        let filter_activate = filter.clone();
        search.connect_activate(move |_| {
            if let Some(button) = filter_activate() {
                button.emit_clicked();
            }
        });
        // The entry consumes Escape, so the popover would stay open.
        let popover_stop = popover.downgrade();
        search.connect_stop_search(move |_| {
            if let Some(popover) = popover_stop.upgrade() {
                popover.popdown();
            }
        });
        // Escape clears the text first and only then closes the popover; Down
        // moves to the first match (Tab does too).
        let keys = gtk4::EventControllerKey::new();
        keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let search_keys = search.clone();
        let filter_keys = filter.clone();
        keys.connect_key_pressed(move |_, key, _, _| match key {
            gtk4::gdk::Key::Escape if !search_keys.text().is_empty() => {
                search_keys.set_text("");
                gtk4::glib::Propagation::Stop
            }
            gtk4::gdk::Key::Down => {
                if let Some(button) = filter_keys() {
                    button.grab_focus();
                }
                gtk4::glib::Propagation::Stop
            }
            _ => gtk4::glib::Propagation::Proceed,
        });
        search.add_controller(keys);

        scrolled.set_child(Some(&content));
        let outer = GtkBox::new(Orientation::Vertical, 6);
        outer.append(&search);
        outer.append(&scrolled);
        popover.set_child(Some(&outer));
        popover.popup();
        search.grab_focus();
    }
}

/// One heading of the "More…" popover with its buttons.
struct TemplateSection {
    header: gtk4::Label,
    flow: gtk4::FlowBox,
    /// Lower-case text each button is searched in, in button order.
    haystacks: Vec<String>,
    /// Which buttons the current query shows; read by the flow's filter.
    shown: Rc<RefCell<Vec<bool>>>,
}

impl TemplateSection {
    fn new(header: gtk4::Label, flow: gtk4::FlowBox, haystacks: Vec<String>) -> Self {
        let haystacks: Vec<String> = haystacks.iter().map(|h| h.to_lowercase()).collect();
        let shown = Rc::new(RefCell::new(vec![true; haystacks.len()]));
        let shown_for_filter = shown.clone();
        flow.set_filter_func(move |child| {
            let index = usize::try_from(child.index()).unwrap_or(usize::MAX);
            shown_for_filter
                .borrow()
                .get(index)
                .copied()
                .unwrap_or(true)
        });
        Self {
            header,
            flow,
            haystacks,
            shown,
        }
    }

    /// Shows the buttons `query` matches, hides the heading when none do, and
    /// returns the first matching button.
    fn apply(&self, query: &str) -> Option<Button> {
        let shown: Vec<bool> = self
            .haystacks
            .iter()
            .map(|h| template_matches(query, h))
            .collect();
        let any = shown.iter().any(|v| *v);
        let first = shown
            .iter()
            .position(|v| *v)
            .and_then(|i| self.flow.child_at_index(i32::try_from(i).ok()?))
            .and_then(|child| child.child())
            .and_downcast::<Button>();
        *self.shown.borrow_mut() = shown;
        self.flow.invalidate_filter();
        self.header.set_visible(any);
        self.flow.set_visible(any);
        first
    }
}

/// `true` when every word of `query` occurs in `haystack` (already lower
/// case). An empty query matches everything.
fn template_matches(query: &str, haystack: &str) -> bool {
    query
        .to_lowercase()
        .split_whitespace()
        .all(|word| haystack.contains(word))
}

#[cfg(test)]
mod tests {
    use super::template_matches;

    #[test]
    fn template_search_matches_every_word_in_any_order() {
        let hay = "postgresql databases psql client";
        assert!(template_matches("", hay));
        assert!(template_matches("  ", hay));
        assert!(template_matches("POSTGRES", hay));
        assert!(template_matches("databases psql", hay));
        assert!(template_matches("psql databases", hay));
        assert!(!template_matches("redis", hay));
        assert!(!template_matches("postgres redis", hay));
    }
    #[test]
    fn every_template_icon_resolves_to_a_bundled_or_theme_name() {
        let own = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/icons/symbolic");
        for t in rustconn_core::PREDEFINED_TEMPLATES {
            let name = t.icon_name();
            if name.starts_with("fa-brands-") {
                assert!(
                    crate::fontawesome::icons()
                        .iter()
                        .any(|i| i.icon_name() == name),
                    "{}: {name} is not bundled",
                    t.id
                );
            } else if name.starts_with("rustconn-") {
                assert!(own.join(format!("{name}.svg")).is_file(), "{name}");
            } else {
                // A theme name; `theme_icon_or` falls back when a theme lacks it.
                assert!(name.ends_with("-symbolic"), "{}: {name}", t.id);
            }
        }
    }
}
