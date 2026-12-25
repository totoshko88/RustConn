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
use std::rc::Rc;
use std::sync::Once;
use std::sync::atomic::{AtomicBool, Ordering};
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
    status: adw::StatusPage,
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
    /// The windows being watched, with what the watch put on each.
    static WATCHED: RefCell<Vec<Watched>> = const { RefCell::new(Vec::new()) };
    /// The handler on the list of windows, while windows are watched.
    static TOPLEVELS_HANDLER: RefCell<Option<glib::SignalHandlerId>> = const { RefCell::new(None) };
    static WATCHING_INPUT: Cell<bool> = const { Cell::new(false) };
    /// Wrong passwords typed since the lock window came up.
    static FAILURES: Cell<u32> = const { Cell::new(0) };
    /// Told when the windows were hidden or brought back.
    static ON_LOCK: RefCell<Option<Rc<dyn Fn()>>> = const { RefCell::new(None) };
    static ON_CHANGE: RefCell<Option<Rc<dyn Fn()>>> = const { RefCell::new(None) };
}

/// Whether a lock on screen lock and suspend is wanted. Read off the GTK thread.
static LOCK_WITH_SCREEN: AtomicBool = AtomicBool::new(false);
/// The subscription to screen lock and suspend is made once, when first wanted.
static SUBSCRIBED: Once = Once::new();

/// What a window carries for the lock.
struct Watched {
    window: glib::WeakRef<gtk4::Window>,
    visible_handler: glib::SignalHandlerId,
    input: Option<gtk4::EventControllerLegacy>,
}

/// How long the lock window stays shut after the `failures`-th wrong password in
/// a row: 1, 2, then 4 seconds. Argon2id already takes about half a second per
/// try; this only keeps the window from being hammered.
fn retry_delay(failures: u32) -> Duration {
    match failures {
        0 => Duration::ZERO,
        1 => Duration::from_secs(1),
        2 => Duration::from_secs(2),
        _ => Duration::from_secs(4),
    }
}

/// What the lock has to observe while the application runs.
///
/// Whoever never turned App Lock on gets none of it: no handler on the windows,
/// no controller seeing every event, no subscription.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Needs {
    /// Hide a window that appears while locked.
    windows: bool,
    /// Count input as activity, for the idle timer.
    input: bool,
    /// Lock together with the screen and on suspend.
    screen: bool,
}

impl Needs {
    /// `lock` is `(idle_minutes, lock_with_screen)` of the configured lock.
    fn of(lock: Option<(u32, bool)>) -> Self {
        let Some((idle_minutes, lock_with_screen)) = lock else {
            return Self {
                windows: false,
                input: false,
                screen: false,
            };
        };
        Self {
            windows: true,
            input: idle_minutes > 0,
            screen: lock_with_screen,
        }
    }
}

/// Registers what runs after a lock or an unlock has hidden or restored the
/// windows, for the tray menu, which would otherwise offer "Hide window" for a
/// hidden one until its next sync.
pub fn on_change(callback: impl Fn() + 'static) {
    ON_CHANGE.set(Some(Rc::new(callback)));
}

/// Registers what runs when a lock engages, to drop the credentials the
/// application state caches. This module cannot reach that state itself.
pub fn on_lock(callback: impl Fn() + 'static) {
    ON_LOCK.set(Some(Rc::new(callback)));
}

fn notify_change() {
    if let Some(callback) = ON_CHANGE.with_borrow(Clone::clone) {
        callback();
    }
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

/// Registers the `lock` action, disabled until App Lock is on.
///
/// Nothing else is set up here: the watch on windows and input, and the lock on
/// screen lock and suspend, start in [`sync`] once a lock exists, so an
/// application without App Lock runs none of it.
pub fn install(app: &adw::Application) {
    let action = gio::SimpleAction::new(LOCK_ACTION, None);
    action.set_enabled(config().is_some());
    action.connect_activate(|_, _| lock());
    app.add_action(&action);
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
    sync();
}

/// Starts and stops what the configured lock observes; see [`Needs`].
fn sync() {
    let needs = Needs::of(config().map(|c| (c.idle_minutes, c.lock_with_screen)));
    LOCK_WITH_SCREEN.store(needs.screen, Ordering::Relaxed);
    if needs.screen {
        // Subscribed after the handlers that take the SSH keys out of the agent
        // (the application is built before the first call), which run first on
        // the dispatch thread: this one waits for the GTK thread.
        SUBSCRIBED.call_once(|| {
            // The handler runs off the GTK thread. It waits for the lock,
            // bounded, so that on suspend the windows are gone before the
            // computer sleeps and do not flash up when it wakes.
            rustconn_core::lock_events::subscribe(|_| {
                if !LOCK_WITH_SCREEN.load(Ordering::Relaxed) {
                    return;
                }
                let (done, locked) = std::sync::mpsc::channel();
                glib::MainContext::default().invoke(move || {
                    if config().is_some_and(|c| c.lock_with_screen) {
                        lock();
                    }
                    let _ = done.send(());
                });
                let _ = locked.recv_timeout(Duration::from_secs(1));
            });
        });
    }
    watch_windows(needs.windows);
    watch_input(needs.input);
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
    release_secrets();
    build_screen(&app, Ok(config), None);
    if !visible.is_empty() {
        present();
    }
    for window in visible {
        hide(&window);
    }
    notify_change();
}

/// Does for every lock what a screen lock or a suspend already does: takes the SSH
/// keys RustConn added out of the agent, drops the cached credentials and stops the persistent Bitwarden CLI,
/// so "Locked" also means that RustConn holds no key for a later session. Open
/// sessions are not touched, and the next connection adds a key again.
fn release_secrets() {
    // The agent can hang, so not on the GTK thread.
    let spawned = std::thread::Builder::new()
        .name("app-lock-release".into())
        .spawn(|| {
            let removed = rustconn_core::ssh_agent::evict_own_keys();
            tracing::info!(removed, "App Lock removed the SSH keys RustConn added");
        });
    if let Err(e) = spawned {
        tracing::warn!(%e, "App Lock could not start the removal of the SSH keys");
    }
    if let Some(callback) = ON_LOCK.with_borrow(Clone::clone) {
        callback();
    }
    if rustconn_core::secret::stop_serve_on_lock() {
        tracing::info!("App Lock stopped the persistent Bitwarden CLI");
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
    // A window that keeps coming back while locked is listed once, and the list
    // drops the ones that are gone.
    HIDDEN.with_borrow_mut(|hidden| {
        hidden.retain(|w| w.upgrade().is_some());
        if !hidden.iter().any(|w| w.upgrade().as_ref() == Some(window)) {
            hidden.push(window.downgrade());
        }
    });
    window.set_visible(false);
}

/// Starts or stops hiding the windows that appear while locked.
fn watch_windows(on: bool) {
    if on == TOPLEVELS_HANDLER.with_borrow(Option::is_some) {
        return;
    }
    let toplevels = gtk4::Window::toplevels();
    if on {
        for window in windows() {
            watch_window(&window);
        }
        let handler = toplevels.connect_items_changed(|list, position, _, added| {
            for index in position..position + added {
                if let Some(window) = list.item(index).and_downcast::<gtk4::Window>() {
                    watch_window(&window);
                }
            }
        });
        TOPLEVELS_HANDLER.set(Some(handler));
    } else {
        if let Some(handler) = TOPLEVELS_HANDLER.take() {
            toplevels.disconnect(handler);
        }
        for watched in WATCHED.take() {
            if let Some(window) = watched.window.upgrade() {
                window.disconnect(watched.visible_handler);
                if let Some(controller) = watched.input {
                    window.remove_controller(&controller);
                }
            }
        }
    }
}

/// Hides `window` whenever it appears while locked, and counts its input as
/// activity.
fn watch_window(window: &gtk4::Window) {
    let handler = window.connect_visible_notify(on_visible);
    WATCHED.with_borrow_mut(|watched| {
        watched.retain(|w| w.window.upgrade().is_some());
        watched.push(Watched {
            window: window.downgrade(),
            visible_handler: handler,
            input: None,
        });
    });
    on_visible(window);
}

fn on_visible(window: &gtk4::Window) {
    if !window.is_visible() {
        return;
    }
    attach_input(window);
    if is_locked() && !is_lock_window(window) {
        tracing::debug!("a window appeared while locked; hiding it");
        // Not from inside the signal: the `present()` that is showing the window
        // is still running, and taking the window away under it is the
        // realize and focus re-entry that crashed GTK elsewhere. High priority
        // keeps it ahead of the next frame, so nothing is drawn.
        let window = window.clone();
        glib::idle_add_local_full(glib::Priority::HIGH, move || {
            if is_locked() && window.is_visible() {
                hide(&window);
            }
            glib::ControlFlow::Break
        });
    }
}

/// Starts or stops counting input as activity.
fn watch_input(on: bool) {
    if WATCHING_INPUT.replace(on) == on {
        return;
    }
    if on {
        // Input before the idle timer was armed does not count.
        LAST_INPUT.set(Instant::now());
    }
    for window in windows().filter(WidgetExt::is_visible) {
        if on {
            attach_input(&window);
        } else {
            detach_input(&window);
        }
    }
}

/// Puts the input controller on a visible window, once, when input is watched.
///
/// Attached on first show, after the window's own controllers: GTK runs the
/// newest controller first, so none of those can swallow an event before it.
fn attach_input(window: &gtk4::Window) {
    if !WATCHING_INPUT.get() {
        return;
    }
    WATCHED.with_borrow_mut(|watched| {
        let Some(entry) = watched
            .iter_mut()
            .find(|w| w.window.upgrade().as_ref() == Some(window))
        else {
            return;
        };
        if entry.input.is_none() {
            let controller = input_controller();
            window.add_controller(controller.clone());
            entry.input = Some(controller);
        }
    });
}

fn detach_input(window: &gtk4::Window) {
    let controller = WATCHED.with_borrow_mut(|watched| {
        watched
            .iter_mut()
            .find(|w| w.window.upgrade().as_ref() == Some(window))
            .and_then(|entry| entry.input.take())
    });
    if let Some(controller) = controller {
        window.remove_controller(&controller);
    }
}

fn input_controller() -> gtk4::EventControllerLegacy {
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
    controller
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

/// Releases the lock. At start the application is built first, which reads and
/// decrypts every file on the GTK thread, so the lock window says "Unlocking…"
/// and gets a frame on screen before that starts.
fn unlock() {
    let Some((window, status)) = SCREEN.with_borrow(|s| {
        s.as_ref()
            .filter(|s| s.start.is_some())
            .map(|s| (s.window.clone(), s.status.clone()))
    }) else {
        finish_unlock();
        return;
    };
    status.set_title(&i18n("Unlocking…"));
    status.set_child(Some(
        &gtk4::Spinner::builder()
            .spinning(true)
            .width_request(32)
            .height_request(32)
            .build(),
    ));
    after_next_frame(&window, finish_unlock);
}

/// Runs `then` from an idle callback once `window` has drawn a frame, or after
/// a short time if none comes.
fn after_next_frame(window: &adw::Window, then: impl FnOnce() + 'static) {
    let then: Rc<Cell<Option<Box<dyn FnOnce()>>>> = Rc::new(Cell::new(Some(Box::new(then))));
    let run = move || {
        if let Some(then) = then.take() {
            glib::idle_add_local_once(then);
        }
    };
    if let Some(clock) = gtk4::prelude::NativeExt::surface(window).map(|s| s.frame_clock()) {
        let run = run.clone();
        let handler = Rc::new(Cell::new(None::<glib::SignalHandlerId>));
        let id = clock.connect_after_paint({
            let handler = handler.clone();
            move |clock| {
                if let Some(id) = handler.take() {
                    clock.disconnect(id);
                }
                run();
            }
        });
        handler.set(Some(id));
    }
    glib::timeout_add_local_once(Duration::from_millis(300), run);
}

fn finish_unlock() {
    let Some(mut screen) = SCREEN.take() else {
        return;
    };
    LOCKED.set(false);
    FAILURES.set(0);
    LAST_INPUT.set(Instant::now());
    tracing::info!("App Lock released");

    if let Some(start) = screen.start.take() {
        start();
        screen.window.destroy();
        // After the application is built: its own handlers on screen lock come
        // first, and the main window is among those already listed.
        sync();
    } else {
        // A window destroyed meanwhile (its session ended) may still be
        // referenced; only the ones GTK still lists come back. They come back
        // from an idle callback, never inside the signal that ended the lock,
        // as every focus and present after a hide does.
        let alive: Vec<gtk4::Window> = windows().collect();
        let hidden: Vec<gtk4::Window> = HIDDEN
            .take()
            .iter()
            .filter_map(glib::WeakRef::upgrade)
            .filter(|window| alive.contains(window))
            .collect();
        glib::idle_add_local_once(move || {
            for window in &hidden {
                window.set_visible(true);
            }
            match hidden.last() {
                Some(window) => crate::tray::present_activated(window),
                None => crate::app::present_main_window(),
            }
            crate::app::open_pending_launches();
            notify_change();
            // The lock window goes last, so the compositor always has a window
            // to hand the focus to, and the hold on the application stays until
            // then.
            screen.window.destroy();
        });
    }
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
    let mut unlock_button = None;
    match lock {
        Ok(lock) => {
            let group = adw::PreferencesGroup::new();
            group.add(&entry);
            let button = gtk4::Button::builder()
                .label(i18n("Unlock"))
                .halign(gtk4::Align::Center)
                .css_classes(["pill", "suggested-action"])
                .sensitive(false)
                .build();
            // Like the other unlock dialogs: nothing to press until a password
            // is typed.
            entry.connect_changed({
                let button = button.downgrade();
                move |entry| {
                    if let Some(button) = button.upgrade() {
                        button.set_sensitive(!entry.text().is_empty());
                    }
                }
            });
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
            unlock_button = Some(button);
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
        .title(i18n("RustConn Is Locked"))
        .default_width(460)
        .default_height(480)
        .content(&toolbar)
        .build();
    gtk4::prelude::GtkWindowExt::set_focus(&window, Some(&entry));
    gtk4::prelude::GtkWindowExt::set_default_widget(&window, unlock_button.as_ref());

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
        status,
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
                FAILURES.set(FAILURES.get().saturating_add(1));
                i18n("Incorrect password")
            }
            Ok(Err(e)) => {
                tracing::error!(%e, "App Lock: the password could not be checked");
                i18n("Verification failed")
            }
            Err(_panic) => i18n("Verification failed"),
        };
        show_message(&message, &text);
        // The window stays shut for a moment after each wrong password.
        glib::timeout_add_local_once(retry_delay(FAILURES.get()), move || {
            content.set_sensitive(true);
            entry.grab_focus();
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_application_without_app_lock_observes_nothing() {
        let needs = Needs::of(None);
        assert!(!needs.windows && !needs.input && !needs.screen);
    }

    #[test]
    fn input_is_watched_only_for_the_idle_timer() {
        assert!(!Needs::of(Some((0, true))).input);
        assert!(Needs::of(Some((5, true))).input);
        assert!(Needs::of(Some((5, true))).windows);
    }

    #[test]
    fn wrong_passwords_wait_one_two_then_four_seconds() {
        let secs = |n| retry_delay(n).as_secs();
        assert_eq!(
            [secs(0), secs(1), secs(2), secs(3), secs(9)],
            [0, 1, 2, 4, 4]
        );
    }

    #[test]
    fn the_screen_is_followed_only_when_asked() {
        assert!(!Needs::of(Some((0, false))).screen);
        assert!(Needs::of(Some((0, true))).screen);
    }
}
