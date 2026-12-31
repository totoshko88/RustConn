//! GTK4 Application setup and initialization
//!
//! This module provides the main application entry point and configuration
//! for the `RustConn` GTK4 application, including state management and
//! action setup.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};

use adw::prelude::*;
use gettextrs::gettext;
use gtk4::prelude::*;
use gtk4::{gio, glib};
use libadwaita as adw;
use rustconn_core::config::{ColorScheme, KeybindingSettings};

use crate::state::{
    SharedAppState, create_shared_state, try_with_state, with_state, with_state_mut,
};
use crate::tray::{TrayManager, TrayMessage};
use crate::window::MainWindow;

/// Global flag indicating the application is shutting down.
///
/// When set, session exit callbacks should suppress error logging and reconnect
/// overlays: the exits are expected, because
/// [`crate::window::shutdown_sessions_for_exit`] signalled the children itself.
/// (`close_all_control_sockets()` in `connect_shutdown` closes the SSH
/// ControlMaster sockets, but that runs later — it is not what ends the
/// sessions, and naming it here sent two comments looking at the wrong cause.)
static APP_SHUTTING_DOWN: AtomicBool = AtomicBool::new(false);

/// Returns `true` if the application is in the process of shutting down.
pub fn is_shutting_down() -> bool {
    APP_SHUTTING_DOWN.load(Ordering::Relaxed)
}

/// Records that the application has begun shutting down.
///
/// Called at the top of [`crate::window::shutdown_sessions_for_exit`], which is
/// the point the flag has to be true from. It used to be set only in
/// `connect_shutdown`, and `connect_shutdown` runs from `app.quit()` — which
/// `do_quit` calls *after* the teardown has already signalled every session
/// child. So the flag that exists to tell exit callbacks "we caused this" was
/// set after the exits it was meant to explain.
///
/// Idempotent, like the teardown it belongs to; `connect_shutdown` still sets it
/// as well, for an exit that never reaches the helper.
pub fn mark_shutting_down() {
    APP_SHUTTING_DOWN.store(true, Ordering::Relaxed);
}

/// Applies a color scheme to GTK/libadwaita settings
pub fn apply_color_scheme(scheme: ColorScheme) {
    // For libadwaita applications, use StyleManager instead of GTK Settings
    let style_manager = adw::StyleManager::default();

    match scheme {
        ColorScheme::System => {
            style_manager.set_color_scheme(adw::ColorScheme::Default);
        }
        ColorScheme::Light => {
            style_manager.set_color_scheme(adw::ColorScheme::ForceLight);
        }
        ColorScheme::Dark => {
            style_manager.set_color_scheme(adw::ColorScheme::ForceDark);
        }
    }
}

/// Reports whether the application is currently rendering dark.
///
/// This is the *resolved* state, not the user's preference: with
/// [`ColorScheme::System`] it follows the desktop (via the settings portal on
/// Wayland/Flatpak), and with `Light`/`Dark` it follows the forced choice. That is
/// the value `rustconn-core` needs to resolve
/// [`FOLLOW_SYSTEM_THEME`][rustconn_core::terminal_themes::FOLLOW_SYSTEM_THEME],
/// which is why this wrapper exists rather than each call site reaching for
/// `StyleManager` — a headless crate cannot, and the GUI should ask in one place.
#[must_use]
pub fn system_is_dark() -> bool {
    adw::StyleManager::default().is_dark()
}

thread_local! {
    /// Global compact preference shared by all windows (`ui.compact_ui`).
    static COMPACT_PREF: Cell<bool> = const { Cell::new(false) };

    /// Whether the floating session toolbar opens on pointer hover.
    ///
    /// Kept here, next to the compact preferences, for the same reason: an
    /// embedded RDP/VNC view is built by a constructor that takes no settings,
    /// and threading `AppSettings` through every one of them to carry a single
    /// boolean would be worse than reading it where it is needed. Mirrors
    /// `ui.reveal_session_toolbar_on_hover`.
    static REVEAL_TOOLBAR_ON_HOVER: Cell<bool> = const { Cell::new(true) };

    /// Position of the compacted session-toolbar handle while it is auto-hidden.
    ///
    /// Kept next to the hover preference for the same reason: an embedded RDP/VNC
    /// view is built by a constructor that takes no settings, so the position is
    /// read where the toolbar controller attaches rather than threaded through.
    /// Mirrors `ui.session_toolbar_handle_position`.
    static SESSION_TOOLBAR_HANDLE_POSITION: Cell<rustconn_core::config::SessionToolbarHandlePosition> =
        const { Cell::new(rustconn_core::config::SessionToolbarHandlePosition::TopCentre) };

    /// Current sidebar row vertical margin (px) and font-size class.
    ///
    /// The row margin is applied as `.navigation-sidebar > row` padding through
    /// a dedicated CSS provider (see [`SIDEBAR_DENSITY_PROVIDER`]) rather than a
    /// GTK widget margin, so the "Row spacing" slider (issue #379) retunes it
    /// live without a sidebar rebuild. The font class (`sidebar-font-s` /
    /// `sidebar-font-l`, or `None` for Medium) is toggled on each list view.
    static SIDEBAR_FONT_CLASS: RefCell<Option<&'static str>> = const { RefCell::new(None) };

    /// The single reusable provider carrying the live sidebar row-spacing CSS.
    ///
    /// Reloaded in place on every slider change so the old padding rule never
    /// lingers; added to the display once, at [`gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION`]
    /// + 1 so it wins over the base stylesheet's row rule but still yields to a
    /// user theme.
    static SIDEBAR_DENSITY_PROVIDER: RefCell<Option<gtk4::CssProvider>> = const { RefCell::new(None) };
}

/// Default sidebar row padding (px, each side) when the margin matches the
/// historical widget margin of 7 — split top/bottom to reproduce the old
/// 14px-per-row rhythm as closely as a symmetric padding allows.
const fn sidebar_row_pad(margin: u32) -> u32 {
    margin
}

/// Applies the sidebar density preferences (row spacing + font size) live to
/// every window, and remembers them for list views built later.
///
/// `row_margin` is the per-side vertical padding in px (0–12); `font_class` is
/// the CSS class for the label font size, or `None` for the theme default.
/// Call after the slider / dropdown changes and once at startup.
pub fn set_sidebar_density_prefs(row_margin: u32, font_class: Option<&'static str>) {
    SIDEBAR_FONT_CLASS.with(|c| *c.borrow_mut() = font_class);

    let pad = sidebar_row_pad(row_margin.min(12));
    let css = format!(
        ".navigation-sidebar > row {{ min-height: 0; padding-top: {pad}px; padding-bottom: {pad}px; }}\n\
         .navigation-sidebar > row treeexpander > box {{ margin-top: 0; margin-bottom: 0; }}"
    );

    SIDEBAR_DENSITY_PROVIDER.with(|slot| {
        let mut slot = slot.borrow_mut();
        let provider = slot.get_or_insert_with(|| {
            let p = gtk4::CssProvider::new();
            crate::utils::add_css_provider(&p, gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION + 1);
            p
        });
        provider.load_from_string(&css);
    });

    // Toggle the font-size class on every live sidebar list view.
    if let Some(app) = gtk4::gio::Application::default()
        && let Some(gtk_app) = app.downcast_ref::<gtk4::Application>()
    {
        for window in gtk_app.windows() {
            apply_sidebar_font_class(window.upcast_ref());
        }
    }
}

/// Re-applies the stored sidebar font-size class to every `.navigation-sidebar`
/// list view found under `root`, removing any previously-applied size class
/// first so switching sizes does not stack classes.
pub fn apply_sidebar_font_class(root: &gtk4::Widget) {
    let target = SIDEBAR_FONT_CLASS.with(|c| *c.borrow());
    for list in find_navigation_sidebars(root) {
        for cls in rustconn_core::config::settings::SidebarFontSize::all_css_classes() {
            list.remove_css_class(cls);
        }
        if let Some(cls) = target {
            list.add_css_class(cls);
        }
    }
}

/// Keeps only the failed exports worth repeating: a group that was deleted or
/// switched away from `Master` since the failure can never export again, so it
/// would otherwise fail and raise the sync banner on every tick.
fn groups_to_retry(
    retry: impl IntoIterator<Item = uuid::Uuid>,
    groups: &[rustconn_core::models::ConnectionGroup],
) -> std::collections::HashSet<uuid::Uuid> {
    retry
        .into_iter()
        .filter(|id| {
            groups
                .iter()
                .any(|g| g.id == *id && g.sync_mode == rustconn_core::sync::SyncMode::Master)
        })
        .collect()
}

/// Depth-first walk collecting every widget carrying the `.navigation-sidebar`
/// class under `root` (there is normally one per window, plus any in detached
/// windows).
fn find_navigation_sidebars(root: &gtk4::Widget) -> Vec<gtk4::Widget> {
    let mut out = Vec::new();
    let mut stack = vec![root.clone()];
    while let Some(w) = stack.pop() {
        if w.has_css_class("navigation-sidebar") {
            out.push(w.clone());
        }
        let mut child = w.first_child();
        while let Some(c) = child {
            stack.push(c.clone());
            child = c.next_sibling();
        }
    }
    out
}

/// CSS classes the Compact interface setting puts on every window.
///
/// `compact` reduces header bar, tab bar, monitoring bar, split panel,
/// playback toolbar and button dimensions (`window.compact ...` in
/// `assets/style.css`); `compact-manual` trades the 32px icon buttons down to
/// 28px (issue #369); `compact-merge` asks the main window's `TabDock` to put
/// the tabs in the header bar (issue #606), which the dock refuses on a
/// `.narrow` window. Compact used to engage on its own on small windows too,
/// which is why there are three classes; since 0.29.3 only the setting decides,
/// so all three come and go together.
const COMPACT_CLASSES: [&str; 3] = ["compact", "compact-manual", "compact-merge"];

/// Adds or removes the compact CSS classes on `window`. Idempotent.
fn set_window_compact(window: &gtk4::Window, compact: bool) {
    for class in COMPACT_CLASSES {
        if compact {
            window.add_css_class(class);
        } else {
            window.remove_css_class(class);
        }
    }
}

/// Applies the stored compact preference to one window; called once per window
/// at creation.
pub fn recompute_window_compact(window: &gtk4::Window) {
    set_window_compact(window, COMPACT_PREF.with(Cell::get));
}

/// Stores the compact preference and re-applies it to every window.
///
/// Call after the toggle changes (settings dialog, menu, or keyboard
/// shortcut). Runs live — no restart needed.
pub fn set_compact_pref(compact: bool) {
    COMPACT_PREF.with(|p| p.set(compact));

    let Some(app) = gtk4::gio::Application::default() else {
        return;
    };
    let Some(gtk_app) = app.downcast_ref::<gtk4::Application>() else {
        return;
    };
    for window in gtk_app.windows() {
        set_window_compact(&window, compact);
    }
}

/// Stores whether hovering the session-toolbar handle reveals the toolbar.
///
/// Call after the settings toggle changes. Existing embedded views pick up
/// the new value immediately — the preference is read per pointer event, not
/// captured at construction time.
pub fn set_reveal_toolbar_on_hover(enabled: bool) {
    REVEAL_TOOLBAR_ON_HOVER.with(|pref| pref.set(enabled));
}

/// Whether hovering the session-toolbar handle should reveal the toolbar.
///
/// Read when an embedded RDP/VNC view builds its toolbar controller.
#[must_use]
pub fn reveal_toolbar_on_hover() -> bool {
    REVEAL_TOOLBAR_ON_HOVER.with(Cell::get)
}

/// Stores where the compacted session-toolbar handle sits while auto-hidden.
///
/// Call after the settings change. New embedded views read it when they attach
/// their toolbar controller, so the placement applies to sessions opened after
/// the change — mirroring the hover preference above.
pub fn set_session_toolbar_handle_position(
    position: rustconn_core::config::SessionToolbarHandlePosition,
) {
    SESSION_TOOLBAR_HANDLE_POSITION.with(|pref| pref.set(position));
}

/// The compacted session-toolbar handle's current position.
///
/// Read when an embedded RDP/VNC/Web view builds its toolbar controller.
#[must_use]
pub fn session_toolbar_handle_position() -> rustconn_core::config::SessionToolbarHandlePosition {
    SESSION_TOOLBAR_HANDLE_POSITION.with(Cell::get)
}

thread_local! {
    /// Whether a terminal or embedded viewer has the keyboard focus, as last
    /// reported to [`set_terminal_focused`].
    static TERMINAL_FOCUSED: Cell<bool> = const { Cell::new(false) };
}

thread_local! {
    /// The application's main window, tracked so re-activation presents it
    /// specifically (issue #236).
    ///
    /// `app.active_window()` returns whichever window has focus, which since
    /// detached session windows exist may not be the main one. Held weakly, so
    /// this never keeps the window alive past its own close.
    static MAIN_WINDOW: RefCell<Option<glib::WeakRef<adw::ApplicationWindow>>> =
        const { RefCell::new(None) };
}

/// Returns the application's main window, if it has been built.
fn main_window() -> Option<adw::ApplicationWindow> {
    MAIN_WINDOW.with(|cell| cell.borrow().as_ref().and_then(glib::WeakRef::upgrade))
}

thread_local! {
    /// The main window, for the launches that arrive once it is built: a
    /// second `rustconn --shell`, a file opened from a file manager while
    /// RustConn runs (issue #64). Dropped when the window leaves the
    /// application and on shutdown, so like `MAIN_WINDOW` it never keeps the
    /// window alive past its close.
    static LAUNCH_WINDOW: RefCell<Option<Rc<MainWindow>>> = const { RefCell::new(None) };
}

/// Returns the main window a launch opens its requests on, once it is built.
fn launch_window() -> Option<Rc<MainWindow>> {
    LAUNCH_WINDOW.with_borrow(Clone::clone)
}

/// Opens what one launch asks for, in the primary instance (issue #64).
///
/// Runs for this process's own command line on the first launch, and for the
/// command line of every later `rustconn …`, which GApplication forwards over
/// D-Bus while RustConn runs. The launching process has already printed
/// `--help` and `--version` and refused the errors a terminal user has to see
/// (`answer_command_line` in `main.rs`), so what arrives here is what to open.
/// Before the window exists the requests wait for `build_ui`; after, they open
/// in the window at once. The window is presented inside the handler because
/// GTK applies the activation token a launch sends only while the handler
/// runs, and a compositor that guards focus needs it to raise the window.
fn handle_command_line(
    app: &adw::Application,
    command_line: &gio::ApplicationCommandLine,
) -> glib::ExitCode {
    use crate::launch::Invocation;

    let requests =
        match crate::launch::parse(&command_line.arguments(), command_line.cwd().as_deref()) {
            Ok(Invocation::Open(requests)) => requests,
            // Answered by the launching process before its command line got here.
            Ok(Invocation::Help | Invocation::Version) => Vec::new(),
            Err(e) => {
                tracing::warn!(%e, "Ignored a command line RustConn could not parse");
                return glib::ExitCode::FAILURE;
            }
        };
    open_requests(app, requests);
    glib::ExitCode::SUCCESS
}

/// Opens `requests` in the window, or keeps them for `build_ui` when it does
/// not exist yet.
fn open_requests(app: &adw::Application, requests: Vec<crate::launch::LaunchRequest>) {
    if crate::app_lock::is_locked() {
        crate::launch::add_pending(requests);
        crate::app_lock::present();
    } else if let Some(window) = launch_window() {
        window.present();
        window.open_launch_requests(requests);
    } else {
        crate::launch::add_pending(requests);
        app.activate();
    }
}

/// Opens what launches asked for while App Lock was engaged.
pub fn open_pending_launches() {
    let requests = crate::launch::take_pending();
    if !requests.is_empty()
        && let Some(window) = launch_window()
    {
        window.open_launch_requests(requests);
    }
}

/// Shows the main window, for an unlock that found every window in the tray.
pub fn present_main_window() {
    if let Some(window) = main_window() {
        window.present();
    }
}

/// Opens files a desktop hands over without a command line.
///
/// On Linux a file manager runs `rustconn %U`, which is a command line, so this
/// handler never runs there. macOS delivers a Finder double-click, or "Open
/// With", through GTK's `application:openFiles:`, which reaches GApplication as
/// `open` and only when the application declares `HANDLES_OPEN`.
fn handle_open(app: &adw::Application, files: &[gio::File], _hint: &str) {
    let requests = crate::launch::from_files(files);
    tracing::info!(
        files = files.len(),
        requests = requests.len(),
        "Opening files handed over by the desktop"
    );
    open_requests(app, requests);
}

/// Whether keyboard passthrough mode is currently on (the main window's
/// `toggle-passthrough` action state).
pub fn passthrough_active() -> bool {
    main_window()
        .and_then(|w| w.lookup_action("toggle-passthrough"))
        .and_then(|a| a.state())
        .and_then(|v| v.get::<bool>())
        .unwrap_or(false)
}

/// Returns the focused visible application window, for parenting a dialog.
///
/// `GtkApplication::active_window` is deliberately not used: it returns any
/// registered window, which includes a modal `adw::Window` (network tools share,
/// remote script, session group window) and the main window while it sits hidden in the tray. Only a visible
/// `adw::ApplicationWindow` — the main window or a detached session window — is a
/// sensible parent, and the focused one is where the user just pressed the
/// shortcut (issue #236). The caller falls back to the main window.
fn focused_application_window(app: &adw::Application) -> Option<gtk4::Window> {
    app.windows()
        .into_iter()
        .filter(|window| window.is_visible() && window.is::<adw::ApplicationWindow>())
        .find(gtk4::prelude::GtkWindowExt::is_active)
}

/// Application ID for `RustConn`
pub const APP_ID: &str = "io.github.totoshko88.RustConn";

/// Shared tray manager type
/// Set once a tray icon really exists. Closing the window may only hide it
/// when this is true; the `enable_tray_icon` setting alone says nothing about
/// a desktop that has no tray host or a switch flipped since startup.
static TRAY_ACTIVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether a system tray icon was created in this process.
pub fn tray_is_active() -> bool {
    TRAY_ACTIVE.load(std::sync::atomic::Ordering::Relaxed)
}

type SharedTrayManager = Rc<RefCell<Option<TrayManager>>>;

/// Creates and configures the GTK4 Application
///
/// Sets up the application with Wayland-native configuration and
/// connects the activate signal to create the main window.
#[must_use]
pub fn create_application() -> adw::Application {
    // The primary instance handles the arguments of every launch. With the
    // default flags GApplication parsed them itself, knew none of them and
    // ended the process — "Unknown option --shell", "This application can not
    // open files." — so only `--help` and `--version`, answered in `main()`
    // before it runs, ever worked (issue #64). With no options registered and
    // this flag, GLib leaves the arguments alone and a second launch forwards
    // its command line to the running instance instead of only activating it.
    //
    // A launch on its own configuration directory (`--config-dir`,
    // `RUSTCONN_CONFIG_DIR`) is another instance: forwarding it to the one
    // running on the default directory would open the wrong connections.
    let mut flags =
        gio::ApplicationFlags::HANDLES_COMMAND_LINE | gio::ApplicationFlags::HANDLES_OPEN;
    if rustconn_core::config::config_dir_override().is_some() {
        flags |= gio::ApplicationFlags::NON_UNIQUE;
    }
    let app = adw::Application::builder()
        .application_id(APP_ID)
        .flags(flags)
        .build();

    // Create shared tray manager (will be initialized in build_ui)
    let tray_manager: SharedTrayManager = Rc::new(RefCell::new(None));

    app.connect_activate(move |app| {
        build_ui(app, tray_manager.clone());
    });
    crate::spin_scroll::install();
    app.connect_command_line(handle_command_line);
    app.connect_open(handle_open);

    // Let go of the main window once it has left the application, so
    // `LAUNCH_WINDOW` does not keep it alive past its close, and at shutdown,
    // before GTK tears the widgets down.
    app.connect_window_removed(|_, removed| {
        let is_main = LAUNCH_WINDOW.with_borrow(|main| {
            main.as_ref()
                .is_some_and(|main| main.gtk_window().upcast_ref::<gtk4::Window>() == removed)
        });
        if is_main {
            drop(LAUNCH_WINDOW.take());
        }
    });
    app.connect_shutdown(|_| drop(LAUNCH_WINDOW.take()));

    // Keep the application running even when all windows are closed (for tray icon)
    app.set_accels_for_action("app.quit", &["<Control>q"]);

    app
}

/// Handles an activation: shows the application, past App Lock when it is on.
fn build_ui(app: &adw::Application, tray_manager: SharedTrayManager) {
    if crate::app_lock::is_locked() {
        crate::app_lock::present();
        return;
    }

    // Guard against repeated activation (e.g. second instance, D-Bus
    // activation). If the main window already exists just present it. Tracked
    // explicitly rather than via `app.active_window()`, so a focused detached
    // session window is never presented in its place (issue #236).
    if let Some(window) = main_window() {
        window.present();
        return;
    }

    // Force the Adwaita icon theme before loading CSS, so every icon name the UI
    // asks for resolves the same way regardless of the desktop's icon theme.
    //
    // `gtk-application-prefer-dark-theme` is deliberately NOT touched here. A
    // "safety net" clear used to live in this block, on the theory that a settings
    // daemon might have re-set the property between `run()` and activate. By this
    // point `adw::init()` has run, so the thing that set it is `AdwStyleManager`
    // reporting the resolved colour scheme — and clearing it forced the window
    // light on a dark desktop. See the longer note in `run()`.
    if let Some(display) = gtk4::gdk::Display::default() {
        let settings = gtk4::Settings::for_display(&display);
        let current = settings.gtk_icon_theme_name().unwrap_or_default();
        if current != "Adwaita" {
            settings.set_gtk_icon_theme_name(Some("Adwaita"));
            tracing::info!(
                previous_theme = %current,
                "Forced Adwaita icon theme for consistent icon availability"
            );
        }
    }

    // What libadwaita actually resolved, which is the only way a
    // window-is-light-on-a-dark-desktop report can be diagnosed from a log: the
    // preference alone does not say what came out of it.
    tracing::debug!(dark = system_is_dark(), "resolved color scheme at startup");

    // Load CSS styles for split view panes
    load_css_styles();

    // The lock window comes before the settings are loaded, so read the one key it
    // needs. `build_main_ui` applies the scheme again from the settings.
    apply_color_scheme(
        match crate::startup_config::read_ui_string("color_scheme").as_deref() {
            Some("light") => ColorScheme::Light,
            Some("dark") => ColorScheme::Dark,
            _ => ColorScheme::System,
        },
    );

    // Nothing of the user's is loaded before App Lock is open.
    let app_after_unlock = app.clone();
    crate::app_lock::guard_startup(app, move || {
        build_main_ui(&app_after_unlock, tray_manager);
    });
}

/// Loads the application state and builds the main window.
fn build_main_ui(app: &adw::Application, tray_manager: SharedTrayManager) {
    // Before any window is built, so the lock sees every one of them.
    crate::app_lock::install(app);

    // Create shared application state (fast — secret backends deferred)
    let state = match create_shared_state() {
        Ok(state) => state,
        Err(e) => {
            tracing::error!(%e, "Failed to initialize application state");
            show_error_dialog(app, &gettext("Initialization Error"), &e);
            return;
        }
    };

    rustconn_core::tracing::perf::startup_phase("state-ready");

    // Opt-in (issue #486): GTK composes dead keys itself. Linux only.
    crate::terminal::builtin_compose::apply_builtin_compose(
        state.borrow().settings().terminal.builtin_compose,
    );

    // Install the debounced connection-history flusher (writes happen on a
    // background thread instead of inline in the connect/disconnect paths)
    setup_history_flush(&state);
    setup_settings_flush(&state);

    // Housekeeping for what a killed or crashed run left behind, on one
    // background thread so the directory scans do not delay the window:
    // * stale agent key files;
    // * password files (VNC, SPICE, RDP args, SSH askpass and tunnel secrets).
    //   On macOS the directory is `$TMPDIR`, which logout does not clear;
    // * a managed CLI update stopped between its two renames: the install it
    //   moved aside goes back, and its staging dir is removed;
    // * proxied browser profiles a crash, a kill or `rustconn-cli connect` left
    //   behind. Deleting a large profile takes a moment, so it goes last.
    //
    // Ordering: the sweeps of GUI-owned files and of update staging dirs touch
    // only what was written before `started`, taken here before any connection
    // or update can exist, so they cannot remove what this run makes even if
    // the first connect or update wins the race with them.
    let started = std::time::SystemTime::now();
    std::thread::spawn(move || {
        rustconn_core::ssh_agent::prune_stale_agent_keys();
        rustconn_core::sweep_gui_owned_files(started);
        rustconn_core::sweep_dead_owner_files();
        rustconn_core::cli_download::recover_interrupted_updates(started);
        rustconn_core::protocol::remove_stale_browser_profiles();
    });

    // Apply saved color scheme from settings
    apply_saved_color_scheme(&state);

    // NOTE: the saved language is deliberately NOT applied here. `setlocale` is
    // unsound once the process is multi-threaded (RUSTSEC-2026-0244), and by the
    // time `activate` runs the GIO worker thread is up. `i18n::init()` and
    // `i18n::apply_language_from_config()` both run in `main()` before any
    // thread exists and already cover every case this call used to.

    // A Bitwarden vault whose master password is stored is unlocked a moment
    // after the window is up. Say so from the first frame, so the indicator does
    // not flash "locked" at someone who is never asked anything. The flag is
    // cleared when that unlock finishes.
    if with_state(&state, |s| {
        let secrets = &s.settings().secrets;
        secrets.preferred_backend == rustconn_core::config::SecretBackendType::Bitwarden
            && !rustconn_core::secret::lock_state::can_unlock_here(secrets)
    }) {
        crate::secret_lock::set_unlocking(true);
    }
    // Create main window with state
    let window = Rc::new(MainWindow::new(app, state.clone()));
    rustconn_core::tracing::perf::startup_phase("window-built");

    // Track it for the re-activation guard above, and for the launches that
    // arrive once it exists (`handle_command_line`).
    MAIN_WINDOW.with(|cell| {
        *cell.borrow_mut() = Some(window.gtk_window().downgrade());
    });
    LAUNCH_WINDOW.set(Some(Rc::clone(&window)));

    // Make application accelerators work under non-Latin keyboard layouts
    // (Ukrainian, Belarusian, Greek, …) where GTK's keyval-based matching fails.
    install_layout_independent_accels(window.gtk_window(), app);

    // Apply the saved compact-UI preference now that the window exists.
    let compact = state.borrow().settings().ui.compact_ui;
    set_compact_pref(compact);
    set_reveal_toolbar_on_hover(state.borrow().settings().ui.reveal_session_toolbar_on_hover);
    set_session_toolbar_handle_position(
        state.borrow().settings().ui.session_toolbar_handle_position,
    );

    // Apply saved sidebar density (row spacing + text size, issue #379) so the
    // connection list honours the preference from the first frame, without the
    // user opening Preferences. The row-spacing CSS provider is global; the
    // font class is toggled on this window's sidebar list view.
    {
        let (row_margin, font_class) = {
            let state_ref = state.borrow();
            let ui = &state_ref.settings().ui;
            (ui.sidebar_row_margin, ui.sidebar_font_size.css_class())
        };
        set_sidebar_density_prefs(row_margin, font_class);
        apply_sidebar_font_class(window.gtk_window().upcast_ref());
    }

    // A codec the user switched off must stay off from the first RDP session,
    // not only after Settings has been opened once (Cisco OpenH264 licence).
    rustconn_core::rdp_client::openh264_download::set_openh264_enabled(
        state.borrow().settings().connection.use_openh264,
    );

    // Initialize tray icon if enabled in settings
    let enable_tray = state.borrow().settings().ui.enable_tray_icon;
    if enable_tray {
        // macOS: TrayManager uses NSStatusItem which MUST be created on the
        // main thread AFTER the NSApplication run loop is fully active.
        // On macOS Sequoia 15.5+, LaunchServices requires the app's scene
        // to be fully registered with FrontBoardServices before NSStatusItem
        // can acquire a scene from ControlCenter. This takes longer than
        // GTK's initial activation — retry up to 3 times with increasing
        // delays to give WindowServer time to complete scene registration.
        #[cfg(feature = "tray-macos")]
        {
            let state_for_tray = state.clone();
            let tray_mgr_for_init = tray_manager.clone();
            // Initial delay: 2 seconds (Sequoia needs more time than Ventura)
            glib::timeout_add_local_once(std::time::Duration::from_secs(2), move || {
                try_create_macos_tray(state_for_tray, tray_mgr_for_init, 0);
            });
        }

        // Linux: Spawn TrayManager on a background thread so that the blocking
        // D-Bus registration (`tray.spawn()` → `compat::block_on`) does
        // not stall the GTK main loop.  The result is delivered back to the main
        // loop by a oneshot future.
        #[cfg(feature = "tray")]
        {
            let state_for_tray = state.clone();
            let tray_mgr_for_init = tray_manager.clone();
            crate::utils::spawn_blocking_with_callback(TrayManager::new, move |tray| {
                let Some(tray) = tray else {
                    tracing::warn!("Tray initialization thread exited without creating tray");
                    return;
                };
                let mut initial_cache = TrayStateCache::default();
                // No session can be open before the tray exists; the 2 s
                // sync in `setup_tray_handling` keeps the count current.
                update_tray_state(&tray, &state_for_tray, 0, &mut initial_cache);
                tray.force_refresh();
                *tray_mgr_for_init.borrow_mut() = Some(tray);
                TRAY_ACTIVE.store(true, std::sync::atomic::Ordering::Relaxed);
            });
        }
    }

    // Schedule delayed force-refreshes so the D-Bus host caches our menu.
    // The host may not be ready immediately after spawn(), so we retry
    // at 500ms, 2s, and 5s to cover both fast and slow host registration.
    {
        let tray_500ms = tray_manager.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(500), move || {
            if let Some(tray) = tray_500ms.borrow().as_ref() {
                tray.force_refresh();
            }
        });
        let tray_2s = tray_manager.clone();
        glib::timeout_add_local_once(std::time::Duration::from_secs(2), move || {
            if let Some(tray) = tray_2s.borrow().as_ref() {
                tray.force_refresh();
            }
        });
        let tray_5s = tray_manager.clone();
        glib::timeout_add_local_once(std::time::Duration::from_secs(5), move || {
            if let Some(tray) = tray_5s.borrow().as_ref() {
                tray.force_refresh();
            }
        });
    }

    // Set up application actions
    setup_app_actions(app, &window, &state, tray_manager.clone());
    rustconn_core::tracing::perf::startup_phase("app-actions-done");

    // Set up tray message handling and state sync (skipped entirely when
    // the tray is disabled — no tray will ever be created in that case)
    let tray_shutdown = tray_manager.clone();
    if enable_tray {
        setup_tray_handling(app, &window, state.clone(), tray_manager);
    }

    // Connect shutdown signal to flush persistence and drop tray manager.
    // Dropping the tray manager before GTK tears down widgets prevents
    // D-Bus callbacks from referencing already-finalized GObjects (SIGSEGV).
    let state_shutdown = state.clone();
    app.connect_shutdown(move |_| {
        // Signal that the app is shutting down — session exit callbacks
        // should suppress error logging and reconnect overlays.
        APP_SHUTTING_DOWN.store(true, Ordering::Relaxed);

        // Drop tray manager first — stops D-Bus service loop and releases
        // any widget references held by tray state callbacks.
        tray_shutdown.borrow_mut().take();

        // The persistent Bitwarden CLI ("Keep the CLI running") serves the
        // unlocked vault on a loopback port. Its child is `kill_on_drop`, but
        // it lives in a static, which is never dropped, so without this it
        // outlived RustConn. Never blocks; a child busy with a vault op at
        // this moment is left to that op, as on screen lock.
        if rustconn_core::secret::stop_serve_on_lock() {
            tracing::info!("stopped the persistent Bitwarden CLI");
        }

        // The SSH ControlMaster sockets and the agent keys are closed on their
        // own threads (both can hang on something outside the process and touch
        // no application state) while the persistence flush runs here at once,
        // so a hung step never delays or cancels it. See `crate::shutdown`.
        // The sockets are found by scanning the filesystem, not from session
        // state, because GTK destroys widgets (and terminates sessions) before
        // shutdown fires. The thread needs only a small runtime of its own.
        let close_sockets = || match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(rt) => rt.block_on(rustconn_core::close_all_control_sockets()),
            Err(e) => tracing::warn!(%e, "No runtime to close the ControlMaster sockets"),
        };
        // Take the SSH keys RustConn added to the agent back out (on every
        // platform); keys the user added stay.
        let evict_keys = || {
            let removed = rustconn_core::ssh_agent::evict_own_keys();
            if removed > 0 {
                tracing::info!(removed, "removed the SSH keys RustConn added");
            }
        };
        let flush = || {
            if let Some(Err(e)) = try_with_state(&state_shutdown, |s| s.flush_persistence()) {
                tracing::error!(%e, "Failed to flush persistence on shutdown");
            }
        };
        let outcome = crate::shutdown::run(
            close_sockets,
            evict_keys,
            flush,
            // A run that reaches a clean shutdown survived any panic it hit (a
            // caught one, or one that only ended a worker thread), so its
            // crash logs are not a crash for the next launch to report. A
            // panic in a shutdown step itself is not clean.
            rustconn_core::crash_report::discard_this_run_reports,
            crate::shutdown::STEP_BUDGET,
        );
        if outcome.sockets != crate::shutdown::StepEnd::Done
            || outcome.keys != crate::shutdown::StepEnd::Done
        {
            tracing::warn!(?outcome, "A shutdown step did not finish cleanly");
        }
    });

    // Logout, `kill` and Ctrl+C in the launching terminal leave the way a
    // confirmed Quit does, so the handler above runs for them too. Nobody is
    // there to answer the open-sessions question, so it is not asked.
    {
        let app_weak = app.downgrade();
        let state = state.clone();
        let sidebar = window.sidebar_rc();
        let notebook = window.notebook_rc();
        crate::shutdown::quit_on_termination_signals(move || {
            quit_now(&app_weak, &state, &sidebar, &notebook);
        });
    }

    // Present window immediately — no waiting for secret backends
    window.present();
    rustconn_core::tracing::perf::startup_phase("presented");
    #[cfg(not(target_os = "macos"))]
    crate::portal_check::warn_if_missing(window.gtk_window());

    // On screen lock and suspend, remove the SSH keys RustConn added to the
    // agent itself (never the user's). The handler runs off the GTK thread and
    // touches no GTK object. Exit is the third trigger (`connect_shutdown`
    // above).
    rustconn_core::lock_events::subscribe(|event| {
        let removed = rustconn_core::ssh_agent::evict_own_keys();
        tracing::info!(?event, removed, "removed the SSH keys RustConn added");
    });
    // The persistent Bitwarden CLI ("Keep the CLI running") holds the unlocked
    // vault in its memory; stop it too. Never blocks: a child busy with a vault
    // op is stopped by that op. The next vault op restarts it, still unlocked.
    rustconn_core::lock_events::subscribe(|event| {
        if rustconn_core::secret::stop_serve_on_lock() {
            tracing::info!(?event, "stopped the persistent Bitwarden CLI");
        }
    });
    // Linux/BSD: login1 and the ScreenSaver interface over D-Bus.
    #[cfg(not(target_os = "macos"))]
    rustconn_core::lock_events::start();
    // macOS: NSWorkspace will-sleep and the screen-lock distributed notification.
    observe_macos_lock_signals(app);

    // Debug helper: RUSTCONN_OPEN_SETTINGS=1 auto-opens the Settings dialog
    // shortly after startup, so dialog timing instrumentation can be captured
    // hands-free (also works inside flatpak/snap where input automation is
    // unavailable). No effect unless the variable is set.
    if std::env::var("RUSTCONN_OPEN_SETTINGS").is_ok_and(|v| v == "1") {
        let win_for_settings = window.gtk_window().clone();
        gtk4::glib::timeout_add_local_once(std::time::Duration::from_secs(2), move || {
            let _ =
                gtk4::prelude::WidgetExt::activate_action(&win_for_settings, "win.settings", None);
        });
    }

    // Open what this launch's arguments ask for (`--shell`, `--connect`, a
    // file), or else the startup action from Settings: arguments override the
    // persisted setting for one launch.
    {
        let requests = crate::launch::take_pending();
        if requests.is_empty() {
            let action = state.borrow().settings().ui.startup_action.clone();
            window.execute_startup_action(&action);
        } else {
            window.open_launch_requests(requests);
        }
        window.start_standalone_tunnels();

        // Reopen the previous session set (issue #243). After the startup
        // action, so an explicit startup connection lands first. A no-op when
        // "Restore sessions on startup" is off or no usable snapshot exists.
        window.restore_previous_sessions();
    }

    // Run Cloud Sync startup import for all Import groups
    {
        let state_for_sync = state.clone();
        let sidebar_for_sync = window.sidebar_rc();
        let window_for_sync = window.gtk_window().clone();
        glib::idle_add_local_once(move || {
            let reports = {
                let Ok(mut state_mut) = state_for_sync.try_borrow_mut() else {
                    return;
                };
                state_mut.run_startup_sync()
            };
            if !reports.is_empty() {
                // Removals and group renames/moves change the sidebar too;
                // counting only additions and updates left it stale.
                let changed = reports.iter().filter(|r| r.has_changes()).count();
                if changed > 0 {
                    tracing::info!(
                        groups = reports.len(),
                        changed_groups = changed,
                        "Startup sync completed"
                    );
                    MainWindow::reload_sidebar_preserving_state(&state_for_sync, &sidebar_for_sync);
                }
            }

            // Simple Sync: import any changes another device wrote to
            // full-sync.rcn, applying creates/updates/deletes (tombstones).
            // The file is read off the main thread (it is often on a cloud or
            // network mount); the merge and apply run here when it arrives.
            if let Ok(state_ref) = state_for_sync.try_borrow()
                && state_ref.simple_sync_enabled()
            {
                let state_cb = state_for_sync.clone();
                let sidebar_cb = sidebar_for_sync.clone();
                let window_cb = window_for_sync.clone();
                state_ref.start_simple_sync_import(state_for_sync.clone(), move |outcome| {
                    match outcome {
                        Some(Ok(report)) if !report.is_empty() || report.has_failures() => {
                            tracing::info!(
                                created = report.created,
                                updated = report.updated,
                                deleted = report.deleted,
                                failed = report.failed,
                                "Simple Sync startup import applied"
                            );
                            if !report.is_empty() {
                                MainWindow::reload_sidebar_preserving_state(&state_cb, &sidebar_cb);
                            }
                            if report.has_failures() {
                                crate::toast::show_toast_on_window(
                                    &window_cb,
                                    &crate::i18n::ni18n_f(
                                        "{} synced change could not be applied",
                                        "{} synced changes could not be applied",
                                        u32::try_from(report.failed).unwrap_or(u32::MAX),
                                        &[&report.failed.to_string()],
                                    ),
                                    crate::toast::ToastType::Warning,
                                );
                            }
                            // No list shows the variables, so say when some are gone.
                            if report.deleted_variables > 0 {
                                let count = report.deleted_variables;
                                crate::toast::show_toast_on_window(
                                    &window_cb,
                                    &crate::i18n::ni18n_f(
                                        "{} variable was deleted on another device",
                                        "{} variables were deleted on another device",
                                        u32::try_from(count).unwrap_or(u32::MAX),
                                        &[&count.to_string()],
                                    ),
                                    crate::toast::ToastType::Info,
                                );
                            }
                        }
                        Some(Err(e)) => tracing::warn!(%e, "Simple Sync startup import failed"),
                        _ => {}
                    }
                });
            }
        });
    }

    // Wire up Cloud Sync auto-export: ConnectionManager notifies SyncManager
    // when Master group connections change, debounced via a glib timer.
    {
        let state_for_export = state.clone();
        if let Ok(mut state_mut) = state_for_export.try_borrow_mut() {
            let tx = state_mut.sync_manager_mut().setup_export_channel();
            let debounce_secs = state_mut.sync_manager().export_debounce_secs();
            state_mut.connection_manager().set_export_sender(tx);
            drop(state_mut);

            // Poll the export channel periodically and trigger debounced exports
            let state_poll = state_for_export.clone();
            let sync_banner = window.sync_banner().clone();
            let debounce_ms = u64::from(debounce_secs.max(1)) * 1000;
            let retry_groups: std::rc::Rc<
                std::cell::RefCell<std::collections::HashSet<uuid::Uuid>>,
            > = std::rc::Rc::default();
            let running_groups: std::rc::Rc<
                std::cell::RefCell<std::collections::HashSet<uuid::Uuid>>,
            > = std::rc::Rc::default();
            glib::timeout_add_local(std::time::Duration::from_millis(debounce_ms), move || {
                // Drain all pending group IDs from the channel
                let mut pending = std::collections::HashSet::new();
                if let Ok(mut state_mut) = state_poll.try_borrow_mut() {
                    while let Some(group_id) = state_mut.sync_manager_mut().try_recv_export() {
                        pending.insert(group_id);
                    }
                    // A group whose export failed, or is still running, is tried
                    // again on the next tick instead of being dropped.
                    pending.extend(groups_to_retry(
                        retry_groups.borrow_mut().drain(),
                        &state_mut.list_groups_owned(),
                    ));
                    for group_id in pending {
                        if !running_groups.borrow_mut().insert(group_id) {
                            retry_groups.borrow_mut().insert(group_id);
                            continue;
                        }
                        let banner = sync_banner.clone();
                        let retry = retry_groups.clone();
                        let running = running_groups.clone();
                        let group_name = state_mut
                            .list_groups()
                            .iter()
                            .find(|g| g.id == group_id)
                            .map_or_else(|| group_id.to_string(), |g| g.name.clone());
                        state_mut.start_group_export(state_poll.clone(), group_id, move |result| {
                            running.borrow_mut().remove(&group_id);
                            match result {
                                Ok(report) => {
                                    tracing::info!(
                                        group = %report.group_name,
                                        connections = report.connections_added,
                                        "Auto-exported Master group"
                                    );
                                    // Successful sync clears the failure banner
                                    banner.set_revealed(false);
                                }
                                Err(e) => {
                                    tracing::warn!(%e, "Auto-export failed");
                                    retry.borrow_mut().insert(group_id);
                                    // Background failure would otherwise be
                                    // invisible: surface it in the persistent
                                    // sync banner (GNOME HIG: banner for state
                                    // that needs attention)
                                    crate::window::MainWindow::show_sync_error_banner(
                                        &banner,
                                        &group_name,
                                        &e,
                                    );
                                    // In Flatpak, show a one-time toast with actionable hint
                                    if rustconn_core::flatpak::is_flatpak()
                                        && e.contains("not configured")
                                    {
                                        tracing::info!(
                                            "Flatpak: grant filesystem access with: \
                                             flatpak override --user --filesystem=/path/to/sync \
                                             io.github.totoshko88.RustConn"
                                        );
                                    }
                                }
                            }
                        });
                    }

                    // Simple Sync: debounced whole-store export when local data
                    // changed since the last tick. The write runs off the main
                    // thread; a failed one sets the dirty flag again.
                    if state_mut.simple_sync_enabled() {
                        let banner = sync_banner.clone();
                        state_mut.start_simple_sync_export(move |result| match result {
                            Ok(()) => {
                                tracing::debug!("Simple Sync auto-exported");
                                banner.set_revealed(false);
                            }
                            Err(e) => {
                                tracing::warn!(%e, "Simple Sync auto-export failed");
                                crate::window::MainWindow::show_sync_error_banner(
                                    &banner,
                                    "Simple Sync",
                                    &e,
                                );
                            }
                        });
                    }
                }
                glib::ControlFlow::Continue
            });
        }
    }

    // Saves that App Lock's encryption refuses are told to the user from here, not
    // from the watcher's timer below: a failed watch must not hide it.
    {
        let window = window.gtk_window().downgrade();
        glib::timeout_add_seconds_local(1, move || match window.upgrade() {
            Some(window) => {
                crate::app_lock::report_refused_save(&window);
                glib::ControlFlow::Continue
            }
            None => glib::ControlFlow::Break,
        });
    }

    // Merge connection files another process rewrote while this window is open
    // (a `rustconn-cli add`, a second instance). Saves already merge with the
    // file, so nothing is lost either way; this makes the new entries appear
    // without a restart. A failed watch only costs that live update.
    {
        let config_dir = with_state(&state, |s| s.config_manager().config_dir().to_path_buf());
        match rustconn_core::config::watch::ConfigWatcher::new(&config_dir) {
            Ok(watcher) => {
                let state_for_watch = state.clone();
                let sidebar_for_watch = window.sidebar_rc();
                // Set when a reload had to wait (a save was running, or the state
                // was borrowed), so the next tick tries again without a new event.
                let retry = std::cell::Cell::new(false);
                glib::timeout_add_local(std::time::Duration::from_secs(1), move || {
                    let changed = watcher.take_changed(std::time::Duration::from_millis(700));
                    if !changed && !retry.get() {
                        return glib::ControlFlow::Continue;
                    }
                    let outcome = state_for_watch
                        .try_borrow_mut()
                        .ok()
                        .map(|mut s| s.connection_manager().reload_from_disk());
                    match outcome {
                        None | Some(Ok(rustconn_core::ReloadOutcome { skipped: true, .. })) => {
                            retry.set(true);
                        }
                        Some(Ok(outcome)) => {
                            retry.set(false);
                            if outcome.any_changed() {
                                tracing::info!(
                                    connections = outcome.connections_changed,
                                    groups = outcome.groups_changed,
                                    trash = outcome.trash_changed,
                                    "Merged connection changes written by another process"
                                );
                                MainWindow::reload_sidebar_preserving_state(
                                    &state_for_watch,
                                    &sidebar_for_watch,
                                );
                            }
                        }
                        Some(Err(e)) => {
                            retry.set(false);
                            tracing::warn!(%e, "Could not merge connection files changed on disk");
                        }
                    }
                    glib::ControlFlow::Continue
                });
            }
            Err(e) => tracing::warn!(%e, "Connection files are not watched for outside changes"),
        }
    }

    // Warm the FreeRDP version cache off the main thread. The first RDP connect
    // otherwise probes each candidate client (`… --version`) synchronously on
    // the GTK main thread — up to seven spawns the user waits through. Filling
    // the cache now makes those lookups hits by the time a connection opens.
    // Fire-and-forget: the cache is process-global, nothing here needs the
    // result, and a cold connect still re-probes anything this missed.
    std::thread::spawn(|| {
        crate::embedded_rdp::detect::warm_version_cache();
        tracing::debug!("FreeRDP version cache warmed");
    });

    // Initialize secret backends in a background thread after the window is visible.
    // Decryption is fast and runs on the main thread; the slow Bitwarden vault
    // unlock runs in a background thread to avoid blocking the GTK main loop.
    let state_for_secrets = state.clone();
    let sidebar_for_secrets = window.sidebar_rc();
    let window_for_secrets = window.gtk_window().downgrade();
    let secret_banner_for_secrets = window.secret_banner().clone();
    glib::idle_add_local_once(move || {
        rustconn_core::tracing::perf::startup_phase("first-idle");
        // Phase 1: Decrypt stored credentials only for the active backend (lazy)
        // Bitwarden credentials are decrypted only when Bitwarden is the preferred
        // backend — avoids holding unused secrets in memory.
        let needs_bitwarden = with_state(&state_for_secrets, |s| {
            matches!(
                s.settings().secrets.preferred_backend,
                rustconn_core::config::SecretBackendType::Bitwarden
            )
        });

        if needs_bitwarden {
            with_state_mut(&state_for_secrets, |s| {
                let settings = &mut s.settings_mut().secrets;

                if settings.bitwarden_password_encrypted.is_some()
                    && settings.decrypt_bitwarden_password()
                {
                    tracing::info!("Bitwarden password restored from encrypted storage");
                }

                if settings.bitwarden_use_api_key
                    && (settings.bitwarden_client_id_encrypted.is_some()
                        || settings.bitwarden_client_secret_encrypted.is_some())
                    && settings.decrypt_bitwarden_api_credentials()
                {
                    tracing::info!("Bitwarden API credentials restored from encrypted storage");
                }
            });
        }

        // Keyring-held secrets (KeePass, 1Password, Passbolt, portable store) are
        // read on a thread now that the window is up: a locked or hung Secret
        // Service used to hold the window back for up to 5 s per secret.
        // Credential lookups wait for the result (see `state::startup_secrets`).
        let keyring_jobs = with_state_mut(&state_for_secrets, |s| s.take_startup_keyring_jobs());
        if keyring_jobs.any() {
            let rx = crate::state::startup_secrets::load_in_background(keyring_jobs);
            let state_for_keyring = state_for_secrets.clone();
            let window_for_keyring = window_for_secrets.clone();
            glib::spawn_future_local(async move {
                let loaded = rx.await.unwrap_or_default();
                rustconn_core::tracing::perf::startup_phase("keyring-loaded");
                let failed = with_state_mut(&state_for_keyring, |s| {
                    s.finish_startup_keyring(loaded);
                    s.take_kdbx_keyring_failed()
                });
                // The secrets-backend banner reads the passphrase state, which
                // was empty until now.
                recheck_secret_backend_on_active_window();
                if failed && let Some(win) = window_for_keyring.upgrade() {
                    let msg = crate::i18n::i18n(
                        "KeePass password not loaded from keyring — re-enter it in Settings",
                    );
                    crate::toast::show_toast_with_action_on_window(
                        &win,
                        &msg,
                        &crate::i18n::i18n("Settings"),
                        "win.settings",
                        crate::toast::ToastType::Warning,
                    );
                }
            });
        }

        // The backend verdict has to be reachable again after startup, because
        // changing the backend in Settings is exactly when it stops being true.
        // Until now `check_secret_backend_available` ran only here, so selecting
        // a backend that cannot work on this system was accepted in silence and
        // the banner explaining why did not appear until the next launch.
        if let Some(win) = window_for_secrets.upgrade() {
            register_secret_backend_recheck(
                &win,
                &state_for_secrets,
                &sidebar_for_secrets,
                &secret_banner_for_secrets,
            );
        }

        // Phase 2: Bitwarden auto-unlock (only when Bitwarden is the preferred backend)
        if needs_bitwarden {
            // Clone settings for the background thread (Send + 'static)
            let secret_settings = state_for_secrets.borrow().settings().secrets.clone();

            // Channel to receive the result on the GTK main thread
            let (tx, rx) = tokio::sync::oneshot::channel::<bool>();

            // The indicator reads "unlocking" while a stored password is tried.
            crate::secret_lock::set_unlocking(true);

            // Run slow Bitwarden unlock in a background thread
            std::thread::spawn(move || {
                // Resolve bw CLI path first (probes Flatpak dirs and PATH by
                // spawning `bw --version` — a Node.js cold start that takes
                // seconds inside flatpak; it used to run on the GTK main
                // thread and froze the UI right after startup). The result is
                // cached process-wide, so later callers get it instantly.
                let _ = rustconn_core::secret::resolve_bw_cmd();
                let rt = match tokio::runtime::Runtime::new() {
                    Ok(rt) => rt,
                    Err(e) => {
                        tracing::warn!("Failed to create runtime for Bitwarden unlock: {e}");
                        let _ = tx.send(false);
                        return;
                    }
                };

                // Bounded like the connect path's unlock. `auto_unlock` runs one
                // caller at a time, so an unbounded startup unlock would hold up
                // every connect queued behind it for as long as `bw` took.
                let unlock = rt.block_on(async {
                    tokio::time::timeout(
                        std::time::Duration::from_secs(30),
                        rustconn_core::secret::auto_unlock(&secret_settings),
                    )
                    .await
                });
                match unlock {
                    Ok(Ok(backend)) => {
                        tracing::info!("Bitwarden vault unlocked at startup");
                        // Signal readiness FIRST — the UI shows the vault as
                        // unlocked without waiting for the sync below.
                        let _ = tx.send(true);
                        // Then warm the vault in the background, on this
                        // thread's still-live runtime (dropped when the closure
                        // ends). `auto_unlock` no longer syncs on the critical
                        // path (#353: it cost ~6 s to a ready vault); this keeps
                        // the local copy fresh so the first retrieve finds
                        // nothing to do. `sync_if_due` is gated AND serialized,
                        // so a connect made the instant this starts does not run
                        // a second `bw sync` beside it. Bounded like the unlock.
                        let synced = rt.block_on(async {
                            tokio::time::timeout(
                                std::time::Duration::from_secs(30),
                                backend.sync_if_due(),
                            )
                            .await
                        });
                        match synced {
                            Ok(Ok(())) => {
                                tracing::debug!("Bitwarden: background startup sync complete");
                            }
                            Ok(Err(e)) => {
                                tracing::warn!("Bitwarden: background startup sync failed: {e}");
                            }
                            Err(_) => {
                                tracing::warn!(
                                    "Bitwarden: background startup sync timed out after 30s"
                                );
                            }
                        }
                    }
                    Ok(Err(e)) => {
                        tracing::warn!("Bitwarden auto-unlock at startup failed: {e}");
                        let _ = tx.send(false);
                    }
                    Err(_) => {
                        tracing::warn!("Bitwarden auto-unlock at startup timed out after 30s");
                        let _ = tx.send(false);
                    }
                }
            });

            // Wait for the result on the GTK main loop (non-blocking)
            let state_for_poll = state_for_secrets.clone();
            let sidebar_for_poll = sidebar_for_secrets.clone();
            let window_for_poll = window_for_secrets.clone();
            let secret_banner_for_poll = secret_banner_for_secrets.clone();
            glib::spawn_future_local(async move {
                let unlocked = rx.await;
                crate::secret_lock::set_unlocking(false);
                if matches!(unlocked, Ok(true)) {
                    // A connect made before the vault was open may have found a
                    // secret global variable unreadable; ask again.
                    crate::vault_ops::forget_global_secret_misses();
                }
                refresh_sidebar_secret_status(&state_for_poll, &sidebar_for_poll);
                check_secret_backend_available(
                    &state_for_poll,
                    &window_for_poll,
                    &secret_banner_for_poll,
                    &sidebar_for_poll,
                );
                prompt_unlock_at_startup(&state_for_poll, &window_for_poll);
                if unlocked.is_ok() {
                    tracing::info!("Secret backends initialized after window presentation");
                } else {
                    tracing::warn!("Bitwarden unlock thread disconnected");
                }
            });
        } else {
            // No Bitwarden — just refresh sidebar status immediately
            refresh_sidebar_secret_status(&state_for_secrets, &sidebar_for_secrets);
            check_secret_backend_available(
                &state_for_secrets,
                &window_for_secrets,
                &secret_banner_for_secrets,
                &sidebar_for_secrets,
            );
            prompt_unlock_at_startup(&state_for_secrets, &window_for_secrets);
            tracing::info!("Secret backends initialized after window presentation");
        }
    });
}

/// Feeds the macOS screen-lock and sleep notifications into `lock_events`.
///
/// The notifications arrive on the main run loop, which is the GTK main loop,
/// so the handler only hands the event to `lock_events::notify`; the
/// subscribers run on its dispatch thread. The observers stay registered until
/// `shutdown`. Called on every platform so this bridge is compiled everywhere;
/// off macOS `rustconn_lock_sys::observe` registers nothing and answers
/// `Unsupported`, and the D-Bus listener is the source.
fn observe_macos_lock_signals(app: &adw::Application) {
    use rustconn_lock_sys::ObserveOutcome;

    match rustconn_lock_sys::observe(|signal| {
        rustconn_core::lock_events::notify(lock_event(signal));
    }) {
        ObserveOutcome::Observing(observers) => {
            tracing::debug!("lock listener: observing macOS screen lock and sleep");
            let observers = RefCell::new(Some(observers));
            app.connect_shutdown(move |_| {
                // Dropping the guard unregisters both observers.
                observers.borrow_mut().take();
            });
        }
        ObserveOutcome::Unsupported => {}
        refused @ ObserveOutcome::OffMainThread => {
            tracing::warn!(
                reason = refused.describe(),
                "lock listener: macOS screen lock and sleep are not observed"
            );
        }
    }
}

/// The `lock_events` event a macOS lock signal stands for. Sleep maps onto
/// `Suspending`, so every subscriber treats it as the login1 suspend.
const fn lock_event(
    signal: rustconn_lock_sys::LockSignal,
) -> rustconn_core::lock_events::LockEvent {
    use rustconn_core::lock_events::LockEvent;
    use rustconn_lock_sys::LockSignal;

    match signal {
        LockSignal::ScreenLocked => LockEvent::ScreenLocked,
        LockSignal::WillSleep => LockEvent::Suspending,
    }
}

/// Attempts to create the macOS tray icon with retry logic.
///
/// On macOS Sequoia 15.5+, GTK4 apps launched via LaunchServices (`open`,
/// Finder, Dock) cannot acquire a FrontBoardServices scene for NSStatusItem.
/// This is a known limitation of GTK4's GDK macOS backend which does not
/// perform the proper scene handshake with ControlCenter's statusitems
/// service. The icon is "created" (API returns Ok) but not displayed.
///
/// When launched directly from terminal (bypassing LaunchServices), the
/// status item uses the legacy codepath and works correctly.
///
/// This function retries creation in case a future macOS update or GTK4
/// fix resolves the scene registration issue.
#[cfg(feature = "tray-macos")]
fn try_create_macos_tray(state: SharedAppState, tray_manager: SharedTrayManager, attempt: u32) {
    const MAX_ATTEMPTS: u32 = 3;
    // Retry delays: 3s, 5s after initial 2s delay
    const RETRY_DELAYS_MS: [u64; 2] = [3000, 5000];

    if let Some(tray) = TrayManager::new() {
        let mut initial_cache = TrayStateCache::default();
        // The 2 s sync in `setup_tray_handling` fills in the live count.
        update_tray_state(&tray, &state, 0, &mut initial_cache);
        *tray_manager.borrow_mut() = Some(tray);
        TRAY_ACTIVE.store(true, std::sync::atomic::Ordering::Relaxed);
        if attempt > 0 {
            tracing::info!(attempt, "macOS tray icon created (after retry)");
        } else {
            tracing::info!("macOS tray icon created successfully");
        }
    } else if attempt + 1 < MAX_ATTEMPTS {
        let next_delay = RETRY_DELAYS_MS[attempt as usize];
        tracing::debug!(
            attempt,
            next_delay_ms = next_delay,
            "macOS tray icon creation failed — retrying"
        );
        let next_attempt = attempt + 1;
        glib::timeout_add_local_once(std::time::Duration::from_millis(next_delay), move || {
            try_create_macos_tray(state, tray_manager, next_attempt);
        });
    } else {
        tracing::warn!(
            attempts = MAX_ATTEMPTS,
            "macOS tray icon unavailable when launched via Finder/Dock \
             (known GTK4 limitation on macOS Sequoia 15.5+). \
             Tray icon works when launched from terminal."
        );
    }
}

/// Updates the tray icon state from the application state
///
/// Only updates if state has actually changed to avoid unnecessary work.
///
/// `session_count` is the live count from
/// [`crate::window::open_session_count`] — tabs, detached windows and external
/// viewers. It used to come from `AppState::active_sessions()`, whose
/// `SessionManager` the GUI never registers a session in, so the tray always
/// reported zero.
fn update_tray_state(
    tray: &TrayManager,
    state: &SharedAppState,
    session_count: usize,
    last_state: &mut TrayStateCache,
) {
    let state_ref = state.borrow();

    // Update active session count only if changed
    #[expect(
        clippy::cast_possible_truncation,
        reason = "value range fits the target type by construction in this code path"
    )]
    let session_count_u32 = session_count as u32;

    if last_state.session_count != session_count_u32 {
        tray.set_active_sessions(session_count_u32);
        last_state.session_count = session_count_u32;
    }

    // The menu shows connection names, so it lists none while locked. Zeroed
    // hashes bring the lists back on the first sync after the unlock.
    if crate::app_lock::is_locked() {
        if last_state.connections_hash != 0 || last_state.favorites_hash != 0 {
            tray.set_recent_connections(Vec::new());
            tray.set_favorites(Vec::new());
            last_state.connections_hash = 0;
            last_state.favorites_hash = 0;
        }
        return;
    }

    // Update recent connections only if connection list has changed
    // Use DefaultHasher for a proper dirty check instead of a simple sum
    let connections_hash = {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};
        let mut hasher = DefaultHasher::new();
        for c in state_ref
            .list_connections()
            .iter()
            .filter(|c| c.last_connected.is_some())
        {
            c.id.hash(&mut hasher);
            c.last_connected.map(|t| t.timestamp()).hash(&mut hasher);
        }
        hasher.finish() as i64
    };

    if last_state.connections_hash != connections_hash {
        let mut connections: Vec<_> = state_ref
            .list_connections()
            .iter()
            .filter(|c| c.last_connected.is_some())
            .map(|c| (c.id, c.name.clone(), c.last_connected))
            .collect();
        connections.sort_by_key(|b| std::cmp::Reverse(b.2));
        let recent: Vec<_> = connections
            .into_iter()
            .take(10)
            .map(|(id, name, _)| (id, name))
            .collect();
        tray.set_recent_connections(recent);
        last_state.connections_hash = connections_hash;
    }

    // Update favorites (pinned connections) only when the pinned set or its
    // order changed. The hash covers id + pin_order so a re-pin that only
    // reorders still refreshes the tray, but an unrelated edit does not.
    let favorites_hash = {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};
        let mut hasher = DefaultHasher::new();
        for c in state_ref.list_connections().iter().filter(|c| c.is_pinned) {
            c.id.hash(&mut hasher);
            c.pin_order.hash(&mut hasher);
            c.name.hash(&mut hasher);
        }
        hasher.finish() as i64
    };

    if last_state.favorites_hash != favorites_hash {
        let mut favorites: Vec<_> = state_ref
            .list_connections()
            .iter()
            .filter(|c| c.is_pinned)
            .map(|c| (c.id, c.name.clone(), c.pin_order))
            .collect();
        // Match the sidebar's Favorites order: pin_order, then name.
        favorites.sort_by(|a, b| match a.2.cmp(&b.2) {
            std::cmp::Ordering::Equal => a.1.to_lowercase().cmp(&b.1.to_lowercase()),
            other => other,
        });
        let favorites: Vec<_> = favorites
            .into_iter()
            .map(|(id, name, _)| (id, name))
            .collect();
        tray.set_favorites(favorites);
        last_state.favorites_hash = favorites_hash;
    }
}

/// Cache for tray state to avoid unnecessary updates
#[derive(Default)]
struct TrayStateCache {
    session_count: u32,
    connections_hash: i64,
    favorites_hash: i64,
}

/// Window actions the tray activates, named as the window's own action map
/// spells them — **without** a `win.` prefix.
///
/// The distinction is what broke every session-opening tray item. There are two
/// ways to activate a window action from code and they take different names:
///
/// - `ActionGroupExt::activate_action(&window, ..)` — the window *is* the
///   `GActionGroup`, so the name is looked up verbatim in its action map and a
///   prefix must not be present. This is what the rest of the codebase does
///   (`window/mod.rs` for `connect-to` and the command palette).
/// - `WidgetExt::activate_action(&widget, ..)` — goes through the widget action
///   muxer, which splits the name on the first `.` to pick a group, so the
///   prefix is *required* (`app.rs` uses `"win.settings"` this way).
///
/// The tray used the second function with the first function's names. Without a
/// dot the muxer finds no group, returns `FALSE`, and the `let _ =` discarded it —
/// so Local Shell, Quick Connect and every Recent Connections entry highlighted
/// on click and then did nothing, on both the ksni and the macOS tray, which
/// share this dispatch.
const TRAY_QUICK_CONNECT_ACTION: &str = "quick-connect";
/// See [`TRAY_QUICK_CONNECT_ACTION`] for why this carries no `win.` prefix.
const TRAY_LOCAL_SHELL_ACTION: &str = "local-shell";
/// The parameterised connect action, taking a connection id.
///
/// Not `connect`: that one is `SimpleAction::new("connect", None)` and acts on
/// the *sidebar selection*, ignoring any parameter. So the tray's chosen
/// connection had nowhere to arrive even once the prefix was right, and GTK
/// would reject the activation anyway for passing a parameter to an action
/// declared without one. See [`TRAY_QUICK_CONNECT_ACTION`] for the prefix.
const TRAY_CONNECT_ACTION: &str = "connect-to";

/// Sets up event-driven tray message handling and periodic state sync.
///
/// Tray messages (user clicks) arrive over an `async_channel` and are
/// awaited on the main context, so the main loop only wakes on real events
/// instead of polling. Tray state (session count, recent connections) is
/// synced every 2 seconds with dirty-flag tracking to minimize D-Bus calls.
fn setup_tray_handling(
    app: &adw::Application,
    window: &MainWindow,
    state: SharedAppState,
    tray_manager: SharedTrayManager,
) {
    let app_weak = app.downgrade();
    let window_weak = window.gtk_window().downgrade();

    // --- Event-driven message handling ---
    // The tray is created asynchronously (background D-Bus registration on
    // Linux, delayed retries on macOS), so first wait for it to appear,
    // then await messages with no further wakeups.
    let tray_for_msgs = tray_manager.clone();
    let app_for_msgs = app_weak;
    let window_for_msgs = window_weak;
    // Needed by the Quit message to decide whether the confirmation dialog will
    // appear, which decides whether the tray-hidden window has to be presented.
    let notebook_for_tray = window.notebook_rc();
    glib::spawn_future_local(async move {
        // Tray init normally completes within ~5s (macOS retries take up
        // to ~16s). Give up after 30s (120 × 250ms) — creation failed.
        const STARTUP_WAIT_TICKS: u32 = 120;
        let mut ticks = 0u32;
        let receiver = loop {
            let maybe_rx = tray_for_msgs
                .borrow()
                .as_ref()
                .map(TrayManager::message_receiver);
            if let Some(rx) = maybe_rx {
                break rx;
            }
            ticks += 1;
            if ticks > STARTUP_WAIT_TICKS {
                return;
            }
            glib::timeout_future(std::time::Duration::from_millis(250)).await;
        };

        while let Ok(msg) = receiver.recv().await {
            let Some(app) = app_for_msgs.upgrade() else {
                break;
            };

            // Stop handling if the window has been finalized to avoid
            // interacting with stale GTK objects.
            if window_for_msgs.upgrade().is_none() {
                break;
            }

            if tray_for_msgs.borrow().is_none() {
                break;
            }

            // This path had no logging at all, which is why a tray item that did
            // nothing was indistinguishable from a click that never arrived: the
            // absence of output proved neither. One line here answers that,
            // because the message is logged before anything can silently fail.
            tracing::debug!(?msg, "handling tray message");

            // Quit goes through its action, which knows about the lock. Anything
            // else would show or start something.
            if crate::app_lock::is_locked() {
                if matches!(msg, TrayMessage::Quit) {
                    gio::prelude::ActionGroupExt::activate_action(&app, "quit", None);
                } else {
                    crate::app_lock::present();
                }
                continue;
            }

            match msg {
                TrayMessage::ShowWindow => {
                    if let Some(win) = window_for_msgs.upgrade() {
                        crate::tray::present_activated(&win);
                    }
                }
                TrayMessage::ToggleWindow => {
                    // A window behind others is visible too, and hiding it then
                    // is the opposite of what the click asks for: only the
                    // window the user is working in hides (as KDE's own
                    // status notifier items do); any other comes to the front.
                    if let Some(win) = window_for_msgs.upgrade() {
                        if win.is_visible() && win.is_active() {
                            win.set_visible(false);
                        } else {
                            crate::tray::present_activated(&win);
                        }
                    }
                }
                TrayMessage::Connect(conn_id) => {
                    if let Some(win) = window_for_msgs.upgrade() {
                        crate::tray::present_activated(&win);
                        gio::prelude::ActionGroupExt::activate_action(
                            &win,
                            TRAY_CONNECT_ACTION,
                            Some(&conn_id.to_string().to_variant()),
                        );
                    }
                }
                TrayMessage::QuickConnect => {
                    if let Some(win) = window_for_msgs.upgrade() {
                        crate::tray::present_activated(&win);
                        gio::prelude::ActionGroupExt::activate_action(
                            &win,
                            TRAY_QUICK_CONNECT_ACTION,
                            None,
                        );
                    }
                }
                TrayMessage::LocalShell => {
                    if let Some(win) = window_for_msgs.upgrade() {
                        crate::tray::present_activated(&win);
                        gio::prelude::ActionGroupExt::activate_action(
                            &win,
                            TRAY_LOCAL_SHELL_ACTION,
                            None,
                        );
                    }
                }
                TrayMessage::Quit => {
                    // Route through the `quit` action rather than calling
                    // `app.quit()`, which skipped the session teardown entirely:
                    // quitting from the tray left external viewers (#209),
                    // detached windows (#236) and every session child (#304)
                    // behind. This is the exit path a tray user actually takes,
                    // so fixing #304 only in the window handler would have missed
                    // exactly the people who hit it.
                    //
                    // The action may raise the close-confirmation dialog, and an
                    // AdwDialog parented to a tray-hidden window is never drawn —
                    // the quit would look like it did nothing. So the window is
                    // presented first whenever there is something to confirm.
                    //
                    // `open > 0` is the whole guard, and deliberately so. It used
                    // to also require `!win.is_visible()`, which answers a
                    // different question than the one that matters: a window can
                    // be visible and still not be the window in front of the user
                    // — behind others, on another workspace, or merely unfocused.
                    // In each of those the present was skipped, the dialog was
                    // drawn on a surface nobody was watching, and quitting from
                    // the tray meant going to look for the confirmation by hand.
                    // On an already-visible window `present` raises and focuses
                    // it, which is what asking to quit should do, so there is
                    // nothing here to protect against. The flash that guard was
                    // written to avoid is prevented by `open > 0` by itself: with
                    // nothing to confirm the window is never touched at all.
                    let external =
                        crate::window::external_session_registry().map_or(0, |r| r.active_count());
                    let open = crate::window::open_session_count(
                        notebook_for_tray.session_count(),
                        notebook_for_tray.detached_count(),
                        external,
                    );
                    if open > 0
                        && let Some(win) = window_for_msgs.upgrade()
                    {
                        crate::tray::present_activated(&win);
                    }
                    gio::prelude::ActionGroupExt::activate_action(&app, "quit", None);
                }
            }
        }
    });

    // --- Slow state sync (2 seconds) ---
    // Updates session count and recent connections with dirty-flag tracking.
    let state_clone = state;
    {
        let state = state_clone.clone();
        crate::app_lock::on_lock(move || crate::state::forget_all_cached_credentials(&state));
    }
    let tray_for_state = tray_manager;
    let state_cache = std::rc::Rc::new(std::cell::RefCell::new(TrayStateCache::default()));
    let window_for_state = window.gtk_window().downgrade();
    let notebook_for_state = window.notebook_rc();

    glib::timeout_add_local(std::time::Duration::from_secs(2), move || {
        let tray_ref = tray_for_state.borrow();
        let Some(tray) = tray_ref.as_ref() else {
            return glib::ControlFlow::Continue;
        };
        if window_for_state.upgrade().is_none() {
            // Window has been finalized — stop polling to avoid
            // touching stale GTK objects.
            return glib::ControlFlow::Break;
        }
        // Same count the quit confirmation uses, so the tray and the dialog
        // never disagree about how many sessions are open.
        let external = crate::window::external_session_registry().map_or(0, |r| r.active_count());
        let open = crate::window::open_session_count(
            notebook_for_state.session_count(),
            notebook_for_state.detached_count(),
            external,
        );
        update_tray_state(tray, &state_clone, open, &mut state_cache.borrow_mut());
        glib::ControlFlow::Continue
    });
}

/// Installs the debounced connection-history flusher.
///
/// `record_connection_*` used to serialize and write `history.toml` inline
/// on the GTK main thread (twice per session). Instead they now mark the
/// history dirty and wake this task, which coalesces a burst of changes
/// into a single write performed on a background thread.
fn setup_history_flush(state: &SharedAppState) {
    /// Changes arriving within this window are written together; small
    /// enough that history survives crashes, large enough to coalesce a
    /// session's start/end pair.
    const DEBOUNCE: std::time::Duration = std::time::Duration::from_secs(2);

    let (tx, rx) = async_channel::unbounded::<()>();
    state.borrow_mut().set_history_dirty_sender(tx.clone());
    let state_weak = std::rc::Rc::downgrade(state);

    glib::spawn_future_local(async move {
        while rx.recv().await.is_ok() {
            glib::timeout_future(DEBOUNCE).await;
            // Drain wake-ups that accumulated during the debounce window.
            while rx.try_recv().is_ok() {}

            let Some(state) = state_weak.upgrade() else {
                break;
            };
            let Ok(state_ref) = state.try_borrow() else {
                // State is borrowed right now — retry on the next wake-up.
                let _ = tx.try_send(());
                continue;
            };
            let snapshot = state_ref.take_history_snapshot_if_dirty();
            drop(state_ref);
            if let Some((config_manager, entries)) = snapshot {
                std::thread::spawn(move || {
                    if let Err(e) = config_manager.save_history(&entries) {
                        tracing::error!(%e, "Failed to save connection history");
                    }
                });
            }
        }
    });
}

/// Installs the debounced settings flusher for `request_settings_save`
/// (search history): a burst of requests becomes one write. The write stays
/// on the main thread so it cannot race a later `update_settings` save.
fn setup_settings_flush(state: &SharedAppState) {
    const DEBOUNCE: std::time::Duration = std::time::Duration::from_secs(1);
    let (tx, rx) = async_channel::unbounded::<()>();
    state.borrow_mut().set_settings_dirty_sender(tx.clone());
    let state_weak = std::rc::Rc::downgrade(state);
    glib::spawn_future_local(async move {
        while rx.recv().await.is_ok() {
            glib::timeout_future(DEBOUNCE).await;
            while rx.try_recv().is_ok() {}
            let Some(state) = state_weak.upgrade() else {
                break;
            };
            let Ok(state_ref) = state.try_borrow() else {
                let _ = tx.try_send(());
                continue;
            };
            state_ref.flush_settings_if_dirty();
        }
    });
}

/// Registers `win.recheck-secret-backend`, which re-probes the selected backend
/// and updates the sidebar indicator and the banner.
///
/// An action rather than a function the settings callback calls directly: the
/// probe needs the application state, the sidebar and the banner, and
/// `MainWindow::show_settings_dialog` holds none of the three — it has a plain
/// `adw::ApplicationWindow`. Threading all three through the dialog's parameter
/// list to reach one call site would be the larger change, and an action is the
/// mechanism the rest of this window already uses for exactly that reason
/// (`win.settings` is activated the same way from a toast).
///
/// Activated after a settings save so the verdict follows the selection instead
/// of describing whatever was selected at launch.
fn register_secret_backend_recheck(
    window: &adw::ApplicationWindow,
    state: &SharedAppState,
    sidebar: &std::rc::Rc<crate::sidebar::ConnectionSidebar>,
    secret_banner: &adw::Banner,
) {
    let action = gio::SimpleAction::new("recheck-secret-backend", None);
    let state = state.clone();
    let sidebar = sidebar.clone();
    let banner = secret_banner.clone();
    let window_weak = window.downgrade();
    action.connect_activate(move |_, _| {
        // Probe the borrow before the two helpers below take `state.borrow()`:
        // this runs from a settings save, and the caller there may still be
        // inside its own `try_borrow_mut` scope on the same state. A missed
        // refresh costs a stale banner until the next launch; a panic costs
        // the session.
        if state.try_borrow().is_err() {
            tracing::debug!(
                "secret backend re-check skipped: application state is borrowed elsewhere"
            );
            return;
        }
        refresh_sidebar_secret_status(&state, &sidebar);
        check_secret_backend_available(&state, &window_weak, &banner, &sidebar);
        // A save in Settings or in Backends may have added or removed the
        // backend that lists vault entries.
        if let Some(window) = window_weak.upgrade() {
            crate::vault_ops::refresh_vault_entry_action(
                &window,
                &state.borrow().settings().secrets,
            );
        }
    });
    window.add_action(&action);
}

/// Re-probes the selected secret backend and refreshes its banner, from anywhere
/// without a window handle, by activating `win.recheck-secret-backend` on the
/// main window (the one that owns the action).
///
/// The startup banner is only cleared by the launch probe and by a Settings
/// save, so a vault unlocked through the *connect* flow (resolving a
/// connection's credentials) left the "vault is locked" banner up even though it
/// was now unlocked. The connect-path resolver calls this on a successful
/// resolution so the banner catches up. A no-op when there is no active window
/// or the action is absent (e.g. a detached window).
pub fn recheck_secret_backend_on_active_window() {
    use gtk4::prelude::{Cast as _, GtkApplicationExt as _, WidgetExt as _};

    let Some(app) =
        gtk4::gio::Application::default().and_then(|app| app.downcast::<gtk4::Application>().ok())
    else {
        return;
    };
    // The window that owns the action, not the active one: with Settings open
    // as a window of its own, the active window is that dialog.
    let Some(window) = app.windows().into_iter().find(|w| {
        w.downcast_ref::<adw::ApplicationWindow>().is_some_and(|w| {
            gtk4::gio::prelude::ActionMapExt::lookup_action(w, "recheck-secret-backend").is_some()
        })
    }) else {
        return;
    };
    // Deferred to idle: the caller runs inside a credential-resolution callback
    // that may still hold a state borrow the action's handler needs.
    glib::idle_add_local_once(move || {
        let _ = window.activate_action("win.recheck-secret-backend", None);
    });
}

/// Refreshes the lock indicator on the sidebar's key button.
///
/// The one place that derives the button's state, used by the startup
/// sequence, the re-check action and the window construction.
pub(crate) fn refresh_sidebar_secret_status(
    state: &SharedAppState,
    sidebar: &std::rc::Rc<crate::sidebar::ConnectionSidebar>,
) {
    // Called from idle callbacks and a post-save action; a borrow held further up
    // the stack costs one stale refresh, a panic would cost the session.
    let Ok(state_ref) = state.try_borrow() else {
        return;
    };
    let settings = &state_ref.settings().secrets;
    let (lock, name) = if crate::secret_popover::has_profiles(settings) {
        // With profiles, the button shows the most urgent of the backends in
        // use, named, so a locked work vault is not hidden by an open home one.
        let rows = crate::secret_popover::rows_in_use(&state_ref);
        crate::secret_popover::worst(&rows).map_or_else(
            || {
                (
                    rustconn_core::secret::lock_state::BackendLockState::Ready,
                    String::new(),
                )
            },
            |(lock, name)| (lock, name.to_string()),
        )
    } else {
        (
            crate::secret_lock::state_of(settings, state_ref.portable_store_unlocked(), true),
            crate::vault_ops::backend_display_name(settings.preferred_backend),
        )
    };
    drop(state_ref);
    sidebar.update_secret_state(lock, &name);
}

/// Surfaces a startup warning when the preferred secret backend cannot store
/// passwords.
///
/// Unlike the previous version, the default system-keyring backend
/// (LibSecret/Keychain) is *also* checked (R4.1): on a desktop without a
/// responding Secret Service the keyring silently failed before, leaving the
/// user with no signal until a save failed (#201). The fine-grained
/// [`BackendAvailability`] lets the warning distinguish a missing client from
/// an unresponsive service (R4.2), and it is shown in a persistent banner
/// (GNOME HIG: a state needing attention) whose button opens Settings →
/// Secrets. KeePassXC/KDBX, which use a database file rather than the keyring,
/// keep their existing file-presence toast.
///
/// [`BackendAvailability`]: rustconn_core::secret::BackendAvailability
fn check_secret_backend_available(
    state: &SharedAppState,
    window_weak: &glib::WeakRef<adw::ApplicationWindow>,
    secret_banner: &adw::Banner,
    sidebar: &std::rc::Rc<crate::sidebar::ConnectionSidebar>,
) {
    use crate::dialogs::settings::secrets_tab::detection::{
        LocalBackendState, backend_needs_probe, backend_readiness, detect_secret_backends,
    };

    let secrets = state.borrow().settings().secrets.clone();
    let backend = secrets.preferred_backend;

    // The verdict is the same one the Secrets page shows in its Status row, from
    // the same function. It used to be derived here from `BackendAvailability`,
    // which has three variants and all of them are about a keyring — so a
    // Bitwarden vault that was merely not logged in came out as `ClientMissing`
    // and the banner read "its keyring client is not installed", about a product
    // that has no keyring client and was in fact installed. That is the shape of
    // issue #312 stated by the application itself.
    //
    // The two file backends answer from local state alone, so nothing is probed
    // for them. That is not a micro-optimisation: this runs on every launch, and
    // the probe is seven child processes with a 5-second ceiling, so without this
    // branch the encrypted file — the store the fallback offer writes to, and a
    // reasonable primary choice — would pay for seven `--version` calls to be told
    // something that is a constant.
    if !backend_needs_probe(backend) {
        let local = LocalBackendState::from_settings(&secrets);
        let readiness = backend_readiness(None, backend, &local);
        crate::secret_lock::record_probe(backend, &readiness, None);
        refresh_sidebar_secret_status(state, sidebar);
        render_secret_backend_banner(
            backend,
            &readiness,
            locked_unlock_mode(state),
            secret_banner,
            window_weak,
        );
        return;
    }

    // `detect_secret_backends` spawns short-lived probes and is cached for 30s,
    // so it runs on a thread: a cold pass can cost up to the 5s probe budget, and
    // this is called on the GTK main thread both at startup and after a save.
    let banner = secret_banner.clone();
    let window_weak = window_weak.clone();
    let state = state.clone();
    let sidebar = sidebar.clone();
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let detection = detect_secret_backends(
            secrets
                .pass_store_dir
                .as_ref()
                .map(|dir| dir.display().to_string()),
        );
        let local = LocalBackendState::from_settings(&secrets);
        let _ = tx.send((
            backend_readiness(Some(&detection), backend, &local),
            detection.bitwarden_vault.clone(),
        ));
    });

    glib::spawn_future_local(async move {
        let Ok((readiness, bitwarden)) = rx.await else {
            tracing::warn!("secret backend probe thread disconnected");
            return;
        };
        crate::secret_lock::record_probe(backend, &readiness, bitwarden.as_ref());
        refresh_sidebar_secret_status(&state, &sidebar);
        render_secret_backend_banner(
            backend,
            &readiness,
            locked_unlock_mode(&state),
            &banner,
            &window_weak,
        );
    });
}

/// Asks to unlock the default backend once, when the user chose "At startup".
///
/// Runs after the window is on screen, never before: the dialog is modal but the
/// window it sits on is already up, so a slow `bw` cannot hold the launch back.
/// Only a backend RustConn unlocks itself with no stored password is asked about,
/// and a backend profile never is.
fn prompt_unlock_at_startup(
    state: &SharedAppState,
    window_weak: &glib::WeakRef<adw::ApplicationWindow>,
) {
    let Some(window) = window_weak.upgrade() else {
        return;
    };
    let Ok(state_ref) = state.try_borrow() else {
        return;
    };
    let secrets = &state_ref.settings().secrets;
    let wanted = secrets.unlock_mode == rustconn_core::config::UnlockMode::AtStartup
        && rustconn_core::secret::lock_state::can_unlock_here(secrets)
        && crate::secret_lock::state_of(secrets, state_ref.portable_store_unlocked(), true)
            .is_locked();
    drop(state_ref);
    if wanted {
        crate::secret_lock::present_unlock(&window, state, None);
    }
}

/// The unlock mode of the default backend while it is locked, `None` otherwise.
///
/// A locked backend with no stored password is the normal state of a
/// privacy-minded setup, not a fault, so the startup banner only speaks up about
/// it when the user chose to unlock by hand.
fn locked_unlock_mode(state: &SharedAppState) -> Option<rustconn_core::config::UnlockMode> {
    let state_ref = state.try_borrow().ok()?;
    let secrets = &state_ref.settings().secrets;
    crate::secret_lock::state_of(secrets, state_ref.portable_store_unlocked(), true)
        .is_locked()
        .then_some(secrets.unlock_mode)
}

/// Reveals or clears the startup banner for a readiness verdict.
///
/// Split out of [`check_secret_backend_available`] so the two routes into it — the
/// probe-free verdict computed inline, and the one that arrives from the probe
/// thread — cannot render it differently.
fn render_secret_backend_banner(
    backend: rustconn_core::config::SecretBackendType,
    readiness: &crate::dialogs::settings::secrets_tab::detection::BackendReadiness,
    locked: Option<rustconn_core::config::UnlockMode>,
    banner: &adw::Banner,
    window_weak: &glib::WeakRef<adw::ApplicationWindow>,
) {
    use rustconn_core::config::UnlockMode;

    match locked {
        // Asked for in context (or at startup): the lock indicator says it, and
        // a banner would only repeat what the user chose.
        Some(UnlockMode::OnDemand | UnlockMode::AtStartup) => {
            banner.set_revealed(false);
            return;
        }
        // The user unlocks by hand, so the banner is the reminder and its
        // button does the unlocking.
        Some(UnlockMode::Manual) => {
            banner.set_title(&crate::i18n::i18n_f(
                "{} is locked. Unlock it to use the saved passwords.",
                &[&crate::vault_ops::backend_display_name(backend)],
            ));
            banner.set_button_label(Some(&crate::i18n::i18n("Unlock…")));
            banner.set_action_name(Some("win.unlock-default-backend"));
            banner.set_revealed(true);
            return;
        }
        None => {}
    }
    // Back to the button every other message has.
    banner.set_button_label(Some(&crate::i18n::i18n("Open Settings")));
    banner.set_action_name(Some("win.settings"));

    if readiness.is_usable() {
        // Works — clear any warning left from a previous configuration.
        banner.set_revealed(false);
        return;
    }

    let backend_name = crate::vault_ops::backend_display_name(backend);
    let detail = readiness.label();
    // In a snap an unresponsive keyring is usually the interface not being
    // connected rather than a missing service (#249), which is worth saying
    // because the fix is one command.
    let message = if rustconn_core::snap::is_snap()
        && matches!(
            backend,
            rustconn_core::config::SecretBackendType::LibSecret
                | rustconn_core::config::SecretBackendType::MacOsKeychain
        ) {
        crate::i18n::i18n_f(
            "{} is selected, but the system keyring is not accessible. Run: sudo snap connect rustconn:password-manager-service — or open Settings, then Secrets, to choose another backend.",
            &[&backend_name],
        )
    } else {
        crate::i18n::i18n_f(
            "{} is selected, but it cannot store passwords yet: {}. Open Settings, then Secrets.",
            &[&backend_name, &detail],
        )
    };

    tracing::warn!(
        backend = %backend_name,
        readiness = ?readiness,
        "Selected secret backend cannot store passwords"
    );
    banner.set_title(&message);
    banner.set_revealed(true);
    // The banner lives on the window; if that is gone there is nothing left
    // to warn on, and the reveal above was a no-op on a dead widget.
    if window_weak.upgrade().is_none() {
        tracing::debug!("secret backend warning had no window to appear on");
    }
}

/// Loads CSS styles for the application from external stylesheet
fn load_css_styles() {
    let provider = gtk4::CssProvider::new();
    provider.load_from_string(include_str!("../assets/style.css"));

    // Use safe display access
    if !crate::utils::add_css_provider(&provider, gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION) {
        tracing::warn!("Failed to add CSS provider - no display available");
    }
    if crate::renderer::software_renderer_active() {
        crate::cairo_css::install();
    }
    follow_reduced_motion();
}

/// Stops the looping pulse animations while `gtk-enable-animations` is off.
///
/// GTK4 CSS has no `prefers-reduced-motion`; the setting behind it is
/// `gtk-enable-animations`, which GTK fills from the desktop (GNOME "Animations",
/// KDE animation speed set to instant via the settings portal) and which GTK
/// itself honours for its own transitions. The stylesheet's own `animation`
/// rules are ignored by that switch, so mirror it here, for every window.
fn follow_reduced_motion() {
    const STILL: &str = ".tunnel-node.starting .tunnel-status-dot, \
        togglebutton.broadcasting image { animation: none; }";
    let Some(settings) = gtk4::Settings::default() else {
        return;
    };
    let provider = gtk4::CssProvider::new();
    let apply = {
        let provider = provider.clone();
        move |settings: &gtk4::Settings| {
            provider.load_from_string(if settings.is_gtk_enable_animations() {
                ""
            } else {
                STILL
            });
        }
    };
    apply(&settings);
    settings.connect_gtk_enable_animations_notify(apply);
    crate::utils::add_css_provider(&provider, gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION + 1);
}

/// Quits without asking: saves the expanded groups and the session-restore
/// snapshot, ends every session, then `app.quit()` runs `connect_shutdown`. The
/// Quit action calls it once the user has confirmed; a termination signal calls
/// it directly.
fn quit_now(
    app: &glib::WeakRef<adw::Application>,
    state: &SharedAppState,
    sidebar: &Rc<crate::sidebar::ConnectionSidebar>,
    notebook: &crate::window::types::SharedNotebook,
) {
    // Save expanded groups state
    let expanded = sidebar.get_expanded_groups();
    if let Ok(mut state_ref) = state.try_borrow_mut() {
        let _ = state_ref.update_expanded_groups(expanded);
    }
    // The session set for "Restore sessions on startup", while the notebook
    // still knows what is live. Only the window's close_request wrote it, so
    // Ctrl+Q, the menu and tray Quit and a logout or `kill` left the snapshot of
    // the last window close (or none) for the next start to reopen.
    crate::window::session_restore::save_snapshot(state, notebook);
    // Ctrl+Q and a termination signal bypass the window's close_request
    // entirely, so the whole session teardown has to run here too: external
    // viewers (#209), session children (#304) and detached windows (#236).
    // Shared with close_request and idempotent, so both firing for one quit
    // is fine.
    crate::window::shutdown_sessions_for_exit(notebook);
    if let Some(app) = app.upgrade() {
        app.quit();
    }
}

/// Sets up application-level actions
fn setup_app_actions(
    app: &adw::Application,
    window: &MainWindow,
    state: &SharedAppState,
    _tray_manager: SharedTrayManager,
) {
    // Quit action - save expanded groups state before quitting
    let quit_action = gio::SimpleAction::new("quit", None);
    let app_weak = app.downgrade();
    // Second handle: the confirmation dialog is parented to whichever window is
    // focused, and `app_weak` is moved into the quit closure.
    let app_for_dialog = app.downgrade();
    let state_clone = state.clone();
    let sidebar_rc = window.sidebar_rc();
    let notebook_for_quit = window.notebook_rc();
    let window_for_quit = window.gtk_window().downgrade();
    quit_action.connect_activate(move |_, _| {
        let app_weak = app_weak.clone();
        let state_clone = state_clone.clone();
        let sidebar_rc = sidebar_rc.clone();
        let notebook_for_do_quit = std::rc::Rc::clone(&notebook_for_quit);

        let do_quit = move || quit_now(&app_weak, &state_clone, &sidebar_rc, &notebook_for_do_quit);

        // Confirm before quitting with open sessions (GNOME HIG) — Ctrl+Q goes
        // through app.quit() and bypasses close_request, so the same
        // confirmation dialog is shown here. Count tabless external-viewer
        // sessions too (issue #209).
        // Detached sessions have no tab either (issue #236), so they are
        // counted separately or quitting with only detached sessions open
        // would skip the confirmation.
        let external_open =
            crate::window::external_session_registry().map_or(0, |reg| reg.active_count());
        let open_sessions = crate::window::open_session_count(
            notebook_for_quit.session_count(),
            notebook_for_quit.detached_count(),
            external_open,
        );
        if open_sessions > 0 && crate::app_lock::is_locked() {
            tracing::debug!(open_sessions, "quit refused while locked");
            crate::app_lock::refuse_quit();
            return;
        }
        if open_sessions > 0 {
            // Ctrl+Q can be pressed in a detached window, which is a real
            // application window: parent the dialog there so it is not raised
            // behind (or on a tray-hidden) main window (issue #236).
            let parent = app_for_dialog
                .upgrade()
                .and_then(|app| focused_application_window(&app))
                .or_else(|| window_for_quit.upgrade().map(Cast::upcast));
            if let Some(parent) = parent {
                // `None` means the question is already on screen and has just
                // been raised — a second Quit must not stack another copy of it,
                // and must not quit either. Returning without a dialog is
                // therefore correct: the pending one owns the decision.
                if let Some(dialog) =
                    crate::window::present_close_confirmation(&parent, open_sessions)
                {
                    dialog.connect_response(Some("close"), move |_, _| do_quit());
                }
                return;
            }
            tracing::warn!(
                open_sessions,
                "quitting with open sessions but no window to confirm in"
            );
        }
        tracing::debug!(open_sessions, "quitting without confirmation");
        do_quit();
    });
    app.add_action(&quit_action);

    // About action. Like the shortcuts and help actions below it opens on the
    // focused window, so pressing it in a detached window does not put the
    // dialog on a main window that is behind it or hidden in the tray.
    let about_action = gio::SimpleAction::new("about", None);
    let app_for_about = app.downgrade();
    let window_weak = window.gtk_window().downgrade();
    about_action.connect_activate(move |_, _| {
        let parent = app_for_about
            .upgrade()
            .and_then(|app| focused_application_window(&app))
            .or_else(|| window_weak.upgrade().map(Cast::upcast));
        if let Some(window) = parent {
            show_about_dialog(&window);
        }
    });
    app.add_action(&about_action);

    // Keyboard shortcuts action
    let shortcuts_action = gio::SimpleAction::new("shortcuts", None);
    let app_for_shortcuts = app.downgrade();
    let window_weak = window.gtk_window().downgrade();
    let state_for_shortcuts = state.clone();
    shortcuts_action.connect_activate(move |_, _| {
        let parent = app_for_shortcuts
            .upgrade()
            .and_then(|app| focused_application_window(&app))
            .or_else(|| window_weak.upgrade().map(Cast::upcast));
        if let Some(window) = parent {
            // Read the bindings from settings, not from the application: while a
            // terminal has focus the single-modifier accelerators are suspended
            // (issue #216), so the live registration is not what the user has
            // configured.
            let keybindings =
                with_state(&state_for_shortcuts, |s| s.settings().keybindings.clone());
            let dialog = crate::dialogs::ShortcutsDialog::new(Some(&window), Some(&keybindings));
            dialog.show(Some(&window));
        }
    });
    app.add_action(&shortcuts_action);

    // Debug Logging action: shows the command that starts RustConn with a
    // debug log and copies it. Logging is configured once at startup from
    // `RUST_LOG`, so this cannot switch it on in the running process.
    let debug_log_action = gio::SimpleAction::new("debug-log", None);
    let app_for_debug_log = app.downgrade();
    let window_weak = window.gtk_window().downgrade();
    debug_log_action.connect_activate(move |_, _| {
        let parent = app_for_debug_log
            .upgrade()
            .and_then(|app| focused_application_window(&app))
            .or_else(|| window_weak.upgrade().map(Cast::upcast));
        if let Some(window) = parent {
            show_debug_log_dialog(&window);
        }
    });
    app.add_action(&debug_log_action);

    // Help action (F1): opens the user guide, the same page as the AppStream
    // `help` URL. Parented to the focused window so the portal's chooser, if
    // one appears, is in front of the window the user pressed F1 in.
    let help_action = gio::SimpleAction::new("help", None);
    let app_for_help = app.downgrade();
    let window_weak = window.gtk_window().downgrade();
    help_action.connect_activate(move |_, _| {
        let parent = app_for_help
            .upgrade()
            .and_then(|app| focused_application_window(&app))
            .or_else(|| window_weak.upgrade().map(Cast::upcast));
        open_user_guide(parent.as_ref());
    });
    app.add_action(&help_action);

    // Set up keyboard shortcuts dynamically from settings
    apply_keybindings(app, state);
}

/// Application actions whose single-`<Control>` accelerators collide with
/// common terminal/readline chords and are suspended while a terminal or
/// embedded viewer has focus (issue #197).
const TERMINAL_CONFLICTING_ACTIONS: &[&str] = &[
    "win.search",             // Ctrl+F
    "win.command-palette",    // Ctrl+P
    "win.new-connection",     // Ctrl+N
    "win.close-tab",          // Ctrl+W
    "win.show-history",       // Ctrl+H
    "win.move-to-group",      // Ctrl+M
    "win.import",             // Ctrl+I
    "win.password-generator", // Ctrl+G (abort in emacs/nano/vim)
    "win.ssh-tunnels",        // Ctrl+T (transpose-chars in readline)
];

/// Applies keyboard shortcuts from settings, falling back to defaults.
///
/// Reads the keybinding registry from `rustconn_core::default_keybindings()` and
/// applies user overrides from `AppSettings.keybindings`. This is the single
/// source of truth for all application keyboard shortcuts.
///
/// Note: Enter, Delete, Ctrl+E, Ctrl+D are NOT registered globally to avoid
/// intercepting keys when VTE terminal or embedded viewers have focus.
/// These are handled by the sidebar's `EventControllerKey` instead.
/// See: <https://github.com/totoshko88/RustConn/issues/4>
pub fn apply_keybindings(app: &adw::Application, state: &SharedAppState) {
    let keybinding_settings = with_state(state, |s| s.settings().keybindings.clone());
    register_keybindings(app, &keybinding_settings);
}

fn register_keybindings(app: &adw::Application, keybinding_settings: &KeybindingSettings) {
    let defaults = rustconn_core::default_keybindings();

    for def in &defaults {
        let accels = keybinding_settings.registered_accels(def);
        app.set_accels_for_action(&def.action, &accels);
    }
}

/// Enables or disables keyboard passthrough mode.
///
/// When passthrough is enabled, all keybindings are removed except those in
/// `passthrough_exceptions` (only the toggle itself by default).
/// This allows all key combinations to reach the VTE terminal or embedded
/// viewer without being intercepted by the application.
///
/// When passthrough is disabled, all keybindings are restored from settings. The
/// toggle is usually pressed in a session, which keeps the focus and so sends no
/// focus event; the accelerators that collide with it are suspended again here.
///
/// Per-connection command-macro accels are not in that table; the
/// `win.toggle-passthrough` handler asks `window::macro_dispatch` to drop and
/// later restore them.
///
/// Note: the F10 primary-menu key and `AdwTabView`'s built-in tab shortcuts
/// are GTK-internal bindings, not application accelerators, so they are
/// suspended separately — the header-bar menu button's `primary` property and
/// `TerminalNotebook::set_keyboard_passthrough` (see the
/// `win.toggle-passthrough` action handler). Compositor shortcuts (Alt+Tab,
/// Super) never reach the application on their own; the focused session asks
/// for them, see `TerminalNotebook::attach_shortcut_inhibit`.
pub fn set_passthrough(app: &adw::Application, state: &SharedAppState, enable: bool) {
    if enable {
        let exceptions = with_state(state, |s| {
            s.settings().keybindings.passthrough_exceptions.clone()
        });
        let defaults = rustconn_core::default_keybindings();
        let keybinding_settings = with_state(state, |s| s.settings().keybindings.clone());

        for def in &defaults {
            if exceptions.contains(&def.action) {
                // Keep exception bindings active
                let accels = keybinding_settings.registered_accels(def);
                app.set_accels_for_action(&def.action, &accels);
            } else {
                // Remove all other bindings
                app.set_accels_for_action(&def.action, &[]);
            }
        }
    } else {
        let (keybindings, keeps_ctrl) = with_state(state, |s| {
            let settings = s.settings();
            (
                settings.keybindings.clone(),
                settings.ui.terminal_passthrough_ctrl,
            )
        });
        leave_passthrough(app, &keybindings, keeps_ctrl && TERMINAL_FOCUSED.get());
    }
}

/// Registers every accelerator again, except the ones the focused session uses when
/// `in_session` is set.
fn leave_passthrough(app: &adw::Application, keybindings: &KeybindingSettings, in_session: bool) {
    register_keybindings(app, keybindings);
    if in_session {
        suspend_accels(app, keybindings);
    }
}

/// Records whether a terminal or embedded viewer has the keyboard focus, for
/// [`set_passthrough`].
pub fn set_terminal_focused(focused: bool) {
    TERMINAL_FOCUSED.set(focused);
}

/// Suspends the single-`<Control>` accelerators that collide with the terminal.
///
/// For every action in [`TERMINAL_CONFLICTING_ACTIONS`], removes only the
/// single-modifier accelerators (e.g. `<Control>w`) while keeping
/// multi-modifier variants (e.g. `<Control><Shift>w`) active. This lets
/// readline chords (Ctrl+F/P/N/W…) reach the focused VTE terminal while
/// still allowing `Ctrl+Shift+W` to close a tab (issue #216).
///
/// This is stateless: restore the full set of accelerators with
/// [`restore_terminal_accels`] when focus leaves the terminal.
pub fn suspend_terminal_accels(app: &adw::Application, state: &SharedAppState) {
    let keybinding_settings = with_state(state, |s| s.settings().keybindings.clone());
    suspend_accels(app, &keybinding_settings);
}

fn suspend_accels(app: &adw::Application, keybinding_settings: &KeybindingSettings) {
    let defaults = rustconn_core::default_keybindings();

    for def in &defaults {
        if !TERMINAL_CONFLICTING_ACTIONS.contains(&def.action.as_str()) {
            continue;
        }
        // Keep only multi-modifier accelerators (those with more than one
        // modifier flag set, e.g. Ctrl+Shift). Single-Control chords are
        // dropped so they pass through to VTE/readline.
        let kept: Vec<&str> = keybinding_settings
            .registered_accels(def)
            .into_iter()
            .filter(|accel| is_multi_modifier(accel))
            .collect();
        app.set_accels_for_action(&def.action, &kept);
    }
}

/// Restores the terminal-conflicting accelerators from settings.
///
/// Re-applies the accelerators for only the actions in
/// [`TERMINAL_CONFLICTING_ACTIONS`], resolving each from the live keybinding
/// settings (mirroring [`apply_keybindings`]). Non-conflicting actions are left
/// untouched. Called when focus leaves the terminal/viewer (issue #197).
pub fn restore_terminal_accels(app: &adw::Application, state: &SharedAppState) {
    let keybinding_settings = with_state(state, |s| s.settings().keybindings.clone());
    let defaults = rustconn_core::default_keybindings();

    for def in &defaults {
        if TERMINAL_CONFLICTING_ACTIONS.contains(&def.action.as_str()) {
            let accels = keybinding_settings.registered_accels(def);
            app.set_accels_for_action(&def.action, &accels);
        }
    }
}

/// Returns `true` if a GTK accelerator string uses more than one modifier key.
///
/// Single-modifier accelerators like `<Control>w` return `false`; multi-modifier
/// ones like `<Control><Shift>w` or `<Control><Alt>x` return `true`. Also
/// considers function keys (F1–F35) and Page_Up/Page_Down/Tab as non-conflicting
/// with readline, so they are always kept.
///
/// This is used by [`suspend_terminal_accels`] to decide which accelerators to
/// keep active while the terminal has focus (issue #216).
fn is_multi_modifier(accel: &str) -> bool {
    // Function keys and navigation keys never conflict with readline.
    let key_part = accel.rsplit('>').next().unwrap_or(accel);
    if key_part.starts_with('F')
        && key_part.len() > 1
        && key_part[1..].chars().all(|c| c.is_ascii_digit())
    {
        return true;
    }
    if matches!(key_part, "Page_Up" | "Page_Down" | "Tab" | "ISO_Left_Tab") {
        return true;
    }

    // Count distinct modifier tokens (<Control>, <Shift>, <Alt>, <Super>, <Meta>).
    let modifiers = ["<Control>", "<Ctrl>", "<Primary>"];
    let extra_modifiers = ["<Shift>", "<Alt>", "<Super>", "<Meta>"];

    let has_ctrl = modifiers
        .iter()
        .any(|m| accel.to_ascii_lowercase().contains(&m.to_ascii_lowercase()));
    let has_extra = extra_modifiers
        .iter()
        .any(|m| accel.to_ascii_lowercase().contains(&m.to_ascii_lowercase()));

    // Multi-modifier = Ctrl + at least one more modifier.
    has_ctrl && has_extra
}

/// The user guide: the Help action, the About dialog's link and the AppStream
/// `help` URL in the metainfo all point here.
const USER_GUIDE_URL: &str = "https://github.com/totoshko88/RustConn/blob/main/docs/USER_GUIDE.md";

/// Opens the user guide in the default browser.
///
/// A failure is shown as a toast. Dismissing the portal's app chooser is not a
/// failure and is only logged.
fn open_user_guide(parent: Option<&gtk4::Window>) {
    gtk4::UriLauncher::new(USER_GUIDE_URL).launch(parent, gio::Cancellable::NONE, |result| {
        let Err(error) = result else {
            return;
        };
        if error.matches(gtk4::DialogError::Dismissed) {
            tracing::debug!("user guide: app chooser dismissed");
            return;
        }
        tracing::warn!(%error, url = USER_GUIDE_URL, "could not open the user guide");
        crate::toast::show_error_toast_on_active_window(&crate::i18n::i18n_f(
            "The user guide could not be opened. Check your default browser and try again. Details: {}",
            &[&error.to_string()],
        ));
    });
}

/// Command that starts RustConn with an RDP-oriented debug log.
///
/// `info` for everything plus `debug` for the RDP client only keeps the log
/// small. The `sspi` and `ironrdp` directives are forced to `warn` in
/// `main.rs` whatever this string says, so the account password cannot reach
/// the log through it.
fn debug_log_command(flatpak: bool) -> String {
    const FILTER: &str = "info,rustconn_core::rdp_client=debug";
    if flatpak {
        format!("flatpak run --env=RUST_LOG={FILTER} {APP_ID} 2>&1 | tee rustconn.log")
    } else {
        format!("RUST_LOG={FILTER} rustconn 2>&1 | tee rustconn.log")
    }
}

/// Explains how to collect a debug log and offers to copy the command.
fn show_debug_log_dialog(parent: &gtk4::Window) {
    let command = debug_log_command(rustconn_core::flatpak::is_flatpak());
    let body = gettext(
        "Quit RustConn, then run this command in a terminal and reproduce the problem. The log is written to rustconn.log in the current directory. Passwords are never logged, but the log contains host names, user names and file paths. Read it before you share it.",
    );
    let dialog = adw::AlertDialog::new(Some(&gettext("Debug Logging")), Some(&body));
    // The command is a long unbroken line: show it in a scrollable monospace
    // view instead of in the wrapped body text.
    let text_view = gtk4::TextView::builder()
        .buffer(&gtk4::TextBuffer::builder().text(&command).build())
        .editable(false)
        .monospace(true)
        .wrap_mode(gtk4::WrapMode::Char)
        .top_margin(8)
        .bottom_margin(8)
        .left_margin(8)
        .right_margin(8)
        .build();
    text_view.set_accessible_role(gtk4::AccessibleRole::Label);
    let scrolled = gtk4::ScrolledWindow::builder()
        .max_content_width(560)
        .max_content_height(160)
        .propagate_natural_height(true)
        .child(&text_view)
        .build();
    scrolled.add_css_class("card");
    dialog.set_extra_child(Some(&scrolled));
    dialog.add_response("close", &gettext("Close"));
    dialog.add_response("copy", &gettext("Copy Command"));
    dialog.set_response_appearance("copy", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("close"));
    dialog.set_close_response("close");
    let display = gtk4::prelude::WidgetExt::display(parent);
    dialog.connect_response(None, move |_, response| {
        if response == "copy" {
            display.clipboard().set_text(&command);
        }
    });
    dialog.present(Some(parent));
}

/// Shows the about dialog
fn show_about_dialog(parent: &gtk4::Window) {
    let description = gettext(
        "Modern connection manager for Linux with a \
GTK4/Wayland-native interface. Manage SSH, RDP, VNC, SPICE, Telnet, \
Serial, Kubernetes, and Zero Trust connections from a single application.",
    );

    // Build debug info for troubleshooting
    let debug_info = format!(
        "RustConn {version}\n\
         GTK {gtk_major}.{gtk_minor}.{gtk_micro}\n\
         libadwaita {adw_major}.{adw_minor}.{adw_micro}\n\
         OS: {os}",
        version = env!("CARGO_PKG_VERSION"),
        gtk_major = gtk4::major_version(),
        gtk_minor = gtk4::minor_version(),
        gtk_micro = gtk4::micro_version(),
        adw_major = adw::major_version(),
        adw_minor = adw::minor_version(),
        adw_micro = adw::micro_version(),
        os = std::env::consts::OS,
    );

    let about = adw::AboutDialog::builder()
        .application_name("RustConn")
        .developer_name("Anton Isaiev")
        .version(env!("CARGO_PKG_VERSION"))
        .comments(&description)
        .website("https://github.com/totoshko88/RustConn")
        .issue_url("https://github.com/totoshko88/RustConn/issues")
        .support_url("https://github.com/totoshko88/RustConn/discussions")
        .license_type(gtk4::License::Gpl30)
        // Each row is one person and libadwaita (`parse_person`) makes exactly
        // one link clickable: either an `<email>` or an `http(s)://` URL,
        // whichever it finds first, with the rest of the string kept as the
        // visible name. So where someone has both, the GitHub URL is the
        // clickable link and the e-mail is written into the name *without* angle
        // brackets, so it shows as text beside the name rather than being parsed
        // as the (second, unsupported) link. Where only one contact is known, it
        // is the clickable one.
        .developers(vec![
            "Anton Isaiev · totoshko88@gmail.com https://github.com/totoshko88",
            "Felipe Schneider https://github.com/sch-felipe",
            "Naim Shafiev · shafiev@gmail.com https://github.com/shafiev",
            "dwetscher https://github.com/dwetscher",
            "Henrik https://github.com/h3nnes",
            "cocide https://github.com/cocide",
            "Austin Eschweiler https://github.com/Eschguy",
            "Mark · me@alsogamer.com https://github.com/alsoGAMER",
            "roms2000 https://github.com/roms2000",
        ])
        // The attribution in this line and the "Made in Ukraine" section
        // below are the Appropriate Legal Notices that NOTICE (GPL-3.0
        // section 7(b)) asks a modified version to keep.
        .copyright("© 2024-2026 Anton Isaiev, Ukraine")
        .application_icon("io.github.totoshko88.RustConn")
        // The translators section. Its heading ("Translated by") is one of
        // GTK's own strings, so libadwaita localises it automatically in every
        // language GTK ships — nothing is added to our catalogues and the
        // po-completeness gate stays green.
        //
        // The value is a fixed, language-independent list of every named
        // translator, NOT `gettext("translator-credits")`: that per-catalogue
        // string holds only the running locale's own translator, so it both
        // dropped the others and duplicated the current one against any manual
        // list. Names come from each catalogue's `Last-Translator` header or a
        // merged translation PR; a catalogue credited only to "RustConn Team"
        // names no individual. `\n`-separated so each is its own clickable row.
        .translator_credits(
            "Albano Battistella (Italian) https://github.com/albanobattistella\n\
             dinhkarate (Vietnamese) https://github.com/dinhkarate\n\
             Ekaterine Papava (Georgian) · papava.e@gtu.ge https://github.com/EkaterinePapava\n\
             GaaChun (Simplified Chinese) https://github.com/GaaChun\n\
             jhenrique09 (Brazilian Portuguese) https://github.com/jhenrique09\n\
             Jürgen Hörmann (German) https://github.com/jhit\n\
             Mykola Zubkov (Ukrainian) <zubkov139@ukr.net>\n\
             Naim Shafiev (Azerbaijani) · shafiev@gmail.com https://github.com/shafiev\n\
             p-bo (Czech) https://github.com/p-bo",
        )
        .debug_info(&debug_info)
        .debug_info_filename("rustconn-debug-info.txt")
        .build();

    // Documentation & resources links
    about.add_link(&gettext("User Guide"), USER_GUIDE_URL);
    about.add_link(
        &gettext("Installation"),
        "https://github.com/totoshko88/RustConn/blob/main/docs/INSTALL.md",
    );
    about.add_link(
        &gettext("Releases"),
        "https://github.com/totoshko88/RustConn/releases",
    );
    about.add_link(
        &gettext("Changelog"),
        "https://github.com/totoshko88/RustConn/blob/main/CHANGELOG.md",
    );

    // Support/sponsorship links
    about.add_link("Donatello", "https://donatello.to/totoshko88");
    about.add_link("Monobank", "https://send.monobank.ua/jar/2UgaGcQ3JC");

    // Acknowledgments
    about.add_acknowledgement_section(
        Some(&gettext("Special Thanks")),
        &[
            "GTK4 and the GNOME project https://www.gtk.org",
            "The Rust community https://www.rust-lang.org",
            "IronRDP project https://github.com/Devolutions/IronRDP",
            "FreeRDP project https://www.freerdp.com",
            "Midnight Commander https://midnight-commander.org",
            "virt-manager / virt-viewer https://virt-manager.org",
            "TigerVNC project https://tigervnc.org",
            "vnc-rs project https://github.com/niclas3640/vnc-rs",
            "KeePassXC project https://keepassxc.org",
            "VTE terminal library https://wiki.gnome.org/Apps/Terminal/VTE",
            "xterm.js https://xtermjs.org",
        ],
    );
    about.add_acknowledgement_section(
        Some(&gettext("Made in Ukraine")),
        &[&gettext("All contributors and supporters")],
    );

    // Legal sections for key dependencies
    about.add_legal_section(
        "GTK4, libadwaita & VTE",
        Some("© The GNOME Project"),
        gtk4::License::Lgpl21,
        None,
    );
    about.add_legal_section(
        "IronRDP",
        Some("© Devolutions Inc."),
        gtk4::License::MitX11,
        None,
    );
    about.add_legal_section(
        "xterm.js",
        Some("© The xterm.js authors"),
        gtk4::License::MitX11,
        None,
    );
    // CC BY 4.0 asks for credit where the icons are used; the binary embeds
    // them, so the About dialog is where a user sees it.
    if crate::fontawesome::available() {
        about.add_legal_section(
            "Font Awesome Free (brand icons)",
            Some("© Fonticons, Inc."),
            gtk4::License::Custom,
            Some(
                "Font Awesome Free icons are licensed under CC BY 4.0: \
                 https://creativecommons.org/licenses/by/4.0/\n\n\
                 Brand icons are trademarks of their respective owners and \
                 identify the systems and services they name.",
            ),
        );
    }
    // OpenH264: not bundled — fetched on demand from Cisco at the user's
    // request (Settings → Connection → Media Codecs). The exact attribution and
    // the patent note are required by Cisco's binary licence.
    about.add_legal_section(
        "OpenH264 Video Codec provided by Cisco Systems, Inc.",
        Some("© Cisco Systems, Inc."),
        gtk4::License::Custom,
        Some(
            "OpenH264 Video Codec provided by Cisco Systems, Inc.\n\n\
             This software is downloaded on demand from Cisco, not bundled with \
             RustConn. OpenH264 implements the H.264/AVC standard, which is \
             covered by patents licensed through MPEG-LA; Cisco pays those \
             royalties for the binaries it distributes. Binary licence: \
             https://www.openh264.org/BINARY_LICENSE.txt",
        ),
    );

    about.present(Some(parent));
}

/// Shows an error dialog
fn show_error_dialog(app: &adw::Application, title: &str, message: &str) {
    let dialog = adw::AlertDialog::new(Some(title), Some(message));
    dialog.add_response("ok", &crate::i18n::i18n("OK"));
    dialog.set_default_response(Some("ok"));

    // Present without a parent window — avoids creating an orphaned
    // ApplicationWindow that lingers after the dialog is dismissed.
    let parent = app.active_window();
    dialog.present(parent.as_ref());
}

/// Runs the GTK4 application
///
/// This is the main entry point that initializes GTK and runs the event loop.
///
/// # Returns
///
/// Returns `glib::ExitCode::FAILURE` if libadwaita initialization fails,
/// otherwise returns the application's exit code.
pub fn run() -> glib::ExitCode {
    // macOS: Load GSettings schemas programmatically from the .app bundle
    // or Homebrew. Must happen BEFORE gtk4::init() which reads schemas.
    #[cfg(target_os = "macos")]
    crate::configure_gsettings_schemas();

    // Initialize GTK first (creates the display and loads GtkSettings from
    // the desktop environment). This must happen BEFORE adw::init() so we
    // can clear the deprecated property before libadwaita sees it.
    if let Err(e) = gtk4::init() {
        tracing::error!(%e, "Failed to initialize GTK4");
        return glib::ExitCode::FAILURE;
    }

    // Clear `gtk-application-prefer-dark-theme` once, before `adw::init()`.
    //
    // KDE/XFCE set this legacy property globally via xsettings, and older
    // libadwaita warned when it found it already true. Clearing it here is safe
    // because libadwaita has no opinion yet: `adw::init()` runs immediately after
    // and sets the property itself to whatever it resolves the colour scheme to.
    //
    // What used to follow this, and must not come back: a
    // `notify::gtk-application-prefer-dark-theme` handler that cleared the property
    // *again* every time it changed, plus a second clear in `build_ui()`. Both were
    // written for an "xsettings race", but the thing re-setting the property is
    // `AdwStyleManager` — that is how it tells GTK the resolved scheme is dark. So
    // on any dark desktop the handler fought libadwaita and won, and the app
    // rendered light with the system set to dark. `is_dark()` still reported dark,
    // so "Follow System" terminal colours disagreed with the window around them.
    //
    // macOS never had either: there the property is driven by the GTK Quartz
    // backend to mirror the system NSAppearance, so touching it fights macOS'
    // own "follow system" dark mode. The cfg stays for the same reason.
    //
    // The `if` below is the whole guard, and it is the condition the workaround was
    // written for rather than a proxy for it. Only a desktop that set the legacy
    // property *itself* — KDE and XFCE, through xsettings or `gtk-4.0/settings.ini`
    // — has it true this early; GNOME expresses the preference through
    // `org.gnome.desktop.interface color-scheme` and leaves this one alone, so the
    // branch is a no-op there and the clear cannot affect what libadwaita resolves.
    //
    // This used to also carry `not(feature = "gtk-4-20")`, on the reasoning that a
    // build against GTK 4.20 is a build against libadwaita 1.8+, which no longer
    // warns about the legacy property — so the version that deprecates the accessors
    // is the version that makes the clearing pointless. The reasoning holds for the
    // *warning* and not for the *behaviour*: what the clear actually buys on KDE is
    // that libadwaita starts from a property it did not set, and that is true of
    // every libadwaita. Tying it to a GTK feature meant the Flatpak silently lost
    // the workaround the moment it was built against 4.22, on a desktop nobody in
    // this project tests. So the deprecation is suppressed instead of the block being
    // removed, and only in the colour where the lint actually fires — a bare
    // `expect` would trip `unfulfilled_lint_expectations` on a baseline build.
    #[cfg(not(target_os = "macos"))]
    #[cfg_attr(
        feature = "gtk-4-20",
        expect(
            deprecated,
            reason = "clearing a legacy property a legacy settings daemon set is only \
                      expressible through the legacy accessors"
        )
    )]
    if let Some(display) = gtk4::gdk::Display::default() {
        let settings = gtk4::Settings::for_display(&display);
        if settings.is_gtk_application_prefer_dark_theme() {
            settings.set_gtk_application_prefer_dark_theme(false);
            tracing::debug!(
                "Cleared deprecated gtk-application-prefer-dark-theme before adw::init() \
                 (desktop had set it; GNOME does not)"
            );
        }
    }

    // Now initialize libadwaita (gtk_init() is idempotent, safe to call again)
    if let Err(e) = adw::init() {
        tracing::error!(%e, "Failed to initialize libadwaita");
        return glib::ExitCode::FAILURE;
    }
    rustconn_core::tracing::perf::startup_phase("gtk-init");

    // macOS: put RustConn's icon on the Dock tile when no bundle can supply one.
    // After gtk4::init() on purpose — the NSApplication this needs is created by
    // the GDK macOS backend when the display is opened, and this is still the
    // thread that ran main(), which AppKit requires.
    #[cfg(target_os = "macos")]
    crate::apply_macos_dock_icon();

    let app = create_application();
    app.run()
}

/// Applies the saved color scheme from settings to GTK
fn apply_saved_color_scheme(state: &SharedAppState) {
    let color_scheme = with_state(state, |s| s.settings().ui.color_scheme);

    apply_color_scheme(color_scheme);
}

/// Installs a capture-phase key controller that makes application accelerators
/// work under non-Latin keyboard layouts (e.g. Ukrainian, Belarusian, Greek).
///
/// GTK matches the accelerators registered via `set_accels_for_action` against
/// the keyval produced by the *active* layout. Under a Cyrillic layout the "N"
/// key yields `Cyrillic_en`, so `<Control>n` never matches and the shortcut
/// silently does nothing. This controller detects a non-ASCII keyval, maps the
/// hardware keycode back to its Latin keyval, and — if the resulting accelerator
/// is currently registered for an action — activates that action directly.
///
/// Querying `accels_for_action` at press time means user overrides and
/// passthrough mode (which clears accelerators) are honored automatically: when
/// an action has no active accelerator, the key falls through unchanged.
pub fn install_layout_independent_accels(window: &adw::ApplicationWindow, app: &adw::Application) {
    // Action names are stable for the lifetime of the process.
    let actions: Vec<String> = rustconn_core::default_keybindings()
        .into_iter()
        .map(|def| def.action)
        .collect();

    let controller = gtk4::EventControllerKey::new();
    controller.set_propagation_phase(gtk4::PropagationPhase::Capture);

    let app = app.clone();
    let window_weak = window.downgrade();
    controller.connect_key_pressed(move |_ctrl, keyval, keycode, state| {
        // Latin layout (ASCII keyval): GTK already matches it. Proceed and,
        // crucially, do NOT double-dispatch the action.
        if keyval.to_unicode().is_some_and(|c| c.is_ascii()) {
            return glib::Propagation::Proceed;
        }

        // Only accelerator-like combos (with a real modifier) are eligible —
        // never hijack plain text entry under a non-Latin layout.
        let mods = state & gtk4::accelerator_get_default_mod_mask();
        let trigger = gtk4::gdk::ModifierType::CONTROL_MASK
            | gtk4::gdk::ModifierType::ALT_MASK
            | gtk4::gdk::ModifierType::SUPER_MASK
            | gtk4::gdk::ModifierType::META_MASK;
        if !mods.intersects(trigger) {
            return glib::Propagation::Proceed;
        }

        // Map the hardware key to its Latin keyval; bail out if unchanged.
        let latin = crate::utils::latin_keyval(keyval, keycode);
        tracing::debug!(
            keyval = ?keyval.name(),
            keycode,
            latin = ?latin.name(),
            ?mods,
            "layout-independent accel: non-Latin modified key"
        );
        if latin == keyval {
            return glib::Propagation::Proceed;
        }

        let Some(window) = window_weak.upgrade() else {
            return glib::Propagation::Proceed;
        };

        for action in &actions {
            for accel in app.accels_for_action(action) {
                if let Some((accel_key, accel_mods)) = gtk4::accelerator_parse(accel.as_str())
                    && accel_key == latin
                    && accel_mods == mods
                {
                    tracing::debug!(%action, %accel, "layout-independent accel: matched, activating");
                    if gtk4::prelude::WidgetExt::activate_action(&window, action, None).is_ok() {
                        return glib::Propagation::Stop;
                    }
                }
            }
        }
        glib::Propagation::Proceed
    });

    window.add_controller(controller);
}

#[cfg(test)]
mod tests {
    use super::{
        TRAY_CONNECT_ACTION, TRAY_LOCAL_SHELL_ACTION, TRAY_QUICK_CONNECT_ACTION, groups_to_retry,
        leave_passthrough, lock_event,
    };
    use adw::prelude::*;
    use libadwaita as adw;
    use rustconn_core::config::KeybindingSettings;
    use rustconn_core::lock_events::LockEvent;
    use rustconn_lock_sys::LockSignal;

    #[test]
    fn retry_keeps_only_groups_that_are_still_master() {
        use rustconn_core::models::ConnectionGroup;
        use rustconn_core::sync::SyncMode;
        let mut master = ConnectionGroup::new("m".to_string());
        master.sync_mode = SyncMode::Master;
        let mut unsynced = ConnectionGroup::new("n".to_string());
        unsynced.sync_mode = SyncMode::None;
        let gone = uuid::Uuid::new_v4();
        let kept = groups_to_retry(
            [master.id, unsynced.id, gone],
            &[master.clone(), unsynced.clone()],
        );
        assert_eq!(kept, std::collections::HashSet::from([master.id]));
    }

    /// macOS sleep must reach the subscribers as the same event as a login1
    /// suspend, and a macOS lock as a screensaver lock, or a subscriber matching
    /// on the event would treat the two platforms differently.
    #[test]
    fn macos_lock_signals_map_onto_the_linux_events() {
        assert_eq!(
            lock_event(LockSignal::ScreenLocked),
            LockEvent::ScreenLocked
        );
        assert_eq!(lock_event(LockSignal::WillSleep), LockEvent::Suspending);
    }

    /// The tray activates these on the window's own `GActionGroup`, which resolves
    /// a name verbatim against its action map and knows nothing about groups. A
    /// `win.` prefix here matches nothing and fails silently, which is the bug
    /// this guards: Local Shell, Quick Connect and Recent Connections all did
    /// nothing when the tray passed muxer-style names to a plain action group.
    ///
    /// If a future change moves these back to `WidgetExt::activate_action`, the
    /// prefix becomes mandatory and this test has to change with it — that is the
    /// point, since the two functions cannot share one spelling.
    #[test]
    fn tray_window_actions_carry_no_group_prefix() {
        for name in [
            TRAY_CONNECT_ACTION,
            TRAY_QUICK_CONNECT_ACTION,
            TRAY_LOCAL_SHELL_ACTION,
        ] {
            assert!(
                !name.contains('.'),
                "{name}: activated on the window's action group, which does not \
                 resolve a group prefix"
            );
            assert!(
                !name.is_empty(),
                "an empty action name activates nothing, silently"
            );
        }
    }

    /// Recent Connections was broken twice over, and the prefix was only half of
    /// it. `connect` is declared with no parameter and connects whatever the
    /// sidebar has selected, so the id the tray sends is discarded and GTK
    /// rejects the activation for supplying a parameter at all. `connect-to`
    /// is the action that takes a connection id.
    #[test]
    fn tray_connect_targets_the_parameterised_action() {
        assert_eq!(
            TRAY_CONNECT_ACTION, "connect-to",
            "the tray sends a connection id, so it needs the action that accepts one"
        );
        assert_ne!(
            TRAY_CONNECT_ACTION, "connect",
            "`connect` acts on the sidebar selection and ignores the id"
        );
    }

    /// The passthrough toggle is pressed in a session, which keeps the focus: its
    /// readline chords must not start closing tabs again.
    #[test]
    #[ignore = "initialises GTK: needs a display and its own process; run with xvfb-run -a scripts/run-ignored-gui-tests.sh"]
    fn leaving_passthrough_in_a_session_keeps_ctrl_chords_with_it() {
        if adw::init().is_err() {
            return;
        }
        let app = adw::Application::builder()
            .application_id("io.github.totoshko88.RustConn.Test.LeavePassthrough")
            .flags(gtk4::gio::ApplicationFlags::NON_UNIQUE)
            .build();
        let _ = app.register(None::<&gtk4::gio::Cancellable>);
        let keybindings = KeybindingSettings::default();
        let closes_tab = |app: &adw::Application| {
            app.accels_for_action("win.close-tab")
                .iter()
                .any(|accel| accel == "<Control>w")
        };

        leave_passthrough(&app, &keybindings, true);
        assert!(!closes_tab(&app), "Ctrl+W belongs to the focused session");
        leave_passthrough(&app, &keybindings, false);
        assert!(closes_tab(&app), "outside a session Ctrl+W closes the tab");
    }
}
