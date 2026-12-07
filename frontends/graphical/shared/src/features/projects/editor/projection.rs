//! Only visible source lines/columns plus bounded overscan become render nodes.
use super::buffer::Buffer;

pub(super) const LINE_OVERSCAN: usize = 6;
pub(super) const MAX_VISIBLE_LINES: usize = 160;
pub(super) const MAX_COLUMNS: usize = 240;
#[derive(Clone, Debug)]
pub(super) struct Run {
    pub start: usize,
    pub text: String,
    pub selected: bool,
    pub caret: bool,
}
#[derive(Clone, Debug)]
pub(super) struct Line {
    pub number: usize,
    pub column_start: usize,
    pub runs: Vec<Run>,
    pub leading: bool,
    pub trailing: bool,
}
#[derive(Clone, Debug)]
pub(super) struct Projection {
    pub first: usize,
    pub total: usize,
    pub lines: Vec<Line>,
}

pub(super) fn project(buffer: &Buffer) -> Projection {
    let top = buffer.view.top_line.min(buffer.line_count() - 1);
    let height = buffer.view.visible_lines.clamp(1, MAX_VISIBLE_LINES);
    let first = top.saturating_sub(LINE_OVERSCAN);
    let end = (top + height + LINE_OVERSCAN).min(buffer.line_count());
    let left = buffer.view.left_column;
    let selections = buffer.selections();
    let mut lines = Vec::with_capacity(end - first);
    for number in first..end {
        let range = buffer.line_range(number);
        let value = buffer.slice(range.clone());
        let column_start = left.min(value.chars().count());
        let mut runs: Vec<Run> = Vec::new();
        let mut trailing = false;
        for (column, (offset, character)) in value.char_indices().enumerate() {
            if column < column_start {
                continue;
            }
            if column >= column_start + MAX_COLUMNS {
                trailing = true;
                break;
            }
            let byte = range.start + offset;
            let caret = selections.iter().any(|s| s.head == byte);
            let selected = selections.iter().any(|s| s.range().contains(&byte));
            if let Some(run) = runs
                .last_mut()
                .filter(|run| run.selected == selected && !caret)
            {
                run.text.push(character);
            } else {
                runs.push(Run {
                    start: byte,
                    text: character.to_string(),
                    selected,
                    caret,
                });
            }
        }
        if !trailing && selections.iter().any(|s| s.head == range.end) {
            runs.push(Run {
                start: range.end,
                text: String::new(),
                selected: false,
                caret: true,
            });
        }
        lines.push(Line {
            number,
            column_start,
            leading: column_start > 0,
            trailing,
            runs,
        });
    }
    Projection {
        first,
        total: buffer.line_count(),
        lines,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::projects::editor::buffer::{Selection, ViewState};
    use kanto_contracts::projects::editor::{FileRevision, FileSnapshot, FileTarget};
    #[test]
    fn projection_is_bounded_without_truncating_model_and_preserves_utf8() {
        let source = format!("{}\n{}", "日本🙂".repeat(500), "line\n".repeat(10_000));
        let mut b = Buffer::open(FileSnapshot {
            target: FileTarget {
                project_directory_id: "grant".into(),
                path: "a".into(),
            },
            revision: FileRevision("ab".repeat(32)),
            content: source.clone(),
        })
        .unwrap();
        b.view = ViewState {
            top_line: 5000,
            top_fraction: 0.0,
            visible_lines: 900,
            left_column: 0,
        };
        let p = project(&b);
        assert!(p.lines.len() <= MAX_VISIBLE_LINES + 2 * LINE_OVERSCAN);
        assert_eq!(p.first, 4994);
        assert_eq!(p.total, 10002);
        b.view.top_line = 0;
        b.view.left_column = 101;
        let p = project(&b);
        assert!(p.lines[0].leading && p.lines[0].trailing);
        assert_eq!(
            p.lines[0]
                .runs
                .iter()
                .map(|r| r.text.chars().count())
                .sum::<usize>(),
            MAX_COLUMNS
        );
        assert_eq!(b.source(), source);
        b.select(vec![Selection::caret(b.byte_at(0, 103))]).unwrap();
        assert!(project(&b).lines[0].runs.iter().any(|r| r.caret));
    }
}
