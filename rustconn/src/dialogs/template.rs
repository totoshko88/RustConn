//! Template dialog for creating and editing connection templates
//!
//! Provides a GTK4 dialog for managing connection templates, including:
//! - Creating new templates
//! - Editing existing templates
//! - Listing templates by protocol
//! - Protocol-specific configuration tabs
//!
//! Updated for GTK 4.10+ compatibility using `adw::Dialog` instead of Dialog.
//! Uses `adw::ViewStack` with `adw::ViewSwitcher` for proper libadwaita theming.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk4::prelude::*;
use gtk4::{
    Box as GtkBox, Button, DropDown, Entry, Label, Orientation, ScrolledWindow, SpinButton, Stack,
    StringList,
};
use libadwaita as adw;
use rustconn_core::models::{
    AwsSsmConfig, AzureBastionConfig, AzureSshConfig, BoundaryConfig, CloudflareAccessConfig,
    ConnectionTemplate, GcpIapConfig, GenericZeroTrustConfig, HoopDevConfig, OciBastionConfig,
    ProtocolConfig, ProtocolType, RdpAudioMode, RdpClientMode, RdpConfig, RdpPerformanceMode,
    RdpSecurityLayer, Resolution, ScaleOverride, SpiceConfig, SpiceImageCompression, SshAuthMethod,
    SshConfig, SshKeySource, TailscaleSshConfig, TeleportConfig, VncClientMode, VncConfig,
    VncDesktopSize, VncPerformanceMode, ZeroTrustConfig, ZeroTrustProvider,
    ZeroTrustProviderConfig,
};
use uuid::Uuid;

use crate::dialogs::widgets::dialog_pack_action;
use crate::i18n::i18n;

/// Callback type for template dialog
pub type TemplateCallback = Rc<RefCell<Option<Box<dyn Fn(Option<ConnectionTemplate>)>>>>;

/// The Desktop Size controls of the VNC panel, passed around as one unit.
#[derive(Clone)]
struct VncSizeControls {
    mode: DropDown,
    width: SpinButton,
    height: SpinButton,
}

impl VncSizeControls {
    fn new() -> Self {
        let items: Vec<String> = VncDesktopSize::all()
            .iter()
            .map(|mode| i18n(mode.display_name()))
            .collect();
        let strs: Vec<&str> = items.iter().map(String::as_str).collect();
        let mode = DropDown::builder()
            .model(&StringList::new(&strs))
            .valign(gtk4::Align::Center)
            .build();
        mode.update_property(&[gtk4::accessible::Property::Label(&i18n("Desktop Size"))]);
        let spin = |value: f64, min: f64| {
            SpinButton::builder()
                .adjustment(&gtk4::Adjustment::new(value, min, 8192.0, 1.0, 100.0, 0.0))
                .climb_rate(1.0)
                .digits(0)
                .build()
        };
        Self {
            mode,
            width: spin(1920.0, 320.0),
            height: spin(1080.0, 240.0),
        }
    }
}

/// Template dialog for creating/editing templates
pub struct TemplateDialog {
    dialog: adw::Dialog,
    parent: Option<gtk4::Widget>,
    save_button: Button,
    // Basic fields
    name_entry: adw::EntryRow,
    description_entry: adw::EntryRow,
    icon_entry: adw::EntryRow,
    protocol_dropdown: DropDown,
    host_entry: adw::EntryRow,
    port_spin: SpinButton,
    username_entry: adw::EntryRow,
    domain_entry: adw::EntryRow,
    tags_entry: adw::EntryRow,
    // Protocol stack
    protocol_stack: Stack,
    // SSH fields
    ssh_auth_dropdown: DropDown,
    ssh_key_source_dropdown: DropDown,
    ssh_key_entry: Entry,
    ssh_proxy_entry: Entry,
    ssh_identities_only: adw::SwitchRow,
    ssh_control_master: adw::SwitchRow,
    ssh_agent_forwarding: adw::SwitchRow,
    ssh_startup_entry: Entry,
    ssh_options_entry: Entry,
    // RDP fields
    rdp_client_mode_dropdown: DropDown,
    rdp_width_spin: SpinButton,
    rdp_height_spin: SpinButton,
    rdp_color_dropdown: DropDown,
    rdp_audio_mode_dropdown: DropDown,
    rdp_gateway_entry: Entry,
    rdp_printer_check: adw::SwitchRow,
    rdp_toolbar_check: adw::SwitchRow,
    rdp_custom_args_entry: Entry,
    // VNC fields
    vnc_client_mode_dropdown: DropDown,
    vnc_encoding_entry: Entry,
    vnc_compression_spin: SpinButton,
    vnc_quality_spin: SpinButton,
    vnc_view_only_check: adw::SwitchRow,
    vnc_scaling_check: adw::SwitchRow,
    vnc_clipboard_check: adw::SwitchRow,
    vnc_toolbar_check: adw::SwitchRow,
    vnc_custom_args_entry: Entry,
    vnc_size_controls: VncSizeControls,
    // SPICE fields
    spice_tls_check: adw::SwitchRow,
    spice_ca_cert_entry: Entry,
    spice_skip_verify_check: adw::SwitchRow,
    spice_usb_check: adw::SwitchRow,
    spice_clipboard_check: adw::SwitchRow,
    spice_compression_dropdown: DropDown,
    // Zero Trust fields
    zt_provider_dropdown: DropDown,
    zt_provider_stack: Stack,
    zt_aws_target_entry: Entry,
    zt_aws_profile_entry: Entry,
    zt_aws_region_entry: Entry,
    zt_gcp_instance_entry: Entry,
    zt_gcp_zone_entry: Entry,
    zt_gcp_project_entry: Entry,
    zt_azure_bastion_resource_id_entry: Entry,
    zt_azure_bastion_rg_entry: Entry,
    zt_azure_bastion_name_entry: Entry,
    zt_azure_ssh_vm_entry: Entry,
    zt_azure_ssh_rg_entry: Entry,
    zt_oci_bastion_id_entry: Entry,
    zt_oci_target_id_entry: Entry,
    zt_oci_target_ip_entry: Entry,
    zt_cf_hostname_entry: Entry,
    zt_teleport_host_entry: Entry,
    zt_teleport_cluster_entry: Entry,
    zt_tailscale_host_entry: Entry,
    zt_boundary_target_entry: Entry,
    zt_boundary_addr_entry: Entry,
    zt_hoop_connection_name_entry: Entry,
    zt_hoop_gateway_url_entry: Entry,
    zt_hoop_grpc_url_entry: Entry,
    zt_generic_command_entry: Entry,
    zt_generic_keep_shell_row: adw::SwitchRow,
    zt_custom_args_entry: Entry,
    // State
    editing_id: Rc<RefCell<Option<Uuid>>>,
    // Callback
    on_save: TemplateCallback,
}

impl TemplateDialog {
    /// Creates a new template dialog
    #[must_use]
    #[expect(
        clippy::similar_names,
        clippy::too_many_lines,
        reason = "long match dispatch with paired naming; splitting would only relocate the boilerplate"
    )]
    pub fn new(parent: Option<&impl IsA<gtk4::Widget>>) -> Self {
        let dialog = adw::Dialog::builder()
            .title(i18n("New Template"))
            .content_width(600)
            .content_height(730)
            .build();

        let parent_widget: Option<gtk4::Widget> =
            parent.map(|p| p.clone().upcast::<gtk4::Widget>());

        // Header bar with Create icon button (GNOME HIG)
        let header = adw::HeaderBar::new();
        let save_btn = Button::from_icon_name("list-add-symbolic");
        save_btn.set_tooltip_text(Some(&i18n("Create")));
        save_btn.update_property(&[gtk4::accessible::Property::Label(&i18n("Create"))]);
        save_btn.add_css_class("suggested-action");
        dialog_pack_action(&header, &save_btn);

        // Create ViewStack for tabs (libadwaita style)
        let view_stack = adw::ViewStack::new();
        view_stack.set_vexpand(true);

        // Create ViewSwitcherBar for bottom navigation (like Settings)
        let view_switcher_bar = adw::ViewSwitcherBar::builder()
            .stack(&view_stack)
            .reveal(true)
            .build();

        // Use ToolbarView for adw::Dialog
        let main_box = GtkBox::new(Orientation::Vertical, 0);
        let content_box = GtkBox::new(Orientation::Vertical, 0);
        content_box.set_vexpand(true);
        content_box.append(&view_stack);
        content_box.append(&view_switcher_bar);
        main_box.append(&header);
        main_box.append(&content_box);
        dialog.set_child(Some(&main_box));

        // === Basic Tab ===
        let (
            basic_scrolled,
            name_entry,
            description_entry,
            icon_entry,
            protocol_dropdown,
            host_entry,
            port_spin,
            username_entry,
            domain_entry,
            tags_entry,
        ) = Self::create_basic_tab();
        view_stack
            .add_titled(&basic_scrolled, Some("basic"), &i18n("Basic"))
            .set_icon_name(Some("document-properties-symbolic"));

        // === Protocol Tab ===
        let protocol_stack = Stack::new();
        let protocol_scrolled = ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .vscrollbar_policy(gtk4::PolicyType::Automatic)
            .child(&protocol_stack)
            .build();
        view_stack
            .add_titled(&protocol_scrolled, Some("protocol"), &i18n("Protocol"))
            .set_icon_name(Some("network-server-symbolic"));

        // SSH options
        let (
            ssh_box,
            ssh_auth_dropdown,
            ssh_key_source_dropdown,
            ssh_key_entry,
            ssh_proxy_entry,
            ssh_identities_only,
            ssh_control_master,
            ssh_agent_forwarding,
            ssh_startup_entry,
            ssh_options_entry,
        ) = Self::create_ssh_options();
        protocol_stack.add_named(&ssh_box, Some("ssh"));

        // Switches the protocol pages add to their Features group. They are
        // created here so the dialog keeps a handle on them for load and save.
        let rdp_printer_check = adw::SwitchRow::builder()
            .title(i18n("Printer Redirection"))
            .subtitle(i18n("Share your local printer with the remote session"))
            .active(false)
            .build();
        let rdp_toolbar_check = Self::session_toolbar_switch();
        let vnc_toolbar_check = Self::session_toolbar_switch();

        // RDP options
        let (
            rdp_box,
            rdp_client_mode_dropdown,
            rdp_width_spin,
            rdp_height_spin,
            rdp_color_dropdown,
            rdp_audio_mode_dropdown,
            rdp_gateway_entry,
            rdp_custom_args_entry,
        ) = Self::create_rdp_options(&rdp_printer_check, &rdp_toolbar_check);
        protocol_stack.add_named(&rdp_box, Some("rdp"));

        // VNC options
        let (
            vnc_box,
            vnc_client_mode_dropdown,
            vnc_encoding_entry,
            vnc_compression_spin,
            vnc_quality_spin,
            vnc_view_only_check,
            vnc_scaling_check,
            vnc_clipboard_check,
            vnc_custom_args_entry,
            vnc_size_controls,
        ) = Self::create_vnc_options(&vnc_toolbar_check);
        protocol_stack.add_named(&vnc_box, Some("vnc"));

        // SPICE options
        let (
            spice_box,
            spice_tls_check,
            spice_ca_cert_entry,
            spice_skip_verify_check,
            spice_usb_check,
            spice_clipboard_check,
            spice_compression_dropdown,
        ) = Self::create_spice_options();
        protocol_stack.add_named(&spice_box, Some("spice"));

        // Zero Trust options
        let (
            zt_box,
            zt_provider_dropdown,
            zt_provider_stack,
            zt_aws_target_entry,
            zt_aws_profile_entry,
            zt_aws_region_entry,
            zt_gcp_instance_entry,
            zt_gcp_zone_entry,
            zt_gcp_project_entry,
            zt_azure_bastion_resource_id_entry,
            zt_azure_bastion_rg_entry,
            zt_azure_bastion_name_entry,
            zt_azure_ssh_vm_entry,
            zt_azure_ssh_rg_entry,
            zt_oci_bastion_id_entry,
            zt_oci_target_id_entry,
            zt_oci_target_ip_entry,
            zt_cf_hostname_entry,
            zt_teleport_host_entry,
            zt_teleport_cluster_entry,
            zt_tailscale_host_entry,
            zt_boundary_target_entry,
            zt_boundary_addr_entry,
            zt_hoop_connection_name_entry,
            zt_hoop_gateway_url_entry,
            zt_hoop_grpc_url_entry,
            zt_generic_command_entry,
            zt_generic_keep_shell_row,
            zt_custom_args_entry,
        ) = Self::create_zerotrust_options();
        protocol_stack.add_named(&zt_box, Some("zerotrust"));

        // Set initial protocol view
        protocol_stack.set_visible_child_name("ssh");

        // Connect protocol dropdown to stack and port
        // Telnet options (minimal — just a placeholder page)
        let telnet_box = GtkBox::new(Orientation::Vertical, 12);
        telnet_box.set_margin_top(12);
        telnet_box.set_margin_bottom(12);
        telnet_box.set_margin_start(12);
        telnet_box.set_margin_end(12);
        let telnet_label = Label::new(Some(&i18n(
            "Telnet uses an external client. No additional options.",
        )));
        telnet_label.add_css_class("dim-label");
        telnet_label.set_wrap(true);
        telnet_label.set_xalign(0.0);
        telnet_box.append(&telnet_label);
        protocol_stack.add_named(&telnet_box, Some("telnet"));

        let stack_clone = protocol_stack.clone();
        let port_clone = port_spin.clone();
        protocol_dropdown.connect_selected_notify(move |dropdown| {
            let protocols = ["ssh", "rdp", "vnc", "spice", "zerotrust", "telnet"];
            let selected = dropdown.selected() as usize;
            if selected < protocols.len() {
                stack_clone.set_visible_child_name(protocols[selected]);
                let default_port = match selected {
                    1 => 3389.0,
                    2 | 3 => 5900.0,
                    5 => 23.0,
                    _ => 22.0,
                };
                let current = port_clone.value();
                if (current - 22.0).abs() < 0.5
                    || (current - 3389.0).abs() < 0.5
                    || (current - 5900.0).abs() < 0.5
                    || (current - 23.0).abs() < 0.5
                {
                    port_clone.set_value(default_port);
                }
            }
        });

        let on_save: TemplateCallback = Rc::new(RefCell::new(None));
        let editing_id: Rc<RefCell<Option<Uuid>>> = Rc::new(RefCell::new(None));

        // Connect save button
        Self::connect_save_button(
            &save_btn,
            &dialog,
            &on_save,
            &editing_id,
            &name_entry,
            &description_entry,
            &icon_entry,
            &protocol_dropdown,
            &host_entry,
            &port_spin,
            &username_entry,
            &domain_entry,
            &tags_entry,
            &ssh_auth_dropdown,
            &ssh_key_source_dropdown,
            &ssh_key_entry,
            &ssh_proxy_entry,
            &ssh_identities_only,
            &ssh_control_master,
            &ssh_agent_forwarding,
            &ssh_startup_entry,
            &ssh_options_entry,
            &rdp_client_mode_dropdown,
            &rdp_width_spin,
            &rdp_height_spin,
            &rdp_color_dropdown,
            &rdp_audio_mode_dropdown,
            &rdp_gateway_entry,
            &rdp_printer_check,
            &rdp_toolbar_check,
            &rdp_custom_args_entry,
            &vnc_client_mode_dropdown,
            &vnc_encoding_entry,
            &vnc_compression_spin,
            &vnc_quality_spin,
            &vnc_view_only_check,
            &vnc_scaling_check,
            &vnc_clipboard_check,
            &vnc_toolbar_check,
            &vnc_custom_args_entry,
            &vnc_size_controls,
            &spice_tls_check,
            &spice_ca_cert_entry,
            &spice_skip_verify_check,
            &spice_usb_check,
            &spice_clipboard_check,
            &spice_compression_dropdown,
            &zt_provider_dropdown,
            &zt_aws_target_entry,
            &zt_aws_profile_entry,
            &zt_aws_region_entry,
            &zt_gcp_instance_entry,
            &zt_gcp_zone_entry,
            &zt_gcp_project_entry,
            &zt_azure_bastion_resource_id_entry,
            &zt_azure_bastion_rg_entry,
            &zt_azure_bastion_name_entry,
            &zt_azure_ssh_vm_entry,
            &zt_azure_ssh_rg_entry,
            &zt_oci_bastion_id_entry,
            &zt_oci_target_id_entry,
            &zt_oci_target_ip_entry,
            &zt_cf_hostname_entry,
            &zt_teleport_host_entry,
            &zt_teleport_cluster_entry,
            &zt_tailscale_host_entry,
            &zt_boundary_target_entry,
            &zt_boundary_addr_entry,
            &zt_hoop_connection_name_entry,
            &zt_hoop_gateway_url_entry,
            &zt_hoop_grpc_url_entry,
            &zt_generic_command_entry,
            &zt_generic_keep_shell_row,
            &zt_custom_args_entry,
        );

        Self {
            dialog,
            parent: parent_widget,
            save_button: save_btn,
            name_entry,
            description_entry,
            icon_entry,
            protocol_dropdown,
            host_entry,
            port_spin,
            username_entry,
            domain_entry,
            tags_entry,
            protocol_stack,
            ssh_auth_dropdown,
            ssh_key_source_dropdown,
            ssh_key_entry,
            ssh_proxy_entry,
            ssh_identities_only,
            ssh_control_master,
            ssh_agent_forwarding,
            ssh_startup_entry,
            ssh_options_entry,
            rdp_client_mode_dropdown,
            rdp_width_spin,
            rdp_height_spin,
            rdp_color_dropdown,
            rdp_audio_mode_dropdown,
            rdp_gateway_entry,
            rdp_printer_check,
            rdp_toolbar_check,
            rdp_custom_args_entry,
            vnc_client_mode_dropdown,
            vnc_encoding_entry,
            vnc_compression_spin,
            vnc_quality_spin,
            vnc_view_only_check,
            vnc_scaling_check,
            vnc_clipboard_check,
            vnc_toolbar_check,
            vnc_custom_args_entry,
            vnc_size_controls,
            spice_tls_check,
            spice_ca_cert_entry,
            spice_skip_verify_check,
            spice_usb_check,
            spice_clipboard_check,
            spice_compression_dropdown,
            zt_provider_dropdown,
            zt_provider_stack,
            zt_aws_target_entry,
            zt_aws_profile_entry,
            zt_aws_region_entry,
            zt_gcp_instance_entry,
            zt_gcp_zone_entry,
            zt_gcp_project_entry,
            zt_azure_bastion_resource_id_entry,
            zt_azure_bastion_rg_entry,
            zt_azure_bastion_name_entry,
            zt_azure_ssh_vm_entry,
            zt_azure_ssh_rg_entry,
            zt_oci_bastion_id_entry,
            zt_oci_target_id_entry,
            zt_oci_target_ip_entry,
            zt_cf_hostname_entry,
            zt_teleport_host_entry,
            zt_teleport_cluster_entry,
            zt_tailscale_host_entry,
            zt_boundary_target_entry,
            zt_boundary_addr_entry,
            zt_hoop_connection_name_entry,
            zt_hoop_gateway_url_entry,
            zt_hoop_grpc_url_entry,
            zt_generic_command_entry,
            zt_generic_keep_shell_row,
            zt_custom_args_entry,
            editing_id,
            on_save,
        }
    }

    fn create_basic_tab() -> (
        ScrolledWindow,
        adw::EntryRow,
        adw::EntryRow,
        adw::EntryRow,
        DropDown,
        adw::EntryRow,
        SpinButton,
        adw::EntryRow,
        adw::EntryRow,
        adw::EntryRow,
    ) {
        let scrolled = ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .vscrollbar_policy(gtk4::PolicyType::Automatic)
            .vexpand(true)
            .build();

        let clamp = adw::Clamp::builder()
            .maximum_size(600)
            .tightening_threshold(400)
            .build();

        let content = GtkBox::new(Orientation::Vertical, 12);
        content.set_margin_top(12);
        content.set_margin_bottom(12);
        content.set_margin_start(12);
        content.set_margin_end(12);

        // === Template Info Group ===
        let info_group = adw::PreferencesGroup::builder()
            .title(i18n("Template Info"))
            .build();

        // Name - use EntryRow for proper width
        let name_entry = adw::EntryRow::builder().title(i18n("Name")).build();
        info_group.add(&name_entry);

        // Description - use EntryRow for proper width
        let description_entry = adw::EntryRow::builder().title(i18n("Description")).build();
        info_group.add(&description_entry);

        // Icon - emoji or GTK icon name
        let icon_entry = adw::EntryRow::builder().title(i18n("Icon")).build();
        icon_entry.set_tooltip_text(Some(&i18n(
            "Pick a monochrome icon with the button, or type an emoji or icon name (optional)",
        )));
        icon_entry.add_suffix(&super::icon_picker::button(&icon_entry));
        icon_entry.connect_changed(|entry| entry.remove_css_class("error"));
        info_group.add(&icon_entry);

        // Protocol
        let protocols = StringList::new(&["SSH", "RDP", "VNC", "SPICE", "ZeroTrust", "Telnet"]);
        let protocol_dropdown = DropDown::builder()
            .model(&protocols)
            .valign(gtk4::Align::Center)
            .build();

        let protocol_row = adw::ActionRow::builder()
            .title(i18n("Protocol"))
            .subtitle(i18n("Connection protocol type"))
            .build();
        protocol_row.add_suffix(&protocol_dropdown);
        info_group.add(&protocol_row);

        content.append(&info_group);

        // === Default Values Group ===
        let defaults_group = adw::PreferencesGroup::builder()
            .title(i18n("Default Values"))
            .description(i18n(
                "Pre-filled when creating connections from this template",
            ))
            .build();

        // Host - use EntryRow for proper width
        let host_entry = adw::EntryRow::builder().title(i18n("Host")).build();
        defaults_group.add(&host_entry);

        // Port
        let port_spin = SpinButton::with_range(1.0, 65535.0, 1.0);
        port_spin.set_value(22.0);
        port_spin.set_valign(gtk4::Align::Center);

        let port_row = adw::ActionRow::builder()
            .title(i18n("Port"))
            .subtitle(i18n("Default connection port"))
            .build();
        port_row.add_suffix(&port_spin);
        defaults_group.add(&port_row);

        // Username - use EntryRow for proper width
        let username_entry = adw::EntryRow::builder().title(i18n("Username")).build();
        defaults_group.add(&username_entry);

        // Domain - use EntryRow for proper width
        let domain_entry = adw::EntryRow::builder().title(i18n("Domain")).build();
        defaults_group.add(&domain_entry);

        // Tags - use EntryRow for proper width
        let tags_entry = adw::EntryRow::builder().title(i18n("Tags")).build();
        defaults_group.add(&tags_entry);

        content.append(&defaults_group);

        clamp.set_child(Some(&content));
        scrolled.set_child(Some(&clamp));

        (
            scrolled,
            name_entry,
            description_entry,
            icon_entry,
            protocol_dropdown,
            host_entry,
            port_spin,
            username_entry,
            domain_entry,
            tags_entry,
        )
    }

    fn create_ssh_options() -> (
        GtkBox,
        DropDown,
        DropDown,
        Entry,
        Entry,
        adw::SwitchRow,
        adw::SwitchRow,
        adw::SwitchRow,
        Entry,
        Entry,
    ) {
        let scrolled = ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .vscrollbar_policy(gtk4::PolicyType::Automatic)
            .vexpand(true)
            .build();

        let clamp = adw::Clamp::builder()
            .maximum_size(600)
            .tightening_threshold(400)
            .build();

        let content = GtkBox::new(Orientation::Vertical, 12);
        content.set_margin_top(12);
        content.set_margin_bottom(12);
        content.set_margin_start(12);
        content.set_margin_end(12);

        // === Authentication Group ===
        let auth_group = adw::PreferencesGroup::builder()
            .title(i18n("Authentication"))
            .build();

        // Auth method dropdown
        let auth_items: Vec<String> = vec![
            i18n("Password"),
            i18n("Public Key"),
            i18n("Keyboard Interactive"),
            i18n("SSH Agent"),
            i18n("Security Key (FIDO2)"),
        ];
        let auth_strs: Vec<&str> = auth_items.iter().map(String::as_str).collect();
        let auth_list = StringList::new(&auth_strs);
        let auth_dropdown = DropDown::builder()
            .model(&auth_list)
            .valign(gtk4::Align::Center)
            .build();
        auth_dropdown.set_selected(0);

        let auth_row = adw::ActionRow::builder()
            .title(i18n("Method"))
            .subtitle(i18n("How to authenticate with the server"))
            .build();
        auth_row.add_suffix(&auth_dropdown);
        auth_group.add(&auth_row);

        // Key source dropdown
        let ks_items: Vec<String> = vec![i18n("Default"), i18n("File"), i18n("Agent")];
        let ks_strs: Vec<&str> = ks_items.iter().map(String::as_str).collect();
        let key_source_list = StringList::new(&ks_strs);
        let key_source_dropdown = DropDown::builder()
            .model(&key_source_list)
            .valign(gtk4::Align::Center)
            .build();
        key_source_dropdown.set_selected(0);

        let key_source_row = adw::ActionRow::builder()
            .title(i18n("Key Source"))
            .subtitle(i18n("Where to get the SSH key from"))
            .build();
        key_source_row.add_suffix(&key_source_dropdown);
        auth_group.add(&key_source_row);

        // Key file entry
        let key_entry = Entry::builder()
            .hexpand(true)
            .placeholder_text(i18n("Path to SSH key"))
            .valign(gtk4::Align::Center)
            .build();

        let key_file_row = adw::ActionRow::builder()
            .title(i18n("Key File"))
            .subtitle(i18n("Path to private key file"))
            .build();
        key_file_row.add_suffix(&key_entry);
        auth_group.add(&key_file_row);

        content.append(&auth_group);

        // === Connection Options Group ===
        let connection_group = adw::PreferencesGroup::builder()
            .title(i18n("Connection"))
            .build();

        // ProxyJump entry
        let proxy_entry = Entry::builder()
            .hexpand(true)
            .placeholder_text("user@jumphost")
            .valign(gtk4::Align::Center)
            .build();

        let proxy_row = adw::ActionRow::builder()
            .title(i18n("ProxyJump"))
            .subtitle(i18n("Jump host for tunneling (-J)"))
            .build();
        proxy_row.add_suffix(&proxy_entry);
        connection_group.add(&proxy_row);

        // IdentitiesOnly switch
        let identities_only = adw::SwitchRow::builder()
            .title(i18n("Use Only Specified Key"))
            .subtitle(i18n("Prevents trying other keys (IdentitiesOnly)"))
            .build();
        connection_group.add(&identities_only);

        // ControlMaster switch
        let control_master = adw::SwitchRow::builder()
            .title(i18n("Connection Multiplexing"))
            .subtitle(i18n("Reuse connections (ControlMaster)"))
            .build();
        connection_group.add(&control_master);

        content.append(&connection_group);

        // === Session Group ===
        let session_group = adw::PreferencesGroup::builder()
            .title(i18n("Session"))
            .build();

        // Agent Forwarding switch
        let agent_forwarding = adw::SwitchRow::builder()
            .title(i18n("Agent Forwarding"))
            .subtitle(i18n("Forward SSH agent to remote host (-A)"))
            .build();
        session_group.add(&agent_forwarding);

        // Startup command entry
        let startup_entry = Entry::builder()
            .hexpand(true)
            .placeholder_text(i18n("Command to run on connect"))
            .valign(gtk4::Align::Center)
            .build();

        let startup_row = adw::ActionRow::builder()
            .title(i18n("Startup Command"))
            .subtitle(i18n("Execute after connection established"))
            .build();
        startup_row.add_suffix(&startup_entry);
        session_group.add(&startup_row);

        // Custom options entry
        let options_entry = Entry::builder()
            .hexpand(true)
            .placeholder_text(i18n("Key=Value, Key2=Value2"))
            .valign(gtk4::Align::Center)
            .build();

        let options_row = adw::ActionRow::builder()
            .title(i18n("Custom Options"))
            .subtitle(i18n("Additional SSH options"))
            .build();
        options_row.add_suffix(&options_entry);
        session_group.add(&options_row);

        content.append(&session_group);

        clamp.set_child(Some(&content));
        scrolled.set_child(Some(&clamp));

        let vbox = GtkBox::new(Orientation::Vertical, 0);
        vbox.append(&scrolled);

        (
            vbox,
            auth_dropdown,
            key_source_dropdown,
            key_entry,
            proxy_entry,
            identities_only,
            control_master,
            agent_forwarding,
            startup_entry,
            options_entry,
        )
    }

    /// Session toolbar switch, worded as in the connection editor. It is
    /// stated positively while the stored field reads `hide_floating_toolbar`.
    fn session_toolbar_switch() -> adw::SwitchRow {
        adw::SwitchRow::builder()
            .title(i18n("Session Toolbar"))
            .subtitle(i18n(
                "Turn off to remove the floating toolbar and its reveal arrow. Ctrl+Alt+Del and the toolbar buttons go with it.",
            ))
            .active(true)
            .build()
    }

    fn create_rdp_options(
        printer_check: &adw::SwitchRow,
        toolbar_check: &adw::SwitchRow,
    ) -> (
        GtkBox,
        DropDown,
        SpinButton,
        SpinButton,
        DropDown,
        DropDown,
        Entry,
        Entry,
    ) {
        let scrolled = ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .vscrollbar_policy(gtk4::PolicyType::Automatic)
            .vexpand(true)
            .build();

        let clamp = adw::Clamp::builder()
            .maximum_size(600)
            .tightening_threshold(400)
            .build();

        let content = GtkBox::new(Orientation::Vertical, 12);
        content.set_margin_top(12);
        content.set_margin_bottom(12);
        content.set_margin_start(12);
        content.set_margin_end(12);

        // === Display Group ===
        let display_group = adw::PreferencesGroup::builder()
            .title(i18n("Display"))
            .build();

        // Client mode dropdown
        let client_mode_items: Vec<String> = vec![
            i18n(RdpClientMode::Embedded.display_name()),
            i18n(RdpClientMode::External.display_name()),
        ];
        let client_mode_strs: Vec<&str> = client_mode_items.iter().map(String::as_str).collect();
        let client_mode_list = StringList::new(&client_mode_strs);
        let client_mode_dropdown = DropDown::builder()
            .model(&client_mode_list)
            .valign(gtk4::Align::Center)
            .build();

        let client_mode_row = adw::ActionRow::builder()
            .title(i18n("Client Mode"))
            .subtitle(i18n(
                "Embedded renders in tab, External opens separate window",
            ))
            .build();
        client_mode_row.add_suffix(&client_mode_dropdown);
        display_group.add(&client_mode_row);

        // Resolution
        let res_box = GtkBox::new(Orientation::Horizontal, 4);
        res_box.set_valign(gtk4::Align::Center);
        let width_adj = gtk4::Adjustment::new(1920.0, 640.0, 7680.0, 1.0, 100.0, 0.0);
        let width_spin = SpinButton::builder()
            .adjustment(&width_adj)
            .climb_rate(1.0)
            .digits(0)
            .build();
        let x_label = Label::new(Some("×"));
        let height_adj = gtk4::Adjustment::new(1080.0, 480.0, 4320.0, 1.0, 100.0, 0.0);
        let height_spin = SpinButton::builder()
            .adjustment(&height_adj)
            .climb_rate(1.0)
            .digits(0)
            .build();
        res_box.append(&width_spin);
        res_box.append(&x_label);
        res_box.append(&height_spin);

        let resolution_row = adw::ActionRow::builder()
            .title(i18n("Resolution"))
            .subtitle(i18n("Width × Height in pixels"))
            .build();
        resolution_row.add_suffix(&res_box);
        display_group.add(&resolution_row);

        // Color depth. Index 0 is "Negotiate": it stores `None`, so no `/bpp:`
        // is sent and FreeRDP negotiates the depth with the server. Some servers
        // (KRdp, and the hosts in #381) answer an explicit `/bpp:` with
        // DEACTIVATE_ALL.
        let color_items: Vec<String> = vec![
            i18n("Negotiate (server default)"),
            i18n("32-bit (True Color)"),
            i18n("24-bit"),
            i18n("16-bit (High Color)"),
            i18n("15-bit"),
            i18n("8-bit"),
        ];
        let color_strs: Vec<&str> = color_items.iter().map(String::as_str).collect();
        let color_list = StringList::new(&color_strs);
        let color_dropdown = DropDown::new(Some(color_list), gtk4::Expression::NONE);
        color_dropdown.set_selected(0);
        color_dropdown.set_valign(gtk4::Align::Center);

        let color_row = adw::ActionRow::builder()
            .title(i18n("Color Depth"))
            .subtitle(i18n("Higher values provide better quality"))
            .build();
        color_row.add_suffix(&color_dropdown);
        display_group.add(&color_row);

        // Dynamic visibility: hide resolution/color when Embedded mode selected
        let resolution_row_clone = resolution_row.clone();
        let color_row_clone = color_row.clone();
        client_mode_dropdown.connect_selected_notify(move |dropdown| {
            let is_embedded = dropdown.selected() == 0;
            resolution_row_clone.set_visible(!is_embedded);
            color_row_clone.set_visible(!is_embedded);
        });

        // Initial state: Embedded - hide resolution/color
        resolution_row.set_visible(false);
        color_row.set_visible(false);

        content.append(&display_group);

        // === Features Group ===
        let features_group = adw::PreferencesGroup::builder()
            .title(i18n("Features"))
            .build();

        // Audio routing — three states, see RdpAudioMode (issue #245)
        let audio_items: Vec<String> = RdpAudioMode::all()
            .iter()
            .map(|m| super::rdp_audio_mode_label(*m))
            .collect();
        let audio_strs: Vec<&str> = audio_items.iter().map(String::as_str).collect();
        let audio_list = StringList::new(&audio_strs);
        let audio_mode_dropdown = DropDown::builder()
            .model(&audio_list)
            .valign(gtk4::Align::Center)
            .build();
        audio_mode_dropdown.set_selected(RdpAudioMode::default().index());
        let audio_row = adw::ActionRow::builder()
            .title(i18n("Audio"))
            .subtitle(i18n("Where the remote sound is played"))
            .build();
        audio_row.add_suffix(&audio_mode_dropdown);
        features_group.add(&audio_row);

        // Gateway
        let gateway_entry = Entry::builder()
            .hexpand(true)
            .placeholder_text("gateway.example.com")
            .valign(gtk4::Align::Center)
            .build();

        let gateway_row = adw::ActionRow::builder()
            .title(i18n("RDP Gateway"))
            .subtitle(i18n("Remote Desktop Gateway server"))
            .build();
        gateway_row.add_suffix(&gateway_entry);
        features_group.add(&gateway_row);
        features_group.add(printer_check);
        features_group.add(toolbar_check);

        content.append(&features_group);

        // === Advanced Group ===
        let advanced_group = adw::PreferencesGroup::builder()
            .title(i18n("Advanced"))
            .build();

        let custom_args_entry = Entry::builder()
            .hexpand(true)
            .placeholder_text(i18n("Additional command-line arguments"))
            .valign(gtk4::Align::Center)
            .build();

        let args_row = adw::ActionRow::builder()
            .title(i18n("Custom Arguments"))
            .subtitle(i18n("Extra FreeRDP command-line options"))
            .build();
        args_row.add_suffix(&custom_args_entry);
        advanced_group.add(&args_row);

        content.append(&advanced_group);

        clamp.set_child(Some(&content));
        scrolled.set_child(Some(&clamp));

        let vbox = GtkBox::new(Orientation::Vertical, 0);
        vbox.append(&scrolled);

        (
            vbox,
            client_mode_dropdown,
            width_spin,
            height_spin,
            color_dropdown,
            audio_mode_dropdown,
            gateway_entry,
            custom_args_entry,
        )
    }

    fn create_vnc_options(
        toolbar_check: &adw::SwitchRow,
    ) -> (
        GtkBox,
        DropDown,
        Entry,
        SpinButton,
        SpinButton,
        adw::SwitchRow,
        adw::SwitchRow,
        adw::SwitchRow,
        Entry,
        VncSizeControls,
    ) {
        let scrolled = ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .vscrollbar_policy(gtk4::PolicyType::Automatic)
            .vexpand(true)
            .build();

        let clamp = adw::Clamp::builder()
            .maximum_size(600)
            .tightening_threshold(400)
            .build();

        let content = GtkBox::new(Orientation::Vertical, 12);
        content.set_margin_top(12);
        content.set_margin_bottom(12);
        content.set_margin_start(12);
        content.set_margin_end(12);

        // === Display Group ===
        let display_group = adw::PreferencesGroup::builder()
            .title(i18n("Display"))
            .build();

        // Client mode dropdown
        let vnc_mode_items: Vec<String> = vec![
            i18n(VncClientMode::Embedded.display_name()),
            i18n(VncClientMode::External.display_name()),
        ];
        let vnc_mode_strs: Vec<&str> = vnc_mode_items.iter().map(String::as_str).collect();
        let client_mode_list = StringList::new(&vnc_mode_strs);
        let client_mode_dropdown = DropDown::builder()
            .model(&client_mode_list)
            .valign(gtk4::Align::Center)
            .build();

        let client_mode_row = adw::ActionRow::builder()
            .title(i18n("Client Mode"))
            .subtitle(i18n(
                "Embedded renders in tab, External opens separate window",
            ))
            .build();
        client_mode_row.add_suffix(&client_mode_dropdown);
        display_group.add(&client_mode_row);

        // Scaling
        let scaling_check = adw::SwitchRow::builder()
            .title(i18n("Scale Display"))
            .subtitle(i18n("Scale display to fit window"))
            .active(true)
            .build();
        display_group.add(&scaling_check);

        content.append(&display_group);

        // === Encoding Group ===
        let encoding_group = adw::PreferencesGroup::builder()
            .title(i18n("Encoding"))
            .build();

        // Desktop size and its fixed resolution (embedded client only)
        let size_controls = VncSizeControls::new();
        let desktop_size_row = adw::ActionRow::builder()
            .title(i18n("Desktop Size"))
            .subtitle(i18n(
                "Fit to window resizes the server's desktop; Server size leaves it alone (embedded client only)",
            ))
            .build();
        desktop_size_row.add_suffix(&size_controls.mode);
        display_group.add(&desktop_size_row);
        let resolution_box = GtkBox::new(Orientation::Horizontal, 4);
        resolution_box.set_valign(gtk4::Align::Center);
        resolution_box.append(&size_controls.width);
        resolution_box.append(&Label::new(Some("×")));
        resolution_box.append(&size_controls.height);
        let resolution_row = adw::ActionRow::builder()
            .title(i18n("Resolution"))
            .subtitle(i18n("Width × Height in pixels"))
            .build();
        resolution_row.add_suffix(&resolution_box);
        resolution_row.set_visible(false);
        display_group.add(&resolution_row);
        {
            let resolution_row = resolution_row.clone();
            size_controls.mode.connect_selected_notify(move |dropdown| {
                resolution_row.set_visible(
                    VncDesktopSize::from_index(dropdown.selected()).uses_stored_resolution(),
                );
            });
        }

        // Encoding entry
        let encoding_entry = Entry::builder()
            .hexpand(true)
            .placeholder_text("tight, zrle, hextile")
            .valign(gtk4::Align::Center)
            .build();

        let encoding_row = adw::ActionRow::builder()
            .title(i18n("Encoding"))
            .subtitle(i18n("Preferred encoding methods"))
            .build();
        encoding_row.add_suffix(&encoding_entry);
        encoding_group.add(&encoding_row);

        // Compression level
        let compression_adj = gtk4::Adjustment::new(6.0, 0.0, 9.0, 1.0, 1.0, 0.0);
        let compression_spin = SpinButton::builder()
            .adjustment(&compression_adj)
            .climb_rate(1.0)
            .digits(0)
            .valign(gtk4::Align::Center)
            .build();

        let compression_row = adw::ActionRow::builder()
            .title(i18n("Compression Level"))
            .subtitle(i18n("0 (fastest) to 9 (best compression)"))
            .build();
        compression_row.add_suffix(&compression_spin);
        encoding_group.add(&compression_row);

        // Quality level
        let quality_adj = gtk4::Adjustment::new(6.0, 0.0, 9.0, 1.0, 1.0, 0.0);
        let quality_spin = SpinButton::builder()
            .adjustment(&quality_adj)
            .climb_rate(1.0)
            .digits(0)
            .valign(gtk4::Align::Center)
            .build();

        let quality_row = adw::ActionRow::builder()
            .title(i18n("Quality Level"))
            .subtitle(i18n("0 (lowest) to 9 (best quality)"))
            .build();
        quality_row.add_suffix(&quality_spin);
        encoding_group.add(&quality_row);

        content.append(&encoding_group);

        // === Features Group ===
        let features_group = adw::PreferencesGroup::builder()
            .title(i18n("Features"))
            .build();

        // View only
        let view_only_check = adw::SwitchRow::builder()
            .title(i18n("View Only"))
            .subtitle(i18n("Disable keyboard and mouse input"))
            .build();
        features_group.add(&view_only_check);

        // Clipboard sharing
        let clipboard_check = adw::SwitchRow::builder()
            .title(i18n("Clipboard Sharing"))
            .subtitle(i18n("Share clipboard between local and remote"))
            .active(true)
            .build();
        features_group.add(&clipboard_check);
        features_group.add(toolbar_check);

        content.append(&features_group);

        // === Advanced Group ===
        let advanced_group = adw::PreferencesGroup::builder()
            .title(i18n("Advanced"))
            .build();

        let custom_args_entry = Entry::builder()
            .hexpand(true)
            .placeholder_text(i18n("Additional arguments"))
            .valign(gtk4::Align::Center)
            .build();

        let args_row = adw::ActionRow::builder()
            .title(i18n("Custom Arguments"))
            .subtitle(i18n("Extra TigerVNC command-line options"))
            .build();
        args_row.add_suffix(&custom_args_entry);
        advanced_group.add(&args_row);

        content.append(&advanced_group);

        clamp.set_child(Some(&content));
        scrolled.set_child(Some(&clamp));

        let vbox = GtkBox::new(Orientation::Vertical, 0);
        vbox.append(&scrolled);

        (
            vbox,
            client_mode_dropdown,
            encoding_entry,
            compression_spin,
            quality_spin,
            view_only_check,
            scaling_check,
            clipboard_check,
            custom_args_entry,
            size_controls,
        )
    }

    fn create_spice_options() -> (
        GtkBox,
        adw::SwitchRow,
        Entry,
        adw::SwitchRow,
        adw::SwitchRow,
        adw::SwitchRow,
        DropDown,
    ) {
        let scrolled = ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .vscrollbar_policy(gtk4::PolicyType::Automatic)
            .vexpand(true)
            .build();

        let clamp = adw::Clamp::builder()
            .maximum_size(600)
            .tightening_threshold(400)
            .build();

        let content = GtkBox::new(Orientation::Vertical, 12);
        content.set_margin_top(12);
        content.set_margin_bottom(12);
        content.set_margin_start(12);
        content.set_margin_end(12);

        // === Security Group ===
        let security_group = adw::PreferencesGroup::builder()
            .title(i18n("Security"))
            .build();

        // TLS encryption
        let tls_check = adw::SwitchRow::builder()
            .title(i18n("TLS Encryption"))
            .subtitle(i18n("Enable encrypted connection"))
            .build();
        security_group.add(&tls_check);

        // CA Certificate
        let ca_cert_entry = Entry::builder()
            .hexpand(true)
            .placeholder_text(i18n("Path to CA certificate (optional)"))
            .valign(gtk4::Align::Center)
            .build();

        let ca_cert_row = adw::ActionRow::builder()
            .title(i18n("CA Certificate"))
            .subtitle(i18n("Certificate authority file for TLS"))
            .build();
        ca_cert_row.add_suffix(&ca_cert_entry);
        security_group.add(&ca_cert_row);

        // Skip verification
        let skip_verify_check = adw::SwitchRow::builder()
            .title(i18n("Skip Certificate Verification"))
            .subtitle(i18n("Insecure: do not verify server certificate"))
            .build();
        security_group.add(&skip_verify_check);

        // Dynamic visibility: show CA cert and skip verify only when TLS enabled
        let ca_cert_row_clone = ca_cert_row.clone();
        let skip_verify_check_clone = skip_verify_check.clone();
        tls_check.connect_active_notify(move |check| {
            let is_tls = check.is_active();
            ca_cert_row_clone.set_visible(is_tls);
            skip_verify_check_clone.set_visible(is_tls);
        });

        // Initial state: TLS disabled - hide related fields
        ca_cert_row.set_visible(false);
        skip_verify_check.set_visible(false);

        content.append(&security_group);

        // === Features Group ===
        let features_group = adw::PreferencesGroup::builder()
            .title(i18n("Features"))
            .build();

        // USB redirection
        let usb_check = adw::SwitchRow::builder()
            .title(i18n("USB Redirection"))
            .subtitle(i18n("Redirect USB devices to remote"))
            .build();
        features_group.add(&usb_check);

        // Clipboard sharing
        let clipboard_check = adw::SwitchRow::builder()
            .title(i18n("Clipboard Sharing"))
            .subtitle(i18n("Share clipboard between local and remote"))
            .active(true)
            .build();
        features_group.add(&clipboard_check);

        content.append(&features_group);

        // === Performance Group ===
        let performance_group = adw::PreferencesGroup::builder()
            .title(i18n("Performance"))
            .build();

        // Image compression
        let compression_items: Vec<String> = vec![
            i18n("Auto"),
            i18n("Off"),
            "GLZ".to_string(),
            "LZ".to_string(),
            "QUIC".to_string(),
        ];
        let compression_strs: Vec<&str> = compression_items.iter().map(String::as_str).collect();
        let compression_list = StringList::new(&compression_strs);
        let compression_dropdown = DropDown::new(Some(compression_list), gtk4::Expression::NONE);
        compression_dropdown.set_selected(0);
        compression_dropdown.set_valign(gtk4::Align::Center);

        let compression_row = adw::ActionRow::builder()
            .title(i18n("Image Compression"))
            .subtitle(i18n("Algorithm for image data compression"))
            .build();
        compression_row.add_suffix(&compression_dropdown);
        performance_group.add(&compression_row);

        content.append(&performance_group);

        clamp.set_child(Some(&content));
        scrolled.set_child(Some(&clamp));

        let vbox = GtkBox::new(Orientation::Vertical, 0);
        vbox.append(&scrolled);

        (
            vbox,
            tls_check,
            ca_cert_entry,
            skip_verify_check,
            usb_check,
            clipboard_check,
            compression_dropdown,
        )
    }

    #[expect(
        clippy::similar_names,
        clippy::too_many_lines,
        clippy::type_complexity,
        reason = "long match dispatch returning a documented tuple with paired naming; restructuring would only relocate the boilerplate"
    )]
    fn create_zerotrust_options() -> (
        GtkBox,
        DropDown,
        Stack,
        Entry,
        Entry,
        Entry,
        Entry,
        Entry,
        Entry,
        Entry,
        Entry,
        Entry,
        Entry,
        Entry,
        Entry,
        Entry,
        Entry,
        Entry,
        Entry,
        Entry,
        Entry,
        Entry,
        Entry,
        Entry,
        Entry,
        Entry,
        Entry,
        adw::SwitchRow,
        Entry,
    ) {
        let scrolled = ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .vscrollbar_policy(gtk4::PolicyType::Automatic)
            .vexpand(true)
            .build();

        let clamp = adw::Clamp::builder()
            .maximum_size(600)
            .tightening_threshold(400)
            .build();

        let content = GtkBox::new(Orientation::Vertical, 12);
        content.set_margin_top(12);
        content.set_margin_bottom(12);
        content.set_margin_start(12);
        content.set_margin_end(12);

        // === Provider Selection Group ===
        let provider_group = adw::PreferencesGroup::builder()
            .title(i18n("Provider"))
            .build();

        let provider_list = StringList::new(&[
            "AWS Session Manager",
            "GCP IAP Tunnel",
            "Azure Bastion",
            "Azure SSH (AAD)",
            "OCI Bastion",
            "Cloudflare Access",
            "Teleport",
            "Tailscale SSH",
            "HashiCorp Boundary",
            "Hoop.dev",
            i18n("Generic Command").as_str(),
        ]);
        let provider_dropdown = DropDown::new(Some(provider_list), gtk4::Expression::NONE);
        provider_dropdown.set_selected(0);
        provider_dropdown.set_valign(gtk4::Align::Center);

        let provider_row = adw::ActionRow::builder()
            .title(i18n("Zero Trust Provider"))
            .subtitle(i18n("Select your identity-aware proxy service"))
            .build();
        provider_row.add_suffix(&provider_dropdown);
        provider_group.add(&provider_row);

        content.append(&provider_group);

        // Provider-specific stack
        let provider_stack = Stack::new();
        provider_stack.set_vexpand(true);

        // AWS SSM
        let (aws_box, aws_target, aws_profile, aws_region) = Self::create_aws_fields();
        provider_stack.add_named(&aws_box, Some("aws_ssm"));

        // GCP IAP
        let (gcp_box, gcp_instance, gcp_zone, gcp_project) = Self::create_gcp_fields();
        provider_stack.add_named(&gcp_box, Some("gcp_iap"));

        // Azure Bastion
        let (azure_bastion_box, azure_bastion_resource_id, azure_bastion_rg, azure_bastion_name) =
            Self::create_azure_bastion_fields();
        provider_stack.add_named(&azure_bastion_box, Some("azure_bastion"));

        // Azure SSH
        let (azure_ssh_box, azure_ssh_vm, azure_ssh_rg) = Self::create_azure_ssh_fields();
        provider_stack.add_named(&azure_ssh_box, Some("azure_ssh"));

        // OCI Bastion
        let (oci_box, oci_bastion_id, oci_target_id, oci_target_ip) = Self::create_oci_fields();
        provider_stack.add_named(&oci_box, Some("oci_bastion"));

        // Cloudflare
        let (cf_box, cf_hostname) = Self::create_cloudflare_fields();
        provider_stack.add_named(&cf_box, Some("cloudflare"));

        // Teleport
        let (teleport_box, teleport_host, teleport_cluster) = Self::create_teleport_fields();
        provider_stack.add_named(&teleport_box, Some("teleport"));

        // Tailscale
        let (tailscale_box, tailscale_host) = Self::create_tailscale_fields();
        provider_stack.add_named(&tailscale_box, Some("tailscale"));

        // Boundary
        let (boundary_box, boundary_target, boundary_addr) = Self::create_boundary_fields();
        provider_stack.add_named(&boundary_box, Some("boundary"));

        // Hoop.dev
        let (hoop_box, hoop_connection_name, hoop_gateway_url, hoop_grpc_url) =
            Self::create_hoop_dev_fields();
        provider_stack.add_named(&hoop_box, Some("hoop_dev"));

        // Generic
        let (generic_box, generic_command, generic_keep_shell) = Self::create_generic_fields();
        provider_stack.add_named(&generic_box, Some("generic"));

        provider_stack.set_visible_child_name("aws_ssm");
        content.append(&provider_stack);

        let stack_clone = provider_stack.clone();
        provider_dropdown.connect_selected_notify(move |dropdown| {
            let providers = [
                "aws_ssm",
                "gcp_iap",
                "azure_bastion",
                "azure_ssh",
                "oci_bastion",
                "cloudflare",
                "teleport",
                "tailscale",
                "boundary",
                "hoop_dev",
                "generic",
            ];
            let selected = dropdown.selected() as usize;
            if selected < providers.len() {
                stack_clone.set_visible_child_name(providers[selected]);
            }
        });

        // === Advanced Group ===
        let advanced_group = adw::PreferencesGroup::builder()
            .title(i18n("Advanced"))
            .build();

        let custom_args_entry = Entry::builder()
            .hexpand(true)
            .placeholder_text(i18n("Additional command-line arguments"))
            .valign(gtk4::Align::Center)
            .build();

        let args_row = adw::ActionRow::builder()
            .title(i18n("Custom Arguments"))
            .subtitle(i18n("Extra provider CLI options"))
            .build();
        args_row.add_suffix(&custom_args_entry);
        advanced_group.add(&args_row);

        content.append(&advanced_group);

        clamp.set_child(Some(&content));
        scrolled.set_child(Some(&clamp));

        let vbox = GtkBox::new(Orientation::Vertical, 0);
        vbox.append(&scrolled);

        (
            vbox,
            provider_dropdown,
            provider_stack,
            aws_target,
            aws_profile,
            aws_region,
            gcp_instance,
            gcp_zone,
            gcp_project,
            azure_bastion_resource_id,
            azure_bastion_rg,
            azure_bastion_name,
            azure_ssh_vm,
            azure_ssh_rg,
            oci_bastion_id,
            oci_target_id,
            oci_target_ip,
            cf_hostname,
            teleport_host,
            teleport_cluster,
            tailscale_host,
            boundary_target,
            boundary_addr,
            hoop_connection_name,
            hoop_gateway_url,
            hoop_grpc_url,
            generic_command,
            generic_keep_shell,
            custom_args_entry,
        )
    }

    fn create_aws_fields() -> (GtkBox, Entry, Entry, Entry) {
        let content = GtkBox::new(Orientation::Vertical, 12);

        let group = adw::PreferencesGroup::builder()
            .title(i18n("AWS Session Manager"))
            .build();

        let target_entry = Entry::builder()
            .hexpand(true)
            .placeholder_text("i-0123456789abcdef0")
            .valign(gtk4::Align::Center)
            .build();
        let target_row = adw::ActionRow::builder()
            .title(i18n("Instance ID"))
            .subtitle(i18n("EC2 instance ID to connect to"))
            .build();
        target_row.add_suffix(&target_entry);
        group.add(&target_row);

        let profile_entry = Entry::builder()
            .hexpand(true)
            .placeholder_text("default")
            .text("default")
            .valign(gtk4::Align::Center)
            .build();
        let profile_row = adw::ActionRow::builder()
            .title(i18n("AWS Profile"))
            .subtitle(i18n("Named profile from ~/.aws/credentials"))
            .build();
        profile_row.add_suffix(&profile_entry);
        group.add(&profile_row);

        let region_entry = Entry::builder()
            .hexpand(true)
            .placeholder_text("us-east-1 (optional)")
            .valign(gtk4::Align::Center)
            .build();
        let region_row = adw::ActionRow::builder()
            .title(i18n("Region"))
            .subtitle(i18n("AWS region (uses profile default if empty)"))
            .build();
        region_row.add_suffix(&region_entry);
        group.add(&region_row);

        content.append(&group);

        (content, target_entry, profile_entry, region_entry)
    }

    fn create_gcp_fields() -> (GtkBox, Entry, Entry, Entry) {
        let content = GtkBox::new(Orientation::Vertical, 12);

        let group = adw::PreferencesGroup::builder()
            .title(i18n("GCP IAP Tunnel"))
            .build();

        let instance_entry = Entry::builder()
            .hexpand(true)
            .placeholder_text("my-instance")
            .valign(gtk4::Align::Center)
            .build();
        let instance_row = adw::ActionRow::builder()
            .title(i18n("Instance"))
            .subtitle(i18n("Compute Engine instance name"))
            .build();
        instance_row.add_suffix(&instance_entry);
        group.add(&instance_row);

        let zone_entry = Entry::builder()
            .hexpand(true)
            .placeholder_text("us-central1-a")
            .valign(gtk4::Align::Center)
            .build();
        let zone_row = adw::ActionRow::builder()
            .title(i18n("Zone"))
            .subtitle(i18n("GCP zone where instance is located"))
            .build();
        zone_row.add_suffix(&zone_entry);
        group.add(&zone_row);

        let project_entry = Entry::builder()
            .hexpand(true)
            .placeholder_text("my-project (optional)")
            .valign(gtk4::Align::Center)
            .build();
        let project_row = adw::ActionRow::builder()
            .title(i18n("Project"))
            .subtitle(i18n("GCP project ID (uses default if empty)"))
            .build();
        project_row.add_suffix(&project_entry);
        group.add(&project_row);

        content.append(&group);

        (content, instance_entry, zone_entry, project_entry)
    }

    fn create_azure_bastion_fields() -> (GtkBox, Entry, Entry, Entry) {
        let content = GtkBox::new(Orientation::Vertical, 12);

        let group = adw::PreferencesGroup::builder()
            .title(i18n("Azure Bastion"))
            .build();

        let resource_id_entry = Entry::builder()
            .hexpand(true)
            .placeholder_text("/subscriptions/...")
            .valign(gtk4::Align::Center)
            .build();
        let resource_id_row = adw::ActionRow::builder()
            .title(i18n("Target Resource ID"))
            .subtitle(i18n("Full Azure resource ID of target VM"))
            .build();
        resource_id_row.add_suffix(&resource_id_entry);
        group.add(&resource_id_row);

        let rg_entry = Entry::builder()
            .hexpand(true)
            .placeholder_text("my-resource-group")
            .valign(gtk4::Align::Center)
            .build();
        let rg_row = adw::ActionRow::builder()
            .title(i18n("Resource Group"))
            .subtitle(i18n("Resource group containing the Bastion"))
            .build();
        rg_row.add_suffix(&rg_entry);
        group.add(&rg_row);

        let bastion_entry = Entry::builder()
            .hexpand(true)
            .placeholder_text("my-bastion")
            .valign(gtk4::Align::Center)
            .build();
        let bastion_row = adw::ActionRow::builder()
            .title(i18n("Bastion Name"))
            .subtitle(i18n("Name of the Azure Bastion host"))
            .build();
        bastion_row.add_suffix(&bastion_entry);
        group.add(&bastion_row);

        content.append(&group);

        (content, resource_id_entry, rg_entry, bastion_entry)
    }

    fn create_azure_ssh_fields() -> (GtkBox, Entry, Entry) {
        let content = GtkBox::new(Orientation::Vertical, 12);

        let group = adw::PreferencesGroup::builder()
            .title(i18n("Azure SSH (AAD)"))
            .build();

        let vm_entry = Entry::builder()
            .hexpand(true)
            .placeholder_text("my-vm")
            .valign(gtk4::Align::Center)
            .build();
        let vm_row = adw::ActionRow::builder()
            .title(i18n("VM Name"))
            .subtitle(i18n("Azure virtual machine name"))
            .build();
        vm_row.add_suffix(&vm_entry);
        group.add(&vm_row);

        let rg_entry = Entry::builder()
            .hexpand(true)
            .placeholder_text("my-resource-group")
            .valign(gtk4::Align::Center)
            .build();
        let rg_row = adw::ActionRow::builder()
            .title(i18n("Resource Group"))
            .subtitle(i18n("Resource group containing the VM"))
            .build();
        rg_row.add_suffix(&rg_entry);
        group.add(&rg_row);

        content.append(&group);

        (content, vm_entry, rg_entry)
    }

    #[expect(
        clippy::similar_names,
        reason = "names follow a deliberate naming scheme for paired inputs/outputs; renaming hurts readability"
    )]
    fn create_oci_fields() -> (GtkBox, Entry, Entry, Entry) {
        let content = GtkBox::new(Orientation::Vertical, 12);

        let group = adw::PreferencesGroup::builder()
            .title(i18n("OCI Bastion"))
            .build();

        let bastion_id_entry = Entry::builder()
            .hexpand(true)
            .placeholder_text("ocid1.bastion...")
            .valign(gtk4::Align::Center)
            .build();
        let bastion_id_row = adw::ActionRow::builder()
            .title(i18n("Bastion OCID"))
            .subtitle(i18n("Oracle Cloud bastion service OCID"))
            .build();
        bastion_id_row.add_suffix(&bastion_id_entry);
        group.add(&bastion_id_row);

        let target_id_entry = Entry::builder()
            .hexpand(true)
            .placeholder_text("ocid1.instance...")
            .valign(gtk4::Align::Center)
            .build();
        let target_id_row = adw::ActionRow::builder()
            .title(i18n("Target OCID"))
            .subtitle(i18n("Target compute instance OCID"))
            .build();
        target_id_row.add_suffix(&target_id_entry);
        group.add(&target_id_row);

        let target_ip_entry = Entry::builder()
            .hexpand(true)
            .placeholder_text("10.0.0.1")
            .valign(gtk4::Align::Center)
            .build();
        let target_ip_row = adw::ActionRow::builder()
            .title(i18n("Target IP"))
            .subtitle(i18n("Private IP address of target instance"))
            .build();
        target_ip_row.add_suffix(&target_ip_entry);
        group.add(&target_ip_row);

        content.append(&group);

        (content, bastion_id_entry, target_id_entry, target_ip_entry)
    }

    fn create_cloudflare_fields() -> (GtkBox, Entry) {
        let content = GtkBox::new(Orientation::Vertical, 12);

        let group = adw::PreferencesGroup::builder()
            .title(i18n("Cloudflare Access"))
            .build();

        let hostname_entry = Entry::builder()
            .hexpand(true)
            .placeholder_text("ssh.example.com")
            .valign(gtk4::Align::Center)
            .build();
        let hostname_row = adw::ActionRow::builder()
            .title(i18n("Hostname"))
            .subtitle(i18n("Cloudflare Access protected hostname"))
            .build();
        hostname_row.add_suffix(&hostname_entry);
        group.add(&hostname_row);

        content.append(&group);

        (content, hostname_entry)
    }

    fn create_teleport_fields() -> (GtkBox, Entry, Entry) {
        let content = GtkBox::new(Orientation::Vertical, 12);

        let group = adw::PreferencesGroup::builder()
            .title(i18n("Teleport"))
            .build();

        let host_entry = Entry::builder()
            .hexpand(true)
            .placeholder_text("node-name")
            .valign(gtk4::Align::Center)
            .build();
        let host_row = adw::ActionRow::builder()
            .title(i18n("Host"))
            .subtitle(i18n("Teleport node name or hostname"))
            .build();
        host_row.add_suffix(&host_entry);
        group.add(&host_row);

        let cluster_entry = Entry::builder()
            .hexpand(true)
            .placeholder_text("teleport.example.com")
            .valign(gtk4::Align::Center)
            .build();
        let cluster_row = adw::ActionRow::builder()
            .title(i18n("Cluster"))
            .subtitle(i18n("Teleport cluster proxy address"))
            .build();
        cluster_row.add_suffix(&cluster_entry);
        group.add(&cluster_row);

        content.append(&group);

        (content, host_entry, cluster_entry)
    }

    fn create_tailscale_fields() -> (GtkBox, Entry) {
        let content = GtkBox::new(Orientation::Vertical, 12);

        let group = adw::PreferencesGroup::builder()
            .title(i18n("Tailscale SSH"))
            .build();

        let host_entry = Entry::builder()
            .hexpand(true)
            .placeholder_text(i18n("hostname or IP"))
            .valign(gtk4::Align::Center)
            .build();
        let host_row = adw::ActionRow::builder()
            .title(i18n("Tailscale Host"))
            .subtitle(i18n("Tailnet hostname or MagicDNS name"))
            .build();
        host_row.add_suffix(&host_entry);
        group.add(&host_row);

        content.append(&group);

        (content, host_entry)
    }

    fn create_boundary_fields() -> (GtkBox, Entry, Entry) {
        let content = GtkBox::new(Orientation::Vertical, 12);

        let group = adw::PreferencesGroup::builder()
            .title(i18n("HashiCorp Boundary"))
            .build();

        let target_entry = Entry::builder()
            .hexpand(true)
            .placeholder_text("ttcp_...")
            .valign(gtk4::Align::Center)
            .build();
        let target_row = adw::ActionRow::builder()
            .title(i18n("Target ID"))
            .subtitle(i18n("Boundary target identifier"))
            .build();
        target_row.add_suffix(&target_entry);
        group.add(&target_row);

        let addr_entry = Entry::builder()
            .hexpand(true)
            .placeholder_text("https://boundary.example.com")
            .valign(gtk4::Align::Center)
            .build();
        let addr_row = adw::ActionRow::builder()
            .title(i18n("Boundary Address"))
            .subtitle(i18n("Boundary controller URL"))
            .build();
        addr_row.add_suffix(&addr_entry);
        group.add(&addr_row);

        content.append(&group);

        (content, target_entry, addr_entry)
    }

    fn create_hoop_dev_fields() -> (GtkBox, Entry, Entry, Entry) {
        let content = GtkBox::new(Orientation::Vertical, 12);

        let group = adw::PreferencesGroup::builder()
            .title(i18n("Hoop.dev"))
            .build();

        let connection_name_entry = Entry::builder()
            .hexpand(true)
            .placeholder_text("e.g., my-database")
            .valign(gtk4::Align::Center)
            .build();
        let connection_name_row = adw::ActionRow::builder()
            .title(i18n("Connection Name"))
            .subtitle(i18n("Hoop.dev connection identifier"))
            .build();
        connection_name_row.add_suffix(&connection_name_entry);
        group.add(&connection_name_row);

        let gateway_url_entry = Entry::builder()
            .hexpand(true)
            .placeholder_text("e.g., https://app.hoop.dev")
            .valign(gtk4::Align::Center)
            .build();
        let gateway_url_row = adw::ActionRow::builder()
            .title(i18n("Gateway URL"))
            .subtitle(i18n("Hoop.dev gateway API URL (optional)"))
            .build();
        gateway_url_row.add_suffix(&gateway_url_entry);
        group.add(&gateway_url_row);

        let grpc_url_entry = Entry::builder()
            .hexpand(true)
            .placeholder_text("e.g., grpc.hoop.dev:8443")
            .valign(gtk4::Align::Center)
            .build();
        let grpc_url_row = adw::ActionRow::builder()
            .title(i18n("gRPC URL"))
            .subtitle(i18n("Hoop.dev gRPC server URL (optional)"))
            .build();
        grpc_url_row.add_suffix(&grpc_url_entry);
        group.add(&grpc_url_row);

        content.append(&group);

        (
            content,
            connection_name_entry,
            gateway_url_entry,
            grpc_url_entry,
        )
    }

    fn create_generic_fields() -> (GtkBox, Entry, adw::SwitchRow) {
        let content = GtkBox::new(Orientation::Vertical, 12);

        let group = adw::PreferencesGroup::builder()
            .title(i18n("Generic Command"))
            .build();

        let command_entry = Entry::builder()
            .hexpand(true)
            .placeholder_text("ssh -o ProxyCommand=...")
            .valign(gtk4::Align::Center)
            .build();
        let command_row = adw::ActionRow::builder()
            .title(i18n("Command"))
            .subtitle(i18n("Custom SSH command with proxy settings"))
            .build();
        command_row.add_suffix(&command_entry);
        group.add(&command_row);

        let keep_shell_row = adw::SwitchRow::builder()
            .title(i18n("Keep Shell Open"))
            .subtitle(i18n(
                "Run the command in a local shell that stays open afterwards",
            ))
            .build();
        group.add(&keep_shell_row);

        content.append(&group);

        (content, command_entry, keep_shell_row)
    }

    #[expect(
        clippy::similar_names,
        clippy::too_many_arguments,
        clippy::too_many_lines,
        reason = "long builder takes paired widgets and dispatches over many protocol kinds; restructuring would only relocate the parameter list"
    )]
    fn connect_save_button(
        save_btn: &Button,
        dialog: &adw::Dialog,
        on_save: &TemplateCallback,
        editing_id: &Rc<RefCell<Option<Uuid>>>,
        name_entry: &adw::EntryRow,
        description_entry: &adw::EntryRow,
        icon_entry: &adw::EntryRow,
        protocol_dropdown: &DropDown,
        host_entry: &adw::EntryRow,
        port_spin: &SpinButton,
        username_entry: &adw::EntryRow,
        domain_entry: &adw::EntryRow,
        tags_entry: &adw::EntryRow,
        ssh_auth_dropdown: &DropDown,
        ssh_key_source_dropdown: &DropDown,
        ssh_key_entry: &Entry,
        ssh_proxy_entry: &Entry,
        ssh_identities_only: &adw::SwitchRow,
        ssh_control_master: &adw::SwitchRow,
        ssh_agent_forwarding: &adw::SwitchRow,
        ssh_startup_entry: &Entry,
        ssh_options_entry: &Entry,
        rdp_client_mode_dropdown: &DropDown,
        rdp_width_spin: &SpinButton,
        rdp_height_spin: &SpinButton,
        rdp_color_dropdown: &DropDown,
        rdp_audio_mode_dropdown: &DropDown,
        rdp_gateway_entry: &Entry,
        rdp_printer_check: &adw::SwitchRow,
        rdp_toolbar_check: &adw::SwitchRow,
        rdp_custom_args_entry: &Entry,
        vnc_client_mode_dropdown: &DropDown,
        vnc_encoding_entry: &Entry,
        vnc_compression_spin: &SpinButton,
        vnc_quality_spin: &SpinButton,
        vnc_view_only_check: &adw::SwitchRow,
        vnc_scaling_check: &adw::SwitchRow,
        vnc_clipboard_check: &adw::SwitchRow,
        vnc_toolbar_check: &adw::SwitchRow,
        vnc_custom_args_entry: &Entry,
        vnc_size_controls: &VncSizeControls,
        spice_tls_check: &adw::SwitchRow,
        spice_ca_cert_entry: &Entry,
        spice_skip_verify_check: &adw::SwitchRow,
        spice_usb_check: &adw::SwitchRow,
        spice_clipboard_check: &adw::SwitchRow,
        spice_compression_dropdown: &DropDown,
        zt_provider_dropdown: &DropDown,
        zt_aws_target: &Entry,
        zt_aws_profile: &Entry,
        zt_aws_region: &Entry,
        zt_gcp_instance: &Entry,
        zt_gcp_zone: &Entry,
        zt_gcp_project: &Entry,
        zt_azure_bastion_resource_id: &Entry,
        zt_azure_bastion_rg: &Entry,
        zt_azure_bastion_name: &Entry,
        zt_azure_ssh_vm: &Entry,
        zt_azure_ssh_rg: &Entry,
        zt_oci_bastion_id: &Entry,
        zt_oci_target_id: &Entry,
        zt_oci_target_ip: &Entry,
        zt_cf_hostname: &Entry,
        zt_teleport_host: &Entry,
        zt_teleport_cluster: &Entry,
        zt_tailscale_host: &Entry,
        zt_boundary_target: &Entry,
        zt_boundary_addr: &Entry,
        zt_hoop_connection_name: &Entry,
        zt_hoop_gateway_url: &Entry,
        zt_hoop_grpc_url: &Entry,
        zt_generic_command: &Entry,
        zt_generic_keep_shell: &adw::SwitchRow,
        zt_custom_args: &Entry,
    ) {
        let dialog = dialog.clone();
        let on_save = on_save.clone();
        let editing_id = editing_id.clone();
        let name_entry = name_entry.clone();
        let description_entry = description_entry.clone();
        let icon_entry = icon_entry.clone();
        let protocol_dropdown = protocol_dropdown.clone();
        let host_entry = host_entry.clone();
        let port_spin = port_spin.clone();
        let username_entry = username_entry.clone();
        let domain_entry = domain_entry.clone();
        let tags_entry = tags_entry.clone();
        let ssh_auth_dropdown = ssh_auth_dropdown.clone();
        let ssh_key_source_dropdown = ssh_key_source_dropdown.clone();
        let ssh_key_entry = ssh_key_entry.clone();
        let ssh_proxy_entry = ssh_proxy_entry.clone();
        let ssh_identities_only = ssh_identities_only.clone();
        let ssh_control_master = ssh_control_master.clone();
        let ssh_agent_forwarding = ssh_agent_forwarding.clone();
        let ssh_startup_entry = ssh_startup_entry.clone();
        let ssh_options_entry = ssh_options_entry.clone();
        let rdp_client_mode_dropdown = rdp_client_mode_dropdown.clone();
        let rdp_width_spin = rdp_width_spin.clone();
        let rdp_height_spin = rdp_height_spin.clone();
        let rdp_color_dropdown = rdp_color_dropdown.clone();
        let rdp_audio_mode_dropdown = rdp_audio_mode_dropdown.clone();
        let rdp_gateway_entry = rdp_gateway_entry.clone();
        let rdp_printer_check = rdp_printer_check.clone();
        let rdp_toolbar_check = rdp_toolbar_check.clone();
        let rdp_custom_args_entry = rdp_custom_args_entry.clone();
        let vnc_client_mode_dropdown = vnc_client_mode_dropdown.clone();
        let vnc_encoding_entry = vnc_encoding_entry.clone();
        let vnc_compression_spin = vnc_compression_spin.clone();
        let vnc_quality_spin = vnc_quality_spin.clone();
        let vnc_view_only_check = vnc_view_only_check.clone();
        let vnc_scaling_check = vnc_scaling_check.clone();
        let vnc_clipboard_check = vnc_clipboard_check.clone();
        let vnc_toolbar_check = vnc_toolbar_check.clone();
        let vnc_custom_args_entry = vnc_custom_args_entry.clone();
        let vnc_size_controls = vnc_size_controls.clone();
        let spice_tls_check = spice_tls_check.clone();
        let spice_ca_cert_entry = spice_ca_cert_entry.clone();
        let spice_skip_verify_check = spice_skip_verify_check.clone();
        let spice_usb_check = spice_usb_check.clone();
        let spice_clipboard_check = spice_clipboard_check.clone();
        let spice_compression_dropdown = spice_compression_dropdown.clone();
        let zt_provider_dropdown = zt_provider_dropdown.clone();
        let zt_aws_target = zt_aws_target.clone();
        let zt_aws_profile = zt_aws_profile.clone();
        let zt_aws_region = zt_aws_region.clone();
        let zt_gcp_instance = zt_gcp_instance.clone();
        let zt_gcp_zone = zt_gcp_zone.clone();
        let zt_gcp_project = zt_gcp_project.clone();
        let zt_azure_bastion_resource_id = zt_azure_bastion_resource_id.clone();
        let zt_azure_bastion_rg = zt_azure_bastion_rg.clone();
        let zt_azure_bastion_name = zt_azure_bastion_name.clone();
        let zt_azure_ssh_vm = zt_azure_ssh_vm.clone();
        let zt_azure_ssh_rg = zt_azure_ssh_rg.clone();
        let zt_oci_bastion_id = zt_oci_bastion_id.clone();
        let zt_oci_target_id = zt_oci_target_id.clone();
        let zt_oci_target_ip = zt_oci_target_ip.clone();
        let zt_cf_hostname = zt_cf_hostname.clone();
        let zt_teleport_host = zt_teleport_host.clone();
        let zt_teleport_cluster = zt_teleport_cluster.clone();
        let zt_tailscale_host = zt_tailscale_host.clone();
        let zt_boundary_target = zt_boundary_target.clone();
        let zt_boundary_addr = zt_boundary_addr.clone();
        let zt_hoop_connection_name = zt_hoop_connection_name.clone();
        let zt_hoop_gateway_url = zt_hoop_gateway_url.clone();
        let zt_hoop_grpc_url = zt_hoop_grpc_url.clone();
        let zt_generic_command = zt_generic_command.clone();
        let zt_generic_keep_shell = zt_generic_keep_shell.clone();
        let zt_custom_args = zt_custom_args.clone();

        save_btn.connect_clicked(move |_| {
            let name = name_entry.text();
            if name.trim().is_empty() {
                name_entry.add_css_class("error");
                name_entry.grab_focus();
                return;
            }
            name_entry.remove_css_class("error");

            if rustconn_core::dialog_utils::validate_icon(icon_entry.text().trim()).is_err() {
                icon_entry.add_css_class("error");
                icon_entry.grab_focus();
                return;
            }

            let protocol_idx = protocol_dropdown.selected() as usize;
            let protocol_config = Self::build_protocol_config(
                protocol_idx,
                &ssh_auth_dropdown,
                &ssh_key_source_dropdown,
                &ssh_key_entry,
                &ssh_proxy_entry,
                &ssh_identities_only,
                &ssh_control_master,
                &ssh_agent_forwarding,
                &ssh_startup_entry,
                &ssh_options_entry,
                &rdp_client_mode_dropdown,
                &rdp_width_spin,
                &rdp_height_spin,
                &rdp_color_dropdown,
                &rdp_audio_mode_dropdown,
                &rdp_gateway_entry,
                &rdp_printer_check,
                &rdp_toolbar_check,
                &rdp_custom_args_entry,
                &vnc_client_mode_dropdown,
                &vnc_encoding_entry,
                &vnc_compression_spin,
                &vnc_quality_spin,
                &vnc_view_only_check,
                &vnc_scaling_check,
                &vnc_clipboard_check,
                &vnc_toolbar_check,
                &vnc_custom_args_entry,
                &vnc_size_controls,
                &spice_tls_check,
                &spice_ca_cert_entry,
                &spice_skip_verify_check,
                &spice_usb_check,
                &spice_clipboard_check,
                &spice_compression_dropdown,
                &zt_provider_dropdown,
                &zt_aws_target,
                &zt_aws_profile,
                &zt_aws_region,
                &zt_gcp_instance,
                &zt_gcp_zone,
                &zt_gcp_project,
                &zt_azure_bastion_resource_id,
                &zt_azure_bastion_rg,
                &zt_azure_bastion_name,
                &zt_azure_ssh_vm,
                &zt_azure_ssh_rg,
                &zt_oci_bastion_id,
                &zt_oci_target_id,
                &zt_oci_target_ip,
                &zt_cf_hostname,
                &zt_teleport_host,
                &zt_teleport_cluster,
                &zt_tailscale_host,
                &zt_boundary_target,
                &zt_boundary_addr,
                &zt_hoop_connection_name,
                &zt_hoop_gateway_url,
                &zt_hoop_grpc_url,
                &zt_generic_command,
                &zt_generic_keep_shell,
                &zt_custom_args,
            );

            let mut template = ConnectionTemplate::new(name.trim().to_string(), protocol_config);

            let desc = description_entry.text();
            if !desc.trim().is_empty() {
                template.description = Some(desc.trim().to_string());
            }

            let icon_text = icon_entry.text();
            if !icon_text.trim().is_empty() {
                template.icon = Some(icon_text.trim().to_string());
            }

            let host = host_entry.text();
            if !host.trim().is_empty() {
                template.host = host.trim().to_string();
            }

            #[expect(
                clippy::cast_sign_loss,
                reason = "value is non-negative by construction in this code path"
            )]
            let port = port_spin.value() as u16;
            template.port = port;

            let username = username_entry.text();
            if !username.trim().is_empty() {
                template.username = Some(username.trim().to_string());
            }

            let domain = domain_entry.text();
            if !domain.trim().is_empty() {
                template.domain = Some(domain.trim().to_string());
            }

            let tags_text = tags_entry.text();
            if !tags_text.trim().is_empty() {
                template.tags = tags_text
                    .split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
            }

            if let Some(id) = *editing_id.borrow() {
                template.id = id;
            }

            if let Some(ref cb) = *on_save.borrow() {
                cb(Some(template));
            }
            dialog.force_close();
        });
    }

    #[expect(
        clippy::similar_names,
        clippy::too_many_arguments,
        reason = "long builder takes paired widgets and dispatches over many protocol kinds; restructuring would only relocate the parameter list"
    )]
    fn build_protocol_config(
        protocol_idx: usize,
        ssh_auth_dropdown: &DropDown,
        ssh_key_source_dropdown: &DropDown,
        ssh_key_entry: &Entry,
        ssh_proxy_entry: &Entry,
        ssh_identities_only: &adw::SwitchRow,
        ssh_control_master: &adw::SwitchRow,
        ssh_agent_forwarding: &adw::SwitchRow,
        ssh_startup_entry: &Entry,
        ssh_options_entry: &Entry,
        rdp_client_mode_dropdown: &DropDown,
        rdp_width_spin: &SpinButton,
        rdp_height_spin: &SpinButton,
        rdp_color_dropdown: &DropDown,
        rdp_audio_mode_dropdown: &DropDown,
        rdp_gateway_entry: &Entry,
        rdp_printer_check: &adw::SwitchRow,
        rdp_toolbar_check: &adw::SwitchRow,
        rdp_custom_args_entry: &Entry,
        vnc_client_mode_dropdown: &DropDown,
        vnc_encoding_entry: &Entry,
        vnc_compression_spin: &SpinButton,
        vnc_quality_spin: &SpinButton,
        vnc_view_only_check: &adw::SwitchRow,
        vnc_scaling_check: &adw::SwitchRow,
        vnc_clipboard_check: &adw::SwitchRow,
        vnc_toolbar_check: &adw::SwitchRow,
        vnc_custom_args_entry: &Entry,
        vnc_size_controls: &VncSizeControls,
        spice_tls_check: &adw::SwitchRow,
        spice_ca_cert_entry: &Entry,
        spice_skip_verify_check: &adw::SwitchRow,
        spice_usb_check: &adw::SwitchRow,
        spice_clipboard_check: &adw::SwitchRow,
        spice_compression_dropdown: &DropDown,
        zt_provider_dropdown: &DropDown,
        zt_aws_target: &Entry,
        zt_aws_profile: &Entry,
        zt_aws_region: &Entry,
        zt_gcp_instance: &Entry,
        zt_gcp_zone: &Entry,
        zt_gcp_project: &Entry,
        zt_azure_bastion_resource_id: &Entry,
        zt_azure_bastion_rg: &Entry,
        zt_azure_bastion_name: &Entry,
        zt_azure_ssh_vm: &Entry,
        zt_azure_ssh_rg: &Entry,
        zt_oci_bastion_id: &Entry,
        zt_oci_target_id: &Entry,
        zt_oci_target_ip: &Entry,
        zt_cf_hostname: &Entry,
        zt_teleport_host: &Entry,
        zt_teleport_cluster: &Entry,
        zt_tailscale_host: &Entry,
        zt_boundary_target: &Entry,
        zt_boundary_addr: &Entry,
        zt_hoop_connection_name: &Entry,
        zt_hoop_gateway_url: &Entry,
        zt_hoop_grpc_url: &Entry,
        zt_generic_command: &Entry,
        zt_generic_keep_shell: &adw::SwitchRow,
        zt_custom_args: &Entry,
    ) -> ProtocolConfig {
        match protocol_idx {
            1 => Self::build_rdp_config(
                rdp_client_mode_dropdown,
                rdp_width_spin,
                rdp_height_spin,
                rdp_color_dropdown,
                rdp_audio_mode_dropdown,
                rdp_gateway_entry,
                rdp_printer_check,
                rdp_toolbar_check,
                rdp_custom_args_entry,
            ),
            2 => Self::build_vnc_config(
                vnc_client_mode_dropdown,
                vnc_encoding_entry,
                vnc_compression_spin,
                vnc_quality_spin,
                vnc_view_only_check,
                vnc_scaling_check,
                vnc_clipboard_check,
                vnc_toolbar_check,
                vnc_custom_args_entry,
                vnc_size_controls,
            ),
            3 => Self::build_spice_config(
                spice_tls_check,
                spice_ca_cert_entry,
                spice_skip_verify_check,
                spice_usb_check,
                spice_clipboard_check,
                spice_compression_dropdown,
            ),
            4 => Self::build_zerotrust_config(
                zt_provider_dropdown,
                zt_aws_target,
                zt_aws_profile,
                zt_aws_region,
                zt_gcp_instance,
                zt_gcp_zone,
                zt_gcp_project,
                zt_azure_bastion_resource_id,
                zt_azure_bastion_rg,
                zt_azure_bastion_name,
                zt_azure_ssh_vm,
                zt_azure_ssh_rg,
                zt_oci_bastion_id,
                zt_oci_target_id,
                zt_oci_target_ip,
                zt_cf_hostname,
                zt_teleport_host,
                zt_teleport_cluster,
                zt_tailscale_host,
                zt_boundary_target,
                zt_boundary_addr,
                zt_hoop_connection_name,
                zt_hoop_gateway_url,
                zt_hoop_grpc_url,
                zt_generic_command,
                zt_generic_keep_shell,
                zt_custom_args,
            ),
            5 => ProtocolConfig::Telnet(rustconn_core::models::TelnetConfig::default()),
            _ => Self::build_ssh_config(
                ssh_auth_dropdown,
                ssh_key_source_dropdown,
                ssh_key_entry,
                ssh_proxy_entry,
                ssh_identities_only,
                ssh_control_master,
                ssh_agent_forwarding,
                ssh_startup_entry,
                ssh_options_entry,
            ),
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "function parameters mirror upstream API or struct fields 1:1; bundling into a struct only restates the field list"
    )]
    fn build_ssh_config(
        auth_dropdown: &DropDown,
        key_source_dropdown: &DropDown,
        key_entry: &Entry,
        proxy_entry: &Entry,
        identities_only: &adw::SwitchRow,
        control_master: &adw::SwitchRow,
        agent_forwarding: &adw::SwitchRow,
        startup_entry: &Entry,
        options_entry: &Entry,
    ) -> ProtocolConfig {
        let auth_method = match auth_dropdown.selected() {
            1 => SshAuthMethod::PublicKey,
            2 => SshAuthMethod::KeyboardInteractive,
            3 => SshAuthMethod::Agent,
            4 => SshAuthMethod::SecurityKey,
            _ => SshAuthMethod::Password,
        };

        let key_path_text = key_entry.text();
        let key_source = match key_source_dropdown.selected() {
            1 => SshKeySource::File {
                path: std::path::PathBuf::from(key_path_text.as_str()),
            },
            2 => SshKeySource::Agent {
                fingerprint: String::new(),
                comment: String::new(),
            },
            _ => SshKeySource::Default,
        };

        let proxy_jump = proxy_entry.text();
        let startup_command = startup_entry.text();
        let custom_options_text = options_entry.text();

        let mut config = SshConfig {
            auth_method,
            key_source,
            key_path: None,

            agent_key_fingerprint: None,
            jump_host_id: None,
            proxy_jump: if proxy_jump.is_empty() {
                None
            } else {
                Some(proxy_jump.into())
            },
            proxy_command: None,
            pkcs11_provider: None,
            identities_only: identities_only.is_active(),
            use_control_master: control_master.is_active(),
            agent_forwarding: agent_forwarding.is_active(),
            x11_forwarding: false,
            compression: false,
            startup_command: if startup_command.is_empty() {
                None
            } else {
                Some(startup_command.into())
            },
            custom_options: std::collections::HashMap::new(),
            port_forwards: Vec::new(),
            waypipe: false,
            ssh_agent_socket: None,
            keep_alive_interval: None,
            keep_alive_count_max: None,
            verbose: false,
            mptcp: false,
            remote_path: None,
            // The template editor exposes no keyboard settings; connections
            // created from a template keep the default erase mode (issue #271).
            ..Default::default()
        };

        if !custom_options_text.is_empty() {
            for pair in custom_options_text.split(',') {
                if let Some((k, v)) = pair.split_once('=') {
                    config
                        .custom_options
                        .insert(k.trim().to_string(), v.trim().to_string());
                }
            }
        }

        ProtocolConfig::Ssh(config)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "function parameters mirror upstream API or struct fields 1:1; bundling into a struct only restates the field list"
    )]
    fn build_rdp_config(
        client_mode_dropdown: &DropDown,
        width_spin: &SpinButton,
        height_spin: &SpinButton,
        color_dropdown: &DropDown,
        audio_mode_dropdown: &DropDown,
        gateway_entry: &Entry,
        printer_check: &adw::SwitchRow,
        toolbar_check: &adw::SwitchRow,
        custom_args_entry: &Entry,
    ) -> ProtocolConfig {
        let client_mode = if client_mode_dropdown.selected() == 1 {
            RdpClientMode::External
        } else {
            RdpClientMode::Embedded
        };

        // The resolution row here is hidden unless the client mode is External,
        // so storing it in embedded mode would record a size the template author
        // never saw — the same trap the connection editor had, where the spin
        // button's 1920x1080 default reached every external window. The template
        // editor offers no display-mode picker, so External is read as "a fixed
        // resolution was chosen" and Embedded as "let the window fill the screen".
        #[expect(
            clippy::cast_sign_loss,
            reason = "value is non-negative by construction in this code path"
        )]
        let resolution = (client_mode == RdpClientMode::External).then(|| Resolution {
            width: width_spin.value() as u32,
            height: height_spin.value() as u32,
        });
        let external_display_mode = if resolution.is_some() {
            rustconn_core::models::RdpDisplayMode::Custom
        } else {
            rustconn_core::models::RdpDisplayMode::FitScreen
        };

        // Index 0 ("Negotiate") stores `None`, so no `/bpp:` reaches FreeRDP
        // (see #381): 0->None, 1->32, 2->24, 3->16, 4->15, 5->8.
        let color_depth: Option<u8> = match color_dropdown.selected() {
            2 => Some(24),
            3 => Some(16),
            4 => Some(15),
            5 => Some(8),
            0 => None,
            _ => Some(32),
        };

        let gateway_text = gateway_entry.text();
        let custom_args = rustconn_core::dialog_utils::parse_args(&custom_args_entry.text());

        ProtocolConfig::Rdp(RdpConfig {
            client_mode,
            performance_mode: RdpPerformanceMode::default(),
            graphics_mode: rustconn_core::rdp_client::graphics::GraphicsMode::default(),
            external_display_mode,
            monitor_ids: Vec::new(),
            resolution,
            color_depth,
            audio_redirect: RdpAudioMode::from_index(audio_mode_dropdown.selected())
                .is_local_playback(),
            audio_mode: Some(RdpAudioMode::from_index(audio_mode_dropdown.selected())),
            // Templates do not expose the Server OS hint; it defaults to Auto
            // (Windows tools shown) and is set per-connection (issue #366).
            server_os: rustconn_core::models::RdpServerOs::default(),
            printer_enabled: printer_check.is_active(),
            gateway: if gateway_text.is_empty() {
                None
            } else {
                Some(rustconn_core::models::RdpGateway {
                    hostname: gateway_text.to_string(),
                    port: 443,
                    username: None,
                })
            },
            shared_folders: Vec::new(),
            custom_args,
            keyboard_layout: None,
            freerdp_client_override: None,
            scale_override: ScaleOverride::default(),
            disable_nla: false,
            admin_session: false,
            // Templates do not expose View Only; it defaults to off and is
            // set per-connection (the viewer's toolbar toggle can switch it
            // mid-session either way).
            view_only: false,
            security_layer: RdpSecurityLayer::default(),
            tls_security_level: None,
            ignore_certificate: false,
            clipboard_enabled: true,
            // The template editor does not expose a clipboard direction control;
            // `None` resolves to `Both` via `effective_clipboard_direction()`
            // given the `true` bool above, the historical default.
            clipboard_direction: None,
            show_local_cursor: true,
            hide_floating_toolbar: !toolbar_check.is_active(),
            jiggler_enabled: false,
            jiggler_interval_secs: 60,
            jump_host_id: None,
            autotype_delay_ms: 20,
            autotype_initial_delay_ms: 0,
            reconnect_on_resize: false,
            dynamic_resolution: true,
            smart_sizing: false,
            script_paste_via_clipboard: true,
            remote_app_program: None,
            remote_app_args: None,
            remote_app_name: None,
            mptcp: false,
            fido2_enabled: false,
            microphone_enabled: false,
            smartcard_enabled: false,
            load_balance_info: None,
            auto_reconnect: true,
            keyboard_hook: None,
            kerberos_enabled: false,
            kdc_proxy_url: None,
        })
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "function parameters mirror upstream API or struct fields 1:1; bundling into a struct only restates the field list"
    )]
    fn build_vnc_config(
        client_mode_dropdown: &DropDown,
        encoding_entry: &Entry,
        compression_spin: &SpinButton,
        quality_spin: &SpinButton,
        view_only_check: &adw::SwitchRow,
        scaling_check: &adw::SwitchRow,
        clipboard_check: &adw::SwitchRow,
        toolbar_check: &adw::SwitchRow,
        custom_args_entry: &Entry,
        size_controls: &VncSizeControls,
    ) -> ProtocolConfig {
        let client_mode = if client_mode_dropdown.selected() == 1 {
            VncClientMode::External
        } else {
            VncClientMode::Embedded
        };

        let encoding = encoding_entry.text();
        let custom_args = rustconn_core::dialog_utils::parse_args(&custom_args_entry.text());
        let desktop_size = VncDesktopSize::from_index(size_controls.mode.selected());

        #[expect(
            clippy::cast_sign_loss,
            reason = "value is non-negative by construction in this code path"
        )]
        ProtocolConfig::Vnc(VncConfig {
            client_mode,
            performance_mode: VncPerformanceMode::default(),
            encoding: if encoding.is_empty() {
                None
            } else {
                Some(encoding.into())
            },
            compression: Some(compression_spin.value() as u8),
            quality: Some(quality_spin.value() as u8),
            view_only: view_only_check.is_active(),
            scaling: scaling_check.is_active(),
            clipboard_enabled: clipboard_check.is_active(),
            custom_args,
            vnc_viewer_override: None,
            scale_override: ScaleOverride::default(),
            show_local_cursor: true,
            hide_floating_toolbar: !toolbar_check.is_active(),
            jump_host_id: None,
            accept_certificate: false,
            mptcp: false,
            desktop_size,
            resolution: desktop_size.uses_stored_resolution().then(|| {
                Resolution::new(
                    size_controls.width.value_as_int().unsigned_abs(),
                    size_controls.height.value_as_int().unsigned_abs(),
                )
            }),
        })
    }

    fn build_spice_config(
        tls_check: &adw::SwitchRow,
        ca_cert_entry: &Entry,
        skip_verify_check: &adw::SwitchRow,
        usb_check: &adw::SwitchRow,
        clipboard_check: &adw::SwitchRow,
        compression_dropdown: &DropDown,
    ) -> ProtocolConfig {
        let ca_cert = ca_cert_entry.text();
        let compression = match compression_dropdown.selected() {
            1 => Some(SpiceImageCompression::Off),
            2 => Some(SpiceImageCompression::Glz),
            3 => Some(SpiceImageCompression::Lz),
            4 => Some(SpiceImageCompression::Quic),
            _ => Some(SpiceImageCompression::Auto),
        };

        ProtocolConfig::Spice(SpiceConfig {
            tls_enabled: tls_check.is_active(),
            ca_cert_path: if ca_cert.is_empty() {
                None
            } else {
                Some(std::path::PathBuf::from(ca_cert.as_str()))
            },
            skip_cert_verify: skip_verify_check.is_active(),
            usb_redirection: usb_check.is_active(),
            shared_folders: Vec::new(),
            clipboard_enabled: clipboard_check.is_active(),
            image_compression: compression,
            proxy: None,
            show_local_cursor: true,
            jump_host_id: None,
            unix_socket_path: None,
        })
    }

    #[expect(
        clippy::similar_names,
        clippy::too_many_arguments,
        reason = "function parameters follow paired naming for inputs/outputs; bundling would only restate the field list"
    )]
    fn build_zerotrust_config(
        provider_dropdown: &DropDown,
        aws_target: &Entry,
        aws_profile: &Entry,
        aws_region: &Entry,
        gcp_instance: &Entry,
        gcp_zone: &Entry,
        gcp_project: &Entry,
        azure_bastion_resource_id: &Entry,
        azure_bastion_rg: &Entry,
        azure_bastion_name: &Entry,
        azure_ssh_vm: &Entry,
        azure_ssh_rg: &Entry,
        oci_bastion_id: &Entry,
        oci_target_id: &Entry,
        oci_target_ip: &Entry,
        cf_hostname: &Entry,
        teleport_host: &Entry,
        teleport_cluster: &Entry,
        tailscale_host: &Entry,
        boundary_target: &Entry,
        boundary_addr: &Entry,
        hoop_connection_name: &Entry,
        hoop_gateway_url: &Entry,
        hoop_grpc_url: &Entry,
        generic_command: &Entry,
        generic_keep_shell: &adw::SwitchRow,
        custom_args: &Entry,
    ) -> ProtocolConfig {
        let custom_args_vec = rustconn_core::dialog_utils::parse_args(&custom_args.text());

        let provider_config = match provider_dropdown.selected() {
            0 => ZeroTrustProviderConfig::AwsSsm(AwsSsmConfig {
                target: aws_target.text().to_string(),
                profile: aws_profile.text().to_string(),
                region: if aws_region.text().is_empty() {
                    None
                } else {
                    Some(aws_region.text().to_string())
                },
            }),
            1 => ZeroTrustProviderConfig::GcpIap(GcpIapConfig {
                instance: gcp_instance.text().to_string(),
                zone: gcp_zone.text().to_string(),
                project: if gcp_project.text().is_empty() {
                    None
                } else {
                    Some(gcp_project.text().to_string())
                },
            }),
            2 => ZeroTrustProviderConfig::AzureBastion(AzureBastionConfig {
                target_resource_id: azure_bastion_resource_id.text().to_string(),
                resource_group: azure_bastion_rg.text().to_string(),
                bastion_name: azure_bastion_name.text().to_string(),
            }),
            3 => ZeroTrustProviderConfig::AzureSsh(AzureSshConfig {
                vm_name: azure_ssh_vm.text().to_string(),
                resource_group: azure_ssh_rg.text().to_string(),
            }),
            4 => ZeroTrustProviderConfig::OciBastion(OciBastionConfig {
                bastion_id: oci_bastion_id.text().to_string(),
                target_resource_id: oci_target_id.text().to_string(),
                target_private_ip: oci_target_ip.text().to_string(),
                ssh_public_key_file: std::path::PathBuf::new(),
                session_ttl: 1800,
            }),
            5 => ZeroTrustProviderConfig::CloudflareAccess(CloudflareAccessConfig {
                hostname: cf_hostname.text().to_string(),
                username: None,
            }),
            6 => ZeroTrustProviderConfig::Teleport(TeleportConfig {
                host: teleport_host.text().to_string(),
                username: None,
                cluster: if teleport_cluster.text().is_empty() {
                    None
                } else {
                    Some(teleport_cluster.text().to_string())
                },
            }),
            7 => ZeroTrustProviderConfig::TailscaleSsh(TailscaleSshConfig {
                host: tailscale_host.text().to_string(),
                username: None,
            }),
            8 => ZeroTrustProviderConfig::Boundary(BoundaryConfig {
                target: boundary_target.text().to_string(),
                addr: if boundary_addr.text().is_empty() {
                    None
                } else {
                    Some(boundary_addr.text().to_string())
                },
            }),
            9 => ZeroTrustProviderConfig::HoopDev(HoopDevConfig {
                connection_name: hoop_connection_name.text().to_string(),
                gateway_url: if hoop_gateway_url.text().is_empty() {
                    None
                } else {
                    Some(hoop_gateway_url.text().to_string())
                },
                grpc_url: if hoop_grpc_url.text().is_empty() {
                    None
                } else {
                    Some(hoop_grpc_url.text().to_string())
                },
            }),
            _ => ZeroTrustProviderConfig::Generic(GenericZeroTrustConfig {
                command_template: generic_command.text().to_string(),
                keep_shell_open: generic_keep_shell.is_active(),
            }),
        };

        let provider = match provider_dropdown.selected() {
            0 => ZeroTrustProvider::AwsSsm,
            1 => ZeroTrustProvider::GcpIap,
            2 => ZeroTrustProvider::AzureBastion,
            3 => ZeroTrustProvider::AzureSsh,
            4 => ZeroTrustProvider::OciBastion,
            5 => ZeroTrustProvider::CloudflareAccess,
            6 => ZeroTrustProvider::Teleport,
            7 => ZeroTrustProvider::TailscaleSsh,
            8 => ZeroTrustProvider::Boundary,
            9 => ZeroTrustProvider::HoopDev,
            _ => ZeroTrustProvider::Generic,
        };

        ProtocolConfig::ZeroTrust(ZeroTrustConfig {
            provider,
            provider_config,
            custom_args: custom_args_vec,
        })
    }

    /// Populates the dialog with an existing template for editing
    pub fn set_template(&self, template: &ConnectionTemplate) {
        self.dialog.set_title(&i18n("Edit Template"));
        self.save_button.set_label(&i18n("Save"));
        *self.editing_id.borrow_mut() = Some(template.id);

        self.name_entry.set_text(&template.name);
        if let Some(ref desc) = template.description {
            self.description_entry.set_text(desc);
        }
        if let Some(ref icon) = template.icon {
            self.icon_entry.set_text(icon);
        }

        // The protocol dropdown and stack only represent these six protocols
        // (indices must match the `StringList` model and the `add_named` pages
        // built in `new`). Index and stack page are derived together from a
        // single match so they can never drift apart again.
        // ponytail: templates of other protocol kinds (Serial/Sftp/Kubernetes/
        // Mosh/Web) can't be created through this dialog today, so they fall
        // back to the SSH view; add dedicated pages + dropdown entries here if
        // template creation ever gains those protocols.
        let (protocol_idx, stack_page): (u32, &str) = match template.protocol {
            ProtocolType::Rdp => (1, "rdp"),
            ProtocolType::Vnc => (2, "vnc"),
            ProtocolType::Spice => (3, "spice"),
            ProtocolType::ZeroTrust => (4, "zerotrust"),
            ProtocolType::Telnet => (5, "telnet"),
            _ => (0, "ssh"),
        };
        self.protocol_dropdown.set_selected(protocol_idx);
        self.protocol_stack.set_visible_child_name(stack_page);

        self.host_entry.set_text(&template.host);
        self.port_spin.set_value(f64::from(template.port));

        if let Some(ref username) = template.username {
            self.username_entry.set_text(username);
        }

        if let Some(ref domain) = template.domain {
            self.domain_entry.set_text(domain);
        }

        self.tags_entry.set_text(&template.tags.join(", "));

        // Load protocol-specific config
        self.load_protocol_config(&template.protocol_config);
    }

    fn load_protocol_config(&self, config: &ProtocolConfig) {
        match config {
            ProtocolConfig::Ssh(ssh) => self.load_ssh_config(ssh),
            ProtocolConfig::Rdp(rdp) => self.load_rdp_config(rdp),
            ProtocolConfig::Vnc(vnc) => self.load_vnc_config(vnc),
            ProtocolConfig::Spice(spice) => self.load_spice_config(spice),
            ProtocolConfig::ZeroTrust(zt) => self.load_zerotrust_config(zt),
            ProtocolConfig::Telnet(_) => {} // No Telnet-specific config to load
            ProtocolConfig::Serial(_) => {} // No Serial-specific config to load
            ProtocolConfig::Sftp(ssh) => self.load_ssh_config(ssh),
            ProtocolConfig::Kubernetes(_) => {} // No Kubernetes-specific template config
            ProtocolConfig::Mosh(_) => {}       // No MOSH-specific template config yet
            ProtocolConfig::Web(_) => {}        // No Web-specific template config
            ProtocolConfig::WinRm(_) => {}      // No WinRM-specific template config
        }
    }

    fn load_ssh_config(&self, config: &SshConfig) {
        let auth_idx = match config.auth_method {
            SshAuthMethod::Password => 0,
            SshAuthMethod::PublicKey => 1,
            SshAuthMethod::KeyboardInteractive => 2,
            SshAuthMethod::Agent => 3,
            SshAuthMethod::SecurityKey => 4,
        };
        self.ssh_auth_dropdown.set_selected(auth_idx);

        let key_source_idx = match &config.key_source {
            SshKeySource::Default => 0,
            SshKeySource::File { .. } => 1,
            SshKeySource::Agent { .. } => 2,
            SshKeySource::Inherit => 0, // Inherit treated like Default in template UI
        };
        self.ssh_key_source_dropdown.set_selected(key_source_idx);

        if let SshKeySource::File { path } = &config.key_source {
            self.ssh_key_entry.set_text(&path.display().to_string());
        }
        if let Some(ref proxy) = config.proxy_jump {
            self.ssh_proxy_entry.set_text(proxy);
        }
        self.ssh_identities_only.set_active(config.identities_only);
        self.ssh_control_master
            .set_active(config.use_control_master);
        self.ssh_agent_forwarding
            .set_active(config.agent_forwarding);
        if let Some(ref cmd) = config.startup_command {
            self.ssh_startup_entry.set_text(cmd);
        }
        if !config.custom_options.is_empty() {
            let opts: Vec<String> = config
                .custom_options
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect();
            self.ssh_options_entry.set_text(&opts.join(", "));
        }
    }

    fn load_rdp_config(&self, config: &RdpConfig) {
        let mode_idx = match config.client_mode {
            RdpClientMode::Embedded => 0,
            RdpClientMode::External => 1,
        };
        self.rdp_client_mode_dropdown.set_selected(mode_idx);
        if let Some(ref res) = config.resolution {
            self.rdp_width_spin.set_value(f64::from(res.width));
            self.rdp_height_spin.set_value(f64::from(res.height));
        }
        // Inverse of the save mapping: None->0 ("Negotiate"), 32->1, 24->2,
        // 16->3, 15->4, 8->5.
        let color_idx = match config.color_depth {
            None => 0,
            Some(24) => 2,
            Some(16) => 3,
            Some(15) => 4,
            Some(8) => 5,
            _ => 1, // Some(32) and any other explicit value
        };
        self.rdp_color_dropdown.set_selected(color_idx);
        self.rdp_audio_mode_dropdown
            .set_selected(config.effective_audio_mode().index());
        if let Some(ref gw) = config.gateway {
            self.rdp_gateway_entry.set_text(&gw.hostname);
        }
        self.rdp_printer_check.set_active(config.printer_enabled);
        self.rdp_toolbar_check
            .set_active(!config.hide_floating_toolbar);
        if !config.custom_args.is_empty() {
            self.rdp_custom_args_entry
                .set_text(&config.custom_args.join(" "));
        }
    }

    fn load_vnc_config(&self, config: &VncConfig) {
        let mode_idx = match config.client_mode {
            VncClientMode::Embedded => 0,
            VncClientMode::External => 1,
        };
        self.vnc_client_mode_dropdown.set_selected(mode_idx);
        if let Some(ref enc) = config.encoding {
            self.vnc_encoding_entry.set_text(enc);
        }
        if let Some(c) = config.compression {
            self.vnc_compression_spin.set_value(f64::from(c));
        }
        if let Some(q) = config.quality {
            self.vnc_quality_spin.set_value(f64::from(q));
        }
        self.vnc_view_only_check.set_active(config.view_only);
        self.vnc_scaling_check.set_active(config.scaling);
        self.vnc_clipboard_check
            .set_active(config.clipboard_enabled);
        self.vnc_toolbar_check
            .set_active(!config.hide_floating_toolbar);
        if !config.custom_args.is_empty() {
            self.vnc_custom_args_entry
                .set_text(&config.custom_args.join(" "));
        }
        self.vnc_size_controls
            .mode
            .set_selected(config.desktop_size.index());
        if let Some(resolution) = &config.resolution {
            self.vnc_size_controls
                .width
                .set_value(f64::from(resolution.width));
            self.vnc_size_controls
                .height
                .set_value(f64::from(resolution.height));
        }
    }

    fn load_spice_config(&self, config: &SpiceConfig) {
        self.spice_tls_check.set_active(config.tls_enabled);
        if let Some(ref cert) = config.ca_cert_path {
            self.spice_ca_cert_entry
                .set_text(&cert.display().to_string());
        }
        self.spice_skip_verify_check
            .set_active(config.skip_cert_verify);
        self.spice_usb_check.set_active(config.usb_redirection);
        self.spice_clipboard_check
            .set_active(config.clipboard_enabled);
        let comp_idx = match config.image_compression {
            Some(SpiceImageCompression::Auto) | None => 0,
            Some(SpiceImageCompression::Off) => 1,
            Some(SpiceImageCompression::Glz) => 2,
            Some(SpiceImageCompression::Lz) => 3,
            Some(SpiceImageCompression::Quic) => 4,
        };
        self.spice_compression_dropdown.set_selected(comp_idx);
    }

    fn load_zerotrust_config(&self, config: &ZeroTrustConfig) {
        let provider_idx = match config.provider {
            ZeroTrustProvider::AwsSsm => 0,
            ZeroTrustProvider::GcpIap => 1,
            ZeroTrustProvider::AzureBastion => 2,
            ZeroTrustProvider::AzureSsh => 3,
            ZeroTrustProvider::OciBastion => 4,
            ZeroTrustProvider::CloudflareAccess => 5,
            ZeroTrustProvider::Teleport => 6,
            ZeroTrustProvider::TailscaleSsh => 7,
            ZeroTrustProvider::Boundary => 8,
            ZeroTrustProvider::HoopDev => 9,
            ZeroTrustProvider::Generic => 10,
        };
        self.zt_provider_dropdown.set_selected(provider_idx);

        let stack_name = match config.provider {
            ZeroTrustProvider::AwsSsm => "aws_ssm",
            ZeroTrustProvider::GcpIap => "gcp_iap",
            ZeroTrustProvider::AzureBastion => "azure_bastion",
            ZeroTrustProvider::AzureSsh => "azure_ssh",
            ZeroTrustProvider::OciBastion => "oci_bastion",
            ZeroTrustProvider::CloudflareAccess => "cloudflare",
            ZeroTrustProvider::Teleport => "teleport",
            ZeroTrustProvider::TailscaleSsh => "tailscale",
            ZeroTrustProvider::Boundary => "boundary",
            ZeroTrustProvider::HoopDev => "hoop_dev",
            ZeroTrustProvider::Generic => "generic",
        };
        self.zt_provider_stack.set_visible_child_name(stack_name);

        match &config.provider_config {
            ZeroTrustProviderConfig::AwsSsm(c) => {
                self.zt_aws_target_entry.set_text(&c.target);
                self.zt_aws_profile_entry.set_text(&c.profile);
                if let Some(ref r) = c.region {
                    self.zt_aws_region_entry.set_text(r);
                }
            }
            ZeroTrustProviderConfig::GcpIap(c) => {
                self.zt_gcp_instance_entry.set_text(&c.instance);
                self.zt_gcp_zone_entry.set_text(&c.zone);
                if let Some(ref p) = c.project {
                    self.zt_gcp_project_entry.set_text(p);
                }
            }
            ZeroTrustProviderConfig::AzureBastion(c) => {
                self.zt_azure_bastion_resource_id_entry
                    .set_text(&c.target_resource_id);
                self.zt_azure_bastion_rg_entry.set_text(&c.resource_group);
                self.zt_azure_bastion_name_entry.set_text(&c.bastion_name);
            }
            ZeroTrustProviderConfig::AzureSsh(c) => {
                self.zt_azure_ssh_vm_entry.set_text(&c.vm_name);
                self.zt_azure_ssh_rg_entry.set_text(&c.resource_group);
            }
            ZeroTrustProviderConfig::OciBastion(c) => {
                self.zt_oci_bastion_id_entry.set_text(&c.bastion_id);
                self.zt_oci_target_id_entry.set_text(&c.target_resource_id);
                self.zt_oci_target_ip_entry.set_text(&c.target_private_ip);
            }
            ZeroTrustProviderConfig::CloudflareAccess(c) => {
                self.zt_cf_hostname_entry.set_text(&c.hostname);
            }
            ZeroTrustProviderConfig::Teleport(c) => {
                self.zt_teleport_host_entry.set_text(&c.host);
                if let Some(ref cl) = c.cluster {
                    self.zt_teleport_cluster_entry.set_text(cl);
                }
            }
            ZeroTrustProviderConfig::TailscaleSsh(c) => {
                self.zt_tailscale_host_entry.set_text(&c.host);
            }
            ZeroTrustProviderConfig::Boundary(c) => {
                self.zt_boundary_target_entry.set_text(&c.target);
                if let Some(ref a) = c.addr {
                    self.zt_boundary_addr_entry.set_text(a);
                }
            }
            ZeroTrustProviderConfig::HoopDev(c) => {
                self.zt_hoop_connection_name_entry
                    .set_text(&c.connection_name);
                if let Some(ref url) = c.gateway_url {
                    self.zt_hoop_gateway_url_entry.set_text(url);
                }
                if let Some(ref url) = c.grpc_url {
                    self.zt_hoop_grpc_url_entry.set_text(url);
                }
            }
            ZeroTrustProviderConfig::Generic(c) => {
                self.zt_generic_command_entry.set_text(&c.command_template);
                self.zt_generic_keep_shell_row.set_active(c.keep_shell_open);
            }
        }

        if !config.custom_args.is_empty() {
            self.zt_custom_args_entry
                .set_text(&config.custom_args.join(" "));
        }
    }

    /// Runs the dialog and calls the callback with the result
    pub fn run<F: Fn(Option<ConnectionTemplate>) + 'static>(&self, cb: F) {
        *self.on_save.borrow_mut() = Some(Box::new(cb));
        let dialog = self.dialog.downgrade();
        super::widgets::guard_unsaved_changes(&self.dialog, move || {
            dialog
                .upgrade()
                .and_then(|d| super::widgets::widget_tree_signature(&d))
        });
        self.dialog.present(self.parent.as_ref());
    }

    /// Returns a reference to the underlying dialog
    #[must_use]
    pub const fn dialog(&self) -> &adw::Dialog {
        &self.dialog
    }
}
