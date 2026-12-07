//! VNC protocol options for the connection dialog
//!
//! This module provides the VNC-specific UI components including:
//! - Client mode selection (Embedded/External)
//! - Performance mode (Quality/Balanced/Speed)
//! - Encoding preferences
//! - Compression and quality settings
//! - View-only mode, scaling, clipboard sharing
//! - Jump host selection

use adw::prelude::*;
use gtk4::prelude::*;
use gtk4::{Box as GtkBox, DropDown, Entry, Orientation, ScrolledWindow, SpinButton, StringList};
use libadwaita as adw;
use rustconn_core::models::{ScaleOverride, VncClientMode, VncDesktopSize, VncPerformanceMode};

use crate::i18n::i18n;

/// Creates the VNC options panel using libadwaita components following GNOME HIG.
#[expect(
    clippy::type_complexity,
    reason = "internal helper signature documents the exact tuple layout used by the caller; aliasing would obscure the data flow"
)]
pub(super) fn create_vnc_options() -> (
    GtkBox,
    DropDown,
    DropDown,
    DropDown,
    DropDown,
    SpinButton,
    SpinButton,
    adw::SwitchRow,
    adw::SwitchRow,
    adw::SwitchRow,
    adw::SwitchRow,
    adw::SwitchRow,
    DropDown,
    Entry,
    DropDown,
    adw::SwitchRow,
    adw::SwitchRow,
    DropDown,
    SpinButton,
    SpinButton,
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

    // VNC viewer selection (issue #340). "Automatic" plus every installed
    // viewer; only the external client reads this.
    let vnc_viewers = rustconn_core::protocol::available_vnc_viewers();
    let mut vnc_viewer_labels: Vec<String> = vec![i18n("Automatic")];
    vnc_viewer_labels.extend(vnc_viewers.iter().cloned());
    let vnc_viewer_strs: Vec<&str> = vnc_viewer_labels.iter().map(String::as_str).collect();
    let vnc_viewer_list = StringList::new(&vnc_viewer_strs);
    let vnc_viewer_dropdown = DropDown::builder()
        .model(&vnc_viewer_list)
        .valign(gtk4::Align::Center)
        .build();
    vnc_viewer_dropdown.set_selected(0);
    vnc_viewer_dropdown.update_property(&[gtk4::accessible::Property::Label(&i18n("VNC viewer"))]);
    let vnc_viewer_row = adw::ActionRow::builder()
        .title(i18n("VNC viewer"))
        .subtitle(i18n(
            "External viewer binary. Automatic picks the best available",
        ))
        .build();
    vnc_viewer_row.add_suffix(&vnc_viewer_dropdown);
    display_group.add(&vnc_viewer_row);

    // Performance mode dropdown
    let vnc_perf_items: Vec<String> = vec![
        i18n(VncPerformanceMode::Quality.display_name()),
        i18n(VncPerformanceMode::Balanced.display_name()),
        i18n(VncPerformanceMode::Speed.display_name()),
    ];
    let vnc_perf_strs: Vec<&str> = vnc_perf_items.iter().map(String::as_str).collect();
    let performance_mode_list = StringList::new(&vnc_perf_strs);
    let performance_mode_dropdown = DropDown::builder()
        .model(&performance_mode_list)
        .valign(gtk4::Align::Center)
        .build();
    performance_mode_dropdown.set_selected(1); // Default to Balanced

    let performance_mode_row = adw::ActionRow::builder()
        .title(i18n("Performance Mode"))
        .subtitle(i18n("Quality/speed tradeoff for image rendering"))
        .build();
    performance_mode_row.add_suffix(&performance_mode_dropdown);
    display_group.add(&performance_mode_row);

    // VNC-1: Encoding dropdown instead of free text entry
    let encoding_items: Vec<String> = vec![
        i18n("Auto"),
        "Tight".to_string(),
        "ZRLE".to_string(),
        "Hextile".to_string(),
        "Raw".to_string(),
        "CopyRect".to_string(),
    ];
    let encoding_strs: Vec<&str> = encoding_items.iter().map(String::as_str).collect();
    let encoding_list = StringList::new(&encoding_strs);
    let encoding_dropdown = DropDown::builder()
        .model(&encoding_list)
        .valign(gtk4::Align::Center)
        .build();

    let encoding_row = adw::ActionRow::builder()
        .title(i18n("Encoding"))
        .subtitle(i18n(
            "Preferred encoding method (overrides Performance Mode)",
        ))
        .build();
    encoding_row.add_suffix(&encoding_dropdown);
    display_group.add(&encoding_row);

    // Desktop size (embedded client only): what the server's desktop is asked to be.
    let desktop_size_items: Vec<String> = VncDesktopSize::all()
        .iter()
        .map(|mode| i18n(mode.display_name()))
        .collect();
    let desktop_size_strs: Vec<&str> = desktop_size_items.iter().map(String::as_str).collect();
    let desktop_size_dropdown = DropDown::builder()
        .model(&StringList::new(&desktop_size_strs))
        .valign(gtk4::Align::Center)
        .build();
    desktop_size_dropdown
        .update_property(&[gtk4::accessible::Property::Label(&i18n("Desktop Size"))]);
    let desktop_size_row = adw::ActionRow::builder()
        .title(i18n("Desktop Size"))
        .subtitle(i18n(
            "Fit to window resizes the server's desktop; Server size leaves it alone (embedded client only)",
        ))
        .build();
    desktop_size_row.add_suffix(&desktop_size_dropdown);
    display_group.add(&desktop_size_row);

    // Resolution for "Fixed size". Portrait is a width smaller than the height.
    // The minimum is lower than RDP's: RFB has no DPI channel to compensate.
    let resolution_box = GtkBox::new(Orientation::Horizontal, 4);
    resolution_box.set_valign(gtk4::Align::Center);
    let resolution_width_adj = gtk4::Adjustment::new(1920.0, 320.0, 8192.0, 1.0, 100.0, 0.0);
    let resolution_width_spin = SpinButton::builder()
        .adjustment(&resolution_width_adj)
        .climb_rate(1.0)
        .digits(0)
        .build();
    let resolution_height_adj = gtk4::Adjustment::new(1080.0, 240.0, 8192.0, 1.0, 100.0, 0.0);
    let resolution_height_spin = SpinButton::builder()
        .adjustment(&resolution_height_adj)
        .climb_rate(1.0)
        .digits(0)
        .build();
    resolution_box.append(&resolution_width_spin);
    resolution_box.append(&gtk4::Label::new(Some("×")));
    resolution_box.append(&resolution_height_spin);
    let resolution_row = adw::ActionRow::builder()
        .title(i18n("Resolution"))
        .subtitle(i18n("Width × Height in pixels"))
        .build();
    resolution_row.add_suffix(&resolution_box);
    display_group.add(&resolution_row);

    // Both rows are for the embedded client; Resolution also needs "Fixed size".
    let sync_size_rows = {
        let desktop_size_row = desktop_size_row.clone();
        let resolution_row = resolution_row.clone();
        let client_mode_dropdown = client_mode_dropdown.clone();
        let desktop_size_dropdown = desktop_size_dropdown.clone();
        move || {
            let embedded = client_mode_dropdown.selected() == 0;
            desktop_size_row.set_visible(embedded);
            resolution_row.set_visible(
                embedded
                    && VncDesktopSize::from_index(desktop_size_dropdown.selected())
                        .uses_stored_resolution(),
            );
        }
    };
    let sync_on_mode = sync_size_rows.clone();
    client_mode_dropdown.connect_selected_notify(move |_| sync_on_mode());
    desktop_size_dropdown.connect_selected_notify(move |_| sync_size_rows());
    desktop_size_row.set_visible(true);
    resolution_row.set_visible(false);

    // Scale override dropdown (for embedded mode)
    let scale_items: Vec<String> = ScaleOverride::all()
        .iter()
        .map(|s| i18n(s.display_name()))
        .collect();
    let scale_strs: Vec<&str> = scale_items.iter().map(String::as_str).collect();
    let scale_list = StringList::new(&scale_strs);
    let scale_override_dropdown = DropDown::builder()
        .model(&scale_list)
        .valign(gtk4::Align::Center)
        .build();
    let scale_row = adw::ActionRow::builder()
        .title(i18n("Display Scale"))
        .subtitle(i18n("Override HiDPI scaling for embedded viewer"))
        .build();
    scale_row.add_suffix(&scale_override_dropdown);
    display_group.add(&scale_row);

    // Show scale row only in embedded mode
    let scale_row_clone = scale_row.clone();
    client_mode_dropdown.connect_selected_notify(move |dropdown| {
        let is_embedded = dropdown.selected() == 0;
        scale_row_clone.set_visible(is_embedded);
    });
    scale_row.set_visible(true); // Default: embedded

    content.append(&display_group);

    // === Quality Group ===
    let quality_group = adw::PreferencesGroup::builder()
        .title(i18n("Quality"))
        .build();

    // Compression
    let compression_adj = gtk4::Adjustment::new(6.0, 0.0, 9.0, 1.0, 1.0, 0.0);
    let compression_spin = SpinButton::builder()
        .adjustment(&compression_adj)
        .climb_rate(1.0)
        .digits(0)
        .valign(gtk4::Align::Center)
        .build();

    let compression_row = adw::ActionRow::builder()
        .title(i18n("Compression"))
        .subtitle(i18n("0 (none) to 9 (maximum)"))
        .build();
    compression_row.add_suffix(&compression_spin);
    quality_group.add(&compression_row);

    // Quality
    let quality_adj = gtk4::Adjustment::new(6.0, 0.0, 9.0, 1.0, 1.0, 0.0);
    let quality_spin = SpinButton::builder()
        .adjustment(&quality_adj)
        .climb_rate(1.0)
        .digits(0)
        .valign(gtk4::Align::Center)
        .build();

    let quality_row = adw::ActionRow::builder()
        .title(i18n("Quality"))
        .subtitle(i18n("0 (lowest) to 9 (highest)"))
        .build();
    quality_row.add_suffix(&quality_spin);
    quality_group.add(&quality_row);

    // VNC-2: Sync compression/quality with Performance Mode changes
    let compression_spin_sync = compression_spin.clone();
    let quality_spin_sync = quality_spin.clone();
    performance_mode_dropdown.connect_selected_notify(move |dropdown| {
        let (comp, qual) = match dropdown.selected() {
            0 => (0.0, 9.0), // Quality
            2 => (9.0, 0.0), // Speed
            _ => (5.0, 5.0), // Balanced
        };
        compression_spin_sync.set_value(comp);
        quality_spin_sync.set_value(qual);
    });

    content.append(&quality_group);

    // === Features Group ===
    let features_group = adw::PreferencesGroup::builder()
        .title(i18n("Features"))
        .build();

    // View-only mode
    let view_only_switch = adw::SwitchRow::builder()
        .title(i18n("View-Only Mode"))
        .subtitle(i18n("Disable keyboard and mouse input"))
        .active(false)
        .build();
    features_group.add(&view_only_switch);

    // Scaling
    let scaling_switch = adw::SwitchRow::builder()
        .title(i18n("Scale Display"))
        .subtitle(i18n("Fit remote desktop to window size"))
        .active(true)
        .build();
    features_group.add(&scaling_switch);

    // Clipboard sharing
    let clipboard_switch = adw::SwitchRow::builder()
        .title(i18n("Clipboard Sharing"))
        .subtitle(i18n("Synchronize clipboard with remote"))
        .active(true)
        .build();
    features_group.add(&clipboard_switch);

    // Show local cursor
    let show_local_cursor_switch = adw::SwitchRow::builder()
        .title(i18n("Show Local Cursor"))
        .subtitle(i18n("Hide to avoid double cursor in embedded mode"))
        .active(true)
        .build();
    features_group.add(&show_local_cursor_switch);

    // Floating session toolbar (issue #260). See the RDP panel for why the
    // switch is positive while the stored field reads `hide_floating_toolbar`.
    let floating_toolbar_switch = adw::SwitchRow::builder()
        .title(i18n("Session Toolbar"))
        .subtitle(i18n(
            "Turn off to remove the floating toolbar and its reveal arrow. Ctrl+Alt+Del and the toolbar buttons go with it.",
        ))
        .active(true)
        .build();
    features_group.add(&floating_toolbar_switch);

    // Accept certificate (for VeNCrypt/TLS connections with self-signed certs)
    let accept_certificate_switch = adw::SwitchRow::builder()
        .title(i18n("Accept Certificate"))
        .subtitle(i18n(
            "Accept self-signed or untrusted TLS certificates from VNC server",
        ))
        .active(false)
        .build();
    features_group.add(&accept_certificate_switch);

    // Multipath TCP — use multiple network paths for mobility and aggregation
    let vnc_mptcp_subtitle = if rustconn_core::connection::mptcp::is_mptcp_available() {
        i18n("Use multiple network paths for seamless mobility (Linux 5.6+, embedded mode only)")
    } else {
        i18n("Multiple network paths (embedded mode only). Not available: kernel MPTCP is disabled")
    };
    let mptcp_switch = adw::SwitchRow::builder()
        .title(i18n("Multipath TCP"))
        .subtitle(vnc_mptcp_subtitle)
        .active(false)
        .build();
    features_group.add(&mptcp_switch);

    // VNC-3: Password info row
    let password_info_row = adw::ActionRow::builder()
        .title(i18n("Authentication"))
        .subtitle(i18n("VNC uses the connection password for authentication"))
        .activatable(false)
        .build();
    password_info_row.add_prefix(&gtk4::Image::from_icon_name("dialog-information-symbolic"));
    features_group.add(&password_info_row);

    content.append(&features_group);

    // === Advanced Group ===
    let advanced_group = adw::PreferencesGroup::builder()
        .title(i18n("Advanced"))
        .build();

    let custom_args_entry = Entry::builder()
        .hexpand(true)
        .placeholder_text(i18n("Additional arguments for external client"))
        .valign(gtk4::Align::Center)
        .build();

    let args_row = adw::ActionRow::builder()
        .title(i18n("Custom Arguments"))
        .subtitle(i18n("Extra command-line options for vncviewer"))
        .build();
    args_row.add_suffix(&custom_args_entry);
    advanced_group.add(&args_row);

    content.append(&advanced_group);

    // === Connection Group (Jump Host) ===
    let vnc_connection_group = adw::PreferencesGroup::builder()
        .title(i18n("Connection"))
        .build();

    let none_items: Vec<String> = vec![i18n("(None)")];
    let none_refs: Vec<&str> = none_items.iter().map(String::as_str).collect();
    let vnc_jump_host_list = StringList::new(&none_refs);
    let vnc_jump_host_dropdown = DropDown::new(Some(vnc_jump_host_list), gtk4::Expression::NONE);
    vnc_jump_host_dropdown.set_selected(0);
    crate::dialogs::widgets::enable_string_search(&vnc_jump_host_dropdown);
    vnc_jump_host_dropdown.set_size_request(200, -1);
    vnc_jump_host_dropdown.set_hexpand(false);
    // A row suffix is not labelled by the row title, so name it for Orca.
    vnc_jump_host_dropdown
        .update_property(&[gtk4::accessible::Property::Label(&i18n("Jump Host"))]);

    let vnc_jump_host_row = adw::ActionRow::builder()
        .title(i18n("Jump Host"))
        .subtitle(i18n("Tunnel VNC through an SSH connection"))
        .build();
    vnc_jump_host_row.add_suffix(&vnc_jump_host_dropdown);
    vnc_connection_group.add(&vnc_jump_host_row);

    content.append(&vnc_connection_group);

    clamp.set_child(Some(&content));
    scrolled.set_child(Some(&clamp));

    let vbox = GtkBox::new(Orientation::Vertical, 0);
    vbox.append(&scrolled);

    (
        vbox,
        client_mode_dropdown,
        vnc_viewer_dropdown,
        performance_mode_dropdown,
        encoding_dropdown,
        compression_spin,
        quality_spin,
        view_only_switch,
        scaling_switch,
        clipboard_switch,
        show_local_cursor_switch,
        floating_toolbar_switch,
        scale_override_dropdown,
        custom_args_entry,
        vnc_jump_host_dropdown,
        accept_certificate_switch,
        mptcp_switch,
        desktop_size_dropdown,
        resolution_width_spin,
        resolution_height_spin,
    )
}
