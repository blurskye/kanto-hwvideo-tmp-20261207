//! Inline semantic results over captured facts, not argument/result wire dumps.
use super::super::*;
use super::{arguments, diff, failed, kind, structured, target, K};
use kanto_contracts::tools::project::{CommandStatus, ProjectToolDetails};

pub(in crate::tui::transcript) fn render_body(
    t: &Transcript,
    b: &Block,
    tool: &ToolDisplay,
    expanded: bool,
) -> Vec<SourceLine> {
    let p = tool.presentation();
    // A refused call keeps its ordinary row so the denial stays visible.
    if let Some(piece) = p
        .piece
        .as_ref()
        .filter(|piece| !piece.is_interactive() && !failed(tool))
    {
        return super::super::pieces::render(b, piece);
    }
    let mut card = Inset {
        t,
        b,
        lines: Vec::new(),
        section: 0,
        row: 0,
    };
    if !expanded {
        return card.lines;
    }
    if let Some(script) = t.script(b) {
        card.begin();
        card.text(script.code.as_deref().unwrap_or_default(), TEXT);
        card.end();
        if !script.calls.is_empty() {
            card.begin();
            for call in script.calls {
                card.text(
                    &format!(
                        "{}  {}  {}  {}",
                        if call.failed {
                            "Failed"
                        } else if call.pending {
                            "Running"
                        } else {
                            "Done"
                        },
                        call.name,
                        call.target,
                        call.duration_ms
                            .map(tool_views::format_duration)
                            .unwrap_or_default()
                    ),
                    if call.failed { RED } else { TEXT },
                );
            }
            card.end();
        }
        if !script.output.is_empty() {
            card.panel("Output");
            let count = script.output.lines().count();
            let open = t.script_output_open.contains(&b.id);
            for line in script.output.lines().take(if open {
                usize::MAX
            } else {
                tool_views::OUTPUT_FOLD
            }) {
                card.text(line, TEXT);
            }
            if count > tool_views::OUTPUT_FOLD {
                card.text(
                    &if open {
                        "Show less".into()
                    } else {
                        format!("Show all {count} lines")
                    },
                    LINK,
                );
            }
            card.end();
        }
        return card.lines;
    }

    if let Some(sources) = &p.sources {
        card.panel("Search results");
        for source in &sources.links {
            card.text(&source.title, LINK);
            card.text(&source.url, MUTED);
            if let Some(excerpt) = &source.excerpt {
                card.text(excerpt, TEXT);
            }
        }
        if sources.more {
            card.text("i show full output", MUTED);
        }
        card.end();
        return card.lines;
    }
    if let Some(ProjectToolDetails::FileEdits {
        files,
        omitted_files,
    }) = &p.project_details
    {
        if tool.state != ToolState::Succeeded {
            card.panel("Some changes were made · the tool failed");
            card.text("Changed files:", MUTED);
            card.end();
        }
        if files.is_empty() && *omitted_files == 0 {
            card.panel("File changes");
            card.text("No files changed.", MUTED);
            card.end();
        }
        for (index, file) in files.iter().take(256).enumerate() {
            use kanto_contracts::tools::project::FileChangeKind;
            match file.kind {
                FileChangeKind::Created => card.file(
                    &format!("Created {}", file.path),
                    None,
                    &file.after,
                    false,
                    Some(index),
                    false,
                ),
                FileChangeKind::Deleted => card.file(
                    &format!("Deleted {}", file.path),
                    None,
                    &file.before,
                    false,
                    Some(index),
                    false,
                ),
                FileChangeKind::Modified => card.file(
                    &file.path,
                    Some(&file.before),
                    &file.after,
                    true,
                    Some(index),
                    false,
                ),
            }
        }
        let more = files.len().saturating_sub(256);
        if more > 0 || *omitted_files > 0 {
            card.panel("More files");
            if more > 0 {
                card.text(&format!("{more} more files"), MUTED);
            }
            if *omitted_files > 0 {
                card.text(
                    &format!("File previews not captured: {omitted_files}"),
                    MUTED,
                );
            }
            card.end();
        }
        if tool.state != ToolState::Succeeded
            || files
                .iter()
                .any(|file| file.kind != kanto_contracts::tools::project::FileChangeKind::Modified)
        {
            card.output("Output", &tool.output);
        }
        return card.lines;
    }
    // Arguments of a call the presentation gives no outcome for, one field per row.
    if matches!(kind(tool), K::Other | K::Command) && p.project_details.is_none() {
        let rows = argument_rows(&arguments(tool));
        if !rows.is_empty() {
            card.panel("Input");
            for row in rows {
                card.text(&row, TEXT);
            }
            card.end();
        }
    }
    match kind(tool) {
        K::Read if tool.state == ToolState::Succeeded => {
            if let Some(source) = p.after.as_deref() {
                card.file(&target(tool), None, source, false, None, true);
            } else {
                // The backend output already includes its header and source locations.
                card.output("Output", &tool.output);
            }
        }
        K::Write | K::Edit if tool.state == ToolState::Succeeded && p.after.is_some() => {
            card.file(
                &target(tool),
                p.before.as_deref(),
                p.after.as_deref().unwrap(),
                kind(tool) == K::Edit,
                None,
                true,
            );
        }
        K::Write | K::Edit => {
            if tool.state != ToolState::Succeeded {
                card.output("Output", &tool.output);
            }
        }
        K::Command => {
            // The transcript header is already `$ recorded command`. One inset,
            // no Ran / Command / Output stack, and stdout is never JSON-decoded.
            card.begin();
            let args = arguments(tool);
            if let Some(cwd) = args
                .get("cwd")
                .and_then(|v| v.as_str())
                .filter(|cwd| *cwd != ".")
            {
                card.text(&format!("Directory  {cwd}"), MUTED);
            }
            let output = super::command_output(tool);
            if output.is_empty() {
                card.text(
                    if tool.state == ToolState::Running {
                        "Waiting for output"
                    } else {
                        "(no output)"
                    },
                    MUTED,
                );
            } else {
                card.text(output, TEXT);
            }
            if let Some(ProjectToolDetails::Command(outcome)) = &p.project_details {
                let state = match outcome.status {
                    CommandStatus::Exited if outcome.exit_code == Some(0) => None,
                    CommandStatus::Exited => {
                        outcome.exit_code.map(|c| format!("Exited with code {c}"))
                    }
                    CommandStatus::TimedOut => Some("Timed out".into()),
                    CommandStatus::Cancelled => Some("Cancelled".into()),
                    CommandStatus::OutputLimit => Some("Output limit reached".into()),
                    CommandStatus::Failed => Some("Failed".into()),
                };
                if let Some(state) = state {
                    card.text(
                        &format!(
                            "{state}{}",
                            outcome
                                .signal
                                .map(|s| format!(" · signal {s}"))
                                .unwrap_or_default()
                        ),
                        RED,
                    );
                } else if let Some(signal) = outcome.signal {
                    card.text(&format!("signal {signal}"), RED);
                }
            }
            card.end();
        }
        K::Memory if tool.state == ToolState::Succeeded && !tool.output.is_empty() => {
            card.panel("Memory");
            card.markdown(&kanto_frontend_shared::memory::result::markdown(
                &tool.output,
            ));
            card.end();
        }
        K::List => card.output("Files / entries", &tool.output),
        K::Search => card.output("Search results", &tool.output),
        K::Fetch => card.output("Fetched content", &tool.output),
        K::Delegate => card.output("Delegation result", &tool.output),
        _ => card.output(
            if tool.state == ToolState::Running {
                "Waiting for result"
            } else {
                "Result"
            },
            &tool.output,
        ),
    }
    card.lines
}

struct Inset<'a> {
    t: &'a Transcript,
    b: &'a Block,
    lines: Vec<SourceLine>,
    section: usize,
    row: usize,
}
const UNIT: usize = usize::MAX / 4096;
impl Inset<'_> {
    fn push(&mut self, text: Line<'static>, layout: SourceLayout, line: usize) {
        self.lines.push(SourceLine {
            anchor: SourceAnchor {
                block: self.b.id.0,
                line,
                byte: 0,
            },
            line: text,
            layout,
        });
    }
    fn begin(&mut self) {
        self.row = 0;
        self.section += 1;
    }
    fn panel(&mut self, title: &str) {
        self.begin();
        self.push(
            Line::styled(display_text(title), style(MUTED, self.t.no_color)),
            SourceLayout::CodeHeader,
            self.section * UNIT - 2,
        );
    }
    fn end(&mut self) {
        self.push(
            Line::styled("", style(MUTED, self.t.no_color)),
            SourceLayout::CodeBottom,
            self.section * UNIT - 1,
        );
    }
    fn row(&mut self, text: Line<'static>, layout: SourceLayout) {
        let line = (self.section - 1) * UNIT + self.row;
        self.row += 1;
        self.push(text, layout, line);
    }
    fn text(&mut self, text: &str, color: ratatui::style::Color) {
        for line in text.split('\n') {
            self.row(
                Line::styled(display_text(line), style(color, self.t.no_color)),
                SourceLayout::ToolBody {
                    gutter: String::new(),
                },
            );
        }
    }
    fn markdown(&mut self, text: &str) {
        let mut rendered = Markdown::default();
        rendered.replace(text.to_owned(), false, self.t.no_color, true);
        for line in rendered.lines {
            self.row(
                line,
                SourceLayout::ToolBody {
                    gutter: String::new(),
                },
            );
        }
    }
    fn output(&mut self, title: &str, output: &str) {
        self.panel(title);
        if output.is_empty() {
            self.text("(no output)", MUTED);
        } else {
            for line in structured::rows(kind(self.b.tool.as_ref().unwrap()), output) {
                self.text(&line, TEXT);
            }
        }
        self.end();
    }
    fn painted(&self, source: ToolSource) -> Vec<SourceLine> {
        self.t
            .tool_target(self.b.id)
            .and_then(|target| self.t.tool_source_lines(&target, source).ok())
            .unwrap_or_default()
    }
    fn file(
        &mut self,
        path: &str,
        before: Option<&str>,
        after: &str,
        changed: bool,
        index: Option<usize>,
        merged: bool,
    ) {
        if merged {
            self.begin();
        } else {
            self.panel(path);
        }
        let source_lines = |s: &str| -> Vec<String> {
            if s.is_empty() {
                Vec::new()
            } else {
                s.strip_suffix('\n')
                    .unwrap_or(s)
                    .split('\n')
                    .map(str::to_owned)
                    .collect()
            }
        };
        let new = source_lines(after);
        let painted = self.painted(index.map(ToolSource::FileAfter).unwrap_or_else(|| {
            if self.b.tool.as_ref().unwrap().presentation().after.is_some() {
                ToolSource::After
            } else {
                ToolSource::Output
            }
        }));
        if changed && before.is_some_and(|old| old != after) {
            let old = source_lines(before.unwrap());
            let painted_before = self.painted(
                index
                    .map(ToolSource::FileBefore)
                    .unwrap_or(ToolSource::Before),
            );
            let (rows, count) = diff::rows(
                self.b.id,
                (self.section - 1) * UNIT + self.row,
                &old,
                &new,
                &painted_before,
                &painted,
                self.t.no_color,
            );
            self.row += count;
            self.lines.extend(rows);
            if old == new {
                self.text("Only the final newline differs.", MUTED);
            }
        } else {
            if changed && before == Some(after) {
                self.text("No changes", MUTED);
            }
            if new.is_empty() {
                self.text("Empty file", MUTED);
            }
            let digits = new.len().max(1).to_string().len();
            for (index, text) in new.iter().enumerate() {
                let line = painted
                    .get(index)
                    .map(|row| row.line.clone())
                    .unwrap_or_else(|| {
                        Line::styled(display_text(text), style(TEXT, self.t.no_color))
                    });
                self.row(
                    line,
                    SourceLayout::CodeRow {
                        number: index + 1,
                        digits,
                    },
                );
            }
        }
        self.end();
    }
}

/// Readable rows for a call's arguments: one row per field, and a multi-line text field
/// as its real lines rather than one escaped string.
fn argument_rows(arguments: &serde_json::Value) -> Vec<String> {
    let mut rows = Vec::new();
    match arguments {
        serde_json::Value::Object(fields) => {
            for (key, value) in fields {
                match value {
                    serde_json::Value::String(text) if text.contains('\n') => {
                        rows.push(format!("{key}:"));
                        rows.extend(text.lines().map(|line| format!("  {line}")));
                    }
                    serde_json::Value::String(text) => rows.push(format!("{key}: {text}")),
                    other => rows.push(format!("{key}: {other}")),
                }
            }
        }
        serde_json::Value::Null => {}
        other => rows.push(other.to_string()),
    }
    rows
}
