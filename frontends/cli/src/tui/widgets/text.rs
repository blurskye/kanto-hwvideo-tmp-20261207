use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// Elide display text without splitting a wide glyph or grapheme cluster.
pub(in crate::tui) fn fit_text(text: &str, width: usize) -> String {
    if text.width() <= width {
        return text.to_owned();
    }
    if width == 0 {
        return String::new();
    }
    let mut result = String::new();
    let mut cells = 0;
    for grapheme in text.graphemes(true) {
        if cells + grapheme.width() > width - 1 {
            break;
        }
        cells += grapheme.width();
        result.push_str(grapheme);
    }
    result.push('…');
    result
}

/// Show a window around the caret without changing the retained field.
pub(in crate::tui) fn field_view(text: &str, caret: usize, width: usize) -> (String, usize) {
    if width == 0 {
        return (String::new(), 0);
    }
    let (before, after) = text.split_at(caret);
    let display = |part: &str| crate::render::display_text(&part.replace('\n', "↵"));
    let before = display(before);
    let after = display(after);
    let mut column = 0;
    let mut start = before.len();
    for (offset, grapheme) in before.grapheme_indices(true).rev() {
        let cells = grapheme.width();
        if column + cells >= width {
            break;
        }
        column += cells;
        start = offset;
    }
    let mut text = before[start..].to_owned();
    if start > 0 && column + 1 < width {
        text.insert(0, '…');
        column += 1;
    } else if width == 1 && start > 0 && after.is_empty() {
        text.push('…');
    }
    let mut used = column.max(usize::from(width == 1 && !text.is_empty()));
    for grapheme in after.graphemes(true) {
        let cells = grapheme.width();
        if used + cells > width {
            break;
        }
        used += cells;
        text.push_str(grapheme);
    }
    (text, column)
}
