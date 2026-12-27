//! Ctrl+D closes a tab whose session is not running (issue #584).
//!
//! One rule for every kind of tab: an ended or failed terminal session, an
//! ended or failed embedded RDP/VNC session and a connection failure tab
//! close on Ctrl+D, through the same close path as Q on the reconnect banner
//! (`win.close-tab`, or `win.close-pane` in a split). A running session gets
//! the key unchanged: end of input to a shell, a key to `mc`, a remote
//! desktop or a web page. The Welcome tab closes on Ctrl+D too (issue #635),
//! the way its close button does: a new one takes its place when it was the
//! last tab.
//!
//! The decision reads the notebook's state ([`closes_on_ctrl_d`]), not the
//! widget that got the key. The controller sits on each session's display
//! widget, so it follows the session into a split pane or its own window,
//! on each failure tab's content, and on the tab bar, where the selected tab
//! is the one meant.
//!
//! A Ctrl+D held down through a shell's exit keeps repeating into the ended
//! tab. Each controller follows D's presses and releases, the session's live
//! time included ([`DKey`]): a Ctrl+D after a release is a fresh press and
//! closes, one after a press with no release since is that key repeating and
//! is swallowed. Only when the controller knows of no D event since it began
//! to see the keys (it was installed or the focus came in, and a release
//! before that may have gone elsewhere) does the 700 ms fallback decide: a
//! held D repeats into the widget well within it, so 700 ms of keys with no D
//! mean D is up ([`CtrlDGuard::settled`]).

use std::cell::Cell;
use std::time::Duration;

use super::*;

/// Name of the Ctrl+D close controller, so a widget never gets two.
const CTRL_D_CLOSE: &str = "ctrl-d-close";

/// How long the fallback holds Ctrl+D, for a controller that has seen no D
/// event, after it began to see the keys and after the last Ctrl+D press.
/// Above the usual key-repeat delay (GNOME's default is 500 ms), so a held key
/// repeats before it runs out.
const CTRL_D_SETTLE: Duration = Duration::from_millis(700);

/// When Ctrl+D was last pressed anywhere in the notebook, for the fallback.
///
/// One for the whole notebook: a Ctrl+D held down after it closed one tab
/// repeats into the next ended tab, whose controller has seen none of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct CtrlDGuard {
    since: Instant,
}

impl CtrlDGuard {
    /// The guard right after Ctrl+D is pressed (or the notebook is made) at
    /// `now`.
    pub(super) const fn held(now: Instant) -> Self {
        Self { since: now }
    }

    /// Whether [`CTRL_D_SETTLE`] has passed by `now` both since the last
    /// Ctrl+D press and since `watching_since`, when the controller began to
    /// see the keys.
    fn settled(self, watching_since: Instant, now: Instant) -> bool {
        now.saturating_duration_since(self.since.max(watching_since)) >= CTRL_D_SETTLE
    }
}

/// The last D key event a Ctrl+D controller saw, with or without Ctrl.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DKey {
    /// None since the controller began to see the keys: the release of a D
    /// pressed before may have gone to another widget.
    Unknown,
    /// Pressed and not released since: a Ctrl+D now is the key repeating.
    Down,
    /// Released: the next Ctrl+D is a fresh press.
    Up,
}

/// What one Ctrl+D controller knows about D.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DWatch {
    last: DKey,
    /// When the controller began to see the keys: it was installed, or the
    /// focus came in.
    since: Instant,
}

impl DWatch {
    /// A controller that begins to see the keys at `now`.
    const fn new(now: Instant) -> Self {
        Self {
            last: DKey::Unknown,
            since: now,
        }
    }
}

/// An event a Ctrl+D controller follows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Seen {
    /// D pressed (or repeating). `ctrl_d`: with Ctrl as its only modifier;
    /// `closable`: on a tab that closes on Ctrl+D ([`closes_on_ctrl_d`]).
    DPress { ctrl_d: bool, closable: bool },
    /// D released.
    DRelease,
    /// The focus came into the widget, or the window got it back.
    FocusEnter,
    /// The focus left the widget, or the window lost it.
    FocusLeave,
}

/// One step of a Ctrl+D controller at `now`: what it knows after `seen`, the
/// notebook's guard after it, and, for a Ctrl+D press, what the press does.
///
/// Every D press is recorded, whatever the modifiers, so a `d` typed into the
/// shell and let go makes the next Ctrl+D a fresh press. The focus coming or
/// going forgets D, since its release may go elsewhere meanwhile.
fn see(
    watch: DWatch,
    guard: CtrlDGuard,
    seen: Seen,
    now: Instant,
) -> (DWatch, CtrlDGuard, Option<CtrlDOutcome>) {
    match seen {
        Seen::DPress { ctrl_d, closable } => {
            let after = DWatch {
                last: DKey::Down,
                ..watch
            };
            if !ctrl_d {
                return (after, guard, None);
            }
            let (outcome, guard) = ctrl_d_press(closable, watch, guard, now);
            (after, guard, Some(outcome))
        }
        Seen::DRelease => (
            DWatch {
                last: DKey::Up,
                ..watch
            },
            guard,
            None,
        ),
        Seen::FocusEnter => (DWatch::new(now), guard, None),
        Seen::FocusLeave => (
            DWatch {
                last: DKey::Unknown,
                ..watch
            },
            guard,
            None,
        ),
    }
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
    /// The Welcome placeholder: no session, closes like its close button.
    Welcome,
}

/// Whether Ctrl+D closes `tab`: it does unless something runs in it.
const fn closes_on_ctrl_d(tab: CtrlDTab) -> bool {
    match tab {
        CtrlDTab::Session {
            disconnected,
            child_running,
        } => disconnected && !child_running,
        CtrlDTab::FailureTab | CtrlDTab::Welcome => true,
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
/// [`closes_on_ctrl_d`]), given what the controller knew before it, and
/// returns the guard after it. Every press, passed on or not, holds the guard
/// again: its key repeat must not close the next tab either.
fn ctrl_d_press(
    closable: bool,
    before: DWatch,
    guard: CtrlDGuard,
    now: Instant,
) -> (CtrlDOutcome, CtrlDGuard) {
    let fresh = match before.last {
        DKey::Up => true,
        DKey::Down => false,
        DKey::Unknown => guard.settled(before.since, now),
    };
    let outcome = if !closable {
        CtrlDOutcome::Pass
    } else if fresh {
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
    Welcome,
}

/// The notebook state a Ctrl+D controller reads, shared with the notebook.
#[derive(Clone)]
struct CtrlDContext {
    guard: Rc<Cell<CtrlDGuard>>,
    disconnected: Rc<RefCell<HashSet<Uuid>>>,
    child_pids: Rc<RefCell<HashMap<Uuid, i32>>>,
    split_pane_focuser: Rc<RefCell<Option<Rc<dyn Fn(Uuid) -> bool>>>>,
    tab_view: glib::WeakRef<adw::TabView>,
}

impl CtrlDContext {
    fn closes(&self, shown: ShownTab) -> bool {
        closes_on_ctrl_d(match shown {
            ShownTab::Session(session_id) => CtrlDTab::Session {
                disconnected: self.disconnected.borrow().contains(&session_id),
                child_running: self.child_pids.borrow().contains_key(&session_id),
            },
            ShownTab::FailureTab => CtrlDTab::FailureTab,
            ShownTab::Welcome => CtrlDTab::Welcome,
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

/// The Welcome page of `tab_view`, if one is shown.
fn find_welcome_page(tab_view: &adw::TabView) -> Option<adw::TabPage> {
    (0..tab_view.n_pages())
        .map(|position| tab_view.nth_page(position))
        .find(|page| TabPageContainer::is_welcome(&page.child()))
}

/// Closes the Welcome page the way its close button does, then puts the
/// keyboard focus on the Welcome page that takes its place, so the focus is not
/// lost with the destroyed widget and a further Ctrl+D still reaches it.
fn close_welcome_page(context: &CtrlDContext) {
    let Some(tab_view) = context.tab_view.upgrade() else {
        return;
    };
    let Some(page) = find_welcome_page(&tab_view) else {
        return;
    };
    tab_view.close_page(&page);
    let tab_view = tab_view.downgrade();
    glib::idle_add_local_once(move || {
        let Some(tab_view) = tab_view.upgrade() else {
            return;
        };
        // None when the Welcome tab is turned off or a session took its place.
        let Some(page) = find_welcome_page(&tab_view) else {
            return;
        };
        tab_view.set_selected_page(&page);
        let child = page.child();
        if !child.grab_focus() {
            child.child_focus(gtk4::DirectionType::TabForward);
        }
    });
}

/// Gives `widget` the Ctrl+D close for the tab `resolve` names at the time
/// of the press, unless it already has it.
///
/// Capture phase, so the key is taken before VTE, a remote desktop or a web
/// view sees it; it is stopped only when it closes the tab or is held. Every
/// D press and release is followed, live session or not ([`see`]).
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

    let watch = Rc::new(Cell::new(DWatch::new(Instant::now())));
    let pressed = context.clone();
    let target = widget.downgrade();
    let pressed_watch = Rc::clone(&watch);
    controller.connect_key_pressed(move |_, keyval, keycode, modifiers| {
        let keyval = crate::utils::latin_keyval(keyval, keycode);
        if keyval.to_lower() != gtk4::gdk::Key::d {
            return glib::Propagation::Proceed;
        }
        let ctrl_d = is_ctrl_d(keyval, modifiers);
        let shown = if ctrl_d { resolve() } else { None };
        let closable = shown.is_some_and(|shown| pressed.closes(shown));
        let before = pressed_watch.get();
        let (after, guard, outcome) = see(
            before,
            pressed.guard.get(),
            Seen::DPress { ctrl_d, closable },
            Instant::now(),
        );
        pressed_watch.set(after);
        pressed.guard.set(guard);
        let Some(outcome) = outcome else {
            return glib::Propagation::Proceed;
        };
        tracing::debug!(?shown, before = ?before.last, ?outcome, "Ctrl+D on a tab");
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
                        ShownTab::FailureTab | ShownTab::Welcome => None,
                    };
                    tracing::info!(?session_id, "close requested with Ctrl+D");
                    if shown == ShownTab::Welcome {
                        // The same path as the tab's close button, which makes
                        // a new Welcome tab when it was the last one. `win.close-tab`
                        // would close the window instead.
                        close_welcome_page(&context);
                        return;
                    }
                    close_where_shown(&widget, session_id, &context.split_pane_focuser);
                });
                glib::Propagation::Stop
            }
        }
    });

    let released = Rc::clone(&context.guard);
    let released_watch = Rc::clone(&watch);
    controller.connect_key_released(move |_, keyval, keycode, _| {
        if crate::utils::latin_keyval(keyval, keycode).to_lower() == gtk4::gdk::Key::d {
            step(&released_watch, &released, Seen::DRelease);
        }
    });
    widget.add_controller(controller);
    // Leaving covers the window losing the focus too (GTK sends it as a focus
    // crossing), so a D let go in another application is not taken as held.
    let focus = gtk4::EventControllerFocus::new();
    let entered = (Rc::clone(&watch), Rc::clone(&context.guard));
    focus.connect_enter(move |_| step(&entered.0, &entered.1, Seen::FocusEnter));
    let left = Rc::clone(&context.guard);
    focus.connect_leave(move |_| step(&watch, &left, Seen::FocusLeave));
    widget.add_controller(focus);
}

/// Applies an event that decides nothing to a controller's state.
fn step(watch: &Cell<DWatch>, guard: &Cell<CtrlDGuard>, seen: Seen) {
    let (after, _, _) = see(watch.get(), guard.get(), seen, Instant::now());
    watch.set(after);
}

impl TerminalNotebook {
    fn ctrl_d_context(&self) -> CtrlDContext {
        CtrlDContext {
            guard: Rc::clone(&self.ctrl_d_guard),
            disconnected: Rc::clone(&self.disconnected_sessions),
            child_pids: Rc::clone(&self.vte_child_pids),
            split_pane_focuser: Rc::clone(&self.split_pane_focuser),
            tab_view: self.tab_view.downgrade(),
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
                if TabPageContainer::is_welcome(&page.child()) {
                    return Some(ShownTab::Welcome);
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

impl TerminalNotebook {
    /// Gives the Welcome page's content the Ctrl+D close, for when the focus
    /// is in the page and not on the tab bar. The page is made again each time
    /// the last tab closes, so it is followed as it is attached.
    pub(super) fn attach_welcome_ctrl_d(&self) {
        let attach = |context: CtrlDContext, page: &adw::TabPage| {
            let child = page.child();
            if TabPageContainer::is_welcome(&child) {
                install_ctrl_d_close(&child, context, || Some(ShownTab::Welcome));
            }
        };
        for position in 0..self.tab_view.n_pages() {
            attach(self.ctrl_d_context(), &self.tab_view.nth_page(position));
        }
        let context = self.ctrl_d_context();
        self.tab_view.connect_page_attached(move |_, page, _| {
            attach(context.clone(), page);
        });
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use gtk4::gdk;

    use super::{
        CTRL_D_SETTLE, CtrlDGuard, CtrlDOutcome as Outcome, CtrlDTab, DKey, DWatch, Seen,
        closes_on_ctrl_d, ctrl_d_press, is_ctrl_d, see,
    };

    fn ms(millis: u64) -> Duration {
        Duration::from_millis(millis)
    }

    #[test]
    fn welcome_tab_closes_on_ctrl_d() {
        assert!(closes_on_ctrl_d(CtrlDTab::Welcome));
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

    // A press of Ctrl+D on a closable (or not) tab, as the controller sees it.
    fn ctrl_d(closable: bool) -> Seen {
        Seen::DPress {
            ctrl_d: true,
            closable,
        }
    }

    // Feeds `events` (each at its offset from `t0`) to a controller installed
    // at `t0` and returns the outcome of every Ctrl+D press among them.
    fn run(t0: Instant, guard: CtrlDGuard, events: &[(u64, Seen)]) -> Vec<Outcome> {
        let mut watch = DWatch::new(t0);
        let mut guard = guard;
        let mut outcomes = Vec::new();
        for &(at, seen) in events {
            let (after, next, outcome) = see(watch, guard, seen, t0 + ms(at));
            watch = after;
            guard = next;
            outcomes.extend(outcome);
        }
        outcomes
    }

    // A running tab gets the key whatever was seen before.
    #[test]
    fn a_running_tab_always_gets_the_key() {
        let t0 = Instant::now();
        for last in [DKey::Unknown, DKey::Down, DKey::Up] {
            let watch = DWatch { last, since: t0 };
            let (outcome, _) = ctrl_d_press(false, watch, CtrlDGuard::held(t0), t0 + ms(10));
            assert_eq!(outcome, Outcome::Pass);
        }
    }

    // The maintainer's log: Ctrl+D ends the shell, D is let go, and a second
    // tap 340 ms after the banner appeared closes the tab at once, though the
    // fallback would still hold.
    #[test]
    fn a_fresh_tap_shortly_after_the_banner_closes() {
        let t0 = Instant::now();
        let outcomes = run(
            t0,
            CtrlDGuard::held(t0),
            &[
                (5_000, ctrl_d(false)),
                (5_090, Seen::DRelease),
                (5_340, ctrl_d(true)),
            ],
        );
        assert_eq!(outcomes, [Outcome::Pass, Outcome::Close]);
    }

    // `exit` and Enter, with no D in them: a quick Ctrl+D after the shell
    // ended closes the tab, since the controller has watched the keys far
    // longer than a held D takes to repeat.
    #[test]
    fn a_quick_ctrl_d_after_exit_closes() {
        let t0 = Instant::now();
        let outcomes = run(t0, CtrlDGuard::held(t0), &[(5_300, ctrl_d(true))]);
        assert_eq!(outcomes, [Outcome::Close]);
    }

    // A plain `d` typed into the shell counts: pressed and not let go, the
    // Ctrl+D that follows is that key repeating; let go, it is fresh.
    #[test]
    fn every_d_press_and_release_is_followed() {
        let t0 = Instant::now();
        let plain_d = Seen::DPress {
            ctrl_d: false,
            closable: true,
        };
        let outcomes = run(
            t0,
            CtrlDGuard::held(t0),
            &[(2_000, plain_d), (2_400, ctrl_d(true))],
        );
        assert_eq!(outcomes, [Outcome::Hold]);
        let outcomes = run(
            t0,
            CtrlDGuard::held(t0),
            &[
                (100, plain_d),
                (2_000, Seen::DRelease),
                (2_010, ctrl_d(true)),
            ],
        );
        assert_eq!(outcomes, [Outcome::Close]);
    }

    // A Ctrl+D held through the shell's exit repeats (500 ms delay, then about
    // every 33 ms) with no release in between: every repeat stays held, however
    // long it goes on, and only a press after the release closes.
    #[test]
    fn a_repeat_without_release_stays_held() {
        let t0 = Instant::now();
        let mut events = vec![(1_000, ctrl_d(false))];
        let mut at = 1_500;
        while at < 6_000 {
            events.push((at, ctrl_d(true)));
            at += 33;
        }
        let repeats = events.len() - 1;
        events.push((at, Seen::DRelease));
        events.push((at + 200, ctrl_d(true)));
        let outcomes = run(t0, CtrlDGuard::held(t0), &events);
        assert_eq!(outcomes[0], Outcome::Pass);
        assert!(outcomes[1..=repeats].iter().all(|o| *o == Outcome::Hold));
        assert_eq!(outcomes.last(), Some(&Outcome::Close));
    }

    // The focus leaving forgets D; coming back, with no D event known, the
    // first Ctrl+D closes only 700 ms after the focus came in.
    #[test]
    fn the_fallback_settles_700_ms_after_the_focus_came_in() {
        let t0 = Instant::now();
        let guard = CtrlDGuard::held(t0);
        assert_eq!(CTRL_D_SETTLE, ms(700));
        let away = |back_at: u64, press_at: u64| {
            run(
                t0,
                guard,
                &[
                    (1_000, ctrl_d(false)),
                    (1_100, Seen::FocusLeave),
                    (back_at, Seen::FocusEnter),
                    (press_at, ctrl_d(true)),
                ],
            )
        };
        assert_eq!(away(3_000, 3_699), [Outcome::Pass, Outcome::Hold]);
        assert_eq!(away(3_000, 3_700), [Outcome::Pass, Outcome::Close]);
        // Leaving alone forgets the press: no release seen, but no repeat
        // either since the focus came back long ago.
        assert_eq!(away(1_200, 5_000), [Outcome::Pass, Outcome::Close]);
    }

    // The last Ctrl+D press counts for the fallback too.
    #[test]
    fn the_fallback_settles_700_ms_after_the_last_ctrl_d() {
        let t0 = Instant::now();
        let guard = CtrlDGuard::held(t0 + ms(5_000));
        assert_eq!(run(t0, guard, &[(5_699, ctrl_d(true))]), [Outcome::Hold]);
        assert_eq!(run(t0, guard, &[(5_700, ctrl_d(true))]), [Outcome::Close]);
    }

    // A Ctrl+D held down after it closed tab A repeats into tab B, whose
    // controller just got the focus: held, and B then knows D is down.
    #[test]
    fn closing_holds_the_next_tab_against_the_repeat() {
        let t0 = Instant::now();
        let (outcome, guard) = ctrl_d_press(
            true,
            DWatch {
                last: DKey::Up,
                since: t0,
            },
            CtrlDGuard::held(t0),
            t0 + ms(800),
        );
        assert_eq!(outcome, Outcome::Close);
        let outcomes = run(
            t0,
            guard,
            &[
                (810, Seen::FocusEnter),
                (1_300, ctrl_d(true)),
                (1_333, ctrl_d(true)),
                (2_500, ctrl_d(true)),
            ],
        );
        assert_eq!(outcomes, [Outcome::Hold, Outcome::Hold, Outcome::Hold]);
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

    // The Welcome page is rebuilt each time the last tab closes; each one must
    // get the Ctrl+D controller, or the key is lost while focus is in the page.
    #[test]
    #[ignore = "initialises GTK: needs a display and its own process; run with xvfb-run -a scripts/run-ignored-gui-tests.sh"]
    fn every_welcome_page_gets_the_ctrl_d_controller() {
        use gtk4::prelude::*;
        use libadwaita as adw;

        use crate::terminal::{TabPageContainer, TerminalNotebook};

        if adw::init().is_err() {
            return;
        }
        let has_controller = |widget: &gtk4::Widget| {
            let list = widget.observe_controllers();
            (0..list.n_items())
                .filter_map(|n| list.item(n).and_downcast::<gtk4::EventController>())
                .any(|c| c.name().as_deref() == Some(super::CTRL_D_CLOSE))
        };
        let notebook = TerminalNotebook::new(true);
        let tab_view = &notebook.tab_view;
        let first = tab_view.nth_page(0).child();
        assert!(TabPageContainer::is_welcome(&first));
        assert!(has_controller(&first), "startup Welcome page");

        tab_view.close_page(&tab_view.nth_page(0));
        TerminalNotebook::append_welcome_page(tab_view);
        let again = tab_view.nth_page(tab_view.n_pages() - 1).child();
        assert!(TabPageContainer::is_welcome(&again));
        assert!(has_controller(&again), "re-created Welcome page");
    }
}
