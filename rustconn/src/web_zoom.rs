//! Zoom state of the embedded Web viewer: Fit or a level the user chose.
//!
//! Pure on purpose, and outside the `web-embedded` module tree, so the tests run
//! on a host without WebKitGTK. `embedded_web` owns the WebView and applies the
//! level this module computes.

/// Pages are taken to be laid out for about this width; a narrower panel zooms
/// out proportionally in Fit (the heuristic `connect_autofit_zoom` always had).
const FIT_REFERENCE_WIDTH: f64 = 1024.0;

/// Smallest level Fit picks, and the smallest the zoom buttons reach.
const MIN_LEVEL: f64 = 0.3;

/// How far a saved level may stray from 1.0 and still mean "no zoom chosen".
const SAVED_DEFAULT_TOLERANCE: f64 = 0.01;

/// How the Web viewer decides its zoom.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(
    not(feature = "web-embedded"),
    allow(dead_code, reason = "used by embedded_web, which needs WebKitGTK")
)]
pub(crate) enum WebZoom {
    /// Follows the panel width; what is saved for it is 1.0.
    Fit,
    /// Chosen by the user: zoom buttons, Ctrl±, Ctrl+0, Actual Size.
    Fixed(f64),
}

#[cfg_attr(
    not(feature = "web-embedded"),
    allow(dead_code, reason = "used by embedded_web, which needs WebKitGTK")
)]
impl WebZoom {
    /// The mode a session starts in, from the connection's saved zoom.
    pub(crate) fn from_saved(level: f64) -> Self {
        if (level - 1.0).abs() < SAVED_DEFAULT_TOLERANCE {
            Self::Fit
        } else {
            Self::Fixed(level)
        }
    }

    /// The level to show in a panel `panel_width` logical pixels wide.
    pub(crate) fn level(self, panel_width: f64) -> f64 {
        match self {
            Self::Fit => fit_level(panel_width),
            Self::Fixed(level) => level,
        }
    }

    /// The Actual Size toggle is pressed exactly at a fixed 100 %.
    pub(crate) fn is_actual_size(self) -> bool {
        matches!(self, Self::Fixed(level) if (level - 1.0).abs() < SAVED_DEFAULT_TOLERANCE)
    }

    /// What `WebConfig::zoom_level` stores. Never the level Fit computed: a
    /// profile saved from a narrow panel would open zoomed out in a wide one.
    pub(crate) fn saved(self) -> f64 {
        match self {
            Self::Fit => 1.0,
            Self::Fixed(level) => level,
        }
    }
}

/// The zoom Fit picks for a panel `panel_width` logical pixels wide: 1.0 from
/// 1024 px up, proportionally less below, in steps of 0.1, never under 0.3.
#[cfg_attr(
    not(feature = "web-embedded"),
    allow(dead_code, reason = "used by embedded_web, which needs WebKitGTK")
)]
pub(crate) fn fit_level(panel_width: f64) -> f64 {
    if panel_width <= 0.0 {
        return 1.0;
    }
    ((panel_width / FIT_REFERENCE_WIDTH).clamp(MIN_LEVEL, 1.0) * 10.0).round() / 10.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_is_full_size_in_a_wide_panel_and_shrinks_in_a_narrow_one() {
        assert!((fit_level(1920.0) - 1.0).abs() < 1e-9);
        assert!((fit_level(1024.0) - 1.0).abs() < 1e-9);
        assert!((fit_level(512.0) - 0.5).abs() < 1e-9);
        assert!((fit_level(100.0) - 0.3).abs() < 1e-9, "never under 30 %");
        assert!((fit_level(0.0) - 1.0).abs() < 1e-9, "unallocated panel");
    }

    #[test]
    fn a_saved_default_starts_in_fit_and_anything_else_is_kept() {
        assert_eq!(WebZoom::from_saved(1.0), WebZoom::Fit);
        assert_eq!(WebZoom::from_saved(1.004), WebZoom::Fit);
        assert_eq!(WebZoom::from_saved(0.6), WebZoom::Fixed(0.6));
        assert_eq!(WebZoom::from_saved(1.5), WebZoom::Fixed(1.5));
    }

    #[test]
    fn fit_never_saves_the_level_it_computed() {
        let narrow = 600.0;
        assert!(WebZoom::Fit.level(narrow) < 1.0);
        assert!((WebZoom::Fit.saved() - 1.0).abs() < 1e-9);
        assert!((WebZoom::Fixed(0.6).saved() - 0.6).abs() < 1e-9);
    }

    #[test]
    fn a_fixed_level_ignores_the_panel_width() {
        assert!((WebZoom::Fixed(1.3).level(300.0) - 1.3).abs() < 1e-9);
        assert!((WebZoom::Fixed(1.3).level(3000.0) - 1.3).abs() < 1e-9);
    }

    #[test]
    fn the_toggle_is_pressed_only_at_a_fixed_hundred_percent() {
        assert!(WebZoom::Fixed(1.0).is_actual_size());
        assert!(!WebZoom::Fit.is_actual_size());
        assert!(!WebZoom::Fixed(0.9).is_actual_size());
    }
}
