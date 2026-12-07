//! Wide MCP servers section under Extensions: rows open the server, its tools
//! and grants; the card ends in "Add server" (a new server or a JSON import).
use super::*;
use crate::components::shared::dropdown::{Dropdown, DropdownOption};
use crate::features::settings::kit::{
    MenuButton, MenuItem, SkCard, SkRow, SkSection, SkSeg, SkSwitch,
};
use crate::features::settings_controls::SettingsModal;

pub(super) struct Page {
    pub app: Signal<AppState>,
    pub active: bool,
    pub page: Signal<Option<McpPage>>,
    pub refs: Signal<Vec<SecretView>>,
    pub partial: Signal<bool>,
    pub draft: Signal<Option<Draft>>,
    pub editor_open: Signal<bool>,
    pub grants: Signal<Option<Grants>>,
    pub search: Signal<String>,
    pub error: Signal<Option<String>>,
    pub pending: Signal<bool>,
    pub refresh: Signal<u64>,
    pub loads: Signal<Edit>,
    pub flight: Signal<Edit>,
    pub action: Signal<Option<(run_view::Source, Action)>>,
    pub discovery_status: Option<DiscoveryStatus>,
    pub blocked: bool,
    pub retained: bool,
    pub stale: bool,
    pub save: EventHandler<()>,
    pub save_grants: EventHandler<()>,
    pub set_approval: EventHandler<(String, ToolApproval)>,
    pub policy: Option<ToolPolicyView>,
    pub operations: Element,
    /// A new server (`false`) or a JSON import (`true`).
    pub add: EventHandler<bool>,
    /// A row's switch: the server and whether it is now on.
    pub set_enabled: EventHandler<(McpServerView, bool)>,
}

/// A tool's id as words: `mcp:notes:search_notes` → "Search notes".
pub(crate) fn tool_label(id: &str) -> String {
    let last = id.rsplit(':').next().unwrap_or(id);
    let mut words = String::new();
    let mut previous_lower = false;
    for c in last.chars() {
        if c == '_' || c == '-' {
            words.push(' ');
            previous_lower = false;
            continue;
        }
        if c.is_uppercase() && previous_lower {
            words.push(' ');
        }
        previous_lower = c.is_lowercase();
        words.push(c);
    }
    let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = words.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => "Tool".into(),
    }
}

/// Where a server runs, as its row shows it; empty when it has neither.
pub(super) fn location(definition: &McpDefinition) -> String {
    match &definition.transport {
        McpTransport::StreamableHttp { endpoint, .. } => endpoint.trim().to_owned(),
        McpTransport::Stdio {
            executable,
            arguments,
            ..
        } if !executable.trim().is_empty() => join_command(executable, arguments),
        McpTransport::Stdio { .. } => String::new(),
    }
}

pub(super) fn row_meta(view: &McpServerView) -> String {
    if view.discovery == DiscoveryState::Confirmed {
        return format!(
            "{} of {} tools on",
            view.allowed_tools.len(),
            view.tools.len()
        );
    }
    let at = location(&view.definition);
    if at.is_empty() {
        "Needs a command".into()
    } else {
        at
    }
}

pub(super) fn page(page: Page) -> Element {
    let Page {
        app,
        active,
        page,
        refs,
        partial,
        mut draft,
        mut editor_open,
        mut grants,
        mut search,
        error,
        mut pending,
        mut refresh,
        loads,
        mut flight,
        action,
        discovery_status,
        blocked,
        retained,
        stale,
        save,
        save_grants,
        set_approval,
        policy,
        operations,
        add,
        set_enabled,
    } = page;
    let busy = pending();
    let query = search().to_lowercase();
    let listed = page();
    let open_definition = editor_open().then(|| draft()).flatten();
    let open_grants = (editor_open() && open_definition.is_none())
        .then(|| grants())
        .flatten();
    let close_definition = move |_| {
        if *pending.peek() && draft.peek().as_ref().is_some_and(|d| d.source.current()) {
            return;
        }
        flight.set(Default::default());
        pending.set(false);
        draft.set(None);
        editor_open.set(false);
        refresh += 1;
    };
    let close_grants = move |_| {
        if *pending.peek() && grants.peek().as_ref().is_some_and(|g| g.source.current()) {
            return;
        }
        flight.set(Default::default());
        pending.set(false);
        grants.set(None);
        editor_open.set(false);
        refresh += 1;
    };
    rsx! {
           section { class: "sk-page mcp-page", inert: (!active).then_some(""),
               SkSection { title: "MCP servers",
                   if listed.as_ref().is_some_and(|p| p.items.len() > 4) || !query.is_empty() {
                       Input { class: "sk-input sk-list-search", r#type: "search", aria_label: "Search configured MCP servers", placeholder: "Search servers",
                           value: search(), oninput: move |e: FormEvent| search.set(e.value()) }
                   }
                   if let Some(listed) = listed.clone() {
                       SkCard {
                           for v in listed.items.iter().cloned().filter(|v| format!("{} {}", v.definition.label, v.reference.id).to_lowercase().contains(&query)) {
                               SkRow { key: "{v.reference.id}", title: v.definition.label.clone(), icon: "plug", meta: row_meta(&v),
                                   onclick: (!blocked && !retained).then(|| { let v = v.clone(); EventHandler::new(move |()| {
                                       editor_open.set(true);
                                       grants.set(Some(Grants { source: run_view::capture(app), activity: Default::default(), enabled: v.enabled, tools: v.allowed_tools.clone(), view: v.clone() }));
                                   }) }),
                                   end: rsx! {
                                       if location(&v.definition).is_empty() { span { class: "sk-chip warn", "Needs a command" } }
                                       else { SkSwitch { label: format!("Use {}", v.definition.label), value: v.enabled, disabled: blocked || retained,
                                           on_change: { let v = v.clone(); move |on: bool| set_enabled.call((v.clone(), on)) } } }
                                   },
                               }
                           }
                           if listed.items.is_empty() { p { class: "sk-empty-line", "No servers yet" } }
                           MenuButton { label: "Add server", row: true, disabled: blocked || retained, pick_moves_focus: true,
                               items: vec![MenuItem::new("server", "New server").icon("plug"), MenuItem::new("json", "Import JSON…").icon("download")],
                               on_pick: move |value: String| add.call(value == "json") }
                       }
                       if let Some(after) = listed.next_after {
                           Button { r#type: "button", class: "sk-btn ghost sk-more", disabled: busy,
                               onclick: move |_| {
                                   let source = run_view::capture(app);
                                   let after = after.clone();
                                   let generation = loads.peek().clone();
                                   let mut page = page;
                                   spawn(async move {
                                       let r = match source.endpoint() { Ok(e) => e.list_mcp_settings(Some(after)).await, Err(e) => Err(e) };
                                       if !source.current() || *loads.peek() != generation { return; }
                                       match r {
                                           Ok(next) => page.with_mut(|p| if let Some(p) = p {
                                               for row in next.items { if !p.items.iter().any(|v| v.reference.id == row.reference.id) { p.items.push(row) } }
                                               p.next_after = next.next_after
                                           }),
                                           Err(e) => crate::features::notice::show(app, e.to_string()),
                                       }
                                   });
                               },
                               "Show more"
                           }
                       }
                   } else if error().is_none() {
                       crate::components::shared::loading::Loading { label: "Loading" }
                   }
                   if stale {
                       div { class: "sk-toolbar sk-more",
                           p { role: "alert", class: "sk-alert", "The machine changed. Discard your edits to continue." }
                           Button { r#type: "button", class: "sk-btn", onclick: move |_| { flight.set(Default::default()); pending.set(false); draft.set(None); grants.set(None); editor_open.set(false); refresh += 1; }, "Reload" }
                       }
                   } else if let Some(message) = error().filter(|_| open_definition.is_none() && open_grants.is_none()) {
                       div { class: "sk-toolbar sk-more",
                           p { role: "alert", class: "sk-alert", "{message}" }
                           Button { r#type: "button", class: "sk-btn", disabled: busy, onclick: move |_| refresh += 1, "Retry" }
                       }
                   }
               }
           }
           if let Some(d) = open_definition {
               DefinitionModal { key: "{d.definition.id}", app, draft, refs, partial, blocked, busy, stale,
                   on_cancel: close_definition, on_save: move |_| save.call(()) }
           }
           if let Some(g) = open_grants {
               {grants_modal(app, g, draft, grants, action, blocked,
    busy && !stale, close_grants, save_grants, set_approval, policy.as_ref(), discovery_status.as_ref())}
           }
           {operations}
       }
}

/// Add, edit or import a server. Starts off; nothing is allowed until its tools are.
#[component]
fn DefinitionModal(
    app: Signal<AppState>,
    draft: Signal<Option<Draft>>,
    refs: Signal<Vec<SecretView>>,
    partial: Signal<bool>,
    blocked: bool,
    busy: bool,
    stale: bool,
    on_cancel: EventHandler<()>,
    on_save: EventHandler<()>,
) -> Element {
    let Some(d) = draft() else {
        return rsx! {};
    };
    let title = if d.expected.is_some() {
        "Edit definition"
    } else if d.json.is_some() {
        "Import JSON"
    } else {
        "Add server"
    };
    let local = matches!(d.definition.transport, McpTransport::Stdio { .. });
    let mut projects = vec![DropdownOption {
        value: String::new(),
        label: "Any project".into(),
    }];
    projects.extend(
        app.read()
            .projects
            .registered
            .iter()
            .map(|p| DropdownOption {
                value: p.id.clone(),
                label: p.label.clone(),
            }),
    );
    rsx! {
        SettingsModal { title, open: true, large: d.json.is_some(), close_disabled: busy && !stale, on_close: move |_| on_cancel.call(()),
            footer: rsx! {
                span { class: "settings-modal-grow" }
                Button { r#type: "button", class: "sk-btn", disabled: busy && !stale, onclick: move |_| on_cancel.call(()), "Cancel" }
                Button { r#type: "button", class: "sk-btn primary", disabled: blocked || d.activity.composing, onclick: move |_| on_save.call(()),
                    if d.expected.is_some() { "Save" } else { "Add" } }
            },
            div { class: "sk-form",
                if let Some(json) = d.json.clone() {
                    label { class: "sk-field", span { "JSON" }
                        Textarea { class: "sk-input mono", rows: "10", value: json, disabled: blocked,
                            oninput: move |e: FormEvent| edit(draft, |d| d.json = Some(e.value())) }
                    }
                } else {
                    label { class: "sk-field", span { "Name" }
                        Input { class: "sk-input", value: d.definition.label.clone(), disabled: blocked,
                            oninput: move |e: FormEvent| edit(draft, |d| d.definition.label = e.value()) }
                    }
                    div { class: "sk-field", span { "Runs" }
                        SkSeg { label: "Where it runs", labels: vec!["Remote", "Local command"], selected: Some(usize::from(local)), disabled: blocked,
                            on_change: move |index: usize| edit(draft, |d| d.set_local(index == 1)) }
                    }
                    if let McpTransport::Stdio { executable, arguments, project_id, .. } = d.definition.transport.clone() {
                        label { class: "sk-field", span { "Command" }
                            Input { class: "sk-input mono", placeholder: "npx -y @modelcontextprotocol/server-filesystem ~/docs",
                                value: d.command.clone().unwrap_or_else(|| {
                                    if executable.is_empty() && arguments.is_empty() {
                                        String::new()
                                    } else {
                                        join_command(&executable, &arguments)
                                    }
                                }), disabled: blocked,
                                oninput: move |e: FormEvent| edit(draft, |d| d.command = Some(e.value())) }
                        }
                        div { class: "sk-field", span { "Project scope" }
                            div { inert: blocked.then_some(""),
                                Dropdown { value: project_id, options: projects, aria_label: "Project scope",
                                    on_change: move |next: String| edit(draft, |d| if let McpTransport::Stdio { project_id, .. } = &mut d.definition.transport { *project_id = next.clone() }) }
                            }
                            small { "Choosing a project limits use to that project and excludes isolated checkouts. Tool discovery runs in the project's folder." }
                        }
                        EnvironmentEditor { draft, value: d.environment.clone(), blocked }
                    }
                    if let McpTransport::StreamableHttp { endpoint, bearer } = d.definition.transport.clone() {
                        label { class: "sk-field", span { "Address" }
                            Input { class: "sk-input mono", placeholder: "https://example.com/mcp", value: endpoint, disabled: blocked,
                                oninput: move |e: FormEvent| edit(draft, |d| if let McpTransport::StreamableHttp { endpoint, .. } = &mut d.definition.transport { *endpoint = e.value() }) }
                        }
                        div { class: "sk-field", span { "Sign-in" }
                            div { inert: blocked.then_some(""),
                                Dropdown { value: bearer.as_ref().map(|r| format!("{}:{}", r.id, r.revision)).unwrap_or_default(),
                                    options: sign_in_options(&refs(), &d.definition.id, bearer.as_ref()), aria_label: "Sign-in",
                                    on_change: move |next: String| edit(draft, |d| if let McpTransport::StreamableHttp { bearer, .. } = &mut d.definition.transport {
                                        *bearer = next.rsplit_once(':').and_then(|(id, rev)| rev.parse().ok().map(|revision| SecretRef { id: id.into(), revision }))
                                    }) }
                            }
                            if partial() { small { "Only the first 100 secrets are listed. Secrets shows the rest." } }
                        }
                    }
                }
            }

        }
    }
}

fn sign_in_options(
    refs: &[SecretView],
    server: &str,
    saved: Option<&SecretRef>,
) -> Vec<DropdownOption> {
    let usable = eligible(refs, server);
    let mut options = vec![DropdownOption {
        value: String::new(),
        label: "None".into(),
    }];
    if let Some(r) = saved.filter(|r| !usable.iter().any(|v| &v.reference == *r)) {
        options.push(DropdownOption {
            value: format!("{}:{}", r.id, r.revision),
            label: "Saved secret (unavailable)".into(),
        });
    }
    options.extend(usable.into_iter().map(|secret| DropdownOption {
        value: format!("{}:{}", secret.reference.id, secret.reference.revision),
        label: secret.definition.name,
    }));
    options
}

/// The choice for one MCP tool: off until turned on; On follows the chat's
/// access level; Always allow never asks.
pub(super) fn approval_options() -> Vec<DropdownOption> {
    [
        ToolApproval::Off,
        ToolApproval::Default,
        ToolApproval::AlwaysAllow,
    ]
    .into_iter()
    .map(|approval| DropdownOption {
        value: approval_key(approval).into(),
        label: approval_label(approval).into(),
    })
    .collect()
}

pub(super) fn approval_label(approval: ToolApproval) -> &'static str {
    match approval {
        ToolApproval::Off => "Off",
        ToolApproval::Default => "On",
        ToolApproval::AlwaysAllow => "Always allow",
    }
}

pub(super) fn approval_key(approval: ToolApproval) -> &'static str {
    match approval {
        ToolApproval::Off => "off",
        ToolApproval::Default => "default",
        ToolApproval::AlwaysAllow => "always_allow",
    }
}

pub(super) fn parse_approval(key: &str) -> Option<ToolApproval> {
    [
        ToolApproval::Off,
        ToolApproval::Default,
        ToolApproval::AlwaysAllow,
    ]
    .into_iter()
    .find(|approval| approval_key(*approval) == key)
}

/// One server: turn it on, find its tools, pick what each may do. Each change saves at once.
#[allow(clippy::too_many_arguments)]
fn grants_modal(
    app: Signal<AppState>,
    g: Grants,
    mut draft: Signal<Option<Draft>>,
    mut grants: Signal<Option<Grants>>,
    mut action: Signal<Option<(run_view::Source, Action)>>,
    blocked: bool,
    // Busy saving, and the view is still current.
    cancel_locked: bool,
    on_close: impl FnMut(()) + Clone + 'static,
    save_grants: EventHandler<()>,
    set_approval: EventHandler<(String, ToolApproval)>,
    policy: Option<&ToolPolicyView>,
    discovery_status: Option<&DiscoveryStatus>,
) -> Element {
    let dirty = g.dirty();
    let at = location(&g.view.definition);
    let runnable = !at.is_empty();
    let subtitle = if runnable {
        at
    } else {
        "Needs a command".into()
    };
    let found = if g.view.discovery == DiscoveryState::Confirmed {
        format!("{} found", g.view.tools.len())
    } else {
        "Not checked yet".into()
    };
    let confirmed = g.view.discovery == DiscoveryState::Confirmed;
    let reference = g.view.reference.clone();
    let removal = g.view.reference.clone();
    let server = g.view.reference.clone();
    let view = g.view.clone();
    let mut close = on_close.clone();
    let mut cancel = on_close;
    rsx! {
        SettingsModal { title: g.view.definition.label.clone(), subtitle, open: true, close_disabled: cancel_locked, on_close: move |_| close(()),
            head_end: rsx! {
                SkSwitch { label: "On", value: g.enabled, disabled: blocked || !runnable,
                    on_change: move |on: bool| {
                        grants.with_mut(|g| if let Some(g) = g { g.enabled = on; g.activity.edited() });
                        save_grants.call(());
                    } }
            },
            footer: rsx! {
                Button { r#type: "button", class: "sk-btn danger", disabled: blocked || dirty,
                    onclick: move |_| action.set(Some((run_view::capture(app), Action::Remove(removal.clone())))), "Remove" }
                span { class: "settings-modal-grow" }
                Button { r#type: "button", class: "sk-btn", disabled: blocked || dirty || draft.peek().is_some(),
                    onclick: move |_| {
                        draft.set(Some(Draft::from_server(run_view::capture(app), &view)));
                    },
                    "Edit definition" }
                Button { r#type: "button", class: "sk-btn", disabled: cancel_locked, onclick: move |_| cancel(()), "Close" }
            },
            div { class: "sk-form mcp-tools",
                SkCard {
                    SkRow { title: "Tools", meta: found,
                        end: rsx! {
                            Button { r#type: "button", class: "sk-btn",
                                disabled: blocked || dirty || !g.view.enabled || !runnable || g.view.discovery == DiscoveryState::Pending,
                                onclick: move |_| action.set(Some((run_view::capture(app), Action::Discover(reference.clone(), crate::features::secrets::new_id())))),
                                "Find tools" }
                        } }
                }
                if let Some(status) = discovery_status {
                    {status.render()}
                }
                if !g.view.tools.is_empty() {
                    SkCard {
                        for tool in g.view.tools.clone() {
                            SkRow { key: "{tool.name}", title: tool_label(&tool.name), icon: "wrench", meta: tool.description.clone(),
                                end: rsx! {
                                    Dropdown { value: approval_key(policy.map_or(ToolApproval::Off, |p| p.policy.approval(&server.tool_policy_key(&tool.name)))).to_owned(),
                                        options: approval_options(), aria_label: tool_label(&tool.name),
                                        disabled: blocked || dirty || !confirmed || policy.is_none(),
                                        on_change: { let name = tool.name.clone(); move |next: String| if let Some(approval) = parse_approval(&next) {
                                            set_approval.call((name.clone(), approval));
                                        } } }
                                } }
                        }
                    }
                }
            }

        }
    }
}
