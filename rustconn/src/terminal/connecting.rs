//! The "Connecting to …" card over a terminal session that has printed nothing.
//!
//! One card per connection tab, made with the tab. Its output observer and its
//! child-exit handler are registered once there, because both survive an
//! in-place reconnect: registering them per spawn would stack a second pair on
//! every Reconnect. A spawn only re-arms the card.

use std::rc::Rc;

use gtk4::prelude::*;
use uuid::Uuid;
use vte4::Terminal;
use vte4::prelude::*;

use super::{LOCAL_SHELL_PROTOCOL, TerminalNotebook};
use crate::connecting_overlay::ConnectingOverlay;

/// The protocol name of a serial console tab.
const SERIAL_PROTOCOL: &str = "serial";

/// Whether text VTE commits is the user's own input (pure).
///
/// `commit` also carries the replies VTE makes to terminal queries and mouse
/// reports, which all start with ESC and only exist because the client printed
/// something. A typed key, an Enter or a paste does not start with ESC, and
/// that is what proves a session is up and waiting for the user.
fn is_user_input(committed: &str) -> bool {
    !committed.is_empty() && !committed.starts_with('\u{1b}')
}

impl TerminalNotebook {
    /// Gives a new connection tab its card and arms it.
    ///
    /// Armed with the tab, which the launchers create right before they spawn:
    /// the card covers the wait for the client's first output. The waits that
    /// come earlier (a vault secret, a password dialog, the port check) happen
    /// before the tab exists, so it is not shown for them. A local shell is not
    /// a connection and gets none. A serial console gets none either: opening a
    /// local port has no connect phase to wait for, and a quiet line is not a
    /// connection in progress, so the session counts as established at once and
    /// a failed open ends it through the spawn-failure path.
    pub(super) fn add_connecting_card(
        &self,
        session_id: Uuid,
        protocol: &str,
        title: &str,
        terminal: &Terminal,
        overlay: &gtk4::Overlay,
    ) {
        if protocol == LOCAL_SHELL_PROTOCOL {
            return;
        }
        if protocol == SERIAL_PROTOCOL {
            super::established::mark_in(
                &self.established_sessions,
                &self.disconnected_sessions,
                session_id,
            );
            return;
        }
        let card = ConnectingOverlay::new();
        card.place_in(overlay);
        card.arm(title);

        // The first printable output of the client, the connect banner excluded
        // (that is fed to the terminal directly, not through the PTY relay): a
        // password or host-key prompt is output, so it never sits under the card.
        let on_output = Rc::downgrade(&card);
        let established = Rc::clone(&self.established_sessions);
        let disconnected = Rc::clone(&self.disconnected_sessions);
        self.add_output_observer(session_id, move |chunk| {
            if let Some(card) = on_output.upgrade()
                && card.is_armed()
                && rustconn_core::session::has_printable_text(chunk)
            {
                card.dismiss();
                // The same moment is the first sign of life for issue #505.
                // Only this branch marks it: the exit and spawn-failure
                // dismisses below end the card without a connection.
                super::established::mark_in(&established, &disconnected, session_id);
            }
        });

        // A client that exits without a word leaves nothing to wait for.
        let on_exit = Rc::downgrade(&card);
        terminal.connect_child_exited(move |_, _| {
            if let Some(card) = on_exit.upgrade() {
                card.dismiss();
            }
        });

        // A session that is up but silent (a Telnet device or a shell that
        // prints nothing until a key is pressed) shows the card for as long as
        // it stays quiet. The first key the user types ends it. This only ends
        // the card: a key is not a sign that the other side answered, so it
        // does not mark the session established (issue #505).
        let on_input = Rc::downgrade(&card);
        terminal.connect_commit(move |_, text, _| {
            if is_user_input(text)
                && let Some(card) = on_input.upgrade()
                && card.is_armed()
            {
                card.dismiss();
            }
        });

        self.connecting_cards.borrow_mut().insert(session_id, card);
    }

    /// A new child is about to start on the session's terminal: show the card
    /// again, as the first connect did. Registers nothing.
    pub(super) fn rearm_connecting(&self, session_id: Uuid) {
        let Some(card) = self.connecting_cards.borrow().get(&session_id).cloned() else {
            // A serial console has no card; a reconnect is established again
            // as soon as the port is open.
            let is_serial = self
                .session_info
                .borrow()
                .get(&session_id)
                .is_some_and(|info| info.protocol == SERIAL_PROTOCOL);
            if is_serial {
                super::established::mark_in(
                    &self.established_sessions,
                    &self.disconnected_sessions,
                    session_id,
                );
            }
            return;
        };
        let name = self
            .session_info
            .borrow()
            .get(&session_id)
            .map(|info| info.name.clone())
            .unwrap_or_default();
        // A new attempt: connecting again until it prints something. Cleared
        // before the card is armed, so the tab's spinner follows the card.
        self.clear_session_established(session_id);
        card.arm(&name);
    }

    /// The attempt ended without output (a spawn that failed).
    pub(super) fn dismiss_connecting(&self, session_id: Uuid) {
        if let Some(card) = self.connecting_cards.borrow().get(&session_id) {
            card.dismiss();
        }
    }

    /// Moves a session's card onto the overlay around its terminal now.
    ///
    /// Runs when the terminal is mapped: moving a session between a tab, a split
    /// pane and a window builds a new overlay around its terminal and the old
    /// one, with the card, stays behind (as the reconnect banner does).
    pub fn rehome_connecting_card(&self, session_id: Uuid) {
        let Some(card) = self.connecting_cards.borrow().get(&session_id).cloned() else {
            return;
        };
        let Some(terminal) = self.terminals.borrow().get(&session_id).cloned() else {
            return;
        };
        if let Some(overlay) = terminal
            .ancestor(gtk4::Overlay::static_type())
            .and_then(|widget| widget.downcast::<gtk4::Overlay>().ok())
        {
            card.place_in(&overlay);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_text_is_user_input_and_terminal_replies_are_not() {
        assert!(is_user_input("a"));
        assert!(is_user_input("\r"));
        assert!(is_user_input("pasted text"));
        assert!(!is_user_input(""));
        assert!(!is_user_input("\u{1b}[?1;2c"), "a device-attributes reply");
        assert!(!is_user_input("\u{1b}[<0;5;5M"), "a mouse report");
    }

    /// A reconnect re-arms the card and adds nothing: one output observer per
    /// session however many times it spawns, and the first printable output
    /// dismisses the card.
    ///
    /// One notebook per process: a second `adw::TabView` in a run crashes GTK.
    #[test]
    #[ignore = "initialises GTK: needs a display and its own process; run with xvfb-run -a scripts/run-ignored-gui-tests.sh"]
    fn a_reconnect_rearms_the_card_without_a_second_observer() {
        if gtk4::init().is_err() || libadwaita::init().is_err() {
            return;
        }
        let notebook = TerminalNotebook::new(false);
        let settings = rustconn_core::config::TerminalSettings::default();
        let session_id = notebook.create_terminal_tab_with_settings(
            Uuid::from_u128(7),
            "ssh host",
            "ssh",
            None,
            &settings,
            None,
            &[],
        );
        let observers = |notebook: &TerminalNotebook| {
            notebook
                .output_observers
                .borrow()
                .get(&session_id)
                .map_or(0, Vec::len)
        };
        let card = notebook
            .connecting_cards
            .borrow()
            .get(&session_id)
            .cloned()
            .expect("a connection tab has a card");
        assert!(card.is_armed(), "armed with the tab, before any spawn");
        assert_eq!(observers(&notebook), 1);

        // Output that is only escape sequences keeps the card.
        let feed = |notebook: &TerminalNotebook, bytes: &[u8]| {
            let handlers = notebook
                .output_observers
                .borrow()
                .get(&session_id)
                .cloned()
                .unwrap_or_default();
            for handler in handlers {
                handler(bytes);
            }
        };
        feed(&notebook, b"\x1b[2J");
        assert!(card.is_armed());
        feed(&notebook, b"Password: ");
        assert!(!card.is_armed(), "a prompt dismisses the card");

        // Reconnect twice: armed again, still one observer.
        notebook.rearm_connecting(session_id);
        notebook.rearm_connecting(session_id);
        assert!(card.is_armed());
        assert_eq!(observers(&notebook), 1, "no observer per spawn");
        feed(&notebook, b"login: ");
        assert!(!card.is_armed());

        notebook.rearm_connecting(session_id);
        notebook.dismiss_connecting(session_id);
        assert!(!card.is_armed(), "a failed spawn dismisses it");
    }

    /// The tab spins while its attempt runs and stops with it (issue #512), and
    /// the first printable output also marks the session established (#505).
    ///
    /// One notebook per process, so this is its own test.
    #[test]
    #[ignore = "initialises GTK: needs a display and its own process; run with xvfb-run -a scripts/run-ignored-gui-tests.sh"]
    fn the_tab_spins_while_the_attempt_runs() {
        if gtk4::init().is_err() || libadwaita::init().is_err() {
            return;
        }
        let notebook = TerminalNotebook::new(false);
        let settings = rustconn_core::config::TerminalSettings::default();
        let session_id = notebook.create_terminal_tab_with_settings(
            Uuid::from_u128(8),
            "ssh host",
            "ssh",
            None,
            &settings,
            None,
            &[],
        );
        let page = notebook
            .sessions
            .borrow()
            .get(&session_id)
            .cloned()
            .expect("the tab has a page");
        assert!(page.is_loading(), "spinning while the attempt runs");
        assert!(!notebook.is_session_established(session_id));

        let feed = |bytes: &[u8]| {
            let handlers = notebook
                .output_observers
                .borrow()
                .get(&session_id)
                .cloned()
                .unwrap_or_default();
            for handler in handlers {
                handler(bytes);
            }
        };
        feed(b"\x1b[2J");
        assert!(page.is_loading(), "escape sequences are not a sign of life");
        feed(b"Password: ");
        assert!(!page.is_loading(), "a prompt ends the attempt");
        assert!(notebook.is_session_established(session_id));

        notebook.rearm_connecting(session_id);
        assert!(page.is_loading(), "a reconnect spins again");
        assert!(!notebook.is_session_established(session_id));

        notebook.dismiss_connecting(session_id);
        assert!(!page.is_loading(), "a failed spawn stops the spinner");

        notebook.rearm_connecting(session_id);
        notebook.mark_tab_disconnected(session_id);
        assert!(!page.is_loading(), "a dead session does not spin");
    }
}
