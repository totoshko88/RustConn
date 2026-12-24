//! App Lock: keeps every RustConn window out of reach until the password is given.
//!
//! - **At start** [`guard_startup`] runs before the application state exists, so
//!   no connection is loaded and no other window is built until the password is
//!   right.
//! - **While running** [`lock`] hides every window and shows the lock window.
//!   Sessions keep running, as they do when the main window hides to the tray.
//!   Code all over the application presents windows, so the lock does not rely
//!   on those places asking first: a window that becomes visible while locked is
//!   hidden again at once and comes back after the unlock.
//!
//! The paths that reach the application without a window (tray, a second launch,
//! Quit, notifications) ask [`is_locked`] themselves.
//!
//! An external viewer (FreeRDP, TigerVNC, …) is another program's window and
//! stays on screen.

use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use adw::prelude::*;
use gtk4::prelude::*;
use gtk4::{gdk, gio, glib};
use libadwaita as adw;
use rustconn_core::config::{AppLock, ConfigManager};
use secrecy::SecretString;

use crate::i18n::{i18n, i18n_f};

/// Name of the lock action in the application's action map.
const LOCK_ACTION: &str = "lock";

/// What the lock window needs to be shown again and to let go.
struct Screen {
    window: adw::Window,
    message: gtk4::Label,
    /// Builds the application after the unlock at start; `None` while running.
    start: Option<Box<dyn FnOnce()>>,
    /// Keeps the application alive while the lock window, which is not one of
    /// its windows, is the only one.
    _hold: gio::ApplicationHoldGuard,
}

thread_local! {
    /// The configured lock, or `None` when App Lock is off.
    static CONFIG: RefCell<Option<AppLock>> = const { RefCell::new(None) };
    static LOCKED: Cell<bool> = const { Cell::new(false) };
    static SCREEN: RefCell<Option<Screen>> = const { RefCell::new(None) };
    /// The windows the lock hid, the focused one last.
    static HIDDEN: RefCell<Vec<glib::WeakRef<gtk4::Window>>> = const { RefCell::new(Vec::new()) };
    static LAST_INPUT: Cell<Instant> = Cell::new(Instant::now());
    static IDLE_TIMER: RefCell<Option<glib::SourceId>> = const { RefCell::new(None) };
}

/// Whether the application is locked right now.
pub fn is_locked() -> bool {
    LOCKED.get()
}

/// The configured lock, or `None` when App Lock is off.
pub fn config() -> Option<AppLock> {
    CONFIG.with_borrow(Clone::clone)
}

/// Runs `start` at once when App Lock is off, otherwise after the unlock.
///
/// A lock file that cannot be read keeps the application locked.
pub fn guard_startup(app: &adw::Application, start: impl FnOnce() + 'static) {
    // Without a configuration directory there is no lock to read, and `start`
    // reports the missing directory itself.
    let Ok(manager) = ConfigManager::new() else {
        start();
        return;
    };
    match manager.load_app_lock() {
        Ok(None) => start(),
        Ok(Some(lock)) => {
            CONFIG.set(Some(lock.clone()));
            show_screen(app, Ok(lock), Some(Box::new(start)));
        }
        Err(e) => {
            tracing::error!(%e, "App Lock settings are unreadable; staying locked");
            show_screen(app, Err(e.to_string()), Some(Box::new(start)));
        }
    }
}

/// Sets up locking while the application runs: the action, the watch on windows
/// and input, and the lock on screen lock and suspend.
///
/// Call it before the main window is built, so that window is watched too.
pub fn install(app: &adw::Application) {
    let action = gio::SimpleAction::new(LOCK_ACTION, None);
    action.set_enabled(config().is_some());
    action.connect_activate(|_, _| lock());
    app.add_action(&action);

    let toplevels = gtk4::Window::toplevels();
    for window in windows() {
        watch_window(&window);
    }
    toplevels.connect_items_changed(|list, position, _, added| {
        for index in position..position + added {
            if let Some(window) = list.item(index).and_downcast::<gtk4::Window>() {
                watch_window(&window);
            }
        }
    });

    // The handler runs off the GTK thread. It waits for the lock, bounded, so
    // that on suspend the windows are gone before the computer sleeps and do not
    // flash up when it wakes.
    rustconn_core::lock_events::subscribe(|_| {
        let (done, locked) = std::sync::mpsc::channel();
        glib::MainContext::default().invoke(move || {
            if config().is_some_and(|c| c.lock_with_screen) {
                lock();
            }
            let _ = done.send(());
        });
        let _ = locked.recv_timeout(Duration::from_secs(1));
    });

    restart_idle_timer();
}

/// Applies a lock that was just saved, changed or (`None`) turned off.
pub fn set_config(lock: Option<AppLock>) {
    if let Some(action) = gio::Application::default()
        .and_then(|app| app.lookup_action(LOCK_ACTION))
        .and_downcast::<gio::SimpleAction>()
    {
        action.set_enabled(lock.is_some());
    }
    CONFIG.set(lock);
    restart_idle_timer();
}

/// Locks the running application. Does nothing when App Lock is off or already on
/// screen.
pub fn lock() {
    if is_locked() {
        return;
    }
    let (Some(config), Some(app)) = (
        config(),
        gio::Application::default().and_downcast::<adw::Application>(),
    ) else {
        return;
    };

    let mut visible: Vec<gtk4::Window> = windows().filter(WidgetExt::is_visible).collect();
    visible.sort_by_key(GtkWindowExt::is_active);
    tracing::info!(windows = visible.len(), "App Lock engaged");

    // With everything in the tray there is nothing to cover: the lock window
    // waits for the tray click instead of popping up. The lock window comes up
    // before the others go, so the compositor hands the focus on to it.
    LOCKED.set(true);
    build_screen(&app, Ok(config), None);
    if !visible.is_empty() {
        present();
    }
    for window in visible {
        hide(&window);
    }
}

/// Brings the lock window to the front.
pub fn present() {
    if let Some(window) = SCREEN.with_borrow(|s| s.as_ref().map(|s| s.window.clone())) {
        crate::tray::present_activated(&window);
    }
}

/// Says on the lock window why a Quit was refused. Quitting would end the open
/// sessions, which only the person who knows the password may do.
pub fn refuse_quit() {
    if let Some(label) = SCREEN.with_borrow(|s| s.as_ref().map(|s| s.message.clone())) {
        show_message(&label, &i18n("Sessions are open. Unlock RustConn to quit."));
    }
    present();
}

/// Tells the user, once, that saves are refused because the files on disk are
/// encrypted with a key this process does not have.
///
/// Background workers save most changes and can only log that. Call it now and
/// then; it waits while the application is locked.
pub fn report_refused_save(parent: &impl IsA<gtk4::Widget>) {
    thread_local!(static REPORTED: Cell<bool> = const { Cell::new(false) });
    if is_locked() || !rustconn_core::config::take_refused_save() || REPORTED.replace(true) {
        return;
    }
    crate::alert::show_error(
        parent,
        &i18n("Changes Are Not Being Saved"),
        &i18n(
            "The configuration files were encrypted after this RustConn started. Restart RustConn and enter the App Lock password. Changes made until then are lost.",
        ),
    );
}

fn windows() -> impl Iterator<Item = gtk4::Window> {
    gtk4::Window::toplevels()
        .iter::<glib::Object>()
        .filter_map(|item| item.ok()?.downcast().ok())
        .collect::<Vec<_>>()
        .into_iter()
}

fn is_lock_window(window: &gtk4::Window) -> bool {
    SCREEN.with_borrow(|screen| {
        screen
            .as_ref()
            .is_some_and(|s| s.window.upcast_ref::<gtk4::Window>() == window)
    })
}

/// Hides `window` until the unlock.
fn hide(window: &gtk4::Window) {
    HIDDEN.with_borrow_mut(|hidden| hidden.push(window.downgrade()));
    window.set_visible(false);
}

/// Hides `window` whenever it appears while locked, and counts its input as
/// activity.
fn watch_window(window: &gtk4::Window) {
    // Attached on first show, after the window's own controllers: GTK runs the
    // newest controller first, so none of those can swallow an event before it.
    let watching_input = Cell::new(false);
    let on_visible = move |window: &gtk4::Window| {
        if !window.is_visible() {
            return;
        }
        if !watching_input.replace(true) {
            watch_input(window);
        }
        if is_locked() && !is_lock_window(window) {
            tracing::debug!("a window appeared while locked; hiding it");
            hide(window);
        }
    };
    on_visible(window);
    window.connect_visible_notify(on_visible);
}

fn watch_input(window: &gtk4::Window) {
    let controller = gtk4::EventControllerLegacy::new();
    controller.set_propagation_phase(gtk4::PropagationPhase::Capture);
    let last_position = Cell::new(None);
    controller.connect_event(move |_, event| {
        let is_input = match event.event_type() {
            // GTK repeats a motion event when the layout changes under a pointer
            // nobody touches, such as a live monitoring bar.
            gdk::EventType::MotionNotify => {
                let position = event.position();
                last_position.replace(position) != position
            }
            gdk::EventType::KeyPress
            | gdk::EventType::ButtonPress
            | gdk::EventType::Scroll
            | gdk::EventType::TouchBegin
            | gdk::EventType::TouchUpdate => true,
            _ => false,
        };
        if is_input {
            LAST_INPUT.set(Instant::now());
        }
        glib::Propagation::Proceed
    });
    window.add_controller(controller);
}

/// Arms the idle timer for the time left, or locks when there is none.
///
/// Input only moves `LAST_INPUT`; the timer finds out when it fires and arms
/// itself again for the rest, so a key press costs no timer.
fn restart_idle_timer() {
    if let Some(timer) = IDLE_TIMER.take() {
        timer.remove();
    }
    let minutes = CONFIG.with_borrow(|c| c.as_ref().map_or(0, |c| c.idle_minutes));
    if minutes == 0 || is_locked() {
        return;
    }
    let limit = Duration::from_secs(u64::from(minutes) * 60);
    let left = limit.saturating_sub(LAST_INPUT.get().elapsed());
    if left.is_zero() {
        lock();
        return;
    }
    IDLE_TIMER.set(Some(glib::timeout_add_local_once(left, || {
        // This source is finished; removing it again would panic.
        IDLE_TIMER.set(None);
        restart_idle_timer();
    })));
}

fn unlock() {
    let Some(screen) = SCREEN.take() else {
        return;
    };
    LOCKED.set(false);
    LAST_INPUT.set(Instant::now());
    tracing::info!("App Lock released");

    if let Some(start) = screen.start {
        start();
    } else {
        // A window destroyed meanwhile (its session ended) may still be
        // referenced; only the ones GTK still lists come back.
        let alive: Vec<gtk4::Window> = windows().collect();
        let hidden: Vec<gtk4::Window> = HIDDEN
            .take()
            .iter()
            .filter_map(glib::WeakRef::upgrade)
            .filter(|window| alive.contains(window))
            .collect();
        for window in &hidden {
            window.set_visible(true);
        }
        match hidden.last() {
            Some(window) => window.present(),
            None => crate::app::present_main_window(),
        }
        crate::app::open_pending_launches();
    }
    screen.window.destroy();
    restart_idle_timer();
}

fn show_message(label: &gtk4::Label, text: &str) {
    label.set_label(text);
    label.set_visible(true);
}

fn show_screen(
    app: &adw::Application,
    lock: Result<AppLock, String>,
    start: Option<Box<dyn FnOnce()>>,
) {
    LOCKED.set(true);
    build_screen(app, lock, start);
    present();
}

/// Builds the lock window. `Err` is the reason the lock cannot be read; the window
/// then only says so.
fn build_screen(
    app: &adw::Application,
    lock: Result<AppLock, String>,
    start: Option<Box<dyn FnOnce()>>,
) {
    let message = gtk4::Label::builder()
        .wrap(true)
        .justify(gtk4::Justification::Center)
        .visible(false)
        .css_classes(["error"])
        .accessible_role(gtk4::AccessibleRole::Alert)
        .build();
    let content = gtk4::Box::new(gtk4::Orientation::Vertical, 12);

    let status = adw::StatusPage::builder()
        .icon_name("system-lock-screen-symbolic")
        .title(i18n("RustConn Is Locked"))
        .child(
            &adw::Clamp::builder()
                .maximum_size(360)
                .child(&content)
                .build(),
        )
        .build();

    let entry = adw::PasswordEntryRow::builder()
        .title(i18n("Password"))
        .build();
    match lock {
        Ok(lock) => {
            let group = adw::PreferencesGroup::new();
            group.add(&entry);
            let button = gtk4::Button::builder()
                .label(i18n("Unlock"))
                .halign(gtk4::Align::Center)
                .css_classes(["pill", "suggested-action"])
                .build();
            content.append(&group);
            content.append(&message);
            content.append(&button);

            let submit = {
                let entry = entry.clone();
                let message = message.clone();
                let content = content.clone();
                move || check_password(&lock, &entry, &message, &content)
            };
            let on_enter = submit.clone();
            entry.connect_entry_activated(move |_| on_enter());
            button.connect_clicked(move |_| submit());
        }
        Err(reason) => {
            content.append(&message);
            show_message(
                &message,
                &i18n_f("The App Lock settings cannot be read: {}", &[&reason]),
            );
        }
    }

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::builder().show_title(false).build());
    toolbar.set_content(Some(&status));

    // Not one of the application's windows on purpose: the application's
    // shortcuts work only in those.
    let window = adw::Window::builder()
        .title("RustConn")
        .default_width(460)
        .default_height(480)
        .content(&toolbar)
        .build();
    gtk4::prelude::GtkWindowExt::set_focus(&window, Some(&entry));

    // The GTK Inspector can show and drive every widget in the process.
    window.connect_enable_debugging(|_, _| true);

    let starting = start.is_some();
    let app_weak = app.downgrade();
    window.connect_close_request(move |_| {
        let Some(app) = app_weak.upgrade() else {
            return glib::Propagation::Proceed;
        };
        if starting {
            // Nothing is built yet, so there is nothing to save or to end.
            app.quit();
        } else {
            app.activate_action("quit", None);
        }
        glib::Propagation::Stop
    });

    SCREEN.set(Some(Screen {
        window,
        message,
        start,
        _hold: app.hold(),
    }));
}

/// Checks the typed password off the GTK thread and unlocks when it is right.
fn check_password(
    lock: &AppLock,
    entry: &adw::PasswordEntryRow,
    message: &gtk4::Label,
    content: &gtk4::Box,
) {
    let typed = entry.text();
    if typed.is_empty() {
        return;
    }
    let password = SecretString::from(typed.to_string());
    entry.set_text("");
    message.set_visible(false);
    content.set_sensitive(false);

    let lock = lock.clone();
    let entry = entry.clone();
    let message = message.clone();
    let content = content.clone();
    glib::spawn_future_local(async move {
        // Also opens the encrypted files, which `start` is about to load.
        let outcome =
            gio::spawn_blocking(move || ConfigManager::new()?.unlock_app(&lock, &password)).await;
        let text = match outcome {
            Ok(Ok(true)) => {
                unlock();
                return;
            }
            Ok(Ok(false)) => {
                tracing::warn!("App Lock: incorrect password");
                i18n("Incorrect password")
            }
            Ok(Err(e)) => {
                tracing::error!(%e, "App Lock: the password could not be checked");
                i18n("Verification failed")
            }
            Err(_panic) => i18n("Verification failed"),
        };
        content.set_sensitive(true);
        show_message(&message, &text);
        entry.grab_focus();
    });
}
