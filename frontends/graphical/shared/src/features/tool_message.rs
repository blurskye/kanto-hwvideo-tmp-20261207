//! Tool message rendering: details, output and the presentation parser.
use crate::components::shared::copy_button::CopyButton;
use crate::components::shared::icons::ToolIcon;
use crate::features::conversations::state::ToolCallDisplay;
use crate::features::conversations::state::ToolStatus;
use crate::features::conversations::transcript::captured_syntax::{
    self, EvidenceContext, PaintedLine, SyntaxNote, SyntaxPaint,
};
use crate::features::conversations::transcript::TranscriptDiffLayout;
use crate::primitives::controls::{Button, Div, Header};
use dioxus::prelude::*;
use kanto_contracts::conversations::captured_syntax::{
    CapturedEvidence, EvidenceFile, EvidenceSide,
};
use kanto_contracts::tools::{ToolPresentation, ToolPresentationKind};
use kanto_frontend_shared::presentation::diffs::{line_diff, LineOp};
pub(crate) use kanto_frontend_shared::presentation::tool_summary::tool_summary;
use std::{cell::RefCell, rc::Rc};
mod phone;

#[component]
pub(crate) fn ToolDetails(
    tool: ToolCallDisplay,
    epoch: u64,
    #[props(default)] embedded: bool,
    #[props(default)] evidence_context: Option<EvidenceContext>,
) -> Element {
    let presentation = parse_tool_presentation(&tool);
    let evidence = captured_syntax::metadata(&tool);
    let kind = presentation
        .as_ref()
        .map(|value| value.kind)
        .unwrap_or(ToolPresentationKind::Other);
    if let Some(kanto_contracts::tools::project::ProjectToolDetails::FileEdits {
        files,
        omitted_files,
    }) = presentation
        .as_ref()
        .and_then(|p| p.project_details.clone())
    {
        // The diffs already show what a successful edit wrote; its text output repeats them.
        let repeats_diffs =
            tool.status == ToolStatus::Succeeded && !files.is_empty() && omitted_files == 0;
        return rsx! {
            for (index, file) in files.into_iter().enumerate() {
                Div { key: "{file.path}", class: "phone-file-edit",
                    FileWriteMessage { open: true, epoch, evidence_context: evidence_context.clone(),
                        evidence: captured_syntax::for_file(&evidence, EvidenceFile::FileEdit { index: index as u16 }), presentation: ToolPresentation {
                        kind: ToolPresentationKind::Edit, target: Some(file.path), before: Some(file.before), after: Some(file.after), ..Default::default()
                    } }
                }
            }
            if omitted_files > 0 { p { class: "text-xs text-kanto-muted", "{omitted_files} more files changed, too large to preview." } }
            if !repeats_diffs { ToolOutput { tool } }
        };
    }
    if tool.status == ToolStatus::Succeeded
        && matches!(
            kind,
            ToolPresentationKind::Write | ToolPresentationKind::Edit
        )
    {
        if let Some(presentation) = presentation.clone() {
            // The textual output carries diagnostics that the diff preview cannot show.
            return rsx! { FileWriteMessage { presentation, open: true, epoch, embedded, evidence_context,
            evidence: captured_syntax::for_file(&evidence, EvidenceFile::Presentation) }
            if !tool.details.is_empty() { ToolOutput { tool } } };
        }
    }
    rsx! { ToolOutput { tool } }
}
pub(crate) fn use_tool_toggle(default: bool, revision: (u64, bool)) -> (bool, EventHandler<()>) {
    let mut local = use_signal(|| None::<((u64, bool), bool)>);
    let value = local()
        .filter(|(seen, _)| *seen == revision)
        .map_or(default, |(_, value)| value);
    (
        value,
        EventHandler::new(move |_| {
            let value = (*local.peek())
                .filter(|(seen, _)| *seen == revision)
                .map_or(default, |(_, value)| value);
            local.set(Some((revision, !value)));
        }),
    )
}
#[component]
pub(crate) fn ToolOutput(tool: ToolCallDisplay) -> Element {
    let output = if tool.details.is_empty() {
        tool.arguments_json.clone()
    } else {
        tool.details.clone()
    };
    if output.is_empty() {
        return rsx! {};
    }
    // Saved memories are prose the user wrote or the model summarised: show them as
    // rendered text without the internal ids. Copy still gives the exact output.
    let memory = !tool.details.is_empty()
        && tool.status == ToolStatus::Succeeded
        && parse_tool_presentation(&tool).is_some_and(|p| p.kind == ToolPresentationKind::Memory);
    rsx! {
        Div { class: "tool-raw-output",
            Div { class: "flex min-h-8 items-center justify-between gap-2 text-xs text-kanto-muted",
                span { if tool.details.is_empty() { "Arguments" } else { "Output" } }
                CopyButton { content: output.clone(), label: "Copy tool content", copied_label: "Copied tool content" }
            }
            if memory {
                crate::features::conversations::transcript::Markdown { content: kanto_frontend_shared::memory::result::markdown(&output), class: "tool-memory-output py-2 text-[13px] text-kanto-secondary" }
            } else {
                pre { class: "tool-code overflow-x-auto whitespace-pre-wrap py-2 font-mono leading-[1.55] text-kanto-secondary [overflow-wrap:anywhere]", "{output}" }
            }
        }
    }
}

pub(crate) fn parse_tool_presentation(tool: &ToolCallDisplay) -> Option<ToolPresentation> {
    kanto_frontend_shared::presentation::tools::decode_presentation(
        tool.presentation_json.as_deref()?,
    )
    .ok()
}

pub(crate) fn tool_status_label(status: ToolStatus) -> &'static str {
    match status {
        ToolStatus::Pending => "Preparing",
        ToolStatus::Running => "Running",
        ToolStatus::Succeeded => "Done",
        ToolStatus::Failed => "Failed",
        ToolStatus::Interrupted => "Interrupted",
        ToolStatus::Cancelled => "Stopped",
        ToolStatus::Unknown => "Unknown",
    }
}
pub(crate) fn format_duration(milliseconds: u64) -> String {
    if milliseconds < 1_000 {
        format!("{milliseconds} ms")
    } else {
        format!("{:.1} s", milliseconds as f64 / 1_000.0)
    }
}
#[component]
pub(crate) fn FileWriteMessage(
    presentation: ToolPresentation,
    #[props(default)] open: bool,
    #[props(default)] epoch: u64,
    #[props(default)] embedded: bool,
    #[props(default)] evidence_context: Option<EvidenceContext>,
    #[props(default)] evidence: Vec<CapturedEvidence>,
) -> Element {
    let mut visible = use_signal(|| false);
    let (before_syntax, before_failed) = captured_syntax::use_syntax(
        presentation.before.clone().unwrap_or_default(),
        evidence
            .iter()
            .find(|e| e.side == EvidenceSide::Before)
            .cloned(),
        evidence_context.clone(),
        visible(),
    );
    let (after_syntax, after_failed) = captured_syntax::use_syntax(
        presentation.after.clone().unwrap_or_default(),
        evidence
            .iter()
            .find(|e| e.side == EvidenceSide::After)
            .cloned(),
        evidence_context,
        visible(),
    );
    let syntax_failed = before_failed || after_failed;
    let diff_cache = use_hook(|| Rc::new(RefCell::new(None::<(String, String, Rc<Vec<DiffRow>>)>)));
    let transcript_layout = try_use_context::<TranscriptDiffLayout>();
    let viewport = try_use_context::<crate::Viewport>();
    let split_layout = transcript_layout.map_or_else(
        || viewport.is_none_or(|size| size.0().0 > TranscriptDiffLayout::SPLIT_BREAKPOINT),
        |layout| *layout.0.read(),
    );
    let phone_layout =
        crate::routes::use_adaptive_layout()() == crate::routes::AdaptiveLayout::Mobile;
    let (expanded, toggle_expanded) = use_tool_toggle(open && !phone_layout, (epoch, false));
    let path = presentation
        .target
        .clone()
        .unwrap_or_else(|| "file".to_owned());
    let (Some(before), Some(after)) = (presentation.before.clone(), presentation.after.clone())
    else {
        let reason = presentation
            .preview_omitted
            .unwrap_or_else(|| "A diff preview is unavailable for this file.".to_owned());
        let action = if presentation.kind == ToolPresentationKind::Edit {
            "Edited"
        } else {
            "Wrote"
        };
        return rsx! {
            article { class: "transcript-file-evidence my-1 overflow-hidden rounded-xl border border-kanto-border bg-kanto-content text-kanto-primary",
                onvisible: move |event: VisibleEvent| visible.set(event.is_intersecting().unwrap_or(false)),
                if !embedded {
                Header { class: "flex min-h-10 items-center gap-3 border-b border-kanto-border px-3 max-[768px]:min-h-12",
                    ToolIcon { kind: presentation.kind }
                    span { class: "min-w-0 flex-1 truncate text-[13px] font-medium", title: "{path}", "{action} {path}" }
                    if let Some(duration) = presentation.duration_ms.map(format_duration) {
                        span { class: "shrink-0 text-[11px] tabular-nums text-kanto-muted", "{duration}" }
                    }
                }
                }
                if embedded || phone_layout { if let Some(content) = presentation.after.clone() { phone::FileActions { content, path: path.clone() } } }
                p { class: "px-3 py-3 text-xs leading-[1.5] text-kanto-secondary", "{reason}" }
                SyntaxNote { before: before_syntax.clone(), after: after_syntax.clone(), failed: syntax_failed }
                if let Some(content) = presentation.after {
                    SourceCode { content: content.clone(), syntax: after_syntax }
                    if !embedded { CopyButton { content, label: "Copy written file", copied_label: "Copied written file" } }
                }
            }
        };
    };
    let before_lines = before.lines().count();
    let after_lines = after.lines().count();
    let newline_note = newline_note(&before, &after);
    if before_lines.saturating_add(after_lines) > 4_000 {
        let copy_content = after.clone();
        return rsx! {
            article { class: "transcript-file-evidence my-1 overflow-hidden rounded-xl border border-kanto-border bg-kanto-content text-kanto-primary",
                onvisible: move |event: VisibleEvent| visible.set(event.is_intersecting().unwrap_or(false)),
                if !embedded {
                Header { class: "flex min-h-10 items-center gap-3 border-b border-kanto-border px-3 max-[768px]:min-h-12",
                    ToolIcon { kind: presentation.kind }
                    span { class: "min-w-0 flex-1 truncate text-[13px] font-medium", "Edited {path}" }
                    CopyButton { content: copy_content, label: "Copy written file", copied_label: "Copied written file" }
                }
                }
                if embedded || phone_layout { phone::FileActions { content: after.clone(), path: path.clone() } }
                p { class: "px-3 py-3 text-xs leading-[1.5] text-kanto-muted", "Too large to diff ({before_lines} → {after_lines} lines). The new file is shown below." }
                if let Some(note) = newline_note {
                    p { class: "px-3 pb-3 text-xs text-kanto-muted", "{note}" }
                }
                SyntaxNote { before: before_syntax.clone(), after: after_syntax.clone(), failed: syntax_failed }
                SourceCode { content: after, syntax: after_syntax }
            }
        };
    }
    let rows = {
        let mut cache = diff_cache.borrow_mut();
        match cache.as_ref() {
            Some((old, new, rows)) if old == &before && new == &after => rows.clone(),
            _ => {
                let rows = Rc::new(build_diff_rows(&before, &after));
                *cache = Some((before.clone(), after.clone(), rows.clone()));
                rows
            }
        }
    };
    let added = rows
        .iter()
        .filter(|row| {
            row.new
                .as_ref()
                .is_some_and(|cell| cell.kind == DiffKind::Add)
        })
        .count();
    let removed = rows
        .iter()
        .filter(|row| {
            row.old
                .as_ref()
                .is_some_and(|cell| cell.kind == DiffKind::Remove)
        })
        .count();
    let summary = if before.is_empty() {
        format!("Wrote {path} · +{added}")
    } else if added == 0 && removed == 0 && newline_note.is_some() {
        format!("Edited {path} · {}", newline_note.unwrap())
    } else if added == 0 && removed == 0 {
        format!("Wrote {path} · unchanged")
    } else {
        format!("Edited {path} · +{added} −{removed}")
    };
    let file_name = path.rsplit(['/', '\\']).next().unwrap_or(&path);
    let compact_summary = if before.is_empty() {
        format!("{file_name} · +{added}")
    } else if added == 0 && removed == 0 && newline_note.is_some() {
        format!("{file_name} · {}", newline_note.unwrap())
    } else if added == 0 && removed == 0 {
        format!("{file_name} · unchanged")
    } else {
        format!("{file_name} · +{added} −{removed}")
    };
    let single_side = added == 0 || removed == 0;
    let unchanged = before == after;
    // New/unchanged writes keep the entire captured after-source in one pane.
    let display_rows = visible_diff_rows(&rows, expanded || unchanged || before.is_empty());
    let has_hidden_context = display_rows.iter().any(|row| row.skipped.is_some());
    // A new file is all changes, so there is nothing to switch between.
    let has_hidden_context_or_open = !before.is_empty() && (has_hidden_context || expanded);
    let copy_content = after.clone();

    rsx! {
        article { class: "transcript-file-evidence file-diff my-1 w-full overflow-hidden rounded-xl border border-kanto-border bg-kanto-content text-kanto-primary", aria_label: "{summary}",
            onvisible: move |event: VisibleEvent| visible.set(event.is_intersecting().unwrap_or(false)),
            if !embedded {
            Header { class: "file-diff-header flex min-h-10 items-center gap-2 border-b border-kanto-border px-3 max-[768px]:min-h-12 max-[560px]:flex-wrap max-[560px]:py-1",
                ToolIcon { kind: presentation.kind }
                span { class: "file-diff-summary-full min-w-0 flex-1 truncate text-[13px] font-medium max-[560px]:hidden", "{summary}" }
                span { class: "file-diff-summary-compact hidden min-w-0 basis-full py-1 text-[13px] font-medium leading-[1.35] max-[560px]:block", title: "{path}", "{compact_summary}" }
                if let Some(duration) = presentation.duration_ms.map(format_duration) {
                    span { class: "file-diff-duration shrink-0 text-[11px] tabular-nums text-kanto-muted max-[560px]:hidden", "{duration}" }
                }
                if !unchanged && has_hidden_context_or_open {
                    Button {
                        class: "min-h-7 cursor-pointer rounded-md border-0 bg-transparent px-2 text-[11px] text-kanto-muted transition-colors duration-150 hover:bg-kanto-hover hover:text-kanto-primary focus-visible:outline-2 focus-visible:outline-kanto-accent max-[768px]:min-h-11 max-[768px]:text-xs",
                        aria_expanded: expanded,
                        onclick: move |_| toggle_expanded.call(()),
                        if expanded { "Changes only" } else { "Full file" }
                    }
                }
                CopyButton { content: copy_content, label: "Copy written file", copied_label: "Copied written file" }
            }
            }
            if embedded || phone_layout { phone::FileActions { content: after.clone(), path: path.clone(), can_expand: !unchanged && has_hidden_context_or_open, expanded, on_toggle: toggle_expanded } }
            if embedded && !unchanged {
                Div { class: "file-evidence-actions",
                    span { class: "text-xs tabular-nums text-kanto-muted", "+{added} −{removed}" }
                    if has_hidden_context_or_open {
                        Button { class: "kanto-button", aria_expanded: expanded, onclick: move |_| toggle_expanded.call(()),
                            if expanded { "Changes only" } else { "Full file" }
                        }
                    }
                }
            }
            SyntaxNote { before: before_syntax.clone(), after: after_syntax.clone(), failed: syntax_failed }
            if unchanged {
                Div { class: "px-3 py-2 text-xs text-kanto-secondary",
                    if let Some(note) = newline_note { "{note}" } else if after.is_empty() { "Empty file · no content changes" } else { "No content changes · written file" }
                }
            }
            if single_side && !rows.is_empty() {
                Div { class: "file-diff-single tool-code max-h-[420px] overflow-auto font-mono text-kanto-secondary", role: "code", aria_label: if unchanged { "Written file" } else if removed == 0 { "File additions" } else { "File deletions" },
                    for (index, row) in display_rows.iter().enumerate() {
                        Fragment { key: "{index}-{row.key()}",
                        if let Some(skipped) = row.skipped {
                            Div { class: "bg-kanto-panel text-center text-[11px] text-kanto-muted",
                                span { class: "desktop-context-elision block px-3 py-1.5", "⋯ {skipped} unchanged lines" }
                                Button { class: "phone-context-elision hidden", onclick: move |_| toggle_expanded.call(()), "⋯ {skipped} unchanged lines · Show" }
                            }
                        } else if let Some(cell) = row.new.clone().or_else(|| row.old.clone()) {
                            DiffSideCell { cell: Some(cell), counterpart: None, syntax: if row.new.is_some() { after_syntax.clone() } else { before_syntax.clone() } }
                        }
                        }
                    }
                }
            } else if !single_side && split_layout {
                Div { class: "file-diff-split grid max-h-[420px] grid-cols-2 overflow-y-auto font-mono text-kanto-secondary", role: "code", aria_label: "Side-by-side file diff",
                    for before_side in [true, false] {
                        Div { class: "min-w-0 overflow-x-auto",
                            Div { class: "min-w-max",
                                Div { class: "border-b border-kanto-border bg-kanto-content px-3 py-1.5 font-sans text-[10px] font-medium text-kanto-muted",
                                    if before_side { "Before" } else { "After" }
                                }
                                for (index, row) in display_rows.iter().enumerate() {
                                    Fragment { key: "{index}-{row.key()}",
                                    if let Some(skipped) = row.skipped {
                                        Div { class: "border-b border-kanto-border bg-kanto-panel px-3 py-1.5 text-center text-[11px] text-kanto-muted", "⋯ {skipped} unchanged lines" }
                                    } else {
                                        DiffSideCell {
                                            cell: if before_side { row.old.clone() } else { row.new.clone() },
                                            counterpart: if before_side { row.new.as_ref().map(|c| c.text.clone()) } else { row.old.as_ref().map(|c| c.text.clone()) },
                                            syntax: if before_side { before_syntax.clone() } else { after_syntax.clone() }
                                        }
                                    }
                                    }
                                }
                            }
                        }
                    }
                }
            } else if !single_side {
                Div { class: "tool-code max-h-[420px] overflow-auto font-mono leading-[1.55] text-kanto-secondary", role: "code", aria_label: "Unified file diff",
                    for (index, row) in display_rows.iter().enumerate() {
                        Fragment { key: "{index}-{row.key()}",
                        if let Some(skipped) = row.skipped {
                            Div { class: "border-b border-kanto-border bg-kanto-panel px-3 py-1.5 text-center text-[11px] text-kanto-muted", "⋯ {skipped} unchanged lines" }
                        } else if let Some(cell) = row.old.clone().filter(|cell| cell.kind == DiffKind::Context) {
                            DiffUnifiedCell { cell, counterpart: None, context_new_line: row.new.as_ref().map(|c| c.line), syntax: before_syntax.clone() }
                        } else {
                            if let Some(cell) = row.old.clone() {
                                DiffUnifiedCell { cell, counterpart: row.new.as_ref().map(|cell| cell.text.clone()), syntax: before_syntax.clone() }
                            }
                            if let Some(cell) = row.new.clone() {
                                DiffUnifiedCell { cell, counterpart: row.old.as_ref().map(|cell| cell.text.clone()), syntax: after_syntax.clone() }
                            }
                        }
                        }
                    }
                }
            }
            if !unchanged {
                if let Some(note) = newline_note {
                    p { class: "border-t border-kanto-border px-3 py-1.5 font-mono text-[11px] text-kanto-muted", "\\ {note}" }
                }
            }
        }
    }
}
/// Progressive source rendering preserves captured bytes and exact source copy.
#[component]
fn SourceCode(content: String, #[props(default)] syntax: Option<Rc<SyntaxPaint>>) -> Element {
    let mut shown = use_signal(|| 256_usize);
    let lines = content.split('\n').collect::<Vec<_>>();
    let total = lines.len();
    let gutter = total.to_string().len().max(3) + 2;
    rsx! {
        Div { class: "transcript-source-code", style: "--transcript-gutter-width:{gutter}ch;", role: "code", aria_label: "File contents",
            for (index, line) in lines.into_iter().take(shown()).enumerate() {
                Div { key: "{index}", class: "transcript-source-line",
                    span { class: "transcript-code-gutter", aria_hidden: "true", "{index + 1}" }
                    code { PaintedLine { text: line.to_owned(), line: index + 1, syntax: syntax.clone() } }
                }
            }
            if shown() < total {
                Div { key: "source-end-{shown}", class: "message-continuation",
                    onvisible: move |event: VisibleEvent| { if event.is_intersecting().unwrap_or(false) { shown.set((shown() + 256).min(total)); } },
                    crate::components::shared::loading::Loading { label: "Loading more captured source" }
                }
            }
        }
    }
}

#[component]
pub(crate) fn DiffSideCell(
    cell: Option<DiffCell>,
    counterpart: Option<String>,
    #[props(default)] syntax: Option<Rc<SyntaxPaint>>,
) -> Element {
    let Some(cell) = cell else {
        return rsx! { Div { class: "diff-side-cell min-h-[24px] border-b border-r border-kanto-border/60 bg-kanto-panel/40" } };
    };
    let (prefix, changed, _suffix) = intra_line_parts(&cell.text, counterpart.as_deref());
    let class = match cell.kind {
        DiffKind::Context => "flex min-h-[24px] min-w-0 border-b border-r border-kanto-border/60",
        DiffKind::Remove => {
            "flex min-h-[24px] min-w-0 border-b border-r border-kanto-border/60 bg-kanto-diff-remove text-kanto-danger"
        }
        DiffKind::Add => {
            "flex min-h-[24px] min-w-0 border-b border-r border-kanto-border/60 bg-kanto-diff-add text-kanto-success"
        }
    };
    let marker = match cell.kind {
        DiffKind::Context => " ",
        DiffKind::Remove => "−",
        DiffKind::Add => "+",
    };
    rsx! {
        Div { class: "diff-side-cell {class}",
            aria_label: if cell.kind == DiffKind::Remove { "Deleted line" } else if cell.kind == DiffKind::Add { "Added line" } else { "Context line" },
            span { class: "w-11 shrink-0 select-none border-r border-kanto-border/50 px-2 py-0.5 text-right text-[11px] tabular-nums text-kanto-muted", aria_hidden: "true", "{cell.line}" }
            code { class: "min-w-0 whitespace-pre bg-transparent px-2 py-0.5 text-inherit", style: "font-size: var(--code-font-size)",
                span { class: "select-none mr-2", aria_hidden: "true", "{marker}" }
                PaintedLine { text: cell.text.clone(), line: cell.line, syntax,
                    changed: (!changed.is_empty()).then_some(prefix.len()..prefix.len() + changed.len())
                }
            }
        }
    }
}
#[component]
pub(crate) fn DiffUnifiedCell(
    cell: DiffCell,
    counterpart: Option<String>,
    #[props(default)] context_new_line: Option<usize>,
    #[props(default)] syntax: Option<Rc<SyntaxPaint>>,
) -> Element {
    let (prefix, changed, _suffix) = intra_line_parts(&cell.text, counterpart.as_deref());
    let (class, marker, old_line, new_line) = match cell.kind {
        DiffKind::Context => (
            "flex min-h-[24px] min-w-max border-b border-kanto-border/60",
            " ",
            cell.line.to_string(),
            context_new_line.unwrap_or(cell.line).to_string(),
        ),
        DiffKind::Remove => (
            "flex min-h-[24px] min-w-max border-b border-kanto-border/60 bg-kanto-diff-remove text-kanto-danger",
            "−",
            cell.line.to_string(),
            String::new(),
        ),
        DiffKind::Add => (
            "flex min-h-[24px] min-w-max border-b border-kanto-border/60 bg-kanto-diff-add text-kanto-success",
            "+",
            String::new(),
            cell.line.to_string(),
        ),
    };
    rsx! {
        Div { class: "transcript-diff-row {class}", "data-old-line": old_line.clone(), "data-new-line": new_line.clone(),
            "data-diff-kind": if cell.kind == DiffKind::Remove { "remove" } else if cell.kind == DiffKind::Add { "add" } else { "context" },
            span { class: "transcript-code-gutter shrink-0 select-none border-r border-kanto-border/50 px-1 py-0.5 text-right text-[11px] tabular-nums text-kanto-muted", aria_hidden: "true",
                if cell.kind == DiffKind::Remove { "{old_line}" } else { "{new_line}" }
            }
            code { class: "whitespace-pre bg-transparent px-2 py-0.5 text-inherit", style: "font-size: var(--code-font-size)",
                span { class: "mr-2 inline-block w-2 select-none text-center", "{marker}" }
                PaintedLine { text: cell.text.clone(), line: cell.line, syntax,
                    changed: (!changed.is_empty()).then_some(prefix.len()..prefix.len() + changed.len())
                }
            }
        }
    }
}
fn newline_note(before: &str, after: &str) -> Option<&'static str> {
    match (before.ends_with('\n'), after.ends_with('\n')) {
        (false, true) => Some("Added final newline"),
        (true, false) => Some("Removed final newline"),
        _ if before != after && before.lines().eq(after.lines()) => Some("Changed line endings"),
        _ => None,
    }
}

pub(crate) fn build_diff_rows(before: &str, after: &str) -> Vec<DiffRow> {
    let before = before.lines().map(str::to_owned).collect::<Vec<_>>();
    let after = after.lines().map(str::to_owned).collect::<Vec<_>>();
    let ops = line_diff(&before, &after);
    let mut rows = Vec::new();
    let mut old_line = 1usize;
    let mut new_line = 1usize;
    let mut index = 0usize;
    while index < ops.len() {
        match &ops[index] {
            LineOp::Context(text) => {
                rows.push(DiffRow {
                    old: Some(DiffCell {
                        line: old_line,
                        text: text.clone(),
                        kind: DiffKind::Context,
                    }),
                    new: Some(DiffCell {
                        line: new_line,
                        text: text.clone(),
                        kind: DiffKind::Context,
                    }),
                    skipped: None,
                });
                old_line += 1;
                new_line += 1;
                index += 1;
            }
            LineOp::Remove(_) | LineOp::Add(_) => {
                let mut removed = Vec::new();
                let mut added = Vec::new();
                while let Some(op) = ops.get(index) {
                    match op {
                        LineOp::Remove(text) => {
                            removed.push(DiffCell {
                                line: old_line,
                                text: text.clone(),
                                kind: DiffKind::Remove,
                            });
                            old_line += 1;
                        }
                        LineOp::Add(text) => {
                            added.push(DiffCell {
                                line: new_line,
                                text: text.clone(),
                                kind: DiffKind::Add,
                            });
                            new_line += 1;
                        }
                        LineOp::Context(_) => break,
                    }
                    index += 1;
                }
                for offset in 0..removed.len().max(added.len()) {
                    rows.push(DiffRow {
                        old: removed.get(offset).cloned(),
                        new: added.get(offset).cloned(),
                        skipped: None,
                    });
                }
            }
        }
    }
    rows
}
pub(crate) fn visible_diff_rows(rows: &[DiffRow], expanded: bool) -> Vec<DiffRow> {
    const CONTEXT: usize = 3;
    if expanded || rows.is_empty() {
        return rows.to_vec();
    }
    let mut keep = vec![false; rows.len()];
    for (index, _) in rows.iter().enumerate().filter(|(_, row)| {
        row.old
            .as_ref()
            .is_some_and(|cell| cell.kind == DiffKind::Remove)
            || row
                .new
                .as_ref()
                .is_some_and(|cell| cell.kind == DiffKind::Add)
    }) {
        let start = index.saturating_sub(CONTEXT);
        let end = (index + CONTEXT + 1).min(rows.len());
        keep[start..end].fill(true);
    }
    let mut output = Vec::new();
    let mut index = 0usize;
    while index < rows.len() {
        if keep[index] {
            output.push(rows[index].clone());
            index += 1;
            continue;
        }
        let start = index;
        while index < rows.len() && !keep[index] {
            index += 1;
        }
        output.push(DiffRow {
            old: None,
            new: None,
            skipped: Some(index - start),
        });
    }
    output
}
pub(crate) fn intra_line_parts(text: &str, counterpart: Option<&str>) -> (String, String, String) {
    let Some(counterpart) = counterpart.filter(|value| *value != text) else {
        return (text.to_owned(), String::new(), String::new());
    };
    let left = text.chars().collect::<Vec<_>>();
    let right = counterpart.chars().collect::<Vec<_>>();
    let mut prefix = 0usize;
    while prefix < left.len() && prefix < right.len() && left[prefix] == right[prefix] {
        prefix += 1;
    }
    let mut suffix = 0usize;
    while suffix < left.len().saturating_sub(prefix)
        && suffix < right.len().saturating_sub(prefix)
        && left[left.len() - suffix - 1] == right[right.len() - suffix - 1]
    {
        suffix += 1;
    }
    (
        left[..prefix].iter().collect(),
        left[prefix..left.len().saturating_sub(suffix)]
            .iter()
            .collect(),
        left[left.len().saturating_sub(suffix)..].iter().collect(),
    )
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum DiffKind {
    Context,
    Remove,
    Add,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DiffCell {
    pub(crate) line: usize,
    pub(crate) text: String,
    pub(crate) kind: DiffKind,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DiffRow {
    pub(crate) old: Option<DiffCell>,
    pub(crate) new: Option<DiffCell>,
    pub(crate) skipped: Option<usize>,
}

impl DiffRow {
    /// Stable list identity from the row's line numbers (skipped runs carry no
    /// line, so their key is positional and the caller prefixes the index).
    pub(crate) fn key(&self) -> String {
        match (&self.old, &self.new) {
            (Some(old), Some(new)) => format!("{}-{}", old.line, new.line),
            (Some(old), None) => format!("{}-", old.line),
            (None, Some(new)) => format!("-{}", new.line),
            (None, None) => format!("skip-{}", self.skipped.unwrap_or(0)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_ending_only_edits_are_not_reported_as_unchanged() {
        assert_eq!(
            newline_note("alpha\r\nbeta\r\n", "alpha\nbeta\n"),
            Some("Changed line endings")
        );
        assert_eq!(newline_note("alpha\nbeta\n", "alpha\nbeta\n"), None);
    }

    #[test]
    fn identical_content_produces_only_context_rows() {
        let rows = build_diff_rows("alpha\nbeta", "alpha\nbeta");
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|row| row
            .old
            .as_ref()
            .is_some_and(|cell| cell.kind == DiffKind::Context)));
    }

    #[test]
    fn unknown_before_shows_only_additions() {
        let rows = build_diff_rows("", "first\nsecond");
        let added = rows
            .iter()
            .filter(|row| {
                row.new
                    .as_ref()
                    .is_some_and(|cell| cell.kind == DiffKind::Add)
            })
            .count();
        let removed = rows
            .iter()
            .filter(|row| {
                row.old
                    .as_ref()
                    .is_some_and(|cell| cell.kind == DiffKind::Remove)
            })
            .count();
        assert_eq!((added, removed), (2, 0));
    }

    #[test]
    fn unicode_lines_keep_whole_line_text() {
        let rows = build_diff_rows("café\n日本語\nnaïve", "café\n日本語!\nnaïve");
        assert!(rows.iter().any(|row| row
            .old
            .as_ref()
            .is_some_and(|cell| cell.kind == DiffKind::Remove && cell.text == "日本語")));
        assert!(rows.iter().any(|row| row
            .new
            .as_ref()
            .is_some_and(|cell| cell.kind == DiffKind::Add && cell.text == "日本語!")));
    }

    #[test]
    fn large_inputs_keep_common_prefix_and_suffix_rows() {
        let before = (0..2_000)
            .map(|line| format!("a{line}"))
            .collect::<Vec<_>>()
            .join("\n");
        let after = before.replace("a1000", "changed");
        let rows = build_diff_rows(&before, &after);
        // 1000 common prefix rows, one remove/add pair, 999 common suffix rows.
        assert_eq!(rows.len(), 2_000);
        assert_eq!(
            rows[999].old.as_ref().map(|cell| cell.text.as_str()),
            Some("a999")
        );
        assert!(rows
            .iter()
            .any(|row| row.old.as_ref().is_some_and(|cell| cell.text == "a1000")));
        assert!(rows
            .iter()
            .any(|row| row.new.as_ref().is_some_and(|cell| cell.text == "changed")));
    }
}
