//! Adaptive toolbar overflow and auto-hide for embedded protocol viewers.
//!
//! [`ToolbarAutoHide`] reveals and hides the floating toolbar of every embedded
//! viewer — RDP, VNC and Web. The RDP and VNC bar itself, with its own folding
//! into the More menu, is [`SessionToolbar`](crate::embedded_session_toolbar::SessionToolbar).
//!
//! [`ToolbarOverflow`] serves the embedded Web viewer's navigation toolbar. In
//! a narrow split panel — or a small/narrow application window — that toolbar
//! clips. [`ToolbarOverflow`] watches the viewer's width and, once the toolbar
//! no longer fits, folds the *secondary* actions into a "⋯" overflow
//! [`gtk4::MenuButton`] popover while the *primary* actions
//! (Back/Forward/Reload and the URL bar) stay directly reachable.
//!
//! "No longer fits" is *measured*, not guessed. Each viewer used to pass a
//! hand-tuned pixel breakpoint, and all three were stale: `ToolbarAutoHide`
//! applies the GNOME HIG 44×44 minimum to every toolbar button, which the
//! eyeballed numbers predated, so the Web toolbar in particular expanded at a
//! width it still could not draw at. The controller now asks the toolbar what it
//! needs ([`gtk4::prelude::WidgetExt::measure`]) and compares that with what it
//! has, so adding or removing a button — or a theme with different button
//! metrics — needs no constant retuned anywhere.
//!
//! The existing button widgets are **reparented** between the toolbar and the
//! popover — never rebuilt — so every signal handler stays bound and every
//! action remains reachable at any width (R12.4). This behaviour is a property
//! of the widget itself, so it works identically in a split panel and in a
//! shrunk single-tab window.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{
    Box as GtkBox, Button, DrawingArea, EventControllerFocus, EventControllerMotion, MenuButton,
    Orientation, Overlay, Popover, Revealer, Widget, glib,
};

use crate::i18n::i18n;
use rustconn_core::config::SessionToolbarHandlePosition;

/// Maps a handle position to the horizontal alignment of the compacted handle.
///
/// Logical `Start`/`End`; the handle's direction is pinned to LTR at attach time
/// (see [`ToolbarAutoHide::attach`]) so "top left" stays on the left in a
/// right-to-left locale, where a bare Start would swap to the right.
pub(crate) fn handle_halign(position: SessionToolbarHandlePosition) -> gtk4::Align {
    match position {
        SessionToolbarHandlePosition::TopCentre | SessionToolbarHandlePosition::BottomCentre => {
            gtk4::Align::Center
        }
        SessionToolbarHandlePosition::TopLeft | SessionToolbarHandlePosition::BottomLeft => {
            gtk4::Align::Start
        }
        SessionToolbarHandlePosition::TopRight | SessionToolbarHandlePosition::BottomRight => {
            gtk4::Align::End
        }
    }
}

/// Turns the handle's logical side into the physical one, as the handle
/// itself does by pinning its direction to left-to-right: "top left" stays on
/// the left in a right-to-left locale. The bar keeps the locale's direction
/// for its buttons, so only its side is swapped here.
fn physical_halign(align: gtk4::Align) -> gtk4::Align {
    if Widget::default_direction() != gtk4::TextDirection::Rtl {
        return align;
    }
    match align {
        gtk4::Align::Start => gtk4::Align::End,
        gtk4::Align::End => gtk4::Align::Start,
        other => other,
    }
}

/// The horizontal side a hugging toolbar revealer takes: the side its handle
/// sits on (see [`handle_halign`]), as a physical left, centre or right.
pub(crate) fn toolbar_halign(position: SessionToolbarHandlePosition) -> gtk4::Align {
    physical_halign(handle_halign(position))
}

/// Maps a handle position to the vertical alignment of its edge — the edge the
/// handle and the toolbar it reveals both sit on.
fn handle_valign(position: SessionToolbarHandlePosition) -> gtk4::Align {
    match position {
        SessionToolbarHandlePosition::TopCentre
        | SessionToolbarHandlePosition::TopLeft
        | SessionToolbarHandlePosition::TopRight => gtk4::Align::Start,
        SessionToolbarHandlePosition::BottomCentre
        | SessionToolbarHandlePosition::BottomLeft
        | SessionToolbarHandlePosition::BottomRight => gtk4::Align::End,
    }
}

/// Width margin above the fitting width required before expanding again.
///
/// Two thresholds — collapse below the toolbar's natural width, expand at/above
/// natural + this margin — stop the overflow button flapping when a resize drag
/// settles right on the breakpoint.
const OVERFLOW_HYSTERESIS_PX: i32 = 48;

/// Calls `on_change` after the window `widget` sits in gains or loses the
/// `.compact` or `.compact-manual` class.
///
/// Those classes resize every toolbar button through CSS, so the width a bar
/// needs changes without the viewer being resized, and a layout worked out
/// under the old density stays wrong until the next resize. The watch follows
/// the widget: it connects to the window while `widget` is mapped and lets go
/// when it is unmapped, so a viewer that moves to a detached window follows
/// that window's class. `on_change` runs from an idle callback, after the
/// class change has settled.
pub(crate) fn watch_compact_class(widget: &impl IsA<Widget>, on_change: impl Fn() + 'static) {
    let on_change = Rc::new(on_change);
    let connected: Rc<RefCell<Option<(glib::WeakRef<Widget>, glib::SignalHandlerId)>>> =
        Rc::new(RefCell::new(None));

    let slot = Rc::clone(&connected);
    widget.as_ref().connect_map(move |widget| {
        let Some(root) = widget.root().map(|root| root.upcast::<Widget>()) else {
            return;
        };
        let last = Cell::new(compact_state(&root));
        let on_change = Rc::clone(&on_change);
        let handler = root.connect_notify_local(Some("css-classes"), move |root, _| {
            let now = compact_state(root);
            if last.replace(now) != now {
                let on_change = Rc::clone(&on_change);
                glib::idle_add_local_once(move || on_change());
            }
        });
        if let Some((old, id)) = slot.borrow_mut().replace((root.downgrade(), handler))
            && let Some(old) = old.upgrade()
        {
            old.disconnect(id);
        }
    });

    let slot = connected;
    widget.as_ref().connect_unmap(move |_| {
        if let Some((window, id)) = slot.borrow_mut().take()
            && let Some(window) = window.upgrade()
        {
            window.disconnect(id);
        }
    });
}

/// Whether `window` carries `.compact` and `.compact-manual`.
fn compact_state(window: &Widget) -> (bool, bool) {
    (
        window.has_css_class("compact"),
        window.has_css_class("compact-manual"),
    )
}

/// Adaptive overflow controller for an `embedded-toolbar` box.
///
/// Construct with [`ToolbarOverflow::new`] once the toolbar is fully assembled,
/// then wire the width watch with [`ToolbarOverflow::attach`]. The returned
/// `Rc` does not need to be stored: [`attach`](Self::attach) moves a clone into
/// the resize closure, which lives as long as the monitored drawing area.
pub struct ToolbarOverflow {
    /// The "⋯" button appended to the toolbar; hidden while everything fits.
    overflow_button: MenuButton,
    /// Vertical box inside the overflow popover holding the collapsed actions.
    overflow_box: GtkBox,
    /// The toolbar the secondary actions live in when expanded.
    toolbar: GtkBox,
    /// Secondary actions paired with the sibling they sit *after* when expanded
    /// (captured from the assembled toolbar so [`expand`](Self::expand) restores
    /// the original order). `None` means "first child".
    secondary: Vec<(Widget, Option<Widget>)>,
    /// Whether the secondary actions currently live in the overflow popover.
    collapsed: Cell<bool>,
}

impl ToolbarOverflow {
    /// Appends a hidden overflow button to `toolbar` and records the secondary actions.
    ///
    /// `secondary` is the ordered list of actions to fold into the popover once
    /// the toolbar stops fitting; pass them in their toolbar order. Primary
    /// actions are simply left out of `secondary`. An empty `secondary` list
    /// makes the controller a no-op (the overflow button never appears).
    #[must_use]
    pub fn new(toolbar: &GtkBox, secondary: Vec<Widget>) -> Rc<Self> {
        let overflow_box = GtkBox::new(Orientation::Vertical, 4);
        overflow_box.set_margin_start(6);
        overflow_box.set_margin_end(6);
        overflow_box.set_margin_top(6);
        overflow_box.set_margin_bottom(6);

        let popover = Popover::new();
        popover.set_child(Some(&overflow_box));

        let overflow_button = MenuButton::new();
        overflow_button.set_icon_name("view-more-symbolic");
        overflow_button.add_css_class("flat");
        overflow_button.set_tooltip_text(Some(&i18n("More actions")));
        overflow_button
            .update_property(&[gtk4::accessible::Property::Label(&i18n("More actions"))]);
        overflow_button.set_popover(Some(&popover));
        overflow_button.set_visible(false);
        toolbar.append(&overflow_button);

        // Capture each secondary widget's anchor (its preceding sibling) from the
        // fully-assembled toolbar. Because expand() processes the list in order,
        // an anchor that is itself a secondary widget is already back in place by
        // the time it is needed, so the original layout is restored exactly.
        let secondary = secondary
            .into_iter()
            .map(|w| {
                let anchor = w.prev_sibling();
                (w, anchor)
            })
            .collect();

        Rc::new(Self {
            overflow_button,
            overflow_box,
            toolbar: toolbar.clone(),
            secondary,
            collapsed: Cell::new(false),
        })
    }

    /// Wires the width watch to `resize_source` (the viewer's drawing area).
    ///
    /// The drawing area fills the panel/window, so its width is a reliable proxy
    /// for the available toolbar width. A clone of `self` is moved into the
    /// resize closure, keeping the controller alive for the widget's lifetime.
    pub fn attach(self: &Rc<Self>, resize_source: &DrawingArea) {
        let this = Rc::clone(self);
        resize_source.connect_resize(move |_, width, _| {
            this.update(width);
        });
        self.update_on_compact_change(resize_source);
    }

    /// Re-measures when the window's density class changes, since the buttons
    /// resize without the viewer doing so.
    fn update_on_compact_change(self: &Rc<Self>, resize_source: &impl IsA<Widget>) {
        let this = Rc::clone(self);
        let source = resize_source.as_ref().downgrade();
        watch_compact_class(resize_source, move || {
            if let Some(source) = source.upgrade()
                && source.width() > 0
            {
                this.update(source.width());
            }
        });
    }

    /// Wires the width watch to any widget, for viewers with no drawing area.
    ///
    /// `GtkDrawingArea::resize` is the cheap way to learn about a width change,
    /// but GTK4 exposes no equivalent signal on a plain widget — there is no
    /// `size-allocate` to connect to and no `width` property to watch. So this
    /// reads the allocated width from a tick callback and calls
    /// [`update`](Self::update) only when the number actually changed, which
    /// makes the per-frame cost an integer comparison and leaves the reparenting
    /// work driven by real resizes.
    ///
    /// Used by the embedded Web viewer, whose content is a `WebView`.
    pub fn attach_to_widget(self: &Rc<Self>, resize_source: &impl IsA<Widget>) {
        let this = Rc::clone(self);
        let last_width = Cell::new(-1_i32);
        resize_source.as_ref().add_tick_callback(move |widget, _| {
            let width = widget.width();
            // Width is 0 until the widget is first allocated; feeding that
            // to update() would collapse the toolbar before it is on screen.
            if width > 0 && width != last_width.get() {
                last_width.set(width);
                this.update(width);
            }
            glib::ControlFlow::Continue
        });
        self.update_on_compact_change(resize_source);
    }

    /// Collapses or expands the secondary actions for the viewer's current `width`.
    fn update(&self, width: i32) {
        if self.secondary.is_empty() {
            return;
        }

        // `width` is the viewer's width, the most the toolbar can take; its own
        // margins are inside that number and unavailable to the children.
        let available_px = width - self.toolbar.margin_start() - self.toolbar.margin_end();
        let needed_px = self.expanded_natural_px();

        if self.collapsed.get() {
            if available_px >= needed_px + OVERFLOW_HYSTERESIS_PX {
                self.expand();
            }
        } else if available_px < needed_px {
            self.collapse();
        }
    }

    /// Width the toolbar needs with every secondary action back in place.
    ///
    /// Answers the same number in both states, which is what lets `update` use
    /// one comparison for collapsing and expanding. While expanded that is just
    /// the toolbar's natural width — the overflow button is hidden then, and GTK
    /// does not measure a hidden child. While collapsed the secondary actions are
    /// parked in the popover and the "⋯" button stands in for them, so their
    /// widths are added back and its width is taken off.
    ///
    /// Recomputed on every resize rather than cached on first sight: a
    /// measurement taken before the theme's button metrics are resolved would
    /// otherwise be believed forever, and a wrong cached value in the collapsed
    /// state is unrecoverable — the toolbar would never expand again.
    fn expanded_natural_px(&self) -> i32 {
        let (_, mut natural, _, _) = self.toolbar.measure(Orientation::Horizontal, -1);

        if self.collapsed.get() {
            let spacing = self.toolbar.spacing();
            let (_, overflow_natural, _, _) =
                self.overflow_button.measure(Orientation::Horizontal, -1);
            natural -= overflow_natural + spacing;
            for (widget, _) in &self.secondary {
                let (_, widget_natural, _, _) = widget.measure(Orientation::Horizontal, -1);
                natural += widget_natural + spacing;
            }
        }

        natural
    }

    /// Moves the secondary actions into the popover and reveals the overflow button.
    fn collapse(&self) {
        for (widget, _) in &self.secondary {
            self.toolbar.remove(widget);
            self.overflow_box.append(widget);
        }
        self.overflow_button.set_visible(true);
        self.collapsed.set(true);
    }

    /// Moves the secondary actions back into the toolbar and hides the overflow button.
    fn expand(&self) {
        for (widget, anchor) in &self.secondary {
            self.overflow_box.remove(widget);
            self.toolbar.insert_child_after(widget, anchor.as_ref());
        }
        self.overflow_button.set_visible(false);
        self.collapsed.set(false);
    }
}

/// Delay before an inactive floating toolbar is hidden.
const TOOLBAR_HIDE_DELAY: std::time::Duration = std::time::Duration::from_secs(2);

/// GNOME HIG minimum pointer/touch target, in pixels.
const TOUCH_TARGET_PX: i32 = 44;

// The reveal handle sits at the top *centre* for every viewer, RDP, VNC, SPICE
// and Web alike. It used to be the caller's choice, through a `RevealHandle`
// enum whose second variant put the Web handle in the trailing corner: a web
// page keeps its logo, primary navigation and search across the top centre,
// which is where a 44×44 button swallows clicks meant for the page.
//
// The trailing corner turned out to be already taken. `SplitViewAdapter`
// overlays the panel's own reveal arrow there — `Align::End` + `Align::Start`,
// the same corner — so in a split pane the two stacked and the Web handle was
// unreachable behind the panel's. Nothing in either widget could notice: they
// are added to different overlays by different modules.
//
// So the choice is back to a constant, and it is the centre, which is what the
// old `TopCentre` documentation already gave as its reason — "keeps the handle
// clear of the window controls and split-view buttons that live in the corners".
// The page-content cost is real but recoverable: a connection that wants an
// unobstructed page switches the Navigation Toolbar off (issue #260) and gets no
// handle at all. A handle hidden underneath another widget is not recoverable.

/// Controls reveal and focus-safe auto-hide for a floating embedded toolbar.
///
/// The controller uses a narrow arrow indicator at the top center of the view as
/// the sole trigger for revealing the toolbar. This avoids blocking interaction
/// with window controls or other elements at the top edge. The arrow can be
/// focused with Tab or activated by touch/click. The toolbar is never hidden
/// while its controls have focus, the pointer is over it, or one of its menus
/// is open.
pub struct ToolbarAutoHide {
    revealer: Revealer,
    toolbar: GtkBox,
    reveal_button: Button,
    hide_timer: RefCell<Option<glib::SourceId>>,
    /// Whether this connection wants a floating toolbar at all.
    ///
    /// Two gates rather than one because they answer different questions and
    /// change on different schedules. `available` tracks the *session*: the
    /// viewers switch it off when disconnected and back on for every
    /// connecting/connected transition, which is why it cannot carry a user
    /// preference — [`show_briefly`](Self::show_briefly) sets it to `true` and
    /// every state change goes through there. `enabled` is the per-connection
    /// choice from `hide_floating_toolbar`, set once before the session starts
    /// and never flipped by a state change (issue #260).
    enabled: Cell<bool>,
    available: Cell<bool>,
    pointer_in_reveal_button: Cell<bool>,
    pointer_in_toolbar: Cell<bool>,
    focus_in_toolbar: Cell<bool>,
}

impl ToolbarAutoHide {
    /// Attaches auto-hide behavior and a touch/keyboard reveal control to an overlay.
    ///
    /// The reveal trigger is a small arrow indicator along the top edge —
    /// hovering or clicking it reveals the full toolbar. `handle` decides which
    /// part of that edge it sits on; see `RevealHandle` for why the viewers do
    /// not agree.
    ///
    /// The hover half of that trigger honours
    /// `ui.reveal_session_toolbar_on_hover`, read live on each pointer entry.
    /// With it off the handle still shows, still takes focus and still opens the
    /// toolbar when clicked — only the pointer-proximity trigger is dropped, so
    /// approaching the top of a remote desktop no longer opens a panel over the
    /// spot being aimed at.
    #[must_use]
    pub fn attach(overlay: &Overlay, toolbar: &GtkBox, revealer: &Revealer) -> Rc<Self> {
        ensure_touch_targets(toolbar.upcast_ref());

        let reveal_button = Button::from_icon_name("pan-down-symbolic");
        reveal_button.add_css_class("flat");
        reveal_button.add_css_class("circular");
        reveal_button.add_css_class("toolbar-reveal-handle");
        // The GNOME HIG minimum tap target, stated here rather than in CSS so
        // there is one number to find. The stylesheet only paints the handle.
        reveal_button.set_size_request(TOUCH_TARGET_PX, TOUCH_TARGET_PX);
        // Top-CENTRE is the default. The session toolbar reveals along the top
        // edge (on the handle's side in all three viewers),
        // and users look for its handle at the centre of that edge. That is safe
        // because the split adapter's pane controls (close / detach / reconnect)
        // no longer share the top edge —
        // they were moved to the vertical centre of the RIGHT edge (see
        // `panel_corner_buttons_autohide` in split_view/adapter.rs) precisely so
        // the top edge is the session toolbar's alone, in both split and
        // fullscreen. Do NOT move the pane controls back to the top-right: that
        // re-creates the pile-up on the toolbar's overflow menu.
        // The handle's spot is the operator's choice (settings
        // `session_toolbar_handle_position`); top-centre is the default and the
        // long-standing placement. Read here so a change in Preferences applies
        // to sessions opened afterwards, like the hover preference above.
        let position = crate::app::session_toolbar_handle_position();
        reveal_button.set_halign(handle_halign(position));
        reveal_button.set_valign(handle_valign(position));
        // Pin the handle to a left-to-right direction so Start/End are physical
        // left/right: "top left" stays on the left in an RTL locale instead of
        // swapping to the right.
        reveal_button.set_direction(gtk4::TextDirection::Ltr);
        // The toolbar itself hangs from the same edge as its handle, so a
        // bottom-anchored handle reveals a strip across the bottom, not the top.
        revealer.set_valign(handle_valign(position));
        // Everything below that was drawn for a top edge flips with it: the
        // arrow points into the view (up from the bottom edge), and the strip
        // rounds its free corners and casts its shadow away from the edge it
        // hangs from (`.toolbar-anchor-bottom` in style.css). The revealer
        // fades rather than slides, so there is no slide direction to flip.
        if handle_valign(position) == gtk4::Align::End {
            reveal_button.set_icon_name("pan-up-symbolic");
            toolbar.add_css_class("toolbar-anchor-bottom");
        }
        reveal_button.set_tooltip_text(Some(&i18n("Show session toolbar")));
        reveal_button.update_property(&[gtk4::accessible::Property::Label(&i18n(
            "Show session toolbar",
        ))]);
        reveal_button.set_visible(false);
        overlay.add_overlay(&reveal_button);

        let controller = Rc::new(Self {
            revealer: revealer.clone(),
            toolbar: toolbar.clone(),
            reveal_button: reveal_button.clone(),
            hide_timer: RefCell::new(None),
            enabled: Cell::new(true),
            available: Cell::new(false),
            pointer_in_reveal_button: Cell::new(false),
            pointer_in_toolbar: Cell::new(false),
            focus_in_toolbar: Cell::new(false),
        });

        // Click on the arrow reveals toolbar and moves focus into it.
        let controller_weak = Rc::downgrade(&controller);
        let toolbar_for_focus = toolbar.clone();
        reveal_button.connect_clicked(move |_| {
            if let Some(controller) = controller_weak.upgrade() {
                controller.show();
                toolbar_for_focus.child_focus(gtk4::DirectionType::TabForward);
            }
        });

        // Hovering over the arrow reveals the toolbar without a click, unless
        // the user asked for the click to be required. The preference is read
        // per event rather than captured here on purpose: an embedded session
        // is long-lived, and a setting that only took effect on sessions opened
        // afterwards would leave the very session the user is complaining about
        // behaving the old way until they tore it down and reconnected.
        let reveal_motion = EventControllerMotion::new();
        let controller_weak = Rc::downgrade(&controller);
        reveal_motion.connect_enter(move |_, _, _| {
            if !crate::app::reveal_toolbar_on_hover() {
                return;
            }
            if let Some(controller) = controller_weak.upgrade() {
                controller.pointer_in_reveal_button.set(true);
                controller.show();
            }
        });
        let controller_weak = Rc::downgrade(&controller);
        reveal_motion.connect_leave(move |_| {
            if let Some(controller) = controller_weak.upgrade() {
                // Runs unconditionally: the flag may have been set while the
                // preference was still on, and leaving it stuck true would hold
                // the auto-hide timer open forever.
                controller.pointer_in_reveal_button.set(false);
                controller.schedule_hide();
            }
        });
        reveal_button.add_controller(reveal_motion);

        let controller_weak = Rc::downgrade(&controller);
        revealer.connect_notify_local(Some("reveal-child"), move |_, _| {
            if let Some(controller) = controller_weak.upgrade() {
                controller.update_reveal_button();
            }
        });

        // Pointer over the revealed toolbar keeps it open.
        let toolbar_motion = EventControllerMotion::new();
        let controller_weak = Rc::downgrade(&controller);
        toolbar_motion.connect_enter(move |_, _, _| {
            if let Some(controller) = controller_weak.upgrade() {
                controller.pointer_in_toolbar.set(true);
                controller.cancel_hide();
            }
        });
        let controller_weak = Rc::downgrade(&controller);
        toolbar_motion.connect_leave(move |_| {
            if let Some(controller) = controller_weak.upgrade() {
                controller.pointer_in_toolbar.set(false);
                controller.schedule_hide();
            }
        });
        toolbar.add_controller(toolbar_motion);

        // Keyboard focus in toolbar keeps it open.
        let focus = EventControllerFocus::new();
        let controller_weak = Rc::downgrade(&controller);
        focus.connect_enter(move |_| {
            if let Some(controller) = controller_weak.upgrade() {
                controller.focus_in_toolbar.set(true);
                controller.show();
            }
        });
        let controller_weak = Rc::downgrade(&controller);
        focus.connect_leave(move |_| {
            if let Some(controller) = controller_weak.upgrade() {
                controller.focus_in_toolbar.set(false);
                controller.schedule_hide();
            }
        });
        toolbar.add_controller(focus);

        controller
    }

    /// Removes the toolbar and its reveal handle for the rest of the session.
    ///
    /// Called once, before the session connects, with the connection's
    /// `hide_floating_toolbar` inverted. Passing `false` is permanent in
    /// practice: nothing switches it back, because the setting cannot change
    /// while the session is open.
    ///
    /// Everything the user could touch has to go, not just the toolbar: the
    /// handle is hidden so there is no hot zone left to hit by accident, and the
    /// revealer stops being targetable so it cannot swallow a click meant for
    /// the remote desktop or the page beneath it. Both follow from
    /// [`update_reveal_button`](Self::update_reveal_button), which is why they
    /// are not repeated here.
    pub fn set_enabled(&self, enabled: bool) {
        self.enabled.set(enabled);
        if !enabled {
            self.available.set(false);
            self.cancel_hide();
            self.revealer.set_reveal_child(false);
            // A pointer or focus flag left set would keep `interaction_active`
            // true and hold a rescheduling hide timer alive for nothing.
            self.pointer_in_reveal_button.set(false);
            self.pointer_in_toolbar.set(false);
            self.focus_in_toolbar.set(false);
        }
        self.update_reveal_button();
    }

    /// Reveals the toolbar and hides it after the standard inactivity delay.
    pub fn show_briefly(self: &Rc<Self>) {
        if !self.enabled.get() {
            return;
        }
        self.available.set(true);
        if self.reveal() {
            self.schedule_hide();
        }
    }

    /// Disables the toolbar until the next connected/connecting state.
    pub fn hide(&self) {
        self.available.set(false);
        self.cancel_hide();
        self.revealer.set_reveal_child(false);
        self.pointer_in_reveal_button.set(false);
        self.update_reveal_button();
    }

    fn show(&self) {
        self.cancel_hide();
        self.reveal();
    }

    /// The one place that reveals the toolbar, and the one place both gates are
    /// checked. Returns whether it did.
    ///
    /// Four things reveal this toolbar — a click on the handle, a hover over it,
    /// keyboard focus entering the toolbar, and a session state change — and
    /// they do not share a caller: three go through [`show`](Self::show), the
    /// fourth through [`show_briefly`](Self::show_briefly). That split is how
    /// the toolbar once ended up revealed but untargetable (see
    /// [`update_reveal_button`](Self::update_reveal_button)). Funnelling the
    /// actual reveal through here means a fifth path cannot reintroduce either
    /// that bug or a toolbar the user asked not to have.
    fn reveal(&self) -> bool {
        if !self.enabled.get() || !self.available.get() {
            return false;
        }
        self.revealer.set_reveal_child(true);
        self.update_reveal_button();
        true
    }

    /// Brings the reveal arrow and the revealer's targetability in line with
    /// whether the toolbar is currently revealed.
    ///
    /// Both directions are set here, and that is the point. Until this was
    /// symmetric only the `false` branch existed, while
    /// [`show_briefly`](Self::show_briefly) — the path *every* state change
    /// takes — does not go through [`show`](Self::show). So the toolbar it
    /// revealed was visible and completely inert: `can_target` was still the
    /// `false` the viewer set at construction, clicks never reached the
    /// buttons, and the pointer-motion controller never fired either, so
    /// hovering could not hold the toolbar open. It became usable only after
    /// auto-hiding once and being re-revealed from the arrow. Setting it in one
    /// place means a new reveal path cannot reintroduce that.
    ///
    /// While hidden the revealer must be pass-through: it is an overlay child
    /// on an edge of the viewer, and otherwise it would swallow input meant
    /// for the remote desktop or the web page beneath it.
    fn update_reveal_button(&self) {
        let toolbar_visible = self.revealer.reveals_child();
        self.reveal_button
            .set_visible(self.enabled.get() && self.available.get() && !toolbar_visible);
        self.revealer.set_can_target(toolbar_visible);
    }

    fn interaction_active(&self) -> bool {
        self.pointer_in_reveal_button.get()
            || self.pointer_in_toolbar.get()
            || self.focus_in_toolbar.get()
            || contains_active_menu(self.toolbar.upcast_ref())
    }

    fn schedule_hide(self: &Rc<Self>) {
        self.cancel_hide();
        let controller_weak = Rc::downgrade(self);
        let source_id = glib::timeout_add_local_once(TOOLBAR_HIDE_DELAY, move || {
            let Some(controller) = controller_weak.upgrade() else {
                return;
            };
            *controller.hide_timer.borrow_mut() = None;
            if controller.interaction_active() {
                controller.schedule_hide();
            } else {
                controller.revealer.set_reveal_child(false);
            }
        });
        *self.hide_timer.borrow_mut() = Some(source_id);
    }

    fn cancel_hide(&self) {
        if let Some(source_id) = self.hide_timer.borrow_mut().take() {
            source_id.remove();
        }
    }
}

// A `no-floating-overlays` CSS class used to be stamped on a viewer's root
// container here so that `SplitViewAdapter::set_panel_content` could skip the
// split panel's corner buttons for a connection that had switched its session
// toolbar off (issue #260). The split view no longer asks: those two buttons are
// the only discoverable way to dismantle a pane, so they are unconditional now,
// and with the sole reader gone the marker had nothing left to tell anyone.
// `ToolbarAutoHide::set_enabled` is what actually implements #260, on the
// viewer's own toolbar and reveal handle.

/// Applies the GNOME HIG minimum pointer/touch target to toolbar actions.
fn ensure_touch_targets(widget: &Widget) {
    if widget.is::<Button>() || widget.is::<MenuButton>() {
        widget.set_size_request(TOUCH_TARGET_PX, TOUCH_TARGET_PX);
    }

    let mut child = widget.first_child();
    while let Some(current) = child {
        child = current.next_sibling();
        ensure_touch_targets(&current);
    }
}

/// Whether `widget` or any descendant is a [`MenuButton`] with its menu open.
///
/// Shared with the fullscreen header in `window`, which has the same question
/// to answer before hiding itself.
pub(crate) fn contains_active_menu(widget: &Widget) -> bool {
    if widget
        .downcast_ref::<MenuButton>()
        .is_some_and(MenuButton::is_active)
    {
        return true;
    }

    let mut child = widget.first_child();
    while let Some(current) = child {
        child = current.next_sibling();
        if contains_active_menu(&current) {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use gtk4::prelude::*;

    /// The overlay a viewer's floating toolbar sits in, and the toolbar's revealer.
    fn floating_toolbar(viewer: &gtk4::Box) -> (gtk4::Overlay, gtk4::Revealer) {
        let overlay = viewer
            .first_child()
            .and_downcast::<gtk4::Overlay>()
            .expect("a viewer's first child is the overlay over its drawing area");
        let mut child = overlay.first_child();
        while let Some(widget) = child {
            child = widget.next_sibling();
            if let Ok(revealer) = widget.downcast::<gtk4::Revealer>() {
                return (overlay, revealer);
            }
        }
        panic!("the viewer's overlay holds no toolbar revealer");
    }

    /// A click beside the session toolbar's buttons belongs to the remote
    /// desktop. While the toolbar is shown its revealer is targetable, and GTK
    /// hands it every click inside its allocation that misses a button, so the
    /// revealer must be no wider than the toolbar needs, in the RDP and the VNC
    /// viewer alike. Only a manual click shows the click itself reaching the
    /// session; this pins the geometry that decides where it goes.
    #[test]
    #[ignore = "initialises GTK: needs a display and its own process; run with xvfb-run -a scripts/run-ignored-gui-tests.sh"]
    fn the_session_toolbar_leaves_the_rest_of_its_edge_to_the_remote_desktop() {
        const WIDTH: i32 = 1600;
        const HEIGHT: i32 = 900;
        if libadwaita::init().is_err() {
            return;
        }
        let rdp = crate::embedded_rdp::EmbeddedRdpWidget::new();
        let vnc = crate::embedded_vnc::EmbeddedVncWidget::new();
        let mut too_wide = Vec::new();
        for (name, viewer) in [("RDP", rdp.widget()), ("VNC", vnc.widget())] {
            let (overlay, revealer) = floating_toolbar(viewer);
            let toolbar = revealer.child().expect("the revealer holds the toolbar");
            // Shown, as when a click beside it can go astray. An unmapped
            // revealer skips the crossfade and reveals its child at once.
            revealer.set_reveal_child(true);
            viewer.measure(gtk4::Orientation::Horizontal, -1);
            viewer.measure(gtk4::Orientation::Vertical, WIDTH);
            viewer.allocate(WIDTH, HEIGHT, -1, None);
            assert_eq!(
                overlay.width(),
                WIDTH,
                "{name}: the viewer is laid out at the test width"
            );
            // What the toolbar needs, its margins included.
            let (_, needed, _, _) = toolbar.measure(gtk4::Orientation::Horizontal, -1);
            assert!(
                (1..WIDTH).contains(&needed),
                "{name}: the test width leaves room beside the toolbar ({needed} px)"
            );
            let strip = revealer
                .compute_bounds(&overlay)
                .expect("the revealer is laid out in the overlay");
            if f64::from(strip.width()) > f64::from(needed) + 0.5 {
                too_wide.push(format!(
                    "{name}: {} px for a {needed} px toolbar",
                    strip.width()
                ));
            }
        }
        assert!(
            too_wide.is_empty(),
            "the toolbar's strip must not reach past the toolbar into the remote desktop: {too_wide:?}"
        );
    }
}
