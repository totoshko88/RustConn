//! A connection editor built ahead of time, while the app is idle.
//!
//! Building the editor creates every tab and every protocol's page — several
//! thousand widgets — and takes 75–100 ms on the GTK thread of an M1 Pro, all
//! of it between the click on **Edit** (or **New Connection**) and the first
//! frame of the dialog. [`take`] hands out an editor built earlier instead, and
//! [`schedule`] builds the next one at idle priority a moment later, so that
//! cost is paid while nobody is waiting for it.
//!
//! A spare is a dialog that has never been presented or populated: the same
//! object `ConnectionDialog::new` would return at the click, except that it is
//! built without a parent window. [`take`] gives it the caller's, which is the
//! window it is presented over: without one, `adw::Dialog::present` opens it
//! in a window of its own, which on macOS did not show at all.
//!
//! The next spare is built after the dialog handed out is closed, not while it
//! is open, so the build never lands while someone is typing in the editor.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gtk4::glib;
use libadwaita::prelude::AdwDialogExt;

use super::ConnectionDialog;
use crate::state::SharedAppState;

/// How long after the main window is shown the first spare is built, so it is
/// not built in the frames that show the window.
const STARTUP_DELAY: Duration = Duration::from_secs(2);

/// How long after an editor is closed the next spare is built: just past the
/// close animation, so the build does not stutter it, and soon enough to be
/// ready for an editor reopened right away — with a two-second wait, Edit
/// clicked again within those two seconds still built the editor on the click.
const AFTER_CLOSE_DELAY: Duration = Duration::from_millis(400);

thread_local! {
    static SPARE: RefCell<Option<(SharedAppState, ConnectionDialog)>> = const { RefCell::new(None) };
    static SCHEDULED: Cell<bool> = const { Cell::new(false) };
}

/// An unused connection editor for `state`: the spare if one is ready,
/// otherwise a new one. The next spare is scheduled when it is closed.
#[must_use]
pub fn take(parent: Option<&gtk4::Window>, state: &SharedAppState) -> ConnectionDialog {
    let spare = SPARE.with(|slot| {
        let mut slot = slot.borrow_mut();
        match slot.take() {
            Some((owner, dialog)) if Rc::ptr_eq(&owner, state) => Some(dialog),
            other => {
                *slot = other;
                None
            }
        }
    });
    let dialog = match spare {
        Some(mut dialog) => {
            dialog.set_parent(parent);
            dialog
        }
        None => ConnectionDialog::new(parent, state.clone()),
    };
    let weak_state = Rc::downgrade(state);
    dialog.dialog().connect_closed(move |_| {
        if let Some(state) = weak_state.upgrade() {
            schedule_after(&state, AFTER_CLOSE_DELAY);
        }
    });
    dialog
}

/// Builds a spare editor for `state` when the main loop is idle, unless one
/// is ready or already on its way.
pub fn schedule(state: &SharedAppState) {
    schedule_after(state, STARTUP_DELAY);
}

fn schedule_after(state: &SharedAppState, delay: Duration) {
    if SCHEDULED.get() || SPARE.with(|slot| slot.borrow().is_some()) {
        return;
    }
    SCHEDULED.set(true);
    let state = Rc::downgrade(state);
    glib::timeout_add_local_once(delay, move || {
        glib::idle_add_local_full(glib::Priority::LOW, move || {
            SCHEDULED.set(false);
            if let Some(state) = state.upgrade() {
                let dialog = ConnectionDialog::new(None, state.clone());
                SPARE.with(|slot| *slot.borrow_mut() = Some((state, dialog)));
            }
            glib::ControlFlow::Break
        });
    });
}
