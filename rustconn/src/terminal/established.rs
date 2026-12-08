//! Which sessions have really connected.
//!
//! A tab exists from the moment a connection is started, so "has a tab and is
//! not disconnected" also holds while the attempt is still running. Closing
//! such a tab abandons an attempt; closing an established one ends a session,
//! and only that deserves a question. This set records the second case.
//!
//! The writers are the first sign of life of each protocol, none of them the
//! "Connecting to …" card: that card also ends on a failure, an exit and a
//! hand-off to an external window, none of which is a connection.
//!
//! - terminal: the first printable output (a password or host-key prompt is
//!   output, so it counts)
//! - RDP and VNC: the first frame that arrives, not the first frame drawn, so a
//!   viewer in a background tab (which never draws) is still established
//! - Web: the first committed page load

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use uuid::Uuid;

use super::TerminalNotebook;

/// The pure state behind [`TerminalNotebook::is_session_established`].
#[derive(Debug, Default)]
pub(super) struct EstablishedSessions {
    ids: HashSet<Uuid>,
}

impl EstablishedSessions {
    /// Records a first sign of life. A session already marked disconnected
    /// cannot become established by a late event of its previous run, so the
    /// caller passes `disconnected`. Returns `true` when the set changed.
    pub(super) fn mark(&mut self, id: Uuid, disconnected: bool) -> bool {
        !disconnected && self.ids.insert(id)
    }

    /// Forgets a session: a new attempt, a disconnect or a close.
    pub(super) fn clear(&mut self, id: Uuid) -> bool {
        self.ids.remove(&id)
    }

    pub(super) fn contains(&self, id: Uuid) -> bool {
        self.ids.contains(&id)
    }
}

impl TerminalNotebook {
    /// Marks a session as connected: its first sign of life arrived.
    ///
    /// Cheap and idempotent, since the RDP and VNC writers call it per frame.
    pub fn mark_session_established(&self, session_id: Uuid) {
        if mark_in(
            &self.established_sessions,
            &self.disconnected_sessions,
            session_id,
        ) {
            self.tab_loading_setter(session_id)(false);
        }
    }

    /// Sets or clears the native loading spinner on a session's tab page.
    ///
    /// Holds the session map weakly and looks the page up when called, so it
    /// is safe to hand to a viewer widget (the page owns the widget) and does
    /// nothing for a session whose tab is gone or parked.
    pub(super) fn tab_loading_setter(&self, session_id: Uuid) -> impl Fn(bool) + 'static {
        let sessions = Rc::downgrade(&self.sessions);
        move |loading| {
            let page = sessions
                .upgrade()
                .and_then(|sessions| sessions.try_borrow().ok()?.get(&session_id).cloned());
            if let Some(page) = page {
                page.set_loading(loading);
            }
        }
    }

    /// A callback that marks the session established, for a viewer widget's
    /// "first sign of life" hook. Holds the two sets, not the notebook, so it
    /// creates no reference cycle and works from `&self`.
    pub(super) fn established_marker(&self, session_id: Uuid) -> impl Fn() + 'static {
        let established = Rc::clone(&self.established_sessions);
        let disconnected = Rc::clone(&self.disconnected_sessions);
        let loading = self.tab_loading_setter(session_id);
        move || {
            if mark_in(&established, &disconnected, session_id) {
                loading(false);
            }
        }
    }

    /// Forgets that a session was connected (a new attempt, a disconnect).
    pub(super) fn clear_session_established(&self, session_id: Uuid) {
        self.established_sessions.borrow_mut().clear(session_id);
    }

    /// `true` once the session has connected and until it disconnects, is
    /// re-armed for a reconnect or closes.
    #[must_use]
    pub fn is_session_established(&self, session_id: Uuid) -> bool {
        self.established_sessions.borrow().contains(session_id)
    }
}

/// [`TerminalNotebook::mark_session_established`] for a caller that holds the
/// two sets instead of the notebook (an output observer). Returns `true` when
/// the session became established now.
pub(super) fn mark_in(
    established: &Rc<RefCell<EstablishedSessions>>,
    disconnected: &Rc<RefCell<HashSet<Uuid>>>,
    session_id: Uuid,
) -> bool {
    // The read comes first: a per-frame caller must not take a write borrow.
    if established.borrow().contains(session_id) {
        return false;
    }
    let is_disconnected = disconnected.borrow().contains(&session_id);
    established.borrow_mut().mark(session_id, is_disconnected)
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Uuid = Uuid::from_u128(1);
    const B: Uuid = Uuid::from_u128(2);

    #[test]
    fn a_new_session_is_connecting_not_established() {
        assert!(!EstablishedSessions::default().contains(A));
    }

    #[test]
    fn the_first_sign_of_life_establishes_once() {
        let mut set = EstablishedSessions::default();
        assert!(set.mark(A, false));
        assert!(!set.mark(A, false), "a second frame changes nothing");
        assert!(set.contains(A));
        assert!(!set.contains(B), "other sessions are untouched");
    }

    #[test]
    fn a_late_event_of_a_disconnected_session_does_not_establish_it() {
        let mut set = EstablishedSessions::default();
        assert!(!set.mark(A, true));
        assert!(!set.contains(A));
    }

    #[test]
    fn clearing_returns_the_session_to_connecting_and_it_can_connect_again() {
        let mut set = EstablishedSessions::default();
        set.mark(A, false);
        assert!(set.clear(A));
        assert!(!set.contains(A));
        assert!(!set.clear(A), "clearing twice is harmless");
        assert!(set.mark(A, false), "the reconnect establishes again");
    }

    #[test]
    fn mark_in_reads_the_disconnected_set() {
        let established = Rc::new(RefCell::new(EstablishedSessions::default()));
        let disconnected = Rc::new(RefCell::new(HashSet::new()));
        disconnected.borrow_mut().insert(A);
        assert!(!mark_in(&established, &disconnected, A));
        assert!(mark_in(&established, &disconnected, B));
        assert!(
            !mark_in(&established, &disconnected, B),
            "already established"
        );
        assert!(!established.borrow().contains(A));
        assert!(established.borrow().contains(B));
    }
}
