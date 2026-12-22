//! UI helpers for embedded RDP widget
//!
//! This module contains utility functions for:
//! - Coordinate transformation (widget ↔ RDP)
//! - Status overlay drawing

use std::cell::RefCell;
use std::rc::Rc;

use super::types::{RdpConfig, RdpConnectionState};
use crate::i18n::i18n;

/// Transforms widget coordinates to RDP framebuffer coordinates.
///
/// The same placement the draw function uses, so a click lands on the pixel it
/// was aimed at in Fit and at Actual Size alike, panned or not. `widget` is the
/// drawing area and `rdp` the framebuffer, both in the units the caller keeps
/// (logical and device pixels); the result is clamped to the framebuffer.
#[must_use]
pub(super) fn widget_to_rdp(
    viewport: &Rc<crate::frame_viewport::FrameViewport>,
    area: &gtk4::DrawingArea,
    config: &Rc<RefCell<Option<RdpConfig>>>,
    point: (f64, f64),
    widget: (f64, f64),
    rdp: (f64, f64),
) -> (f64, f64) {
    let effective_scale = config.borrow().as_ref().map_or(1.0, |c| {
        c.scale_override
            .resolved_scale(super::widget_fractional_scale(area))
    });
    // The frame in logical pixels, as the draw function sees it.
    let frame = (rdp.0 / effective_scale, rdp.1 / effective_scale);
    let placement = viewport.placement(widget, frame, f64::from(super::DESKTOP_MATCH_SLACK_PX));
    let (x, y) = placement.frame_point(point.0, point.1, frame);
    (
        (x * effective_scale).clamp(0.0, (rdp.0 - 1.0).max(0.0)),
        (y * effective_scale).clamp(0.0, (rdp.1 - 1.0).max(0.0)),
    )
}

/// Converts GTK button number to RDP button mask bit
///
/// GTK buttons: 1=left, 2=middle, 3=right
/// RDP mask bits: 0x01=left, 0x02=right, 0x04=middle
#[must_use]
pub const fn gtk_button_to_rdp_mask(gtk_button: u32) -> u8 {
    match gtk_button {
        1 => 0x01, // Left
        2 => 0x04, // Middle
        3 => 0x02, // Right
        _ => 0x00,
    }
}

/// GTK buttons forwarded to the server: left, middle, right, back, forward.
pub const FORWARDED_BUTTONS: [u32; 5] = [1, 2, 3, 8, 9];
/// Whether a GTK button has an RDP counterpart; any other is not forwarded.
#[must_use]
pub const fn is_forwarded_button(gtk_button: u32) -> bool {
    matches!(gtk_button, 1 | 2 | 3 | 8 | 9)
}
/// Converts GTK button number to RDP button number for IronRDP input
///
/// GTK buttons: 1=left, 2=middle, 3=right, 8=back (X1), 9=forward (X2)
/// Mapped to values that `gdk_button_to_ironrdp` in rustconn-core expects:
/// 1=left, 2=right, 3=middle, 4=X1 (back), 5=X2 (forward)
#[must_use]
pub const fn gtk_button_to_rdp_button(gtk_button: u32) -> u8 {
    match gtk_button {
        1 => 1, // Left
        2 => 3, // Middle (GTK 2 → RDP 3)
        3 => 2, // Right (GTK 3 → RDP 2)
        8 => 4, // Back (GTK 8 → X1, mapped in core as 4)
        9 => 5, // Forward (GTK 9 → X2, mapped in core as 5)
        _ => 1,
    }
}

/// Draws the status overlay on the RDP widget
///
/// This shows connection status, host information, and hints to the user.
/// Used when not rendering framebuffer (external mode, connecting, etc.)
#[expect(
    clippy::too_many_arguments,
    reason = "function parameters mirror upstream API or struct fields 1:1; bundling into a struct only restates the field list"
)]
pub fn draw_status_overlay(
    cr: &gtk4::cairo::Context,
    width: i32,
    height: i32,
    current_state: RdpConnectionState,
    embedded: bool,
    config: &Rc<RefCell<Option<RdpConfig>>>,
    _rdp_width: &Rc<RefCell<u32>>,
    _rdp_height: &Rc<RefCell<u32>>,
) {
    cr.select_font_face(
        "Sans",
        gtk4::cairo::FontSlant::Normal,
        gtk4::cairo::FontWeight::Normal,
    );

    let center_y = f64::from(height) / 2.0 - 40.0;

    // Protocol icon (circle with "R" for RDP)
    let icon_color = match current_state {
        RdpConnectionState::Connected => (0.3, 0.6, 0.4), // Green
        RdpConnectionState::Connecting => (0.5, 0.5, 0.3), // Yellow
        RdpConnectionState::Error => (0.6, 0.3, 0.3),     // Red
        RdpConnectionState::Disconnected => (0.3, 0.5, 0.7), // Blue
    };
    cr.set_source_rgb(icon_color.0, icon_color.1, icon_color.2);
    cr.arc(
        f64::from(width) / 2.0,
        center_y,
        40.0,
        0.0,
        2.0 * std::f64::consts::PI,
    );
    let _ = cr.fill();

    // "R" letter in circle
    cr.set_source_rgb(1.0, 1.0, 1.0);
    cr.set_font_size(32.0);
    if let Ok(extents) = cr.text_extents("R") {
        cr.move_to(
            f64::from(width) / 2.0 - extents.width() / 2.0,
            center_y + extents.height() / 2.0,
        );
        let _ = cr.show_text("R");
    }

    // Host name
    let config_ref = config.borrow();
    let no_connection = i18n("No connection");
    let host = config_ref
        .as_ref()
        .map_or(no_connection.as_str(), |c| c.host.as_str());

    let (_, fg) = crate::utils::placeholder_surface_colors();
    cr.set_source_rgb(fg.0, fg.1, fg.2);
    cr.set_font_size(18.0);
    if let Ok(extents) = cr.text_extents(host) {
        cr.move_to((f64::from(width) - extents.width()) / 2.0, center_y + 70.0);
        let _ = cr.show_text(host);
    }

    // Status message
    cr.set_font_size(13.0);
    // Each state carries a leading glyph as well as a colour, so the status is
    // legible in grayscale / with colour-vision deficiency where the RGB tint
    // alone would be ambiguous (HIG: status is never conveyed by colour alone).
    // The glyph is a bare symbol, not a translatable string, so it is prefixed
    // outside i18n(); extents are measured on the composed line, keeping the
    // text centred.
    let (status_glyph, status_text, status_color) = match current_state {
        RdpConnectionState::Disconnected => {
            if config_ref.is_some() {
                ("✕", i18n("Session ended"), (0.8, 0.4, 0.4))
            } else {
                ("○", i18n("No connection configured"), (0.5, 0.5, 0.5))
            }
        }
        RdpConnectionState::Connecting => {
            // The wording stays technology-neutral for both paths on purpose:
            // "IronRDP" / "FreeRDP" is an implementation detail the user did not
            // choose and cannot act on, and the embedded path can silently fall
            // back from one to the other mid-connect. "Starting RDP…" describes
            // what is happening in terms of the protocol they picked.
            let _ = embedded;
            ("…", i18n("Starting RDP…"), (0.8, 0.8, 0.6))
        }
        RdpConnectionState::Connected => {
            if embedded {
                ("✓", i18n("Connected"), (0.6, 0.8, 0.6))
            } else {
                (
                    "✓",
                    i18n("RDP session running in external window"),
                    (0.6, 0.8, 0.6),
                )
            }
        }
        RdpConnectionState::Error => ("⚠", i18n("Connection failed"), (0.8, 0.4, 0.4)),
    };
    let status_line = format!("{status_glyph}  {status_text}");

    cr.set_source_rgb(status_color.0, status_color.1, status_color.2);
    if let Ok(extents) = cr.text_extents(&status_line) {
        cr.move_to((f64::from(width) - extents.width()) / 2.0, center_y + 100.0);
        let _ = cr.show_text(&status_line);
    }

    // Hint for external mode
    if current_state == RdpConnectionState::Connected && !embedded {
        cr.set_source_rgb(0.6, 0.6, 0.6);
        cr.set_font_size(11.0);
        let hint = i18n("Switch to the external window to interact with the session");
        if let Ok(extents) = cr.text_extents(&hint) {
            cr.move_to((f64::from(width) - extents.width()) / 2.0, center_y + 125.0);
            let _ = cr.show_text(&hint);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The formula `transform_widget_to_rdp` used before Actual Size existed,
    /// kept as the reference the shared placement must keep matching in Fit.
    fn reference_transform(x: f64, y: f64, widget: (f64, f64), rdp: (f64, f64)) -> (f64, f64) {
        let scale = (widget.0 / rdp.0).min(widget.1 / rdp.1);
        let offset_x = rdp.0.mul_add(-scale, widget.0) / 2.0;
        let offset_y = rdp.1.mul_add(-scale, widget.1) / 2.0;
        (
            ((x - offset_x) / scale).clamp(0.0, rdp.0 - 1.0),
            ((y - offset_y) / scale).clamp(0.0, rdp.1 - 1.0),
        )
    }

    #[test]
    fn fit_placement_matches_the_old_transform() {
        use rustconn_core::display_geometry::{FrameScaling, place_frame};

        let sizes = [
            (1920.0, 1080.0),
            (800.0, 600.0),
            (3840.0, 2160.0),
            (1000.0, 1000.0),
            (390.0, 844.0),
            (1366.0, 700.0),
        ];
        for widget in sizes {
            for rdp in sizes {
                for point in [
                    (0.0, 0.0),
                    (100.0, 100.0),
                    (widget.0 - 1.0, widget.1 / 2.0),
                    (-50.0, 9000.0),
                ] {
                    let placement = place_frame(widget, rdp, FrameScaling::Fit, (0.0, 0.0));
                    let (fx, fy) = placement.frame_point(point.0, point.1, rdp);
                    let new = (fx.clamp(0.0, rdp.0 - 1.0), fy.clamp(0.0, rdp.1 - 1.0));
                    let old = reference_transform(point.0, point.1, widget, rdp);
                    assert!(
                        (new.0 - old.0).abs() < 1e-6 && (new.1 - old.1).abs() < 1e-6,
                        "{widget:?} {rdp:?} {point:?}: {new:?} vs {old:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn test_gtk_button_to_rdp_mask() {
        assert_eq!(gtk_button_to_rdp_mask(1), 0x01); // Left
        assert_eq!(gtk_button_to_rdp_mask(2), 0x04); // Middle
        assert_eq!(gtk_button_to_rdp_mask(3), 0x02); // Right
        assert_eq!(gtk_button_to_rdp_mask(4), 0x00); // Unknown
    }

    #[test]
    fn test_gtk_button_to_rdp_button() {
        assert_eq!(gtk_button_to_rdp_button(1), 1); // Left → Left
        assert_eq!(gtk_button_to_rdp_button(2), 3); // Middle → Middle (RDP 3)
        assert_eq!(gtk_button_to_rdp_button(3), 2); // Right → Right (RDP 2)
        assert_eq!(gtk_button_to_rdp_button(8), 4); // Back → X1
        assert_eq!(gtk_button_to_rdp_button(9), 5); // Forward → X2
        assert_eq!(gtk_button_to_rdp_button(99), 1); // Unknown → Left (fallback)
    }
    #[test]
    fn forwarded_buttons_match_the_rdp_mapping() {
        for button in FORWARDED_BUTTONS {
            assert!(is_forwarded_button(button));
        }
        // Buttons 4-7 are scroll and tilt in X11 terms; 10+ are extra buttons.
        for button in [0, 4, 5, 6, 7, 10, 99] {
            assert!(!is_forwarded_button(button));
        }
    }
}
