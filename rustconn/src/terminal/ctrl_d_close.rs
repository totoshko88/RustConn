//! Ctrl+D closes a tab whose session is not running (issue #584).
//!
//! One rule for every kind of tab: an ended or failed terminal session, an
//! ended or failed embedded RDP/VNC session and a connection failure tab
//! close on Ctrl+D, through the same close path as Q on the reconnect banner
//! (`win.close-tab`, or `win.close-pane` in a split). A running session gets
//! the key unchanged: end of input to a shell, a key to `mc`, a remote
//! desktop or a web page.
//!
//! The decision reads the notebook's state ([`closes_on_ctrl_d`]), not the
//! widget that got the key. The controller sits on each session's display
//! widget, so it follows the session into a split pane or its own window,
//! on each failure tab's content, and on the tab bar, where the selected tab
//! is the one meant.
//!
//! A Ctrl+D held down through a shell's exit keeps repeating into the ended
//! tab; [`CtrlDGuard`] keeps that repeat from closing it.

use std::cell::Cell;
use std::time::Duration;

use super::*;

/// Name of the Ctrl+D close controller, so a widget never gets two.
const CTRL_D_CLOSE: &str = "ctrl-d-close";

/// How long Ctrl+D stays held after a session ends, or after the last Ctrl+D
/// press, when no release of D is seen. Above the usual key-repeat delay
/// (GNOME's default is 500 ms), so a held key repeats before it runs out.
const CTRL_D_SETTLE: Duration = Duration::from_millis(700);

/// Whether a Ctrl+D press may close a tab yet.
///
/// One guard for the whole notebook: a Ctrl+D held down after it closed one
/// tab repeats into the next ended tab, which must not close it in turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CtrlDGuard {
    /// A session ended, or Ctrl+D was pressed, at `since`, and D has not been
    /// released since: the press may be one still held down.
    Held { since: Instant },
    /// D was released: the next Ctrl+D is a fresh press.
    Armed,
}

impl CtrlDGuard {
    /// The guard right after a session ends at `now`.
    pub(super) const fn held(now: Instant) -> Self {
        Self::Held { since: now }
    }

    /// Whether a Ctrl+D press at `now` is a fresh one: D was released, or
    /// [`CTRL_D_SETTLE`] has passed with no Ctrl+D press.
    fn is_armed(self, now: Instant) -> bool {
        match self {
            Self::Armed => true,
            Self::Held { since } => now.saturating_duration_since(since) >= CTRL_D_SETTLE,
        }
    }

    /// The guard after D is released.
    const fn d_released(self) -> Self {
        Self::Armed
    }
}

/// Whether a session that just ended gets the keyboard, so a Ctrl+D held down
/// may be repeating into it and the guard must be held again: its tab (or the
/// split tab showing it) is selected, or, with no tab (a detached window), its
/// display widget has the focus. `page_selected` is `None` without a tab.
pub(super) fn ends_under_the_keys(
    page_selected: Option<bool>,
    display_focused: impl FnOnce() -> bool,
) -> bool {
    page_selected.unwrap_or_else(display_focused)
}

/// What a tab shows, as far as Ctrl+D is concerned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CtrlDTab {
    /// A session: `disconnected` once it ended or failed
    /// ([`TerminalNotebook::mark_tab_disconnected`]), `child_running` while a
    /// process runs in its terminal (a cloud login started from the banner
    /// of an ended session).
    Session {
        disconnected: bool,
        child_running: bool,
    },
    /// A connection failure tab: never a running session.
    FailureTab,
}

/// Whether Ctrl+D closes `tab`: it does unless something runs in it.
const fn closes_on_ctrl_d(tab: CtrlDTab) -> bool {
    match tab {
        CtrlDTab::Session {
            disconnected,
            child_running,
        } => disconnected && !child_running,
        CtrlDTab::FailureTab => true,
    }
}

/// What a Ctrl+D press does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CtrlDOutcome {
    /// The tab's session runs: the key goes on to it.
    Pass,
    /// The tab would close, but the press may be a key held down since the
    /// session ended: swallow it.
    Hold,
    /// Close the tab.
    Close,
}

/// Decides a Ctrl+D press at `now` on a tab that is `closable` (see
/// [`closes_on_ctrl_d`]), and returns the guard after it. Every press, passed
/// on or not, holds the guard again: its key repeat must not close a tab.
fn ctrl_d_press(closable: bool, guard: CtrlDGuard, now: Instant) -> (CtrlDOutcome, CtrlDGuard) {
    let outcome = if !closable {
        CtrlDOutcome::Pass
    } else if guard.is_armed(now) {
        CtrlDOutcome::Close
    } else {
        CtrlDOutcome::Hold
    };
    (outcome, CtrlDGuard::held(now))
}

/// Whether a key press is D with Ctrl as its only modifier, given its Latin
/// keyval (see [`crate::utils::latin_keyval`]).
fn is_ctrl_d(keyval: gtk4::gdk::Key, modifiers: gtk4::gdk::ModifierType) -> bool {
    keyval.to_lower() == gtk4::gdk::Key::d && is_ctrl_only(modifiers)
}

/// Whether Ctrl is held with no Shift, Alt, Super, Hyper or Meta. Caps Lock
/// and Num Lock do not count.
fn is_ctrl_only(modifiers: gtk4::gdk::ModifierType) -> bool {
    use gtk4::gdk::ModifierType;
    modifiers.intersection(
        ModifierType::CONTROL_MASK
            | ModifierType::SHIFT_MASK
            | ModifierType::ALT_MASK
            | ModifierType::SUPER_MASK
            | ModifierType::HYPER_MASK
            | ModifierType::META_MASK,
    ) == ModifierType::CONTROL_MASK
}

/// The tab a controller answers for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShownTab {
    Session(Uuid),
    FailureTab,
}

/// The notebook state a Ctrl+D controller reads, shared with the notebook.
#[derive(Clone)]
struct CtrlDContext {
    guard: Rc<Cell<CtrlDGuard>>,
    disconnected: Rc<RefCell<HashSet<Uuid>>>,
    child_pids: Rc<RefCell<HashMap<Uuid, i32>>>,
    split_pane_focuser: Rc<RefCell<Option<Rc<dyn Fn(Uuid) -> bool>>>>,
}

impl CtrlDContext {
    fn closes(&self, shown: ShownTab) -> bool {
        closes_on_ctrl_d(match shown {
            ShownTab::Session(session_id) => CtrlDTab::Session {
                disconnected: self.disconnected.borrow().contains(&session_id),
                child_running: self.child_pids.borrow().contains_key(&session_id),
            },
            ShownTab::FailureTab => CtrlDTab::FailureTab,
        })
    }
}

/// Closes the tab, split pane or window that `widget` shows a tab in, the way
/// Q on the reconnect banner does.
///
/// A pane of a split has no tab of its own: `win.close-pane` ends it and
/// tidies the layout, but closes the split's *focused* pane, so that pane is
/// made the focused one first. Everywhere else `win.close-tab` resolves to
/// the action of the window `widget` sits in: the main window's closes its
/// selected tab, which is the one holding the focused widget; a detached
/// window's ends its own session; a cluster window's closes its selected tab.
pub(super) fn close_where_shown(
    widget: &Widget,
    session_id: Option<Uuid>,
    split_pane_focuser: &RefCell<Option<Rc<dyn Fn(Uuid) -> bool>>>,
) {
    let focuser = split_pane_focuser.borrow().as_ref().map(Rc::clone);
    let in_split = session_id
        .zip(focuser)
        .is_some_and(|(session_id, focus)| focus(session_id));
    let action = if in_split {
        "win.close-pane"
    } else {
        "win.close-tab"
    };
    if let Err(error) = widget.activate_action(action, None) {
        tracing::warn!(?session_id, action, %error, "could not close the tab");
    }
}

/// Gives `widget` the Ctrl+D close for the tab `resolve` names at the time
/// of the press, unless it already has it.
///
/// Capture phase, so the key is taken before VTE, a remote desktop or a web
/// view sees it; it is stopped only when it closes the tab or is held.
fn install_ctrl_d_close(
    widget: &Widget,
    context: CtrlDContext,
    resolve: impl Fn() -> Option<ShownTab> + 'static,
) {
    let controllers = widget.observe_controllers();
    let present = (0..controllers.n_items())
        .filter_map(|position| {
            controllers
                .item(position)
                .and_downcast::<gtk4::EventController>()
        })
        .any(|controller| controller.name().as_deref() == Some(CTRL_D_CLOSE));
    if present {
        return;
    }

    let controller = gtk4::EventControllerKey::new();
    controller.set_name(Some(CTRL_D_CLOSE));
    controller.set_propagation_phase(gtk4::PropagationPhase::Capture);

    let pressed = context.clone();
    let target = widget.downgrade();
    controller.connect_key_pressed(move |_, keyval, keycode, modifiers| {
        if !is_ctrl_d(crate::utils::latin_keyval(keyval, keycode), modifiers) {
            return glib::Propagation::Proceed;
        }
        let shown = resolve();
        let closable = shown.is_some_and(|shown| pressed.closes(shown));
        let (outcome, guard) = ctrl_d_press(closable, pressed.guard.get(), Instant::now());
        pressed.guard.set(guard);
        tracing::debug!(?shown, ?outcome, "Ctrl+D on a tab");
        match outcome {
            CtrlDOutcome::Pass => glib::Propagation::Proceed,
            CtrlDOutcome::Hold => glib::Propagation::Stop,
            CtrlDOutcome::Close => {
                // Closing destroys the widget this controller sits on; done on
                // idle, outside the key event's dispatch. The tab may have
                // reconnected by then (R queued before), which the check
                // catches.
                let context = pressed.clone();
                let target = target.clone();
                glib::idle_add_local_once(move || {
                    let (Some(widget), Some(shown)) = (target.upgrade(), shown) else {
                        return;
                    };
                    if !context.closes(shown) {
                        return;
                    }
                    let session_id = match shown {
                        ShownTab::Session(session_id) => Some(session_id),
                        ShownTab::FailureTab => None,
                    };
                    tracing::info!(?session_id, "close requested with Ctrl+D");
                    close_where_shown(&widget, session_id, &context.split_pane_focuser);
                });
                glib::Propagation::Stop
            }
        }
    });

    let guard = Rc::clone(&context.guard);
    controller.connect_key_released(move |_, keyval, keycode, _| {
        if crate::utils::latin_keyval(keyval, keycode).to_lower() == gtk4::gdk::Key::d {
            guard.set(guard.get().d_released());
        }
    });
    widget.add_controller(controller);
}

impl TerminalNotebook {
    fn ctrl_d_context(&self) -> CtrlDContext {
        CtrlDContext {
            guard: Rc::clone(&self.ctrl_d_guard),
            disconnected: Rc::clone(&self.disconnected_sessions),
            child_pids: Rc::clone(&self.vte_child_pids),
            split_pane_focuser: Rc::clone(&self.split_pane_focuser),
        }
    }

    /// Gives a session's display widget the Ctrl+D close, or its tab's
    /// content when it has none (an external viewer's tab).
    pub(super) fn attach_session_ctrl_d(&self, session_id: Uuid) {
        let widget = self.get_session_display_widget(session_id).or_else(|| {
            self.sessions
                .borrow()
                .get(&session_id)
                .map(adw::TabPage::child)
        });
        if let Some(widget) = widget {
            install_ctrl_d_close(&widget, self.ctrl_d_context(), move || {
                Some(ShownTab::Session(session_id))
            });
        }
    }

    /// Gives a connection failure tab's content the Ctrl+D close.
    pub(super) fn attach_failure_tab_ctrl_d(&self, content: &GtkBox) {
        install_ctrl_d_close(content.upcast_ref(), self.ctrl_d_context(), || {
            Some(ShownTab::FailureTab)
        });
    }

    /// Gives the tab bar the Ctrl+D close for the selected tab, for when the
    /// keyboard focus is on a tab rather than in its content.
    pub(super) fn attach_tab_bar_ctrl_d(&self) {
        let tab_view = self.tab_view.downgrade();
        let sessions = Rc::clone(&self.sessions);
        let failure_tabs = Rc::clone(&self.failure_tabs);
        install_ctrl_d_close(
            self.tab_bar.upcast_ref(),
            self.ctrl_d_context(),
            move || {
                let page = tab_view.upgrade()?.selected_page()?;
                if failure_tabs.borrow().values().any(|p| p == &page) {
                    return Some(ShownTab::FailureTab);
                }
                sessions
                    .borrow()
                    .iter()
                    .find(|(_, p)| **p == page)
                    .map(|(session_id, _)| ShownTab::Session(*session_id))
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use gtk4::gdk;

    use super::{
        CTRL_D_SETTLE, CtrlDGuard, CtrlDOutcome as Outcome, CtrlDTab, closes_on_ctrl_d,
        ctrl_d_press, ends_under_the_keys, is_ctrl_d,
    };

    fn ms(millis: u64) -> Duration {
        Duration::from_millis(millis)
    }

    // A running session keeps Ctrl+D; an ended or failed one (both are
    // `disconnected`) and a failure tab close on it.
    #[test]
    fn only_a_tab_with_nothing_running_closes() {
        let running = CtrlDTab::Session {
            disconnected: false,
            child_running: true,
        };
        let embedded_running = CtrlDTab::Session {
            disconnected: false,
            child_running: false,
        };
        let ended = CtrlDTab::Session {
            disconnected: true,
            child_running: false,
        };
        // An ended session running a cloud login from its banner.
        let logging_in = CtrlDTab::Session {
            disconnected: true,
            child_running: true,
        };
        assert!(!closes_on_ctrl_d(running));
        assert!(!closes_on_ctrl_d(embedded_running));
        assert!(closes_on_ctrl_d(ended));
        assert!(!closes_on_ctrl_d(logging_in));
        assert!(closes_on_ctrl_d(CtrlDTab::FailureTab));
    }

    // A running tab gets the key whatever the guard says.
    #[test]
    fn a_running_tab_always_gets_the_key() {
        let t0 = Instant::now();
        for guard in [CtrlDGuard::Armed, CtrlDGuard::held(t0)] {
            let (outcome, _) = ctrl_d_press(false, guard, t0 + ms(5_000));
            assert_eq!(outcome, Outcome::Pass);
        }
    }

    // Releasing D arms the guard: the next press closes at once.
    #[test]
    fn a_release_arms() {
        let t0 = Instant::now();
        let guard = CtrlDGuard::held(t0).d_released();
        assert_eq!(guard, CtrlDGuard::Armed);
        let (outcome, _) = ctrl_d_press(true, guard, t0 + ms(10));
        assert_eq!(outcome, Outcome::Close);
    }

    // With Ctrl kept down and no release seen, a tap 700 ms or more after the
    // session ended still closes on the first press.
    #[test]
    fn settling_arms() {
        let t0 = Instant::now();
        let held = CtrlDGuard::held(t0);
        assert_eq!(CTRL_D_SETTLE, ms(700));
        let (outcome, _) = ctrl_d_press(true, held, t0 + ms(699));
        assert_eq!(outcome, Outcome::Hold);
        let (outcome, _) = ctrl_d_press(true, held, t0 + CTRL_D_SETTLE);
        assert_eq!(outcome, Outcome::Close);
        let (outcome, _) = ctrl_d_press(true, held, t0 + ms(1_500));
        assert_eq!(outcome, Outcome::Close);
    }

    // A Ctrl+D held through the shell's exit repeats (500 ms delay, then about
    // every 33 ms): every repeat stays held, however long it goes on, and
    // only a press after the release closes.
    #[test]
    fn a_repeating_ctrl_d_stays_held() {
        let t0 = Instant::now();
        let mut guard = CtrlDGuard::held(t0);
        let mut at = t0 + ms(500);
        while at < t0 + ms(5_000) {
            let (outcome, next) = ctrl_d_press(true, guard, at);
            assert_eq!(outcome, Outcome::Hold);
            guard = next;
            at += ms(33);
        }
        guard = guard.d_released();
        let (outcome, _) = ctrl_d_press(true, guard, at);
        assert_eq!(outcome, Outcome::Close);
    }

    // The press that closed one tab holds the guard: its repeat does not close
    // the next ended tab, which is selected right after.
    #[test]
    fn closing_holds_the_guard_for_the_next_tab() {
        let t0 = Instant::now();
        let (outcome, guard) = ctrl_d_press(true, CtrlDGuard::Armed, t0);
        assert_eq!(outcome, Outcome::Close);
        let (outcome, _) = ctrl_d_press(true, guard, t0 + ms(500));
        assert_eq!(outcome, Outcome::Hold);
    }

    // A session ending in a tab nobody looks at leaves the guard alone, so a
    // Connect All burst of failures does not swallow a tap on another ended
    // tab; one ending where the keys go holds it again.
    #[test]
    fn only_an_end_under_the_keys_holds_the_guard() {
        assert!(ends_under_the_keys(Some(true), || false));
        assert!(!ends_under_the_keys(Some(false), || true));
        // A detached window: its display widget's focus decides.
        assert!(ends_under_the_keys(None, || true));
        assert!(!ends_under_the_keys(None, || false));
        // An armed guard stays armed when a background tab fails.
        let t0 = Instant::now();
        let armed = CtrlDGuard::held(t0).d_released();
        let guard = if ends_under_the_keys(Some(false), || false) {
            CtrlDGuard::held(t0 + ms(100))
        } else {
            armed
        };
        let (outcome, _) = ctrl_d_press(true, guard, t0 + ms(200));
        assert_eq!(outcome, Outcome::Close);
    }

    // Only D with Ctrl alone, upper or lower case, Caps Lock ignored.
    #[test]
    fn only_ctrl_alone_with_d_counts() {
        use gdk::ModifierType as M;
        assert!(is_ctrl_d(gdk::Key::d, M::CONTROL_MASK));
        assert!(is_ctrl_d(gdk::Key::D, M::CONTROL_MASK));
        assert!(is_ctrl_d(gdk::Key::d, M::CONTROL_MASK | M::LOCK_MASK));
        assert!(!is_ctrl_d(gdk::Key::d, M::empty()));
        assert!(!is_ctrl_d(gdk::Key::q, M::CONTROL_MASK));
        for extra in [
            M::SHIFT_MASK,
            M::ALT_MASK,
            M::SUPER_MASK,
            M::META_MASK,
            M::HYPER_MASK,
        ] {
            assert!(!is_ctrl_d(gdk::Key::d, M::CONTROL_MASK | extra));
        }
    }
}
