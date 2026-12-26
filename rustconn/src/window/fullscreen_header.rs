//! The main window's header bar and tab bar while the window is fullscreen
//! (issue #354).
//!
//! Fullscreen hides the window's chrome — the header bar and the tab bar — so
//! an embedded RDP or VNC session is not cut by fixed strips of application
//! controls. Both live in one [`gtk4::Revealer`], the first top bar of the main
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
//! session starts below them. Revealed chrome covers them for as long as it is
//! shown.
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
//! While fullscreen the header also carries a Leave Fullscreen button, the
//! counterpart of the Restore button on Remote Desktop Connection's connection
//! bar, so leaving does not depend on knowing F11 or finding the menu entry.
//!
//! The sidebar has a header bar of its own, which this revealer does not hold,
//! so entering fullscreen hides the sidebar too and leaving it brings the
//! sidebar back only if it was shown before. F9 still reveals it meanwhile.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Duration;

use adw::prelude::*;
use gtk4::{gdk, glib};
use libadwaita as adw;

use crate::embedded_toolbar_overflow::contains_active_menu;
use crate::i18n::i18n;
use crate::terminal::TerminalNotebook;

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

/// The block of window chrome that fullscreen hides: the header bar, and in
/// fullscreen the tab bar under it.
pub(super) struct Chrome {
    revealer: gtk4::Revealer,
    rows: gtk4::Box,
    leave_button: gtk4::Button,
    pin_button: gtk4::ToggleButton,
    macos_spacer: gtk4::Box,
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
    pub(super) fn new(header_bar: &adw::HeaderBar) -> Self {
        let rows = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        // Shown only in fullscreen on macOS; see `MACOS_SYSTEM_STRIP_PX`.
        let macos_spacer = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        macos_spacer.set_height_request(MACOS_SYSTEM_STRIP_PX);
        macos_spacer.set_visible(false);
        rows.append(&macos_spacer);
        rows.append(header_bar);

        // Shown only while fullscreen; the action is the one F11 runs.
        let leave_button = gtk4::Button::from_icon_name("view-restore-symbolic");
        leave_button.set_action_name(Some("win.toggle-fullscreen"));
        leave_button.set_tooltip_text(Some(&i18n("Leave Fullscreen")));
        leave_button
            .update_property(&[gtk4::accessible::Property::Label(&i18n("Leave Fullscreen"))]);
        leave_button.set_visible(false);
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
        pin_button.set_visible(false);
        // In the end-side box, so it moves with the other buttons when the
        // tabs merge into one row with them (fullscreen does, issue #606).
        if let Some(end_box) = super::find_named(header_bar.upcast_ref(), super::HEADER_END_BOX)
            .and_then(|w| w.downcast::<gtk4::Box>().ok())
        {
            end_box.prepend(&leave_button);
            end_box.prepend(&pin_button);
        } else {
            header_bar.pack_end(&leave_button);
            header_bar.pack_end(&pin_button);
        }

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
            leave_button,
            pin_button,
            macos_spacer,
        }
    }

    /// The widget to add as the toolbar view's top bar.
    pub(super) fn widget(&self) -> &gtk4::Revealer {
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
pub(super) fn install(
    window: &adw::ApplicationWindow,
    toolbar_view: &adw::ToolbarView,
    split_view: &adw::OverlaySplitView,
    chrome: Chrome,
    menu_button: &gtk4::MenuButton,
    notebook: &TerminalNotebook,
) {
    // Observes drags over the window without taking part in them; see
    // `State::in_use`.
    let drop_motion = gtk4::DropControllerMotion::new();
    window.add_controller(drop_motion.clone());

    let state = Rc::new(State {
        window: window.downgrade(),
        toolbar_view: toolbar_view.clone(),
        split_view: split_view.downgrade(),
        sidebar_before_fullscreen: Cell::new(None),
        revealer: chrome.revealer,
        rows: chrome.rows,
        leave_button: chrome.leave_button,
        pin_button: chrome.pin_button.clone(),
        macos_spacer: chrome.macos_spacer,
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
    // the pointer is still up in the top bars.
    {
        let state = Rc::clone(&state);
        menu_button.connect_active_notify(move |button| {
            if !button.is_active() {
                state.hide_soon_if_pointer_below();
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
    {
        let state = Rc::clone(&state);
        notebook.tab_view().connect_selected_page_notify(move |_| {
            if state.is_fullscreen() {
                state.show(true);
                state.schedule_hide(TAB_SWITCH_LINGER);
            }
        });
    }
}

/// Puts `chrome`, the banners and the session into the panel.
///
/// The chrome is the only top bar. In fullscreen the content extends under the top
/// bars, so a banner among them would cover the first lines of the session, and
/// from the second visible one on libadwaita pads them, which leaves a strip over
/// the session even with every banner hidden. The banners head the content instead.
pub(super) fn fill_panel(
    toolbar_view: &adw::ToolbarView,
    chrome: &Chrome,
    banners: &[&adw::Banner],
    session: &impl IsA<gtk4::Widget>,
) {
    toolbar_view.add_top_bar(chrome.widget());
    let body = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    for banner in banners {
        body.append(*banner);
    }
    session.set_vexpand(true);
    body.append(session);
    toolbar_view.set_content(Some(&body));
}

/// Everything the fullscreen chrome handlers share.
struct State {
    window: glib::WeakRef<adw::ApplicationWindow>,
    /// The header's Leave Fullscreen button, visible only while fullscreen.
    leave_button: gtk4::Button,
    /// The empty row above the chrome, visible only in fullscreen on macOS.
    macos_spacer: gtk4::Box,
    /// Keeps the chrome shown while active; visible only while fullscreen.
    pin_button: gtk4::ToggleButton,
    toolbar_view: adw::ToolbarView,
    /// The window's split view; weak, it is the window's own descendant.
    split_view: glib::WeakRef<adw::OverlaySplitView>,
    /// Whether the sidebar was shown when fullscreen began; `None` outside
    /// fullscreen.
    sidebar_before_fullscreen: Cell<Option<bool>>,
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
        self.leave_button.set_visible(fullscreen);
        self.pin_button.set_visible(fullscreen);
        self.macos_spacer
            .set_visible(fullscreen && cfg!(target_os = "macos"));
        if fullscreen {
            self.toolbar_view
                .set_top_bar_style(adw::ToolbarStyle::Raised);
            // Pinned chrome takes its own room instead of covering the session.
            let pinned = self.pinned();
            self.toolbar_view.set_extend_content_to_top_edge(!pinned);
            self.set_revealed(pinned, false);
            if let Some(split_view) = self.split_view.upgrade() {
                self.sidebar_before_fullscreen
                    .set(Some(split_view.shows_sidebar()));
                split_view.set_show_sidebar(false);
            }
        } else {
            self.set_revealed(true, false);
            if self.sidebar_before_fullscreen.take() == Some(true)
                && let Some(split_view) = self.split_view.upgrade()
            {
                split_view.set_show_sidebar(true);
            }
            self.toolbar_view.set_extend_content_to_top_edge(false);
            self.toolbar_view.set_top_bar_style(adw::ToolbarStyle::Flat);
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

    /// Whether the last pointer position is below the chrome, if it is shown.
    fn pointer_below(&self) -> bool {
        self.last_pointer_y.get() > f64::from(self.toolbar_view.top_bar_height())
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
    use super::*;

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

        let chrome = Chrome::new(&adw::HeaderBar::new());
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
        let window = gtk4::Window::builder()
            .child(&toolbar_view)
            .default_width(400)
            .default_height(300)
            .build();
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

        revealer.set_reveal_child(true);
        settle(|| toolbar_view.top_bar_height() == shown);
        assert_eq!(toolbar_view.top_bar_height(), shown);
    }
}
