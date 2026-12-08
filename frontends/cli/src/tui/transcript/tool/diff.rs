//! Pair shared diff operations for cell-native layout, never recalculate them.
use super::super::*;
use crate::tui::projection::DiffCell;
use kanto_frontend_shared::presentation::diffs::{line_diff, LineOp};

pub(super) fn rows(
    block: BlockId,
    base: usize,
    before: &[String],
    after: &[String],
    painted_before: &[SourceLine],
    painted_after: &[SourceLine],
    no_color: bool,
) -> (Vec<SourceLine>, usize) {
    let ops = line_diff(before, after); // Exactly one shared-core calculation.
    let count = ops.len();
    let digits = before.len().max(after.len()).max(1).to_string().len();
    let (mut old_number, mut new_number, mut offset) = (1, 1, 0);
    let mut ops = ops.into_iter().peekable();
    let mut result = Vec::new();
    let cell = |text: &str, number: usize, changed: bool, offset: usize, painted: &[SourceLine]| {
        DiffCell {
            anchor: SourceAnchor {
                block: block.0,
                line: base + offset,
                byte: 0,
            },
            number,
            changed,
            line: painted
                .get(number - 1)
                .map(|row| row.line.clone())
                .unwrap_or_else(|| Line::styled(display_text(text), style(TEXT, no_color))),
        }
    };
    let row = |left: Vec<DiffCell>, right: Vec<DiffCell>| {
        // Search sees BOTH sides. Rendering consumes typed cells, never this
        // string. A changed block retains Remove* / Add* order when unified.
        let mut spans = Vec::new();
        for (index, (sides, mark)) in [(&left, "- "), (&right, "+ ")].into_iter().enumerate() {
            if index == 1 && left.first().is_some_and(|c| !c.changed) {
                continue;
            }
            for side in sides {
                if !spans.is_empty() {
                    spans.push(Span::raw("\n"));
                }
                spans.push(Span::styled(
                    if side.changed { mark } else { "  " },
                    style(MUTED, no_color),
                ));
                spans.extend(side.line.spans.iter().cloned());
            }
        }
        SourceLine {
            anchor: left.first().or(right.first()).unwrap().anchor,
            line: Line::from(spans),
            layout: SourceLayout::DiffBlock {
                before: left,
                after: right,
                digits,
            },
        }
    };
    while let Some(op) = ops.next() {
        match op {
            LineOp::Context(text) => {
                let left = cell(&text, old_number, false, offset, painted_before);
                let right = cell(&text, new_number, false, offset, painted_after);
                old_number += 1;
                new_number += 1;
                offset += 1;
                result.push(row(vec![left], vec![right]));
            }
            LineOp::Add(text) => {
                let right = cell(&text, new_number, true, offset, painted_after);
                new_number += 1;
                offset += 1;
                result.push(row(Vec::new(), vec![right]));
            }
            LineOp::Remove(text) => {
                let mut left = vec![cell(&text, old_number, true, offset, painted_before)];
                old_number += 1;
                offset += 1;
                while matches!(ops.peek(), Some(LineOp::Remove(_))) {
                    let Some(LineOp::Remove(text)) = ops.next() else {
                        unreachable!()
                    };
                    left.push(cell(&text, old_number, true, offset, painted_before));
                    old_number += 1;
                    offset += 1;
                }
                let mut right = Vec::new();
                while matches!(ops.peek(), Some(LineOp::Add(_))) {
                    let Some(LineOp::Add(text)) = ops.next() else {
                        unreachable!()
                    };
                    right.push(cell(&text, new_number, true, offset, painted_after));
                    new_number += 1;
                    offset += 1;
                }
                result.push(row(left, right));
            }
        }
    }
    (result, count)
}
