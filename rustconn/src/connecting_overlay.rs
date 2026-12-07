//! The "Connecting to …" card shown over a session until it has something to show.
//!
//! One widget for every protocol. Each viewer decides when its session shows a
//! real picture and calls [`ConnectingOverlay::dismiss`]. The card never stays
//! over something the user must answer: every viewer dismisses on its first
//! output, frame or committed page, and a prompt is output.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gtk4::prelude::*;
use gtk4::{Align, Box as GtkBox, Label, Orientation, glib};

use crate::i18n::i18n_f;

/// A session that shows something sooner never shows the card (no flicker).
const SHOW_DELAY: Duration = Duration::from_millis(150);

/// Where a viewer's connection attempt stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    not(any(feature = "vnc-embedded", feature = "rdp-embedded")),
    allow(dead_code, reason = "used by the RDP and VNC viewers' draw functions")
)]
pub(crate) enum Phase {
    /// Dialling, authenticating, or waiting for the first picture.
    Connecting,
    /// The viewer reports the session up.
    Connected,
    /// Disconnected or failed: whatever the viewer shows next is its own.
    Ended,
}

/// Whether the session shows something, so the card must go.
///
/// A failed or closed attempt always does. A connected session does once a frame
/// has been drawn, or at once when this viewer draws none itself (the session
/// was handed to an external window).
#[must_use]
#[cfg_attr(
    not(any(feature = "vnc-embedded", feature = "rdp-embedded")),
    allow(dead_code, reason = "used by the RDP and VNC viewers' draw functions")
)]
pub(crate) const fn picture_ready(phase: Phase, draws_frames: bool, has_frame: bool) -> bool {
    match phase {
        Phase::Connecting => false,
        Phase::Connected => !draws_frames || has_frame,
        Phase::Ended => true,
    }
}

/// What to show as the target of a Web connection: the address without its
/// scheme and path, `host[:port]`.
#[must_use]
#[cfg_attr(
    not(feature = "web-embedded"),
    allow(dead_code, reason = "used by the Web viewer, which needs WebKitGTK")
)]
pub(crate) fn url_target(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    // Credentials in the URL are not for display.
    authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host)
}

pub(crate) struct ConnectingOverlay {
    card: GtkBox,
    label: Label,
    /// The overlay the card sits on now
    host: RefCell<Option<glib::WeakRef<gtk4::Overlay>>>,
    show_timer: RefCell<Option<glib::SourceId>>,
    armed: Cell<bool>,
    /// Told whenever the attempt starts or ends, for the tab's own spinner.
    on_armed_changed: RefCell<Option<Box<dyn Fn(bool)>>>,
}

impl ConnectingOverlay {
    /// Adds the card, hidden, to `overlay`. Attach it before the toolbar
    /// revealer, so a revealed toolbar stays above it.
    pub(crate) fn attach(overlay: &gtk4::Overlay) -> Rc<Self> {
        let card = Self::new();
        card.place_in(overlay);
        card
    }

    /// A card with no overlay yet; [`place_in`](Self::place_in) gives it one.
    pub(crate) fn new() -> Rc<Self> {
        let label = Label::new(None);
        // A status role is a polite live region, as on the session toolbar.
        label.set_accessible_role(gtk4::AccessibleRole::Status);
        label.set_wrap(true);
        label.set_justify(gtk4::Justification::Center);
        let card = GtkBox::new(Orientation::Vertical, 12);
        card.add_css_class("connecting-card");
        card.set_halign(Align::Center);
        card.set_valign(Align::Center);
        // Input and focus stay with the session underneath (typing a password).
        card.set_can_target(false);
        card.set_focusable(false);
        card.set_visible(false);
        card.append(&crate::spinner::sized(32, 32));
        card.append(&label);
        Rc::new(Self {
            card,
            label,
            host: RefCell::default(),
            show_timer: RefCell::default(),
            armed: Cell::new(false),
            on_armed_changed: RefCell::default(),
        })
    }

    /// Puts the card on `overlay`, taking it off the one it was on. A terminal
    /// moved between a tab, a split pane and a window gets a new overlay around
    /// it, and the card has to follow.
    pub(crate) fn place_in(&self, overlay: &gtk4::Overlay) {
        let current = self.host.borrow().as_ref().and_then(glib::WeakRef::upgrade);
        if current.as_ref() == Some(overlay) {
            return;
        }
        if let Some(old) = current {
            old.remove_overlay(&self.card);
        }
        overlay.add_overlay(&self.card);
        *self.host.borrow_mut() = Some(overlay.downgrade());
    }

    /// A connection attempt starts. The card appears after a short delay unless
    /// [`dismiss`](Self::dismiss) comes first. `target` is what the user
    /// connects to. Arming a card that is already showing keeps it showing.
    pub(crate) fn arm(self: &Rc<Self>, target: &str) {
        self.cancel_timer();
        self.armed.set(true);
        self.notify_armed(true);
        self.label
            .set_label(&i18n_f("Connecting to {}…", &[target]));
        if self.card.is_visible() {
            return;
        }
        let weak = Rc::downgrade(self);
        let id = glib::timeout_add_local_once(SHOW_DELAY, move || {
            let Some(overlay) = weak.upgrade() else {
                return;
            };
            // Fired: the id is gone, so nothing may remove it later.
            overlay.show_timer.borrow_mut().take();
            if overlay.armed.get() {
                overlay.card.set_visible(true);
            }
        });
        *self.show_timer.borrow_mut() = Some(id);
    }

    /// The session shows something, or the attempt ended. Idempotent.
    pub(crate) fn dismiss(&self) {
        let was_armed = self.armed.replace(false);
        self.cancel_timer();
        self.card.set_visible(false);
        if was_armed {
            self.notify_armed(false);
        }
    }

    /// Reports every start and end of an attempt to `callback`, and the current
    /// state at once when an attempt is already running. One callback: the
    /// owner of the viewer is the only listener (the tab's loading spinner).
    pub(crate) fn connect_armed_changed<F: Fn(bool) + 'static>(&self, callback: F) {
        if self.armed.get() {
            callback(true);
        }
        *self.on_armed_changed.borrow_mut() = Some(Box::new(callback));
    }

    fn notify_armed(&self, armed: bool) {
        if let Some(callback) = self.on_armed_changed.borrow().as_ref() {
            callback(armed);
        }
    }

    /// Whether an attempt is waiting for its first picture.
    pub(crate) fn is_armed(&self) -> bool {
        self.armed.get()
    }

    fn cancel_timer(&self) {
        if let Some(id) = self.show_timer.borrow_mut().take() {
            id.remove();
        }
    }
}

impl Drop for ConnectingOverlay {
    fn drop(&mut self) {
        self.cancel_timer();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_web_target_is_the_host_without_scheme_path_or_credentials() {
        assert_eq!(url_target("https://example.com/a/b?q=1"), "example.com");
        assert_eq!(url_target("http://10.0.0.5:8080/"), "10.0.0.5:8080");
        assert_eq!(url_target("https://user:pw@host.local/x"), "host.local");
        assert_eq!(url_target("example.com/path"), "example.com");
        assert_eq!(url_target(""), "");
    }

    #[test]
    fn a_connecting_attempt_keeps_the_card() {
        assert!(!picture_ready(Phase::Connecting, true, false));
        assert!(!picture_ready(Phase::Connecting, true, true));
    }

    #[test]
    fn a_connected_viewer_that_draws_waits_for_its_first_frame() {
        assert!(!picture_ready(Phase::Connected, true, false));
        assert!(picture_ready(Phase::Connected, true, true));
    }

    #[test]
    fn a_session_handed_to_an_external_window_needs_no_card() {
        assert!(picture_ready(Phase::Connected, false, false));
    }

    #[test]
    fn a_failed_or_closed_attempt_always_dismisses() {
        assert!(picture_ready(Phase::Ended, true, false));
        assert!(picture_ready(Phase::Ended, false, false));
    }
}
