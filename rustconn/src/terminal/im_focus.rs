//! Keeps a terminal's input method focused when the terminal is realized
//! after it took the focus.
//!
//! VTE creates a terminal's input-method context in `realize`, unfocused, and
//! focuses it from its focus-in handler only while the widget is realized
//! (`Terminal::widget_focus_in` in VTE's `src/vte.cc`, `Widget::realize` in
//! `src/widget.cc`; VTE 0.84.1 and master). A terminal that takes the focus
//! while it is unrealized, inside a hidden or not yet mapped container of the
//! active window, and is realized later is the window's focus widget with an
//! unfocused context. It stays that way until the focus leaves and comes back,
//! or the window loses and regains the input focus. With GTK 4.20 and later on
//! Wayland the compositor's input method does the composing, so dead keys,
//! IBus and Fcitx then do not work in that terminal. Found while investigating
//! issue #486.
//!
//! The Proton Pass sign-in dialog took that order: it focuses its terminal
//! right after `present`, before libadwaita maps the dialog. Session terminals
//! are realized before RustConn focuses them (the tab view maps the page in
//! `set_selected_page`), so for them this guards every other route: GTK or
//! libadwaita handing the focus to a terminal, and focus code added later.
//!
//! The repair is the one VTE's maintainers suggested in vte#2977: switch the
//! terminal's input off and on again. `Terminal::set_input_enabled` focuses the
//! input-method context (`im_focus_in`) when VTE considers the widget focused,
//! and runs no focus handler, so the window's focus does not move. The first
//! test below also pins VTE's side; once `realize` focuses the new context
//! itself, its control case fails and this module can go.

use gtk4::prelude::*;
use vte4::Terminal;
use vte4::prelude::*;

/// Switches `terminal`'s input off and on once when it is realized while it
/// already has the focus, so that VTE focuses the input-method context it has
/// just created.
///
/// Installed once per terminal where it is created: for a session next to
/// [`super::link_open::setup_link_opening`], and in the Proton Pass sign-in
/// dialog. The handler belongs to the widget, so moving it between a tab, a
/// split pane and a detached window keeps it.
///
/// What VTE does inside the toggle: disabling resets the input method
/// (`im_reset`) and drops pending input, of which a terminal realized a moment
/// ago has none; enabling focuses the context. No focus handler runs, so an
/// application that asked for focus reports (DECSET 1004) gets no report from
/// it, and the focus-in report VTE skipped while the widget was unrealized is
/// not replayed. A terminal whose input is off (read-only) is left as it is.
pub(crate) fn keep_input_method_focused(terminal: &Terminal) {
    terminal.connect_realize(|terminal| {
        // Runs after VTE's own realize handler, so the new context exists and
        // is unfocused. `is_focus`, not `has_focus`: VTE focuses the context
        // on every focus change, whether or not the window has the input
        // focus, so the toggle restores the state the terminal would be in
        // had it been realized first.
        if !terminal.is_focus() || !terminal.is_input_enabled() {
            return;
        }
        tracing::debug!(
            "terminal took the focus before it was realized; toggling its input for the input method"
        );
        terminal.set_input_enabled(false);
        terminal.set_input_enabled(true);
    });
}

/// These tests register a recording input method as GTK's IM module, so the
/// context VTE creates for a terminal can be observed directly. They
/// initialise GTK, which needs a display and can happen once per process, so
/// they are opt-in; `scripts/run-ignored-gui-tests.sh` runs each in its own
/// process (in CI under Xvfb):
///
/// ```text
/// cargo test -p rustconn --bin rustconn -- --ignored --exact \
///     terminal::im_focus::tests::<name>
/// ```
///
/// `GTK_IM_MODULE` wins over the module these tests select; the script unsets
/// it, and a run by hand has to as well. On macOS gtk4-rs refuses to
/// initialise GTK on the test harness's thread, so, like the other GTK tests,
/// they run on Linux.
#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::time::{Duration, Instant};

    use gtk4::prelude::*;
    use gtk4::subclass::prelude::*;
    use gtk4::{gio, glib};
    use vte4::Terminal;
    use vte4::prelude::*;

    use super::keep_input_method_focused;

    const OPT_IN: &str = "initialises GTK: needs a display and its own process";

    /// The name the recording input method is registered under.
    const RECORDING_IM: &str = "rustconn-test-recording";

    mod imp {
        use super::{Cell, RefCell, glib};
        use gtk4::prelude::*;
        use gtk4::subclass::prelude::*;

        /// Counts `focus_in` and remembers its client widget; nothing else.
        #[derive(Default)]
        pub(super) struct RecordingIm {
            pub(super) focus_in: Cell<u32>,
            pub(super) client: RefCell<Option<glib::WeakRef<gtk4::Widget>>>,
        }

        #[glib::object_subclass]
        impl ObjectSubclass for RecordingIm {
            const NAME: &'static str = "RustConnTestRecordingIm";
            type Type = super::RecordingIm;
            type ParentType = gtk4::IMContext;
        }

        impl ObjectImpl for RecordingIm {
            fn constructed(&self) {
                self.parent_constructed();
                super::CREATED.with(|created| created.borrow_mut().push(self.obj().clone()));
            }
        }

        impl IMContextImpl for RecordingIm {
            fn focus_in(&self) {
                self.focus_in.set(self.focus_in.get() + 1);
            }

            fn set_client_widget<P: IsA<gtk4::Widget>>(&self, widget: Option<&P>) {
                *self.client.borrow_mut() =
                    widget.map(|widget| widget.upcast_ref::<gtk4::Widget>().downgrade());
            }
        }
    }

    glib::wrapper! {
        /// The context GTK creates for every terminal while [`RECORDING_IM`]
        /// is the IM module.
        struct RecordingIm(ObjectSubclass<imp::RecordingIm>) @extends gtk4::IMContext;
    }

    thread_local! {
        static CREATED: RefCell<Vec<RecordingIm>> = const { RefCell::new(Vec::new()) };
    }

    /// Runs the main loop until `ready` holds or `within` has passed.
    fn pump_until(within: Duration, ready: impl Fn() -> bool) -> bool {
        let context = glib::MainContext::default();
        let deadline = Instant::now() + within;
        while !ready() && Instant::now() < deadline {
            context.iteration(false);
            std::thread::sleep(Duration::from_millis(10));
        }
        ready()
    }

    /// GTK with [`RECORDING_IM`] as its input method and an empty column in
    /// a shown window, or `None` without a display.
    ///
    /// Whether the window gets the input focus does not matter, since VTE
    /// focuses the context on a focus change either way, and so does the
    /// guard. When it gets it does: a window that gains it during a case
    /// refocuses the focus widget itself (`Widget::root_surface_state_notify`)
    /// and would repair the control terminal, so that is waited out first.
    fn shown_window() -> Option<(gtk4::Window, gtk4::Box)> {
        if gtk4::init().is_err() {
            return None;
        }
        gio::IOExtensionPoint::implement(
            "gtk-im-module",
            RecordingIm::static_type(),
            RECORDING_IM,
            0,
        )
        .expect("GTK registers the gtk-im-module extension point in init");
        gtk4::Settings::default()
            .expect("GTK has default settings once initialised")
            .set_gtk_im_module(Some(RECORDING_IM));

        let column = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        let window = gtk4::Window::builder()
            .default_width(640)
            .default_height(480)
            .child(&column)
            .build();
        window.present();
        assert!(
            pump_until(Duration::from_secs(5), || window.is_mapped()),
            "the test window was never mapped ({OPT_IN})"
        );
        pump_until(Duration::from_secs(2), || window.is_active());
        Some((window, column))
    }

    /// The recording context VTE attached to `terminal` last.
    fn recording_for(terminal: &Terminal) -> RecordingIm {
        let widget = terminal.upcast_ref::<gtk4::Widget>();
        CREATED
            .with(|created| {
                created
                    .borrow()
                    .iter()
                    .rev()
                    .find(|im| {
                        im.imp()
                            .client
                            .borrow()
                            .as_ref()
                            .and_then(glib::WeakRef::upgrade)
                            .as_ref()
                            == Some(widget)
                    })
                    .cloned()
            })
            .unwrap_or_else(|| {
                panic!(
                    "no recording input method on the terminal; GTK_IM_MODULE={:?} \
                     wins over the module the test selects, unset it",
                    std::env::var_os("GTK_IM_MODULE")
                )
            })
    }

    /// Appends a hidden box holding a new terminal to `column`, focuses the
    /// terminal there and then shows the box, which realizes it: the order
    /// that leaves VTE's input-method context unfocused.
    fn focus_then_realize(column: &gtk4::Box, guarded: bool) -> Terminal {
        let hidden = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        hidden.set_visible(false);
        column.append(&hidden);
        let terminal = Terminal::new();
        if guarded {
            keep_input_method_focused(&terminal);
        }
        hidden.append(&terminal);
        assert!(
            !terminal.is_realized(),
            "a terminal in a hidden box is not realized yet"
        );
        assert!(
            terminal.grab_focus(),
            "GTK focuses a terminal that is not realized yet"
        );
        hidden.set_visible(true);
        assert!(
            terminal.is_realized(),
            "showing the box realizes the terminal"
        );
        terminal
    }

    /// A terminal focused before it is realized gets its input method focused.
    ///
    /// The unguarded control terminal shows that this order still leaves VTE's
    /// context unfocused here; once VTE focuses it in `realize`, the control
    /// assertion fails and [`keep_input_method_focused`] can go.
    #[test]
    #[ignore = "initialises GTK: needs a display and its own process"]
    fn focus_taken_before_realize_reaches_the_input_method() {
        let Some((_window, column)) = shown_window() else {
            return;
        };

        let control = focus_then_realize(&column, false);
        let control_im = recording_for(&control);
        // Give VTE every chance before concluding that it does not.
        pump_until(Duration::from_secs(2), || {
            control_im.imp().focus_in.get() > 0
        });
        assert_eq!(
            control_im.imp().focus_in.get(),
            0,
            "VTE now focuses the input method of a terminal realized with the \
             focus: keep_input_method_focused is no longer needed"
        );

        let guarded = focus_then_realize(&column, true);
        let guarded_im = recording_for(&guarded);
        let focused = pump_until(Duration::from_secs(5), || {
            guarded_im.imp().focus_in.get() > 0
        });
        assert!(
            focused,
            "the input method of a terminal focused before it was realized never \
             got the focus ({OPT_IN})"
        );
        // Give a second focus-in every chance to show up.
        pump_until(Duration::from_secs(1), || {
            guarded_im.imp().focus_in.get() > 1
        });
        assert_eq!(
            guarded_im.imp().focus_in.get(),
            1,
            "the toggle focuses the input method exactly once"
        );
        assert!(
            guarded.is_focus(),
            "the toggle left the focus on the terminal"
        );
        assert!(
            guarded.is_input_enabled(),
            "the toggle leaves input enabled"
        );
    }

    /// A read-only terminal focused before it is realized stays read-only:
    /// the guard does not switch its input on.
    #[test]
    #[ignore = "initialises GTK: needs a display and its own process"]
    fn a_read_only_terminal_stays_read_only_after_realize() {
        let Some((_window, column)) = shown_window() else {
            return;
        };
        let hidden = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        hidden.set_visible(false);
        column.append(&hidden);
        let terminal = Terminal::new();
        terminal.set_input_enabled(false);
        keep_input_method_focused(&terminal);
        hidden.append(&terminal);
        assert!(
            terminal.grab_focus(),
            "GTK focuses a terminal that is not realized yet"
        );
        hidden.set_visible(true);
        assert!(
            terminal.is_realized(),
            "showing the box realizes the terminal"
        );
        pump_until(Duration::from_secs(1), || terminal.is_input_enabled());
        assert!(
            !terminal.is_input_enabled(),
            "the guard switched a read-only terminal's input on"
        );
    }

    /// A terminal realized without the focus is left alone: the guard takes
    /// no focus from the widget that has it, as when a split pane is shown
    /// next to the focused one.
    #[test]
    #[ignore = "initialises GTK: needs a display and its own process"]
    fn realize_without_focus_leaves_the_focus_alone() {
        let Some((_window, column)) = shown_window() else {
            return;
        };
        let button = gtk4::Button::with_label("focused");
        column.append(&button);
        assert!(button.grab_focus(), "a shown button takes the focus");

        let hidden = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        hidden.set_visible(false);
        column.append(&hidden);
        let terminal = Terminal::new();
        keep_input_method_focused(&terminal);
        hidden.append(&terminal);
        hidden.set_visible(true);
        assert!(
            terminal.is_realized(),
            "showing the box realizes the terminal"
        );

        let terminal_im = recording_for(&terminal);
        // Give the guard every chance before concluding that it does nothing.
        pump_until(Duration::from_secs(2), || {
            !button.is_focus() || terminal_im.imp().focus_in.get() > 0
        });
        assert!(button.is_focus(), "the guard took the focus off the button");
        assert_eq!(
            terminal_im.imp().focus_in.get(),
            0,
            "the input method of a terminal without the focus was focused"
        );
    }
}
