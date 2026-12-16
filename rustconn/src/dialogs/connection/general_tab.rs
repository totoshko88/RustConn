//! General tab for the connection dialog
//!
//! Contains the basic connection fields: name, icon, protocol, host, port,
//! username, domain, password source, tags, group, and description.
//!
//! Uses `adw::PreferencesGroup` sections following GNOME HIG, consistent
//! with the Advanced and SSH tabs.

use adw::prelude::*;
use gtk4::prelude::*;
use gtk4::{
    Box as GtkBox, Button, DropDown, Entry, Label, Orientation, ScrolledWindow, SpinButton,
    StringList, TextView, WrapMode,
};
use libadwaita as adw;

use crate::i18n::{i18n, i18n_f};

/// Widgets created by the General tab, replacing the previous 30-element tuple.
pub(super) struct BasicTabWidgets {
    pub container: GtkBox,
    pub name_entry: Entry,
    pub icon_entry: Entry,
    pub description_view: TextView,
    pub host_entry: Entry,
    /// Row carrying the Host (or URL) title.
    ///
    /// The row itself, not a detached `Label`: the visible text of a boxed-list
    /// row *is* `AdwActionRow::title`, so retitling or hiding has to happen on
    /// the row. This used to be a `Label::new()` that was never added to any
    /// container, which made the Web-protocol "Host" → "URL" relabel a no-op
    /// and left an empty titled row behind whenever the field was hidden.
    pub host_row: adw::ActionRow,
    pub port_spin: SpinButton,
    /// Row carrying the Port title — see [`Self::host_row`].
    pub port_row: adw::ActionRow,
    /// Where the bastion comes from: Inherit or Direct (issue #301).
    ///
    /// Lives on this tab rather than on the SSH page of the protocol stack
    /// because [`rustconn_core::models::NetworkMode`] is a property of the
    /// connection, not of its protocol: RDP, VNC and SPICE carry a
    /// `jump_host_id` too and inherit a bastion the same way. The protocol stack
    /// shows one page at a time, so a row on the SSH page is unreachable for
    /// every other protocol — which left those three with the inheritance the
    /// row is meant to refuse and no way to refuse it.
    pub network_mode_row: adw::ComboRow,
    /// Fallback jump hosts: per connection for the same reason as Network Mode.
    pub fallback_jump_hosts: crate::dialogs::widgets::FallbackJumpHostsEditor,
    /// Whether this connection is listed in the Jump Host pickers (issue #465).
    /// Connection-level like the two above, but only an SSH connection can be a
    /// gateway, so it is shown for SSH alone.
    pub offer_as_jump_host_row: adw::SwitchRow,
    pub username_entry: Entry,
    /// Row carrying the Username title — see [`Self::host_row`].
    pub username_row: adw::ActionRow,
    pub domain_entry: Entry,
    /// Row carrying the Domain title — see [`Self::host_row`].
    pub domain_row: adw::ActionRow,
    pub tags_entry: Entry,
    /// Row carrying the Tags title — see [`Self::host_row`].
    pub tags_row: adw::ActionRow,
    pub protocol_dropdown: DropDown,
    pub password_source_dropdown: DropDown,
    /// Row carrying the Password Source title — see [`Self::host_row`].
    pub pw_source_row: adw::ActionRow,
    pub password_entry: adw::PasswordEntryRow,
    pub password_load_button: Button,
    pub vault_test_button: Button,
    pub password_row: GtkBox,
    pub variable_dropdown: DropDown,
    pub variable_row: GtkBox,
    pub group_dropdown: DropDown,
    pub username_load_button: Button,
    pub domain_load_button: Button,
    pub script_command_entry: Entry,
    pub script_test_button: Button,
    pub script_row: GtkBox,
    /// Per-connection KeePass database override (issue #411). Empty means
    /// "inherit from the group chain, then the global database".
    pub kdbx_override_entry: adw::EntryRow,
    /// Which credential backend the Vault password lives in.
    pub secret_backend_picker: crate::dialogs::backend_profiles::BackendPicker,
    /// An entry of the vault to read the password from instead of
    /// RustConn's own.
    pub vault_entry_row: crate::dialogs::vault_entry::VaultEntryRow,
    /// "Import from Vault…" in the Identity header: fills a new connection in
    /// from an entry of the external vault. Shown by the dialog only when the
    /// connection's password store lists entries and the connection is new.
    pub import_button: gtk4::Button,
}

/// Creates the basic/general tab with all core connection fields.
///
/// Uses `adw::PreferencesGroup` sections (Identity, Connection, Authentication,
/// Organization) following GNOME HIG, consistent with the Advanced tab.
/// Content is wrapped in `adw::Clamp` to limit max width on wide windows.
#[must_use]
pub(super) fn create_basic_tab() -> BasicTabWidgets {
    let vbox = GtkBox::new(Orientation::Vertical, 0);
    vbox.set_margin_top(12);
    vbox.set_margin_bottom(12);
    vbox.set_margin_start(12);
    vbox.set_margin_end(12);

    // === Identity Section ===
    let identity_group = adw::PreferencesGroup::builder()
        .title(i18n("Identity"))
        .build();
    let import_button = gtk4::Button::builder()
        .label(i18n("Import from Vault…"))
        .tooltip_text(i18n(
            "Fill in the name, host, port, protocol and username from an entry of the password vault",
        ))
        .valign(gtk4::Align::Center)
        .visible(false)
        .build();
    import_button.add_css_class("flat");
    identity_group.set_header_suffix(Some(&import_button));

    let name_entry = Entry::builder()
        .placeholder_text(i18n("Connection name"))
        .hexpand(true)
        .activates_default(true)
        .width_chars(20)
        .max_width_chars(40)
        .build();
    let name_row = adw::ActionRow::builder().title(i18n("Name")).build();
    name_row.add_suffix(&name_entry);
    name_entry.set_valign(gtk4::Align::Center);
    identity_group.add(&name_row);

    let icon_entry = Entry::builder()
        .placeholder_text(i18n("Emoji or icon name"))
        .hexpand(true)
        .width_chars(16)
        .max_width_chars(30)
        .build();
    icon_entry.set_tooltip_text(Some(&i18n(
        "Enter an emoji (e.g. 🇺🇦) or GTK icon name (e.g. starred-symbolic)",
    )));
    let icon_row = adw::ActionRow::builder()
        .title(i18n("Icon"))
        .subtitle(i18n("Optional"))
        .build();
    icon_row.add_suffix(&icon_entry);
    icon_row.add_suffix(&crate::dialogs::icon_picker::button(&icon_entry));
    icon_entry.set_valign(gtk4::Align::Center);
    identity_group.add(&icon_row);

    let protocol_items: Vec<String> = vec![
        "SSH".to_string(),
        "RDP".to_string(),
        "VNC".to_string(),
        "SPICE".to_string(),
        i18n("Zero Trust"),
        "Telnet".to_string(),
        "Serial".to_string(),
        "SFTP".to_string(),
        "Kubernetes".to_string(),
        "MOSH".to_string(),
        "Web".to_string(),
        "WinRM".to_string(),
    ];
    let protocol_strs: Vec<&str> = protocol_items.iter().map(String::as_str).collect();
    let protocol_list = StringList::new(&protocol_strs);
    let protocol_dropdown = DropDown::builder().model(&protocol_list).build();
    protocol_dropdown.set_selected(0);
    protocol_dropdown.set_valign(gtk4::Align::Center);
    let protocol_row = adw::ActionRow::builder().title(i18n("Protocol")).build();
    protocol_row.add_suffix(&protocol_dropdown);
    identity_group.add(&protocol_row);

    vbox.append(&identity_group);

    // === Connection Section ===
    let connection_group = adw::PreferencesGroup::builder()
        .title(i18n("Connection"))
        .build();

    let host_entry = Entry::builder()
        .placeholder_text(i18n("hostname or IP"))
        .hexpand(true)
        .activates_default(true)
        .width_chars(20)
        .max_width_chars(40)
        .build();
    host_entry.set_valign(gtk4::Align::Center);
    let host_row = adw::ActionRow::builder().title(i18n("Host")).build();
    host_row.add_suffix(&host_entry);
    connection_group.add(&host_row);

    let port_adj = gtk4::Adjustment::new(22.0, 1.0, 65535.0, 1.0, 10.0, 0.0);
    let port_spin = SpinButton::builder()
        .adjustment(&port_adj)
        .climb_rate(1.0)
        .digits(0)
        .valign(gtk4::Align::Center)
        .build();
    let port_desc = Label::builder()
        .label(i18n("SSH, Well-Known"))
        .css_classes(["dim-label"])
        .valign(gtk4::Align::Center)
        .build();
    let port_suffix = GtkBox::new(Orientation::Horizontal, 8);
    port_suffix.append(&port_spin);
    port_suffix.append(&port_desc);
    let port_row = adw::ActionRow::builder().title(i18n("Port")).build();
    port_row.add_suffix(&port_suffix);
    connection_group.add(&port_row);

    // Network mode — the only way to refuse a bastion inherited from the group
    // chain or from the global network settings (issue #301). It belongs next to
    // Host and Port because it decides how this host is reached, and it belongs
    // on *this* tab because the choice applies to every protocol: see
    // `BasicTabWidgets::network_mode_row` for why the SSH page could not hold it.
    // "Inherit", not "Inherit from group or global": the row's subtitle already
    // says where the jump host comes from, and the long form did not fit next to
    // it and showed cut off ("Inherit from gr…").
    let network_mode_list = StringList::new(&[i18n("Inherit").as_str(), i18n("Direct").as_str()]);
    let network_mode_row = adw::ComboRow::builder()
        .title(i18n("Network Mode"))
        .subtitle(i18n(
            "Direct ignores a jump host inherited from a group or globally",
        ))
        .model(&network_mode_list)
        .build();
    connection_group.add(&network_mode_row);

    let fallback_jump_hosts = crate::dialogs::widgets::FallbackJumpHostsEditor::new();
    connection_group.add(fallback_jump_hosts.widget());
    let offer_as_jump_host_row = adw::SwitchRow::builder()
        .title(i18n("Offer as Jump Host"))
        .subtitle(i18n(
            "List this connection when choosing a jump host for other connections",
        ))
        .active(true)
        .build();
    connection_group.add(&offer_as_jump_host_row);
    // Update port description when port changes
    let port_desc_clone = port_desc.clone();
    port_spin.connect_value_changed(move |spin| {
        #[expect(
            clippy::cast_sign_loss,
            reason = "value is non-negative by construction in this code path"
        )]
        let port = spin.value() as u16;
        let desc = get_port_description(port);
        port_desc_clone.set_label(&desc);
    });

    vbox.append(&connection_group);

    // === Authentication Section ===
    let auth_group = adw::PreferencesGroup::builder()
        .title(i18n("Authentication"))
        .build();

    let current_user = std::env::var("USER")
        .or_else(|_| std::env::var("LOGNAME"))
        .unwrap_or_default();
    let placeholder = if current_user.is_empty() {
        i18n("Username")
    } else {
        i18n_f("(default: {})", &[&current_user])
    };
    let username_entry = Entry::builder()
        .placeholder_text(&placeholder)
        .hexpand(true)
        .activates_default(true)
        .width_chars(16)
        .max_width_chars(40)
        .valign(gtk4::Align::Center)
        .build();
    let username_load_button = Button::builder()
        .icon_name("folder-download-symbolic")
        .tooltip_text(i18n("Load from selected group"))
        .sensitive(false)
        .valign(gtk4::Align::Center)
        .build();
    username_load_button.update_property(&[gtk4::accessible::Property::Label(&i18n(
        "Load username from selected group",
    ))]);
    let username_row = adw::ActionRow::builder().title(i18n("Username")).build();
    username_row.add_suffix(&username_entry);
    username_row.add_suffix(&username_load_button);
    auth_group.add(&username_row);

    // Domain (RDP only — visibility controlled by protocol dropdown)
    let domain_entry = Entry::builder()
        .placeholder_text(i18n("Optional (e.g., WORKGROUP)"))
        .hexpand(true)
        .activates_default(true)
        .width_chars(16)
        .max_width_chars(40)
        .valign(gtk4::Align::Center)
        .build();
    let domain_load_button = Button::builder()
        .icon_name("folder-download-symbolic")
        .tooltip_text(i18n("Load from selected group"))
        .sensitive(false)
        .valign(gtk4::Align::Center)
        .build();
    domain_load_button.update_property(&[gtk4::accessible::Property::Label(&i18n(
        "Load domain from selected group",
    ))]);
    let domain_row = adw::ActionRow::builder()
        .title(i18n("Domain"))
        .subtitle(i18n("Windows authentication"))
        .build();
    domain_row.add_suffix(&domain_entry);
    domain_row.add_suffix(&domain_load_button);
    auth_group.add(&domain_row);

    // Password Source
    let pw_src_items: Vec<String> = vec![
        i18n("Prompt"),
        i18n("Vault"),
        i18n("Variable"),
        i18n("Inherit"),
        i18n("None"),
        i18n("Script"),
    ];
    let pw_src_strs: Vec<&str> = pw_src_items.iter().map(String::as_str).collect();
    let password_source_list = StringList::new(&pw_src_strs);
    let password_source_dropdown = DropDown::builder()
        .model(&password_source_list)
        .valign(gtk4::Align::Center)
        .build();
    password_source_dropdown.set_selected(0);
    let pw_source_row = adw::ActionRow::builder()
        .title(i18n("Password Source"))
        .build();
    pw_source_row.add_suffix(&password_source_dropdown);
    auth_group.add(&pw_source_row);

    // Which vault, then where in it: right under the source, above the value.
    // Filled, and shown with the password row, once the dialog knows the
    // settings (`ConnectionDialog::new`).
    let secret_backend_picker = crate::dialogs::backend_profiles::BackendPicker::new();
    auth_group.add(&secret_backend_picker.switch_row);
    auth_group.add(&secret_backend_picker.row);
    // Shown by `connect_password_load_button_with_groups`, which knows the
    // backend: only a vault that lists its entries offers an existing one.
    let vault_entry_row = crate::dialogs::vault_entry::VaultEntryRow::new();
    auth_group.add(&vault_entry_row.mode);
    auth_group.add(&vault_entry_row.row);

    // Password value row (visible for Vault source)
    let password_value_row = adw::PasswordEntryRow::builder()
        .title(i18n("Value"))
        .build();
    // adw::PasswordEntryRow masks its text and provides its own built-in
    // show/hide (reveal) button, so no separate visibility toggle is needed.
    let password_entry = password_value_row.clone();
    let password_load_button = Button::builder()
        .icon_name("document-open-symbolic")
        .tooltip_text(i18n("Load credentials from vault"))
        .valign(gtk4::Align::Center)
        .build();
    password_load_button.update_property(&[gtk4::accessible::Property::Label(&i18n(
        "Load credentials from vault",
    ))]);
    let vault_test_button = Button::builder()
        .icon_name("object-select-symbolic")
        .tooltip_text(i18n("Test credential resolution"))
        .valign(gtk4::Align::Center)
        .build();
    vault_test_button.update_property(&[gtk4::accessible::Property::Label(&i18n(
        "Test credential resolution",
    ))]);
    password_value_row.add_suffix(&password_load_button);
    password_value_row.add_suffix(&vault_test_button);
    auth_group.add(&password_value_row);

    // Password row visibility controller (hidden GtkBox for bind_property)
    let password_row = GtkBox::new(Orientation::Horizontal, 0);
    password_row.set_visible(false);
    // Not a binding: with an existing vault entry the value row stays hidden
    // while the password row is shown (`wire_vault_entry_row` runs after this
    // handler and corrects it).
    password_value_row.set_visible(password_row.is_visible());
    {
        let password_value_row = password_value_row.clone();
        password_row.connect_visible_notify(move |row| {
            password_value_row.set_visible(row.is_visible());
        });
    }

    // Variable dropdown row (visible for Variable source)
    let variable_name_list = StringList::new(&[]);
    let variable_dropdown = DropDown::builder()
        .model(&variable_name_list)
        .valign(gtk4::Align::Center)
        .build();
    let variable_manage_btn = Button::builder()
        .icon_name("list-add-symbolic")
        .tooltip_text(i18n("Manage global variables"))
        .valign(gtk4::Align::Center)
        .css_classes(["flat"])
        .build();
    variable_manage_btn.update_property(&[gtk4::accessible::Property::Label(&i18n(
        "Manage global variables",
    ))]);
    // Clicking the manage button activates the same action as Tools → Variables
    variable_manage_btn.set_action_name(Some("win.manage-variables"));
    let variable_action_row = adw::ActionRow::builder()
        .title(i18n("Variable"))
        .subtitle(i18n("Create secret variables in Tools → Variables"))
        .build();
    variable_action_row.add_suffix(&variable_dropdown);
    variable_action_row.add_suffix(&variable_manage_btn);
    auth_group.add(&variable_action_row);

    let variable_row = GtkBox::new(Orientation::Horizontal, 0);
    variable_row.set_visible(false);
    variable_row
        .bind_property("visible", &variable_action_row, "visible")
        .sync_create()
        .build();

    // Script command row (visible for Script source)
    let script_command_entry = Entry::builder()
        .placeholder_text(i18n("e.g. vault kv get -field=password secret/myapp"))
        .hexpand(true)
        .valign(gtk4::Align::Center)
        .build();
    let script_test_button = Button::builder()
        .label(i18n("Test"))
        .tooltip_text(i18n("Test the script command"))
        .valign(gtk4::Align::Center)
        .build();
    let script_action_row = adw::ActionRow::builder().title(i18n("Command")).build();
    script_action_row.add_suffix(&script_command_entry);
    script_action_row.add_suffix(&script_test_button);
    auth_group.add(&script_action_row);

    let script_row = GtkBox::new(Orientation::Horizontal, 0);
    script_row.set_visible(false);
    script_row
        .bind_property("visible", &script_action_row, "visible")
        .sync_create()
        .build();

    // KeePass database override row (issue #411). Hidden until
    // `connect_password_load_button_with_groups` knows the backend: with
    // KeePass it follows the password row (Vault source only), with any other
    // backend it stays hidden.
    let kdbx_override_entry = adw::EntryRow::builder()
        .title(i18n("KeePass Database"))
        .tooltip_text(i18n(
            "Leave empty to use the database of the enclosing group, or the global one.",
        ))
        .visible(false)
        .build();
    crate::dialogs::widgets::add_kdbx_browse_suffix(&kdbx_override_entry);
    auth_group.add(&kdbx_override_entry);

    vbox.append(&auth_group);

    // === Organization Section ===
    let org_group = adw::PreferencesGroup::builder()
        .title(i18n("Organization"))
        .build();

    let tags_entry = Entry::builder()
        .placeholder_text(i18n("tag1, tag2, …"))
        .hexpand(true)
        .activates_default(true)
        .width_chars(16)
        .max_width_chars(40)
        .valign(gtk4::Align::Center)
        .build();
    let tags_row = adw::ActionRow::builder().title(i18n("Tags")).build();
    tags_row.add_suffix(&tags_entry);
    org_group.add(&tags_row);

    let group_items: Vec<String> = vec![i18n("(Root)")];
    let group_strs: Vec<&str> = group_items.iter().map(String::as_str).collect();
    let group_list = StringList::new(&group_strs);
    let group_dropdown = DropDown::builder()
        .model(&group_list)
        .valign(gtk4::Align::Center)
        .build();
    crate::dialogs::widgets::enable_string_search(&group_dropdown);
    let group_action_row = adw::ActionRow::builder().title(i18n("Group")).build();
    group_action_row.add_suffix(&group_dropdown);
    org_group.add(&group_action_row);

    let description_view = TextView::builder()
        .hexpand(true)
        .vexpand(false)
        .wrap_mode(WrapMode::Word)
        .accepts_tab(false)
        .top_margin(8)
        .bottom_margin(8)
        .left_margin(8)
        .right_margin(8)
        .build();
    let desc_scrolled = ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vscrollbar_policy(gtk4::PolicyType::Automatic)
        .min_content_height(100)
        .hexpand(true)
        .child(&description_view)
        .build();
    let desc_row = adw::ActionRow::builder().title(i18n("Description")).build();
    desc_row.add_suffix(&desc_scrolled);
    org_group.add(&desc_row);

    vbox.append(&org_group);

    // Wrap content in Clamp for consistent max-width (GNOME HIG)
    let clamp = adw::Clamp::builder()
        .maximum_size(600)
        .tightening_threshold(400)
        .child(&vbox)
        .build();
    let outer = GtkBox::new(Orientation::Vertical, 0);
    outer.append(&clamp);

    // Accessible label relations for screen readers. Upcast through Widget via
    // the helper so it survives libadwaita 0.9.2 dropping ActionRow's Accessible
    // bound.
    crate::utils::set_labelled_by(&name_entry, &name_row);
    crate::utils::set_labelled_by(&icon_entry, &icon_row);
    crate::utils::set_labelled_by(&protocol_dropdown, &protocol_row);
    crate::utils::set_labelled_by(&host_entry, &host_row);
    crate::utils::set_labelled_by(&port_spin, &port_row);
    crate::utils::set_labelled_by(&username_entry, &username_row);
    crate::utils::set_labelled_by(&domain_entry, &domain_row);
    crate::utils::set_labelled_by(&password_source_dropdown, &pw_source_row);
    crate::utils::set_labelled_by(&variable_dropdown, &variable_action_row);
    crate::utils::set_labelled_by(&script_command_entry, &script_action_row);
    crate::utils::set_labelled_by(&tags_entry, &tags_row);
    crate::utils::set_labelled_by(&group_dropdown, &group_action_row);
    crate::utils::set_labelled_by(&description_view, &desc_row);

    BasicTabWidgets {
        container: outer,
        name_entry,
        icon_entry,
        description_view,
        host_entry,
        host_row,
        port_spin,
        port_row,
        network_mode_row,
        fallback_jump_hosts,
        offer_as_jump_host_row,
        username_entry,
        username_row,
        domain_entry,
        domain_row,
        tags_entry,
        tags_row,
        protocol_dropdown,
        password_source_dropdown,
        pw_source_row,
        password_entry,
        password_load_button,
        vault_test_button,
        password_row,
        variable_dropdown,
        variable_row,
        group_dropdown,
        username_load_button,
        domain_load_button,
        script_command_entry,
        script_test_button,
        script_row,
        kdbx_override_entry,
        secret_backend_picker,
        vault_entry_row,
        import_button,
    }
}

/// Returns a description for the given port number.
pub(super) fn get_port_description(port: u16) -> String {
    let service = match port {
        22 => "SSH",
        23 => "Telnet",
        25 => "SMTP",
        53 => "DNS",
        80 => "HTTP",
        110 => "POP3",
        143 => "IMAP",
        443 => "HTTPS",
        445 => "SMB",
        993 => "IMAPS",
        995 => "POP3S",
        3306 => "MySQL",
        3389 => "RDP",
        5432 => "PostgreSQL",
        5900 => "VNC",
        5901..=5909 => "VNC",
        5985 => "WinRM HTTP",
        5986 => "WinRM HTTPS",
        6379 => "Redis",
        8080 => "HTTP Alt",
        8443 => "HTTPS Alt",
        27017 => "MongoDB",
        _ => "",
    };

    let range = if port <= 1023 {
        i18n("Well-Known")
    } else if port <= 49151 {
        i18n("Registered")
    } else {
        i18n("Dynamic")
    };

    if service.is_empty() {
        range
    } else {
        format!("{service}, {range}")
    }
}
