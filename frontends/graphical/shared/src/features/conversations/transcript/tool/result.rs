//! Wide Full view of a command or file read: what it printed, or the file it read.
use crate::components::shared::copy_button::CopyButton;
use crate::components::shared::icons::ToolIcon;
use crate::features::conversations::state::{ToolCallDisplay, ToolStatus};
use crate::primitives::controls::Div;
use dioxus::prelude::*;
use kanto_contracts::tools::{project::ProjectToolDetails, ToolPresentation, ToolPresentationKind};
use kanto_frontend_shared::presentation::tool_output::{self, CommandText, ReadPage};

#[derive(Clone, PartialEq)]
pub(super) enum Readable {
    Command { text: CommandText, cut_off: bool },
    Read { path: String, page: ReadPage },
}

/// The readable form of a finished call, when its recorded output has the
/// backend's exact shape. Anything else keeps the raw output.
pub(super) fn readable(
    tool: &ToolCallDisplay,
    presentation: Option<&ToolPresentation>,
) -> Option<Readable> {
    let presentation = presentation?;
    match presentation.kind {
        ToolPresentationKind::Read
            if tool.name == "file_read" && tool.status == ToolStatus::Succeeded =>
        {
            let path = presentation
                .target
                .clone()
                .or_else(|| tool.target.clone())?;
            Some(Readable::Read {
                path,
                page: tool_output::read_page(&tool.details)?,
            })
        }
        ToolPresentationKind::Command => match &presentation.project_details {
            Some(ProjectToolDetails::Command(outcome)) => Some(Readable::Command {
                text: tool_output::command_text(&tool.details, outcome)?,
                cut_off: outcome.output_truncated,
            }),
            _ => None,
        },
        _ => None,
    }
}

#[component]
pub(super) fn ReadableResult(result: Readable) -> Element {
    match result {
        Readable::Command { text, cut_off } => {
            let shown = text.shown();
            rsx! {
                Div { class: "tool-raw-output",
                    Div { class: "flex min-h-8 items-center justify-between gap-2 text-xs text-kanto-muted",
                        span { "Output" }
                        CopyButton { content: shown.clone(), label: "Copy tool output", copied_label: "Copied tool output" }
                    }
                    pre { class: "tool-code overflow-x-auto whitespace-pre-wrap py-2 font-mono leading-[1.55] text-kanto-secondary [overflow-wrap:anywhere]",
                        if shown.is_empty() { "No output recorded." } else { "{shown}" }
                    }
                    if let Some(note) = text.note { p { class: "tool-output-note", "{note}" } }
                    if cut_off { p { class: "tool-output-note", "Output was cut off." } }
                }
            }
        }
        Readable::Read { path, page } => {
            let name = path
                .rsplit(['/', '\\'])
                .next()
                .filter(|name| !name.is_empty())
                .unwrap_or(&path)
                .to_owned();
            let lines: Vec<_> = page.source.lines().collect();
            let last = page.first_line + lines.len().saturating_sub(1) as u64;
            let gutter = last.to_string().len().max(2) + 2;
            rsx! {
                Div { class: "transcript-read", "data-more": page.more.to_string(),
                    Div { class: "transcript-read-head",
                        ToolIcon { kind: ToolPresentationKind::Read }
                        span { class: "transcript-read-name", title: "{path}", "{name}" }
                        CopyButton { content: page.source.clone(), label: "Copy exact source", copied_label: "Copied exact source", show_label: true, class: "copy-button" }
                    }
                    if lines.is_empty() {
                        p { class: "transcript-read-empty", "Empty file" }
                    } else {
                        Div { class: "transcript-read-body", style: "--transcript-gutter-width:{gutter}ch;", role: "code", aria_label: "File contents",
                            for (index, line) in lines.into_iter().enumerate() {
                                Div { key: "{index}", class: "transcript-read-line",
                                    span { class: "transcript-read-gutter", aria_hidden: "true", "{page.first_line + index as u64}" }
                                    code { "{line}" }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
