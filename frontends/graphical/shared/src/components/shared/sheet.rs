//! Sheet drag math shared by the mobile bottom sheets. Pure functions so the
//! gesture thresholds stay unit-tested on the host.

/// A sheet dismisses when dragged past the distance threshold, or flicked down
/// quickly; otherwise it springs back from the drag offset.
pub(crate) fn sheet_dismisses(dy: f64, threshold: f64, elapsed_seconds: f64) -> bool {
    dy > threshold || (dy > 48.0 && elapsed_seconds <= 0.35)
}

/// A quarter of the viewport height is the drag distance that dismisses.
pub(crate) fn viewport_dismiss_distance(viewport_height: Option<f64>) -> f64 {
    viewport_height.unwrap_or(844.0) * 0.25
}

#[cfg(test)]
mod tests {
    use super::{sheet_dismisses, viewport_dismiss_distance};

    #[test]
    fn sheet_dismisses_on_distance_or_flick_only() {
        assert!(sheet_dismisses(300.0, 200.0, 1.5));
        assert!(sheet_dismisses(60.0, 200.0, 0.2));
        assert!(!sheet_dismisses(60.0, 200.0, 1.0));
        assert!(!sheet_dismisses(10.0, 200.0, 0.1));
    }

    #[test]
    fn sheet_threshold_tracks_the_viewport() {
        assert_eq!(viewport_dismiss_distance(Some(844.0)), 211.0);
        assert_eq!(viewport_dismiss_distance(None), 211.0);
    }
}
