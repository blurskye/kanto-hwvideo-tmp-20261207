use kanto_contracts::tools::{ToolPresentation, ToolPresentationKind};
use kanto_frontend_shared::conversations::run_projection::{ToolCall, ToolStatus};
use kanto_frontend_shared::presentation::diffs::{line_diff, LineOp};
use kanto_frontend_shared::presentation::tools::decode_presentation;
use serde_json::Value;

const MAX_DIFF_PREVIEW_BYTES: usize = 24_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ToolState {
    Running,
    Unknown,
    Succeeded,
    Failed,
    Interrupted,
    Cancelled,
}

impl ToolState {
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Unknown => "unknown",
            Self::Succeeded => "done",
            Self::Failed => "failed",
            Self::Interrupted => "interrupted",
            Self::Cancelled => "cancelled",
        }
    }

    pub(crate) const fn symbol(self) -> &'static str {
        match self {
            Self::Running => "↗",
            Self::Unknown => "?",
            Self::Succeeded => "✓",
            Self::Failed => "×",
            Self::Interrupted => "!",
            Self::Cancelled => "■",
        }
    }
}

impl From<ToolStatus> for ToolState {
    fn from(status: ToolStatus) -> Self {
        match status {
            ToolStatus::Pending | ToolStatus::Running => Self::Running,
            ToolStatus::Unknown => Self::Unknown,
            ToolStatus::Succeeded => Self::Succeeded,
            ToolStatus::Failed => Self::Failed,
            ToolStatus::Interrupted => Self::Interrupted,
            ToolStatus::Cancelled => Self::Cancelled,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct ToolDisplay {
    pub(crate) call_id: String,
    pub(crate) name: String,
    presentation: ToolPresentation,
    arguments_json: String,
    arguments_streamed: bool,
    pub(crate) output: String,
    pub(crate) state: ToolState,
    duration_ms: Option<u64>,
    /// Whether the backend's presentation for this call is held here. An absent or
    /// deferred presentation is unknown, so the call is not taken for a read or a write.
    presentation_known: bool,
}

impl ToolDisplay {
    pub(crate) fn projected(tool: &ToolCall) -> Self {
        let parsed = tool
            .presentation_json
            .as_deref()
            .and_then(|raw| decode_presentation(raw).ok());
        let presentation_known = parsed.is_some();
        let mut presentation = parsed.unwrap_or_default();
        presentation.title = tool.title.clone();
        presentation.target = tool.target.clone();
        Self {
            call_id: tool.id.clone(),
            name: tool.name.clone(),
            presentation_known,
            arguments_json: if tool.arguments_json.is_empty() {
                pretty_arguments(&presentation.arguments)
            } else {
                tool.arguments_json.clone()
            },
            presentation,
            arguments_streamed: !tool.arguments_json.is_empty(),
            output: tool.details.clone(),
            state: tool.status.into(),
            duration_ms: tool.duration_ms,
        }
    }

    pub(crate) fn projection(&self) -> ToolCall {
        ToolCall {
            id: self.call_id.clone(),
            name: self.name.clone(),
            title: self.presentation.title.clone(),
            target: self.presentation.target.clone(),
            // An unknown presentation is not sent back as a default: a reload would take
            // that default for a real classification.
            presentation_json: if self.presentation_known {
                serde_json::to_string(&self.presentation).ok()
            } else {
                None
            },
            arguments_json: if self.arguments_streamed {
                self.arguments_json.clone()
            } else {
                String::new()
            },
            details: self.output.clone(),
            status: match self.state {
                ToolState::Running => ToolStatus::Running,
                ToolState::Unknown => ToolStatus::Unknown,
                ToolState::Succeeded => ToolStatus::Succeeded,
                ToolState::Failed => ToolStatus::Failed,
                ToolState::Interrupted => ToolStatus::Interrupted,
                ToolState::Cancelled => ToolStatus::Cancelled,
            },
            duration_ms: self.duration_ms,
        }
    }

    pub(crate) fn started(
        call_id: String,
        name: String,
        target: Option<String>,
        presentation_json: Option<String>,
    ) -> Self {
        let parsed = presentation_json
            .as_deref()
            .and_then(|raw| decode_presentation(raw).ok());
        let presentation_known = parsed.is_some();
        let mut presentation = parsed.unwrap_or_default();
        if target.is_some() {
            presentation.target = target;
        }
        let arguments_json = pretty_arguments(&presentation.arguments);
        Self {
            call_id,
            name,
            presentation,
            presentation_known,
            arguments_json,
            arguments_streamed: false,
            output: String::new(),
            state: ToolState::Running,
            duration_ms: None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn restored(
        call_id: String,
        name: String,
        target: Option<String>,
        presentation_json: Option<String>,
        output: String,
        ok: bool,
    ) -> Self {
        let mut tool = Self::started(call_id, String::new(), None, None);
        tool.finish(name, target, presentation_json, output, ok, None);
        tool
    }

    /// Historical absence is not success. Keep exact received source even when
    /// its bounded presentation omitted a preview.
    pub(crate) fn restored_observed(
        call_id: String,
        name: String,
        target: Option<String>,
        presentation_json: Option<String>,
        output: String,
        ok: Option<bool>,
    ) -> Self {
        let mut tool = Self::started(call_id, String::new(), None, None);
        tool.finish_observed(name, target, presentation_json, output, ok, None, None);
        tool
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn finish(
        &mut self,
        name: String,
        target: Option<String>,
        presentation_json: Option<String>,
        output: String,
        ok: bool,
        duration_ms: Option<u64>,
    ) {
        self.finish_observed(
            name,
            target,
            presentation_json,
            output,
            Some(ok),
            None,
            duration_ms,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn finish_observed(
        &mut self,
        name: String,
        target: Option<String>,
        presentation_json: Option<String>,
        output: String,
        ok: Option<bool>,
        outcome: Option<kanto_contracts::runs::ToolOutcome>,
        duration_ms: Option<u64>,
    ) {
        self.name = name;
        if let Some(raw) = presentation_json.as_deref() {
            let parsed = decode_presentation(raw).ok();
            self.presentation_known = parsed.is_some();
            self.presentation = parsed.unwrap_or_default();
        }
        if target.is_some() {
            self.presentation.target = target;
        }
        let arguments = pretty_arguments(&self.presentation.arguments);
        if !self.arguments_streamed && !arguments.is_empty() {
            self.arguments_json = arguments;
        }
        self.output = output;
        self.state = ToolStatus::from_result(
            &self.name,
            ok,
            &self.output,
            self.presentation.project_details.as_ref(),
            outcome,
        )
        .into();
        self.duration_ms = self.presentation.duration_ms.or(duration_ms);
    }

    pub(crate) fn title(&self) -> String {
        let title = if self.presentation.title.trim().is_empty() {
            self.name.replace("__", " / ").replace('_', " ")
        } else {
            self.presentation.title.clone()
        };
        let target = self
            .presentation
            .target
            .as_deref()
            .filter(|value| !value.trim().is_empty())
            .map(|value| format!(" {value}"))
            .unwrap_or_default();
        let duration = self
            .duration_ms
            .map(|value| format!(" · {}", format_duration(value)))
            .unwrap_or_default();
        display_text(&format!(
            "{title}{target} · {}{duration}",
            self.state.label()
        ))
    }

    pub(crate) fn presentation(&self) -> &ToolPresentation {
        &self.presentation
    }

    /// Whether the backend's presentation for this call is held. Unknown calls stay on
    /// screen instead of folding into a summary.
    pub(crate) fn presentation_known(&self) -> bool {
        self.presentation_known
    }
    pub(crate) fn duration_ms(&self) -> Option<u64> {
        self.duration_ms
    }

    pub(crate) fn apply_presentation(&mut self, raw: &str) -> anyhow::Result<()> {
        let presentation = decode_presentation(raw)?;
        if !self.arguments_streamed {
            self.arguments_json = pretty_arguments(&presentation.arguments);
        }
        self.duration_ms = presentation.duration_ms.or(self.duration_ms);
        self.presentation = presentation;
        self.presentation_known = true;
        Ok(())
    }

    /// Exact received argument deltas when available, otherwise a readable
    /// serialization of the actual structured presentation (not original wire).
    pub(crate) fn arguments(&self) -> &str {
        &self.arguments_json
    }

    pub(crate) fn arguments_known(&self) -> bool {
        self.arguments_streamed && serde_json::from_str::<Value>(&self.arguments_json).is_ok()
    }

    pub(crate) fn body(&self, expanded: bool) -> Vec<String> {
        self.raw_body(expanded)
            .into_iter()
            .map(|line| display_text(&line))
            .collect()
    }

    fn raw_body(&self, expanded: bool) -> Vec<String> {
        if !expanded {
            if matches!(
                self.state,
                ToolState::Failed | ToolState::Interrupted | ToolState::Cancelled
            ) {
                return self
                    .output
                    .lines()
                    .take(1)
                    .map(|line| line.chars().take(280).collect())
                    .collect();
            }
            return self
                .presentation
                .sources
                .as_ref()
                .map(|sources| {
                    let mut lines = sources
                        .links
                        .iter()
                        .take(4)
                        .map(|source| source.url.clone())
                        .collect::<Vec<_>>();
                    if sources.links.len() > 4 {
                        lines.push(format!("+{} returned links", sources.links.len() - 4));
                    }
                    if sources.more {
                        lines.push("More result details in expanded output.".into());
                    }
                    lines
                })
                .unwrap_or_default();
        }
        if matches!(
            self.presentation.kind,
            ToolPresentationKind::Edit | ToolPresentationKind::Write
        ) {
            return self.file_diff(expanded);
        }
        let mut sections = Vec::new();
        if !self.arguments_json.trim().is_empty() {
            sections.push(self.arguments_json.clone());
        }
        if !self.output.trim().is_empty() {
            sections.push(self.output.clone());
        }
        if sections.is_empty() {
            if let Some(reason) = self.presentation.preview_omitted.as_deref() {
                sections.push(reason.into());
            }
        }
        sections.join("\n").lines().map(str::to_owned).collect()
    }

    fn file_diff(&self, expanded: bool) -> Vec<String> {
        if let Some(kanto_contracts::tools::project::ProjectToolDetails::FileEdits {
            files,
            omitted_files,
        }) = &self.presentation.project_details
        {
            let mut lines = Vec::new();
            for file in files {
                lines.push(format!("Applied: {}", file.path));
                lines.extend(unified_diff(&file.before, &file.after, expanded));
            }
            if *omitted_files > 0 {
                lines.push(format!("{omitted_files} more changed files not shown."));
            }
            lines.extend(self.output.lines().map(str::to_owned));
            return lines;
        }
        let (Some(before), Some(after)) = (
            self.presentation.before.as_deref(),
            self.presentation.after.as_deref(),
        ) else {
            let mut lines = vec!["Earlier version unknown; no diff.".into()];
            if let Some(reason) = self.presentation.preview_omitted.as_deref() {
                lines.extend(reason.lines().map(str::to_owned));
            }
            if let Some(after) = self.presentation.after.as_deref() {
                lines.push(
                    if self.state == ToolState::Succeeded {
                        "New file (earlier version unknown):"
                    } else {
                        "Requested change (not confirmed):"
                    }
                    .into(),
                );
                lines.extend(after.split('\n').map(str::to_owned));
            }
            if !self.output.is_empty() {
                lines.extend(self.output.split('\n').map(str::to_owned));
            }
            return lines;
        };
        if before == after && !after.is_empty() {
            return std::iter::once("File (no changes):".into())
                .chain(after.split('\n').map(str::to_owned))
                .collect();
        }
        let mut lines = unified_diff(before, after, expanded);
        if self.state != ToolState::Succeeded {
            lines.insert(0, "Before and after:".into());
        }
        lines
    }
}

fn pretty_arguments(value: &Value) -> String {
    if value.is_null() || value.as_object().is_some_and(serde_json::Map::is_empty) {
        String::new()
    } else {
        serde_json::to_string_pretty(value).unwrap_or_default()
    }
}

fn format_duration(milliseconds: u64) -> String {
    if milliseconds < 1_000 {
        format!("{milliseconds} ms")
    } else {
        format!("{:.1} s", milliseconds as f64 / 1_000.0)
    }
}

/// Never pass untrusted terminal escapes/control bytes to Ratatui. Replacement
/// keeps UTF-8 byte lengths stable so source anchors still address exact copy.
/// Raw source is retained separately, including tabs/CR/final newlines.
pub(crate) fn display_text(value: &str) -> String {
    value.chars().map(|c| {
        if c == '\t' { ' ' }
        else if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}') {
            match c.len_utf8() { 1 => '?', 2 => '·', _ => '�' }
        } else { c }
    }).collect()
}

pub(crate) fn unified_diff(before: &str, after: &str, expanded: bool) -> Vec<String> {
    if before.len().saturating_add(after.len()) > MAX_DIFF_PREVIEW_BYTES {
        return vec![format!(
            "Diff not shown in the terminal: {} before and after. The saved file is unchanged.",
            kanto_frontend_shared::presentation::saved_files::size_label(
                before.len().saturating_add(after.len()) as u64,
            )
        )];
    }
    let newline_changed = before.ends_with('\n') != after.ends_with('\n');
    let before = before.lines().map(str::to_owned).collect::<Vec<_>>();
    let after = after.lines().map(str::to_owned).collect::<Vec<_>>();
    if before.len().saturating_add(after.len()) > 4_000 {
        return vec![format!(
            "Diff omitted: {} lines before, {} lines after.",
            before.len(),
            after.len()
        )];
    }
    let ops = line_diff(&before, &after);
    let added = ops.iter().filter(|op| matches!(op, LineOp::Add(_))).count();
    let removed = ops
        .iter()
        .filter(|op| matches!(op, LineOp::Remove(_)))
        .count();
    let mut rendered = vec![format!("@@ +{added} -{removed} @@")];
    let changed = ops
        .iter()
        .enumerate()
        .filter_map(|(index, op)| (!matches!(op, LineOp::Context(_))).then_some(index))
        .collect::<Vec<_>>();
    let mut old_line = 1usize;
    let mut new_line = 1usize;
    let mut skipped = 0usize;
    for (index, op) in ops.iter().enumerate() {
        let visible = expanded || changed.iter().any(|changed| index.abs_diff(*changed) <= 3);
        if !visible {
            skipped += 1;
            match op {
                LineOp::Context(_) => {
                    old_line += 1;
                    new_line += 1;
                }
                LineOp::Remove(_) => old_line += 1,
                LineOp::Add(_) => new_line += 1,
            }
            continue;
        }
        if skipped > 0 {
            rendered.push(format!("  … {skipped} unchanged lines"));
            skipped = 0;
        }
        match op {
            LineOp::Context(text) => {
                rendered.push(format!("  {old_line:>4} {new_line:>4}  {text}"));
                old_line += 1;
                new_line += 1;
            }
            LineOp::Remove(text) => {
                rendered.push(format!("- {old_line:>4}      {text}"));
                old_line += 1;
            }
            LineOp::Add(text) => {
                rendered.push(format!("+      {new_line:>4}  {text}"));
                new_line += 1;
            }
        }
    }
    if skipped > 0 {
        rendered.push(format!("  … {skipped} unchanged lines"));
    }
    match (before.last(), after.last()) {
        _ if before.is_empty() && after.is_empty() => rendered.push("  No content changes".into()),
        _ if removed == 0 && added == 0 && newline_changed => {
            rendered.push("\\ Final newline changed".into())
        }
        _ => {}
    }
    rendered
}

#[cfg(test)]
mod tests;
