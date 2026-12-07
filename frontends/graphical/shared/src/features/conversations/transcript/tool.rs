//! One disclosure contract for every tool; compact is a summary, not clipped raw text.
use super::*;
use crate::components::shared::copy_button::CopyButton;
use crate::components::shared::icons::ToolIcon;
use crate::features::tool_message::{parse_tool_presentation, tool_status_label, tool_summary};
use crate::primitives::controls::Anchor;
use kanto_contracts::tools::{project::ProjectToolDetails, ToolPresentation, ToolSources};
mod agent;
pub(super) use agent::provide_workers;
mod piece;
mod question;
mod result;
pub(crate) use question::QuestionCard;
#[cfg(test)]
mod tests;

fn paged_summary(
    tool: &ToolCallDisplay,
    presentation: Option<&kanto_contracts::tools::ToolPresentation>,
    kind: ToolPresentationKind,
    page: Option<(u64, bool)>,
    offset: u32,
) -> String {
    if tool.name == "glob"
        && tool.status == ToolStatus::Succeeded
        && (offset > 0
            || page.is_some_and(|(total, _)| total > tool.details.chars().count() as u64))
    {
        // A text slice cannot establish the result's file count.
        let mut summary = tool.clone();
        summary.details.clear();
        return tool_summary(&summary, presentation, kind);
    }
    tool_summary(tool, presentation, kind)
}

#[component]
pub(super) fn ToolMessage(
    tool: ToolCallDisplay,
    #[props(default)] message_id: Option<usize>,
    /// Keys the reader's own open/close choice, so it survives the call being hidden in a closed group.
    #[props(default)]
    row_id: Option<usize>,
    #[props(default)] history_epoch: u64,
    #[props(default)] page: Option<(u64, bool)>,
    #[props(default)] page_offset: u32,
) -> Element {
    let mut app = use_context::<Signal<AppState>>();
    let wide = crate::routes::use_wide_layout();
    let epoch = app.read().chat.tool_toggle_epoch;
    // Minimal and Compressed both draw a lone call as one header row.
    let full =
        app.read().chat.tool_calls == kanto_contracts::device_preferences::ToolCallView::Full;
    let mut local = use_signal(|| None::<(u64, bool)>);
    let chosen = row_id
        .and_then(|id| app.read().chat.tool_overrides.get(&id).copied())
        .or(local());
    let expanded = chosen
        .filter(|(seen, _)| *seen == epoch)
        .map_or(full, |(_, open)| open);
    let presentation = parse_tool_presentation(&tool);
    // A bot's request for a project or secret is the mock's request card, where it was asked.
    if tool.name == "bot_ask" {
        if let Some(asks) = presentation
            .as_ref()
            .map(|p| p.bot_asks.clone())
            .filter(|asks| !asks.is_empty())
        {
            return rsx! { crate::features::conversations::botchat::SavedAsks { app, asks } };
        }
    }
    if let Some((command, reason)) = presentation.as_ref().and_then(|p| {
        Some((
            p.target.as_deref().unwrap_or_default(),
            p.project_details.as_ref()?.reviewer_block()?,
        ))
    }) {
        return rsx! {
            div { class: "flex min-h-7 items-baseline gap-2 text-xs text-kanto-muted",
                span { "Reviewer blocked" }
                code { class: "[overflow-wrap:anywhere]", "{command}" }
                span { "— {reason}" }
            }
        };
    }
    let kind = presentation
        .as_ref()
        .map_or(ToolPresentationKind::Other, |p| p.kind);
    // A glob finds files by name; it shows the search icon, like its "Found" summary.
    let icon = if tool.name == "glob" {
        ToolPresentationKind::Search
    } else {
        kind
    };
    let summary = paged_summary(&tool, presentation.as_ref(), kind, page, page_offset);
    let file_evidence = tool.status == ToolStatus::Succeeded
        && matches!(
            kind,
            ToolPresentationKind::Write | ToolPresentationKind::Edit
        );
    let file_content = file_evidence
        .then(|| presentation.as_ref().and_then(|p| p.after.clone()))
        .flatten();
    let status = tool_status_label(tool.status);
    let failed = matches!(
        tool.status,
        ToolStatus::Failed | ToolStatus::Interrupted | ToolStatus::Cancelled | ToolStatus::Unknown
    );
    let sources = presentation.as_ref().and_then(|p| p.sources.clone());
    let has_sources = sources
        .as_ref()
        .is_some_and(|sources| !sources.links.is_empty());
    // Files the tool stored, such as generated media, use the tiles of sent attachments.
    let attachments = match presentation
        .as_ref()
        .and_then(|p| p.project_details.clone())
    {
        Some(ProjectToolDetails::Attachments { files }) => files,
        _ => Vec::new(),
    };
    // The pager replaces `tool.details`; its range must describe that body.
    let body_chars = tool.details.chars().count() as u64;
    let mut set_open = move |open: bool| match row_id {
        Some(id) => app.with_mut(|state| {
            state.chat.tool_overrides.insert(id, (epoch, open));
        }),
        None => local.set(Some((epoch, open))),
    };
    let toggle = move |_| set_open(!expanded);
    // Stopping is the user's choice, not a fault: no red and no error preview.
    let alarm = failed && tool.status != ToolStatus::Cancelled;
    let shown = presentation.as_ref().and_then(|p| p.piece.clone());
    if let Some(question) = presentation.as_ref().and_then(|p| p.question.clone()) {
        if tool.name == "ask_user" {
            return rsx! { question::RequestRow { question } };
        }
        let title = shown
            .as_ref()
            .and_then(|piece| piece.heading())
            .map(str::to_owned);
        // Tool rows overlap their neighbours by 8px; a bordered card needs that margin back.
        return rsx! { div { class: "my-2 min-w-0 w-full",
            question::QuestionCard { key: "{question.id}", question, title }
            if failed {
                p { class: "text-xs text-kanto-danger", "{status}" }
                ToolDetails { tool, epoch, embedded: false,
                    evidence_context: message_id.map(|id| super::captured_syntax::EvidenceContext { message_id: id as i64, history_epoch })
                }
                if let Some(message_id) = message_id {
                    crate::features::conversations::history::MessagePages { key: "{history_epoch}", app, message_id, metadata: page, epoch: history_epoch, offset: page_offset, body_chars }
                }
            }
        } };
    }
    // A refused call keeps its ordinary row so the denial stays visible.
    if let Some(piece) = shown.filter(|piece| !piece.is_interactive() && !failed) {
        return rsx! { div { class: "my-2 min-w-0 w-full", piece::PieceCard { piece } } };
    }
    if tool.name == "subagent_start"
        && (!failed
            || kanto_frontend_shared::conversations::run_projection::worker_start_refresh(
                &tool.name,
                tool.presentation_json.as_deref(),
            ))
    {
        return rsx! { agent::SpawnedAgent { tool, minimal: wide && !expanded } };
    }
    if wide {
        let target = presentation
            .as_ref()
            .and_then(|p| p.target.clone())
            .or_else(|| tool.target.clone())
            .filter(|target| !target.trim().is_empty());
        let (verb, target) = split_target(&summary, target.as_deref(), kind);
        let pending = matches!(tool.status, ToolStatus::Pending | ToolStatus::Running);
        return rsx! {
            article { class: if expanded { "tool transcript-tool" } else { "tool transcript-tool minimal" }, aria_label: "{summary}, {status}",
                Div { class: "tool-head-row",
                Button { class: "tool-head", title: "{summary} · {status}", aria_expanded: expanded,
                    aria_label: format!("{}: {status}. {}", tool.name, if expanded { "Compact tool details" } else { "Expand tool details" }),
                    onclick: toggle,
                    span { class: if pending { "tool-icon tool-spinner" } else if failed { "tool-icon tool-failed" } else { "tool-icon" },
                        if pending { super::codemode::LoaderIcon {} } else if failed { super::codemode::ErrorIcon {} } else { ToolIcon { kind: icon } }
                    }
                    span { class: "tool-summary", "{verb}"
                        if let Some(target) = target { " " span { class: "tool-target", "{target}" } }
                    }
                    if expanded && !alarm {
                        span { class: "tool-status", "{status}" }
                    }
                    if expanded { super::codemode::ChevronIcon { open: true } }
                }
                // A written file's panel carries no header of its own; its copy sits on this row.
                if expanded {
                    if let Some(content) = file_content.clone() {
                        CopyButton { content, label: "Copy written file", copied_label: "Copied written file", class: "copy-button" }
                    }
                }
                }
                if !attachments.is_empty() {
                    Div { class: "tool-body",
                        crate::features::attachments::MessageAttachments { app, message_id: message_id.unwrap_or_default(), attachments }
                    }
                }
                if expanded {
                    if let Some(sources) = sources { SourceLinks { sources, expanded } }
                }
                crate::primitives::motion::Collapse { open: expanded,
                    WideBody { app, tool, presentation, has_sources, file_evidence, epoch, message_id, history_epoch, page, page_offset, body_chars }
                }
            }
        };
    }
    rsx! {
        article { class: "tool-message min-w-0 py-1", aria_label: "{summary}, {status}",
            Div { class: if file_evidence { "transcript-file-tool-header flex min-h-11 items-center gap-2 [@media(max-width:768px)]:flex-wrap" } else { "tool-header-row" },
            Button {
                class: "tool-disclosure tool-minimal flex min-h-8 w-full cursor-pointer items-start gap-2 rounded-md border-0 bg-transparent px-1 py-1 text-left text-[13px] text-kanto-secondary hover:bg-kanto-hover focus-visible:outline-2 focus-visible:outline-kanto-accent max-[768px]:min-h-11",
                title: "{summary} · {status}",
                aria_label: format!("{}: {status}. {}", tool.name, if expanded { "Compact tool details" } else { "Expand tool details" }),
                aria_expanded: expanded,
                onclick: toggle,
                span { class: if alarm { "shrink-0 text-kanto-danger" } else { "shrink-0 text-kanto-muted" },
                    if alarm { super::codemode::ErrorIcon {} } else { ToolIcon { kind: icon } }
                }
                span { class: "min-w-0 flex-1 whitespace-pre-wrap [overflow-wrap:anywhere]", "{summary}" }
                if !alarm { span { class: "shrink-0 text-xs text-kanto-muted", "{status}" } }
                super::codemode::ChevronIcon { open: expanded }
            }
            if expanded {
                if let Some(content) = file_content {
                    Div { class: "file-tool-copy", CopyButton { content, label: "Copy written file", copied_label: "Copied written file" } }
                }
            }
            }
            if !attachments.is_empty() {
                Div { class: "ml-7 min-w-0",
                    crate::features::attachments::MessageAttachments { app, message_id: message_id.unwrap_or_default(), attachments }
                }
            }
            if let Some(sources) = sources {
                SourceLinks { sources, expanded }
                if !expanded && has_sources {
                    Button { class: "tool-result-more ml-7 min-h-8 cursor-pointer rounded-md border-0 bg-transparent px-1 text-xs text-kanto-muted hover:text-kanto-primary focus-visible:outline-2 focus-visible:outline-kanto-accent max-[768px]:min-h-11",
                        onclick: move |_| set_open(true), "Show result details" }
                }
            }
            crate::primitives::motion::Collapse { open: expanded,
                Div { class: "ml-7 min-w-0",
                    if has_sources {
                        details { class: "tool-raw-details mt-2",
                            Summary { class: "tool-raw-summary min-h-8 cursor-pointer rounded-md py-1 text-xs text-kanto-muted focus-visible:outline-2 focus-visible:outline-kanto-accent max-[768px]:min-h-11", "Raw output" }
                            ToolOutput { tool }
                            if let Some(message_id) = message_id {
                                crate::features::conversations::history::MessagePages { key: "{history_epoch}", app, message_id, metadata: page, epoch: history_epoch, offset: page_offset, body_chars }
                            }
                        }
                    } else {
                        ToolDetails { tool, epoch, embedded: file_evidence,
                            evidence_context: message_id.map(|id| super::captured_syntax::EvidenceContext { message_id: id as i64, history_epoch })
                        }
                        if let Some(message_id) = message_id {
                            crate::features::conversations::history::MessagePages { key: "{history_epoch}", app, message_id, metadata: page, epoch: history_epoch, offset: page_offset, body_chars }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn WideBody(
    app: Signal<AppState>,
    tool: ToolCallDisplay,
    presentation: Option<ToolPresentation>,
    has_sources: bool,
    file_evidence: bool,
    epoch: u64,
    message_id: Option<usize>,
    history_epoch: u64,
    page: Option<(u64, bool)>,
    page_offset: u32,
    body_chars: u64,
) -> Element {
    // A pager slice lacks the recorded header, so it stays raw.
    let paged = page_offset > 0 || page.is_some_and(|(total, _)| total > body_chars);
    let readable = (!paged && !has_sources)
        .then(|| result::readable(&tool, presentation.as_ref()))
        .flatten();
    rsx! {
        Div { class: "tool-body",
            if has_sources {
                details { class: "tool-raw-details",
                    Summary { class: "tool-raw-summary", "Raw output" }
                    ToolOutput { tool }
                    if let Some(message_id) = message_id {
                        crate::features::conversations::history::MessagePages { key: "{history_epoch}", app, message_id, metadata: page, epoch: history_epoch, offset: page_offset, body_chars }
                    }
                }
            } else if let Some(result) = readable {
                result::ReadableResult { result }
            } else {
                ToolDetails { tool, epoch, embedded: file_evidence,
                    evidence_context: message_id.map(|id| super::captured_syntax::EvidenceContext { message_id: id as i64, history_epoch })
                }
                if let Some(message_id) = message_id {
                    crate::features::conversations::history::MessagePages { key: "{history_epoch}", app, message_id, metadata: page, epoch: history_epoch, offset: page_offset, body_chars }
                }
            }
        }
    }
}

#[component]
fn SourceLinks(sources: ToolSources, expanded: bool) -> Element {
    let limit = if expanded { sources.links.len() } else { 4 };
    let remaining = sources.links.len().saturating_sub(limit);
    rsx! {
        Div { class: "tool-sources ml-7 min-w-0", aria_label: "Returned links",
            if !sources.links.is_empty() {
                ul { class: "m-0 list-none space-y-1 p-0",
                    for source in sources.links.into_iter().take(limit) {
                        li { class: "min-w-0",
                            if safe_source(&source.url) {
                                Anchor { class: "tool-source-link block min-h-8 rounded-md py-1 text-xs text-kanto-secondary underline decoration-kanto-border underline-offset-4 hover:text-kanto-primary focus-visible:outline-2 focus-visible:outline-kanto-accent [overflow-wrap:anywhere] max-[768px]:min-h-11",
                                    href: source.url.clone(), title: source.url.clone(), target: "_blank", rel: "noopener noreferrer",
                                    if !source.title.is_empty() { span { class: "block text-[13px] font-medium", "{source.title}" } }
                                    span { "{source.url}" }
                                }
                            } else { span { class: "text-xs text-kanto-muted [overflow-wrap:anywhere]", "{source.title}" } }
                            if let Some(excerpt) = source.excerpt {
                                p { class: "mb-3 mt-0.5 whitespace-pre-wrap text-xs leading-relaxed text-kanto-secondary [overflow-wrap:anywhere]",
                                    if expanded { "{excerpt}" } else { {compact_excerpt(&excerpt)} }
                                }
                            }
                        }
                    }
                }
            }
            if remaining > 0 { span { class: "text-xs text-kanto-muted", "+{remaining} returned links" } }
            if sources.more { p { class: "text-xs text-kanto-muted", "More result details are available in raw output." } }
        }
    }
}

/// The verb and the target of a summary, so the target can read brighter.
fn split_target(
    summary: &str,
    target: Option<&str>,
    kind: ToolPresentationKind,
) -> (String, Option<String>) {
    if let Some(verb) = target
        .and_then(|t| summary.strip_suffix(t))
        .and_then(|v| v.strip_suffix(' '))
    {
        return (verb.to_owned(), target.map(str::to_owned));
    }
    if kind == ToolPresentationKind::Search {
        if let Some((verb, query)) = summary.split_once(' ') {
            return (verb.to_owned(), Some(query.to_owned()));
        }
    }
    (summary.to_owned(), None)
}

fn compact_excerpt(excerpt: &str) -> String {
    let mut chars = excerpt.chars();
    let mut text: String = chars.by_ref().take(120).collect();
    if chars.next().is_some() {
        text.push('…');
    }
    text
}

fn safe_source(url: &str) -> bool {
    let Some((scheme, rest)) = url.split_once("://") else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("https") && !scheme.eq_ignore_ascii_case("http") {
        return false;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    !authority.is_empty()
        && !authority.contains('@')
        && !url.contains('\\')
        && !url.chars().any(|c| c.is_control() || c.is_whitespace())
}
