//! Popup geometry uses measured renderer rectangles, never title-length estimates.
use crate::primitives::motion::Rect;

pub(super) fn fit(
    anchor: Option<(f64, f64)>,
    bounds: Rect,
    panel: Rect,
    scale: f64,
) -> Option<(f64, f64)> {
    if !bounds.valid() || !panel.valid() || !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    let pad = 12.0 * scale;
    let gap = 8.0 * scale;
    let (x, y) = if let Some((x, y)) = anchor.filter(|(x, y)| x.is_finite() && y.is_finite()) {
        let below = y + gap;
        (
            x + gap,
            if below + panel.h <= bounds.y + bounds.h - pad {
                below
            } else {
                y - gap - panel.h
            },
        )
    } else {
        (
            bounds.x + (bounds.w - panel.w) / 2.0,
            bounds.y + (bounds.h - panel.h) / 2.0,
        )
    };
    let x = x.clamp(
        bounds.x + pad,
        (bounds.x + bounds.w - panel.w - pad).max(bounds.x + pad),
    );
    let y = y.clamp(
        bounds.y + pad,
        (bounds.y + bounds.h - panel.h - pad).max(bounds.y + pad),
    );
    Some(((x - bounds.x) / scale, (y - bounds.y) / scale))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn popup_stays_near_the_press_and_flips_at_the_bottom() {
        let bounds = Rect {
            x: 0.0,
            y: 0.0,
            w: 393.0,
            h: 850.0,
        };
        let panel = Rect {
            w: 240.0,
            h: 112.0,
            ..Default::default()
        };
        assert_eq!(
            fit(Some((80.0, 300.0)), bounds, panel, 1.0),
            Some((88.0, 308.0))
        );
        assert_eq!(
            fit(Some((390.0, 840.0)), bounds, panel, 1.0),
            Some((141.0, 720.0))
        );
    }
    #[test]
    fn scaled_popup_uses_measured_size_and_layer_origin() {
        let bounds = Rect {
            x: 30.0,
            y: 60.0,
            w: 393.0,
            h: 600.0,
        };
        let panel = Rect {
            w: 357.0,
            h: 168.0,
            ..Default::default()
        };
        assert_eq!(
            fit(Some((400.0, 600.0)), bounds, panel, 1.5),
            Some((12.0, 240.0))
        );
        assert!(fit(None, bounds, panel, 0.0).is_none());
    }
}
