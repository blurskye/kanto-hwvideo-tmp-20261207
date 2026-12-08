//! Wide Hooks page: the hooks as rows in run order (drag the grip, or arrow keys
//! on it), templates under them, and each hook opened as its own page
//! (`settings/hooks/<id>`) with Setup and Activity tabs.
use super::{form, replace, Confirmation, Ctl, HookEditor};
use crate::{
    components::shared::dropdown::{Dropdown, DropdownOption},
    features::{
        draft::Edit,
        settings::kit::{use_detail, DetailPage, SkCard, SkIcon, SkRow, SkSwitch},
        settings_controls::SettingsModal,
    },
    primitives::controls::{Button, Div, Input, Textarea},
};
use dioxus::prelude::*;
use kanto_contracts::hooks::*;
use kanto_frontend_shared::presentation::tool_policy::BUILTIN_TOOLS;

/// The When menu, in plain words.
pub(super) fn event_label(event: HookEventKind) -> &'static str {
    match event {
        HookEventKind::BeforeRun => "Before a run starts",
        HookEventKind::BeforeTool => "Before a tool runs",
        HookEventKind::AfterTool => "After a tool runs",
        HookEventKind::AfterFileEdit => "After a file edit",
        HookEventKind::BeforeSuccess => "Before the agent finishes",
        HookEventKind::Finished => "When a run finishes",
        HookEventKind::Failed => "When a run fails",
        HookEventKind::NeedsYou => "When something needs you",
    }
}

/// The short form a row shows before its action.
fn event_short(event: HookEventKind) -> &'static str {
    match event {
        HookEventKind::BeforeRun => "Before run",
        HookEventKind::BeforeTool => "Before tool",
        HookEventKind::AfterTool => "After tool",
        HookEventKind::AfterFileEdit => "File edited",
        HookEventKind::BeforeSuccess => "Before finish",
        HookEventKind::Finished => "Run finished",
        HookEventKind::Failed => "Run failed",
        HookEventKind::NeedsYou => "Needs you",
    }
}

/// One-line row meta: "Edited src/**/*.rs → cargo fmt".
pub(super) fn summary(draft: &HookDraft) -> String {
    let filter = &draft.filter;
    let trigger = if draft.event == HookEventKind::AfterFileEdit && !filter.file_globs.is_empty() {
        format!("Edited {}", filter.file_globs.join(", "))
    } else if !filter.tool_kinds.is_empty() {
        let tools: Vec<_> = filter
            .tool_kinds
            .iter()
            .map(|tool| form::tool_label(tool))
            .collect();
        format!("{} · {}", event_short(draft.event), tools.join(", "))
    } else {
        event_short(draft.event).to_owned()
    };
    let action = match &draft.action {
        HookAction::Command { command }
        | HookAction::ManagedFormatter { command }
        | HookAction::Check {
            check: HookCheck::Command { command },
        } => super::join_command(&command.executable, &command.arguments),
        HookAction::Check {
            check: HookCheck::FileExists { path, .. },
        } => format!("Check {path}"),
        HookAction::Check {
            check: HookCheck::FileRevisionUnchanged,
        } => "Check file unchanged".to_owned(),
        HookAction::ConnectorNotification { .. } => "Message".to_owned(),
    };
    format!("{trigger} → {action}")
}

const ACTIONS: [(&str, &str); 6] = [
    ("command", "Run a command"),
    ("check", "Check with a command"),
    ("formatter", "Format the edited file"),
    ("exists", "Check that a file exists"),
    ("revision", "Check the file is unchanged"),
    ("notify", "Send a message"),
];
const TEMPLATE_ICONS: [&str; 3] = ["edit", "check", "send"];

/// A template counts as added when a hook already does the same thing.
pub(super) fn template_added(index: usize, rows: &[HookDefinition]) -> bool {
    let template = form::template_editor(String::new(), None, Some(index));
    rows.iter().any(|row| {
        let hook = form::Editor::new(row.id.clone(), row.revision, row.draft.clone());
        hook.event == template.event
            && hook.action == template.action
            && hook.command == template.command
    })
}

fn options(pairs: Vec<(String, String)>) -> Vec<DropdownOption> {
    pairs
        .into_iter()
        .map(|(value, label)| DropdownOption { value, label })
        .collect()
}

fn edit(mut editor: Signal<form::Editor>, change: impl FnOnce(&mut form::Editor)) {
    let mut value = editor.write();
    change(&mut value);
    value.activity.edited();
}

#[component]
pub(super) fn HooksPage(
    ctl: Ctl,
    active: bool,
    stale: bool,
    enabled: bool,
    projects: Vec<(String, String)>,
    bots: Vec<(String, String)>,
    dialogs: Element,
) -> Element {
    let detail = use_detail();
    rsx! {
        style { dangerous_inner_html: crate::features::permissions_settings::TOOLS_CSS }
        HooksView { ctl, active, stale, enabled, projects, bots, item: detail.item(),
            on_open: move |id: String| detail.open(id), on_close: move |_| detail.close() }
        {dialogs}
    }
}

/// The list, a new hook's page, or the saved hook `item` names.
#[component]
pub(super) fn HooksView(
    ctl: Ctl,
    active: bool,
    stale: bool,
    enabled: bool,
    projects: Vec<(String, String)>,
    bots: Vec<(String, String)>,
    item: Option<String>,
    on_open: EventHandler<String>,
    on_close: EventHandler<()>,
) -> Element {
    let mut state = ctl.state;
    let mut query = use_signal(String::new);
    // (hook id, row it started on, row it is over)
    let mut drag = use_signal(|| None::<(String, usize, usize)>);
    // Reopening a saved hook reads its activity and test support again.
    use_effect(use_reactive!(|item, enabled| {
        let Some(id) = item else {
            if state.peek().inspection.is_some() {
                state.write().inspection = None;
            }
            return;
        };
        if !enabled {
            return;
        }
        let panel = state.read();
        let Some(row) = panel
            .rows
            .as_ref()
            .and_then(|rows| rows.iter().find(|row| row.id == id))
            .cloned()
        else {
            return;
        };
        if panel
            .inspection
            .as_ref()
            .is_some_and(|seen| seen.id == row.id && seen.revision == row.revision)
        {
            return;
        }
        drop(panel);
        ctl.inspect.call(row);
    }));
    let content = state();
    let alerts = rsx! {
        if stale { p { class: "sk-alert", role: "alert", "The machine or session changed. Your edits weren't applied." } }
        if let Some(error) = content.error.clone() { p { class: "sk-alert", role: "alert", "{error}" } }
    };
    if let Some(editor) = content
        .editor
        .clone()
        .filter(|editor| editor.expected_revision == 0)
    {
        let key = editor.id.clone();
        return rsx! {
            {alerts}
            // Its own block, so the key is the block's first node.
            {rsx! { HookEditor { key: "{key}", initial: editor, source: ctl.source, active: active && !stale, compact: false, projects, bots,
                on_back: move |_| state.write().editor = None,
                on_saved: move |definition: HookDefinition| { let mut s = state.write(); replace(&mut s.rows, definition); s.editor = None; } } }}
        };
    }
    if let Some(id) = item {
        let Some(rows) = content.rows.clone() else {
            return rsx! { DetailPage { title: "Hook", {alerts} if content.busy { crate::components::shared::loading::Loading { label: "Loading" } } else { div { class: "sk-empty", "Couldn't load hooks." } } } };
        };
        let Some(row) = rows.into_iter().find(|row| row.id == id) else {
            return rsx! { DetailPage { title: "Hook", div { class: "sk-empty", "This hook no longer exists." } } };
        };
        let remove = row.clone();
        return rsx! {
            {alerts}
            {rsx! { HookEditor { key: "{row.id}", initial: form::Editor::new(row.id.clone(), row.revision, row.draft.clone()), source: ctl.source,
                active: active && !stale, compact: false, projects, bots,
                activity: rsx! { ActivityTab { ctl, enabled } },
                on_remove: move |_| ctl.confirmation.clone().set(Some(Confirmation::Delete(remove.clone()))),
                on_back: move |_| on_close.call(()),
                on_saved: move |definition: HookDefinition| { replace(&mut state.write().rows, definition); on_close.call(()) } } }}
        };
    }
    let needle = query().to_lowercase();
    let rows = content.rows.clone().unwrap_or_default();
    let shown: Vec<(usize, HookDefinition)> = rows
        .iter()
        .cloned()
        .enumerate()
        .filter(|(_, row)| {
            format!("{} {}", row.draft.name, summary(&row.draft))
                .to_lowercase()
                .contains(&needle)
        })
        .collect();
    let searching = !needle.is_empty();
    let templates: Vec<usize> = (0..form::TEMPLATES.len())
        .filter(|index| !template_added(*index, &rows))
        .collect();
    // A drop takes the order next to the row it lands on.
    let drop_order = move |rows: &[HookDefinition], from: usize, to: usize| -> Option<i32> {
        let target = rows.get(to)?;
        if to < from {
            target.draft.order.checked_sub(1)
        } else {
            target.draft.order.checked_add(1)
        }
    };
    let commit = {
        let rows = rows.clone();
        move |_: PointerEvent| {
            let Some((_, from, to)) = drag.take() else {
                return;
            };
            if from != to {
                if let (Some(row), Some(order)) = (rows.get(from), drop_order(&rows, from, to)) {
                    ctl.reorder.call((row.clone(), order));
                }
            }
        }
    };
    rsx! {
        section { class: "sk-page", aria_label: "Hooks", onpointerup: move |_| drag.set(None),
            {alerts}
            section { aria_label: "Hooks",
                Div { class: "sk-section-head",
                    h2 { "Hooks" }
                    div { class: "sk-toolbar",
                        if rows.len() > 5 || searching {
                            Input { class: "sk-input", r#type: "search", aria_label: "Search hooks", placeholder: "Search hooks", value: query(),
                                oninput: move |event: FormEvent| query.set(event.value()) }
                        }
                        Button { r#type: "button", class: "sk-btn", disabled: !enabled, onclick: move |_| state.write().import_open = true, "Import" }
                        Button { r#type: "button", class: "sk-btn", disabled: !enabled, onclick: move |_| ctl.create.call(None), SkIcon { name: "plus", size: 14 } "Add hook" }
                    }
                }
                Div { class: "sk-card", onpointerup: commit,
                    if content.rows.is_none() {
                        if content.busy {
                            crate::components::shared::loading::Loading { label: "Loading" }
                        } else {
                            div { class: "sk-empty",
                                "Couldn't load hooks."
                                Button { r#type: "button", class: "sk-btn", onclick: move |_| ctl.reload.call(()), "Reload" }
                            }
                        }
                    } else if shown.is_empty() {
                        div { class: "sk-empty", if searching { "No hooks match" } else { "No hooks" } }
                    }
                    for (index, row) in shown {
                        {
                            let dragging = drag().is_some_and(|(id, _, _)| id == row.id);
                            let up = index.checked_sub(1).and_then(|before| rows[before].draft.order.checked_sub(1));
                            let down = rows.get(index + 1).and_then(|after| after.draft.order.checked_add(1));
                            let (open, grab, keys, toggle) = (row.clone(), row.clone(), row.clone(), row.clone());
                            rsx! {
                                SkRow { key: "{row.id}", title: row.draft.name.clone(), meta: summary(&row.draft),
                                    onclick: move |_| on_open.call(open.id.clone()),
                                    on_pointer_over: move |_| drag.with_mut(|drag| if let Some(drag) = drag { drag.2 = index }),
                                    end: rsx! {
                                        if !searching {
                                            Button { r#type: "button", class: if dragging { "hk-grip on" } else { "hk-grip" }, aria_label: format!("Reorder {}", row.draft.name), disabled: !enabled,
                                                onpointerdown: move |event: PointerEvent| { event.prevent_default(); drag.set(Some((grab.id.clone(), index, index))); },
                                                onkeydown: move |event: KeyboardEvent| {
                                                    let order = match event.key() { Key::ArrowUp => up, Key::ArrowDown => down, _ => return };
                                                    event.prevent_default();
                                                    if let Some(order) = order { ctl.reorder.call((keys.clone(), order)); }
                                                },
                                                SkIcon { name: "grip", size: 14 }
                                            }
                                        }
                                        SkSwitch { label: format!("Turn {} on or off", row.draft.name), value: row.enabled, disabled: !enabled,
                                            on_change: move |_| ctl.toggle.call(toggle.clone()) }
                                    } }
                            }
                        }
                    }
                }
            }
            if !templates.is_empty() {
                section { aria_label: "Templates",
                    Div { class: "sk-section-head", h2 { "Templates" } }
                    div { class: "sk-services",
                        for index in templates {
                            Button { key: "{index}", r#type: "button", class: "sk-service", disabled: !enabled, onclick: move |_| ctl.create.call(Some(index)),
                                SkIcon { name: TEMPLATE_ICONS[index], size: 16 }
                                strong { {form::TEMPLATES[index].0} }
                            }
                        }
                    }
                }
            }
        }
        if content.import_open { ImportModal { ctl, enabled } }
    }
}

/// Paste hooks as JSON, see them, then add them switched off.
#[component]
fn ImportModal(ctl: Ctl, enabled: bool) -> Element {
    let mut state = ctl.state;
    let mut problem = use_signal(|| None::<String>);
    let content = state();
    let locked = !enabled || content.import_request.is_some();
    let close = move |_: ()| state.write().import_open = false;
    rsx! {
        SettingsModal { title: "Import hooks", open: true, large: true, on_close: close,
            footer: rsx! {
                span { class: "settings-modal-grow" }
                Button { r#type: "button", class: "sk-btn", disabled: content.import_request.is_some(), onclick: move |_| state.write().import_open = false, "Cancel" }
                if let Some(drafts) = content.import_preview.clone() {
                    Button { r#type: "button", class: "sk-btn primary", disabled: locked, onclick: move |_| ctl.import.call(()), "Import {drafts.len()}" }
                } else {
                    Button { r#type: "button", class: "sk-btn primary", disabled: locked || content.import_text.trim().is_empty(),
                        onclick: move |_| {
                            let text = state.peek().import_text.clone();
                            match serde_json::from_str::<Vec<HookDraft>>(&text) {
                                Ok(drafts) if !drafts.is_empty() && drafts.len() <= 32 => { problem.set(None); state.write().import_preview = Some(drafts); }
                                _ => problem.set(Some("Paste a list of 1–32 hooks.".to_owned())),
                            }
                        },
                        "Preview" }
                }
            },
            div { class: "sk-form",
                label { class: "sk-field", span { "Hooks as JSON" }
                    Textarea { class: "sk-input mono", rows: "8", spellcheck: "false", value: content.import_text.clone(), disabled: locked,
                        oninput: move |event: FormEvent| { let mut s = state.write(); s.import_text = event.value(); s.import_preview = None; s.generation = Edit::default(); problem.set(None); } }
                }
                if let Some(message) = problem() { p { class: "sk-alert", role: "alert", "{message}" } }
                if let Some(drafts) = content.import_preview {
                    SkCard {
                        for (index, draft) in drafts.into_iter().enumerate() {
                            SkRow { key: "{index}", title: draft.name.clone(), meta: summary(&draft) }
                        }
                    }
                }
            }
        }
    }
}

/// A saved hook's Activity tab: Test, then what ran.
#[component]
fn ActivityTab(ctl: Ctl, enabled: bool) -> Element {
    let preview = (ctl.preview)();
    let activity = (ctl.activity)();
    let uncertain = ctl.state.read().test_uncertain();
    let can_test = enabled
        && !activity.loading
        && !uncertain
        && super::test_ready(activity.page.as_ref())
        && preview
            .as_ref()
            .is_some_and(|preview| preview.support.available);
    // Why Test can't run (an Everywhere command "can only be tried in a run"), as its tooltip.
    let test_refused = preview
        .as_ref()
        .filter(|preview| !preview.support.available)
        .map(|preview| preview.support.reason.clone());
    let now = crate::platform::clock::now_seconds();
    rsx! {
        div { class: "sk-form",
            div {
                Button { r#type: "button", class: "sk-btn", disabled: !can_test, title: test_refused, onclick: move |_| ctl.begin_test.call(()),
                    SkIcon { name: "play", size: 13 } "Test" }
                Button { r#type: "button", class: "sk-btn ghost", disabled: !enabled,
                    onclick: move |_| {
                        let hook = ctl.state.peek().inspection.clone();
                        if let Some(hook) = hook {
                            ctl.inspect.call(hook);
                        }
                    }, "Refresh activity and support" }
            }
            if let Some(preview) = preview.filter(|preview| !preview.support.available) {
                p { class: "sk-alert", role: "alert", "{preview.support.reason}" }
            }
            if let Some(result) = (ctl.test_result)() {
                p { class: "sk-note", role: "status", "{result.explanation}" }
                for run in result.invocations {
                    p { class: "sk-note", "{run.state.label()} · {run.summary}" }
                }
            }
            if let Some(error) = &activity.error { p { class: "sk-alert", role: "alert", "{error}" } }
            match activity.page {
                None if activity.error.is_none() => rsx! { crate::components::shared::loading::Loading { label: "Loading" } },
                None => rsx! {},
                Some(page) if page.invocations.is_empty() => rsx! { div { class: "sk-empty", "Hasn't run yet" } },
                Some(page) => rsx! {
                    SkCard {
                        for run in page.invocations {
                            {
                                let when = kanto_frontend_shared::presentation::relative_time::relative_time(Some(run.started_at), now);
                                let title = if run.is_test { format!("{} · Test", run.state.label()) } else { run.state.label().to_owned() };
                                rsx! {
                                    SkRow { key: "{run.id}", title, meta: run.summary.clone(),
                                        end: rsx! { if !when.is_empty() { span { class: "sk-note", "{when}" } } } }
                                }
                            }
                        }
                    }
                    if let Some(before) = page.next_before {
                        div { Button { r#type: "button", class: "sk-btn ghost", disabled: !enabled || activity.loading, onclick: move |_| ctl.read_activity.call(Some(before)), "Older activity" } }
                    }
                },
            }
        }
    }
}

/// `Hooks / <name>`: Setup and, once saved, Activity.
#[component]
pub(super) fn HookPage(
    editor: Signal<form::Editor>,
    active: bool,
    projects: Vec<(String, String)>,
    bots: Vec<(String, String)>,
    activity: Option<Element>,
    on_remove: Option<EventHandler<()>>,
    on_save: EventHandler<()>,
    on_close: EventHandler<()>,
    on_compare: EventHandler<()>,
) -> Element {
    let mut tab = use_signal(|| 0usize);
    let value = editor();
    let saved = value.expected_revision > 0;
    let busy = value.pending || value.activity.composing;
    let disabled = !active || value.pending;
    let title = if value.name.trim().is_empty() {
        "Add hook".to_owned()
    } else {
        value.name.clone()
    };
    let tabs = activity.is_some();
    let on_activity = tabs && tab() == 1;
    let footer = rsx! {
        if let Some(remove) = on_remove {
            Button { r#type: "button", class: "sk-btn danger", disabled: disabled || busy, onclick: move |_| remove.call(()), "Remove" }
        }
        span { class: "settings-modal-grow" }
        if saved && value.save_failed {
            Button { r#type: "button", class: "sk-btn", disabled: disabled || busy, onclick: move |_| on_compare.call(()), "Compare with saved" }
        }
        Button { r#type: "button", class: "sk-btn", disabled: busy, onclick: move |_| on_close.call(()), "Cancel" }
        Button { r#type: "button", class: "sk-btn primary", disabled: disabled || busy || !value.dirty() || value.uncertain.is_some(),
            onclick: move |_| on_save.call(()),
            if value.pending { "Saving…" } else if saved { "Save" } else { "Add" } }
    };
    rsx! {
        DetailPage { title, footer,
            if tabs {
                div { class: "sk-tabs", role: "tablist", aria_label: "Hook sections",
                    for (index, name) in ["Setup", "Activity"].into_iter().enumerate() {
                        Button { key: "{name}", r#type: "button", role: "tab", class: if tab() == index { "on" } else { "" },
                            aria_selected: (tab() == index).to_string(), disabled: value.activity.composing,
                            onclick: move |_| if !editor.peek().activity.composing { tab.set(index); }, "{name}" }
                    }
                }
            }
            if on_activity { {activity} } else { HookSetup { editor, disabled, projects, bots } }
        }
    }
}

#[component]
fn HookSetup(
    editor: Signal<form::Editor>,
    disabled: bool,
    projects: Vec<(String, String)>,
    bots: Vec<(String, String)>,
) -> Element {
    let value = editor();
    let event = value.event;
    let gate = event.is_gate();
    let runs_command = matches!(value.action.as_str(), "command" | "check" | "formatter");
    let uses_project = value.action == "exists";
    let runs_where = form::runs_where(&value.scope);
    let show_tools = event.has_tool_filters();
    let show_files = event.has_tool_filters();
    let show_outcomes = event == HookEventKind::AfterTool;
    let events: Vec<DropdownOption> = HookEventKind::ALL
        .iter()
        .enumerate()
        .map(|(index, event)| DropdownOption {
            value: index.to_string(),
            label: event_label(*event).to_owned(),
        })
        .collect();
    let event_value = HookEventKind::ALL
        .iter()
        .position(|item| *item == event)
        .map(|index| index.to_string())
        .unwrap_or_default();
    // Needs you hooks and hooks with secrets are for one project: no All projects, no bots.
    let one_project = value.needs_project();
    let mut applies = Vec::new();
    if !one_project {
        applies.push((String::new(), "All projects".to_owned()));
    }
    applies.extend(
        projects
            .iter()
            .map(|(id, label)| (format!("p:{id}"), label.clone())),
    );
    if !one_project {
        applies.extend(
            bots.iter()
                .map(|(id, label)| (format!("b:{id}"), format!("Bot · {label}"))),
        );
    }
    let applies_value = match value.scope.as_str() {
        "project" => format!("p:{}", value.scope_id),
        "bot" => format!("b:{}", value.scope_id),
        _ => String::new(),
    };
    if !applies_value.is_empty() && !applies.iter().any(|(id, _)| *id == applies_value) {
        let missing = if value.scope == "bot" {
            "Bot not found"
        } else if value.scope_id.is_empty() {
            "Choose a project"
        } else {
            "Project not found"
        };
        applies.push((applies_value.clone(), missing.to_owned()));
    }
    let tools: Vec<DropdownOption> = BUILTIN_TOOLS
        .iter()
        .filter(|id| !value.tools.iter().any(|tool| tool == *id))
        .map(|id| DropdownOption {
            value: (*id).to_owned(),
            label: form::tool_label(id).to_owned(),
        })
        .collect();
    let actions: Vec<DropdownOption> = ACTIONS
        .iter()
        .map(|(id, label)| DropdownOption {
            value: (*id).to_owned(),
            label: (*label).to_owned(),
        })
        .collect();
    let event_projects = projects.clone();
    let secret_projects = projects.clone();
    rsx! {
        fieldset { class: "sk-form sk-fieldset", disabled,
            oncompositionstart: move |_| editor.write().activity.composition(true),
            oncompositionend: move |_| editor.write().activity.composition(false),
            label { class: "sk-field", span { "Name" }
                Input { class: "sk-input", value: value.name.clone(), oninput: move |e: FormEvent| edit(editor, |d| d.name = e.value()) }
            }
            div { class: "sk-grid",
                div { class: "sk-field", span { "When" }
                    Dropdown { aria_label: "When", value: event_value, options: events,
                        on_change: move |index: String| if let Some(event) = index.parse::<usize>().ok().and_then(|index| HookEventKind::ALL.get(index).copied()) {
                            edit(editor, |d| { d.event = event; if event.is_gate() { d.outcomes.clear() } else { d.required = false } d.keep_in_project(&event_projects); })
                        } }
                }
                div { class: "sk-field", span { "Applies to" }
                    Dropdown { aria_label: "Applies to", value: applies_value, options: options(applies), placeholder: "Choose a project",
                        on_change: move |choice: String| edit(editor, |d| match choice.split_once(':') {
                            Some(("p", id)) => { d.scope = "project".into(); d.scope_id = id.into(); }
                            Some(("b", id)) => { d.scope = "bot".into(); d.scope_id = id.into(); }
                            _ => { d.scope = "machine".into(); d.scope_id = String::new(); }
                        }) }
                }
            }
            if show_tools {
                div { class: "sk-field", span { "Tools" }
                    div { class: "hk-tools",
                        for tool in value.tools.clone() {
                            span { key: "{tool}", class: "sk-chip hk-tool",
                                {form::tool_label(&tool).to_owned()}
                                Button { r#type: "button", aria_label: format!("Remove {}", form::tool_label(&tool)),
                                    onclick: { let tool = tool.clone(); move |_| edit(editor, |d| d.tools.retain(|item| *item != tool)) },
                                    SkIcon { name: "x", size: 12 } }
                            }
                        }
                        div { class: "hk-tool-pick",
                            Dropdown { aria_label: "Add a tool", value: String::new(), options: tools, searchable: true,
                                placeholder: if value.tools.is_empty() { "Any tool" } else { "Add a tool" },
                                on_change: move |tool: String| edit(editor, |d| if !d.tools.contains(&tool) { d.tools.push(tool) }) }
                        }
                    }
                }
            }
            if show_files {
                label { class: "sk-field", span { "Files" }
                    Textarea { class: "sk-input mono", rows: "2", placeholder: "src/**/*.ts", spellcheck: "false", value: value.globs.clone(),
                        oninput: move |e: FormEvent| edit(editor, |d| d.globs = e.value()) }
                }
            }
            if show_outcomes {
                div { class: "sk-field", span { "Result" }
                    div { class: "sk-seg", role: "group", aria_label: "Result",
                        for (outcome, name) in form::OUTCOMES {
                            Button { key: "{name}", r#type: "button", class: if value.outcomes.contains(&outcome) { "on" } else { "" },
                                aria_pressed: value.outcomes.contains(&outcome).to_string(),
                                onclick: move |_| edit(editor, |d| { let on = !d.outcomes.contains(&outcome); d.outcomes = form::with_outcome(&d.outcomes, outcome, on); }),
                                "{name}" }
                        }
                    }
                }
            }
            div { class: "sk-field", span { "Do" }
                Dropdown { aria_label: "Do", value: value.action.clone(), options: actions, on_change: move |action: String| edit(editor, |d| d.action = action) }
            }
            if uses_project {
                div { class: "sk-field", span { "In project" }
                    Dropdown { aria_label: "In project", value: value.directory.clone(),
                        options: options(form::choices(&projects, &value.directory, "Choose a project", "Project not found")),
                        on_change: move |id: String| edit(editor, |d| d.directory = id) }
                }
            }
            if value.action == "exists" {
                label { class: "sk-field", span { "File" }
                    Input { class: "sk-input mono", placeholder: "README.md", value: value.path.clone(), oninput: move |e: FormEvent| edit(editor, |d| d.path = e.value()) }
                }
            }
            if runs_command {
                label { class: "sk-field", span { "Command" }
                    Input { class: "sk-input mono", placeholder: "bun test", value: value.command.clone(), oninput: move |e: FormEvent| edit(editor, |d| d.command = e.value()) }
                }
                p { class: "text-xs text-kanto-muted", "{runs_where}" }
                div { class: "sk-grid",
                    label { class: "sk-field", span { "Folder" }
                        Input { class: "sk-input mono", placeholder: ".", value: value.cwd.clone(), oninput: move |e: FormEvent| edit(editor, |d| d.cwd = e.value()) }
                    }
                    label { class: "sk-field", span { "Timeout" }
                        span { class: "sk-suffix",
                            Input { class: "sk-input", r#type: "number", min: "1", max: "300", aria_label: "Timeout", value: value.timeout.clone(),
                                oninput: move |e: FormEvent| edit(editor, |d| d.timeout = e.value()) }
                            small { "s" }
                        }
                    }
                }
                form::HookSecrets { editor, disabled, compact: false, projects: secret_projects }
            }
            if value.action == "notify" {
                div { class: "sk-field", span { "Send through" }
                    Dropdown { aria_label: "Send through", value: value.bot.clone(),
                        options: options(form::choices(&bots, &value.bot, "Choose a bot", "Bot not found")),
                        on_change: move |id: String| edit(editor, |d| d.bot = id) }
                }
                label { class: "sk-field", span { "Send to" }
                    Textarea { class: "sk-input mono", rows: "4", spellcheck: "false", value: value.destination.clone(),
                        placeholder: "{{\"source_id\": \"\", \"conversation_id\": \"\", \"thread_id\": null, \"direct\": false}}",
                        oninput: move |e: FormEvent| edit(editor, |d| d.destination = e.value()) }
                }
            }
            if gate {
                div { class: "sk-inline", span { "Stop if this fails" }
                    SkSwitch { label: "Stop if this fails", value: value.required, disabled, on_change: move |on: bool| edit(editor, |d| d.required = on) }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{ActivityRead, Ctl, Panel};
    use super::*;
    use crate::models::AppState;

    fn hook(
        id: &str,
        name: &str,
        order: i32,
        draft: impl FnOnce(&mut HookDraft),
    ) -> HookDefinition {
        let mut value = form::initial(None);
        value.name = name.into();
        value.order = order;
        draft(&mut value);
        HookDefinition {
            id: id.into(),
            revision: 1,
            enabled: true,
            draft: value,
        }
    }

    fn command(executable: &str, arguments: &[&str]) -> HookCommand {
        HookCommand {
            executable: executable.into(),
            arguments: arguments.iter().map(|word| (*word).to_owned()).collect(),
            cwd: ".".into(),
            secrets: vec![],
        }
    }

    fn sample() -> Vec<HookDefinition> {
        vec![
            hook("fmt", "Format Rust", 0, |d| {
                d.event = HookEventKind::AfterFileEdit;
                d.filter.file_globs = vec!["src/**/*.rs".into()];
                d.action = HookAction::ManagedFormatter {
                    command: command("cargo", &["fmt"]),
                };
            }),
            hook("ping", "Ping me", 1, |d| {
                d.event = HookEventKind::NeedsYou;
                d.action = HookAction::Command {
                    command: command("notify-send", &["Kanto"]),
                };
            }),
        ]
    }

    fn render(item: Option<String>) -> String {
        fn scene(item: Option<String>) -> Element {
            let app = use_signal(AppState::default);
            let source = use_signal(move || crate::features::run_view::capture(app));
            let state = use_signal(|| Panel {
                rows: Some(sample()),
                ..Default::default()
            });
            let ctl = Ctl {
                state,
                confirmation: use_signal(|| None),
                preview: use_signal(|| None),
                activity: use_signal(ActivityRead::default),
                test_result: use_signal(|| None),
                source,
                reload: use_callback(|_: ()| {}),
                create: use_callback(|_: Option<usize>| {}),
                inspect: use_callback(|_: HookDefinition| {}),
                read_activity: use_callback(|_: Option<i64>| {}),
                toggle: use_callback(|_: HookDefinition| {}),
                reorder: use_callback(|_: (HookDefinition, i32)| {}),
                begin_test: use_callback(|_: ()| {}),
                import: use_callback(|_: ()| {}),
            };
            let projects = vec![("dir-1".to_owned(), "Kanto".to_owned())];
            rsx! { HooksView { ctl, active: true, stale: false, enabled: true, projects, bots: vec![], item, on_open: move |_| {}, on_close: move |_| {} } }
        }
        let mut dom = VirtualDom::new_with_props(scene, item);
        dom.rebuild_in_place();
        dioxus::ssr::render(&dom)
    }

    #[test]
    fn events_come_from_the_full_list_in_plain_words() {
        let labels: std::collections::BTreeSet<_> = HookEventKind::ALL
            .iter()
            .map(|event| event_label(*event))
            .collect();
        assert_eq!(labels.len(), HookEventKind::ALL.len());
        assert_eq!(
            event_label(HookEventKind::NeedsYou),
            "When something needs you"
        );
        assert_eq!(
            event_label(HookEventKind::BeforeSuccess),
            "Before the agent finishes"
        );
    }

    #[test]
    fn rows_summarize_trigger_and_action() {
        let rows = sample();
        assert_eq!(summary(&rows[0].draft), "Edited src/**/*.rs → cargo fmt");
        assert_eq!(summary(&rows[1].draft), "Needs you → notify-send Kanto");
        let lint = form::template_editor("t".into(), None, Some(0))
            .value()
            .unwrap();
        let added = vec![HookDefinition {
            id: "l".into(),
            revision: 1,
            enabled: true,
            draft: lint,
        }];
        assert!(template_added(0, &added));
        assert!(!template_added(1, &added));
    }

    #[test]
    fn hooks_list_in_order_with_switches_and_templates() {
        let html = render(None);
        for text in [
            "Hooks",
            "Import",
            "Add hook",
            "Format Rust",
            "Edited src/**/*.rs → cargo fmt",
            "Ping me",
            "Reorder Ping me",
            "Turn Ping me on or off",
            "Templates",
            "Lint after edits",
        ] {
            assert!(html.contains(text), "missing {text}: {html}");
        }
        assert!(html.find("Format Rust").unwrap() < html.find("Ping me").unwrap());
        assert!(!html.contains("<select"), "{html}");
    }

    #[test]
    fn a_hook_opens_as_its_own_page_with_setup_and_activity() {
        let html = render(Some("ping".into()));
        for text in [
            "Setup",
            "Activity",
            "Name",
            "When",
            "Applies to",
            "Do",
            "Command",
            "Timeout",
            "Remove",
            "Cancel",
            "Save",
        ] {
            assert!(html.contains(text), "missing {text}: {html}");
        }
        // Needs you never gates anything, so there is no "Stop if this fails".
        assert!(!html.contains("Stop if this fails"), "{html}");
        assert!(
            !html.contains("Add hook"),
            "the list is not drawn under the page: {html}"
        );
        assert!(!html.contains("<select"), "{html}");
        assert!(render(Some("gone".into())).contains("This hook no longer exists."));
    }

    #[test]
    fn hook_detail_route_opens_the_hooks_page_with_the_item() {
        match "/settings/hooks/ping".parse::<crate::routes::AppRoute>() {
            Ok(crate::routes::AppRoute::SettingsDetail { section, item }) => {
                assert_eq!((section.as_str(), item.as_str()), ("hooks", "ping"));
            }
            _ => panic!("hook detail did not parse"),
        }
        let mut nav = crate::features::settings::Navigation::new("hooks", true);
        nav.route("hooks", true, false, Some("ping".into()));
        assert_eq!(
            nav.page,
            crate::features::settings::catalog::DesktopPage::Hooks
        );
        assert_eq!(nav.item.as_deref(), Some("ping"));
    }
}
