//! Logical CSS-pixel geometry shared by phone and desktop workspace layouts.
pub(super) const MIN_CHAT: f64 = 360.0;
pub(super) const MIN_PANE: f64 = 360.0;
pub(super) const DIVIDER: f64 = 1.0;
pub(super) const SPLIT_MIN: f64 = MIN_CHAT + MIN_PANE + DIVIDER;

pub(super) fn bounds(total: f64) -> (f64, f64) {
    let available = (total - DIVIDER).max(0.0);
    (MIN_PANE.min(available), (available - MIN_CHAT).max(0.0))
}
pub(super) fn clamp(width: f64, total: f64) -> f64 {
    if total < SPLIT_MIN {
        return total.max(0.0);
    }
    let (min, max) = bounds(total);
    let width = if width.is_finite() {
        width
    } else {
        total * 0.54
    };
    width.clamp(min, max)
}
pub(super) fn preferred(width: Option<f64>, total: f64) -> f64 {
    clamp(width.unwrap_or(total * 0.54), total)
}
pub(super) fn key(key: &dioxus::prelude::Key, width: f64, total: f64, shift: bool) -> Option<f64> {
    use dioxus::prelude::Key;
    let step = if shift { 48.0 } else { 16.0 };
    let (min, max) = bounds(total);
    Some(match key {
        Key::ArrowLeft => clamp(width + step, total),
        Key::ArrowRight => clamp(width - step, total),
        Key::Home => min,
        Key::End => max,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use dioxus::prelude::Key;
    #[test]
    fn default_is_proportional_and_temporary_clamping_keeps_the_preference() {
        assert_eq!(preferred(None, 1200.0), 648.0);
        assert_eq!(preferred(None, 1600.0), 864.0);
        let retained = Some(900.0);
        assert_eq!(preferred(retained, 500.0), 500.0);
        assert_eq!(preferred(retained, 800.0), 439.0);
        assert_eq!(preferred(retained, 1600.0), 900.0);
        assert_eq!(preferred(Some(f64::NAN), 1200.0), 648.0);
        assert_eq!(preferred(None, 0.0), 0.0);
    }
    #[test]
    fn keyboard_resize_respects_both_readable_columns_and_direction() {
        assert_eq!(key(&Key::ArrowLeft, 648.0, 1200.0, false), Some(664.0));
        assert_eq!(key(&Key::ArrowRight, 648.0, 1200.0, true), Some(600.0));
        assert_eq!(key(&Key::Home, 648.0, 1200.0, false), Some(360.0));
        assert_eq!(key(&Key::End, 648.0, 1200.0, false), Some(839.0));
        assert_eq!(key(&Key::ArrowRight, 360.0, 1200.0, false), Some(360.0));
        assert_eq!(key(&Key::Enter, 648.0, 1200.0, false), None);
    }
}
