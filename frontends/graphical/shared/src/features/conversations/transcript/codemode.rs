//! A codemode `exec` call, wide layout. Tools view shows the calls its script made as
//! ordinary rows; Script view shows the script itself with those calls listed under it.
use super::*;
use crate::components::shared::copy_button::CopyButton;
use crate::features::{conversations::history, run_view, tool_message::parse_tool_presentation};
use kanto_contracts::device_preferences::{CodemodeCallView, ToolCallView};
pub(super) use kanto_frontend_shared::presentation::tool_views::is_exec;
use kanto_frontend_shared::{
    presentation::tool_views::{
        self, call_index, failed, format_duration, Script, Syntax, OUTPUT_FOLD,
    },
    tool_fold,
};

/// Hides the rows the chosen view folds away and returns, for each exec row that
/// stays, the calls its script made (in call order). Calls whose script row is not
/// loaded stay on screen.
pub(super) fn arrange(
    rows: Vec<(ChatMessage, bool)>,
    view: CodemodeCallView,
) -> (
    Vec<(ChatMessage, bool)>,
    HashMap<usize, Vec<ToolCallDisplay>>,
) {
    let execs: HashMap<String, usize> = rows
        .iter()
        .filter_map(|(message, _)| {
            let tool = message.tool.as_ref()?;
            (message.role == MessageRole::Tool && is_exec(tool))
                .then(|| (tool.id.clone(), message.id))
        })
        .collect();
    let mut calls: HashMap<usize, Vec<ToolCallDisplay>> = HashMap::new();
    let mut kept = Vec::with_capacity(rows.len());
    for (message, show_actions) in rows {
        if let Some(tool) = message
            .tool
            .as_ref()
            .filter(|_| message.role == MessageRole::Tool)
        {
            if let Some(presentation) = parse_tool_presentation(tool) {
                if let Some(exec) = presentation
                    .parent_call_id
                    .as_ref()
                    .and_then(|id| execs.get(id))
                {
                    calls.entry(*exec).or_default().push(tool.clone());
                    if view == CodemodeCallView::Script
                        && tool.name != "subagent_start"
                        && !tool_fold::visible(&presentation)
                    {
                        continue;
                    }
                }
            }
        }
        kept.push((message, show_actions));
    }
    for list in calls.values_mut() {
        list.sort_by_key(|tool| call_index(&tool.id));
    }
    if view == CodemodeCallView::Tools {
        // A script that called nothing keeps its own row, so its result stays readable.
        kept.retain(|(message, _)| {
            !calls.contains_key(&message.id)
                || message
                    .tool
                    .as_ref()
                    .is_none_or(|tool| tool.status != ToolStatus::Succeeded)
        });
    }
    let scripts = match view {
        CodemodeCallView::Script => execs
            .into_values()
            .map(|exec| (exec, calls.remove(&exec).unwrap_or_default()))
            .collect(),
        CodemodeCallView::Tools => HashMap::new(),
    };
    (kept, scripts)
}

/// An exec call drawn as its script: header, then the code, the calls and the output.
#[component]
pub(super) fn CodemodeCall(
    tool: ToolCallDisplay,
    calls: Vec<ToolCallDisplay>,
    #[props(default)] row_id: Option<usize>,
    #[props(default)] page: Option<(u64, bool)>,
    #[props(default)] history_epoch: u64,
    #[props(default)] page_offset: u32,
) -> Element {
    let mut app = use_context::<Signal<AppState>>();
    let mut local = use_signal(|| None::<(u64, bool)>);
    let mut unfolded = use_signal(|| false);
    let mut loaded_audit = use_signal(|| None::<Result<String, String>>);
    let mut loading_audit = use_signal(|| false);
    let (epoch, view) = {
        let state = app.read();
        (state.chat.tool_toggle_epoch, state.chat.tool_calls)
    };
    let chosen = row_id
        .and_then(|id| app.read().chat.tool_overrides.get(&id).copied())
        .or(local());
    let expanded = chosen
        .filter(|(seen, _)| *seen == epoch)
        .map_or(view == ToolCallView::Full, |(_, open)| open);
    let missing = row_id.zip(page).and_then(|(id, (total, _))| {
        (page_offset != 0 || tool.details.chars().count() as u64 != total).then_some((id, total))
    });
    let audit = loaded_audit.read();
    let audit_ready = audit.as_ref().is_some_and(Result::is_ok);
    let mut tool = tool;
    if missing.is_some() {
        // A canonical prefix is not the script's result, even if it looks like text.
        tool.details = audit
            .as_ref()
            .and_then(|result| result.as_ref().ok())
            .cloned()
            .unwrap_or_default();
    }
    let load_error = audit
        .as_ref()
        .and_then(|result| result.as_ref().err())
        .cloned();
    drop(audit);
    let load_audit = move |_: MouseEvent| {
        let Some((id, total)) = missing else {
            return;
        };
        if *loading_audit.peek() {
            return;
        }
        let source = run_view::capture(app);
        loading_audit.set(true);
        spawn(async move {
            let result = history::whole_content(&source, id, total, history_epoch).await;
            if !source.current() || app.peek().chat.history.epoch != history_epoch {
                loaded_audit.set(Some(Err("Couldn't load the output.".into())));
            } else {
                loaded_audit.set(Some(result.map_err(|error| error.to_string())));
            }
            loading_audit.set(false);
        });
    };
    let Script {
        code,
        output,
        calls,
    } = if expanded {
        tool_views::script(&tool, &calls)
    } else {
        Script {
            calls: tool_views::script_calls(&tool, &calls),
            ..Script::default()
        }
    };
    let pending = tool.status.is_running();
    let exec_failed = failed(tool.status);
    let failed_calls = calls.iter().filter(|call| call.failed).count();
    // The mock's "N calls", its own quiet span after the summary (no " · " join).
    let count = match calls.len() {
        0 => String::new(),
        1 => "1 call".into(),
        n => format!("{n} calls"),
    };
    let label = format!(
        "Ran a script{}{}",
        if count.is_empty() {
            String::new()
        } else {
            format!(", {count}")
        },
        if failed_calls > 0 {
            format!(", {failed_calls} failed")
        } else {
            String::new()
        }
    );
    let duration = expanded
        .then(|| tool_views::duration_ms(&tool, parse_tool_presentation(&tool).as_ref()))
        .flatten()
        .map(format_duration);
    let toggle = move |_| match row_id {
        Some(id) => app.with_mut(|state| {
            state.chat.tool_overrides.insert(id, (epoch, !expanded));
        }),
        None => local.set(Some((epoch, !expanded))),
    };
    let display_output = output.trim_end_matches('\n');
    let output_lines = if display_output.is_empty() {
        0
    } else {
        display_output.split('\n').count()
    };
    let shown_output = if unfolded() || output_lines <= OUTPUT_FOLD {
        display_output.to_owned()
    } else {
        display_output
            .split('\n')
            .take(OUTPUT_FOLD)
            .collect::<Vec<_>>()
            .join("\n")
    };
    rsx! {
        article { class: if expanded { "tool transcript-tool codemode-call" } else { "tool transcript-tool codemode-call minimal" }, aria_label: "{label}",
            Button { class: "tool-head", title: "Script", aria_expanded: expanded, onclick: toggle,
                span { class: if pending { "tool-icon tool-spinner" } else if exec_failed { "tool-icon tool-failed" } else { "tool-icon" },
                    if pending { LoaderIcon {} } else if exec_failed { ErrorIcon {} } else { CodeIcon {} }
                }
                span { class: "tool-summary",
                    if pending { "Running a script" } else { "Ran a script" }
                }
                if !count.is_empty() { span { class: "codemode-count", "{count}" } }
                if failed_calls > 0 {
                    span { class: "tool-status tool-failed", "{failed_calls} failed" }
                } else if !pending && !exec_failed {
                    span { class: "codemode-ok", aria_label: "Done", CheckIcon { size: 13 } }
                }
                if expanded {
                    if let Some(duration) = duration { span { class: "tool-duration", "{duration}" } }
                    ChevronIcon { open: true }
                }
            }
            if expanded {
                div { class: "codemode-card",
                    if let Some(code) = code.filter(|code| !code.is_empty()) {
                        div { class: "codemode-code", aria_label: "Script",
                            CopyButton { content: code.clone(), label: "Copy script", copied_label: "Copied script", class: "copy-button" }
                            pre { code {
                                for line in tool_views::highlight(&code, "script.ts") {
                                    span { class: "codemode-line",
                                        for (kind, text) in line {
                                            if let Some(class) = kind.map(syntax_class) { span { class, "{text}" } } else { "{text}" }
                                        }
                                        "\n"
                                    }
                                }
                            } }
                        }
                    }
                    if !calls.is_empty() {
                        ol { class: "codemode-calls", aria_label: "Tools the script called",
                            for call in calls.clone() {
                                li { class: if call.failed { "failed" } else { "" },
                                    span { class: if call.pending { "codemode-mark tool-spinner" } else { "codemode-mark" },
                                        aria_label: if call.failed { "Failed" } else if call.pending { "Running" } else { "Done" },
                                        if call.failed { CrossIcon {} } else if call.pending { LoaderIcon { size: 13 } } else { CheckIcon { size: 13 } }
                                    }
                                    span { class: "codemode-fn", "{call.name}" }
                                    span { class: "codemode-args", "{call.target}" }
                                    // The mock's end column: the call's short result ("2 lines",
                                    // "4 passed"), else the lines it changed, else how long it took.
                                    span { class: "codemode-time",
                                        if let Some(result) = call.result.clone().filter(|result| !result.is_empty()) { "{result}" }
                                        else if call.added + call.removed > 0 {
                                            if call.added > 0 { span { class: "codemode-added", "+{call.added}" } }
                                            if call.removed > 0 { span { class: "codemode-removed", "-{call.removed}" } }
                                        }
                                        else { {call.duration_ms.map(format_duration).unwrap_or_default()} }
                                    }
                                    if call.failed {
                                        if let Some(error) = call.error.clone() { p { class: "codemode-error", "{error}" } }
                                    }
                                }
                            }
                        }
                    }
                    if missing.is_some() && !audit_ready {
                        div { class: "codemode-output",
                            if let Some(error) = load_error {
                                p { role: "status", "{error}" }
                            }
                            Button { class: "codemode-more sk-busy-control", disabled: loading_audit(), aria_busy: loading_audit(), onclick: load_audit,
                                crate::features::settings::kit::BusyLabel { label: "Load output", busy: loading_audit() }
                            }
                        }
                    } else if !output.is_empty() {
                        div { class: "codemode-output",
                            div { class: "codemode-output-head",
                                span { "Output" }
                                CopyButton { content: output, label: "Copy script output", copied_label: "Copied script output", class: "copy-button" }
                            }
                            pre { "{shown_output}" }
                            if output_lines > OUTPUT_FOLD {
                                Button { class: "codemode-more", onclick: move |_| unfolded.set(!unfolded()),
                                    if unfolded() { "Show less" } else { "Show all {output_lines} lines" }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

fn syntax_class(kind: Syntax) -> &'static str {
    match kind {
        Syntax::Keyword | Syntax::Type => "syntax-keyword",
        Syntax::String => "syntax-string",
        Syntax::Number => "syntax-number",
        Syntax::Function => "syntax-function",
        Syntax::Comment => "syntax-comment",
    }
}

#[component]
pub(super) fn LoaderIcon(#[props(default = 15)] size: u32) -> Element {
    rsx! { svg { width: "{size}", height: "{size}", view_box: "0 0 24 24", style: crate::components::shared::icons::OUTLINE_ICON_STYLE, "aria-hidden": "true",
        path { d: "M21 12a9 9 0 1 1-6.219-8.56" }
    } }
}

#[component]
pub(super) fn ErrorIcon() -> Element {
    rsx! { svg { width: "15", height: "15", view_box: "0 0 24 24", style: crate::components::shared::icons::OUTLINE_ICON_STYLE, "aria-hidden": "true",
        circle { cx: "12", cy: "12", r: "10" }
        path { d: "M12 8v4 M12 16h.01" }
    } }
}

#[component]
fn CodeIcon() -> Element {
    rsx! { svg { width: "15", height: "15", view_box: "0 0 24 24", style: crate::components::shared::icons::OUTLINE_ICON_STYLE, "aria-hidden": "true",
        path { d: "m16 18 6-6-6-6 M8 6l-6 6 6 6" }
    } }
}

#[component]
pub(super) fn CheckIcon(#[props(default = 15)] size: u32) -> Element {
    rsx! { svg { width: "{size}", height: "{size}", view_box: "0 0 24 24", style: crate::components::shared::icons::OUTLINE_ICON_STYLE, "aria-hidden": "true",
        path { d: "M20 6 9 17l-5-5" }
    } }
}

/// Lucide "check-check": a run of calls that all settled.
#[component]
pub(super) fn ChecksIcon() -> Element {
    rsx! { svg { width: "15", height: "15", view_box: "0 0 24 24", style: crate::components::shared::icons::OUTLINE_ICON_STYLE, "aria-hidden": "true",
        path { d: "M18 6 7 17l-5-5 M22 10l-7.5 7.5L13 16" }
    } }
}

#[component]
fn CrossIcon() -> Element {
    rsx! { svg { width: "13", height: "13", view_box: "0 0 24 24", style: crate::components::shared::icons::OUTLINE_ICON_STYLE, "aria-hidden": "true",
        path { d: "M18 6 6 18 M6 6l12 12" }
    } }
}

/// Down when open, right when closed.
#[component]
pub(super) fn ChevronIcon(open: bool) -> Element {
    rsx! { svg { width: "12", height: "12", view_box: "0 0 24 24", style: crate::components::shared::icons::OUTLINE_ICON_STYLE, "aria-hidden": "true",
        path { d: if open { "m6 9 6 6 6-6" } else { "m9 18 6-6-6-6" } }
    } }
}
