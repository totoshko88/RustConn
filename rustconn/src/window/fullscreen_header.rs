//! The main window's header bar and tab bar while the window is fullscreen
//! (issue #354), and the header bar of a detached session window.
//!
//! Fullscreen hides the window's chrome — the header bar and the tab bar — so
//! an embedded RDP or VNC session is not cut by fixed strips of application
//! controls. Both live in one [`gtk4::Revealer`], the only top bar of the main
//! [`adw::ToolbarView`]: in fullscreen `TabDock` (`tab_dock.rs`) puts the tab
//! bar in the header bar itself, or on a narrow window in a second row under
//! it inside this revealer. Either way the tabs appear and disappear with the
//! header, as one block, which is what GNOME Web does with its fullscreen tab
//! bar.
//!
//! The banners head the content instead of following the chrome as top bars.
//! They stay in fullscreen, because two of them must never be missed — the group
//! broadcast banner (#329: keystrokes are reaching tabs the user cannot see) and
//! the hardware-key touch cue (#350: without it an unlock looks hung) — and the
//! session starts below them. Revealed chrome moves them down over the session
//! (see [`PanelLayout`]); the session itself does not move.
//!
//! The chrome comes back without leaving fullscreen in three ways:
//!
//! - the pointer touching the top edge of the screen, the pattern GNOME apps use
//!   for a fullscreen header; it slides away again a moment after the pointer
//!   moves below it, unless it is in use (see [`State::in_use`]);
//! - F10, the primary-menu key, which would otherwise have no visible button to
//!   open. It is left alone while keyboard passthrough has cleared the menu
//!   button's `primary` flag, so the key still reaches the remote session;
//! - switching tabs, which shows it briefly so a keyboard switch is not made
//!   blind.
//!
//! While fullscreen the content extends under the top bars, so revealing the
//! chrome overlays the session instead of shrinking it. An embedded RDP session
//! resizes the remote desktop on every allocation change, and chrome that
//! reflowed the content would trigger one on every hover. For the same reason
//! the tab bar is moved in and out of the chrome only when fullscreen changes —
//! that is one resize, which entering fullscreen causes anyway.
//!
//! Touch has no hover, so on a touch screen without a keyboard the top-edge
//! reveal does not fire and F11 remains the way out of fullscreen.
//!
//! While fullscreen the header also carries Minimize and Leave Fullscreen
//! buttons, the counterparts of those on Remote Desktop Connection's connection
//! bar. The merged row has no window controls in fullscreen, and a header bar
//! has only those of the desktop's button layout, which on GNOME is Close alone,
//! so Minimize is added wherever there is no native one; and leaving must not
//! depend on F11, which keyboard passthrough sends to the session.
//!
//! The sidebar has a header bar of its own, which this revealer does not hold,
//! so entering fullscreen hides the sidebar too and leaving it brings the
//! sidebar back only if it was shown before. Meanwhile the header's sidebar
//! button and F9 still show it, laid over the session instead of beside it, for
//! the same reason the chrome overlays it; it closes on a click beside it, on
//! Escape and when the user picks a tab or a connection.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Duration;

use adw::prelude::*;
use gtk4::{gdk, glib};
use libadwaita as adw;

use crate::embedded_toolbar_overflow::contains_active_menu;
use crate::i18n::{i18n, i18n_f};
use crate::terminal::TerminalNotebook;
use crate::window::panel_layout::PanelLayout;

/// How close to the top edge, in logical pixels, the pointer has to come to
/// reveal the chrome. Small on purpose: the top rows of a remote desktop are
/// real targets (its own title bars, a browser's tab strip), and a wide hot zone
/// would cover them with the chrome every time the user aimed there.
const REVEAL_EDGE_PX: f64 = 2.0;

/// A pointer that leaves the window no lower than this, in logical pixels,
/// left through the top edge, and reveals the chrome as reaching the edge does.
const LEAVE_TOP_PX: f64 = 24.0;
/// How long the chrome waits, once the pointer has moved below it, before it
/// slides away. With two rows it is easy to overshoot the bottom one by a few
/// pixels on the way to a tab; this lets the pointer come back without the
/// target vanishing under it.
const HIDE_DELAY: Duration = Duration::from_millis(300);

/// How long the chrome stays up after a tab switch with the pointer elsewhere —
/// long enough to read which tab is now selected.
const TAB_SWITCH_LINGER: Duration = Duration::from_millis(1500);

/// The slide duration, in milliseconds. Matches the floating session toolbar,
/// so the window's two kinds of revealed controls move at the same speed.
const SLIDE_MS: u32 = 150;

/// Adds a widget to the end side of a header bar.
///
/// In the main window that is the end-side box, so the widget moves with the
/// other buttons when the tabs merge into one row with them (fullscreen does,
/// issue #606).
fn pack_at_end(header_bar: &adw::HeaderBar, widget: &impl IsA<gtk4::Widget>) {
    match super::find_named(header_bar.upcast_ref(), super::HEADER_END_BOX)
        .and_downcast::<gtk4::Box>()
    {
        Some(end_box) => end_box.prepend(widget),
        None => header_bar.pack_end(widget),
    }
}

/// Adds the Leave Fullscreen and Minimize buttons to a header bar, shown only
/// while `window` is fullscreen — and Minimize only where no native button is on
/// screen: the desktop's button layout has none, as on a stock GNOME desktop, or
/// the header bar that holds it is hidden because the tabs took its place.
pub fn add_window_buttons(header_bar: &adw::HeaderBar, window: &adw::ApplicationWindow) {
    let add = |icon: &str, label: &str, action: &str| {
        let button = gtk4::Button::from_icon_name(icon);
        button.set_action_name(Some(action));
        button.set_tooltip_text(Some(label));
        button.update_property(&[gtk4::accessible::Property::Label(label)]);
        pack_at_end(header_bar, &button);
        button
    };

    // The action is the one F11 runs.
    let leave = add(
        "window-restore-symbolic",
        &i18n("Leave Fullscreen"),
        "win.toggle-fullscreen",
    );
    window
        .bind_property("fullscreened", &leave, "visible")
        .sync_create()
        .build();

    // macOS does not minimize a window that is in fullscreen.
    if cfg!(target_os = "macos") {
        return;
    }
    // GTK's own action, the one behind the native button.
    let minimize = add(
        "window-minimize-symbolic",
        &i18n("Minimize"),
        "window.minimize",
    );
    minimize.set_visible(false);
    let update = {
        let window = window.downgrade();
        let header_bar = header_bar.downgrade();
        let minimize = minimize.downgrade();
        move || {
            let (Some(window), Some(header_bar), Some(minimize)) =
                (window.upgrade(), header_bar.upgrade(), minimize.upgrade())
            else {
                return;
            };
            let native = header_bar.get_visible()
                && gtk4::Settings::default()
                    .and_then(|settings| settings.gtk_decoration_layout())
                    .is_some_and(|layout| layout_has_minimize(&layout));
            minimize.set_visible(window.is_fullscreen() && !native);
        }
    };
    update();
    {
        let update = update.clone();
        window.connect_fullscreened_notify(move |_| update());
    }
    header_bar.connect_visible_notify(move |_| update());
}

/// How to leave fullscreen while no shortcut does it: keyboard passthrough sends F11
/// to the session, unless it is one of the exceptions. `None` when one does.
///
/// Names the live Toggle Keyboard Passthrough accelerator as the way out without a
/// pointer: it stays a passthrough exception, and turning passthrough off gives F11
/// back.
pub fn pointer_hint(window: &impl IsA<gtk4::Window>) -> Option<String> {
    let app = window.application()?;
    if !app.accels_for_action("win.toggle-fullscreen").is_empty() {
        return None;
    }
    let toggle_key = app
        .accels_for_action("win.toggle-passthrough")
        .first()
        .and_then(|accel| gtk4::accelerator_parse(accel.as_str()))
        .map(|(key, mods)| gtk4::accelerator_get_label(key, mods));
    Some(match toggle_key {
        Some(key) => i18n_f(
            // Translators: {} is a key combination such as Shift+Ctrl+Backspace.
            "Move the pointer to the top edge to leave fullscreen, or press {} to turn keyboard passthrough off",
            &[key.as_str()],
        ),
        None => i18n("Move the pointer to the top edge to leave fullscreen"),
    })
}

/// Whether a `gtk-decoration-layout` string such as
/// `appmenu:minimize,maximize,close` has a minimize button.
fn layout_has_minimize(layout: &str) -> bool {
    layout
        .split([':', ','])
        .any(|item| item.trim() == "minimize")
}

/// The block of window chrome that fullscreen hides: the header bar, and in
/// the main window's fullscreen the tab bar with it.
pub struct Chrome {
    revealer: gtk4::Revealer,
    rows: gtk4::Box,
    pin_button: gtk4::ToggleButton,
    macos_spacer: gtk4::Box,
    /// Filled by [`fill_panel`].
    banners: gtk4::Box,
}

/// Height of the empty row above the chrome in fullscreen on macOS, in logical
/// pixels: the title bar macOS slides down over a fullscreen window when the
/// pointer reaches the top edge — the same moment the chrome reveals. The row
/// sits under that title bar, so the tabs below it stay in view, and both go
/// away together when the pointer leaves. The menu bar above the title bar
/// needs no room here: macOS moves the window's content down by its height
/// itself (measured on a notched MacBook, 0.29.2 testing).
///
/// ponytail: one height for every Mac, the title bar's. The exact value per
/// screen would need AppKit through a `-sys` crate; add one if a band of
/// header colour, or a covered tab, shows on other Macs.
const MACOS_SYSTEM_STRIP_PX: i32 = 30;

impl Chrome {
    /// Wraps `header_bar` in the revealer that [`fill_panel`] adds to the toolbar
    /// view as its only top bar.
    ///
    /// Wrapping does not change the header's look: libadwaita styles a header
    /// bar or a tab bar anywhere inside a toolbar view's top bar, not only as its
    /// direct child.
    pub fn new(header_bar: &adw::HeaderBar, window: &adw::ApplicationWindow) -> Self {
        let rows = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        // Shown only in fullscreen on macOS; see `MACOS_SYSTEM_STRIP_PX`.
        let macos_spacer = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        macos_spacer.set_height_request(MACOS_SYSTEM_STRIP_PX);
        macos_spacer.set_visible(false);
        rows.append(&macos_spacer);
        rows.append(header_bar);

        add_window_buttons(header_bar, window);
        // Keeps the chrome up in fullscreen until toggled off, for when the
        // top-edge reveal is in the way or does not fire — on macOS the system
        // menu bar can take the pointer before it reaches the window's edge.
        // Shown only while fullscreen.
        let pin_button = gtk4::ToggleButton::new();
        pin_button.set_icon_name("view-pin-symbolic");
        pin_button.set_tooltip_text(Some(&i18n("Keep Header Bar Visible")));
        pin_button.update_property(&[gtk4::accessible::Property::Label(&i18n(
            "Keep Header Bar Visible",
        ))]);
        window
            .bind_property("fullscreened", &pin_button, "visible")
            .sync_create()
            .build();
        pack_at_end(header_bar, &pin_button);

        // Slide rather than crossfade: a crossfading revealer keeps its full
        // height while hidden, which would leave an empty raised strip — and an
        // input-swallowing one — across the top of the session. The slide moves
        // only the top bars; the content extends under them in fullscreen, so
        // its allocation does not change during the animation.
        let revealer = gtk4::Revealer::new();
        revealer.set_transition_type(gtk4::RevealerTransitionType::SlideDown);
        revealer.set_transition_duration(SLIDE_MS);
        revealer.set_reveal_child(true);
        revealer.set_child(Some(&rows));

        Self {
            revealer,
            rows,
            pin_button,
            macos_spacer,
            banners: gtk4::Box::new(gtk4::Orientation::Vertical, 0),
        }
    }

    /// The widget to add as the toolbar view's top bar.
    pub fn widget(&self) -> &gtk4::Revealer {
        &self.revealer
    }
    /// The revealer's rows: the header bar, and the tab bar when `TabDock`
    /// puts it under the header (fullscreen on a narrow window).
    pub(super) fn rows(&self) -> &gtk4::Box {
        &self.rows
    }
}

/// Wires the fullscreen chrome behaviour onto the main window.
///
/// Reacts to the window's `fullscreened` property rather than to the menu
/// action, so every path into fullscreen is covered — `win.toggle-fullscreen`,
/// F11 and a window-manager fullscreen alike. The current state is applied once
/// here as well, in case the window is already fullscreen.
///
/// `collapsing_tiers` comes from [`add_collapsing_tiers`].
pub(super) fn install(
    window: &adw::ApplicationWindow,
    toolbar_view: &adw::ToolbarView,
    split_view: &adw::OverlaySplitView,
    collapsing_tiers: [adw::Breakpoint; COLLAPSING_TIERS.len()],
    chrome: Chrome,
    menu_button: &gtk4::MenuButton,
    notebook: &TerminalNotebook,
) {
    let sidebar = Sidebar {
        split_view: split_view.downgrade(),
        collapsing_tiers,
        shown_before: Cell::new(None),
    };
    let state = install_chrome(window, toolbar_view, chrome, menu_button, Some(sidebar));

    watch_user_input(window);

    // A breakpoint that starts or stops applying resets `collapsed`, and the
    // window gets its fullscreen size only after `fullscreened` changed.
    {
        let state = Rc::clone(&state);
        window.connect_current_breakpoint_notify(move |window| {
            if let Some(sidebar) = &state.sidebar {
                sidebar.sync(window);
            }
        });
    }

    // Opening the sidebar over the session takes the keyboard along, so its rows
    // can be reached and Escape closes it instead of going to the session;
    // closing it gives the keyboard back to the session. Not to whatever had it
    // when the sidebar opened: a click on the header's sidebar button takes it.
    let session_focus = Rc::new(glib::WeakRef::<gtk4::Widget>::new());
    {
        let session_focus = Rc::clone(&session_focus);
        let content = split_view.content().map(|content| content.downgrade());
        let chrome = state.revealer.downgrade();
        window.connect_focus_widget_notify(move |window| {
            let within = |focus: &gtk4::Widget, widget: Option<gtk4::Widget>| {
                widget.is_some_and(|widget| focus.is_ancestor(&widget))
            };
            if let Some(focus) = GtkWindowExt::focus(window)
                && within(&focus, content.as_ref().and_then(glib::WeakRef::upgrade))
                && !within(&focus, chrome.upgrade().map(Cast::upcast))
            {
                session_focus.set(Some(&focus));
            }
        });
    }
    {
        let state = Rc::clone(&state);
        split_view.connect_show_sidebar_notify(move |split_view| {
            let Some(window) = state.window.upgrade() else {
                return;
            };
            if !window.is_fullscreen() {
                return;
            }
            let focus = GtkWindowExt::focus(&window);
            let within = |widget: Option<gtk4::Widget>| {
                widget
                    .zip(focus.as_ref())
                    .is_some_and(|(widget, focus)| focus.is_ancestor(&widget))
            };
            let in_sidebar = within(split_view.sidebar());
            if split_view.shows_sidebar() {
                if !in_sidebar {
                    let _ = WidgetExt::activate_action(&window, "win.focus-sidebar", None);
                }
            } else if (in_sidebar
                || focus.is_none()
                || within(Some(state.revealer.clone().upcast())))
                && let Some(session) = session_focus.upgrade()
                && session.is_mapped()
            {
                session.grab_focus();
            }
        });
    }

    // The tab context menu is the tab view's own popover, not a menu button,
    // so `contains_active_menu` cannot see it. The view announces it instead:
    // `setup-menu` carries the page when the menu opens and `None` once it has
    // closed.
    {
        let state = Rc::clone(&state);
        notebook.tab_view().connect_setup_menu(move |_, page| {
            state.tab_menu_open.set(page.is_some());
            if page.is_none() {
                state.hide_soon_if_pointer_below();
            }
        });
    }

    // A tab switch shows the chrome for a moment. Switching from the keyboard
    // in fullscreen would otherwise give no sign of which tab is now selected.
    // The sidebar goes away with it when the user picked the tab, not when a
    // session reconnects or opens by itself.
    notebook.tab_view().connect_selected_page_notify(move |_| {
        if state.is_fullscreen() {
            if let Some(sidebar) = &state.sidebar
                && user_is_acting()
            {
                sidebar.hide();
            }
            state.show(true);
            state.schedule_hide(TAB_SWITCH_LINGER);
        }
    });
}

/// The widest widths, in sp, of the window's breakpoints that lay the sidebar over
/// the content: medium, narrow and phone.
const COLLAPSING_TIERS: [f64; 3] = [820.0, 600.0, 480.0];

/// Adds those breakpoints to `window`, with what each does to the sidebar and to
/// the header bar's `title`.
///
/// Fullscreen lays the sidebar over the content as well, so [`install`] has to know
/// them all: a tier that collapses the sidebar belongs in [`COLLAPSING_TIERS`]. They
/// are added widest first, because the last one whose condition holds applies.
pub(super) fn add_collapsing_tiers(
    window: &adw::ApplicationWindow,
    split_view: &adw::OverlaySplitView,
    title: Option<&gtk4::Widget>,
) -> [adw::Breakpoint; COLLAPSING_TIERS.len()] {
    COLLAPSING_TIERS.map(|width| {
        let tier = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MaxWidth,
            width,
            adw::LengthUnit::Sp,
        ));
        tier.add_setter(split_view, "collapsed", Some(&true.to_value()));
        tier.add_setter(split_view, "pin-sidebar", Some(&false.to_value()));
        tier.add_setter(split_view, "show-sidebar", Some(&false.to_value()));
        if let Some(title) = title {
            tier.add_setter(title, "visible", Some(&false.to_value()));
        }
        window.add_breakpoint(tier.clone());
        tier
    })
}

thread_local! {
    /// Set while a click or key press in the main window is handled.
    static USER_INPUT: Cell<bool> = const { Cell::new(false) };
}

/// Whether what runs now follows directly from a click or key press in the main
/// window, and not from a session, a timer or another process.
fn user_is_acting() -> bool {
    USER_INPUT.get()
}

/// Keeps [`user_is_acting`] up to date for `window`.
fn watch_user_input(window: &adw::ApplicationWindow) {
    let input = gtk4::EventControllerLegacy::new();
    input.set_propagation_phase(gtk4::PropagationPhase::Capture);
    input.connect_event(|_, event| {
        if matches!(
            event.event_type(),
            gdk::EventType::ButtonPress
                | gdk::EventType::ButtonRelease
                | gdk::EventType::KeyPress
                | gdk::EventType::KeyRelease
                | gdk::EventType::TouchBegin
                | gdk::EventType::TouchEnd
        ) {
            USER_INPUT.set(true);
            // Runs before anything else the main loop has to do next.
            glib::idle_add_local_full(glib::Priority::HIGH, || {
                USER_INPUT.set(false);
                glib::ControlFlow::Break
            });
        }
        glib::Propagation::Proceed
    });
    // The controller added last sees an event first, and the one that makes
    // shortcuts work in a non-Latin layout is added once the window is built.
    let window = window.downgrade();
    glib::idle_add_local_once(move || {
        if let Some(window) = window.upgrade() {
            window.add_controller(input);
        }
    });
}

/// Closes the sidebar that `widget` is in when it lies over a fullscreen session and
/// the user has just picked a connection: its session is what they want to see.
pub(super) fn close_sidebar_for_session(widget: &impl IsA<gtk4::Widget>) {
    let fullscreen = widget
        .root()
        .and_downcast::<gtk4::Window>()
        .is_some_and(|window| window.is_fullscreen());
    if fullscreen
        && user_is_acting()
        && let Some(split_view) = widget
            .ancestor(adw::OverlaySplitView::static_type())
            .and_downcast::<adw::OverlaySplitView>()
    {
        split_view.set_show_sidebar(false);
    }
}

/// Wires the fullscreen chrome behaviour onto a detached session window, which
/// has a header bar but neither a tab bar nor a sidebar.
pub fn install_detached(
    window: &adw::ApplicationWindow,
    toolbar_view: &adw::ToolbarView,
    chrome: Chrome,
    menu_button: &gtk4::MenuButton,
) {
    install_chrome(window, toolbar_view, chrome, menu_button, None);
}

/// The part both kinds of window share: hide the chrome in fullscreen, bring it
/// back on a top-edge hover and on F10.
fn install_chrome(
    window: &adw::ApplicationWindow,
    toolbar_view: &adw::ToolbarView,
    chrome: Chrome,
    menu_button: &gtk4::MenuButton,
    sidebar: Option<Sidebar>,
) -> Rc<State> {
    // Observes drags over the window without taking part in them; see
    // `State::in_use`.
    let drop_motion = gtk4::DropControllerMotion::new();
    window.add_controller(drop_motion.clone());

    let state = Rc::new(State {
        window: window.downgrade(),
        toolbar_view: toolbar_view.clone(),
        sidebar,
        revealer: chrome.revealer,
        rows: chrome.rows,
        pin_button: chrome.pin_button.clone(),
        macos_spacer: chrome.macos_spacer,
        banners: chrome.banners,
        drop_motion,
        // Starts "far below the top bars", so chrome opened with F10 before the
        // pointer has moved hides when its menu closes instead of staying up
        // indefinitely.
        last_pointer_y: Cell::new(f64::INFINITY),
        tab_menu_open: Cell::new(false),
        hide_timer: RefCell::new(None),
    });

    state.apply_fullscreen(window.is_fullscreen());
    {
        let state = Rc::downgrade(&state);
        chrome.pin_button.connect_toggled(move |_| {
            if let Some(state) = state.upgrade() {
                state.apply_pin();
            }
        });
    }
    {
        let state = Rc::clone(&state);
        window.connect_fullscreened_notify(move |win| {
            state.apply_fullscreen(win.is_fullscreen());
        });
    }

    // Capture phase: the session widgets underneath (VTE, the RDP/VNC drawing
    // area) consume pointer events in the bubble phase. A motion controller
    // never claims anything, so watching here does not take events from them.
    let motion = gtk4::EventControllerMotion::new();
    motion.set_propagation_phase(gtk4::PropagationPhase::Capture);
    {
        let state = Rc::clone(&state);
        motion.connect_motion(move |_, _x, y| {
            state.last_pointer_y.set(y);
            if !state.is_fullscreen() {
                return;
            }
            if y <= REVEAL_EDGE_PX {
                state.show(true);
            } else if state.pointer_below() {
                if state.revealer.reveals_child() {
                    state.schedule_hide_if_idle();
                }
            } else {
                state.cancel_hide();
            }
        });
    }
    {
        // Leaving the window — onto a monitor above, say — sends no further
        // motion, so the last height would stay at the top edge and keep the
        // chrome up. Count the pointer as below it instead, like a fresh start.
        // An open menu is a surface of its own, so moving into it is a leave
        // too; `in_use` keeps the chrome up meanwhile, and `enter` restores
        // the real height when the pointer comes back.
        let state = Rc::clone(&state);
        motion.connect_leave(move |_| {
            // Leaving through the top edge counts as reaching it: a quick
            // flick can skip the last few pixels, and on macOS the menu bar
            // macOS slides down takes the pointer there, so the motion handler
            // never sees `REVEAL_EDGE_PX`. The chrome comes up and stays until
            // the pointer is back and below it.
            if state.is_fullscreen() && state.last_pointer_y.get() <= LEAVE_TOP_PX {
                state.last_pointer_y.set(0.0);
                state.show(true);
                return;
            }
            state.last_pointer_y.set(f64::INFINITY);
            if state.is_fullscreen() && state.revealer.reveals_child() {
                state.schedule_hide_if_idle();
            }
        });
    }
    {
        let state = Rc::clone(&state);
        motion.connect_enter(move |_, _x, y| state.last_pointer_y.set(y));
    }
    window.add_controller(motion);

    // F10 with the chrome hidden: show it at once and let the key carry on to
    // GTK's own primary-menu binding, which only finds a menu button that is
    // mapped. A sliding reveal maps its child on the first animation frame, too
    // late for the binding that runs right after this handler.
    let keys = gtk4::EventControllerKey::new();
    keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
    {
        let state = Rc::clone(&state);
        let menu_button = menu_button.clone();
        keys.connect_key_pressed(move |_, key, _, modifiers| {
            let unmodified = (modifiers & gtk4::accelerator_get_default_mod_mask()).is_empty();
            if key == gdk::Key::F10
                && unmodified
                && menu_button.is_primary()
                && state.is_fullscreen()
            {
                state.show(false);
            }
            glib::Propagation::Proceed
        });
    }
    window.add_controller(keys);

    // Chrome opened for its menu goes away again when the menu closes, unless
    // the pointer is still up in the top bars. Weak: the state holds the rows,
    // which hold this button.
    {
        let state = Rc::downgrade(&state);
        menu_button.connect_active_notify(move |button| {
            if !button.is_active()
                && let Some(state) = state.upgrade()
            {
                state.hide_soon_if_pointer_below();
            }
        });
    }

    state
}

/// How the sidebar is laid out, and what fullscreen has to put back later.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SidebarLayout {
    /// Laid over the session instead of beside it.
    collapsed: bool,
    shown: bool,
    /// Whether the sidebar was shown when fullscreen began; `None` once that
    /// has been put back, and while a collapsing tier hides the sidebar itself,
    /// because the tier puts its own value back when it stops applying.
    shown_before: Option<bool>,
}

impl SidebarLayout {
    /// The layout after a change of `fullscreen` or `narrow`, the latter being
    /// whether one of the window's collapsing tiers applies.
    ///
    /// `collapsed` belongs to those tiers as well, so it is derived from both on
    /// every change of either: a narrow window keeps its overlaid sidebar, and a
    /// wide one always gets the sidebar beside the session back.
    fn next(self, fullscreen: bool, narrow: bool) -> Self {
        if fullscreen {
            // Beside the session means fullscreen has just begun, or a tier that
            // stopped applying has put its own values back.
            if !self.collapsed || self.shown_before.is_none() {
                return Self {
                    collapsed: true,
                    shown: false,
                    shown_before: self
                        .shown_before
                        .or_else(|| (!narrow).then_some(self.shown)),
                };
            }
            self
        } else if narrow {
            // What fullscreen has to put back is kept until the window grows.
            Self {
                collapsed: true,
                ..self
            }
        } else {
            Self {
                collapsed: false,
                shown: self.shown_before.unwrap_or(self.shown),
                shown_before: None,
            }
        }
    }
}

/// The main window's sidebar, which fullscreen lays over the session.
struct Sidebar {
    /// The window's split view; weak, it is the window's own descendant.
    split_view: glib::WeakRef<adw::OverlaySplitView>,
    /// The window's breakpoints that collapse the split view.
    collapsing_tiers: [adw::Breakpoint; COLLAPSING_TIERS.len()],
    /// See [`SidebarLayout::shown_before`].
    shown_before: Cell<Option<bool>>,
}

impl Sidebar {
    /// Brings the split view in line with the window's fullscreen state and
    /// current breakpoint.
    fn sync(&self, window: &adw::ApplicationWindow) {
        let Some(split_view) = self.split_view.upgrade() else {
            return;
        };
        let narrow = window
            .current_breakpoint()
            .is_some_and(|tier| self.collapsing_tiers.contains(&tier));
        let layout = SidebarLayout {
            collapsed: split_view.is_collapsed(),
            shown: split_view.shows_sidebar(),
            shown_before: self.shown_before.get(),
        }
        .next(window.is_fullscreen(), narrow);
        self.shown_before.set(layout.shown_before);
        // In this order: collapsing can change whether the sidebar is shown.
        split_view.set_collapsed(layout.collapsed);
        split_view.set_show_sidebar(layout.shown);
    }

    fn hide(&self) {
        if let Some(split_view) = self.split_view.upgrade() {
            split_view.set_show_sidebar(false);
        }
    }
}

/// Puts `chrome`, the banners and the session into the panel.
///
/// The chrome is the only top bar. In fullscreen the content extends under the top
/// bars, so a banner among them would cover the first lines of the session, and
/// from the second visible one on libadwaita pads them, which leaves a strip over
/// the session even with every banner hidden. The banners head the content instead,
/// and move down with the chrome while it lies over the content; the session stays
/// where it is (see [`PanelLayout`]).
pub fn fill_panel(
    toolbar_view: &adw::ToolbarView,
    chrome: &Chrome,
    banners: &[&adw::Banner],
    session: &impl IsA<gtk4::Widget>,
) {
    toolbar_view.add_top_bar(chrome.widget());
    for banner in banners {
        chrome.banners.append(*banner);
    }
    let (panel, layout) = PanelLayout::panel(session, &chrome.banners);
    toolbar_view.set_content(Some(&panel));

    let follow_chrome = move |toolbar_view: &adw::ToolbarView| {
        layout.set_offset(if toolbar_view.is_extend_content_to_top_edge() {
            toolbar_view.top_bar_height()
        } else {
            0
        });
    };
    toolbar_view.connect_top_bar_height_notify(follow_chrome.clone());
    toolbar_view.connect_extend_content_to_top_edge_notify(follow_chrome);
}

/// Everything the fullscreen chrome handlers share.
struct State {
    window: glib::WeakRef<adw::ApplicationWindow>,
    /// The empty row above the chrome, visible only in fullscreen on macOS.
    macos_spacer: gtk4::Box,
    /// The banners at the head of the content.
    banners: gtk4::Box,
    /// Keeps the chrome shown while active; visible only while fullscreen.
    pin_button: gtk4::ToggleButton,
    toolbar_view: adw::ToolbarView,
    /// `None` in a detached session window, which has no sidebar.
    sidebar: Option<Sidebar>,
    revealer: gtk4::Revealer,
    /// The revealer's child: the header bar, and in fullscreen the tab bar.
    rows: gtk4::Box,
    drop_motion: gtk4::DropControllerMotion,
    /// Last pointer height over the window.
    last_pointer_y: Cell<f64>,
    tab_menu_open: Cell<bool>,
    hide_timer: RefCell<Option<glib::SourceId>>,
}

impl State {
    fn is_fullscreen(&self) -> bool {
        self.window.upgrade().is_some_and(|w| w.is_fullscreen())
    }

    /// Puts the chrome and the content layout into their fullscreen or
    /// windowed shape.
    ///
    /// The top-bar style has to change with the layout. Under the default `Flat`
    /// style a toolbar view's top bars have no background of their own — they
    /// rely on the content starting below them. Once the content extends under
    /// them, flat chrome is drawn straight over the session, which shows
    /// through it. `Raised` gives the top bars the opaque header-bar background
    /// and a shadow, so revealed chrome covers what is beneath it.
    ///
    /// Both directions switch without animation. Leaving fullscreen in
    /// particular must not slide: the content stops extending under the top
    /// bars at the same moment, so a sliding header would resize the session on
    /// every frame of the animation.
    fn apply_fullscreen(&self, fullscreen: bool) {
        self.cancel_hide();
        self.macos_spacer
            .set_visible(fullscreen && cfg!(target_os = "macos"));
        if fullscreen {
            self.toolbar_view
                .set_top_bar_style(adw::ToolbarStyle::Raised);
            // Pinned chrome takes its own room instead of covering the session.
            let pinned = self.pinned();
            self.toolbar_view.set_extend_content_to_top_edge(!pinned);
            self.set_revealed(pinned, false);
        } else {
            self.set_revealed(true, false);
            self.toolbar_view.set_extend_content_to_top_edge(false);
            self.toolbar_view.set_top_bar_style(adw::ToolbarStyle::Flat);
        }
        if let (Some(sidebar), Some(window)) = (&self.sidebar, self.window.upgrade()) {
            sidebar.sync(&window);
            if fullscreen {
                sidebar.hide();
            }
        }
    }

    /// Shows the chrome, sliding unless `animate` is false, and drops any
    /// pending hide.
    fn show(&self, animate: bool) {
        self.cancel_hide();
        self.set_revealed(true, animate);
    }

    fn set_revealed(&self, revealed: bool, animate: bool) {
        if animate {
            self.revealer.set_reveal_child(revealed);
        } else {
            // A zero duration makes the revealer jump straight to its target.
            let duration = self.revealer.transition_duration();
            self.revealer.set_transition_duration(0);
            self.revealer.set_reveal_child(revealed);
            self.revealer.set_transition_duration(duration);
        }
    }

    /// Whether the last pointer position is below the chrome, if it is shown, and
    /// below the banners under it, which would move away from the pointer.
    fn pointer_below(&self) -> bool {
        let chrome = self.toolbar_view.top_bar_height() + self.banners.height();
        self.last_pointer_y.get() > f64::from(chrome)
    }

    /// Whether the chrome must stay up regardless of where the pointer is:
    ///
    /// - one of its menus is open — the header's menu buttons, or the tab
    ///   context menu;
    /// - a drag is in progress over the window, such as a tab being dragged out
    ///   of the tab bar into a split pane. Hiding the tab bar under a drag that
    ///   started there would take its source away mid-gesture.
    ///
    /// Keyboard focus is deliberately not a reason: GTK hands focus back to the
    /// menu button when its popover closes, so a focus rule would keep the
    /// chrome pinned after every menu use until the user clicked somewhere else.
    fn in_use(&self) -> bool {
        self.pinned()
            || self.tab_menu_open.get()
            || self.drop_motion.contains_pointer()
            || contains_active_menu(self.rows.upcast_ref::<gtk4::Widget>())
    }

    fn pinned(&self) -> bool {
        self.pin_button.is_active()
    }
    /// Pins or releases the chrome. Pinned, it stays shown and the session
    /// starts below it rather than under it — one resize of the session, which
    /// pinning asks for. Released, it hides as usual once the pointer is below.
    fn apply_pin(self: &Rc<Self>) {
        if !self.is_fullscreen() {
            return;
        }
        let pinned = self.pinned();
        self.toolbar_view.set_extend_content_to_top_edge(!pinned);
        if pinned {
            self.show(false);
        } else {
            self.hide_soon_if_pointer_below();
        }
    }
    /// Hides the chrome after [`HIDE_DELAY`] when a menu has just closed and the
    /// pointer is not up in the top bars.
    fn hide_soon_if_pointer_below(self: &Rc<Self>) {
        if self.is_fullscreen() && self.pointer_below() {
            self.schedule_hide_if_idle();
        }
    }

    /// Starts the [`HIDE_DELAY`] countdown unless one is already running — a
    /// longer [`TAB_SWITCH_LINGER`] is not cut short by pointer motion.
    fn schedule_hide_if_idle(self: &Rc<Self>) {
        if self.hide_timer.borrow().is_none() {
            self.schedule_hide(HIDE_DELAY);
        }
    }

    /// Hides the chrome after `delay`, if by then the pointer is below it and
    /// nothing is using it. A hide refused for those reasons is not retried
    /// here; the next pointer motion or menu close schedules a new one.
    fn schedule_hide(self: &Rc<Self>, delay: Duration) {
        self.cancel_hide();
        let state: Weak<Self> = Rc::downgrade(self);
        let source = glib::timeout_add_local_once(delay, move || {
            let Some(state) = state.upgrade() else {
                return;
            };
            // The source has fired and is gone; forget it before anything can
            // try to remove it.
            state.hide_timer.borrow_mut().take();
            if state.is_fullscreen() && state.pointer_below() && !state.in_use() {
                state.set_revealed(false, true);
            }
        });
        *self.hide_timer.borrow_mut() = Some(source);
    }

    fn cancel_hide(&self) {
        if let Some(source) = self.hide_timer.borrow_mut().take() {
            source.remove();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;

    /// The sidebar beside the session, as in a wide window.
    const fn beside(shown: bool) -> SidebarLayout {
        SidebarLayout {
            collapsed: false,
            shown,
            shown_before: None,
        }
    }

    #[test]
    fn fullscreen_puts_the_sidebar_back_as_it_was() {
        for shown in [true, false] {
            let fullscreen = beside(shown).next(true, false);
            assert_eq!(
                fullscreen,
                SidebarLayout {
                    collapsed: true,
                    shown: false,
                    shown_before: Some(shown),
                }
            );
            // Opened over the session meanwhile, by the user.
            let opened = SidebarLayout {
                shown: true,
                ..fullscreen
            };
            assert_eq!(opened.next(true, false), opened);
            assert_eq!(opened.next(false, false), beside(shown));
        }
    }

    #[test]
    fn a_tier_that_starts_in_fullscreen_keeps_the_overlay() {
        for shown in [true, false] {
            let fullscreen = beside(shown).next(true, false);
            assert_eq!(fullscreen.next(true, true), fullscreen);
        }
    }

    #[test]
    fn a_tier_that_stops_in_fullscreen_keeps_the_overlay() {
        for shown in [true, false] {
            // A narrow window, whose tier has hidden the sidebar.
            let narrow = SidebarLayout {
                collapsed: true,
                ..beside(false)
            };
            let fullscreen = narrow.next(true, true);
            assert_eq!(fullscreen.shown_before, None);
            // The tier stops applying and puts back the values it replaced.
            let put_back = SidebarLayout {
                collapsed: false,
                shown,
                ..fullscreen
            };
            let wide = put_back.next(true, false);
            assert!(wide.collapsed && !wide.shown);
            assert_eq!(wide.next(false, false), beside(shown));
        }
    }

    #[test]
    fn a_tier_in_fullscreen_does_not_bring_back_a_hidden_sidebar() {
        // The tier stops applying and shows the sidebar, as when the window was
        // built.
        let put_back = SidebarLayout {
            collapsed: false,
            shown: true,
            ..beside(false).next(true, false)
        };
        assert_eq!(put_back.next(true, false).next(false, false), beside(false));
    }

    #[test]
    fn a_narrow_window_keeps_its_overlay_until_it_grows() {
        for shown in [true, false] {
            let narrow = beside(shown).next(true, false).next(false, true);
            assert!(narrow.collapsed && !narrow.shown);
            assert_eq!(narrow.shown_before, Some(shown));
            assert_eq!(narrow.next(false, false), beside(shown));
        }
    }

    #[test]
    fn a_window_narrow_throughout_fullscreen_gets_the_tier_value_back() {
        for shown in [true, false] {
            let narrow = SidebarLayout {
                collapsed: true,
                ..beside(false)
            };
            let left = narrow.next(true, true).next(false, true);
            assert_eq!(left, narrow);
            // The window grows: the tier puts back the values it replaced.
            let put_back = SidebarLayout {
                collapsed: false,
                shown,
                ..left
            };
            assert_eq!(put_back.next(false, false), beside(shown));
        }
    }

    #[test]
    fn nothing_changes_outside_fullscreen() {
        for shown in [true, false] {
            assert_eq!(beside(shown).next(false, false), beside(shown));
            let narrow = SidebarLayout {
                collapsed: true,
                ..beside(shown)
            };
            assert_eq!(narrow.next(false, true), narrow);
        }
    }

    #[test]
    fn minimize_is_found_on_either_side_of_the_layout() {
        assert!(layout_has_minimize("appmenu:minimize,maximize,close"));
        assert!(layout_has_minimize("close,minimize:"));
        assert!(!layout_has_minimize("appmenu:close"));
        assert!(!layout_has_minimize(""));
    }

    /// The window's sidebar, breakpoints and fullscreen chrome, wired as in
    /// `construct.rs`.
    struct Fixture {
        window: adw::ApplicationWindow,
        split_view: adw::OverlaySplitView,
        /// The tier a wide window takes when its condition is made to hold.
        tier: adw::Breakpoint,
        notebook: TerminalNotebook,
        header_button: gtk4::Button,
    }

    /// The width of `tier`, below that of the wide window.
    const TIER_WIDTH: f64 = COLLAPSING_TIERS[0];
    /// Wider than any screen, so that the tier applies in fullscreen too.
    const ANY_WIDTH: f64 = 100_000.0;

    impl Fixture {
        fn new(app: &adw::Application, width: i32) -> Self {
            let header_bar = adw::HeaderBar::new();
            let header_button = gtk4::Button::new();
            header_bar.pack_start(&header_button);
            let menu_button = gtk4::MenuButton::new();
            let notebook = TerminalNotebook::new(false);
            let toolbar_view = adw::ToolbarView::new();
            let split_view = adw::OverlaySplitView::builder()
                .sidebar(&gtk4::Label::new(Some("sidebar")))
                .content(&toolbar_view)
                .pin_sidebar(true)
                .build();
            let window = adw::ApplicationWindow::builder()
                .application(app)
                .default_width(width)
                .default_height(500)
                .width_request(360)
                .height_request(200)
                .content(&split_view)
                .build();
            let chrome = Chrome::new(&header_bar, &window);
            toolbar_view.add_top_bar(chrome.widget());
            toolbar_view.set_content(Some(notebook.widget()));

            let tiers = add_collapsing_tiers(&window, &split_view, None);
            let tier = tiers[0].clone();
            install(
                &window,
                &toolbar_view,
                &split_view,
                tiers,
                chrome,
                &menu_button,
                &notebook,
            );
            window.present();
            Self {
                window,
                split_view,
                tier,
                notebook,
                header_button,
            }
        }

        /// Runs the main loop until `ready` has held for a while, so that a
        /// change that arrives late is seen too. Gives up after two seconds.
        fn settle(ready: impl Fn() -> bool) -> bool {
            let context = glib::MainContext::default();
            let deadline = Instant::now() + Duration::from_secs(2);
            let mut since = None;
            while Instant::now() < deadline {
                context.iteration(false);
                std::thread::sleep(Duration::from_millis(5));
                if !ready() {
                    since = None;
                } else if since.get_or_insert_with(Instant::now).elapsed()
                    > Duration::from_millis(200)
                {
                    return true;
                }
            }
            false
        }

        fn is_narrow(&self) -> bool {
            self.window.current_breakpoint().is_some()
        }

        fn set_fullscreen(&self, fullscreen: bool) {
            let done = || self.window.is_fullscreen() == fullscreen;
            self.window.set_fullscreened(fullscreen);
            if !Self::settle(done) {
                // Without a window manager, as under a bare Xvfb, a window takes
                // the state only when it is shown.
                self.window.set_visible(false);
                self.window.set_fullscreened(fullscreen);
                self.window.present();
                assert!(Self::settle(done), "fullscreen is {fullscreen}");
            }
        }

        /// Makes the widest tier apply up to `max_width`.
        fn set_tier(&self, max_width: f64) {
            self.tier
                .set_condition(Some(&max_width_condition(max_width)));
        }

        /// The sidebar is laid over the content in fullscreen and in a narrow
        /// window, and nowhere else.
        fn assert_sidebar(&self, step: &str, narrow: bool, shown: bool) {
            let collapsed = narrow || self.window.is_fullscreen();
            let expected = (narrow, collapsed, shown);
            let actual = || {
                (
                    self.is_narrow(),
                    self.split_view.is_collapsed(),
                    self.split_view.shows_sidebar(),
                )
            };
            Self::settle(|| actual() == expected);
            assert_eq!(actual(), expected, "{step}: (narrow, collapsed, shown)");
        }
    }

    fn max_width_condition(width: f64) -> adw::BreakpointCondition {
        adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MaxWidth,
            width,
            adw::LengthUnit::Sp,
        )
    }

    /// `SidebarLayout` against the real split view: which values a breakpoint
    /// puts back, and that the window gets its fullscreen size after its
    /// fullscreen state.
    #[test]
    #[ignore = "initialises GTK: needs a display and its own process; run with xvfb-run -a scripts/run-ignored-gui-tests.sh"]
    fn the_sidebar_follows_fullscreen_and_the_breakpoints() {
        if adw::init().is_err() {
            return;
        }
        let app = adw::Application::builder()
            .application_id("io.github.totoshko88.RustConn.Test.FullscreenSidebar")
            .flags(gtk4::gio::ApplicationFlags::NON_UNIQUE)
            .build();
        let _ = app.register(None::<&gtk4::gio::Cancellable>);

        for shown in [true, false] {
            // A tier starts and stops while a wide window is fullscreen.
            let wide = Fixture::new(&app, 1000);
            wide.split_view.set_show_sidebar(shown);
            wide.assert_sidebar("a wide window", false, shown);
            wide.set_fullscreen(true);
            wide.assert_sidebar("fullscreen", false, false);
            wide.split_view.set_show_sidebar(true);
            wide.assert_sidebar("opened", false, true);
            wide.set_tier(ANY_WIDTH);
            wide.assert_sidebar("the tier starts", true, false);
            wide.set_tier(TIER_WIDTH);
            wide.assert_sidebar("the tier stops", false, false);
            wide.set_fullscreen(false);
            wide.assert_sidebar("fullscreen left", false, shown);
            wide.window.destroy();
        }

        // A tab that is selected without the user leaves an open sidebar alone.
        let wide = Fixture::new(&app, 1000);
        wide.set_fullscreen(true);
        let tabs = wide.notebook.tab_view();
        let pages = ["a", "b"].map(|title| tabs.append(&gtk4::Label::new(Some(title))));
        for by_user in [false, true] {
            tabs.set_selected_page(&pages[0]);
            wide.split_view.set_show_sidebar(true);
            USER_INPUT.set(by_user);
            tabs.set_selected_page(&pages[1]);
            USER_INPUT.set(false);
            wide.assert_sidebar("another tab", false, !by_user);
        }

        // Closing the sidebar gives the keyboard back to the session, although the
        // header's sidebar button took it to open the sidebar.
        let session = gtk4::Button::new();
        tabs.set_selected_page(&tabs.append(&session));
        let has_focus =
            |widget: &gtk4::Widget| GtkWindowExt::focus(&wide.window).as_ref() == Some(widget);
        Fixture::settle(|| session.is_mapped());
        session.grab_focus();
        assert!(has_focus(session.upcast_ref()));
        wide.header_button.grab_focus();
        assert!(has_focus(wide.header_button.upcast_ref()));
        wide.split_view.set_show_sidebar(true);
        wide.assert_sidebar("opened", false, true);
        wide.split_view.set_show_sidebar(false);
        assert!(
            has_focus(session.upcast_ref()),
            "the session has the keyboard"
        );
        wide.window.destroy();

        // Fullscreen makes a narrow window wide, so its tier stops and starts
        // again by itself, each time after the state has changed.
        let narrow = Fixture::new(&app, 700);
        narrow.assert_sidebar("a narrow window", true, false);
        narrow.set_fullscreen(true);
        if narrow.is_narrow() {
            // No window manager, so the size did not change.
            narrow.set_tier(600.0);
        }
        narrow.assert_sidebar("fullscreen and wide", false, false);
        narrow.split_view.set_show_sidebar(true);
        narrow.assert_sidebar("opened", false, true);
        narrow.set_fullscreen(false);
        narrow.set_tier(TIER_WIDTH);
        narrow.assert_sidebar("narrow again", true, false);
        narrow.set_tier(600.0);
        narrow.assert_sidebar("grown", false, true);
        narrow.window.destroy();

        // On a small screen the window stays narrow in fullscreen.
        let small = Fixture::new(&app, 700);
        small.set_tier(ANY_WIDTH);
        small.assert_sidebar("a narrow window", true, false);
        small.set_fullscreen(true);
        small.assert_sidebar("fullscreen and narrow", true, false);
        small.set_fullscreen(false);
        small.assert_sidebar("still narrow", true, false);
        small.set_tier(600.0);
        small.assert_sidebar("grown after all", false, true);
        small.window.destroy();
    }

    /// Runs the main loop until `done`, for at most two seconds.
    fn settle(done: impl Fn() -> bool) {
        let start = std::time::Instant::now();
        while !done() && start.elapsed() < Duration::from_secs(2) {
            glib::MainContext::default().iteration(false);
        }
    }

    /// The bytes of the pixels in `widget`'s top row.
    fn top_row(widget: &impl IsA<gtk4::Widget>) -> Vec<u8> {
        let (width, height) = (widget.width(), widget.height());
        let snapshot = gtk4::Snapshot::new();
        gtk4::WidgetPaintable::new(Some(widget)).snapshot(
            &snapshot,
            f64::from(width),
            f64::from(height),
        );
        let node = snapshot.to_node().expect("the widget draws something");
        let renderer = widget.native().and_then(|native| native.renderer());
        let texture = renderer
            .expect("the widget is realized")
            .render_texture(node, None);
        let stride = usize::try_from(texture.width()).unwrap() * 4;
        let mut data = vec![0; stride * usize::try_from(texture.height()).unwrap()];
        texture.download(&mut data, stride);
        data.truncate(stride);
        data
    }

    /// In fullscreen the session starts at the top of the panel and nothing is
    /// drawn over it; a banner that is shown pushes it down.
    #[test]
    #[ignore = "initialises GTK: needs a display and its own process; run with xvfb-run -a scripts/run-ignored-gui-tests.sh"]
    fn folded_chrome_leaves_nothing_over_the_session() {
        if adw::init().is_err() {
            return;
        }
        let provider = gtk4::CssProvider::new();
        provider.load_from_string(concat!(
            include_str!("../../assets/style.css"),
            ".test-session { background: white; }"
        ));
        gtk4::style_context_add_provider_for_display(
            &gdk::Display::default().unwrap(),
            &provider,
            gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
        gtk4::Settings::default()
            .unwrap()
            .set_gtk_enable_animations(false);

        let window = adw::ApplicationWindow::builder()
            .default_width(400)
            .default_height(300)
            .build();
        let chrome = Chrome::new(&adw::HeaderBar::new(), &window);
        let revealer = chrome.widget().clone();
        let hidden_banner = crate::toast::plain_banner("hidden");
        let banner = crate::toast::plain_banner("shown later");
        let session = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        session.add_css_class("test-session");
        let toolbar_view = adw::ToolbarView::new();
        fill_panel(&toolbar_view, &chrome, &[&hidden_banner, &banner], &session);
        // As `State::apply_fullscreen` does.
        toolbar_view.set_top_bar_style(adw::ToolbarStyle::Raised);
        toolbar_view.set_extend_content_to_top_edge(true);
        window.set_content(Some(&toolbar_view));
        window.present();
        let session_top = || {
            session
                .compute_bounds(&toolbar_view)
                .map(|bounds| bounds.y())
        };

        settle(|| toolbar_view.top_bar_height() > 0);
        let shown = toolbar_view.top_bar_height();
        assert!(shown > 0);

        revealer.set_reveal_child(false);
        settle(|| toolbar_view.top_bar_height() == 0);
        assert_eq!(toolbar_view.top_bar_height(), 0);
        assert_eq!(session_top(), Some(0.0));
        assert!(
            top_row(&toolbar_view).iter().all(|&byte| byte == u8::MAX),
            "something is drawn over the first line"
        );

        banner.set_revealed(true);
        settle(|| session_top() > Some(0.0));
        assert!(session_top() > Some(0.0), "the banner covers the session");
        assert_eq!(toolbar_view.top_bar_height(), 0);

        // The chrome slides in: the banner moves below it and can be clicked, and
        // the session keeps its place and size.
        let bounds = |widget: &gtk4::Widget| widget.compute_bounds(&toolbar_view).unwrap();
        let (session, banner) = (session.upcast_ref(), banner.upcast_ref());
        let session_before = bounds(session);
        for chrome_height in [shown, 0] {
            revealer.set_reveal_child(chrome_height > 0);
            #[expect(clippy::cast_precision_loss, reason = "a position in a window")]
            let expected = chrome_height as f32;
            settle(|| Some(bounds(banner).y()) == Some(expected));
            assert_eq!(Some(bounds(banner).y()), Some(expected));
            assert_eq!(toolbar_view.top_bar_height(), chrome_height);
            assert_eq!(bounds(session), session_before);
            let center = bounds(banner).center();
            let hit = toolbar_view.pick(
                f64::from(center.x()),
                f64::from(center.y()),
                gtk4::PickFlags::DEFAULT,
            );
            assert!(hit.is_some_and(|hit| hit == *banner || hit.is_ancestor(banner)));
        }
    }
}
