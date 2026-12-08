use super::super::{
    buffer::Buffer,
    projection::{self, Run},
};
use kanto_contracts::projects::language::*;

pub(in crate::features::projects::editor) struct StyledRun {
    pub run: Run,
    pub token: &'static str,
    /// The most severe diagnostic under this text, which draws its underline.
    pub severity: Option<&'static str>,
}
pub(in crate::features::projects::editor) fn syntax_window(buffer: &Buffer) -> ByteRange {
    projected_window(buffer, &projection::project(buffer))
}
pub(in crate::features::projects::editor) fn projected_window(
    buffer: &Buffer,
    projection: &projection::Projection,
) -> ByteRange {
    let start = projection
        .lines
        .first()
        .map(|r| buffer.byte_at(r.number, r.column_start))
        .unwrap_or(0);
    let last = projection
        .lines
        .last()
        .map(|r| {
            r.runs
                .last()
                .map(|run| run.start + run.text.len())
                .unwrap_or_else(|| buffer.line_range(r.number).end)
        })
        .unwrap_or(start);
    let mut end = last.max(start).min(start + 64 * 1024).min(buffer.len());
    while !buffer.boundary(end) {
        end -= 1;
    }
    ByteRange {
        start: start as u32,
        end: end as u32,
    }
}
/// Only backend capture and diagnostic boundaries split runs. Source bytes, whitespace,
/// selection and caret identity remain unchanged; diff roles are independent.
pub(in crate::features::projects::editor) fn decorate(
    runs: Vec<Run>,
    syntax: Option<&SyntaxView>,
    diagnostics: &[LanguageDiagnostic],
) -> Vec<StyledRun> {
    let mut output = Vec::new();
    for run in runs {
        if run.text.is_empty() {
            output.push(StyledRun {
                run,
                token: "plain",
                severity: None,
            });
            continue;
        }
        let end = run.start + run.text.len();
        let captures: Vec<_> = syntax
            .into_iter()
            .flat_map(|s| &s.highlights)
            .filter(|s| (s.range.start as usize) < end && (s.range.end as usize) > run.start)
            .collect();
        let problems: Vec<(usize, usize, u8)> = diagnostics
            .iter()
            .map(|d| {
                (
                    d.range.start as usize,
                    d.range.end as usize,
                    severity_rank(d.severity),
                )
            })
            .filter(|(from, to, _)| *from < end && *to > run.start)
            .collect();
        let mut cuts = vec![run.start, end];
        for capture in &captures {
            cuts.push((capture.range.start as usize).max(run.start));
            cuts.push((capture.range.end as usize).min(end));
        }
        for (from, to, _) in &problems {
            cuts.push((*from).max(run.start));
            cuts.push((*to).min(end));
        }
        cuts.sort_unstable();
        cuts.dedup();
        for pair in cuts.windows(2) {
            let (start, end) = (pair[0], pair[1]);
            let capture = captures
                .iter()
                .filter(|s| (s.range.start as usize) <= start && (s.range.end as usize) >= end)
                .min_by(|a, b| {
                    (a.range.end - a.range.start, &a.capture)
                        .cmp(&(b.range.end - b.range.start, &b.capture))
                });
            let severity = problems
                .iter()
                .filter(|(from, to, _)| *from <= start && *to >= end)
                .map(|(_, _, rank)| *rank)
                .min();
            let text = &run.text[start - run.start..end - run.start];
            output.push(StyledRun {
                run: Run {
                    start,
                    text: text.into(),
                    selected: run.selected,
                    caret: run.caret && start == run.start,
                },
                token: capture.map(|s| token(&s.capture)).unwrap_or("plain"),
                severity: severity.map(|rank| SEVERITY[rank as usize]),
            });
        }
    }
    output
}
/// Lower ranks are more severe. A diagnostic with no severity shows as information.
fn severity_rank(severity: Option<u8>) -> u8 {
    match severity {
        Some(1) => 0,
        Some(2) => 1,
        Some(4) => 3,
        _ => 2,
    }
}
const SEVERITY: [&str; 4] = ["error", "warning", "info", "hint"];
/// The word a diagnostic's severity is shown as.
pub(in crate::features::projects::editor) fn severity_name(severity: Option<u8>) -> &'static str {
    SEVERITY[severity_rank(severity) as usize]
}
fn token(capture: &str) -> &'static str {
    match capture.split('.').next().unwrap_or("") {
        "comment" => "comment",
        "string" | "character" => "string",
        "number" | "constant" | "boolean" => "constant",
        "keyword" | "operator" => "keyword",
        "type" | "constructor" | "tag" => "type",
        "function" => "function",
        "property" | "variable" | "attribute" => "variable",
        "punctuation" => "punctuation",
        _ => "plain",
    }
}
