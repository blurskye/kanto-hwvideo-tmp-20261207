//! Flowing terminal tool results with rectangular insets, not per-call frames.
//! Typed diff cells keep both source anchors through wide/narrow reflow.
use super::shell::{wrap_source_lines, VisualRow};
use crate::tui::projection::{DiffCell, SourceAnchor, SourceLayout, SourceLine};
use ratatui::{
    style::{Color, Style},
    text::{Line, Span},
};

use crate::tui::theme::{GREEN, GREEN_BG, MUTED, PANEL, RED, RED_BG};
const SPLIT_WIDTH: u16 = 88;

pub(super) fn wrap(source: &SourceLine, width: u16) -> Vec<VisualRow> {
    if width == 0 {
        return Vec::new();
    }
    let colored =
        source.line.style.fg.is_some() || source.line.spans.iter().any(|s| s.style.fg.is_some());
    let muted = tone(colored, MUTED);
    let panel = background(colored, PANEL);
    let (margin, padding, inner) = dimensions(width);
    match &source.layout {
        SourceLayout::ToolHeader {
            trailing,
            gap,
            inset,
        } => {
            let available = if *inset { inner } else { width };
            let plain = SourceLine {
                anchor: source.anchor,
                line: crate::tui::widgets::trailing_line(
                    source.line.clone(),
                    trailing,
                    available.into(),
                    *gap,
                    " ",
                ),
                layout: SourceLayout::Plain,
            };
            if !*inset {
                return wrap_source_lines(&[plain], width);
            }
            let mut rows = vec![blank(source.anchor, width, colored)];
            rows.extend(decorate(
                body_rows(&plain, inner, "", panel, muted),
                width,
                margin,
                padding,
                panel,
            ));
            rows.push(blank(source.anchor, width, colored));
            rows
        }
        SourceLayout::CodeHeader => {
            let mut rows = vec![blank(source.anchor, width, colored)];
            rows.extend(decorate(
                body_rows(source, inner, "", panel, muted),
                width,
                margin,
                padding,
                panel,
            ));
            rows.push(blank(source.anchor, width, colored));
            rows
        }
        SourceLayout::CodeBottom => vec![blank(source.anchor, width, colored)],
        SourceLayout::CodeRow { number, digits } => {
            let digits = *digits;
            let gutter = format!("{number:>digits$}  ");
            decorate(
                body_rows(source, inner, &gutter, panel, muted),
                width,
                margin,
                padding,
                panel,
            )
        }
        SourceLayout::ToolBody { gutter } => decorate(
            body_rows(source, inner, gutter, panel, muted),
            width,
            margin,
            padding,
            panel,
        ),
        SourceLayout::DiffBlock {
            before,
            after,
            digits,
        } => diff_rows(source, before, after, *digits, width, colored),
        SourceLayout::CardBottom => Vec::new(),
        SourceLayout::Plain => wrap_source_lines(std::slice::from_ref(source), width),
        SourceLayout::UserText { .. }
        | SourceLayout::UserHeader { .. }
        | SourceLayout::CardTop { .. } => wrap_source_lines(std::slice::from_ref(source), width),
    }
}
fn tone(colored: bool, color: Color) -> Style {
    if colored {
        Style::default().fg(color)
    } else {
        Style::default()
    }
}
fn background(colored: bool, color: Color) -> Style {
    if colored {
        Style::default().bg(color)
    } else {
        Style::default()
    }
}
fn dimensions(width: u16) -> (usize, usize, u16) {
    let margin = usize::from(width >= 12);
    let padding = usize::from(width >= 6);
    (
        margin,
        padding,
        width
            .saturating_sub((margin * 2 + padding * 2) as u16)
            .max(1),
    )
}
fn blank(anchor: SourceAnchor, width: u16, colored: bool) -> VisualRow {
    let (margin, padding, inner) = dimensions(width);
    let source = SourceLine {
        anchor,
        line: Line::default(),
        layout: SourceLayout::Plain,
    };
    let mut row = decorate(
        body_rows(
            &source,
            inner,
            "",
            background(colored, PANEL),
            Style::default(),
        ),
        width,
        margin,
        padding,
        background(colored, PANEL),
    )
    .remove(0);
    row.padding = true;
    row
}
/// Gutters are decorations, not bytes in the captured source. At tiny widths
/// render the full gutter separately instead of dropping numbers or +/- marks.
fn body_rows(
    source: &SourceLine,
    width: u16,
    gutter: &str,
    panel: Style,
    gutter_style: Style,
) -> Vec<VisualRow> {
    let gutter_width = Line::from(gutter).width();
    if !gutter.is_empty() && gutter_width + 1 > usize::from(width) {
        let label = SourceLine {
            anchor: source.anchor,
            line: Line::styled(gutter.trim_end().to_owned(), gutter_style),
            layout: SourceLayout::Plain,
        };
        let mut rows = body_rows(&label, width, "", panel, gutter_style);
        for row in &mut rows {
            row.source = source.anchor;
            row.padding = true; // A narrow gutter is decoration, not a source target.
        }
        rows.extend(body_rows(source, width, "", panel, gutter_style));
        return rows;
    }
    let content_width = width.saturating_sub(gutter_width as u16).max(1);
    let plain;
    let source = if matches!(source.layout, SourceLayout::Plain) {
        source
    } else {
        plain = SourceLine {
            anchor: source.anchor,
            line: source.line.clone(),
            layout: SourceLayout::Plain,
        };
        &plain
    };
    let mut rows = wrap_source_lines(std::slice::from_ref(source), content_width);
    for (index, row) in rows.iter_mut().enumerate() {
        let mut spans = vec![Span::styled(
            if index == 0 {
                gutter.to_owned()
            } else {
                " ".repeat(gutter_width)
            },
            gutter_style.patch(panel),
        )];
        let occupied = row.line.width();
        spans.extend(
            row.line
                .spans
                .drain(..)
                .map(|s| Span::styled(s.content, row.line.style.patch(s.style).patch(panel))),
        );
        spans.push(Span::styled(
            " ".repeat(usize::from(content_width).saturating_sub(occupied)),
            panel,
        ));
        row.line = Line::from(spans);
    }
    rows
}
fn decorate(
    mut rows: Vec<VisualRow>,
    width: u16,
    margin: usize,
    padding: usize,
    panel: Style,
) -> Vec<VisualRow> {
    for row in &mut rows {
        let occupied = row.line.width();
        let mut spans = vec![
            Span::raw(" ".repeat(margin)),
            Span::styled(" ".repeat(padding), panel),
        ];
        spans.append(&mut row.line.spans);
        spans.push(Span::styled(
            " ".repeat(usize::from(width).saturating_sub(margin * 2 + padding + occupied)),
            panel,
        ));
        spans.push(Span::raw(" ".repeat(margin)));
        row.line = Line::from(spans);
    }
    rows
}
fn cell_source(cell: &DiffCell) -> SourceLine {
    SourceLine {
        anchor: cell.anchor,
        line: cell.line.clone(),
        layout: SourceLayout::Plain,
    }
}
fn cell_background(cell: &DiffCell, old: bool, colored: bool) -> Style {
    background(
        colored,
        if cell.changed {
            if old {
                RED_BG
            } else {
                GREEN_BG
            }
        } else {
            PANEL
        },
    )
}
fn split_cell(
    cell: Option<&DiffCell>,
    old: bool,
    digits: usize,
    width: u16,
    colored: bool,
) -> Vec<VisualRow> {
    let Some(cell) = cell else {
        return Vec::new();
    };
    let mark = if cell.changed {
        if old {
            '-'
        } else {
            '+'
        }
    } else {
        ' '
    };
    let gutter = format!("{:>digits$} {mark} ", cell.number);
    body_rows(
        &cell_source(cell),
        width,
        &gutter,
        cell_background(cell, old, colored),
        tone(
            colored,
            if cell.changed {
                if old {
                    RED
                } else {
                    GREEN
                }
            } else {
                MUTED
            },
        ),
    )
}
fn diff_rows(
    source: &SourceLine,
    before: &[DiffCell],
    after: &[DiffCell],
    digits: usize,
    width: u16,
    colored: bool,
) -> Vec<VisualRow> {
    let (margin, padding, inner) = dimensions(width);
    let panel = background(colored, PANEL);
    let mut rows = Vec::new();
    if width >= SPLIT_WIDTH {
        let left_width = (inner - 1) / 2;
        let right_width = inner - left_width - 1;
        for index in 0..before.len().max(after.len()) {
            let left = split_cell(before.get(index), true, digits, left_width, colored);
            let right = split_cell(after.get(index), false, digits, right_width, colored);
            for row in 0..left.len().max(right.len()) {
                let (left, right) = (left.get(row), right.get(row));
                let anchor = left
                    .or(right)
                    .map(|row| row.source)
                    .unwrap_or(source.anchor);
                let aliases = right
                    .filter(|row| row.source != anchor)
                    .map(|row| vec![row.source])
                    .unwrap_or_default();
                let mut spans = left
                    .map(|row| row.line.spans.clone())
                    .unwrap_or_else(|| vec![Span::styled(" ".repeat(left_width as usize), panel)]);
                spans.push(Span::styled(" ", panel));
                spans.extend(right.map(|row| row.line.spans.clone()).unwrap_or_else(|| {
                    vec![Span::styled(" ".repeat(right_width as usize), panel)]
                }));
                rows.push(VisualRow {
                    source: anchor,
                    aliases,
                    padding: false,
                    user_inset: false,
                    copy_columns: None,
                    line: Line::from(spans),
                });
            }
        }
    } else {
        let context = before.first().is_some_and(|cell| !cell.changed);
        if context {
            for (old, new) in before.iter().zip(after) {
                let gutter = format!("{:>digits$} {:>digits$}   ", old.number, new.number);
                let mut context_rows = body_rows(
                    &cell_source(old),
                    inner,
                    &gutter,
                    panel,
                    tone(colored, MUTED),
                );
                for row in &mut context_rows {
                    // A source anchored on the right of a split context row
                    // still resolves to its text after switching to unified.
                    row.aliases.push(SourceAnchor {
                        byte: new
                            .anchor
                            .byte
                            .saturating_add(row.source.byte.saturating_sub(old.anchor.byte)),
                        ..new.anchor
                    });
                }
                rows.extend(context_rows);
            }
        } else {
            // Preserve the shared Remove* / Add* operation order in unified mode.
            for (cells, old) in [(before, true), (after, false)] {
                for cell in cells {
                    let number = format!("{:>digits$}", cell.number);
                    let empty = " ".repeat(digits);
                    let gutter = if old {
                        format!("{number} {empty} - ")
                    } else {
                        format!("{empty} {number} + ")
                    };
                    rows.extend(body_rows(
                        &cell_source(cell),
                        inner,
                        &gutter,
                        cell_background(cell, old, colored),
                        tone(colored, if old { RED } else { GREEN }),
                    ));
                }
            }
        }
    }
    decorate(rows, width, margin, padding, panel)
}
