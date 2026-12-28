//! Settings dialog using libadwaita PreferencesDialog
//!
//! This module contains the settings dialog using modern Adwaita components
//! for a native GNOME look and feel.
//!
//! Migrated to `PreferencesDialog` (libadwaita 1.5+) from deprecated `PreferencesWindow`.

mod clients_tab;
pub mod cloud_sync_tab;
mod keybindings_tab;
mod logging_tab;
mod monitoring_tab;
mod network_tab;
mod search_hints;
pub mod secrets_tab;
mod ssh_agent_tab;
mod terminal_tab;
mod ui_tab;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
pub use clients_tab::*;
pub use cloud_sync_tab::*;
use gtk4::prelude::*;
use gtk4::{Box as GtkBox, Button, DropDown, Entry, Label, SpinButton};
pub use keybindings_tab::*;
use libadwaita as adw;
pub use logging_tab::*;
pub use monitoring_tab::*;
use rustconn_core::config::AppSettings;
use rustconn_core::models::{Connection, ConnectionGroup};
use rustconn_core::ssh_agent::SshAgentManager;
pub use secrets_tab::*;
pub use ssh_agent_tab::*;
pub use terminal_tab::*;
pub use ui_tab::*;

use crate::dialogs::widgets::highlight_fields;
use crate::i18n::{i18n, i18n_f};

/// Callback type for settings save
pub type SettingsCallback = Option<Rc<dyn Fn(AppSettings)>>;

/// Moves all `PreferencesGroup` children from `source` page to `target` page.
fn move_groups(source: &adw::PreferencesPage, target: &adw::PreferencesPage) {
    // PreferencesPage stores groups inside an internal GtkBox/ListBox.
    // We walk the widget tree to find PreferencesGroup children.
    let mut groups: Vec<adw::PreferencesGroup> = Vec::new();
    let mut child = source.first_child();
    while let Some(widget) = child {
        collect_groups(&widget, &mut groups);
        child = widget.next_sibling();
    }
    for group in groups {
        source.remove(&group);
        target.add(&group);
    }
}

/// Recursively collects `PreferencesGroup` widgets from a widget tree.
fn collect_groups(widget: &gtk4::Widget, groups: &mut Vec<adw::PreferencesGroup>) {
    if let Some(group) = widget.downcast_ref::<adw::PreferencesGroup>() {
        groups.push(group.clone());
        return;
    }
    let mut child = widget.first_child();
    while let Some(w) = child {
        collect_groups(&w, groups);
        child = w.next_sibling();
    }
}

/// Carries the Media Codecs switch into the connection settings saved on close.
///
/// That switch persists itself the moment it flips (the OpenH264 licence needs
/// the choice to stick even if the dialog is never closed cleanly), so the
/// snapshot taken when the dialog opened holds a stale value. Saving it back
/// would silently re-enable a codec the user turned off.
fn with_live_openh264(
    mut connection: rustconn_core::config::ConnectionSettings,
    persisted: Option<bool>,
) -> rustconn_core::config::ConnectionSettings {
    if let Some(enabled) = persisted {
        connection.use_openh264 = enabled;
    }
    connection
}

/// Main settings dialog using AdwPreferencesDialog (libadwaita 1.5+)
#[expect(dead_code, reason = "Fields kept for GTK widget lifecycle")]
pub struct SettingsDialog {
    dialog: adw::PreferencesDialog,
    // Terminal settings
    font_family_button: gtk4::FontDialogButton,
    font_size_spin: adw::SpinRow,
    scrollback_spin: adw::SpinRow,
    color_theme_dropdown: adw::ComboRow,
    cursor_shape_buttons: GtkBox,
    cursor_blink_buttons: GtkBox,
    scroll_on_output_check: adw::SwitchRow,
    scroll_on_keystroke_check: adw::SwitchRow,
    allow_hyperlinks_check: adw::SwitchRow,
    mouse_autohide_check: adw::SwitchRow,
    audible_bell_check: adw::SwitchRow,
    sftp_use_mc_check: adw::SwitchRow,
    copy_on_select_check: adw::SwitchRow,
    allow_osc52_clipboard_check: adw::SwitchRow,
    right_click_pastes_check: adw::SwitchRow,
    right_click_menu_when_captured_check: adw::SwitchRow,
    disable_app_mouse_capture_check: adw::SwitchRow,
    wheel_pages_on_alt_screen_check: adw::SwitchRow,
    show_scrollbar_check: adw::SwitchRow,
    local_shell_command_entry: Entry,
    close_on_clean_exit_check: adw::SwitchRow,
    option_is_meta_check: adw::SwitchRow,
    keep_history_on_reconnect_check: adw::SwitchRow,
    confirm_multiline_paste_check: adw::SwitchRow,
    builtin_compose_check: adw::SwitchRow,
    // Logging settings
    logging_enabled_row: adw::SwitchRow,
    log_dir_entry: Entry,
    retention_spin: SpinButton,
    log_activity_check: adw::SwitchRow,
    log_input_check: adw::SwitchRow,
    log_output_check: adw::SwitchRow,
    log_timestamps_check: adw::SwitchRow,
    // Secret settings - now using SecretsPageWidgets struct
    secrets_widgets: SecretsPageWidgets,
    // UI settings
    color_scheme_box: GtkBox,
    language_dropdown: adw::ComboRow,
    remember_geometry: adw::SwitchRow,
    enable_tray_icon: adw::ExpanderRow,
    minimize_to_tray: adw::SwitchRow,
    // Session restore settings
    session_restore_enabled: adw::SwitchRow,
    prompt_on_restore: adw::SwitchRow,
    max_age_row: adw::SpinRow,
    // Startup action
    startup_action_dropdown: adw::ComboRow,
    // Sidebar width setting
    sidebar_width_row: adw::SpinRow,
    /// Opt-in drag-to-resize sidebar toggle (issue #3)
    sidebar_drag_resize: adw::SwitchRow,
    // Compact interface toggle
    compact_ui: adw::SwitchRow,
    reveal_toolbar_on_hover: adw::SwitchRow,
    session_toolbar_handle_position: adw::ComboRow,
    // Send terminal control shortcuts to the session toggle (focus-based suspend)
    terminal_passthrough_ctrl: adw::SwitchRow,
    // Remember keyboard passthrough state across restarts (issue #274)
    keyboard_passthrough: adw::SwitchRow,
    // Auto-capture shortcuts for remote desktop sessions
    remote_desktop_auto_capture_shortcuts: adw::SwitchRow,
    // Connection name in the window title (issue #211) and group path in the
    // header subtitle — named fields so the pair cannot be swapped.
    window_title_rows: ui_tab::WindowTitleRows,
    // Show Welcome tab on startup (issue #232)
    show_welcome_switch: adw::SwitchRow,
    // Always open a new session on a sidebar double-click (issue #242)
    double_click_opens_new_session: adw::SwitchRow,
    // Auto-hide the sidebar when a session opens (issue #401)
    auto_hide_sidebar_on_connect: adw::SwitchRow,
    // "Open Browser via Tunnel" target: embedded vs external browser
    open_tunnelled_browser_in_embedded: adw::SwitchRow,
    // "Open Browser via Tunnel" start page (issue: tunnelled browser start URL)
    tunnel_start_url_row: adw::EntryRow,
    // Presets dropdown for the tunnel start page (fills the entry)
    tunnel_start_preset: DropDown,
    // External browser command for the tunnelled browser (empty = auto-detect)
    tunnel_browser_command_row: adw::EntryRow,
    // Show connection name header on split-view panes (issue #277)
    show_split_pane_labels: adw::SwitchRow,
    // Hide the hover-reveal corner controls on split panes (issue #374)
    hide_split_pane_hover_controls: adw::SwitchRow,
    // Show "Close to the Left"/"Close to the Right" in the tab menu (opt-in)
    show_directional_tab_close: adw::SwitchRow,
    // Ask before closing a tab whose session is connected (issue #505)
    confirm_close_connected_tab: adw::SwitchRow,
    // GSK renderer preference; applies from the next start (issue #274)
    renderer_row: adw::ComboRow,
    // Sidebar row vertical spacing slider (issue #379)
    sidebar_row_margin_row: adw::SpinRow,
    // Sidebar text size dropdown (issue #379)
    sidebar_font_size_row: adw::ComboRow,
    // SSH Agent settings
    ssh_agent_status_label: Label,
    ssh_agent_socket_label: Label,
    ssh_agent_start_button: Button,
    ssh_agent_keys_list: KeyRowList,
    ssh_agent_add_key_button: Button,
    ssh_agent_refresh_button: Button,
    ssh_agent_available_keys_list: KeyRowList,
    ssh_agent_custom_socket_entry: adw::EntryRow,
    ssh_agent_manager: Rc<RefCell<SshAgentManager>>,
    // Monitoring settings
    monitoring_widgets: MonitoringPageWidgets,
    // Keybinding settings
    keybindings_overrides: Rc<RefCell<rustconn_core::config::keybindings::KeybindingSettings>>,
    keybindings_accel_labels: keybindings_tab::AccelLabels,
    keybindings_keep_row: adw::SwitchRow,
    keybindings_page: adw::PreferencesPage,
    // Global highlight rules
    highlight_rules_list: HighlightRulesList,
    highlight_rules: Rc<RefCell<Vec<rustconn_core::models::HighlightRule>>>,
    highlight_builtin_row: adw::SwitchRow,
    // Global network settings (outermost bastion tier)
    network_widgets: network_tab::NetworkPageWidgets,
    // Cloud Sync settings
    cloud_sync_widgets: CloudSyncPageWidgets,
    // Current settings
    settings: Rc<RefCell<AppSettings>>,
    // Flag: restore was performed — skip save on close to avoid overwriting
    was_restored: Rc<Cell<bool>>,
    // Connections list for startup action dropdown
    connections: Rc<RefCell<Vec<Connection>>>,
    // Groups, so the global jump-host picker can name each entry's group
    groups: Rc<RefCell<Vec<ConnectionGroup>>>,
    // Callback
    on_save: SettingsCallback,
}

impl SettingsDialog {
    /// Creates a new settings dialog using AdwPreferencesDialog
    #[must_use]
    pub fn new(_parent: Option<&gtk4::Window>) -> Self {
        // Timing instrumentation: the dialog builds ~6 pages synchronously,
        // and users report slow opening — keep per-page timings at debug
        // level so a `RUST_LOG=debug` run shows where the time goes.
        let build_started = std::time::Instant::now();
        let mut last_mark = build_started;
        let mut mark = move |section: &str| {
            let now = std::time::Instant::now();
            tracing::debug!(
                section,
                elapsed_ms = last_mark.elapsed().as_millis() as u64,
                "settings dialog build section"
            );
            last_mark = now;
        };
        // adw::PreferencesDialog always shows tabs in the header bar. On macOS
        // with 1.1em font scaling the 7 labels would need ~1000px to display
        // fully. Instead use a narrower width (600px) which triggers the
        // ViewSwitcher's narrow (icon-only) mode — more compact and closer to
        // macOS native sheet proportions.
        #[cfg(target_os = "macos")]
        let width = 600;
        #[cfg(not(target_os = "macos"))]
        let width = 800;

        let dialog = adw::PreferencesDialog::builder()
            .title(i18n("Settings"))
            .search_enabled(true)
            .content_width(width)
            .build();

        // Create all pages
        let (
            terminal_page,
            font_family_button,
            font_size_spin,
            scrollback_spin,
            color_theme_dropdown,
            cursor_shape_buttons,
            cursor_blink_buttons,
            scroll_on_output_check,
            scroll_on_keystroke_check,
            allow_hyperlinks_check,
            mouse_autohide_check,
            audible_bell_check,
            sftp_use_mc_check,
            copy_on_select_check,
            allow_osc52_clipboard_check,
            right_click_pastes_check,
            right_click_menu_when_captured_check,
            disable_app_mouse_capture_check,
            wheel_pages_on_alt_screen_check,
            show_scrollbar_check,
            local_shell_command_entry,
            close_on_clean_exit_check,
            option_is_meta_check,
            keep_history_on_reconnect_check,
            confirm_multiline_paste_check,
            builtin_compose_check,
        ) = create_terminal_page();
        mark("terminal_page");

        let (
            _logging_page,
            logging_enabled_row,
            log_dir_entry,
            retention_spin,
            log_activity_check,
            log_input_check,
            log_output_check,
            log_timestamps_check,
        ) = create_logging_page();
        mark("logging_page");

        let secrets_widgets = create_secrets_page();
        mark("secrets_page");

        let (
            ui_page,
            color_scheme_box,
            language_dropdown,
            remember_geometry,
            enable_tray_icon,
            minimize_to_tray,
            session_restore_enabled,
            prompt_on_restore,
            max_age_row,
            startup_action_dropdown,
            sidebar_width_row,
            sidebar_drag_resize,
            compact_ui,
            terminal_passthrough_ctrl,
            keyboard_passthrough,
            remote_desktop_auto_capture_shortcuts,
            window_title_rows,
            show_welcome_switch,
            double_click_opens_new_session,
            auto_hide_sidebar_on_connect,
            show_split_pane_labels,
            hide_split_pane_hover_controls,
            show_directional_tab_close,
            confirm_close_connected_tab,
            reveal_toolbar_on_hover,
            session_toolbar_handle_position,
            open_tunnelled_browser_in_embedded,
            tunnel_start_url_row,
            tunnel_start_preset,
            tunnel_browser_command_row,
            renderer_row,
            sidebar_row_margin_row,
            sidebar_font_size_row,
        ) = create_ui_page();
        mark("ui_page");

        let (
            ssh_agent_page,
            ssh_agent_status_label,
            ssh_agent_socket_label,
            ssh_agent_start_button,
            ssh_agent_keys_list,
            ssh_agent_add_key_button,
            ssh_agent_refresh_button,
            ssh_agent_available_keys_list,
            ssh_agent_custom_socket_entry,
        ) = create_ssh_agent_page();
        mark("ssh_agent_page");

        let clients_page = create_clients_page();
        mark("clients_page");

        let (
            keybindings_page,
            keybindings_overrides,
            keybindings_accel_labels,
            keybindings_keep_row,
        ) = create_keybindings_page(&[
            &terminal_passthrough_ctrl,
            &keyboard_passthrough,
            &remote_desktop_auto_capture_shortcuts,
        ]);
        mark("keybindings_page");

        let monitoring_widgets = MonitoringPageWidgets::new();
        mark("monitoring_page");

        // === GNOME HIG: 5 combined pages ===
        //
        // 1. Terminal    = Terminal + Logging
        // 2. Interface   = UI + Keybindings
        // 3. Secrets     = Secrets + App Lock
        // 4. Connection  = Network + SSH Agent + Clients
        // 5. Monitoring  = Monitoring + Activity Monitor

        // 1. Terminal page already has terminal groups; add logging. D6-08: the
        // "Persist logs" switch is a visible row of the group, not hidden inside
        // an expander; the rows below it are insensitive while it is off.
        let logging_group = adw::PreferencesGroup::builder()
            .title(i18n("Session Logging"))
            .description(i18n("Configure session log persistence and content"))
            .build();

        logging_group.add(&logging_enabled_row);

        let log_dir_action_row = adw::ActionRow::builder().title(i18n("Directory")).build();
        log_dir_action_row.add_suffix(&log_dir_entry);
        log_dir_action_row.set_activatable_widget(Some(&log_dir_entry));
        logging_group.add(&log_dir_action_row);

        let retention_action_row = adw::ActionRow::builder()
            .title(i18n("Retention"))
            .subtitle(i18n("Days to keep logs"))
            .build();
        retention_action_row.add_suffix(&retention_spin);
        retention_action_row.set_activatable_widget(Some(&retention_spin));
        logging_group.add(&retention_action_row);

        logging_group.add(&log_activity_check);
        logging_group.add(&log_input_check);
        logging_group.add(&log_output_check);
        logging_group.add(&log_timestamps_check);

        terminal_page.add(&logging_group);

        // Add global highlight rules group to terminal page. One ExpanderRow
        // per rule directly in the group's boxed list — no nested
        // ScrolledWindow (scrolling inside a scrollable preferences page is
        // a GNOME HIG anti-pattern); the page itself scrolls.
        let hl_group = adw::PreferencesGroup::builder()
            .title(i18n("Highlight Rules"))
            .description(i18n("Global regex-based text highlighting rules"))
            .build();

        let add_hl_button = Button::builder()
            .label(i18n("Add Rule"))
            .valign(gtk4::Align::Center)
            .build();
        hl_group.set_header_suffix(Some(&add_hl_button));

        // Toggle for the built-in ERROR/WARNING/CRITICAL/FATAL rules. On by
        // default; turning it off stops the automatic coloured underline a user
        // never configured (issue #343). Phrased positively for the user, stored
        // inverted as `highlight_builtin_defaults_disabled`.
        let highlight_builtin_row = adw::SwitchRow::builder()
            .title(i18n("Highlight ERROR, WARNING, CRITICAL and FATAL"))
            .subtitle(i18n(
                "Built-in rules that colour common log levels. Turn off to use only your own rules.",
            ))
            .active(true)
            .build();
        hl_group.add(&highlight_builtin_row);

        // The rules live in their own group below, so libadwaita spaces the
        // two boxed lists apart (no manual margin) and rows use group.add/remove.
        terminal_page.add(&hl_group);
        let highlight_rules_list = HighlightRulesList::new();
        terminal_page.add(highlight_rules_list.group());

        let highlight_rules: Rc<RefCell<Vec<rustconn_core::models::HighlightRule>>> =
            Rc::new(RefCell::new(Vec::new()));

        // Wire up add highlight rule button for settings
        {
            let list_clone = highlight_rules_list.clone();
            let rules_clone = highlight_rules.clone();
            add_hl_button.connect_clicked(move |_| {
                let new_rule =
                    rustconn_core::models::HighlightRule::new(String::new(), String::new());
                rules_clone.borrow_mut().push(new_rule.clone());

                let row = build_highlight_rule_row(&new_rule, &list_clone, &rules_clone);
                list_clone.add(&row);
                row.set_expanded(true);
            });
        }

        // Maintenance: backup, restore and the debug-log shortcut. Every entry
        // is an `AdwActionRow`, because `AdwPreferencesDialog` search matches
        // only row titles and subtitles (not group titles or loose widgets).
        // Placed above the Keyboard Shortcuts groups, not after ~60 rows of them.
        let maintenance_group = adw::PreferencesGroup::builder()
            .title(i18n("Maintenance"))
            .build();
        let make_maintenance_row = |title: String, subtitle: String| {
            let row = adw::ActionRow::builder()
                .title(title)
                .subtitle(subtitle)
                .activatable(true)
                .build();
            row.add_suffix(&gtk4::Image::from_icon_name("go-next-symbolic"));
            row
        };
        let backup_row = make_maintenance_row(
            i18n("Backup Settings…"),
            i18n("Save all configuration files to a ZIP archive"),
        );
        let restore_row = make_maintenance_row(
            i18n("Restore Settings…"),
            i18n("Load configuration from a ZIP archive (restart required)"),
        );
        // Not a setting: only activates `app.debug-log`, which shows the command
        // that starts RustConn with a debug log (it cannot switch logging on live).
        let debug_log_row = make_maintenance_row(
            i18n("Debug Logging"),
            i18n("Shows a command that enables debug logging after a restart"),
        );
        debug_log_row.set_action_name(Some("app.debug-log"));
        maintenance_group.add(&backup_row);
        maintenance_group.add(&restore_row);
        maintenance_group.add(&debug_log_row);
        ui_page.add(&maintenance_group);

        // 2. UI page already has UI groups; add keybinding groups
        move_groups(&keybindings_page, &ui_page);

        // 3. Secrets page already has secrets groups; add App Lock. App Lock
        // saves itself, so it has no part in the save below. The SSH Agent
        // groups live on the Connection page (D6-11).
        secrets_widgets
            .page
            .add(&crate::dialogs::app_lock::settings_group());

        // 4. Connection page — network defaults, then clients
        let connection_page = adw::PreferencesPage::builder()
            .title(i18n("Connection"))
            .icon_name("network-server-symbolic")
            .build();
        let network_widgets = network_tab::create_network_group();
        connection_page.add(&network_widgets.group);
        // D6-06: "SFTP via mc" belongs with connections, not terminal behaviour.
        let file_transfer_group = adw::PreferencesGroup::builder()
            .title(i18n("File transfer"))
            .build();
        file_transfer_group.add(&sftp_use_mc_check);
        connection_page.add(&file_transfer_group);
        // D6-07: tunnelled-browser rows concern SSH tunnels, not the sidebar.
        let tunnelled_browser_group = adw::PreferencesGroup::builder()
            .title(i18n("Tunnelled browser"))
            .build();
        tunnelled_browser_group.add(&open_tunnelled_browser_in_embedded);
        tunnelled_browser_group.add(&tunnel_start_url_row);
        tunnelled_browser_group.add(&tunnel_browser_command_row);
        connection_page.add(&tunnelled_browser_group);
        // D6-11: the SSH agent socket and keys serve SSH connections (terminal,
        // SFTP, tunnels, CLI) and follow the same connection -> group -> global
        // chain as Network, so they sit here and not with the password stores.
        move_groups(&ssh_agent_page, &connection_page);
        move_groups(&clients_page, &connection_page);

        // 5. Monitoring as its own page
        // (monitoring_widgets.page already has the correct title/icon)

        // Add all 5 combined pages + Cloud Sync
        dialog.add(&terminal_page);
        dialog.add(&ui_page);
        dialog.add(&secrets_widgets.page);
        dialog.add(&connection_page);
        dialog.add(&monitoring_widgets.page);

        // 6. Cloud Sync page
        let cloud_sync_widgets = create_cloud_sync_page();
        dialog.add(&cloud_sync_widgets.page);
        mark("cloud_sync_page");

        // Initialize settings
        let settings: Rc<RefCell<AppSettings>> = Rc::new(RefCell::new(AppSettings::default()));

        // Initialize SSH Agent manager from environment
        let ssh_agent_manager = Rc::new(RefCell::new(SshAgentManager::from_env()));

        // Backup handler
        let dialog_weak = dialog.downgrade();
        backup_row.connect_activated(move |_| {
            let Some(dlg) = dialog_weak.upgrade() else {
                return;
            };
            let Some(root) = dlg.root() else { return };
            let Some(win) = root.downcast_ref::<gtk4::Window>() else {
                return;
            };
            let file_dialog = gtk4::FileDialog::builder()
                .title(i18n("Save Backup"))
                .initial_name("rustconn-backup.zip")
                .build();
            let filter = gtk4::FileFilter::new();
            filter.add_pattern("*.zip");
            filter.set_name(Some(&i18n("ZIP archives")));
            let filters = gtk4::gio::ListStore::new::<gtk4::FileFilter>();
            filters.append(&filter);
            file_dialog.set_filters(Some(&filters));

            let win_clone = win.clone();
            file_dialog.save(Some(win), None::<&gtk4::gio::Cancellable>, move |result| {
                let Ok(file) = result else { return };
                let Some(path) = file.path() else { return };
                match rustconn_core::config::ConfigManager::new() {
                    Ok(mgr) => match mgr.backup_to_archive(&path) {
                        Ok(count) => {
                            let msg = crate::i18n::i18n_f(
                                "Backup saved ({} files)",
                                &[&count.to_string()],
                            );
                            crate::toast::show_toast_on_window(
                                &win_clone,
                                &msg,
                                crate::toast::ToastType::Success,
                            );
                        }
                        Err(e) => {
                            tracing::error!(?e, "Settings backup failed");
                            crate::alert::show_error(
                                &win_clone,
                                &crate::i18n::i18n("Backup failed"),
                                &e.to_string(),
                            );
                        }
                    },
                    Err(e) => {
                        tracing::error!(?e, "Cannot create ConfigManager for backup");
                        crate::alert::show_error(
                            &win_clone,
                            &crate::i18n::i18n("Backup failed"),
                            &crate::i18n::i18n_f(
                                "Cannot access the configuration directory: {}",
                                &[&e.to_string()],
                            ),
                        );
                    }
                }
            });
        });

        // Restore handler
        let dialog_weak = dialog.downgrade();
        let settings_for_restore = settings.clone();
        let was_restored: Rc<Cell<bool>> = Rc::new(Cell::new(false));
        let was_restored_for_restore = was_restored.clone();
        restore_row.connect_activated(move |_| {
            let Some(dlg) = dialog_weak.upgrade() else {
                return;
            };
            let Some(root) = dlg.root() else { return };
            let Some(win) = root.downcast_ref::<gtk4::Window>() else {
                return;
            };
            let file_dialog = gtk4::FileDialog::builder()
                .title(i18n("Open Backup"))
                .build();
            let filter = gtk4::FileFilter::new();
            filter.add_pattern("*.zip");
            filter.set_name(Some(&i18n("ZIP archives")));
            let filters = gtk4::gio::ListStore::new::<gtk4::FileFilter>();
            filters.append(&filter);
            file_dialog.set_filters(Some(&filters));

            let win_clone = win.clone();
            let settings_for_restore = settings_for_restore.clone();
            let was_restored_clone = was_restored_for_restore.clone();
            file_dialog.open(Some(win), None::<&gtk4::gio::Cancellable>, move |result| {
                let Ok(file) = result else { return };
                let Some(path) = file.path() else { return };

                // Confirm before overwriting
                let confirm = adw::AlertDialog::new(
                    Some(&crate::i18n::i18n("Restore Settings?")),
                    Some(&crate::i18n::i18n(
                        "This will overwrite current settings. A restart is required to apply changes.",
                    )),
                );
                confirm.add_response("cancel", &crate::i18n::i18n("Cancel"));
                confirm.add_response("restore", &crate::i18n::i18n("Restore"));
                confirm.set_response_appearance("restore", adw::ResponseAppearance::Destructive);
                confirm.set_default_response(Some("cancel"));
                confirm.set_close_response("cancel");

                let win_inner = win_clone.clone();
                let path_clone = path.clone();
                let settings_for_restore_inner = settings_for_restore.clone();
                let was_restored_inner = was_restored_clone.clone();
                confirm.connect_response(None, move |_, response| {
                    if response != "restore" {
                        return;
                    }
                    match rustconn_core::config::ConfigManager::new() {
                        Ok(mgr) => match mgr.restore_from_archive(&path_clone) {
                            Ok(count) => {
                                // Reload settings from disk so the in-memory state
                                // reflects the restored config.toml (including
                                // global_variables). Without this, closing the dialog
                                // would overwrite the restored file with stale data.
                                let mut asks_for_password = false;
                                match mgr.load_settings() {
                                    Ok(restored) => {
                                        *settings_for_restore_inner.borrow_mut() = restored;
                                    }
                                    Err(rustconn_core::error::ConfigError::Locked(_)) => {
                                        asks_for_password = true;
                                    }
                                    Err(e) => {
                                        tracing::warn!(
                                            error = %e,
                                            "Restored files but failed to reload settings"
                                        );
                                        crate::toast::show_toast_on_window(
                                            &win_inner,
                                            &crate::i18n::i18n(
                                                "The files were restored, but the settings could not be reloaded. Restart RustConn to apply them.",
                                            ),
                                            crate::toast::ToastType::Warning,
                                        );
                                    }
                                }
                                // Mark as restored so the close handler skips saving
                                // (UI widgets still show pre-restore values and would
                                // overwrite the restored config.toml).
                                was_restored_inner.set(true);

                                // "Restart required" is persistent state, not a
                                // transient result — a toast would vanish before
                                // the user reads it (GNOME HIG: toast vs dialog).
                                let count = count.to_string();
                                let body = if asks_for_password {
                                    crate::i18n::i18n_f(
                                        "Restored {} files. They are encrypted: restart RustConn and enter the App Lock password that was set when the backup was made.",
                                        &[&count],
                                    )
                                } else {
                                    crate::i18n::i18n_f(
                                        "Restored {} files. Restart RustConn to apply the restored settings.",
                                        &[&count],
                                    )
                                };
                                let done = adw::AlertDialog::new(
                                    Some(&crate::i18n::i18n("Settings Restored")),
                                    Some(&body),
                                );
                                done.add_response("later", &crate::i18n::i18n("Restart Later"));
                                done.add_response("quit", &crate::i18n::i18n("Quit Now"));
                                done.set_response_appearance(
                                    "quit",
                                    adw::ResponseAppearance::Suggested,
                                );
                                done.set_default_response(Some("later"));
                                done.set_close_response("later");
                                let win_for_quit = win_inner.clone();
                                done.connect_response(Some("quit"), move |_, _| {
                                    let _ = gtk4::prelude::WidgetExt::activate_action(
                                        &win_for_quit,
                                        "app.quit",
                                        None,
                                    );
                                });
                                done.present(Some(win_inner.upcast_ref::<gtk4::Widget>()));
                            }
                            Err(e) => {
                                tracing::error!(?e, "Settings restore failed");
                                crate::alert::show_error(
                                    &win_inner,
                                    &crate::i18n::i18n("Restore failed"),
                                    &e.to_string(),
                                );
                            }
                        },
                        Err(e) => {
                            tracing::error!(?e, "Cannot create ConfigManager for restore");
                            crate::alert::show_error(
                                &win_inner,
                                &crate::i18n::i18n("Restore failed"),
                                &crate::i18n::i18n_f(
                                    "Cannot access the configuration directory: {}",
                                    &[&e.to_string()],
                                ),
                            );
                        }
                    }
                });

                let widget = win_clone.upcast_ref::<gtk4::Widget>();
                confirm.present(Some(widget));
            });
        });

        tracing::debug!(
            total_ms = build_started.elapsed().as_millis() as u64,
            "settings dialog built"
        );

        Self {
            dialog,
            font_family_button,
            font_size_spin,
            scrollback_spin,
            color_theme_dropdown,
            cursor_shape_buttons,
            cursor_blink_buttons,
            scroll_on_output_check,
            scroll_on_keystroke_check,
            allow_hyperlinks_check,
            mouse_autohide_check,
            audible_bell_check,
            sftp_use_mc_check,
            copy_on_select_check,
            allow_osc52_clipboard_check,
            right_click_pastes_check,
            right_click_menu_when_captured_check,
            disable_app_mouse_capture_check,
            wheel_pages_on_alt_screen_check,
            show_scrollbar_check,
            local_shell_command_entry,
            close_on_clean_exit_check,
            option_is_meta_check,
            keep_history_on_reconnect_check,
            confirm_multiline_paste_check,
            builtin_compose_check,
            logging_enabled_row,
            log_dir_entry,
            retention_spin,
            log_activity_check,
            log_input_check,
            log_output_check,
            log_timestamps_check,
            secrets_widgets,
            color_scheme_box,
            language_dropdown,
            remember_geometry,
            enable_tray_icon,
            minimize_to_tray,
            session_restore_enabled,
            prompt_on_restore,
            max_age_row,
            startup_action_dropdown,
            sidebar_width_row,
            sidebar_drag_resize,
            compact_ui,
            terminal_passthrough_ctrl,
            keyboard_passthrough,
            remote_desktop_auto_capture_shortcuts,
            window_title_rows,
            show_welcome_switch,
            double_click_opens_new_session,
            auto_hide_sidebar_on_connect,
            open_tunnelled_browser_in_embedded,
            tunnel_start_url_row,
            tunnel_start_preset,
            tunnel_browser_command_row,
            show_split_pane_labels,
            hide_split_pane_hover_controls,
            show_directional_tab_close,
            confirm_close_connected_tab,
            reveal_toolbar_on_hover,
            session_toolbar_handle_position,
            renderer_row,
            sidebar_row_margin_row,
            sidebar_font_size_row,
            ssh_agent_status_label,
            ssh_agent_socket_label,
            ssh_agent_start_button,
            ssh_agent_keys_list,
            ssh_agent_add_key_button,
            ssh_agent_refresh_button,
            ssh_agent_available_keys_list,
            ssh_agent_custom_socket_entry,
            ssh_agent_manager,
            monitoring_widgets,
            keybindings_overrides,
            keybindings_accel_labels,
            keybindings_keep_row,
            keybindings_page,
            highlight_rules_list,
            highlight_rules,
            highlight_builtin_row,
            network_widgets,
            cloud_sync_widgets,
            settings,
            was_restored,
            connections: Rc::new(RefCell::new(Vec::new())),
            groups: Rc::new(RefCell::new(Vec::new())),
            on_save: None,
        }
    }

    /// Sets the callback for when settings are saved
    pub fn set_on_save<F>(&mut self, callback: F)
    where
        F: Fn(AppSettings) + 'static,
    {
        self.on_save = Some(Rc::new(callback));
    }

    /// Sets the current settings
    pub fn set_settings(&mut self, settings: AppSettings) {
        *self.settings.borrow_mut() = settings;
    }

    /// Sets the connections list used by the connection-picking dropdowns.
    ///
    /// Call this **before** [`Self::set_settings`]: both the startup-action
    /// dropdown and the global jump-host picker are populated from this list
    /// while the settings are loaded, so a later call leaves them empty.
    ///
    /// `groups` lets the jump-host picker show the group of each entry.
    pub fn set_connections(&self, connections: Vec<Connection>, groups: Vec<ConnectionGroup>) {
        *self.connections.borrow_mut() = connections;
        *self.groups.borrow_mut() = groups;
    }

    /// Populates the Cloud Sync "Synced Groups" and "Available in Cloud" sections.
    ///
    /// Call this after `set_settings()` with the current groups and sync manager.
    pub fn populate_cloud_sync(
        &self,
        groups: &[rustconn_core::models::ConnectionGroup],
        sync_manager: &rustconn_core::sync::SyncManager,
        state: &crate::state::SharedAppState,
    ) {
        use rustconn_core::sync::settings::SyncMode;

        // Populate synced groups
        for group in groups {
            if group.sync_mode == SyncMode::None {
                continue;
            }
            add_synced_group_row(
                &self.cloud_sync_widgets.synced_groups_group,
                &group.name,
                match group.sync_mode {
                    SyncMode::Master => "master",
                    SyncMode::Import => "import",
                    SyncMode::None => "none",
                },
            );
        }

        // Populate available files with Import button
        if let Ok(files) = sync_manager.list_available_sync_files() {
            // Filter out files already imported by any group
            let imported_files: std::collections::HashSet<String> =
                groups.iter().filter_map(|g| g.sync_file.clone()).collect();

            for file_path in &files {
                if let Some(filename) = file_path.file_name().and_then(|f| f.to_str())
                    && !imported_files.contains(filename)
                {
                    let state_clone = state.clone();
                    add_available_file_row(
                        &self.cloud_sync_widgets.available_files_group,
                        filename,
                        move |fname| {
                            Self::import_cloud_file(&state_clone, fname);
                        },
                    );
                }
            }
        }
    }

    /// Fills and shows the Secrets page's list of other backends.
    ///
    /// Separate from `create_secrets_page` for the reason
    /// [`Self::connect_credential_transfer`] is: the list is the application's
    /// saved profiles, which the page never sees.
    pub fn connect_backend_profiles(&self, state: &crate::state::SharedAppState) {
        let group = &self.secrets_widgets.profiles_group;
        crate::dialogs::backend_profiles::fill_profiles_group(group, state, &self.settings);
    }

    /// Wires the Secrets page's credential transfer button.
    ///
    /// Separate from `create_secrets_page` for the same reason
    /// [`Self::populate_cloud_sync`] is separate: the page is built before the
    /// dialog has any application state, and a bulk credential transfer is driven
    /// by the connection and group lists rather than by anything on the page.
    ///
    /// The snapshot is taken when the button is pressed, not here, so a transfer
    /// started after other windows have added connections still sees them.
    pub fn connect_credential_transfer(&self, state: &crate::state::SharedAppState) {
        let state = state.clone();
        let portable_path_entry = self.secrets_widgets.portable_path_entry.clone();
        self.secrets_widgets
            .transfer_button
            .connect_clicked(move |button| {
                let Ok(state_ref) = state.try_borrow() else {
                    tracing::warn!("Application state is busy; not opening the transfer dialog");
                    return;
                };
                // The *saved* settings: the transfer talks to real stores and
                // needs the configuration they were set up with, not an unsaved
                // edit sitting in this dialog's widgets.
                let mut settings = state_ref.settings().clone();
                let connections = state_ref.list_connections_owned();
                let groups = state_ref.list_groups_owned();
                drop(state_ref);

                // The portable file's path is the one exception, because it is the
                // field most likely to be mid-edit at the moment this button is
                // reached. Taking the saved value would send the passwords to the
                // default location while the row above still described the path
                // the user had just typed.
                if let Some(path) =
                    secrets_tab::expand_user_path(portable_path_entry.text().as_str())
                {
                    settings.secrets.portable_file_path = Some(path);
                }

                let context = crate::dialogs::credential_transfer::TransferContext {
                    settings,
                    connections,
                    groups,
                };
                crate::dialogs::credential_transfer::show_transfer_dialog(button, context);
            });
    }

    /// Wires the Monitoring page's "Reset Per-Connection Overrides" button (issue #352).
    ///
    /// Separate from `MonitoringPageWidgets::new` for the reason
    /// [`Self::connect_credential_transfer`] is: the count and the reset need the
    /// connection list, which the page never sees. The count is taken when the
    /// button is pressed. Like the transfer, the reset rewrites the connections
    /// at once instead of waiting for the settings this dialog saves on close.
    pub fn connect_monitoring_override_reset(&self, state: &crate::state::SharedAppState) {
        let state = state.clone();
        let preferences = self.dialog.clone();
        self.monitoring_widgets
            .reset_overrides_button
            .connect_clicked(move |button| {
                let Ok(mut state_mut) = state.try_borrow_mut() else {
                    tracing::warn!("Application state is busy; not counting monitoring overrides");
                    return;
                };
                let count = state_mut.connection_manager().monitoring_override_count();
                drop(state_mut);
                if count == 0 {
                    crate::alert::show_alert(
                        button,
                        &i18n("No Overrides to Reset"),
                        &i18n("Every connection already follows the global monitoring switch."),
                    );
                    return;
                }

                // A count rather than a plural form, as on the Secrets page.
                let dialog = adw::AlertDialog::new(
                    Some(&i18n("Reset Per-Connection Overrides?")),
                    Some(&i18n_f(
                        "Connections that switch monitoring on or off themselves: {}. After the reset they follow the global switch. Polling intervals set per connection are kept.",
                        &[&count.to_string()],
                    )),
                );
                dialog.add_response("cancel", &i18n("Cancel"));
                dialog.add_response("reset", &i18n("Reset"));
                dialog.set_response_appearance("reset", adw::ResponseAppearance::Destructive);
                dialog.set_default_response(Some("cancel"));
                dialog.set_close_response("cancel");

                let state = state.clone();
                let preferences = preferences.clone();
                dialog.connect_response(Some("reset"), move |_, _| {
                    let Ok(mut state_mut) = state.try_borrow_mut() else {
                        tracing::warn!("Application state is busy; monitoring overrides not reset");
                        return;
                    };
                    let result = state_mut.connection_manager().clear_monitoring_overrides();
                    drop(state_mut);
                    match result {
                        Ok(cleared) => {
                            tracing::info!(cleared, "Reset per-connection monitoring overrides");
                            preferences.add_toast(crate::toast::plain_toast(&i18n_f(
                                "Connections reset to the global monitoring setting: {}",
                                &[&cleared.to_string()],
                            )));
                        }
                        Err(e) => {
                            tracing::error!(error = %e, "Failed to save reset monitoring overrides");
                            crate::alert::show_error(
                                &preferences,
                                &i18n("Could Not Reset Overrides"),
                                &i18n(
                                    "The connections could not be saved. Check that the configuration folder is writable.",
                                ),
                            );
                        }
                    }
                });
                dialog.present(Some(button));
            });
    }

    /// Wires the Sidebar width row's "Fit to Content" button to `measure`,
    /// which returns the width the visible names need (`None` when there is
    /// nothing to measure). The result goes into the spin row only; it is saved
    /// with the dialog like any width typed there.
    pub fn connect_sidebar_fit(&self, measure: impl Fn() -> Option<i32> + 'static) {
        let row = self.sidebar_width_row.clone();
        self.window_title_rows
            .sidebar_fit_button
            .connect_clicked(move |_| {
                if let Some(width) = measure() {
                    row.set_value(f64::from(rustconn_core::config::clamp_sidebar_width(width)));
                } else {
                    tracing::debug!("sidebar fit: nothing to measure");
                }
            });
    }

    /// Wires the Secrets page's "Change Passphrase…" button.
    ///
    /// Separate from `create_secrets_page` for the reason the button's own comment
    /// gives: re-keying the file is half a passphrase change, and the other half —
    /// replacing the copy in the session settings and in the live backend — needs
    /// the application state this page never sees.
    pub fn connect_portable_passphrase_change(&self, state: &crate::state::SharedAppState) {
        let state = state.clone();
        let path_entry = self.secrets_widgets.portable_path_entry.clone();
        let passphrase_entry = self.secrets_widgets.portable_passphrase_entry.clone();
        let confirm_entry = self.secrets_widgets.portable_confirm_entry.clone();
        let status_label = self.secrets_widgets.portable_status_label.clone();
        self.secrets_widgets
            .portable_change_passphrase_button
            .connect_clicked(move |button| {
                // The path as the row currently reads, not the saved one — the same
                // rule the transfer dialog follows, and for the same reason: this is
                // the field most likely to be mid-edit, and re-keying the file at
                // the default location while the row describes another would be a
                // surprise with no undo.
                let path = rustconn_core::secret::resolve_portable_store_path(
                    secrets_tab::expand_user_path(path_entry.text().as_str()).as_deref(),
                );
                if !path.exists() {
                    secrets_tab::update_status_label(
                        &status_label,
                        &i18n_f(
                            "There is no portable file at {}. Create it first, or correct the path.",
                            &[&path.display().to_string()],
                        ),
                        "error",
                    );
                    return;
                }

                // Whether this machine keeps a copy, which decides only whether the
                // report tells the user to save their settings. Read from the saved
                // settings rather than the storage combo: the combo is what the user
                // *wants*, and what matters here is what is on disk right now.
                let passphrase_is_remembered = {
                    let Ok(state_ref) = state.try_borrow() else {
                        tracing::warn!(
                            "Application state is busy; not opening the passphrase change dialog"
                        );
                        return;
                    };
                    let secrets = &state_ref.settings().secrets;
                    secrets.portable_save_to_keyring
                        || secrets.portable_passphrase_encrypted.is_some()
                };

                let state_for_change = state.clone();
                let passphrase_entry = passphrase_entry.clone();
                let confirm_entry = confirm_entry.clone();
                let status_for_change = status_label.clone();
                let context =
                    crate::dialogs::portable_passphrase_change::PassphraseChangeContext {
                        store_path: path,
                        passphrase_is_remembered,
                        on_changed: Box::new(move |new_passphrase, reencrypted| {
                            // The session copy and the live backend, in one call —
                            // updating one and not the other is what made an unlock
                            // appear to succeed while the next lookup still failed.
                            if let Ok(mut state_mut) = state_for_change.try_borrow_mut() {
                                state_mut.unlock_portable_store(new_passphrase.clone());
                            } else {
                                tracing::warn!(
                                    "Application state was busy; the new portable passphrase was \
                                     not installed for this session"
                                );
                            }
                            // Both entries, so a Save from this dialog persists the
                            // new passphrase rather than the superseded one. The
                            // confirmation is filled too because `collect_secret_settings`
                            // treats a passphrase that does not match its confirmation
                            // as not entered.
                            let plain = secrecy::ExposeSecret::expose_secret(new_passphrase);
                            passphrase_entry.set_text(plain);
                            confirm_entry.set_text(plain);
                            secrets_tab::update_status_label(
                                &status_for_change,
                                &i18n_f(
                                    "Passphrase changed. Passwords encrypted again: {}",
                                    &[&reencrypted.to_string()],
                                ),
                                "success",
                            );
                        }),
                    };
                crate::dialogs::portable_passphrase_change::show_passphrase_change_dialog(
                    button, context,
                );
            });
    }

    /// Imports a `.rcn` file from the sync directory by creating an Import group
    /// and triggering an immediate sync.
    fn import_cloud_file(state: &crate::state::SharedAppState, filename: &str) {
        use rustconn_core::sync::settings::SyncMode;

        let Ok(mut state_mut) = state.try_borrow_mut() else {
            tracing::warn!("Could not borrow state for cloud file import");
            return;
        };

        // Derive group name from filename (strip .rcn extension)
        let group_name = filename
            .strip_suffix(".rcn")
            .unwrap_or(filename)
            .to_string();

        // Create a new Import group
        let group_id = match state_mut.create_group(group_name) {
            Ok(id) => id,
            Err(e) => {
                tracing::warn!(error = %e, filename, "Failed to create group for cloud import");
                return;
            }
        };

        // Configure the group for Import sync
        if let Some(group) = state_mut.get_group(group_id).cloned() {
            let mut updated = group;
            updated.sync_mode = SyncMode::Import;
            updated.sync_file = Some(filename.to_owned());
            if let Err(e) = state_mut
                .connection_manager()
                .update_group(group_id, updated)
            {
                tracing::warn!(error = %e, "Failed to configure import group");
                return;
            }
        }

        // Trigger immediate sync to import connections
        match state_mut.sync_now_group(group_id) {
            Ok(report) => {
                tracing::info!(
                    filename,
                    added = report.connections_added,
                    updated = report.connections_updated,
                    "Cloud file imported successfully"
                );
            }
            Err(e) => {
                tracing::warn!(error = %e, filename, "Failed to import cloud file");
            }
        }
    }

    /// Shows the dialog and loads current settings
    pub fn run<F>(&self, parent: Option<&impl IsA<gtk4::Widget>>, callback: F)
    where
        F: Fn(Option<AppSettings>) + 'static,
    {
        // Present the dialog immediately so the window appears without delay.
        // Settings loading and async operations populate widgets afterwards.
        let present_at = std::time::Instant::now();
        self.dialog.connect_map(move |dialog| {
            tracing::debug!(
                elapsed_ms = present_at.elapsed().as_millis() as u64,
                "settings dialog mapped after present"
            );
            // One-shot frame-clock callback: logs when the first frame after
            // map is actually drawn — the moment the dialog becomes visible.
            // Distinguishes "GTK mapped the widget" from "compositor showed
            // it" when users report multi-second delays (flatpak).
            dialog.add_tick_callback(move |_, _| {
                tracing::debug!(
                    elapsed_ms = present_at.elapsed().as_millis() as u64,
                    "settings dialog first frame after present"
                );
                gtk4::glib::ControlFlow::Break
            });
        });
        self.dialog.present(parent);
        tracing::debug!(
            elapsed_ms = present_at.elapsed().as_millis() as u64,
            "settings dialog present() returned"
        );
        let load_at = std::time::Instant::now();

        // Setup close handler - auto-save on close for PreferencesDialog
        let callback_rc = Rc::new(callback);
        self.setup_close_handler(callback_rc);

        // Load settings into UI (sync widget properties + async background tasks)
        let settings = self.settings.borrow().clone();
        self.load_settings(&settings);
        tracing::debug!(
            elapsed_ms = load_at.elapsed().as_millis() as u64,
            "settings dialog load_settings done"
        );

        // Connect SSH Agent Add Key button handler
        {
            let manager_clone = self.ssh_agent_manager.clone();
            let keys_list_clone = self.ssh_agent_keys_list.clone();
            let status_label_clone = self.ssh_agent_status_label.clone();
            let socket_label_clone = self.ssh_agent_socket_label.clone();

            self.ssh_agent_add_key_button
                .connect_clicked(move |button| {
                    show_add_key_file_chooser(
                        button,
                        &manager_clone,
                        &keys_list_clone,
                        &status_label_clone,
                        &socket_label_clone,
                    );
                });
        }

        // Connect SSH Agent Start button handler
        {
            let manager_clone = self.ssh_agent_manager.clone();
            let keys_list_clone = self.ssh_agent_keys_list.clone();
            let status_label_clone = self.ssh_agent_status_label.clone();
            let socket_label_clone = self.ssh_agent_socket_label.clone();
            let available_keys_list_clone = self.ssh_agent_available_keys_list.clone();

            self.ssh_agent_start_button.connect_clicked(move |_| {
                // Try to start the agent
                match SshAgentManager::start_agent() {
                    Ok(socket_path) => {
                        tracing::info!("SSH agent started with socket: {socket_path}");
                        // Store agent info globally so that child processes
                        // receive SSH_AUTH_SOCK via apply_agent_env().
                        rustconn_core::sftp::set_agent_info(rustconn_core::sftp::SshAgentInfo {
                            socket_path: socket_path.clone(),
                            pid: None,
                        });
                        // Update the manager with the new socket path
                        manager_clone
                            .borrow_mut()
                            .set_socket_path(Some(socket_path));
                        // Refresh the UI
                        load_ssh_agent_settings(
                            &status_label_clone,
                            &socket_label_clone,
                            &keys_list_clone,
                            &manager_clone,
                        );
                        populate_available_keys_list(
                            &available_keys_list_clone,
                            &manager_clone,
                            &keys_list_clone,
                            &status_label_clone,
                            &socket_label_clone,
                        );
                    }
                    Err(e) => {
                        tracing::error!("Failed to start SSH agent: {e}");
                        status_label_clone.set_text(&i18n("Failed to start"));
                        status_label_clone.remove_css_class("success");
                        status_label_clone.remove_css_class("dim-label");
                        status_label_clone.add_css_class("error");
                    }
                }
            });
        }

        // Connect SSH Agent Refresh button handler
        {
            let manager_clone = self.ssh_agent_manager.clone();
            let keys_list_clone = self.ssh_agent_keys_list.clone();
            let status_label_clone = self.ssh_agent_status_label.clone();
            let socket_label_clone = self.ssh_agent_socket_label.clone();
            let available_keys_list_clone = self.ssh_agent_available_keys_list.clone();

            self.ssh_agent_refresh_button.connect_clicked(move |_| {
                load_ssh_agent_settings(
                    &status_label_clone,
                    &socket_label_clone,
                    &keys_list_clone,
                    &manager_clone,
                );
                populate_available_keys_list(
                    &available_keys_list_clone,
                    &manager_clone,
                    &keys_list_clone,
                    &status_label_clone,
                    &socket_label_clone,
                );
            });
        }
    }

    /// Loads settings into the UI controls
    fn load_settings(&self, settings: &AppSettings) {
        // Load terminal settings
        load_terminal_settings(
            &self.font_family_button,
            &self.font_size_spin,
            &self.scrollback_spin,
            &self.color_theme_dropdown,
            &self.cursor_shape_buttons,
            &self.cursor_blink_buttons,
            &self.scroll_on_output_check,
            &self.scroll_on_keystroke_check,
            &self.allow_hyperlinks_check,
            &self.mouse_autohide_check,
            &self.audible_bell_check,
            &self.sftp_use_mc_check,
            &self.copy_on_select_check,
            &self.allow_osc52_clipboard_check,
            &self.right_click_pastes_check,
            &self.right_click_menu_when_captured_check,
            &self.disable_app_mouse_capture_check,
            &self.wheel_pages_on_alt_screen_check,
            &self.show_scrollbar_check,
            &self.local_shell_command_entry,
            &self.close_on_clean_exit_check,
            &self.option_is_meta_check,
            &self.keep_history_on_reconnect_check,
            &self.confirm_multiline_paste_check,
            &self.builtin_compose_check,
            &settings.terminal,
        );

        // Load logging settings
        load_logging_settings(
            &self.logging_enabled_row,
            &self.log_dir_entry,
            &self.retention_spin,
            &self.log_activity_check,
            &self.log_input_check,
            &self.log_output_check,
            &self.log_timestamps_check,
            &settings.logging,
        );

        // Load secret settings
        load_secret_settings(&self.secrets_widgets, &settings.secrets);

        // Load UI settings
        let conn_list = self.connections.borrow();
        let conn_refs: Vec<&Connection> = conn_list.iter().collect();
        load_ui_settings(
            &self.color_scheme_box,
            &self.language_dropdown,
            &self.remember_geometry,
            &self.enable_tray_icon,
            &self.minimize_to_tray,
            &self.session_restore_enabled,
            &self.prompt_on_restore,
            &self.max_age_row,
            &self.startup_action_dropdown,
            &self.sidebar_drag_resize,
            &self.sidebar_width_row,
            &self.compact_ui,
            &self.terminal_passthrough_ctrl,
            &self.keyboard_passthrough,
            &self.remote_desktop_auto_capture_shortcuts,
            &self.window_title_rows,
            &self.show_welcome_switch,
            &self.double_click_opens_new_session,
            &self.auto_hide_sidebar_on_connect,
            &self.show_split_pane_labels,
            &self.hide_split_pane_hover_controls,
            &self.show_directional_tab_close,
            &self.confirm_close_connected_tab,
            &self.reveal_toolbar_on_hover,
            &self.session_toolbar_handle_position,
            &self.open_tunnelled_browser_in_embedded,
            &self.tunnel_start_url_row,
            &self.tunnel_start_preset,
            &self.tunnel_browser_command_row,
            &self.renderer_row,
            &self.sidebar_row_margin_row,
            &self.sidebar_font_size_row,
            &settings.ui,
            &conn_refs,
        );
        drop(conn_refs);
        drop(conn_list);

        // Load SSH agent settings
        load_ssh_agent_settings(
            &self.ssh_agent_status_label,
            &self.ssh_agent_socket_label,
            &self.ssh_agent_keys_list,
            &self.ssh_agent_manager,
        );

        // Load custom SSH agent socket path
        if let Some(ref socket_path) = settings.ssh_agent_socket {
            self.ssh_agent_custom_socket_entry.set_text(socket_path);
        } else {
            self.ssh_agent_custom_socket_entry.set_text("");
        }

        // Populate available keys list with working buttons
        populate_available_keys_list(
            &self.ssh_agent_available_keys_list,
            &self.ssh_agent_manager,
            &self.ssh_agent_keys_list,
            &self.ssh_agent_status_label,
            &self.ssh_agent_socket_label,
        );

        // Load keybinding settings
        load_keybinding_settings(
            &self.keybindings_accel_labels,
            &self.keybindings_overrides,
            &self.keybindings_keep_row,
            &settings.keybindings,
        );

        // Load the global network settings, rebuilding the jump-host picker.
        // Depends on `set_connections` having run first — see its doc comment.
        network_tab::load_network_settings(
            &self.network_widgets,
            &settings.network,
            &self.connections.borrow(),
            &self.groups.borrow(),
        );

        // Load monitoring settings
        self.monitoring_widgets.load(&settings.monitoring);

        // Load activity monitor defaults
        self.monitoring_widgets
            .load_activity_monitor(&settings.activity_monitor);

        // Load global highlight rules
        self.load_highlight_rules(&settings.highlight_rules);
        self.highlight_builtin_row
            .set_active(!settings.highlight_builtin_defaults_disabled);

        // Load Cloud Sync settings
        if let Some(ref sync_dir) = settings.sync.sync_dir {
            self.cloud_sync_widgets
                .sync_dir_row
                .set_text(&sync_dir.to_string_lossy());
        }
        self.cloud_sync_widgets
            .device_name_row
            .set_text(&settings.sync.device_name);
        self.cloud_sync_widgets
            .simple_sync_row
            .set_active(settings.sync.simple_sync_enabled);
    }

    /// Sets up the close handler to collect and save settings
    fn setup_close_handler(&self, external_callback: Rc<dyn Fn(Option<AppSettings>)>) {
        let settings_clone = self.settings.clone();

        // Snapshot of settings at dialog-open time for dirty-tracking.
        // Compared against the collected settings on close to skip no-op saves.
        let original_settings_clone = Rc::new(RefCell::new(self.settings.borrow().clone()));

        // Terminal controls
        let font_family_button_clone = self.font_family_button.clone();
        let font_size_spin_clone = self.font_size_spin.clone();
        let scrollback_spin_clone = self.scrollback_spin.clone();
        let color_theme_dropdown_clone = self.color_theme_dropdown.clone();
        let cursor_shape_buttons_clone = self.cursor_shape_buttons.clone();
        let cursor_blink_buttons_clone = self.cursor_blink_buttons.clone();
        let scroll_on_output_check_clone = self.scroll_on_output_check.clone();
        let scroll_on_keystroke_check_clone = self.scroll_on_keystroke_check.clone();
        let allow_hyperlinks_check_clone = self.allow_hyperlinks_check.clone();
        let mouse_autohide_check_clone = self.mouse_autohide_check.clone();
        let audible_bell_check_clone = self.audible_bell_check.clone();
        let sftp_use_mc_check_clone = self.sftp_use_mc_check.clone();
        let copy_on_select_check_clone = self.copy_on_select_check.clone();
        let allow_osc52_clipboard_check_clone = self.allow_osc52_clipboard_check.clone();
        let right_click_pastes_check_clone = self.right_click_pastes_check.clone();
        let right_click_menu_when_captured_check_clone =
            self.right_click_menu_when_captured_check.clone();
        let disable_app_mouse_capture_check_clone = self.disable_app_mouse_capture_check.clone();
        let wheel_pages_on_alt_screen_check_clone = self.wheel_pages_on_alt_screen_check.clone();
        let show_scrollbar_check_clone = self.show_scrollbar_check.clone();
        let local_shell_command_entry_clone = self.local_shell_command_entry.clone();
        let close_on_clean_exit_check_clone = self.close_on_clean_exit_check.clone();
        let option_is_meta_check_clone = self.option_is_meta_check.clone();
        let keep_history_on_reconnect_check_clone = self.keep_history_on_reconnect_check.clone();
        let confirm_multiline_paste_check_clone = self.confirm_multiline_paste_check.clone();
        let builtin_compose_check_clone = self.builtin_compose_check.clone();

        // Logging controls
        let logging_enabled_row_clone = self.logging_enabled_row.clone();
        let log_dir_entry_clone = self.log_dir_entry.clone();
        let retention_spin_clone = self.retention_spin.clone();
        let log_activity_check_clone = self.log_activity_check.clone();
        let log_input_check_clone = self.log_input_check.clone();
        let log_output_check_clone = self.log_output_check.clone();
        let log_timestamps_check_clone = self.log_timestamps_check.clone();

        // Secret controls - clone individual widgets from secrets_widgets
        let secret_backend_dropdown_clone = self.secrets_widgets.secret_backend_dropdown.clone();
        let save_in_clone = self.secrets_widgets.save_in.clone();
        let enable_fallback_clone = self.secrets_widgets.enable_fallback.clone();
        let kdbx_path_entry_clone = self.secrets_widgets.kdbx_path_entry.clone();
        let kdbx_enabled_row_clone = self.secrets_widgets.kdbx_enabled_row.clone();
        let kdbx_password_entry_clone = self.secrets_widgets.kdbx_password_entry.clone();
        let kdbx_storage_combo_clone = self.secrets_widgets.kdbx_storage_combo.clone();
        let kdbx_key_file_entry_clone = self.secrets_widgets.kdbx_key_file_entry.clone();
        let kdbx_use_key_file_check_clone = self.secrets_widgets.kdbx_use_key_file_check.clone();
        let kdbx_use_password_check_clone = self.secrets_widgets.kdbx_use_password_check.clone();
        let kdbx_yubikey_slot_entry_clone = self.secrets_widgets.kdbx_yubikey_slot_entry.clone();
        let kdbx_read_only_row_clone = self.secrets_widgets.kdbx_read_only_row.clone();
        let kdbx_root_search_row_clone = self.secrets_widgets.kdbx_root_search_row.clone();
        let bitwarden_password_entry_clone = self.secrets_widgets.bitwarden_password_entry.clone();
        let bitwarden_storage_combo_clone = self.secrets_widgets.bitwarden_storage_combo.clone();
        let bitwarden_use_api_key_check_clone =
            self.secrets_widgets.bitwarden_use_api_key_check.clone();
        let bitwarden_client_id_entry_clone =
            self.secrets_widgets.bitwarden_client_id_entry.clone();
        let bitwarden_client_secret_entry_clone =
            self.secrets_widgets.bitwarden_client_secret_entry.clone();
        let bitwarden_read_only_row_clone = self.secrets_widgets.bitwarden_read_only_row.clone();
        let bitwarden_root_search_row_clone =
            self.secrets_widgets.bitwarden_root_search_row.clone();
        let bitwarden_persistent_cli_row_clone =
            self.secrets_widgets.bitwarden_persistent_cli_row.clone();
        // Passbolt, 1Password, Pass — collect-only widgets cloned for the
        // close-time settings collection.
        let passbolt_passphrase_entry_clone =
            self.secrets_widgets.passbolt_passphrase_entry.clone();
        let passbolt_storage_combo_clone = self.secrets_widgets.passbolt_storage_combo.clone();
        let passbolt_server_url_entry_clone =
            self.secrets_widgets.passbolt_server_url_entry.clone();
        let passbolt_read_only_row_clone = self.secrets_widgets.passbolt_read_only_row.clone();
        let passbolt_root_search_row_clone = self.secrets_widgets.passbolt_root_search_row.clone();
        let onepassword_token_entry_clone = self.secrets_widgets.onepassword_token_entry.clone();
        let onepassword_storage_combo_clone =
            self.secrets_widgets.onepassword_storage_combo.clone();
        let onepassword_read_only_row_clone =
            self.secrets_widgets.onepassword_read_only_row.clone();
        let onepassword_root_search_row_clone =
            self.secrets_widgets.onepassword_root_search_row.clone();
        let pass_store_dir_entry_clone = self.secrets_widgets.pass_store_dir_entry.clone();
        let pass_read_only_row_clone = self.secrets_widgets.pass_read_only_row.clone();
        let pass_root_search_row_clone = self.secrets_widgets.pass_root_search_row.clone();
        let proton_pass_read_only_row_clone =
            self.secrets_widgets.proton_pass_read_only_row.clone();
        let proton_pass_root_search_row_clone =
            self.secrets_widgets.proton_pass_root_search_row.clone();
        // Portable encrypted file — collect-only widgets.
        let portable_path_entry_clone = self.secrets_widgets.portable_path_entry.clone();
        let portable_passphrase_entry_clone =
            self.secrets_widgets.portable_passphrase_entry.clone();
        let portable_confirm_entry_clone = self.secrets_widgets.portable_confirm_entry.clone();
        let portable_storage_combo_clone = self.secrets_widgets.portable_storage_combo.clone();
        let unlock_combo_clone = self.secrets_widgets.unlock_combo.clone();
        // Which backends the keyring could not supply a secret for when the
        // dialog opened — part of the dirty check below.
        let keyring_gaps_clone = self.secrets_widgets.keyring_gaps.clone();

        // UI controls
        let color_scheme_box_clone = self.color_scheme_box.clone();
        let language_dropdown_clone = self.language_dropdown.clone();
        let remember_geometry_clone = self.remember_geometry.clone();
        let enable_tray_icon_clone = self.enable_tray_icon.clone();
        let minimize_to_tray_clone = self.minimize_to_tray.clone();
        let session_restore_enabled_clone = self.session_restore_enabled.clone();
        let prompt_on_restore_clone = self.prompt_on_restore.clone();
        let max_age_row_clone = self.max_age_row.clone();
        let startup_action_dropdown_clone = self.startup_action_dropdown.clone();
        let sidebar_width_row_clone = self.sidebar_width_row.clone();
        let sidebar_drag_resize_clone = self.sidebar_drag_resize.clone();
        let compact_ui_clone = self.compact_ui.clone();
        let terminal_passthrough_ctrl_clone = self.terminal_passthrough_ctrl.clone();
        let keyboard_passthrough_clone = self.keyboard_passthrough.clone();
        let remote_desktop_auto_capture_shortcuts_clone =
            self.remote_desktop_auto_capture_shortcuts.clone();
        let window_title_rows_clone = self.window_title_rows.clone();
        let show_welcome_switch_clone = self.show_welcome_switch.clone();
        let double_click_opens_new_session_clone = self.double_click_opens_new_session.clone();
        let auto_hide_sidebar_on_connect_clone = self.auto_hide_sidebar_on_connect.clone();
        let open_tunnelled_browser_in_embedded_clone =
            self.open_tunnelled_browser_in_embedded.clone();
        let tunnel_start_url_row_clone = self.tunnel_start_url_row.clone();
        let tunnel_browser_command_row_clone = self.tunnel_browser_command_row.clone();
        let show_split_pane_labels_clone = self.show_split_pane_labels.clone();
        let hide_split_pane_hover_controls_clone = self.hide_split_pane_hover_controls.clone();
        let show_directional_tab_close_clone = self.show_directional_tab_close.clone();
        let confirm_close_connected_tab_clone = self.confirm_close_connected_tab.clone();
        let reveal_toolbar_on_hover_clone = self.reveal_toolbar_on_hover.clone();
        let session_toolbar_handle_position_clone = self.session_toolbar_handle_position.clone();
        let renderer_row_clone = self.renderer_row.clone();
        let sidebar_row_margin_row_clone = self.sidebar_row_margin_row.clone();
        let sidebar_font_size_row_clone = self.sidebar_font_size_row.clone();
        let connections_clone = self.connections.clone();
        let keybindings_overrides_clone = self.keybindings_overrides.clone();

        // Monitoring controls
        let monitoring_widgets_clone = self.monitoring_widgets.clone();

        // Highlight rules
        let highlight_rules_clone = self.highlight_rules.clone();
        let highlight_builtin_row_clone = self.highlight_builtin_row.clone();

        // SSH agent custom socket entry
        let ssh_agent_custom_socket_entry_clone = self.ssh_agent_custom_socket_entry.clone();

        // Cloud Sync controls
        let network_proxy_jump_row_clone = self.network_widgets.proxy_jump_row.clone();
        let network_jump_host_row_clone = self.network_widgets.jump_host_row.clone();
        let network_jump_host_data_clone = self.network_widgets.jump_host_data.clone();
        let cloud_sync_dir_row_clone = self.cloud_sync_widgets.sync_dir_row.clone();
        let cloud_sync_device_name_clone = self.cloud_sync_widgets.device_name_row.clone();
        let cloud_sync_simple_sync_clone = self.cloud_sync_widgets.simple_sync_row.clone();

        // Store callback reference
        let on_save_callback = self.on_save.clone();

        // was_restored flag — skip saving if a restore was performed
        let was_restored_clone = self.was_restored.clone();

        // PreferencesDialog uses connect_closed signal (not connect_close_request)
        self.dialog.connect_closed(move |_| {
            // Ensure accelerators are restored in case recording was in progress
            // when the dialog was closed (e.g. via Escape on the dialog level).
            if let Some(app) = gtk4::gio::Application::default()
                .and_then(|a| a.downcast::<gtk4::Application>().ok())
            {
                keybindings_tab::restore_accels_with_overrides(
                    &app,
                    &keybindings_overrides_clone.borrow(),
                );
            }

            // If settings were restored from backup, skip saving — the UI widgets
            // still show pre-restore values and would overwrite the restored file.
            if was_restored_clone.get() {
                tracing::info!("Settings restored from backup — skipping save on close");
                external_callback(None);
                return;
            }

            // Collect terminal settings
            let terminal = collect_terminal_settings(
                &font_family_button_clone,
                &font_size_spin_clone,
                &scrollback_spin_clone,
                &color_theme_dropdown_clone,
                &cursor_shape_buttons_clone,
                &cursor_blink_buttons_clone,
                &scroll_on_output_check_clone,
                &scroll_on_keystroke_check_clone,
                &allow_hyperlinks_check_clone,
                &mouse_autohide_check_clone,
                &audible_bell_check_clone,
                &sftp_use_mc_check_clone,
                &copy_on_select_check_clone,
                &allow_osc52_clipboard_check_clone,
                &right_click_pastes_check_clone,
                &right_click_menu_when_captured_check_clone,
                &disable_app_mouse_capture_check_clone,
                &wheel_pages_on_alt_screen_check_clone,
                &show_scrollbar_check_clone,
                &local_shell_command_entry_clone,
                &close_on_clean_exit_check_clone,
                &option_is_meta_check_clone,
                &keep_history_on_reconnect_check_clone,
                &confirm_multiline_paste_check_clone,
                &builtin_compose_check_clone,
                settings_clone.borrow().terminal.max_scrollback_on_reconnect,
            );

            // Collect logging settings
            let logging = collect_logging_settings(
                &logging_enabled_row_clone,
                &log_dir_entry_clone,
                &retention_spin_clone,
                &log_activity_check_clone,
                &log_input_check_clone,
                &log_output_check_clone,
                &log_timestamps_check_clone,
            );

            // Collect secret settings - build temporary struct for collect function
            let secrets_widgets_for_collect = SecretsPageWidgets {
                keyring_target: std::rc::Rc::default(), // dummy, not used in collect
                page: adw::PreferencesPage::new(), // dummy, not used in collect
                backend_group: adw::PreferencesGroup::new(), // dummy
                version_row: adw::ActionRow::new(),          // dummy
                availability_row: adw::ActionRow::new(),     // dummy
                bitwarden_status_row: adw::ActionRow::new(), // dummy
                secret_backend_dropdown: secret_backend_dropdown_clone.clone(),
                enable_fallback: enable_fallback_clone.clone(),
                transfer_button: Button::new(), // dummy, not used in collect
                profiles_group: adw::PreferencesGroup::new(), // dummy, not used in collect
                save_in_row: adw::ActionRow::new(), // dummy, not used in collect
                save_in: save_in_clone.clone(),
                loaded_secrets: std::rc::Rc::default(), // dummy, not used in collect
                portable_change_passphrase_button: Button::new(), // dummy, not used in collect
                kdbx_path_entry: kdbx_path_entry_clone.clone(),
                kdbx_password_entry: kdbx_password_entry_clone.clone(),
                kdbx_enabled_row: kdbx_enabled_row_clone.clone(),
                kdbx_storage_combo: kdbx_storage_combo_clone.clone(),
                kdbx_status_label: Label::new(None), // dummy, not used in collect
                kdbx_browse_button: Button::new(),   // dummy, not used in collect
                kdbx_check_button: Button::new(),    // dummy, not used in collect
                keepassxc_status_container: GtkBox::new(gtk4::Orientation::Vertical, 0),
                kdbx_key_file_entry: kdbx_key_file_entry_clone.clone(),
                kdbx_key_file_browse_button: Button::new(), // dummy
                kdbx_use_key_file_check: kdbx_use_key_file_check_clone.clone(),
                kdbx_use_password_check: kdbx_use_password_check_clone.clone(),
                kdbx_yubikey_slot_entry: kdbx_yubikey_slot_entry_clone.clone(),
                kdbx_read_only_row: kdbx_read_only_row_clone.clone(),
                kdbx_root_search_row: kdbx_root_search_row_clone.clone(),
                kdbx_group: adw::PreferencesGroup::new(), // dummy
                auth_group: adw::PreferencesGroup::new(), // dummy
                status_group: adw::PreferencesGroup::new(), // dummy
                password_row: adw::PasswordEntryRow::new(), // dummy
                key_file_row: adw::ActionRow::new(),      // dummy
                bitwarden_group: adw::PreferencesGroup::new(), // dummy
                bitwarden_status_label: Label::new(None), // dummy
                bitwarden_unlock_button: Button::new(),   // dummy
                bitwarden_password_entry: bitwarden_password_entry_clone.clone(),
                bitwarden_storage_combo: bitwarden_storage_combo_clone.clone(),
                bitwarden_use_api_key_check: bitwarden_use_api_key_check_clone.clone(),
                bitwarden_client_id_entry: bitwarden_client_id_entry_clone.clone(),
                bitwarden_client_secret_entry: bitwarden_client_secret_entry_clone.clone(),
                bitwarden_read_only_row: bitwarden_read_only_row_clone.clone(),
                bitwarden_root_search_row: bitwarden_root_search_row_clone.clone(),
                bitwarden_persistent_cli_row: bitwarden_persistent_cli_row_clone.clone(),
                bitwarden_cmd: Rc::new(RefCell::new(String::new())), // dummy, not used in collect
                onepassword_group: adw::PreferencesGroup::new(),     // dummy
                onepassword_status_label: Label::new(None),          // dummy
                onepassword_signin_button: Button::new(),            // dummy
                onepassword_read_only_row: onepassword_read_only_row_clone.clone(),
                onepassword_root_search_row: onepassword_root_search_row_clone.clone(),
                onepassword_cmd: Rc::new(RefCell::new(String::new())), // dummy, not used in collect
                passbolt_group: adw::PreferencesGroup::new(),        // dummy
                passbolt_status_label: Label::new(None),             // dummy
                passbolt_server_url_entry: passbolt_server_url_entry_clone.clone(),
                passbolt_open_vault_button: Button::new(), // dummy, не використовується при збиранні
                passbolt_passphrase_entry: passbolt_passphrase_entry_clone.clone(),
                passbolt_storage_combo: passbolt_storage_combo_clone.clone(),
                passbolt_read_only_row: passbolt_read_only_row_clone.clone(),
                passbolt_root_search_row: passbolt_root_search_row_clone.clone(),
                onepassword_token_entry: onepassword_token_entry_clone.clone(),
                onepassword_storage_combo: onepassword_storage_combo_clone.clone(),
                keyring_available: Rc::new(RefCell::new(None)), // dummy, не використовується при збиранні
                keyring_gaps: keyring_gaps_clone.clone(), // not read by collect; kept truthful
                in_wizard: Rc::default(),
                pass_group: adw::PreferencesGroup::new(), // dummy, не використовується при збиранні
                pass_store_dir_entry: pass_store_dir_entry_clone.clone(),
                pass_store_dir_browse_button: Button::new(), // dummy, не використовується при збиранні
                pass_status_label: Label::new(None), // dummy, не використовується при збиранні
                pass_read_only_row: pass_read_only_row_clone.clone(),
                pass_root_search_row: pass_root_search_row_clone.clone(),
                proton_pass_group: adw::PreferencesGroup::new(), // dummy
                proton_pass_status_label: Label::new(None),      // dummy
                proton_pass_read_only_row: proton_pass_read_only_row_clone.clone(),
                proton_pass_root_search_row: proton_pass_root_search_row_clone.clone(),
                encrypted_file_group: adw::PreferencesGroup::new(), // dummy
                portable_group: adw::PreferencesGroup::new(), // dummy
                portable_path_entry: portable_path_entry_clone.clone(),
                portable_browse_button: Button::new(), // dummy, не використовується при збиранні
                portable_passphrase_entry: portable_passphrase_entry_clone.clone(),
                portable_confirm_entry: portable_confirm_entry_clone.clone(),
                portable_storage_combo: portable_storage_combo_clone.clone(),
                unlock_group: adw::PreferencesGroup::new(), // dummy, not used in collect
                unlock_combo: unlock_combo_clone.clone(),
                sync_unlock: std::rc::Rc::new(|| {}),      // dummy, not used in collect
                portable_status_label: Label::new(None), // dummy, not used in collect
            };
            let secrets = collect_secret_settings(&secrets_widgets_for_collect, &settings_clone);

            // Settings are collected on `closed`, so by the time the portable
            // passphrase is refused the dialog carrying the inline notice is
            // already gone. Without this the value the user typed disappeared
            // with nothing but a log line to say so. The inline notice is still
            // the primary feedback — it appears while typing, which is when it
            // can still be acted on cheaply — and this is the backstop for
            // closing the dialog past it.
            {
                let store_path = rustconn_core::secret::resolve_portable_store_path(
                    secrets_tab::expand_user_path(
                        portable_path_entry_clone.text().as_str(),
                    )
                    .as_deref(),
                );
                if secrets_tab::portable_passphrase_is_unconfirmed(
                    &store_path,
                    portable_passphrase_entry_clone.text().as_str(),
                    portable_confirm_entry_clone.text().as_str(),
                ) {
                    // Deferred to an idle callback: presenting a dialog from
                    // inside another dialog's `closed` handler races that
                    // dialog's own teardown.
                    gtk4::glib::idle_add_local_once(|| {
                        let Some(window) = gtk4::gio::Application::default()
                            .and_then(|app| app.downcast::<gtk4::Application>().ok())
                            .and_then(|app| app.active_window())
                        else {
                            tracing::warn!(
                                "No active window — cannot report the discarded portable passphrase"
                            );
                            return;
                        };
                        crate::alert::show_error(
                            &window,
                            &i18n("Passphrase was not saved"),
                            &i18n(
                                "The passphrase for the portable file was not confirmed, so it was not saved. Everything else you changed was. Open Secrets again and type the passphrase in both fields.",
                            ),
                        );
                    });
                }
            }

            // Collect UI settings
            let conn_list = connections_clone.borrow();
            let conn_refs: Vec<&Connection> = conn_list.iter().collect();
            let mut ui = collect_ui_settings(
                &color_scheme_box_clone,
                &language_dropdown_clone,
                &remember_geometry_clone,
                &enable_tray_icon_clone,
                &minimize_to_tray_clone,
                &session_restore_enabled_clone,
                &prompt_on_restore_clone,
                &max_age_row_clone,
                &startup_action_dropdown_clone,
                &sidebar_drag_resize_clone,
                &sidebar_width_row_clone,
                &compact_ui_clone,
                &terminal_passthrough_ctrl_clone,
                &keyboard_passthrough_clone,
                &remote_desktop_auto_capture_shortcuts_clone,
                &window_title_rows_clone,
                &show_welcome_switch_clone,
                &double_click_opens_new_session_clone,
                &auto_hide_sidebar_on_connect_clone,
                &show_split_pane_labels_clone,
                &hide_split_pane_hover_controls_clone,
                &show_directional_tab_close_clone,
                &confirm_close_connected_tab_clone,
                &reveal_toolbar_on_hover_clone,
                &session_toolbar_handle_position_clone,
                &open_tunnelled_browser_in_embedded_clone,
                &tunnel_start_url_row_clone,
                &tunnel_browser_command_row_clone,
                &renderer_row_clone,
                &sidebar_row_margin_row_clone,
                &sidebar_font_size_row_clone,
                &conn_refs,
            );
            // Preserve smart folders visibility (managed by toolbar toggle, not settings dialog)
            ui.show_smart_folders = settings_clone.borrow().ui.show_smart_folders;
            // Preserve runtime-managed state the dialog does not edit, so saving
            // Preferences never wipes it (#202): window geometry/maximized,
            // expanded sidebar groups, and search history.
            {
                let cur = settings_clone.borrow();
                ui.window_width = cur.ui.window_width;
                ui.window_height = cur.ui.window_height;
                ui.window_maximized = cur.ui.window_maximized;
                ui.expanded_groups = cur.ui.expanded_groups.clone();
                ui.search_history = cur.ui.search_history.clone();
                ui.saved_searches = cur.ui.saved_searches.clone();
                // Retired switches (0.23): no row, no effect — keep whatever
                // the file already holds rather than rewriting it.
                ui.color_tabs_by_protocol = cur.ui.color_tabs_by_protocol;
                ui.show_protocol_filters = cur.ui.show_protocol_filters;
                ui.compact_auto = cur.ui.compact_auto;
                // A file-based startup action (an RDP/.vv file passed on the CLI)
                // has no dropdown slot — it shares index 0 with "Do nothing" — so
                // a Settings round-trip would otherwise collapse it to None.
                // Preserve it when the dropdown was left on that slot.
                if matches!(
                    ui.startup_action,
                    rustconn_core::config::StartupAction::None
                ) && matches!(
                    cur.ui.startup_action,
                    rustconn_core::config::StartupAction::RdpFile(_)
                        | rustconn_core::config::StartupAction::VvFile(_)
                ) {
                    ui.startup_action = cur.ui.startup_action.clone();
                }
            }
            drop(conn_refs);
            drop(conn_list);

            // Applied on save, not on toggle. The compact switches above are a
            // live preview — their effect is a CSS class, instantly reversible
            // and visible while the dialog is still open. This one only changes
            // how the *next* session is built, so previewing it would buy
            // nothing and a cancelled dialog would leave the running process
            // disagreeing with what is on disk.
            crate::app::set_reveal_toolbar_on_hover(ui.reveal_session_toolbar_on_hover);
            crate::app::set_session_toolbar_handle_position(ui.session_toolbar_handle_position);

            // Create new settings
            let new_settings = AppSettings {
                // Carried over, not collected: the marker the settings were
                // loaded with. A save stamps only the copy it writes, so this
                // matches the snapshot below and cannot make a close look like
                // a change.
                written_by: settings_clone.borrow().written_by.clone(),
                terminal,
                logging,
                secrets,
                ui,
                connection: with_live_openh264(
                    settings_clone.borrow().connection.clone(),
                    clients_tab::persisted_use_openh264(),
                ),
                network: network_tab::collect_network_settings(
                    &network_proxy_jump_row_clone,
                    &network_jump_host_row_clone,
                    &network_jump_host_data_clone,
                ),
                global_variables: settings_clone.borrow().global_variables.clone(),
                history: settings_clone.borrow().history.clone(),
                keybindings: collect_keybinding_settings(&keybindings_overrides_clone),
                monitoring: monitoring_widgets_clone.collect(),
                activity_monitor: monitoring_widgets_clone.collect_activity_monitor(),
                highlight_rules: highlight_rules_clone
                    .borrow()
                    .iter()
                    .filter(|r| !r.pattern.is_empty())
                    .cloned()
                    .collect(),
                highlight_builtin_defaults_disabled: !highlight_builtin_row_clone.is_active(),
                smart_folders: settings_clone.borrow().smart_folders.clone(),
                ssh_agent_socket: {
                    let text = ssh_agent_custom_socket_entry_clone.text();
                    let trimmed = text.trim();
                    if trimmed.is_empty() {
                        None
                    } else {
                        Some(trimmed.to_string())
                    }
                },
                sync: {
                    let mut sync_settings = settings_clone.borrow().sync.clone();
                    let dir_text = cloud_sync_dir_row_clone.text();
                    let dir_trimmed = dir_text.trim();
                    sync_settings.sync_dir = if dir_trimmed.is_empty() {
                        None
                    } else {
                        Some(std::path::PathBuf::from(dir_trimmed.to_string()))
                    };
                    let name_text = cloud_sync_device_name_clone.text();
                    let name_trimmed = name_text.trim();
                    if !name_trimmed.is_empty() {
                        name_trimmed.clone_into(&mut sync_settings.device_name);
                    }
                    sync_settings.simple_sync_enabled = cloud_sync_simple_sync_clone.is_active();
                    sync_settings
                },
                standalone_tunnels: settings_clone.borrow().standalone_tunnels.clone(),
                quick_connect_history: settings_clone.borrow().quick_connect_history.clone(),
            };

            // Update stored settings
            *settings_clone.borrow_mut() = new_settings.clone();

            // Skip save if nothing changed (dirty-tracking). This avoids
            // unnecessary disk writes and prevents subtle state corruption
            // when the dialog is opened and closed without modifications.
            // Note: PartialEq for SecretSettings intentionally excludes
            // runtime-only SecretString fields, so this comparison focuses
            // on persisted values only — a newly typed vault password is
            // therefore checked separately. It never lands on disk, but it is
            // the only copy of a keyring-backed secret and the save path is
            // what hands it to the keyring and to the secret manager
            // (issue #272).
            // A secret that is *supposed* to live in the keyring but is known
            // not to be there also counts as dirty, even when it is byte-for-byte
            // what the snapshot holds. Otherwise a keyring write that failed
            // silently (D-Bus down, KWallet past the save timeout) could never be
            // retried: retyping the same password looks like no change at all, so
            // the save — and the keyring write with it — was skipped.
            let unchanged = {
                let original = original_settings_clone.borrow();
                !new_settings
                    .secrets
                    .has_new_runtime_secret(&original.secrets)
                    && !keyring_gaps_clone.get().needs_write(&new_settings.secrets)
                    && new_settings == *original
            };
            if unchanged {
                tracing::debug!("Settings unchanged — skipping save");
                external_callback(None);
                return;
            }

            // Call internal callback if set
            if let Some(ref callback) = on_save_callback {
                callback(new_settings.clone());
            }

            // Call external callback with settings
            external_callback(Some(new_settings));
        });
    }

    /// Loads global highlight rules into the settings dialog
    fn load_highlight_rules(&self, rules: &[rustconn_core::models::HighlightRule]) {
        // Clear existing rows
        self.highlight_rules_list.clear();
        self.highlight_rules.borrow_mut().clear();

        for rule in rules {
            self.highlight_rules.borrow_mut().push(rule.clone());
            let row =
                build_highlight_rule_row(rule, &self.highlight_rules_list, &self.highlight_rules);
            self.highlight_rules_list.add(&row);
        }
    }

    /// Returns a reference to the dialog for toast notifications
    /// Opens the dialog on the Secrets page instead of the first one.
    ///
    /// For the "Open Settings" choice of a dialog that says the password store
    /// could not be read, whose body tells the user to look under Secrets.
    pub fn show_secrets_page(&self) {
        self.dialog.set_visible_page(&self.secrets_widgets.page);
    }

    pub fn dialog(&self) -> &adw::PreferencesDialog {
        &self.dialog
    }
}

/// The Highlight Rules list: its own `AdwPreferencesGroup` whose rows are
/// added and removed with `group.add` / `group.remove`. The group offers no
/// way to enumerate rows, so the rows are kept in a `Vec` for clearing, and a
/// placeholder row shows the empty state.
#[derive(Clone)]
struct HighlightRulesList {
    group: adw::PreferencesGroup,
    rows: Rc<RefCell<Vec<adw::ExpanderRow>>>,
    empty_row: adw::ActionRow,
}

impl HighlightRulesList {
    fn new() -> Self {
        let group = adw::PreferencesGroup::new();
        let empty_row = adw::ActionRow::builder()
            .title(i18n("No highlight rules"))
            .css_classes(["dim-label"])
            .build();
        group.add(&empty_row);
        Self {
            group,
            rows: Rc::new(RefCell::new(Vec::new())),
            empty_row,
        }
    }

    fn group(&self) -> &adw::PreferencesGroup {
        &self.group
    }

    fn add(&self, row: &adw::ExpanderRow) {
        self.group.add(row);
        self.rows.borrow_mut().push(row.clone());
        self.empty_row.set_visible(false);
    }

    fn remove(&self, row: &adw::ExpanderRow) {
        self.group.remove(row);
        let mut rows = self.rows.borrow_mut();
        rows.retain(|r| r != row);
        self.empty_row.set_visible(rows.is_empty());
    }

    fn clear(&self) {
        for row in self.rows.borrow_mut().drain(..) {
            self.group.remove(&row);
        }
        self.empty_row.set_visible(true);
    }
}

/// Builds a fully wired highlight-rule row: an `ExpanderRow` titled by the
/// rule name (pattern as subtitle), with an enable switch and delete button
/// as suffixes and `EntryRow`s for name/pattern inside.
fn build_highlight_rule_row(
    rule: &rustconn_core::models::HighlightRule,
    list: &HighlightRulesList,
    rules: &Rc<RefCell<Vec<rustconn_core::models::HighlightRule>>>,
) -> adw::ExpanderRow {
    let rule_id = rule.id;
    let untitled = i18n("Untitled rule");

    let row = adw::ExpanderRow::builder()
        .show_enable_switch(false)
        .build();
    // Title/subtitle reflect user text — never interpret it as Pango markup.
    row.set_use_markup(false);
    row.set_title(if rule.name.is_empty() {
        &untitled
    } else {
        &rule.name
    });
    row.set_subtitle(&rule.pattern);

    let enabled_switch = gtk4::Switch::builder()
        .active(rule.enabled)
        .valign(gtk4::Align::Center)
        .tooltip_text(i18n("Enable rule"))
        .build();
    enabled_switch.update_property(&[gtk4::accessible::Property::Label(&i18n("Enable rule"))]);
    {
        let rules_clone = rules.clone();
        enabled_switch.connect_active_notify(move |s| {
            let mut r = rules_clone.borrow_mut();
            if let Some(rule) = r.iter_mut().find(|r| r.id == rule_id) {
                rule.enabled = s.is_active();
            }
        });
    }
    row.add_suffix(&enabled_switch);

    let delete_button = Button::builder()
        .icon_name("user-trash-symbolic")
        .css_classes(["flat"])
        .tooltip_text(i18n("Delete rule"))
        .valign(gtk4::Align::Center)
        .build();
    delete_button.update_property(&[gtk4::accessible::Property::Label(&i18n(
        "Delete highlight rule",
    ))]);
    {
        let list_clone = list.clone();
        let rules_clone = rules.clone();
        let row_weak = row.downgrade();
        delete_button.connect_clicked(move |_| {
            if let Some(row) = row_weak.upgrade() {
                list_clone.remove(&row);
            }
            rules_clone.borrow_mut().retain(|r| r.id != rule_id);
        });
    }
    row.add_suffix(&delete_button);

    let name_row = adw::EntryRow::builder().title(i18n("Name")).build();
    name_row.set_text(&rule.name);
    {
        let rules_clone = rules.clone();
        let row_weak = row.downgrade();
        let untitled = untitled.clone();
        name_row.connect_changed(move |e| {
            let text = e.text().to_string();
            if let Some(row) = row_weak.upgrade() {
                row.set_title(if text.is_empty() { &untitled } else { &text });
            }
            let mut r = rules_clone.borrow_mut();
            if let Some(rule) = r.iter_mut().find(|r| r.id == rule_id) {
                rule.name = text;
            }
        });
    }
    row.add_row(&name_row);

    let pattern_row = adw::EntryRow::builder()
        .title(i18n("Pattern (regex)"))
        .build();
    pattern_row.set_text(&rule.pattern);
    // The pattern is a regular expression, e.g. (?i)\bINFO\b — not a
    // "'INFO'[r,g,b]"-style literal from another tool (issue #343). The colour
    // is set separately below.
    let pattern_tooltip =
        i18n("Regular expression, for example (?i)\\bINFO\\b. Set the colour in the fields below.");
    highlight_fields::show_pattern_validity(&pattern_row, &rule.pattern, &pattern_tooltip);
    {
        let rules_clone = rules.clone();
        let row_weak = row.downgrade();
        pattern_row.connect_changed(move |e| {
            let text = e.text().to_string();
            highlight_fields::show_pattern_validity(e, &text, &pattern_tooltip);
            if let Some(row) = row_weak.upgrade() {
                row.set_subtitle(&text);
            }
            let mut r = rules_clone.borrow_mut();
            if let Some(rule) = r.iter_mut().find(|r| r.id == rule_id) {
                rule.pattern = text;
            }
        });
    }
    row.add_row(&pattern_row);

    // Drawn as an underline: the overlay cannot recolour the terminal's text.
    let foreground_row = adw::EntryRow::builder()
        .title(highlight_fields::underline_colour_label())
        .build();
    let foreground_text = rule.foreground_color.as_deref().unwrap_or_default();
    foreground_row.set_text(foreground_text);
    foreground_row.set_tooltip_text(Some(&highlight_fields::underline_colour_tooltip()));
    highlight_fields::show_colour_validity(&foreground_row, foreground_text);
    {
        let rules_clone = rules.clone();
        foreground_row.connect_changed(move |e| {
            let text = e.text().to_string();
            highlight_fields::show_colour_validity(e, &text);
            let mut r = rules_clone.borrow_mut();
            if let Some(rule) = r.iter_mut().find(|r| r.id == rule_id) {
                rule.foreground_color = rustconn_core::highlight::normalize_color_input(&text);
            }
        });
    }
    row.add_row(&foreground_row);

    let background_row = adw::EntryRow::builder()
        .title(highlight_fields::background_colour_label())
        .build();
    let background_text = rule.background_color.as_deref().unwrap_or_default();
    background_row.set_text(background_text);
    background_row.set_tooltip_text(Some(&highlight_fields::background_colour_tooltip()));
    highlight_fields::show_colour_validity(&background_row, background_text);
    {
        let rules_clone = rules.clone();
        background_row.connect_changed(move |e| {
            let text = e.text().to_string();
            highlight_fields::show_colour_validity(e, &text);
            let mut r = rules_clone.borrow_mut();
            if let Some(rule) = r.iter_mut().find(|r| r.id == rule_id) {
                rule.background_color = rustconn_core::highlight::normalize_color_input(&text);
            }
        });
    }
    row.add_row(&background_row);

    row
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closing_keeps_openh264_switched_off() {
        let snapshot = rustconn_core::config::ConnectionSettings {
            use_openh264: true,
            ..Default::default()
        };
        assert!(!with_live_openh264(snapshot.clone(), Some(false)).use_openh264);
        // Nothing readable on disk: keep the snapshot.
        assert!(with_live_openh264(snapshot, None).use_openh264);
    }
}
