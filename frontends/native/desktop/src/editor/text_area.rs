//! The code area: the open file's lines with a gutter of line numbers, the selection and the caret.
//! It only paints. The editor view owns the buffer and sends it every change.
//!
//! Text is laid out on a grid of columns. Every char is one column, and a tab moves to the next
//! tab stop, so the caret and the selection line up with the shaped text.

use super::{language::line_range_within, EditorTab};
use crate::theme::{px, Theme};
use gpui::{
    fill, point, relative, size, App, Bounds, ContentMask, Element, ElementId, ElementInputHandler,
    Entity, FocusHandle, Font, FontFeatures, FontStyle, FontWeight, GlobalElementId, Hsla,
    InspectorElementId, IntoElement, LayoutId, PaintQuad, Pixels, Point, ShapedLine, SharedString,
    Style, TextRun, UnderlineStyle, Window,
};
use kanto_frontend_shared::editor::{Buffer, Selection};
use std::ops::Range;

pub(super) const FONT_SIZE: f32 = 13.;
pub(super) const LINE_HEIGHT: f32 = 19.;
/// Columns between tab stops.
const TAB_WIDTH: usize = 4;
/// Space left of the numbers and right of them, before the text.
const GUTTER_PAD: f32 = 12.;
/// Digits the gutter always has room for.
const MIN_DIGITS: usize = 3;

/// The column after `column` once `ch` is written there.
fn next_column(column: usize, ch: char) -> usize {
    if ch == '\t' {
        column + TAB_WIDTH - column % TAB_WIDTH
    } else {
        column + 1
    }
}

/// The column where the text before `byte` ends.
pub fn column_of(line: &str, byte: usize) -> usize {
    line.char_indices()
        .take_while(|(index, _)| *index < byte)
        .fold(0, |column, (_, ch)| next_column(column, ch))
}

/// The byte nearest `column`. A column past the end of the line gives the end.
pub fn byte_for_column(line: &str, column: usize) -> usize {
    let mut start = 0;
    for (index, ch) in line.char_indices() {
        let end = next_column(start, ch);
        if column < end {
            // A column inside a tab belongs to the nearer edge of the tab.
            return if column - start < end - column {
                index
            } else {
                index + ch.len_utf8()
            };
        }
        start = end;
    }
    line.len()
}

/// The line with each tab replaced by the spaces up to its tab stop.
pub fn expand_tabs(line: &str) -> String {
    let mut text = String::with_capacity(line.len());
    let mut column = 0;
    for ch in line.chars() {
        if ch == '\t' {
            for _ in column..next_column(column, ch) {
                text.push(' ');
            }
        } else {
            text.push(ch);
        }
        column = next_column(column, ch);
    }
    text
}

/// Where the code area was painted. The mouse handlers read it after the paint.
#[derive(Clone, Copy)]
pub struct Geometry {
    pub bounds: Bounds<Pixels>,
    /// Where column 0 of the text starts, after the gutter.
    pub text_left: Pixels,
    pub char_width: Pixels,
    pub line_height: Pixels,
    /// How many lines fit, at least one.
    pub rows: usize,
    /// How many text columns fit after the gutter, at least one.
    pub columns: usize,
}

/// The byte of `buffer` under `position`, given where the code area was painted.
pub fn byte_at(buffer: &Buffer, geometry: Geometry, position: Point<Pixels>) -> usize {
    let line_height = f32::from(geometry.line_height);
    let down = f32::from(position.y - geometry.bounds.origin.y)
        + buffer.view.top_fraction as f32 * line_height;
    let row = (down / line_height).floor().max(0.) as usize;
    let line = (buffer.view.top_line + row).min(buffer.line_count().saturating_sub(1));
    let across = f32::from(position.x - geometry.text_left) / f32::from(geometry.char_width);
    let column = across.round().max(0.) as usize + buffer.view.left_column;
    let span = buffer.line_range(line);
    let text = buffer.slice(span.clone());
    span.start + byte_for_column(&text, column)
}

/// The code area of the open file. It paints the view's lines and records where it painted them.
pub struct CodeArea {
    pub editor: Entity<EditorTab>,
    pub focus: FocusHandle,
}

/// What prepaint shaped, for paint to draw.
#[derive(Default)]
pub struct Frame {
    current_line: Option<PaintQuad>,
    numbers: Vec<(Point<Pixels>, ShapedLine)>,
    text_bounds: Option<Bounds<Pixels>>,
    selection: Vec<PaintQuad>,
    lines: Vec<(Point<Pixels>, ShapedLine)>,
    /// The caret, painted over the text.
    caret: Option<PaintQuad>,
}

impl IntoElement for CodeArea {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for CodeArea {
    type RequestLayoutState = ();
    type PrepaintState = Frame;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let theme = Theme::for_appearance(window.appearance());
        let font = mono(theme);
        let font_size = px(FONT_SIZE);
        let line_height = px(LINE_HEIGHT);
        let char_width = column_width(window, &font, theme.text);
        let editor = self.editor.read(cx);
        let Some(buffer) = editor.active_buffer() else {
            return Frame::default();
        };

        let digits = buffer.line_count().to_string().len().max(MIN_DIGITS);
        let gutter = char_width * digits as f32 + px(2. * GUTTER_PAD);
        let text_left = (bounds.left() + gutter).min(bounds.right());
        let rows = (f32::from(bounds.size.height) / f32::from(line_height)).floor() as usize;
        let rows = rows.max(1);
        let text_width = bounds.right() - text_left;
        let columns = (f32::from(text_width) / f32::from(char_width)).floor() as usize;
        let columns = columns.max(1);
        let previous = editor.geometry.replace(Some(Geometry {
            bounds,
            text_left,
            char_width,
            line_height,
            rows,
            columns,
        }));
        if previous.is_none_or(|old| old.bounds != bounds)
            && (editor.completion_open()
                || editor
                    .active_language()
                    .is_some_and(|language| language.hover.is_some()))
        {
            let editor = self.editor.downgrade();
            window.on_next_frame(move |_, cx| {
                let _ = editor.update(cx, |_, cx| cx.notify());
            });
        }
        let rows_changed = previous.is_none_or(|geometry| geometry.rows != rows);

        let top = buffer.view.top_line;
        let last = (top + rows + 1).min(buffer.line_count());
        let left = buffer.view.left_column;
        let fraction = px(buffer.view.top_fraction as f32 * LINE_HEIGHT);
        let focused = self.focus.is_focused(window);
        let selection = buffer
            .selections()
            .first()
            .copied()
            .unwrap_or_else(|| Selection::caret(0));
        let range = selection.range();
        let caret_line = buffer.position(selection.head).0;
        let preedit = if buffer.composing() {
            buffer.preedit()
        } else {
            ""
        };
        let selected_color = Hsla {
            a: 0.35,
            ..theme.accent
        };

        let mut frame = Frame {
            text_bounds: Some(Bounds::new(
                point(text_left, bounds.top()),
                size(text_width, bounds.size.height),
            )),
            ..Frame::default()
        };
        let mut caret_rect = None;
        let language = editor.active_language();
        for line in top..last {
            let span = buffer.line_range(line);
            let y = bounds.top() + line_height * (line - top) as f32 - fraction;
            let line_text = buffer.slice(span.clone());
            let mut text = line_text.clone();
            // Text being composed is shown at the caret, underlined, before it is committed.
            let mut underline = None;
            let caret_in_line = line == caret_line;
            if caret_in_line && !preedit.is_empty() {
                let (composed, range) =
                    with_preedit(&line_text, selection.head - span.start, preedit);
                text = composed;
                underline = Some(range);
            }

            if caret_in_line {
                // Only behind the text, as Monaco's 'line' highlight; the gutter stays plain.
                frame.current_line = Some(fill(
                    Bounds::new(point(text_left, y), size(text_width, line_height)),
                    theme.hover,
                ));
                let caret_byte = match &underline {
                    Some(range) => range.end,
                    None => selection.head - span.start,
                };
                let column = column_of(&text, caret_byte);
                let x = text_left + char_width * (column as f32 - left as f32);
                let origin = point(x, y);
                caret_rect = Some(Bounds::new(origin, size(px(2.), line_height)));
                if focused {
                    frame.caret = Some(fill(
                        Bounds::new(origin, size(px(1.5), line_height)),
                        theme.text,
                    ));
                }
            }

            if !range.is_empty() && range.start <= span.end && range.end >= span.start {
                let from = column_of(&line_text, range.start.max(span.start) - span.start);
                let mut to = column_of(&line_text, range.end.min(span.end) - span.start);
                if range.end > span.end {
                    // A selection that goes on past the line shows its line break as one column.
                    to += 1;
                }
                if to > from {
                    frame.selection.push(fill(
                        Bounds::new(
                            point(text_left + char_width * (from as f32 - left as f32), y),
                            size(char_width * (to - from) as f32, line_height),
                        ),
                        selected_color,
                    ));
                }
            }

            let number_color = if caret_in_line {
                theme.text
            } else {
                theme.muted
            };
            let number = (line + 1).to_string();
            let number_run = styled_run(&font, number_color, number.len(), None);
            let number_line = window.text_system().shape_line(
                SharedString::from(number),
                font_size,
                &[number_run],
                None,
            );
            let number_x = text_left - px(GUTTER_PAD) - number_line.width;
            frame.numbers.push((point(number_x, y), number_line));

            // Syntax colours and squiggles follow the runtime's copy of the text. The line being
            // composed has text the runtime does not hold, so it keeps only its underline.
            let mut spans = Vec::new();
            if underline.is_none() {
                if let Some(language) = language {
                    for syntax in &language.highlights {
                        if let Some(range) = line_range_within(&syntax.range, &span) {
                            spans.push(Styled {
                                range,
                                color: capture_color(&syntax.capture, theme),
                                underline: None,
                            });
                        }
                    }
                    for diagnostic in &language.diagnostics {
                        if let Some(range) = line_range_within(&diagnostic.range, &span) {
                            spans.push(Styled {
                                range,
                                color: None,
                                underline: Some((theme.danger, true)),
                            });
                        }
                    }
                }
            }
            if let Some(range) = underline.clone() {
                spans.push(Styled {
                    range,
                    color: None,
                    underline: Some((theme.text, false)),
                });
            }
            if !text.is_empty() {
                let expanded = expand_tabs(&text);
                let runs = text_runs(&font, theme.text, &text, &spans);
                let shaped = window.text_system().shape_line(
                    SharedString::from(expanded),
                    font_size,
                    &runs,
                    None,
                );
                let x = text_left - char_width * left as f32;
                frame.lines.push((point(x, y), shaped));
            }
        }
        editor.caret.set(caret_rect);
        if rows_changed {
            let editor = self.editor.downgrade();
            cx.defer(move |cx| {
                editor.update(cx, |tab, cx| tab.drive(cx)).ok();
            });
        }
        frame
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        frame: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        window.handle_input(
            &self.focus,
            ElementInputHandler::new(bounds, self.editor.clone()),
            cx,
        );
        let line_height = px(LINE_HEIGHT);
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            if let Some(quad) = frame.current_line.take() {
                window.paint_quad(quad);
            }
            for (origin, line) in &frame.numbers {
                line.paint(*origin, line_height, window, cx).ok();
            }
            if let Some(bounds) = frame.text_bounds {
                window.with_content_mask(Some(ContentMask { bounds }), |window| {
                    for quad in frame.selection.drain(..) {
                        window.paint_quad(quad);
                    }
                    for (origin, line) in &frame.lines {
                        line.paint(*origin, line_height, window, cx).ok();
                    }
                    if let Some(caret) = frame.caret.take() {
                        window.paint_quad(caret);
                    }
                });
            }
        });
    }
}

/// The app's monospace face, as the chat's code blocks use it.
fn mono(theme: Theme) -> Font {
    Font {
        family: theme.mono.into(),
        features: FontFeatures::default(),
        fallbacks: None,
        weight: FontWeight::default(),
        style: FontStyle::Normal,
    }
}

/// A style over a range of a line's text: a colour, and an underline, wavy for a squiggle.
pub struct Styled {
    pub range: Range<usize>,
    pub color: Option<Hsla>,
    pub underline: Option<(Hsla, bool)>,
}

/// The colour of a syntax capture, as the mock's Monaco theme paints it: keywords and the
/// language's built-in names purple, strings and numbers orange, comments muted, and everything
/// else in the plain text colour. A name takes the colour of its first part, so `keyword.control`
/// is a keyword.
fn capture_color(capture: &str, theme: Theme) -> Option<Hsla> {
    if capture.ends_with(".builtin") {
        return Some(theme.purple);
    }
    let color = match capture.split('.').next()? {
        "keyword" => theme.purple,
        "string" | "escape" | "number" => theme.warning,
        "comment" => theme.muted,
        _ => return None,
    };
    Some(color)
}

/// The runs that paint a line's expanded text. Each run takes the colour and underline of the last
/// span that covers it, and the plain colour where none does.
fn text_runs(font: &Font, base: Hsla, text: &str, spans: &[Styled]) -> Vec<TextRun> {
    let mut cuts = vec![0, text.len()];
    for span in spans {
        cuts.push(span.range.start);
        cuts.push(span.range.end);
    }
    cuts.retain(|cut| *cut <= text.len() && text.is_char_boundary(*cut));
    cuts.sort_unstable();
    cuts.dedup();
    let expanded = |cut: usize| expand_tabs(&text[..cut]).len();
    let mut runs = Vec::new();
    for pair in cuts.windows(2) {
        let (start, end) = (pair[0], pair[1]);
        let len = expanded(end) - expanded(start);
        if len == 0 {
            continue;
        }
        let covering = || {
            spans
                .iter()
                .rev()
                .filter(move |span| span.range.start <= start && end <= span.range.end)
        };
        let color = covering().find_map(|span| span.color).unwrap_or(base);
        let underline = covering().find_map(|span| span.underline);
        runs.push(styled_run(font, color, len, underline));
    }
    runs
}

/// A text run with an optional underline. A wavy underline marks a squiggle.
fn styled_run(font: &Font, color: Hsla, len: usize, underline: Option<(Hsla, bool)>) -> TextRun {
    TextRun {
        len,
        font: font.clone(),
        color,
        background_color: None,
        underline: underline.map(|(color, wavy)| UnderlineStyle {
            thickness: px(1.),
            color: Some(color),
            wavy,
        }),
        strikethrough: None,
    }
}

/// The width of one column: the advance of a run of zeros, divided by its length.
pub(super) fn column_width(window: &mut Window, font: &Font, color: Hsla) -> Pixels {
    const SAMPLE: &str = "0000000000";
    let run = styled_run(font, color, SAMPLE.len(), None);
    let line = window
        .text_system()
        .shape_line(SAMPLE.into(), px(FONT_SIZE), &[run], None);
    line.width / SAMPLE.len() as f32
}

/// The line with composed text inserted at `at`, and the bytes the composed text takes. A caret past
/// the line's text, such as one between a CR and its LF, composes at the end of the line.
fn with_preedit(line: &str, at: usize, preedit: &str) -> (String, Range<usize>) {
    let at = at.min(line.len());
    let mut text = line.to_owned();
    text.insert_str(at, preedit);
    (text, at..at + preedit.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_take_the_mocks_editor_colours_and_the_rest_stays_plain() {
        let theme = Theme::light();
        assert_eq!(capture_color("keyword.control", theme), Some(theme.purple));
        assert_eq!(capture_color("constant.builtin", theme), Some(theme.purple));
        assert_eq!(capture_color("type.builtin", theme), Some(theme.purple));
        assert_eq!(capture_color("function.builtin", theme), Some(theme.purple));
        assert_eq!(capture_color("string.special", theme), Some(theme.warning));
        assert_eq!(capture_color("escape", theme), Some(theme.warning));
        assert_eq!(capture_color("number", theme), Some(theme.warning));
        assert_eq!(
            capture_color("comment.documentation", theme),
            Some(theme.muted)
        );
        assert_eq!(capture_color("function.method", theme), None);
        assert_eq!(capture_color("type", theme), None);
        assert_eq!(capture_color("variable.parameter", theme), None);
        assert_eq!(capture_color("punctuation.bracket", theme), None);
        assert_eq!(capture_color("operator", theme), None);
    }

    #[test]
    fn a_tab_moves_to_the_next_stop_and_expands_to_spaces() {
        assert_eq!(expand_tabs("a\tb"), "a   b");
        assert_eq!(expand_tabs("abcd\te"), "abcd    e");
        assert_eq!(column_of("a\tb", 2), 4);
    }

    #[test]
    fn a_column_maps_back_to_the_byte_before_it() {
        assert_eq!(byte_for_column("a\tb", 4), 2);
        assert_eq!(byte_for_column("abc", 1), 1);
        // A column past the end gives the end of the line.
        assert_eq!(byte_for_column("abc", 9), 3);
    }

    #[test]
    fn multi_byte_chars_take_one_column_and_their_own_bytes() {
        assert_eq!(column_of("éx", 2), 1);
        assert_eq!(byte_for_column("éx", 1), 2);
    }

    #[test]
    fn a_caret_past_the_line_end_composes_at_the_end() {
        assert_eq!(with_preedit("abc", 4, "x"), ("abcx".to_owned(), 3..4));
        assert_eq!(with_preedit("abc", 1, "x"), ("axbc".to_owned(), 1..2));
    }

    #[test]
    fn an_empty_line_has_no_columns_to_pass() {
        assert_eq!(byte_for_column("", 2), 0);
        assert_eq!(column_of("", 0), 0);
    }

    #[test]
    fn a_column_in_the_middle_of_a_tab_goes_to_the_tab_end() {
        // A tab spans columns 0 to 3. Column 2 is the middle, so the tie goes to the end.
        assert_eq!(byte_for_column("\tx", 2), 1);
        assert_eq!(byte_for_column("\tx", 1), 0);
    }
}
