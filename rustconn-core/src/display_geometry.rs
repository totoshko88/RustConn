//! Pure display-geometry math for embedded protocol viewers (GUI-free).
//!
//! Given the on-screen area a panel/widget occupies, [`desktop_request_for_area`]
//! computes the remote desktop resolution and DPI scale to request so that the
//! remote never drops below a minimum resolution and a small window shows a
//! full, dense desktop with a normal-sized cursor.
//!
//! This module is deliberately free of GTK/libadwaita/VTE so the logic stays
//! testable and the `rustconn-core` crate boundary holds (see project rules).

/// Remote desktop resolution and DPI scale to request for a given on-screen area.
///
/// `width`/`height` are always even (RDP requires even dimensions) and non-zero
/// for any non-zero input area.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DesktopRequest {
    /// Requested remote desktop width in device pixels (even, non-zero).
    pub width: u32,
    /// Requested remote desktop height in device pixels (even, non-zero).
    pub height: u32,
    /// Requested remote DPI scale as a percentage (`100` == 100%).
    pub scale_percent: u16,
}

/// Largest DPI scale percentage the embedded clients support.
///
/// The Display Control (MS-RDPEDISP) / client scaling path is validated up to
/// 300%; requesting more offers no legibility gain and risks server rejection.
const SCALE_CEILING_PERCENT: u16 = 300;

/// Largest side a small-window request may have.
///
/// The RDP and VNC callers apply their own, lower limits afterwards; this one
/// only keeps a degenerate pane (a few pixels by thousands) from asking for an
/// absurd desktop.
const MAX_REQUEST_SIDE: u32 = 8192;

/// Computes the remote desktop resolution and DPI scale to request for an area.
///
/// `device_w`/`device_h` are the **device-pixel** dimensions of the panel/widget
/// (logical CSS size × display scale factor), `min_w`/`min_h` the smallest
/// resolution the client will request (e.g. `640`x`480` for RDP), and
/// `base_scale_percent` the configured DPI scale as a percentage (e.g. `100`
/// for Auto, `200` on a 2× display).
///
/// The decision hinges on the widget's **logical** size (`device ÷ base`), i.e.
/// the window the user actually sees — a small window on a HiDPI display still
/// has a large device-pixel area, so keying on device pixels would misclassify
/// it.
///
/// - **Comfortable window** (logical ≥ minimum): request the full device
///   resolution at the display DPI, so a HiDPI screen gets a crisp full-scale
///   desktop (the "Native"/retina behaviour from #207). The DPI is capped at
///   [`SCALE_CEILING_PERCENT`].
/// - **Small window** (logical < minimum): request the logical size scaled up by
///   one real-valued factor for both axes, the smallest that lifts each side to
///   its minimum (`max(min_w / logical_w, min_h / logical_h)`), at a **fixed
///   100% DPI**. The request keeps the pane's aspect ratio, so the viewer
///   downscales it into the pane without black bars; the server renders a
///   normal-sized cursor and UI, everything appears small (dense), and no
///   reconnect is needed. A side that would pass 8192 pixels is capped there
///   and the other side scaled with it, as far as its minimum allows; only
///   such an extreme pane gets bars.
///
/// The result is always at or above the minimum resolution.
///
/// # Panics
///
/// Never panics for any input; all arithmetic is saturating and infallible.
#[must_use]
pub fn desktop_request_for_area(
    device_w: u32,
    device_h: u32,
    min_w: u32,
    min_h: u32,
    base_scale_percent: u16,
) -> DesktopRequest {
    let base = u32::from(base_scale_percent).max(1);

    // Recover the widget's logical (CSS) size. The "too small" test is about the
    // logical window the user sees, not the device-pixel count.
    let logical_w = device_w.saturating_mul(100) / base;
    let logical_h = device_h.saturating_mul(100) / base;

    if logical_w >= min_w && logical_h >= min_h {
        // Comfortable window: full device resolution at the display DPI (retina),
        // capped at the ceiling for safety.
        let scale = base.min(u32::from(SCALE_CEILING_PERCENT));
        return DesktopRequest {
            width: round_up_to_even(device_w),
            height: round_up_to_even(device_h),
            scale_percent: u16::try_from(scale).unwrap_or(SCALE_CEILING_PERCENT),
        };
    }

    // Small window: request a >= minimum desktop at 100% DPI (normal cursor/UI).
    // The viewer downscales the larger frame into the window → dense, small content.
    let (width, height) = small_window_request(logical_w, logical_h, min_w, min_h);
    DesktopRequest {
        width,
        height,
        scale_percent: 100,
    }
}

/// The small-window request: `logical` scaled by one factor for both axes so
/// that each side reaches its minimum, each side capped at
/// [`MAX_REQUEST_SIDE`], rounded up to even.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "both sides are clamped to [min, MAX_REQUEST_SIDE] before the cast"
)]
fn small_window_request(logical_w: u32, logical_h: u32, min_w: u32, min_h: u32) -> (u32, u32) {
    // A zero side has no aspect to keep; the minimum is all there is.
    if logical_w == 0 || logical_h == 0 {
        return (round_up_to_even(min_w), round_up_to_even(min_h));
    }
    let (lw, lh) = (f64::from(logical_w), f64::from(logical_h));
    let factor = (f64::from(min_w) / lw).max(f64::from(min_h) / lh).max(1.0);
    let ceiling = f64::from(MAX_REQUEST_SIDE);
    // Shrink the factor so the longer side stays under the ceiling; the shorter
    // side may then fall under its minimum, which wins (bars are unavoidable).
    let factor = factor.min(ceiling / lw.max(lh));
    let side = |logical: f64, min: u32| {
        let upper = ceiling.max(f64::from(min));
        // The epsilon keeps float error (640 / 173 * 173 = 640.000…1) from
        // pushing the minimum-defining side one pixel past its minimum.
        (logical
            .mul_add(factor, -1e-6)
            .ceil()
            .clamp(f64::from(min), upper)) as u32
    };
    (
        round_up_to_even(side(lw, min_w)),
        round_up_to_even(side(lh, min_h)),
    )
}

/// Smallest desktop an embedded VNC viewer asks for.
pub const VNC_MIN_WIDTH: u32 = 320;
/// See [`VNC_MIN_WIDTH`].
pub const VNC_MIN_HEIGHT: u32 = 240;
/// vnc-rs refuses larger framebuffers (`limits::MAX_DIMENSION`).
pub const VNC_MAX_SIDE: u32 = 8192;
/// vnc-rs refuses larger framebuffers (`limits::MAX_PIXELS`).
pub const VNC_MAX_PIXELS: u64 = 8_294_400;

/// Minimum change in a viewer's *logical* (CSS) size, in pixels, before a settled
/// resize issues a new remote-size request.
///
/// A size change can nudge the widget's allocation by a few pixels (toolbar
/// reflow, tab re-measure). Without this dead zone that nudge reads as a fresh
/// resize and requests another size, which nudges again: an endless ping-pong.
/// Shared by the RDP and VNC viewers.
pub const RESIZE_HYSTERESIS_CSS_PX: u32 = 48;

/// The desktop size to ask a VNC server for, so that its desktop fills an area
/// of `logical_width` x `logical_height` at `scale` device pixels per logical
/// pixel (the connection's display-scale override).
///
/// RFB has no DPI channel, so unlike [`desktop_request_for_area`] a small area
/// gets a small desktop rather than a scaled-up one. The result fits the vnc-rs
/// limits with the aspect ratio kept.
#[must_use]
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "the factor shrinks both sides under 8192, which fits u16; inputs are non-negative"
)]
pub fn vnc_desktop_request(logical_width: u32, logical_height: u32, scale: f64) -> (u16, u16) {
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let side = |logical: u32, min: u32| (f64::from(logical) * scale).floor().max(f64::from(min));
    let width = side(logical_width, VNC_MIN_WIDTH);
    let height = side(logical_height, VNC_MIN_HEIGHT);
    // One factor for both sides keeps the aspect ratio inside the vnc-rs limits.
    let max_side = f64::from(VNC_MAX_SIDE);
    let shrink = (max_side / width)
        .min(max_side / height)
        .min((VNC_MAX_PIXELS as f64 / (width * height)).sqrt())
        .min(1.0);
    (
        (width * shrink).floor() as u16,
        (height * shrink).floor() as u16,
    )
}

/// Whether a settled viewer size differs enough from the last *requested* size
/// to ask the server again. `threshold` is in the same unit as the sizes.
///
/// The baseline is the last request, not the size the server reports: a server
/// that refused a size would otherwise be asked again on every drag step.
#[must_use]
pub fn resize_exceeds_hysteresis(last: (u32, u32), new: (u32, u32), threshold: u32) -> bool {
    last.0.abs_diff(new.0) >= threshold || last.1.abs_diff(new.1) >= threshold
}

/// How an embedded viewer fits a remote frame into its drawing area.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FrameScaling {
    /// The whole frame, scaled into the area, aspect ratio kept.
    #[default]
    Fit,
    /// One frame pixel per logical pixel; the rest is reached by panning.
    ActualSize,
}

/// Where a frame is drawn in an area, in the area's logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FramePlacement {
    /// Area pixels per frame pixel.
    pub scale: f64,
    /// Where the frame's top-left corner lands; negative once panned.
    pub origin_x: f64,
    /// See [`Self::origin_x`].
    pub origin_y: f64,
}

/// Places `frame` (logical px) in `area`.
///
/// `pan` is how far Actual Size has moved into the frame; it is clamped, and an
/// axis on which the frame fits is centred instead. One function serves drawing
/// and input, so they cannot disagree.
#[must_use]
pub fn place_frame(
    area: (f64, f64),
    frame: (f64, f64),
    scaling: FrameScaling,
    pan: (f64, f64),
) -> FramePlacement {
    let ((area_w, area_h), (frame_w, frame_h)) = (area, frame);
    if area_w <= 0.0 || area_h <= 0.0 || frame_w <= 0.0 || frame_h <= 0.0 {
        return FramePlacement {
            scale: 1.0,
            origin_x: 0.0,
            origin_y: 0.0,
        };
    }
    let scale = match scaling {
        FrameScaling::Fit => (area_w / frame_w).min(area_h / frame_h),
        FrameScaling::ActualSize => 1.0,
    };
    let axis = |area: f64, frame: f64, pan: f64| {
        let drawn = frame * scale;
        if drawn <= area {
            (area - drawn) / 2.0
        } else {
            -pan.clamp(0.0, drawn - area)
        }
    };
    FramePlacement {
        scale,
        origin_x: axis(area_w, frame_w, pan.0),
        origin_y: axis(area_h, frame_h, pan.1),
    }
}

impl FramePlacement {
    /// The frame point (logical px) under an area point, clamped to the frame's
    /// extent. Callers convert to remote pixels and clamp to the last pixel.
    #[must_use]
    pub fn frame_point(self, x: f64, y: f64, frame: (f64, f64)) -> (f64, f64) {
        (
            ((x - self.origin_x) / self.scale).clamp(0.0, frame.0),
            ((y - self.origin_y) / self.scale).clamp(0.0, frame.1),
        )
    }
}

/// Which scrollbars Actual Size needs: `(horizontal, vertical)`.
///
/// `total` is the room the viewer has when no scrollbar is shown and `bar` the
/// thickness of one. A bar takes room from the other axis, so showing one can
/// call for the other; the answer depends on `total` only, never on which bars
/// are showing now, so it cannot flip back and forth as they appear.
#[must_use]
pub fn scrollbars_needed(total: (f64, f64), frame: (f64, f64), bar: f64) -> (bool, bool) {
    let (mut horizontal, mut vertical) = (frame.0 > total.0, frame.1 > total.1);
    if horizontal && !vertical {
        vertical = frame.1 > total.1 - bar;
    }
    if vertical && !horizontal {
        horizontal = frame.0 > total.0 - bar;
    }
    (horizontal, vertical)
}

/// The state of the window a viewer sits in, as far as its size is concerned.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WindowMode {
    /// The window covers the screen.
    pub fullscreen: bool,
    /// The window is maximized.
    pub maximized: bool,
}

impl WindowMode {
    const fn is_normal(self) -> bool {
        !self.fullscreen && !self.maximized
    }
}

/// Tells a viewer that its window jumped to fullscreen or maximized, or back.
///
/// The viewer can then ask the server for the new desktop size at once instead
/// of after the drag debounce. Leaving the state, the viewer can pass through sizes on its way back (a sidebar
/// sliding in, a compositor animation). The size it had before the jump is where it
/// ends up, so that size is the one to ask for.
#[derive(Debug, Clone, Default)]
pub struct WindowJump {
    mode: Option<WindowMode>,
    last_size: Option<(u32, u32)>,
    size_before: Option<(u32, u32)>,
}

impl WindowJump {
    /// Records a resize to `size` with the window in `mode`. Returns the size to
    /// ask for now when the window changed state since the last call, and `None`
    /// for an ordinary resize, which waits for the debounce.
    pub fn on_resize(&mut self, mode: WindowMode, size: (u32, u32)) -> Option<(u32, u32)> {
        let previous_size = self.last_size.replace(size);
        let previous_mode = self.mode.replace(mode)?;
        if previous_mode == mode {
            return None;
        }
        if previous_mode.is_normal() {
            self.size_before = previous_size;
            Some(size)
        } else if mode.is_normal() {
            Some(self.size_before.take().unwrap_or(size))
        } else {
            Some(size)
        }
    }
}

/// Rounds `value` up to the nearest even number.
///
/// Returns `0` only for a `0` input; any non-zero input yields at least `2`.
/// RDP requires even desktop dimensions, and a zero dimension is never valid.
fn round_up_to_even(value: u32) -> u32 {
    if value == 0 {
        return 0;
    }
    value.saturating_add(1) & !1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn aspect(w: u32, h: u32) -> f64 {
        f64::from(w) / f64::from(h)
    }

    const NORMAL: WindowMode = WindowMode {
        fullscreen: false,
        maximized: false,
    };
    const FULLSCREEN: WindowMode = WindowMode {
        fullscreen: true,
        maximized: false,
    };
    const MAXIMIZED: WindowMode = WindowMode {
        fullscreen: false,
        maximized: true,
    };

    /// The maintainer's log: into fullscreen in one step, back out while the
    /// sidebar slides in, 1773 down to 1443 wide.
    #[test]
    fn a_fullscreen_round_trip_asks_once_each_way_for_the_final_size() {
        let mut jump = WindowJump::default();
        assert_eq!(jump.on_resize(NORMAL, (1443, 1096)), None);
        assert_eq!(jump.on_resize(FULLSCREEN, (2304, 1440)), Some((2304, 1440)));
        assert_eq!(jump.on_resize(NORMAL, (1773, 1096)), Some((1443, 1096)));
        for width in [1575, 1504, 1470, 1455, 1446, 1443] {
            assert_eq!(jump.on_resize(NORMAL, (width, 1096)), None);
        }
    }

    #[test]
    fn ordinary_resizes_wait_for_the_debounce() {
        let mut jump = WindowJump::default();
        for size in [(800, 600), (820, 600), (900, 640)] {
            assert_eq!(jump.on_resize(NORMAL, size), None);
        }
        assert_eq!(jump.on_resize(FULLSCREEN, (2304, 1440)), Some((2304, 1440)));
        assert_eq!(jump.on_resize(FULLSCREEN, (2304, 1400)), None);
    }

    #[test]
    fn maximize_and_fullscreen_from_maximized_keep_the_normal_size() {
        let mut jump = WindowJump::default();
        jump.on_resize(NORMAL, (1000, 700));
        assert_eq!(jump.on_resize(MAXIMIZED, (2304, 1400)), Some((2304, 1400)));
        // Maximized to fullscreen and back: the current size, since the size
        // before is the normal one, kept for leaving both.
        assert_eq!(jump.on_resize(FULLSCREEN, (2304, 1440)), Some((2304, 1440)));
        assert_eq!(jump.on_resize(MAXIMIZED, (2304, 1400)), Some((2304, 1400)));
        assert_eq!(jump.on_resize(NORMAL, (1100, 700)), Some((1000, 700)));
        // Only once: a later jump back records afresh.
        assert_eq!(jump.on_resize(MAXIMIZED, (2304, 1400)), Some((2304, 1400)));
        assert_eq!(jump.on_resize(NORMAL, (1100, 700)), Some((1100, 700)));
    }

    /// A viewer created in fullscreen has no size from before.
    #[test]
    fn a_viewer_born_in_fullscreen_asks_for_its_size_on_leaving() {
        let mut jump = WindowJump::default();
        assert_eq!(jump.on_resize(FULLSCREEN, (2304, 1440)), None);
        assert_eq!(jump.on_resize(NORMAL, (1443, 1096)), Some((1443, 1096)));
    }

    #[test]
    fn narrow_pane_keeps_its_aspect_ratio() {
        // The maintainer's log: 173x920 used to become 640x2760 (aspect 0.232
        // against the pane's 0.188), leaving ~174 px of black bars.
        let req = desktop_request_for_area(173, 920, 640, 480, 100);
        assert_eq!((req.width, req.height, req.scale_percent), (640, 3404, 100));
        assert!((aspect(req.width, req.height) - aspect(173, 920)).abs() < 0.001);
        let req = desktop_request_for_area(584, 942, 640, 480, 100);
        assert_eq!((req.width, req.height), (640, 1034));
    }

    #[test]
    fn short_wide_pane_keeps_its_aspect_ratio() {
        let req = desktop_request_for_area(1200, 300, 640, 480, 100);
        assert_eq!((req.width, req.height, req.scale_percent), (1920, 480, 100));
    }

    #[test]
    fn pane_at_the_minimum_is_requested_unchanged() {
        let req = desktop_request_for_area(640, 480, 640, 480, 100);
        assert_eq!((req.width, req.height, req.scale_percent), (640, 480, 100));
        // One side short: only as much scaling as that side needs.
        let req = desktop_request_for_area(638, 2000, 640, 480, 100);
        assert_eq!((req.width, req.height), (640, 2008));
    }

    #[test]
    fn extreme_pane_stops_at_the_ceiling() {
        // 640 / 20 = 32× would ask for 640x64000; the height stops at 8192 and
        // the width cannot shrink below its minimum, so bars are unavoidable.
        let req = desktop_request_for_area(20, 2000, 640, 480, 100);
        assert_eq!((req.width, req.height, req.scale_percent), (640, 8192, 100));
        let req = desktop_request_for_area(2000, 20, 640, 480, 100);
        assert_eq!((req.width, req.height), (8192, 480));
    }

    #[test]
    fn vnc_request_follows_the_window_exactly() {
        assert_eq!(vnc_desktop_request(1366, 700, 1.0), (1366, 700));
        assert_eq!(vnc_desktop_request(390, 844, 1.0), (390, 844));
        assert_eq!(vnc_desktop_request(1280, 800, 2.0), (2560, 1600));
    }

    #[test]
    fn vnc_request_keeps_the_minimum() {
        assert_eq!(vnc_desktop_request(200, 100, 1.0), (320, 240));
        assert_eq!(vnc_desktop_request(0, 0, 1.0), (320, 240));
    }

    #[test]
    fn vnc_request_stays_inside_the_vnc_rs_limits() {
        let (w, h) = vnc_desktop_request(5000, 5000, 1.0);
        assert!(u32::from(w) <= VNC_MAX_SIDE && u32::from(h) <= VNC_MAX_SIDE);
        assert!(u64::from(w) * u64::from(h) <= VNC_MAX_PIXELS);
        assert_eq!(w, h, "the aspect ratio is kept");
        let (w, h) = vnc_desktop_request(100_000, 400, 1.0);
        assert!(u32::from(w) <= VNC_MAX_SIDE && u32::from(h) <= VNC_MAX_SIDE);
    }

    #[test]
    fn vnc_request_ignores_a_nonsense_scale() {
        assert_eq!(vnc_desktop_request(800, 600, f64::NAN), (800, 600));
        assert_eq!(vnc_desktop_request(800, 600, 0.0), (800, 600));
    }

    #[test]
    fn hysteresis_is_measured_from_the_last_request() {
        assert!(!resize_exceeds_hysteresis((1000, 700), (1020, 710), 48));
        assert!(resize_exceeds_hysteresis((1000, 700), (1048, 700), 48));
        assert!(resize_exceeds_hysteresis((1000, 700), (1000, 640), 48));
    }

    #[test]
    fn fit_centres_and_keeps_the_aspect_ratio() {
        let p = place_frame(
            (1000.0, 500.0),
            (500.0, 500.0),
            FrameScaling::Fit,
            (0.0, 0.0),
        );
        assert!((p.scale - 1.0).abs() < 1e-9);
        assert!((p.origin_x - 250.0).abs() < 1e-9);
        assert!(p.origin_y.abs() < 1e-9);
        let p = place_frame(
            (800.0, 600.0),
            (1600.0, 1200.0),
            FrameScaling::Fit,
            (9.0, 9.0),
        );
        assert!((p.scale - 0.5).abs() < 1e-9);
        assert!(
            p.origin_x.abs() < 1e-9 && p.origin_y.abs() < 1e-9,
            "pan is ignored in Fit"
        );
    }

    #[test]
    fn actual_size_centres_a_small_frame_and_clamps_the_pan() {
        let small = place_frame(
            (800.0, 600.0),
            (400.0, 300.0),
            FrameScaling::ActualSize,
            (50.0, 50.0),
        );
        assert!((small.origin_x - 200.0).abs() < 1e-9 && (small.origin_y - 150.0).abs() < 1e-9);
        let big = place_frame(
            (800.0, 600.0),
            (1000.0, 700.0),
            FrameScaling::ActualSize,
            (50.0, 0.0),
        );
        assert!((big.origin_x + 50.0).abs() < 1e-9 && big.origin_y.abs() < 1e-9);
        let far = place_frame(
            (800.0, 600.0),
            (1000.0, 700.0),
            FrameScaling::ActualSize,
            (9999.0, -5.0),
        );
        assert!(
            (far.origin_x + 200.0).abs() < 1e-9,
            "pan stops at the frame's edge"
        );
        assert!(
            far.origin_y.abs() < 1e-9,
            "a negative pan stops at the start"
        );
    }

    #[test]
    fn frame_point_inverts_the_placement() {
        let frame = (1000.0, 700.0);
        let p = place_frame(
            (800.0, 600.0),
            frame,
            FrameScaling::ActualSize,
            (120.0, 40.0),
        );
        let (x, y) = p.frame_point(10.0, 20.0, frame);
        assert!((x - 130.0).abs() < 1e-9 && (y - 60.0).abs() < 1e-9);
        let (x, y) = p.frame_point(-10_000.0, 10_000.0, frame);
        assert!(
            x.abs() < 1e-9 && (y - 700.0).abs() < 1e-9,
            "clamped into the frame"
        );
    }

    #[test]
    fn scrollbars_follow_the_overflow_without_flapping() {
        assert_eq!(
            scrollbars_needed((800.0, 600.0), (700.0, 500.0), 12.0),
            (false, false)
        );
        assert_eq!(
            scrollbars_needed((800.0, 600.0), (900.0, 500.0), 12.0),
            (true, false)
        );
        assert_eq!(
            scrollbars_needed((800.0, 600.0), (700.0, 900.0), 12.0),
            (false, true)
        );
        // The horizontal bar eats 12 px of height, which the frame no longer fits.
        assert_eq!(
            scrollbars_needed((800.0, 600.0), (900.0, 595.0), 12.0),
            (true, true)
        );
        assert_eq!(
            scrollbars_needed((800.0, 600.0), (795.0, 900.0), 12.0),
            (true, true)
        );
    }
}
