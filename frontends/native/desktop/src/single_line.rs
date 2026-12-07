//! One line of text that ends in an ellipsis when it does not fit.

use gpui::Styled;

/// The one-line ellipsis for labels in flex rows. GPUI's `truncate()` measures text
/// once without a width and keeps that unclipped result, so the ellipsis never
/// appears. A one-line clamp measures again at the real width.
pub trait SingleLine: Styled + Sized {
    fn single_line(self) -> Self {
        self.overflow_hidden().line_clamp(1).text_ellipsis()
    }
}

impl<E: Styled> SingleLine for E {}
