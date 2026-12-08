//! Panning for the Actual Size mode of the embedded RDP and VNC viewers.
//!
//! The drawing area keeps the viewer's size in both modes, so everything sized
//! from it (remote-resize requests, toolbar folding, Fit Resolution, the first
//! connect size) keeps seeing the viewer. At Actual Size the frame is drawn
//! unscaled and offset by two adjustments, shown by scrollbars beside the area
//! and moved with a finger. Terminal tabs pair VTE with a standalone scrollbar
//! the same way instead of a `GtkScrolledWindow` (`terminal/tab_lifecycle.rs`),
//! for the same reason: a scrolled window takes scroll and touch input that the
//! session needs.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{Adjustment, DrawingArea, Grid, Orientation, Scrollbar, gdk, glib};
use rustconn_core::display_geometry::{
    FramePlacement, FrameScaling, place_frame, scrollbars_needed,
};

/// Movement, in logical pixels, before a touch is a pan and not a tap.
const TAP_SLOP_PX: f64 = 8.0;

/// Scrollbar thickness assumed before the toolkit has measured one.
const FALLBACK_BAR_PX: f64 = 12.0;

/// What the last draw saw; the scrollbars follow it.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct Noted {
    area: (f64, f64),
    frame: (f64, f64),
}

pub(crate) struct FrameViewport {
    area: DrawingArea,
    hbar: Scrollbar,
    vbar: Scrollbar,
    hadj: Adjustment,
    vadj: Adjustment,
    scaling: Cell<FrameScaling>,
    noted: Cell<Noted>,
    update_queued: Cell<bool>,
    on_tap: RefCell<Option<Box<dyn Fn(f64, f64)>>>,
}

impl FrameViewport {
    /// Wraps `area` in a grid `[area | vbar; hbar]` that becomes the overlay's
    /// child. Both bars stay hidden until Actual Size needs them.
    pub(crate) fn wrap(area: &DrawingArea) -> (Rc<Self>, Grid) {
        let hadj = Adjustment::new(0.0, 0.0, 1.0, 40.0, 400.0, 1.0);
        let vadj = Adjustment::new(0.0, 0.0, 1.0, 40.0, 400.0, 1.0);
        let hbar = Scrollbar::new(Orientation::Horizontal, Some(&hadj));
        let vbar = Scrollbar::new(Orientation::Vertical, Some(&vadj));
        hbar.set_visible(false);
        vbar.set_visible(false);

        let grid = Grid::new();
        grid.set_hexpand(true);
        grid.set_vexpand(true);
        grid.attach(area, 0, 0, 1, 1);
        grid.attach(&vbar, 1, 0, 1, 1);
        grid.attach(&hbar, 0, 1, 1, 1);

        let viewport = Rc::new(Self {
            area: area.clone(),
            hbar,
            vbar,
            hadj,
            vadj,
            scaling: Cell::new(FrameScaling::Fit),
            noted: Cell::new(Noted::default()),
            update_queued: Cell::new(false),
            on_tap: RefCell::new(None),
        });

        for adjustment in [&viewport.hadj, &viewport.vadj] {
            let area = area.clone();
            adjustment.connect_value_changed(move |_| area.queue_draw());
        }
        viewport.add_touch_pan();
        (viewport, grid)
    }

    pub(crate) fn scaling(&self) -> FrameScaling {
        self.scaling.get()
    }

    pub(crate) fn set_scaling(self: &Rc<Self>, scaling: FrameScaling) {
        if self.scaling.replace(scaling) == scaling {
            return;
        }
        self.hadj.set_value(0.0);
        self.vadj.set_value(0.0);
        self.queue_update();
        self.area.queue_draw();
    }

    /// The placement the draw function uses and the input handlers repeat.
    ///
    /// `frame` is the remote frame in logical pixels. In Fit, a frame within
    /// `slack_px` of the area on both axes is drawn 1:1 instead of being
    /// rescaled by a few pixels. Call it with the same numbers from drawing and
    /// input, so the two cannot disagree.
    pub(crate) fn placement(
        self: &Rc<Self>,
        area: (f64, f64),
        frame: (f64, f64),
        slack_px: f64,
    ) -> FramePlacement {
        self.note(area, frame);
        let scaling = match self.scaling.get() {
            FrameScaling::Fit
                if (frame.0 - area.0).abs() <= slack_px && (frame.1 - area.1).abs() <= slack_px =>
            {
                FrameScaling::ActualSize
            }
            other => other,
        };
        place_frame(area, frame, scaling, (self.hadj.value(), self.vadj.value()))
    }

    /// At Actual Size touch sequences pan; the viewer's click gesture skips
    /// them, or a finger that starts a pan would press a button in the remote
    /// session at the point where it landed.
    pub(crate) fn owns_touch(&self, gesture: &gtk4::GestureClick) -> bool {
        self.scaling.get() == FrameScaling::ActualSize
            && gesture
                .device()
                .is_some_and(|device| device.source() == gdk::InputSource::Touchscreen)
    }

    /// A touch that did not move: the viewer sends a click at (x, y).
    pub(crate) fn connect_tap(&self, f: impl Fn(f64, f64) + 'static) {
        *self.on_tap.borrow_mut() = Some(Box::new(f));
    }

    /// Makes the wheel pan at Actual Size, for a viewer that forwards none.
    pub(crate) fn enable_wheel_pan(self: &Rc<Self>) {
        let controller =
            gtk4::EventControllerScroll::new(gtk4::EventControllerScrollFlags::BOTH_AXES);
        let viewport = Rc::clone(self);
        controller.connect_scroll(move |_, dx, dy| {
            if viewport.scaling.get() != FrameScaling::ActualSize {
                return glib::Propagation::Proceed;
            }
            let step = |adjustment: &Adjustment, delta: f64| {
                adjustment
                    .set_value(delta.mul_add(adjustment.step_increment(), adjustment.value()));
            };
            step(&viewport.hadj, dx);
            step(&viewport.vadj, dy);
            glib::Propagation::Stop
        });
        self.area.add_controller(controller);
    }

    /// Records what a draw saw and brings the scrollbars in step with it, later
    /// and not now: a change to the adjustments or to a bar's visibility during
    /// a snapshot queues a layout pass, which GTK warns about.
    fn note(self: &Rc<Self>, area: (f64, f64), frame: (f64, f64)) {
        let noted = Noted { area, frame };
        if self.noted.replace(noted) != noted {
            self.queue_update();
        }
    }

    fn queue_update(self: &Rc<Self>) {
        if self.update_queued.replace(true) {
            return;
        }
        let viewport = Rc::clone(self);
        glib::idle_add_local_once(move || {
            viewport.update_queued.set(false);
            viewport.update();
        });
    }

    fn bar_thickness(bar: &Scrollbar, orientation: Orientation) -> f64 {
        let (_, natural, _, _) = bar.measure(orientation, -1);
        if natural > 0 {
            f64::from(natural)
        } else {
            FALLBACK_BAR_PX
        }
    }

    fn update(&self) {
        let Noted { area, frame } = self.noted.get();
        let (show_h, show_v) = if self.scaling.get() == FrameScaling::ActualSize {
            // The bars take room from the area, so the room with no bar is the
            // area plus the bars that show now.
            let v_px = Self::bar_thickness(&self.vbar, Orientation::Horizontal);
            let h_px = Self::bar_thickness(&self.hbar, Orientation::Vertical);
            let total = (
                area.0 + if self.vbar.is_visible() { v_px } else { 0.0 },
                area.1 + if self.hbar.is_visible() { h_px } else { 0.0 },
            );
            let (show_h, show_v) = scrollbars_needed(total, frame, v_px.max(h_px));
            let page = (
                total.0 - if show_v { v_px } else { 0.0 },
                total.1 - if show_h { h_px } else { 0.0 },
            );
            Self::configure(&self.hadj, frame.0, page.0);
            Self::configure(&self.vadj, frame.1, page.1);
            (show_h, show_v)
        } else {
            (false, false)
        };
        self.hbar.set_visible(show_h);
        self.vbar.set_visible(show_v);
    }

    fn configure(adjustment: &Adjustment, frame: f64, page: f64) {
        let page = page.clamp(1.0, frame.max(1.0));
        adjustment.configure(
            adjustment.value().clamp(0.0, (frame - page).max(0.0)),
            0.0,
            frame.max(1.0),
            40.0,
            page * 0.9,
            page,
        );
    }

    fn add_touch_pan(self: &Rc<Self>) {
        let drag = gtk4::GestureDrag::new();
        drag.set_touch_only(true);
        let origin = Rc::new(Cell::new((0.0, 0.0)));
        let moved = Rc::new(Cell::new(false));

        let viewport = Rc::clone(self);
        let (origin_begin, moved_begin) = (Rc::clone(&origin), Rc::clone(&moved));
        drag.connect_drag_begin(move |gesture, _, _| {
            if viewport.scaling.get() != FrameScaling::ActualSize {
                gesture.set_state(gtk4::EventSequenceState::Denied);
                return;
            }
            origin_begin.set((viewport.hadj.value(), viewport.vadj.value()));
            moved_begin.set(false);
        });

        let viewport = Rc::clone(self);
        let (origin_update, moved_update) = (Rc::clone(&origin), Rc::clone(&moved));
        drag.connect_drag_update(move |gesture, dx, dy| {
            if viewport.scaling.get() != FrameScaling::ActualSize {
                return;
            }
            if !moved_update.get() {
                if dx.hypot(dy) <= TAP_SLOP_PX {
                    return;
                }
                moved_update.set(true);
                gesture.set_state(gtk4::EventSequenceState::Claimed);
            }
            let (h0, v0) = origin_update.get();
            viewport.hadj.set_value(h0 - dx);
            viewport.vadj.set_value(v0 - dy);
        });

        let viewport = Rc::clone(self);
        drag.connect_drag_end(move |gesture, dx, dy| {
            if viewport.scaling.get() != FrameScaling::ActualSize
                || moved.get()
                || dx.hypot(dy) > TAP_SLOP_PX
            {
                return;
            }
            if let (Some((x, y)), Some(tap)) =
                (gesture.start_point(), viewport.on_tap.borrow().as_ref())
            {
                tap(x, y);
            }
        });
        self.area.add_controller(drag);
    }
}
