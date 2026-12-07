//! Wide Tools page: the agent's own tools with the provider tools in one card,
//! then every MCP and extension tool. A tool opens its rule as a page (when
//! it asks, where it applies, what it is limited to). Each change saves on
//! its own.
use super::*;
use crate::components::shared::dropdown::{Dropdown, DropdownOption};
use crate::features::exported_tools::{
    is_search_tool, needs_account_chooser, DesktopProviderRow, DesktopSearchChoice, ExportedTools,
};
use crate::features::settings::autosave::{self, use_autosave, Autosave, FieldProblems};
use crate::features::settings::kit::{
    DetailAction, DetailPage, SkCard, SkIcon, SkPage, SkRow, SkSection, SkSwitch,
};

/// Styles for the wide Tools, Extensions & MCP, Skills, Hooks, Editor and Browser pages.
pub(crate) const CSS: &str = include_str!("../../../assets/settings-tools.css");

pub(super) struct Page {
    pub app: Signal<AppState>,
    pub store: Store,
    pub refresh: Signal<u64>,
    pub current: Option<Draft>,
    pub agent_tools: Vec<(String, String)>,
    pub tools: Vec<(String, String)>,
    pub stale: bool,
    pub blocked: bool,
    pub editing: Signal<Option<String>>,
    pub on_connect: Option<EventHandler<String>>,
}

/// The mock's icon for each of the agent's own tools, by `tool_order`.
fn builtin_icon(order: u8) -> &'static str {
    match order {
        0 => "terminal",
        1 => "edit",
        2 => "globe",
        3 => "globe",
        4 => "users",
        _ => "checks",
    }
}

fn supports_limit(tool: &str, restriction: Restriction) -> bool {
    match restriction {
        Restriction::Projects => false,
        Restriction::Paths => matches!(
            tool,
            "file_read" | "file_write" | "file_patch" | "glob" | "grep" | "lsp" | "command_run"
        ),
        Restriction::Programs => tool == "command_run",
        Restriction::Hosts => matches!(tool, "web_search" | "web_fetch" | "browser"),
    }
}

pub(super) fn builtin(tool: &str) -> bool {
    tool_order(tool) < 6 && !external_tool(tool)
}

/// Applies one change and saves it.
fn change(store: Store, f: impl FnOnce(&mut Draft)) {
    mutate(store.draft, f);
    let next = store.draft.peek().clone();
    if let Some(next) = next {
        save(store, next);
    }
}

pub(super) fn page(page: Page) -> Element {
    let Page {
        app,
        store,
        mut refresh,
        current,
        agent_tools,
        tools,
        stale,
        blocked,
        mut editing,
        on_connect,
    } = page;
    let mut error = store.error;
    let style = rsx! { style { dangerous_inner_html: CSS } };
    let Some(d) = current else {
        return rsx! {
            {style}
            SkPage { label: "Tools and permissions",
                if let Some(message) = error() {
                    div { class: "sk-toolbar",
                        p { role: "alert", class: "sk-alert", "{message}" }
                        Button { r#type: "button", class: "sk-btn", onclick: move |_| refresh += 1, "Retry" }
                    }
                } else { crate::features::settings::kit::SettingsSkeleton {} }
            }
        };
    };
    let label_for = |id: &str| -> String {
        if builtin(id) || id == "file_write" {
            return tool_presentation(id).0.to_owned();
        }
        tools
            .iter()
            .find(|(tool, _)| tool == id)
            .map(|(_, label)| label.clone())
            .unwrap_or_else(|| id.to_owned())
    };
    let rows = agent_tools
        .iter()
        .filter(|(id, _)| builtin(id))
        .map(|(id, _)| {
            let rule = d.policy.rules.iter().find(|r| &r.tool == id);
            BuiltinRow {
                id: id.clone(),
                label: tool_presentation(id).0.to_owned(),
                icon: if id == "web_search" {
                    "search"
                } else {
                    builtin_icon(tool_order(id))
                },
                meta: summary(rule),
                enabled: d.policy.approval(id).is_on(),
                openable: tool_order(id) < 5 || rule.is_some(),
            }
        })
        .collect::<Vec<_>>();
    // Every MCP and extension tool, and any rule left for one no longer offered.
    let mut extra = tools
        .iter()
        .filter(|(id, _)| !builtin(id))
        .map(|(id, _)| id.clone())
        .collect::<Vec<_>>();
    for rule in &d.policy.rules {
        if !builtin(&rule.tool) && !extra.contains(&rule.tool) {
            extra.push(rule.tool.clone());
        }
    }
    let extra = extra
        .into_iter()
        .map(|id| {
            let rule = d.policy.rules.iter().find(|r| r.tool == id);
            (
                id.clone(),
                label_for(&id),
                summary(rule),
                d.policy.approval(&id).is_on(),
            )
        })
        .collect::<Vec<_>>();
    let changed = store
        .saved
        .read()
        .as_ref()
        .is_some_and(|v| v.revision != d.view.revision);
    let open = editing().map(|id| (label_for(&id), id));
    let (mut draft, mut saved) = (store.draft, store.saved);
    let reload = move |_| {
        error.set(None);
        draft.set(None);
        saved.set(None);
        refresh += 1;
    };
    rsx! {
        {style}
        SkPage { label: "Tools and permissions",
            if stale || changed {
                div { class: "sk-toolbar",
                    p { role: "alert", class: "sk-alert", "These rules changed elsewhere. Reload to see them." }
                    Button { r#type: "button", class: "sk-btn", disabled: (store.pending)(), onclick: reload, "Reload" }
                }
            } else if let Some(message) = error() {
                p { role: "alert", class: "sk-alert", "{message}" }
            }
            SkSection { title: "Built-in",
                BuiltinCard { app, rows, disabled: blocked, on_connect,
                    on_open: move |id: String| editing.set(Some(id)),
                    on_toggle: move |(id, enabled): (String, bool)| change(store, |d| toggle_rule(&mut d.policy, id, enabled)),
                }
            }
            SkSection { title: "MCP and extension tools",
                SkCard {
                    for (id, label, meta, on) in extra.clone() {
                        SkRow { key: "{id}", title: label.clone(), icon: "plug", meta,
                            onclick: { let id = id.clone(); move |_| editing.set(Some(id.clone())) },
                            end: rsx! {
                                SkSwitch { label: format!("Turn {label} on or off"), value: on, disabled: blocked,
                                    on_change: { let id = id.clone(); move |on: bool| change(store, |d| toggle_rule(&mut d.policy, id.clone(), on)) } }
                            },
                        }
                    }
                    if extra.is_empty() { p { class: "sk-empty-line", "No MCP or extension tools" } }
                }
            }
        }
        if let Some((title, tool)) = open {
            RulePage { key: "{tool}", app, store, tool, title, disabled: blocked,
                on_close: move |_| editing.set(None) }
        }
    }
}

#[derive(Clone, PartialEq)]
pub(super) struct BuiltinRow {
    id: String,
    label: String,
    icon: &'static str,
    meta: String,
    enabled: bool,
    openable: bool,
}

/// The agent's own tools, with the provider tools folded in: the search choice
/// on the Web search row, with separate rows for account bindings.
#[component]
fn BuiltinCard(
    app: Signal<AppState>,
    rows: Vec<BuiltinRow>,
    disabled: bool,
    on_open: EventHandler<String>,
    on_toggle: EventHandler<(String, bool)>,
    on_connect: Option<EventHandler<String>>,
) -> Element {
    let tools: ExportedTools =
        use_resource(move || crate::features::connections::capture(app).exported_tools());
    let busy = use_signal(|| false);
    let items = tools().and_then(Result::ok).unwrap_or_default();
    let has_search = items.iter().any(is_search_tool);
    // The search choice sits on the row the agent searches with.
    let search_row = rows
        .iter()
        .find(|row| row.id == "web_search")
        .or_else(|| rows.iter().find(|row| tool_order(&row.id) == 2))
        .map(|row| row.id.clone());
    let rest = items
        .iter()
        .filter(|tool| {
            if is_search_tool(tool) {
                needs_account_chooser(tool)
            } else {
                !tool.accounts.is_empty() || tool.enabled
            }
        })
        .cloned()
        .collect::<Vec<_>>();
    rsx! {
        SkCard {
            for row in rows {
                SkRow { key: "{row.id}", title: row.label.clone(), icon: row.icon.to_owned(), meta: row.meta.clone(),
                    onclick: row.openable.then(|| { let id = row.id.clone(); EventHandler::new(move |()| on_open.call(id.clone())) }),
                    end: rsx! {
                        if has_search && search_row.as_ref() == Some(&row.id) {
                            DesktopSearchChoice { app, tools, busy, disabled, on_connect }
                        }
                        SkSwitch { label: format!("Turn {} on or off", row.label), value: row.enabled, disabled,
                            on_change: { let id = row.id.clone(); move |on: bool| on_toggle.call((id.clone(), on)) } }
                    },
                }
            }
            if has_search && search_row.is_none() {
                SkRow { title: "Web search", icon: "search",
                    end: rsx! { DesktopSearchChoice { app, tools, busy, disabled, on_connect } },
                }
            }
            for tool in rest {
                DesktopProviderRow { key: "{tool.provider_id}/{tool.name}", app, tool, tools, busy, disabled, on_connect }
            }
        }
    }
}

/// The "Applies to" value of a rule that allows no project.
const NO_PROJECTS: &str = "\u{0}none";

/// What a row says under its title: Always allow, Limited, both, or nothing
/// for a tool that works as it does by default.
pub(super) fn summary(rule: Option<&ToolRule>) -> String {
    let Some(rule) = rule else {
        return String::new();
    };
    let limited = Restriction::ALL
        .into_iter()
        .any(|restriction| restriction_list(rule, restriction).is_some());
    match (rule.approval == ToolApproval::AlwaysAllow, limited) {
        (true, true) => "Always allow, limited".to_owned(),
        (true, false) => "Always allow".to_owned(),
        (false, true) => "Limited".to_owned(),
        (false, false) => String::new(),
    }
}

/// Changes one tool's rule, adding it first if the tool had none. A rule that
/// says only what the tool does anyway is dropped.
fn edit_rule(store: Store, tool: &str, f: impl FnOnce(&mut ToolRule)) {
    mutate(store.draft, |d| {
        match d.policy.rules.iter_mut().find(|r| r.tool == tool) {
            Some(rule) => f(rule),
            None => {
                let mut rule = ToolRule::unrestricted(tool.to_owned());
                f(&mut rule);
                d.policy.rules.push(rule);
            }
        }
        d.policy
            .rules
            .retain(|rule| *rule != ToolRule::unrestricted(rule.tool.clone()));
    });
}

/// One instant save: waits out a save in flight, sends the policy, then
/// waits for its answer.
async fn autosave_policy(store: Store) -> bool {
    async fn settled(store: Store) -> bool {
        // A reply that never comes leaves the page as it is after a while.
        for _ in 0..400 {
            match store.pending.try_peek() {
                Ok(pending) if *pending => {}
                Ok(_) => return true,
                Err(_) => return false,
            }
            futures_timer::Delay::new(std::time::Duration::from_millis(80)).await;
        }
        false
    }
    if !settled(store).await {
        return false;
    }
    let Some(d) = store.draft.try_peek().ok().and_then(|d| d.clone()) else {
        return false;
    };
    if !d.dirty() {
        return false;
    }
    save(store, d);
    if !store.pending.try_peek().is_ok_and(|pending| *pending) {
        return false;
    }
    settled(store).await
        && store
            .draft
            .try_peek()
            .is_ok_and(|d| d.as_ref().is_some_and(|d| !d.dirty()))
}

/// The mock's words for a limit: its title, an example line and its icon.
fn limit_words(restriction: Restriction) -> (&'static str, &'static str, &'static str) {
    match restriction {
        Restriction::Paths => ("Folders", "src/", "folder"),
        Restriction::Programs => ("Programs", "/usr/bin/git", "terminal"),
        Restriction::Hosts => ("Websites", "github.com", "globe"),
        Restriction::Projects => ("Projects", "", "folder"),
    }
}

/// One tool's rule as its own page: when it asks, where it applies, and what
/// it is limited to. Everything saves as you change it.
#[component]
fn RulePage(
    app: Signal<AppState>,
    store: Store,
    tool: String,
    title: String,
    disabled: bool,
    on_close: EventHandler<()>,
) -> Element {
    let auto = use_autosave(
        |_| FieldProblems::default(),
        move |_| autosave::later(autosave_policy(store)),
    );
    let rule = store
        .draft
        .read()
        .as_ref()
        .and_then(|d| d.policy.rules.iter().find(|r| r.tool == tool).cloned())
        .unwrap_or_else(|| ToolRule::unrestricted(tool.clone()));
    let is_builtin = builtin(&tool) || tool == "file_write";
    let is_default = rule == ToolRule::unrestricted(tool.clone());
    fn approval_key(approval: ToolApproval) -> &'static str {
        match approval {
            ToolApproval::Default => "default",
            ToolApproval::AlwaysAllow => "always_allow",
            ToolApproval::Off => "off",
        }
    }
    // An MCP or extension tool starts off, so its Default reads "On".
    let choices = if is_builtin {
        vec![
            (ToolApproval::Default, "Default"),
            (ToolApproval::AlwaysAllow, "Always allow"),
            (ToolApproval::Off, "Off"),
        ]
    } else {
        vec![
            (ToolApproval::Off, "Off"),
            (ToolApproval::Default, "On"),
            (ToolApproval::AlwaysAllow, "Always allow"),
        ]
    }
    .into_iter()
    .map(|(approval, label)| DropdownOption {
        value: approval_key(approval).into(),
        label: label.into(),
    })
    .collect::<Vec<_>>();
    // "Applies to": every project, or one. A saved rule naming several or a
    // project no longer listed shows its first entry as it is.
    let applies = match rule.projects.as_deref() {
        None => String::new(),
        Some([]) => NO_PROJECTS.to_owned(),
        Some([first, ..]) => first.clone(),
    };
    let mut places = vec![DropdownOption {
        value: String::new(),
        label: "All projects".into(),
    }];
    places.extend(
        app.read()
            .projects
            .registered
            .iter()
            .map(|project| DropdownOption {
                value: project.id.clone(),
                label: project.label.clone(),
            }),
    );
    if applies == NO_PROJECTS {
        places.push(DropdownOption {
            value: NO_PROJECTS.into(),
            label: "No projects".into(),
        });
    } else if !places.iter().any(|option| option.value == applies) {
        places.push(DropdownOption {
            value: applies.clone(),
            label: "Unavailable project".into(),
        });
    }
    let limits = Restriction::ALL
        .into_iter()
        .filter(|&restriction| {
            restriction != Restriction::Projects
                && (supports_limit(&tool, restriction)
                    || restriction_list(&rule, restriction).is_some())
        })
        .map(|restriction| (restriction, restriction_list(&rule, restriction).cloned()))
        .collect::<Vec<_>>();
    let icon = if tool == "web_search" {
        "search"
    } else if tool == "file_write" {
        "edit"
    } else if is_builtin {
        builtin_icon(tool_order(&tool))
    } else {
        "plug"
    };
    let menu = if is_default || disabled {
        Vec::new()
    } else {
        let tool = tool.clone();
        vec![DetailAction::new(
            "Reset to default",
            EventHandler::new(move |_| {
                mutate(store.draft, |d| d.policy.rules.retain(|r| r.tool != tool));
                auto.change();
            }),
        )
        .icon("refresh")]
    };
    let (approval_tool, applies_tool) = (tool.clone(), tool.clone());
    rsx! {
        DetailPage { title, subtitle: if is_builtin { "Built-in tool" } else { "MCP or extension tool" },
            lead: rsx! { span { class: "sk-hero-icon", SkIcon { name: icon, size: 20 } } },
            menu, saved: auto.saved(),
            on_flush: EventHandler::new(move |_| auto.flush()),
            on_close: move |_| { auto.flush(); on_close.call(()); },
            fieldset { class: "sk-form sk-fieldset", disabled,
                section { aria_label: "Approval",
                    div { class: "sk-section-head", h2 { "Approval" } }
                    SkCard {
                        SkRow { title: "When it asks", icon: "shield",
                            end: rsx! { div { class: "sk-control",
                                Dropdown { value: approval_key(rule.approval).to_owned(), options: choices, aria_label: "When it asks",
                                    on_change: move |next: String| {
                                        let approval = match next.as_str() { "off" => ToolApproval::Off, "always_allow" => ToolApproval::AlwaysAllow, _ => ToolApproval::Default };
                                        edit_rule(store, &approval_tool, |r| r.set_approval(approval));
                                        auto.change();
                                    } }
                            } } }
                        SkRow { title: "Applies to", icon: "folder",
                            end: rsx! { div { class: "sk-control",
                                Dropdown { value: applies, options: places, aria_label: "Applies to",
                                    on_change: move |next: String| {
                                        let projects = match next.as_str() {
                                            "" => None,
                                            NO_PROJECTS => Some(Vec::new()),
                                            id => Some(vec![id.to_owned()]),
                                        };
                                        edit_rule(store, &applies_tool, |r| r.projects = projects);
                                        auto.change();
                                    } }
                            } } }
                    }
                }
                if !limits.is_empty() {
                    section { aria_label: "Limit to",
                        div { class: "sk-section-head", h2 { "Limit to" } }
                        for (restriction, list) in limits {
                            LimitCard { key: "{restriction:?}", store, tool: tool.clone(), restriction, list, disabled, auto }
                        }
                    }
                }
            }
        }
    }
}

/// One limit: a switch between Any and Only these, and the list when on.
#[component]
fn LimitCard(
    store: Store,
    tool: String,
    restriction: Restriction,
    list: Option<Vec<String>>,
    disabled: bool,
    auto: Autosave,
) -> Element {
    let mut text = use_signal(|| list.as_ref().map(|v| v.join("\n")).unwrap_or_default());
    let (label, hint, icon) = limit_words(restriction);
    let on = list.is_some();
    let typed_tool = tool.clone();
    rsx! {
        div { class: "sk-card",
            SkRow { title: label, meta: if on { "Only these" } else { "Any" }, icon,
                end: rsx! {
                    SkSwitch { label: format!("Limit {label}"), value: on, disabled,
                        on_change: move |next: bool| {
                            text.set(String::new());
                            edit_rule(store, &tool, |r| set_restriction(r, restriction, next.then(Vec::new)));
                            auto.change();
                        } }
                } }
            if on {
                Textarea { class: "sk-input mono sk-card-text sk-grow", rows: "2", aria_label: label,
                    placeholder: format!("One per line, like {hint}"), value: text(), disabled,
                    oninput: move |event: FormEvent| {
                        let value = event.value();
                        edit_rule(store, &typed_tool, |r| set_restriction(r, restriction, Some(restriction_lines(&value, restriction))));
                        text.set(value);
                        auto.typed();
                    },
                    onblur: move |_| auto.flush() }
            }
        }
    }
}
