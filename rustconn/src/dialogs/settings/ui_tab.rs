//! UI settings tab using libadwaita components

use adw::prelude::*;
use gtk4::prelude::*;
use gtk4::{Box as GtkBox, DropDown, StringList};
use libadwaita as adw;
use rustconn_core::config::{
    ColorScheme, RendererPreference, SIDEBAR_ROW_MARGIN_MAX, SIDEBAR_ROW_MARGIN_MIN,
    SIDEBAR_WIDTH_DEFAULT, SIDEBAR_WIDTH_MAX, SIDEBAR_WIDTH_MIN, SessionRestoreSettings,
    SessionToolbarHandlePosition, SidebarFontSize, StartupAction, TabTitleFormat, UiSettings,
    clamp_sidebar_width,
};
use rustconn_core::models::Connection;

use crate::i18n::i18n;

/// Renderer preferences in the order the Rendering combo lists them.
///
/// The combo carries no per-row payload, so the row index is the only link back
/// to the variant — building the model and reading the selection both go through
/// this array so the two cannot drift apart.
const RENDERER_ORDER: [RendererPreference; 3] = [
    RendererPreference::Auto,
    RendererPreference::Gpu,
    RendererPreference::Software,
];

/// URLs behind the tunnel-browser start-page presets, in dropdown order.
///
/// `None` is the trailing "Custom" item, which carries no URL and leaves the
/// entry as the user typed it. Index positions must match the `preset_labels`
/// built in [`create_ui_page`].
const TUNNEL_PRESET_URLS: [Option<&str>; 4] = [
    Some("https://www.google.com"),
    Some("https://duckduckgo.com"),
    Some("https://ifconfig.me"),
    None,
];

/// Dropdown index whose preset URL equals `url`, or the "Custom" index when
/// none matches (so a hand-typed URL shows as Custom rather than Google).
fn tunnel_preset_index_for(url: &str) -> u32 {
    let trimmed = url.trim();
    let custom_index = (TUNNEL_PRESET_URLS.len() - 1) as u32;
    TUNNEL_PRESET_URLS
        .iter()
        .position(|preset| preset.is_some_and(|p| p == trimmed))
        .map_or(custom_index, |i| i as u32)
}

/// The "what the window header and the tabs show" rows, kept together by name.
///
/// The switches used to travel as two adjacent `&adw::SwitchRow` positional
/// arguments of the same type, and one call site passed them in the wrong
/// order — the compiler cannot catch that, a named field can.
#[derive(Clone)]
pub struct WindowTitleRows {
    /// `ui.window_title_shows_connection` — connection name in the WM title.
    pub shows_connection: adw::SwitchRow,
    /// `ui.window_title_shows_path` — group path as the header subtitle.
    pub shows_path: adw::SwitchRow,
    /// `ui.show_header_quick_connect` — Quick Connect button after the
    /// sidebar toggle (issue #606).
    pub quick_connect_button: adw::SwitchRow,
    /// `ui.show_header_search` — Search Connections button (issue #606).
    pub search_button: adw::SwitchRow,
    /// The "Fit to Content" suffix button of the Sidebar width row. The dialog
    /// wires it to the window's measurement (`connect_sidebar_fit`). Kept here
    /// with the other window-chrome rows to avoid one more positional argument
    /// through the dialog.
    pub sidebar_fit_button: gtk4::Button,
    /// `ui.tab_title_format` — what a tab title shows (issue #597); the WM
    /// title follows the tab title.
    pub tab_title_format: adw::ComboRow,
}

/// Creates the UI settings page using AdwPreferencesPage
#[expect(
    clippy::type_complexity,
    reason = "internal helper signature documents the exact tuple layout used by the caller; aliasing would obscure the data flow"
)]
pub fn create_ui_page() -> (
    adw::PreferencesPage,
    GtkBox,
    adw::ComboRow,
    adw::SwitchRow,
    adw::ExpanderRow, // enable_tray_icon
    adw::SwitchRow,
    adw::SwitchRow,
    adw::SwitchRow,
    adw::SpinRow,
    adw::ComboRow,
    adw::SpinRow,
    adw::SwitchRow, // sidebar_drag_resize (#3)
    adw::SwitchRow, // compact_ui
    adw::SwitchRow,
    adw::SwitchRow,
    adw::SwitchRow,
    WindowTitleRows,
    adw::SwitchRow,
    // double_click_opens_new_session
    adw::SwitchRow,
    // auto_hide_sidebar_on_connect (#401)
    adw::SwitchRow,
    adw::SwitchRow,
    // hide_split_pane_hover_controls
    adw::SwitchRow,
    // show_directional_tab_close
    adw::SwitchRow,
    // confirm_close_connected_tab (#505)
    adw::SwitchRow,
    adw::SwitchRow,
    // session_toolbar_handle_position
    adw::ComboRow,
    // open_tunnelled_browser_in_embedded
    adw::SwitchRow,
    // tunnel_browser_start_url
    adw::EntryRow,
    // tunnel start-page presets dropdown
    DropDown,
    // tunnel_browser_command
    adw::EntryRow,
    adw::ComboRow,
    // sidebar_row_margin (issue #379)
    adw::SpinRow,
    // sidebar_font_size (issue #379)
    adw::ComboRow,
) {
    let page = adw::PreferencesPage::builder()
        .title(i18n("Interface"))
        .icon_name("applications-graphics-symbolic")
        .build();

    // === Appearance Group ===
    let appearance_group = adw::PreferencesGroup::builder()
        .title(i18n("Appearance"))
        .build();
    // D6-01: sidebar and remote-viewer toolbar rows live in their own groups
    // (same widgets and load/save, only the container differs).
    let sidebar_group = adw::PreferencesGroup::builder()
        .title(i18n("Sidebar"))
        .build();
    let remote_toolbar_group = adw::PreferencesGroup::builder()
        .title(i18n("Remote viewer toolbar"))
        .build();

    // Color scheme selector
    #[cfg(feature = "adw-1-7")]
    let color_scheme_box = {
        let toggle_group = adw::ToggleGroup::new();
        toggle_group.add(adw::Toggle::builder().label(i18n("System")).build());
        toggle_group.add(adw::Toggle::builder().label(i18n("Light")).build());
        toggle_group.add(adw::Toggle::builder().label(i18n("Dark")).build());
        toggle_group.set_active(0);

        toggle_group.connect_active_notify(|tg| {
            let scheme = match tg.active() {
                1 => ColorScheme::Light,
                2 => ColorScheme::Dark,
                _ => ColorScheme::System,
            };
            crate::app::apply_color_scheme(scheme);
        });

        // Wrap the ToggleGroup in a GtkBox so load/collect can locate it via
        // first_child() — same reparent-safe pattern as the cursor shape/blink
        // toggles. The wrapper IS the suffix added to the row (it must hold the
        // toggle group, not be an empty placeholder), otherwise load cannot
        // sync the segmented control to the saved scheme.
        let wrapper = GtkBox::new(gtk4::Orientation::Horizontal, 0);
        wrapper.set_valign(gtk4::Align::Center);
        wrapper.set_widget_name("color-scheme-toggle-group");
        wrapper.append(&toggle_group);

        let color_scheme_row = adw::ActionRow::builder()
            .title(i18n("Theme"))
            .subtitle(super::search_hints::color_scheme_subtitle())
            .build();
        color_scheme_row.add_suffix(&wrapper);
        appearance_group.add(&color_scheme_row);

        wrapper
    };

    #[cfg(not(feature = "adw-1-7"))]
    let color_scheme_box = {
        let buttons_box = GtkBox::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(0)
            .valign(gtk4::Align::Center)
            .css_classes(["linked"])
            .build();

        let system_btn = gtk4::ToggleButton::builder()
            .label(i18n("System"))
            .active(true)
            .hexpand(true)
            .build();
        let light_btn = gtk4::ToggleButton::builder()
            .label(i18n("Light"))
            .group(&system_btn)
            .hexpand(true)
            .build();
        let dark_btn = gtk4::ToggleButton::builder()
            .label(i18n("Dark"))
            .group(&system_btn)
            .hexpand(true)
            .build();

        buttons_box.append(&system_btn);
        buttons_box.append(&light_btn);
        buttons_box.append(&dark_btn);

        // Apply color scheme on toggle change
        let system_btn_c = system_btn.clone();
        let light_btn_c = light_btn.clone();
        system_btn_c.connect_toggled(move |btn| {
            if btn.is_active() {
                crate::app::apply_color_scheme(ColorScheme::System);
            }
        });
        light_btn_c.connect_toggled(move |btn| {
            if btn.is_active() {
                crate::app::apply_color_scheme(ColorScheme::Light);
            }
        });
        dark_btn.connect_toggled(move |btn| {
            if btn.is_active() {
                crate::app::apply_color_scheme(ColorScheme::Dark);
            }
        });

        let color_scheme_row = adw::ActionRow::builder()
            .title(i18n("Theme"))
            .subtitle(super::search_hints::color_scheme_subtitle())
            .build();
        color_scheme_row.add_suffix(&buttons_box);
        appearance_group.add(&color_scheme_row);

        buttons_box
    };

    // Language selector dropdown
    let languages = crate::i18n::available_languages();
    let display_names: Vec<&str> = languages.iter().map(|(_, name)| *name).collect();
    let string_list = StringList::new(&display_names);
    let language_row = adw::ComboRow::builder()
        .title(i18n("Language"))
        .subtitle(i18n("Restart required to apply"))
        .model(&string_list)
        .build();
    let language_dropdown = language_row.clone();
    appearance_group.add(&language_row);

    // Renderer selector. GTK reads GSK_RENDERER while it realises the first
    // surface, so a change can only take effect on the next start — same
    // constraint as the language above, hence the same subtitle.
    let renderer_labels: Vec<String> = RENDERER_ORDER
        .iter()
        .map(|preference| i18n(preference.display_name()))
        .collect();
    let renderer_label_refs: Vec<&str> = renderer_labels.iter().map(String::as_str).collect();
    let renderer_row = adw::ComboRow::builder()
        .title(i18n("Rendering"))
        .subtitle(i18n("Restart required to apply"))
        .model(&StringList::new(&renderer_label_refs))
        .build();
    appearance_group.add(&renderer_row);

    // Sidebar width (issue #3): the one width value; the drag toggle below
    // rewrites the same value within the same range.
    let sidebar_width_row = adw::SpinRow::builder()
        .title(i18n("Sidebar width"))
        .subtitle(i18n("Width of the connection sidebar in pixels"))
        .adjustment(&gtk4::Adjustment::new(
            f64::from(SIDEBAR_WIDTH_DEFAULT),
            f64::from(SIDEBAR_WIDTH_MIN),
            f64::from(SIDEBAR_WIDTH_MAX),
            10.0,
            50.0,
            0.0,
        ))
        .build();
    // One-shot: writes the width the visible names need into the row above,
    // so the number on screen is always the width that gets saved. The
    // measurement lives with the window (`SettingsDialog::connect_sidebar_fit`).
    let sidebar_fit_button = gtk4::Button::builder()
        .icon_name("zoom-fit-best-symbolic")
        .tooltip_text(i18n("Fit to Content"))
        .valign(gtk4::Align::Center)
        .css_classes(["flat"])
        .build();
    sidebar_fit_button
        .update_property(&[gtk4::accessible::Property::Label(&i18n("Fit to Content"))]);
    sidebar_width_row.add_suffix(&sidebar_fit_button);
    sidebar_group.add(&sidebar_width_row);

    // Opt-in: let the user resize the sidebar by dragging its inner edge.
    // Off by default — libadwaita's adaptive sidebar has no draggable edge,
    // so it is a deliberate choice, not the default (#3).
    let sidebar_drag_resize = adw::SwitchRow::builder()
        .title(i18n("Resize sidebar by dragging"))
        .subtitle(i18n("Drag the sidebar's edge to change the width above"))
        .build();
    sidebar_group.add(&sidebar_drag_resize);

    // Compact interface toggle — denser header bar, tabs and buttons.
    // Live preview: applies the .compact CSS class to all windows on toggle,
    // so the user sees the effect before closing the dialog.
    let compact_ui = adw::SwitchRow::builder()
        .title(i18n("Compact interface"))
        .subtitle(i18n(
            "Reduce header bar, tab bar, and toolbar height for a denser layout. Applied instantly",
        ))
        .build();
    sidebar_group.add(&compact_ui);
    compact_ui.connect_active_notify(|row| crate::app::set_compact_pref(row.is_active()));

    // Reveal-on-hover for the floating session toolbar. The handle sits at the
    // top centre of an embedded RDP/VNC view, so aiming at the remote window's
    // own title bar or close button opens a panel over the very spot being
    // aimed at. Turning this off keeps the handle and every action — it just
    // asks for a click.
    let reveal_toolbar_on_hover = adw::SwitchRow::builder()
        .title(i18n("Open session toolbar on hover"))
        .subtitle(i18n(
            "Reveal the floating viewer toolbar (RDP, VNC and the embedded browser) from its handle on the top edge of the pane when the pointer touches it. When off, the handle must be clicked. Does not affect terminal sessions, which have no floating toolbar",
        ))
        .build();
    remote_toolbar_group.add(&reveal_toolbar_on_hover);

    // Where the compacted session-toolbar handle sits while auto-hidden. Top
    // centre (the default) is where the remote's own title bar and the embedded
    // browser's tab row live; the other positions move the handle off that spot.
    let handle_position_labels = [
        i18n("Top centre"),
        i18n("Top left"),
        i18n("Top right"),
        i18n("Bottom centre"),
        i18n("Bottom left"),
        i18n("Bottom right"),
    ];
    let handle_position_label_refs: Vec<&str> =
        handle_position_labels.iter().map(String::as_str).collect();
    let session_toolbar_handle_position = adw::ComboRow::builder()
        .title(i18n("Session toolbar position"))
        .subtitle(i18n(
            "Handle position in RDP, VNC and browser sessions opened afterwards",
        ))
        .model(&StringList::new(&handle_position_label_refs))
        .build();
    remote_toolbar_group.add(&session_toolbar_handle_position);

    // Sidebar row spacing (issue #379) — per-side vertical padding of each
    // connection row, 0–12px. Independent of Compact (which governs chrome):
    // this is the real density lever for users with hundreds of hosts. Live
    // preview via set_sidebar_density_prefs on every value change.
    let sidebar_row_margin_row = adw::SpinRow::builder()
        .title(i18n("Sidebar row spacing"))
        .subtitle(i18n(
            "Vertical space above and below each connection row, in pixels. Lower values fit more hosts on screen. Applied instantly",
        ))
        .adjustment(&gtk4::Adjustment::new(
            7.0,
            f64::from(rustconn_core::config::settings::SIDEBAR_ROW_MARGIN_MIN),
            f64::from(rustconn_core::config::settings::SIDEBAR_ROW_MARGIN_MAX),
            1.0,
            2.0,
            0.0,
        ))
        .build();
    sidebar_group.add(&sidebar_row_margin_row);

    // Sidebar text size (issue #379) — scales only the row label.
    let sidebar_font_size_row = adw::ComboRow::builder()
        .title(i18n("Sidebar text size"))
        .subtitle(i18n(
            "Font size of the connection names in the sidebar. Applied instantly",
        ))
        .model(&gtk4::StringList::new(&[
            &i18n(SidebarFontSize::Small.display_name()),
            &i18n(SidebarFontSize::Medium.display_name()),
            &i18n(SidebarFontSize::Large.display_name()),
        ]))
        .build();
    sidebar_group.add(&sidebar_font_size_row);

    // Live preview: the slider feeds the row margin, the dropdown feeds the
    // font class, both into the one apply function. The dropdown's selected
    // index maps Small=0 / Medium=1 / Large=2 (SidebarFontSize::from_index).
    {
        let font_row = sidebar_font_size_row.clone();
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "SpinRow value is clamped to 0..=12 by its adjustment"
        )]
        sidebar_row_margin_row.connect_value_notify(move |row| {
            let margin = row.value().round() as u32;
            let font = SidebarFontSize::from_index(font_row.selected()).css_class();
            crate::app::set_sidebar_density_prefs(margin, font);
        });
    }
    {
        let margin_row = sidebar_row_margin_row.clone();
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "SpinRow value is clamped to 0..=12 by its adjustment"
        )]
        sidebar_font_size_row.connect_selected_notify(move |row| {
            let margin = margin_row.value().round() as u32;
            let font = SidebarFontSize::from_index(row.selected()).css_class();
            crate::app::set_sidebar_density_prefs(margin, font);
        });
    }

    // Send terminal control shortcuts to the session toggle — when on, the
    // focus-based accelerator suspend is active (single-Ctrl chords reach the
    // focused terminal/viewer instead of the app); when off, accelerators stay
    // always-active (the old behavior). Independent of the global passthrough.
    let terminal_passthrough_ctrl = adw::SwitchRow::builder()
        .title(i18n("Send terminal control shortcuts to the session"))
        .subtitle(i18n(
            "While a terminal or remote viewer is focused, let Ctrl+F/P/N and similar chords reach the session instead of the app",
        ))
        .build();
    // Added to the Keyboard Passthrough group by `create_keybindings_page`.

    // Global keyboard passthrough: remembers the Ctrl+Shift+Backspace toggle
    // state across restarts so users working primarily in TUI applications
    // don't need to re-enable it every session (issue #274 follow-up).
    let keyboard_passthrough = adw::SwitchRow::builder()
        .title(i18n("Remember keyboard passthrough"))
        .subtitle(i18n(
            "Restore the passthrough state (Ctrl+Shift+Backspace) on the next start",
        ))
        .build();

    let remote_desktop_auto_capture_shortcuts = adw::SwitchRow::builder()
        .title(i18n("Auto-capture shortcuts in remote desktop"))
        .subtitle(i18n(
            "Forward Alt+Tab, Super and other desktop shortcuts to Windows RDP and VNC sessions while focused",
        ))
        .build();

    page.add(&appearance_group);
    page.add(&sidebar_group);
    page.add(&remote_toolbar_group);

    // === Window Group ===
    let window_group = adw::PreferencesGroup::builder()
        .title(i18n("Window"))
        .build();

    let remember_geometry = adw::SwitchRow::builder()
        .title(i18n("Remember size"))
        .subtitle(i18n("Restore window geometry on startup"))
        .build();
    window_group.add(&remember_geometry);

    // What a connection's tab title shows next to its name (issue #597), so
    // same-named connections in different folders can be told apart. Global
    // only; the sidebar is unchanged. Rows follow `TabTitleFormat::ALL`.
    let tab_title_format = adw::ComboRow::builder()
        .title(i18n("Tab Title"))
        .subtitle(i18n(
            "How tabs name a connection. The window title follows the tab, and the tab tooltip always shows the full folder path",
        ))
        .model(&StringList::new(&[
            &i18n("Connection name"),
            &i18n("Parent folder / Connection name"),
            &i18n("Full folder path / Connection name"),
            &i18n("Connection name / Host name"),
        ]))
        .build();
    window_group.add(&tab_title_format);

    // Show the active connection name in the window title (issue #211).
    // Off by default for privacy — the name is otherwise exposed in the taskbar,
    // window list, and screen shares. Helps time-tracking tools identify work.
    let window_title_shows_connection = adw::SwitchRow::builder()
        .title(i18n("Show connection in window title"))
        .subtitle(i18n(
            "Append the active connection name to the window title, so time-tracking tools can identify it",
        ))
        .build();
    window_group.add(&window_title_shows_connection);

    let window_title_shows_path = adw::SwitchRow::builder()
        .title(i18n("Show hierarchy path in header"))
        .subtitle(i18n(
            "Show the groups that contain the active connection below the window title",
        ))
        .build();
    window_group.add(&window_title_shows_path);
    let quick_connect_button = adw::SwitchRow::builder()
        .title(i18n("Show Quick Connect button in header"))
        .subtitle(i18n("Add a Quick Connect button after the sidebar button"))
        .build();
    window_group.add(&quick_connect_button);
    let search_button = adw::SwitchRow::builder()
        .title(i18n("Show Search Connections button in header"))
        .subtitle(i18n(
            "Search saved and recent connections without showing the sidebar",
        ))
        .build();
    window_group.add(&search_button);

    // Show connection name as a compact header on each split-view pane (issue #277).
    // On by default (#355): the header also serves as the drag handle for moving a
    // pane between panels/tabs, and is helpful when 3+ panes are open side by side
    // and the color indicator alone is not enough to tell them apart at a glance.
    let show_split_pane_labels = adw::SwitchRow::builder()
        .title(i18n("Show connection name in split panes"))
        .subtitle(i18n(
            "Display a compact header with the connection name at the top of each split-view pane",
        ))
        .build();
    window_group.add(&show_split_pane_labels);

    // Hide the hover-reveal corner controls (close/detach arrow) on split
    // panes (issue #374). Off by default — the hover arrow is shown. Users who
    // find it distracting hide it here; the pane header and the sidebar
    // connection menu still offer close/detach. Independent of the labels row
    // above: both have their own switch and neither hides the other.
    let hide_split_pane_hover_controls = adw::SwitchRow::builder()
        .title(i18n("Hide hover controls in split panes"))
        .subtitle(i18n(
            "Hide the reveal arrow with the close/detach/reconnect buttons at the middle of the right edge of every split-view pane (all protocols). Close and detach stay reachable from the pane menu (Shift+F10) and the sidebar",
        ))
        .build();
    window_group.add(&hide_split_pane_hover_controls);

    // Show the directional "Close to the Left" / "Close to the Right" items in
    // the tab context menu. Off by default: they serve a narrow workflow and,
    // shown always, lengthen the menu for everyone, so the default menu stays
    // short the way GNOME's own apps keep theirs.
    let show_directional_tab_close = adw::SwitchRow::builder()
        .title(i18n("Show directional tab-close items"))
        .subtitle(i18n(
            "Add \"Close to the Left\" and \"Close to the Right\" to the tab menu's close options",
        ))
        .build();
    window_group.add(&show_directional_tab_close);

    // Ask before closing a tab whose session is connected (issue #505). On by
    // default, because ending a live session by a stray click or Ctrl+W loses
    // work that a question would have saved.
    let confirm_close_connected_tab = adw::SwitchRow::builder()
        .title(i18n("Confirm before closing a connected tab"))
        .subtitle(i18n(
            "Ask first when closing a tab with a live session, or a local shell that is running a command. Connecting and disconnected tabs and idle local shells close without asking",
        ))
        .build();
    window_group.add(&confirm_close_connected_tab);

    page.add(&window_group);

    // === Connections Group ===
    let connections_group = adw::PreferencesGroup::builder()
        .title(i18n("Connections"))
        .description(i18n("Behavior when opening a connection from the sidebar"))
        .build();

    // Double-click behavior (issue #242). Off by default keeps the smart
    // double-click: an already-open session is focused instead of duplicated.
    let double_click_opens_new_session = adw::SwitchRow::builder()
        .title(i18n("Open a new session on every double-click"))
        .subtitle(i18n(
            "Double-clicking a connection always starts another session instead of focusing the one already open",
        ))
        .build();
    connections_group.add(&double_click_opens_new_session);

    // Auto-hide the sidebar when a session opens (issue #401). Off by default so
    // existing users keep today's behaviour; the sidebar returns when the last
    // session closes or when the user reveals it with the toggle.
    let auto_hide_sidebar_on_connect = adw::SwitchRow::builder()
        .title(i18n("Auto-hide the sidebar on connect"))
        .subtitle(i18n(
            "Hide the connection list when a session opens, to free space. It returns when you show it again or when the last session closes",
        ))
        .build();
    sidebar_group.add(&auto_hide_sidebar_on_connect);

    // "Open Browser via Tunnel" (SSH context menu) target browser.
    let open_tunnelled_browser_in_embedded = adw::SwitchRow::builder()
        .title(i18n("Open tunnelled browser in the embedded browser"))
        .subtitle(i18n(
            "‘Open Browser via Tunnel’ uses the in-app browser; turn off to launch an external Chromium browser in incognito mode instead",
        ))
        .build();
    connections_group.add(&open_tunnelled_browser_in_embedded);

    // Start page for the tunnelled browser. The EntryRow holds the actual value
    // (what gets saved); a presets dropdown beside it just fills the entry with
    // one of the common choices for convenience.
    let tunnel_start_url_row = adw::EntryRow::builder()
        .title(i18n("Tunnelled browser start page"))
        .build();
    tunnel_start_url_row.set_show_apply_button(false);

    // Index order must match TUNNEL_PRESET_URLS below; the last item, "Custom",
    // carries no preset URL and just leaves the entry as the user typed it.
    let preset_labels = [
        i18n("Google"),
        i18n("DuckDuckGo"),
        i18n("ifconfig.me (show exit IP)"),
        i18n("Custom"),
    ];
    let preset_refs: Vec<&str> = preset_labels.iter().map(String::as_str).collect();
    let tunnel_start_preset = DropDown::builder()
        .model(&StringList::new(&preset_refs))
        .valign(gtk4::Align::Center)
        .tooltip_text(i18n(
            "Fill in a common start page, or Custom to type your own",
        ))
        .build();
    // The matching preset is selected later in load_ui_settings, once the saved
    // URL is known. Here we only wire the fill-on-select behaviour.
    {
        let entry = tunnel_start_url_row.clone();
        tunnel_start_preset.connect_selected_notify(move |combo| {
            if let Some(Some(url)) = TUNNEL_PRESET_URLS.get(combo.selected() as usize) {
                entry.set_text(url);
            }
            // "Custom" (None) leaves the entry untouched.
        });
    }
    tunnel_start_url_row.add_suffix(&tunnel_start_preset);
    connections_group.add(&tunnel_start_url_row);

    // External browser command for the tunnelled browser — the counterpart to a
    // Web connection's "Custom Browser" command. Empty means auto-detect. Only
    // relevant when the switch above is off (external browser).
    let tunnel_browser_command_row = adw::EntryRow::builder()
        .title(i18n("External browser command (tunnelled)"))
        .build();
    tunnel_browser_command_row.set_show_apply_button(false);
    tunnel_browser_command_row.set_tooltip_text(Some(&i18n(
        "Command or path to a Chromium-based browser for the external tunnelled browser (e.g. chromium, brave-browser). Leave empty to auto-detect.",
    )));
    connections_group.add(&tunnel_browser_command_row);
    // The command only matters while the embedded browser is not used.
    {
        let command_row = tunnel_browser_command_row.clone();
        open_tunnelled_browser_in_embedded.connect_active_notify(move |row| {
            command_row.set_sensitive(!row.is_active());
        });
    }

    page.add(&connections_group);

    // === Startup Group ===
    let startup_group = adw::PreferencesGroup::builder()
        .title(i18n("Startup"))
        .description(i18n("Action to perform when the application starts"))
        .build();

    // Startup action dropdown — populated with connections in load_ui_settings
    let startup_action_row = adw::ComboRow::builder()
        .title(i18n("On startup"))
        .subtitle(i18n("Open session automatically"))
        .model(&StringList::new(&[
            &i18n("Do Nothing"),
            &i18n("Local Shell"),
        ]))
        .build();
    // The list grows with one entry per saved connection, so give it the same
    // type-to-search the jump-host picker has. A ComboRow needs an expression to
    // match against before enable_search shows anything but a dead box.
    crate::dialogs::widgets::enable_combo_row_search(&startup_action_row);
    let startup_action_dropdown = startup_action_row.clone();
    startup_group.add(&startup_action_row);

    // Show Welcome tab on startup switch (issue #232)
    let show_welcome_switch = adw::SwitchRow::builder()
        .title(i18n("Show Welcome tab"))
        .subtitle(i18n("Display Welcome tab when no session opens at startup"))
        .build();
    startup_group.add(&show_welcome_switch);

    page.add(&startup_group);

    // === System Tray Group (collapsible) ===
    let tray_group = adw::PreferencesGroup::builder()
        .description(i18n("Requires desktop environment with tray support"))
        .build();

    // The enable switch sits on the expander row itself, so it is visible
    // without expanding; the row holds only the sub-options.
    let enable_tray_icon = adw::ExpanderRow::builder()
        .title(i18n("System Tray"))
        .subtitle(i18n("Restart required to apply"))
        .show_enable_switch(true)
        .build();
    let tray_expander = enable_tray_icon.clone();

    let minimize_to_tray = adw::SwitchRow::builder()
        .title(i18n("Minimize to tray"))
        .subtitle(i18n("Hide window instead of closing"))
        .build();
    tray_expander.add_row(&minimize_to_tray);

    // Make minimize_to_tray sensitive based on enable_tray_icon
    let minimize_to_tray_clone = minimize_to_tray.clone();
    enable_tray_icon.connect_enable_expansion_notify(move |row| {
        minimize_to_tray_clone.set_sensitive(row.enables_expansion());
    });

    tray_group.add(&tray_expander);
    page.add(&tray_group);

    // === Session Restore Group (collapsible) ===
    let session_group = adw::PreferencesGroup::builder().build();

    let session_expander = adw::ExpanderRow::builder()
        .title(i18n("Session Restore"))
        .subtitle(i18n("Restore previous connections on startup"))
        .show_enable_switch(false)
        .build();

    let session_restore_enabled = adw::SwitchRow::builder()
        .title(i18n("Enabled"))
        .subtitle(i18n("Reconnect to previous sessions on startup"))
        .build();
    session_expander.add_row(&session_restore_enabled);

    let prompt_on_restore = adw::SwitchRow::builder()
        .title(i18n("Ask first"))
        .subtitle(i18n("Prompt before restoring sessions"))
        .build();
    session_expander.add_row(&prompt_on_restore);

    let max_age_row = adw::SpinRow::builder()
        .title(i18n("Max age"))
        .subtitle(i18n("Hours before sessions expire"))
        .adjustment(&gtk4::Adjustment::new(24.0, 1.0, 168.0, 1.0, 24.0, 0.0))
        .build();
    session_expander.add_row(&max_age_row);

    // Make session options sensitive based on session_restore_enabled
    let prompt_on_restore_clone = prompt_on_restore.clone();
    let max_age_row_clone = max_age_row.clone();
    session_restore_enabled.connect_active_notify(move |row| {
        let active = row.is_active();
        prompt_on_restore_clone.set_sensitive(active);
        max_age_row_clone.set_sensitive(active);
    });

    session_group.add(&session_expander);
    page.add(&session_group);

    (
        page,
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
        WindowTitleRows {
            shows_connection: window_title_shows_connection,
            shows_path: window_title_shows_path,
            quick_connect_button,
            search_button,
            sidebar_fit_button,
            tab_title_format,
        },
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
        // Last so that the neighbouring positional arguments in load/collect
        // are SwitchRows: a ComboRow cannot be swapped with one by mistake.
        renderer_row,
        // Sidebar density controls (issue #379), appended at the end to keep the
        // existing positional layout stable.
        sidebar_row_margin_row,
        sidebar_font_size_row,
    )
}

/// Connection entry in the startup action dropdown.
///
/// Indices 0 and 1 are reserved for "Do Nothing" and "Local Shell".
/// Indices 2+ map to connections sorted alphabetically.
struct StartupConnectionEntry {
    id: uuid::Uuid,
    display_name: String,
}

/// Builds the sorted list of connections for the startup dropdown.
fn build_startup_entries(connections: &[&Connection]) -> Vec<StartupConnectionEntry> {
    let mut entries: Vec<StartupConnectionEntry> = connections
        .iter()
        .map(|c| StartupConnectionEntry {
            id: c.id,
            display_name: format!("{} ({})", c.name, c.protocol),
        })
        .collect();
    entries.sort_by(|a, b| {
        a.display_name
            .to_lowercase()
            .cmp(&b.display_name.to_lowercase())
    });
    entries
}

/// Loads UI settings into UI controls
#[expect(
    clippy::too_many_arguments,
    reason = "function parameters mirror upstream API or struct fields 1:1; bundling into a struct only restates the field list"
)]
pub fn load_ui_settings(
    color_scheme_box: &GtkBox,
    language_dropdown: &adw::ComboRow,
    remember_geometry: &adw::SwitchRow,
    enable_tray_icon: &adw::ExpanderRow,
    minimize_to_tray: &adw::SwitchRow,
    session_restore_enabled: &adw::SwitchRow,
    prompt_on_restore: &adw::SwitchRow,
    max_age_row: &adw::SpinRow,
    startup_action_dropdown: &adw::ComboRow,
    sidebar_drag_resize: &adw::SwitchRow,
    sidebar_width_row: &adw::SpinRow,
    compact_ui: &adw::SwitchRow,
    terminal_passthrough_ctrl: &adw::SwitchRow,
    keyboard_passthrough: &adw::SwitchRow,
    remote_desktop_auto_capture_shortcuts: &adw::SwitchRow,
    window_title: &WindowTitleRows,
    show_welcome_switch: &adw::SwitchRow,
    double_click_opens_new_session: &adw::SwitchRow,
    auto_hide_sidebar_on_connect: &adw::SwitchRow,
    show_split_pane_labels: &adw::SwitchRow,
    hide_split_pane_hover_controls: &adw::SwitchRow,
    show_directional_tab_close: &adw::SwitchRow,
    confirm_close_connected_tab: &adw::SwitchRow,
    reveal_toolbar_on_hover: &adw::SwitchRow,
    session_toolbar_handle_position: &adw::ComboRow,
    open_tunnelled_browser_in_embedded: &adw::SwitchRow,
    tunnel_start_url_row: &adw::EntryRow,
    tunnel_start_preset: &DropDown,
    tunnel_browser_command_row: &adw::EntryRow,
    renderer_row: &adw::ComboRow,
    sidebar_row_margin_row: &adw::SpinRow,
    sidebar_font_size_row: &adw::ComboRow,
    settings: &UiSettings,
    connections: &[&Connection],
) {
    let target_index = match settings.color_scheme {
        ColorScheme::System => 0,
        ColorScheme::Light => 1,
        ColorScheme::Dark => 2,
    };

    // Set the color scheme toggle to the saved value
    #[cfg(feature = "adw-1-7")]
    {
        // The wrapper GtkBox holds the AdwToggleGroup as its only child.
        // Syncing it keeps the segmented control in step with the saved scheme.
        if let Some(child) = color_scheme_box.first_child()
            && let Ok(toggle_group) = child.downcast::<adw::ToggleGroup>()
        {
            toggle_group.set_active(u32::try_from(target_index).unwrap_or(0));
        }
    }
    #[cfg(not(feature = "adw-1-7"))]
    {
        // The color_scheme_box is the linked ToggleButton container
        let mut child = color_scheme_box.first_child();
        let mut i = 0;
        while let Some(widget) = child {
            if i == target_index {
                if let Ok(btn) = widget.downcast::<gtk4::ToggleButton>() {
                    btn.set_active(true);
                }
                break;
            }
            child = widget.next_sibling();
            i += 1;
        }
    }
    crate::app::apply_color_scheme(settings.color_scheme);

    // Set language dropdown to saved language
    let languages = crate::i18n::available_languages();
    let lang_index = languages
        .iter()
        .position(|(code, _)| *code == settings.language)
        .unwrap_or(0); // Default to "System" if not found
    language_dropdown.set_selected(lang_index as u32);

    remember_geometry.set_active(settings.remember_window_geometry);
    enable_tray_icon.set_enable_expansion(settings.enable_tray_icon);
    minimize_to_tray.set_active(settings.minimize_to_tray);
    minimize_to_tray.set_sensitive(settings.enable_tray_icon);

    session_restore_enabled.set_active(settings.session_restore.enabled);
    prompt_on_restore.set_active(settings.session_restore.prompt_on_restore);
    max_age_row.set_value(f64::from(settings.session_restore.max_age_hours));

    prompt_on_restore.set_sensitive(settings.session_restore.enabled);
    max_age_row.set_sensitive(settings.session_restore.enabled);

    // Load the one sidebar width (issue #3): the saved value, or the default
    // when it is unset or out of range — the same width the window applies.
    sidebar_width_row.set_value(f64::from(settings.effective_sidebar_width()));
    sidebar_drag_resize.set_active(settings.sidebar_drag_resize);

    // Load compact interface — apply CSS immediately so it persists at startup.
    compact_ui.set_active(settings.compact_ui);
    crate::app::set_compact_pref(settings.compact_ui);

    terminal_passthrough_ctrl.set_active(settings.terminal_passthrough_ctrl);
    keyboard_passthrough.set_active(settings.keyboard_passthrough);
    remote_desktop_auto_capture_shortcuts
        .set_active(settings.remote_desktop_auto_capture_shortcuts);

    window_title
        .shows_connection
        .set_active(settings.window_title_shows_connection);
    window_title
        .shows_path
        .set_active(settings.window_title_shows_path);
    window_title
        .quick_connect_button
        .set_active(settings.show_header_quick_connect);
    window_title
        .search_button
        .set_active(settings.show_header_search);
    window_title
        .tab_title_format
        .set_selected(settings.tab_title_format.to_index());

    show_welcome_switch.set_active(settings.show_welcome_on_startup);

    double_click_opens_new_session.set_active(settings.double_click_opens_new_session);
    auto_hide_sidebar_on_connect.set_active(settings.auto_hide_sidebar_on_connect);

    open_tunnelled_browser_in_embedded.set_active(settings.open_tunnelled_browser_in_embedded);
    tunnel_start_url_row.set_text(&settings.tunnel_browser_start_url);
    tunnel_start_preset.set_selected(tunnel_preset_index_for(&settings.tunnel_browser_start_url));
    tunnel_browser_command_row.set_text(&settings.tunnel_browser_command);

    show_split_pane_labels.set_active(settings.show_split_pane_labels);
    hide_split_pane_hover_controls.set_active(settings.hide_split_pane_hover_controls);
    show_directional_tab_close.set_active(settings.show_directional_tab_close);
    confirm_close_connected_tab.set_active(settings.confirm_close_connected_tab);

    // Same shape as the compact toggle above: push the stored value into the
    // process preference too, so a session opened straight after startup gets
    // the saved behaviour without waiting for the dialog to be saved.
    reveal_toolbar_on_hover.set_active(settings.reveal_session_toolbar_on_hover);
    crate::app::set_reveal_toolbar_on_hover(settings.reveal_session_toolbar_on_hover);
    session_toolbar_handle_position.set_selected(handle_position_to_index(
        settings.session_toolbar_handle_position,
    ));
    crate::app::set_session_toolbar_handle_position(settings.session_toolbar_handle_position);
    // Sync the Rendering combo with the saved preference. An unknown variant
    // (a config from a newer build) falls back to the first row, Automatic.
    let renderer_index = RENDERER_ORDER
        .iter()
        .position(|preference| *preference == settings.renderer)
        .unwrap_or(0);
    renderer_row.set_selected(u32::try_from(renderer_index).unwrap_or(0));

    // Sidebar density (issue #379): load the slider + dropdown, then apply so
    // the sidebar reflects the saved values the moment Preferences opens.
    sidebar_row_margin_row.set_value(f64::from(
        settings
            .sidebar_row_margin
            .clamp(SIDEBAR_ROW_MARGIN_MIN, SIDEBAR_ROW_MARGIN_MAX),
    ));
    sidebar_font_size_row.set_selected(settings.sidebar_font_size.to_index());
    crate::app::set_sidebar_density_prefs(
        settings
            .sidebar_row_margin
            .clamp(SIDEBAR_ROW_MARGIN_MIN, SIDEBAR_ROW_MARGIN_MAX),
        settings.sidebar_font_size.css_class(),
    );

    // Populate startup action dropdown with connections
    let entries = build_startup_entries(connections);
    let mut labels: Vec<String> = vec![i18n("Do Nothing"), i18n("Local Shell")];
    for entry in &entries {
        labels.push(entry.display_name.clone());
    }
    let label_refs: Vec<&str> = labels.iter().map(String::as_str).collect();
    startup_action_dropdown.set_model(Some(&StringList::new(&label_refs)));

    // Select the current startup action
    let selected = match &settings.startup_action {
        StartupAction::None | StartupAction::RdpFile(_) | StartupAction::VvFile(_) => 0,
        StartupAction::LocalShell => 1,
        StartupAction::Connection(id) => entries
            .iter()
            .position(|e| e.id == *id)
            .map_or(0, |pos| pos + 2),
    };
    #[expect(
        clippy::cast_possible_truncation,
        reason = "value range fits the target type by construction in this code path"
    )]
    startup_action_dropdown.set_selected(selected as u32);
}

/// Collects UI settings from UI controls
#[expect(
    clippy::too_many_arguments,
    reason = "function parameters mirror upstream API or struct fields 1:1; bundling into a struct only restates the field list"
)]
pub fn collect_ui_settings(
    color_scheme_box: &GtkBox,
    language_dropdown: &adw::ComboRow,
    remember_geometry: &adw::SwitchRow,
    enable_tray_icon: &adw::ExpanderRow,
    minimize_to_tray: &adw::SwitchRow,
    session_restore_enabled: &adw::SwitchRow,
    prompt_on_restore: &adw::SwitchRow,
    max_age_row: &adw::SpinRow,
    startup_action_dropdown: &adw::ComboRow,
    sidebar_drag_resize: &adw::SwitchRow,
    sidebar_width_row: &adw::SpinRow,
    compact_ui: &adw::SwitchRow,
    terminal_passthrough_ctrl: &adw::SwitchRow,
    keyboard_passthrough: &adw::SwitchRow,
    remote_desktop_auto_capture_shortcuts: &adw::SwitchRow,
    window_title: &WindowTitleRows,
    show_welcome_switch: &adw::SwitchRow,
    double_click_opens_new_session: &adw::SwitchRow,
    auto_hide_sidebar_on_connect: &adw::SwitchRow,
    show_split_pane_labels: &adw::SwitchRow,
    hide_split_pane_hover_controls: &adw::SwitchRow,
    show_directional_tab_close: &adw::SwitchRow,
    confirm_close_connected_tab: &adw::SwitchRow,
    reveal_toolbar_on_hover: &adw::SwitchRow,
    session_toolbar_handle_position: &adw::ComboRow,
    open_tunnelled_browser_in_embedded: &adw::SwitchRow,
    tunnel_start_url_row: &adw::EntryRow,
    tunnel_browser_command_row: &adw::EntryRow,
    renderer_row: &adw::ComboRow,
    sidebar_row_margin_row: &adw::SpinRow,
    sidebar_font_size_row: &adw::ComboRow,
    connections: &[&Connection],
) -> UiSettings {
    let mut selected_scheme = ColorScheme::System;
    // Read color scheme from StyleManager (the widget applies changes live)
    let _ = color_scheme_box; // marker only
    let style_manager = adw::StyleManager::default();
    if style_manager.color_scheme() == adw::ColorScheme::ForceLight {
        selected_scheme = ColorScheme::Light;
    } else if style_manager.color_scheme() == adw::ColorScheme::ForceDark {
        selected_scheme = ColorScheme::Dark;
    }

    // Get selected language code
    let languages = crate::i18n::available_languages();
    let lang_idx = language_dropdown.selected() as usize;
    let language = languages
        .get(lang_idx)
        .map_or_else(|| "system".to_string(), |(code, _)| (*code).to_string());

    // Resolve startup action from dropdown index
    let entries = build_startup_entries(connections);
    let startup_idx = startup_action_dropdown.selected() as usize;
    let startup_action = match startup_idx {
        0 => StartupAction::None,
        1 => StartupAction::LocalShell,
        n => entries
            .get(n - 2)
            .map_or(StartupAction::None, |e| StartupAction::Connection(e.id)),
    };

    // Resolve the renderer preference from the combo's row index.
    let renderer = RENDERER_ORDER
        .get(renderer_row.selected() as usize)
        .copied()
        .unwrap_or_default();

    UiSettings {
        color_scheme: selected_scheme,
        renderer,
        language,
        remember_window_geometry: remember_geometry.is_active(),
        window_width: None,
        window_height: None,
        window_maximized: false,
        sidebar_width: Some(clamp_sidebar_width(sidebar_width_row.value().round() as i32)),
        sidebar_drag_resize: sidebar_drag_resize.is_active(),
        enable_tray_icon: enable_tray_icon.enables_expansion(),
        minimize_to_tray: minimize_to_tray.is_active(),
        expanded_groups: std::collections::HashSet::new(),
        session_restore: SessionRestoreSettings {
            enabled: session_restore_enabled.is_active(),
            prompt_on_restore: prompt_on_restore.is_active(),
            #[expect(
                clippy::cast_sign_loss,
                reason = "value is non-negative by construction in this code path"
            )]
            max_age_hours: max_age_row.value().max(0.0) as u32,
        },
        search_history: Vec::new(), // Preserve existing history from current settings
        saved_searches: Vec::new(), // Preserved by the caller, like the history
        startup_action,
        // Retired settings with no row any more; the caller copies the stored
        // values back so a save never rewrites what an older build left.
        color_tabs_by_protocol: false,
        show_protocol_filters: false,
        compact_auto: false,
        show_smart_folders: false, // Preserved via toggle button, not settings dialog
        compact_ui: compact_ui.is_active(),
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "slider value is clamped to the 0..=12 range by its adjustment"
        )]
        sidebar_row_margin: (sidebar_row_margin_row.value().round() as u32)
            .clamp(SIDEBAR_ROW_MARGIN_MIN, SIDEBAR_ROW_MARGIN_MAX),
        sidebar_font_size: SidebarFontSize::from_index(sidebar_font_size_row.selected()),
        terminal_passthrough_ctrl: terminal_passthrough_ctrl.is_active(),
        window_title_shows_connection: window_title.shows_connection.is_active(),
        window_title_shows_path: window_title.shows_path.is_active(),
        show_header_quick_connect: window_title.quick_connect_button.is_active(),
        show_header_search: window_title.search_button.is_active(),
        tab_title_format: TabTitleFormat::from_index(window_title.tab_title_format.selected()),
        show_welcome_on_startup: show_welcome_switch.is_active(),
        double_click_opens_new_session: double_click_opens_new_session.is_active(),
        auto_hide_sidebar_on_connect: auto_hide_sidebar_on_connect.is_active(),
        open_tunnelled_browser_in_embedded: open_tunnelled_browser_in_embedded.is_active(),
        tunnel_browser_start_url: tunnel_start_url_row.text().to_string(),
        tunnel_browser_command: tunnel_browser_command_row.text().to_string(),
        show_split_pane_labels: show_split_pane_labels.is_active(),
        hide_split_pane_hover_controls: hide_split_pane_hover_controls.is_active(),
        show_directional_tab_close: show_directional_tab_close.is_active(),
        confirm_close_connected_tab: confirm_close_connected_tab.is_active(),
        reveal_session_toolbar_on_hover: reveal_toolbar_on_hover.is_active(),
        session_toolbar_handle_position: index_to_handle_position(
            session_toolbar_handle_position.selected(),
        ),
        keyboard_passthrough: keyboard_passthrough.is_active(),
        remote_desktop_auto_capture_shortcuts: remote_desktop_auto_capture_shortcuts.is_active(),
    }
}

/// Maps a session-toolbar handle position to its index in the settings ComboRow.
///
/// The model order is the source of truth; both directions must agree with the
/// option list built in `create_ui_page`.
fn handle_position_to_index(position: SessionToolbarHandlePosition) -> u32 {
    match position {
        SessionToolbarHandlePosition::TopCentre => 0,
        SessionToolbarHandlePosition::TopLeft => 1,
        SessionToolbarHandlePosition::TopRight => 2,
        SessionToolbarHandlePosition::BottomCentre => 3,
        SessionToolbarHandlePosition::BottomLeft => 4,
        SessionToolbarHandlePosition::BottomRight => 5,
    }
}

/// Inverse of [`handle_position_to_index`]; an out-of-range index (an older
/// build's saved value) falls back to the default top-centre.
fn index_to_handle_position(index: u32) -> SessionToolbarHandlePosition {
    match index {
        0 => SessionToolbarHandlePosition::TopCentre,
        1 => SessionToolbarHandlePosition::TopLeft,
        2 => SessionToolbarHandlePosition::TopRight,
        3 => SessionToolbarHandlePosition::BottomCentre,
        4 => SessionToolbarHandlePosition::BottomLeft,
        5 => SessionToolbarHandlePosition::BottomRight,
        _ => SessionToolbarHandlePosition::TopCentre,
    }
}

#[cfg(test)]
mod position_index_tests {
    use super::*;

    const ALL_POSITIONS: [SessionToolbarHandlePosition; 6] = [
        SessionToolbarHandlePosition::TopCentre,
        SessionToolbarHandlePosition::TopLeft,
        SessionToolbarHandlePosition::TopRight,
        SessionToolbarHandlePosition::BottomCentre,
        SessionToolbarHandlePosition::BottomLeft,
        SessionToolbarHandlePosition::BottomRight,
    ];

    #[test]
    fn handle_position_round_trips_every_variant() {
        for position in ALL_POSITIONS {
            assert_eq!(
                index_to_handle_position(handle_position_to_index(position)),
                position,
                "{position:?} did not round-trip"
            );
        }
    }

    #[test]
    fn handle_position_index_round_trips_every_variant() {
        // Every stored variant survives the combo-row round trip: the index maps
        // to a position that maps back to the same index.
        for index in 0..6u32 {
            assert_eq!(
                handle_position_to_index(index_to_handle_position(index)),
                index,
                "index {index} did not round-trip"
            );
        }
    }
}
