//! Translates the scroll wheel into PageUp/PageDown key presses on
//! full-screen programs.
//!
//! A full-screen agent (Claude Code over SSH to a Windows host, issue #525)
//! asks for mouse tracking with DECSET 1002/1006, and that request does reach
//! the terminal. With **Apps cannot capture the mouse** on, the filter in
//! [`super::mouse_capture`] removes it, so VTE never learns the program wants
//! the mouse and its alternate scroll (DECSET 1007, on by default) turns the
//! wheel into Up/Down arrows. The program's interface does not scroll with
//! arrows (it scrolls on PageUp/PageDown; its own hint says so).
//!
//! [`setup_wheel_paging`] attaches a capture-phase scroll controller that
//! intercepts the wheel on such views and feeds PageUp/PageDown key presses
//! to the program instead, so the wheel scrolls its interface. It stays out
//! of the way for programs that actually captured the mouse (tmux with
//! `mouse on`, clickable TUIs), and it pages only what the program itself
//! made full-screen, and only while the view really has no scrollback
//! ([`has_no_scrollback`]): [`note_app_state`] records the tracking and
//! alternate-screen state the [`super::mouse_capture::MouseCaptureFilter`]
//! parses from the stream — DECSET 1000/1002/1003 and DECSET 1049/1047 — and
//! [`app_tracking_mouse`] and [`on_alt_screen`] read it back.
//!
//! Smooth scrolling (touchpads) delivers many small deltas: an accumulator
//! per terminal converts them into whole page keys, so a light touch sends
//! exactly one key and a fast flick sends several.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk4::glib::WeakRef;
use gtk4::prelude::*;
use vte4::Terminal;
use vte4::prelude::*;

/// The per-terminal state the wheel paging gates on, as the output filter
/// observes it.
#[derive(Clone, Copy, Default)]
pub(crate) struct AppState {
    /// The program has mouse tracking on right now (a DECSET
    /// 1000/1002/1003 `h` was seen and no matching `l` since): it owns the
    /// mouse, and the wheel is its input.
    tracking: bool,
    /// The program is on the alternate screen right now (a DECSET
    /// 1049/1047 `h` was seen and no matching `l` since): it has gone
    /// full-screen, and there is no local scrollback to scroll.
    alt_screen: bool,
}

thread_local! {
    /// Whether the wheel is translated into PageUp/PageDown on full-screen
    /// programs. Mirrors `TerminalSettings::wheel_pages_on_alt_screen`; read
    /// per event, so a Preferences change applies to sessions that are
    /// already open.
    static ENABLED: Cell<bool> = const { Cell::new(false) };

    /// Per-terminal state, keyed by the terminal because several tabs share
    /// the UI thread.
    static APP_STATE: RefCell<Vec<(WeakRef<Terminal>, Rc<Cell<AppState>>)>> =
        const { RefCell::new(Vec::new()) };
}

/// Records whether the wheel is translated into PageUp/PageDown on
/// full-screen programs.
pub fn set_enabled(enabled: bool) {
    ENABLED.with(|flag| flag.set(enabled));
}

/// Whether the wheel is translated into PageUp/PageDown on full-screen
/// programs. The output filter reads it too: it walks the stream for the
/// program's state only while this or the strip switch is on.
pub(crate) fn enabled() -> bool {
    ENABLED.with(Cell::get)
}

/// Records the program's mouse-tracking and alternate-screen state for this
/// terminal.
///
/// Called by the output filter with what its latest pass left: both states
/// are per terminal, because several tabs share the UI thread.
pub(crate) fn note_app_state(terminal: &Terminal, tracking: bool, alt_screen: bool) {
    APP_STATE.with(|list| {
        let mut list = list.borrow_mut();
        if let Some((_, cell)) = list
            .iter()
            .find(|(weak, _)| weak.upgrade().as_ref() == Some(terminal))
        {
            cell.set(AppState {
                tracking,
                alt_screen,
            });
            return;
        }
        list.push((
            terminal.downgrade(),
            Rc::new(Cell::new(AppState {
                tracking,
                alt_screen,
            })),
        ));
        // Entries for dead terminals are dropped by the readers below.
    });
}

/// The state recorded for this terminal, if any.
fn app_state(terminal: &Terminal) -> Option<AppState> {
    APP_STATE.with(|list| {
        list.borrow_mut()
            .retain(|(weak, _)| weak.upgrade().is_some());
        list.borrow()
            .iter()
            .find(|(weak, _)| weak.upgrade().as_ref() == Some(terminal))
            .map(|(_, cell)| cell.get())
    })
}

/// Whether this terminal's program has mouse tracking on right now.
///
/// False when the terminal is unknown: the program has not shown its hand
/// either way, and paging applies on the alternate screen.
pub(crate) fn app_tracking_mouse(terminal: &Terminal) -> bool {
    app_state(terminal).is_some_and(|state| state.tracking)
}

/// Whether this terminal's program is on the alternate screen right now.
///
/// Read from the program's own DECSET 1049/1047, not from the scrollbar: a
/// comparison of the adjustment with the page size also holds on the normal
/// screen before anything has scrolled, and would page a plain shell. False
/// when nothing has been seen yet — the program has not gone full-screen,
/// so the wheel keeps the terminal's own handling.
pub(crate) fn on_alt_screen(terminal: &Terminal) -> bool {
    app_state(terminal).is_some_and(|state| state.alt_screen)
}

/// PageUp key sequence for the pty input stream.
const PAGE_UP: &str = "\x1b[5~";
/// PageDown key sequence for the pty input stream.
const PAGE_DOWN: &str = "\x1b[6~";

/// Whether a wheel event on this terminal is translated into PageUp/PageDown
/// right now: the setting is on, the view has no local scrollback to scroll
/// (the alternate screen), and the program has no mouse tracking live in VTE
/// to take the wheel itself. The wheel-forwarding handler asks the same
/// question and steps aside when the answer is yes.
pub(crate) fn should_page(terminal: &Terminal) -> bool {
    enabled()
        && on_alt_screen(terminal)
        && !app_tracking_mouse(terminal)
        && has_no_scrollback(terminal)
}

/// Whether the view has no scrollback to scroll: VTE's vertical adjustment
/// spans exactly one page. The alternate screen always reads like this
/// (pinned by `vte_contract_tests`). It is the second half of the gate, not
/// its detector: the program's `DECSET 1049/1047` says it went full-screen,
/// but a record the stream walk missed (a `1049l` inside a string the filter
/// does not parse, say) can outlive the screen while VTE is back on the
/// normal one with history in reach — where the wheel must scroll that
/// history, not send a shell PageUp. Without an adjustment the answer is no.
/// A full reset (`ESC c`) clears the record itself, in the filter.
fn has_no_scrollback(terminal: &Terminal) -> bool {
    terminal
        .vadjustment()
        .is_some_and(|adjustment| (adjustment.upper() - adjustment.page_size()).abs() < 0.5)
}

/// Translates the wheel into PageUp/PageDown key presses on full-screen
/// programs.
///
/// The controller runs in the capture phase (VTE's own scroll handling would
/// otherwise consume the event) and checks the gates per event, so a
/// Preferences change applies to sessions that are already open.
pub(crate) fn setup_wheel_paging(terminal: &Terminal) {
    let scroll = gtk4::EventControllerScroll::new(gtk4::EventControllerScrollFlags::VERTICAL);
    scroll.set_propagation_phase(gtk4::PropagationPhase::Capture);
    let term = terminal.clone();
    // Smooth scrolling (touchpads) delivers many small deltas: an
    // accumulator converts them into whole page keys, so a light touch sends
    // exactly one key and a fast flick sends several.
    let accumulator = Rc::new(Cell::new(0.0_f64));
    let accumulator_for_scroll = Rc::clone(&accumulator);
    scroll.connect_scroll(move |controller, _dx, dy| {
        // Ctrl is font zoom, Shift is the user's escape hatch to the
        // terminal's own scroll handling.
        let state = controller.current_event_state();
        if state
            .intersects(gtk4::gdk::ModifierType::CONTROL_MASK | gtk4::gdk::ModifierType::SHIFT_MASK)
        {
            return gtk4::glib::Propagation::Proceed;
        }
        // Page keys only make sense on the alternate screen: with scrollback
        // in the view, the wheel already scrolls it locally.
        if !should_page(&term) {
            return gtk4::glib::Propagation::Proceed;
        }
        // Accumulate so touchpad smooth scroll does not flood: whole steps
        // feed keys, the remainder carries over to the next event.
        let (keys, rest) = page_keys_for(dy, accumulator_for_scroll.get());
        accumulator_for_scroll.set(rest);
        for key in keys {
            term.feed_child(key.as_bytes());
        }
        // The event was consumed by the paging: VTE's own alternate scroll
        // must not also turn it into arrow keys.
        gtk4::glib::Propagation::Stop
    });
    super::config::add_controller_once(terminal, "rc-wheel-paging", scroll);
}

/// The PageUp/PageDown keys for one wheel step, given the scroll delta and
/// the accumulated remainder. Returns the keys to feed and the remainder to
/// carry over.
fn page_keys_for(delta: f64, acc: f64) -> (Vec<&'static str>, f64) {
    // A remainder left by the other direction would cancel the first step
    // of this one; start over when the direction flips.
    let acc = if acc * delta < 0.0 { 0.0 } else { acc };
    let total = delta + acc;
    let steps = total.trunc();
    let down = steps > 0.0;
    let mut keys = Vec::new();
    for _ in 0..(steps.abs() as usize) {
        keys.push(if down { PAGE_DOWN } else { PAGE_UP });
    }
    (keys, total - steps)
}

#[cfg(test)]
mod tests {
    use super::page_keys_for;

    /// 0.3 + 0.3 + 0.5 sends exactly one PageDown (the maintainer's example):
    /// smooth-scroll deltas accumulate into whole page keys.
    #[test]
    fn accumulated_smooth_scroll_sends_one_key_at_the_page_boundary() {
        let (keys, rest) = page_keys_for(0.3, 0.0);
        assert!(keys.is_empty());
        let (keys, rest) = page_keys_for(0.3, rest);
        assert!(keys.is_empty());
        let (keys, rest) = page_keys_for(0.5, rest);
        assert_eq!(keys, vec![super::PAGE_DOWN]);
        assert!((rest - 0.1).abs() < 1e-9);
    }

    /// Turning the wheel the other way does not first pay back the
    /// remainder of the previous direction.
    #[test]
    fn a_change_of_direction_drops_the_remainder() {
        let (keys, rest) = page_keys_for(0.8, 0.0);
        assert!(keys.is_empty());
        let (keys, rest) = page_keys_for(-0.3, rest);
        assert!(keys.is_empty());
        assert!((rest + 0.3).abs() < 1e-9);
    }

    /// A fast flick sends several page keys at once.
    #[test]
    fn a_large_delta_sends_multiple_page_keys() {
        let (keys, rest) = page_keys_for(-2.5, 0.0);
        assert_eq!(keys.len(), 2);
        assert!((rest + 0.5).abs() < 1e-9);
    }

    /// Wheel up maps to PageUp, wheel down to PageDown.
    #[test]
    fn directions_map_to_the_right_keys() {
        let (up, _) = page_keys_for(-1.0, 0.0);
        assert_eq!(up, vec![super::PAGE_UP]);
        let (down, _) = page_keys_for(1.0, 0.0);
        assert_eq!(down, vec![super::PAGE_DOWN]);
    }
}
