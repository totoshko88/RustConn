//! Window UI components
//!
//! This module contains UI creation functions for the main window,
//! including header bar and application menu construction.

use gtk4::prelude::*;
use gtk4::{Button, Label, MenuButton, gio};
use libadwaita as adw;

use crate::i18n::{i18n, with_accel};

/// Creates the header bar with title and controls
///
/// Layout:
/// - Left side (pack_start): Sidebar toggle
/// - Center: Title + Spinner
/// - Right side (pack_end): Menu, Settings, Split Down, Split Right, Shell,
///   and the Broadcast / Group Broadcast / Passthrough indicators (shown only
///   while relevant)
///
/// Returns the header bar, the busy spinner widget (initially hidden),
/// the passthrough indicator button (initially hidden), the
/// broadcast toggle button (initially hidden, only visible when the
/// active terminal belongs to a cluster), and the primary menu button
/// (needed to suspend the GTK-internal F10 binding in passthrough mode).
#[must_use]
pub fn create_header_bar() -> (
    adw::HeaderBar,
    crate::spinner::Spinner,
    gtk4::Button,
    gtk4::ToggleButton,
    gtk4::ToggleButton,
    MenuButton,
    adw::WindowTitle,
) {
    // Window controls are left to libadwaita: inside an AdwOverlaySplitView an
    // AdwHeaderBar hides the title buttons that are not at a window edge and
    // brings them back when the sidebar is hidden or collapsed. Pinning the
    // start side off here lost the controls for start-side layouts (macOS,
    // elementary) as soon as the sidebar was hidden.
    let header_bar = adw::HeaderBar::new();

    // Title area: an AdwWindowTitle (title + optional subtitle) in a box with
    // the busy spinner. The subtitle shows the active connection's hierarchy
    // path (group breadcrumb) when the user enables it, like Nautilus; the
    // title mirrors the active connection name.
    let title_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
    title_box.set_halign(gtk4::Align::Center);
    title_box.set_valign(gtk4::Align::Center);

    let title = adw::WindowTitle::new("RustConn", "");
    title_box.append(&title);

    header_bar.set_title_widget(Some(&title_box));
    // The buttons sit in one box per side rather than being packed one by
    // one, so the main window's `TabDock` can move each side as a whole into
    // the tab bar when compact mode merges the two rows (issue #606). Found by
    // name (`HEADER_START_BOX` / `HEADER_END_BOX`); the breakpoints find the
    // buttons by action name wherever they sit.
    let start_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
    start_box.set_widget_name(super::HEADER_START_BOX);
    header_bar.pack_start(&start_box);
    let end_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
    end_box.set_widget_name(super::HEADER_END_BOX);
    header_bar.pack_end(&end_box);

    // === Left side (pack_start) - Primary connection actions ===
    // Order: Sidebar Toggle only.
    // New Connection (+), New Group, Quick Connect and Delete are list actions
    // and live in the sidebar's own headerbar (per-panel headers, GNOME
    // Files/Settings style); the content header carries only session/window
    // actions. The sidebar toggle stays here — it controls showing the sidebar,
    // which is the content side's concern (like Files' show-sidebar button).

    // Sidebar toggle button
    let sidebar_toggle = Button::from_icon_name("sidebar-show-symbolic");
    sidebar_toggle.set_tooltip_text(Some(&i18n("Toggle Sidebar (F9)")));
    sidebar_toggle.set_action_name(Some("win.toggle-sidebar"));
    sidebar_toggle.update_property(&[gtk4::accessible::Property::Label(&i18n("Toggle Sidebar"))]);
    start_box.append(&sidebar_toggle);

    // Quick Connect — optional (Settings > Interface), hidden until the setting
    // is applied. A plain flat icon like its neighbours.
    let quick_connect_button = Button::from_icon_name("go-next-symbolic");
    quick_connect_button.set_widget_name(super::HEADER_QUICK_CONNECT);
    quick_connect_button.set_tooltip_text(Some(&with_accel(
        &i18n("Quick Connect"),
        "win.quick-connect",
    )));
    quick_connect_button.set_action_name(Some("win.quick-connect"));
    quick_connect_button
        .update_property(&[gtk4::accessible::Property::Label(&i18n("Quick Connect"))]);
    quick_connect_button.add_css_class("header-icon-button");
    quick_connect_button.set_visible(false);
    start_box.append(&quick_connect_button);

    // Search Connections — optional too. Opens the command palette: recent
    // connections on an empty query, fuzzy search as you type. A dialog over
    // the content, so an embedded RDP session is not resized the way showing
    // the sidebar resizes it (issue #606). A server, not a magnifier: the
    // sidebar header next to it already has one, for the sidebar's own filter.
    let search_button = Button::from_icon_name("network-server-symbolic");
    search_button.set_widget_name(super::HEADER_SEARCH);
    search_button.set_tooltip_text(Some(&with_accel(
        &i18n("Search Connections"),
        "win.command-palette",
    )));
    search_button.set_action_name(Some("win.command-palette"));
    search_button.update_property(&[gtk4::accessible::Property::Label(&i18n(
        "Search Connections",
    ))]);
    search_button.add_css_class("header-icon-button");
    search_button.set_visible(false);
    start_box.append(&search_button);

    // The busy spinner sits next to the sidebar toggle, not in the title: the
    // title is hidden on `.narrow` and the whole header bar is hidden when
    // `TabDock` merges it into the tab row, but `start_box` moves with the
    // buttons and stays visible in both cases.
    let busy_spinner = crate::spinner::new();
    busy_spinner.set_visible(false);
    busy_spinner.set_tooltip_text(Some(&i18n("Operation in progress")));
    crate::spinner::set_accessible_label(&busy_spinner, &i18n("Operation in progress"));
    start_box.append(&busy_spinner);

    // === Right side (pack_end) - Secondary actions ===

    // Add menu button (rightmost)
    let menu_button = MenuButton::builder()
        .icon_name("open-menu-symbolic")
        .tooltip_text(i18n("Main Menu (F10)"))
        .build();
    menu_button.update_property(&[gtk4::accessible::Property::Label(&i18n("Main Menu"))]);
    // Mark as primary menu so GTK auto-binds F10 (GNOME HIG: every app has F10
    // for the primary menu).
    menu_button.set_primary(true);

    let menu = create_app_menu();
    menu_button.set_menu_model(Some(&menu));
    end_box.prepend(&menu_button);

    // Settings — standalone quick-access button (also in the primary menu).
    // The user relies on one-click Settings; a menu-only entry was a
    // productivity regression, so the cog is restored to the header.
    let settings_button = Button::from_icon_name("preferences-system-symbolic");
    settings_button.set_tooltip_text(Some(&with_accel(&i18n("Settings"), "win.settings")));
    settings_button.set_action_name(Some("win.settings"));
    settings_button.update_property(&[gtk4::accessible::Property::Label(&i18n("Settings"))]);
    end_box.prepend(&settings_button);

    // Split view — two standalone quick-access buttons instead of one grouped
    // popover. Splitting is a frequent action; a dropdown added a click, so the
    // separate Split Right / Split Down buttons are restored to the header.
    let split_horizontal_button = Button::from_icon_name("object-flip-vertical-symbolic");
    split_horizontal_button.set_tooltip_text(Some(&with_accel(
        &i18n("Split Down"),
        "win.split-horizontal",
    )));
    split_horizontal_button.set_action_name(Some("win.split-horizontal"));
    split_horizontal_button
        .update_property(&[gtk4::accessible::Property::Label(&i18n("Split Down"))]);
    // The two split buttons share a box of their own: the adaptive breakpoints
    // hide the buttons on a phone-width window, and `TabDock` hides this box
    // when the tabs merge into the header row (issue #606). Two different
    // widgets, so neither undoes the other.
    let split_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
    split_box.set_widget_name(super::HEADER_SPLIT_BOX);
    split_box.prepend(&split_horizontal_button);

    let split_vertical_button = Button::from_icon_name("object-flip-horizontal-symbolic");
    split_vertical_button.set_tooltip_text(Some(&with_accel(
        &i18n("Split Right"),
        "win.split-vertical",
    )));
    split_vertical_button.set_action_name(Some("win.split-vertical"));
    split_vertical_button
        .update_property(&[gtk4::accessible::Property::Label(&i18n("Split Right"))]);
    split_box.prepend(&split_vertical_button);
    end_box.prepend(&split_box);

    // Shell button — icon + label in the accent colour, leftmost in the right
    // group. The button is flat and libadwaita's `.accent` sits on its icon and
    // label, which colours their text only: on the button itself it filled the
    // background, which read as a toggle that is on (0.29.2 testing).
    let shell_button = Button::new();
    let shell_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    let shell_icon = gtk4::Image::from_icon_name("utilities-terminal-symbolic");
    shell_icon.set_pixel_size(16);
    let shell_label = Label::new(Some(&i18n("Shell")));
    // Compact mode hides the "Shell" TEXT but keeps the terminal icon (user
    // request, 0.23.5 UI/UX audit p.6): the icon alone must stay reachable on a
    // small window. Collapsed in CSS via `.shell-button-label` so the switch is
    // live with the compact class, not rebuilt.
    shell_label.add_css_class("shell-button-label");
    shell_box.append(&shell_icon);
    shell_box.append(&shell_label);
    shell_button.set_child(Some(&shell_box));
    shell_button.set_tooltip_text(Some(&with_accel(&i18n("Local Shell"), "win.local-shell")));
    shell_button.set_action_name(Some("win.local-shell"));
    shell_button.add_css_class("flat");
    shell_icon.add_css_class("accent");
    shell_label.add_css_class("accent");
    shell_button.update_property(&[gtk4::accessible::Property::Label(&i18n("Open Local Shell"))]);
    end_box.prepend(&shell_button);

    // Broadcast toggle — visible only when the active tab has a split layout.
    // Mirrors keystrokes from the focused panel to all other panels in the split.
    let broadcast_toggle = gtk4::ToggleButton::new();
    let bc_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
    let bc_icon = gtk4::Image::from_icon_name("network-transmit-receive-symbolic");
    bc_icon.set_pixel_size(16);
    let bc_label = Label::new(Some(&i18n("Split Broadcast")));
    bc_label.add_css_class("caption");
    // Collapsed to the icon in the merged header row (style.css).
    bc_label.add_css_class("header-pill-label");
    bc_box.append(&bc_icon);
    bc_box.append(&bc_label);
    broadcast_toggle.set_child(Some(&bc_box));
    broadcast_toggle.set_tooltip_text(Some(&with_accel(
        &i18n("Mirror keystrokes to all split panes"),
        "win.toggle-broadcast",
    )));
    broadcast_toggle.update_property(&[gtk4::accessible::Property::Label(&i18n(
        "Toggle Split Broadcast",
    ))]);
    broadcast_toggle.set_action_name(Some("win.toggle-broadcast"));
    broadcast_toggle.add_css_class("pill");
    broadcast_toggle.set_visible(false);
    end_box.prepend(&broadcast_toggle);

    // Group broadcast toggle (issue #329) — visible only when two or more tabs
    // have been added to the cross-tab broadcast set. Mirrors keystrokes from
    // the active member tab to the other members, each on its own tab. Kept
    // distinct from the split broadcast above: different scope, different action.
    let group_broadcast_toggle = gtk4::ToggleButton::new();
    let gbc_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
    let gbc_icon = gtk4::Image::from_icon_name("network-transmit-receive-symbolic");
    gbc_icon.set_pixel_size(16);
    let gbc_label = Label::new(Some(&i18n("Tab Broadcast")));
    gbc_label.add_css_class("caption");
    // Collapsed to the icon in the merged header row (style.css).
    gbc_label.add_css_class("header-pill-label");
    gbc_box.append(&gbc_icon);
    gbc_box.append(&gbc_label);
    group_broadcast_toggle.set_child(Some(&gbc_box));
    group_broadcast_toggle.set_tooltip_text(Some(&with_accel(
        &i18n("Mirror keystrokes to all tabs in the broadcast group"),
        "win.toggle-group-broadcast",
    )));
    group_broadcast_toggle.update_property(&[gtk4::accessible::Property::Label(&i18n(
        "Toggle Tab Broadcast",
    ))]);
    group_broadcast_toggle.set_action_name(Some("win.toggle-group-broadcast"));
    group_broadcast_toggle.add_css_class("pill");
    group_broadcast_toggle.set_visible(false);
    end_box.prepend(&group_broadcast_toggle);

    // Keyboard passthrough indicator — visible only when passthrough mode is active
    let passthrough_indicator = Button::new();
    let pt_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
    let pt_icon = gtk4::Image::from_icon_name("input-keyboard-symbolic");
    pt_icon.set_pixel_size(16);
    let pt_label = Label::new(Some(&i18n("Passthrough")));
    pt_label.add_css_class("caption");
    // Collapsed to the icon in the merged header row (style.css).
    pt_label.add_css_class("header-pill-label");
    pt_box.append(&pt_icon);
    pt_box.append(&pt_label);
    passthrough_indicator.set_child(Some(&pt_box));
    passthrough_indicator.set_tooltip_text(Some(&i18n(
        "Keyboard passthrough active — click to disable",
    )));
    passthrough_indicator.update_property(&[gtk4::accessible::Property::Label(&i18n(
        "Keyboard passthrough active — click to disable",
    ))]);
    passthrough_indicator.set_action_name(Some("win.toggle-passthrough"));
    passthrough_indicator.add_css_class("warning");
    passthrough_indicator.add_css_class("pill");
    passthrough_indicator.set_visible(false);
    end_box.prepend(&passthrough_indicator);

    // Icon-only header buttons carry `.header-icon-button`, which sizes them to
    // libadwaita's native 32px (28px on macOS, and 28px under deliberate
    // compact). Buttons with a text label (Shell, Broadcast, Passthrough)
    // already exceed it via their content. The sidebar header uses the same
    // class, so both bars come out the same height.
    //
    // The floor is CSS, not a Rust `set_size_request`: a size request is a hard
    // floor CSS cannot cross, which left the compact header-bar rules dead on
    // Linux (the header kept its full height). As a CSS min-size the floor still
    // holds everywhere, but `window.compact-manual .header-icon-button` can
    // lower it to 28px when the user deliberately asks for compact density
    // (app.rs::set_window_compact). A 44px floor here (the HIG touch tap-target)
    // made the headerbar taller than every other GNOME app on a pointer session
    // — see issue #369.
    for button in [
        &sidebar_toggle,
        &settings_button,
        &split_horizontal_button,
        &split_vertical_button,
    ] {
        button.add_css_class("header-icon-button");
    }
    menu_button.add_css_class("header-icon-button");

    (
        header_bar,
        busy_spinner,
        passthrough_indicator,
        broadcast_toggle,
        group_broadcast_toggle,
        menu_button,
        title,
    )
}

/// Creates the application menu
///
/// Menu sections:
/// 1. Connections: New Connection, New Connection (Advanced), New Group, Quick Connect, Local Shell
/// 2. Tools (submenu): Snippets, Clusters, Workspaces, Templates, Variables, and a
///    section with Password Generator, Wake On LAN, SSH Tunnels
/// 3. Sessions (submenu): Active Sessions, History, Statistics, Recordings
/// 4. File: Import, Export, Copy, Paste
/// 5. App: Settings, Fullscreen, Passthrough, Keyboard Shortcuts, Help, About (no Quit: HIG, see Ctrl+Q)
#[must_use]
pub fn create_app_menu() -> gio::Menu {
    let menu = gio::Menu::new();

    // Connections section — primary actions (always top-level for quick access)
    let conn_section = gio::Menu::new();
    conn_section.append(Some(&i18n("New Connection")), Some("win.new-connection"));
    conn_section.append(
        Some(&i18n("New Connection (Advanced)…")),
        Some("win.new-connection-advanced"),
    );
    conn_section.append_item(&crate::vault_ops::vault_entry_menu_item());
    conn_section.append(Some(&i18n("New Group")), Some("win.new-group"));
    // "Select Connections" (multi-select mode) acts on the connection list, so
    // it lives in the sidebar's secondary menu, not here.
    conn_section.append(Some(&i18n("Quick Connect…")), Some("win.quick-connect"));
    conn_section.append(Some(&i18n("Local Shell")), Some("win.local-shell"));
    menu.append_section(None, &conn_section);

    // Tools submenu — managers grouped together to reduce top-level height.
    //
    // Everything here opens a manager: it acts on stored data, so it is safe to
    // reach from a menu whatever has focus. Actions that act on the *current*
    // focus or selection are deliberately not listed, even where that makes a
    // frequent action harder to reach — `win.execute-snippet` (the snippet
    // picker) and `win.wake-on-lan` both resolve their target at activation time,
    // and an app menu hanging off the main window is the one place where that
    // target is not what the user is looking at. See the comments at their
    // registrations in `window/snippet_actions.rs` and `window/edit_actions.rs`
    // before adding either here.
    let tools_submenu = gio::Menu::new();
    tools_submenu.append(Some(&i18n("Snippets")), Some("win.manage-snippets"));
    tools_submenu.append(Some(&i18n("Clusters")), Some("win.manage-clusters"));
    tools_submenu.append(Some(&i18n("Workspaces")), Some("win.manage-workspaces"));
    tools_submenu.append(Some(&i18n("Templates")), Some("win.manage-templates"));
    tools_submenu.append(Some(&i18n("Variables")), Some("win.manage-variables"));
    tools_submenu.append(Some(&i18n("Scripts")), Some("win.manage-scripts"));

    let tools_section_sep = gio::Menu::new();
    tools_section_sep.append(Some(&i18n("Send Command")), Some("win.send-command"));
    tools_section_sep.append(
        Some(&i18n("Password Generator")),
        Some("win.password-generator"),
    );
    tools_section_sep.append(Some(&i18n("Wake-on-LAN…")), Some("win.wake-on-lan-dialog"));
    tools_section_sep.append(Some(&i18n("Network Scan")), Some("win.network-scan"));
    tools_section_sep.append(Some(&i18n("SSH Tunnels")), Some("win.ssh-tunnels"));
    tools_submenu.append_section(None, &tools_section_sep);

    let tools_section = gio::Menu::new();
    tools_section.append_submenu(Some(&i18n("Tools")), &tools_submenu);
    menu.append_section(None, &tools_section);

    // Sessions submenu — monitoring and history
    let sessions_submenu = gio::Menu::new();
    sessions_submenu.append(
        Some(&i18n("Join Shared Session…")),
        Some("win.join-shared-session"),
    );
    sessions_submenu.append(Some(&i18n("Active Sessions")), Some("win.show-sessions"));
    sessions_submenu.append(Some(&i18n("Connection History")), Some("win.show-history"));
    sessions_submenu.append(Some(&i18n("Statistics")), Some("win.show-statistics"));
    sessions_submenu.append(Some(&i18n("Recordings")), Some("win.manage-recordings"));
    sessions_submenu.append(Some(&i18n("Session Logs")), Some("win.show-logs"));

    let sessions_section = gio::Menu::new();
    sessions_section.append_submenu(Some(&i18n("Sessions")), &sessions_submenu);
    menu.append_section(None, &sessions_section);

    // File section (import/export + clipboard)
    let file_section = gio::Menu::new();
    file_section.append(Some(&i18n("Import Connections…")), Some("win.import"));
    file_section.append(Some(&i18n("Export Connections…")), Some("win.export"));
    file_section.append(Some(&i18n("Copy Connection")), Some("win.copy-connection"));
    file_section.append(
        Some(&i18n("Paste Connection")),
        Some("win.paste-connection"),
    );
    menu.append_section(None, &file_section);

    // Settings section (separated from app meta per GNOME HIG)
    let settings_section = gio::Menu::new();
    settings_section.append(Some(&i18n("Settings")), Some("win.settings"));
    // External CLI components menu — visible where managed installs are
    // available: a confined sandbox (snap or Flatpak) or native Linux.
    // The action is always registered but does nothing elsewhere.
    if rustconn_core::can_install_here() {
        settings_section.append(Some(&i18n("Components")), Some("win.flatpak-components"));
    }
    menu.append_section(None, &settings_section);

    // App meta section (GNOME HIG: Fullscreen, Passthrough, Shortcuts, Help, About; no Quit)
    let app_section = gio::Menu::new();
    app_section.append(Some(&i18n("Fullscreen")), Some("win.toggle-fullscreen"));
    app_section.append(Some(&i18n("Compact Interface")), Some("win.toggle-compact"));
    app_section.append(
        Some(&i18n("Keyboard Passthrough")),
        Some("win.toggle-passthrough"),
    );
    app_section.append(Some(&i18n("Keyboard Shortcuts")), Some("app.shortcuts"));
    app_section.append(Some(&i18n("Help")), Some("app.help"));
    app_section.append(Some(&i18n("About RustConn")), Some("app.about"));
    // Listed only while App Lock is set up, which is when the action is enabled.
    let lock_item = gio::MenuItem::new(Some(&i18n("Lock RustConn")), Some("app.lock"));
    lock_item.set_attribute_value("hidden-when", Some(&"action-disabled".to_variant()));
    // A section of its own, set apart from Help and About; while the item is
    // hidden the section is empty and GTK draws no separator for it.
    let lock_section = gio::Menu::new();
    lock_section.append_item(&lock_item);
    menu.append_section(None, &app_section);
    menu.append_section(None, &lock_section);

    menu
}
