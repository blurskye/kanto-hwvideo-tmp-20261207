//! Tool enablement is distinct from grants; form changes only narrow the actual executor's authority.
use crate::{
    features::{
        dialogs::ConfirmSettingsActionDialog,
        draft::{Activity, Edit},
        run_view, session,
    },
    models::AppState,
    primitives::controls::{Button, Div, Input, Section, Select, Textarea},
};
use dioxus::prelude::*;
use kanto_client::permissions_settings::PermissionsSettingsConnection;
use kanto_contracts::tools::policy::*;
use kanto_frontend_shared::presentation::tool_policy::{
    restriction_list, set_restriction, tool_display, tool_order,
};
mod desktop;
pub(crate) use desktop::CSS as TOOLS_CSS;
/// Parent supplies actual provider/extension/MCP tool names, NEVER grants or arbitrary publisher choices.
#[derive(Clone)]
pub(crate) struct PermissionToolInventory {
    pub source: run_view::Source,
    pub tools: Vec<(String, String)>,
}
#[derive(Clone, Copy)]
pub(crate) struct PermissionToolCatalog(pub Signal<Option<PermissionToolInventory>>);
#[derive(Clone)]
struct Draft {
    source: super::settings_services::RequestOwner,
    activity: Activity,
    view: ToolPolicyView,
    policy: ToolPolicy,
}
impl Draft {
    fn dirty(&self) -> bool {
        self.policy != self.view.policy
    }
}
#[component]
pub(crate) fn PermissionsSettingsPanel(
    app: Signal<AppState>,
    #[props(default = true)] active: bool,
    #[props(default)] on_connect: Option<EventHandler<String>>,
    #[props(default = true)] compact: bool,
) -> Element {
    session::provide();
    let mut draft = use_signal(|| None::<Draft>);
    let mut saved = use_signal(|| None::<ToolPolicyView>);
    let mut error = use_signal(|| None::<String>);
    let pending = use_signal(|| false);
    let mut refresh = use_signal(|| 0u64);
    let mut flight = use_signal(Edit::default);
    let mut loads = use_signal(Edit::default);
    let mut selected = use_signal(String::new);
    let mut editing = use_signal(|| None::<String>);
    let mut permissions_open = use_signal(|| false);
    let mut confirm = use_signal(|| None::<Draft>);
    let identity = use_memo(move || {
        let s = app.read();
        (s.auth.owner_identity(), s.chat_sessions.authority.clone())
    });
    use_effect(use_reactive!(|active| {
        let _ = refresh();
        let _ = identity.read().clone();
        if !active {
            return;
        }
        let source = run_view::capture(app);
        let generation = Edit::default();
        loads.set(generation.clone());
        let source = super::settings_services::RequestOwner::machine(source);
        spawn(async move {
            let r = async {
                source.revalidate().await?;
                if *loads.peek() != generation {
                    return Err(kanto_client::connection::ClientError::StaleContext);
                }
                source.endpoint()?.load_tool_policy().await
            }
            .await;
            if source.revalidate().await.is_err()
                || !source.current()
                || *loads.peek() != generation
            {
                return;
            }
            match r {
                Ok(v) => {
                    if !*pending.peek()
                        && draft
                            .peek()
                            .as_ref()
                            .is_none_or(|d| !d.dirty() && !d.activity.composing)
                    {
                        draft.set(Some(Draft {
                            source,
                            activity: Default::default(),
                            policy: v.policy.clone(),
                            view: v.clone(),
                        }))
                    }
                    saved.set(Some(v));
                    if !*pending.peek() {
                        error.set(None)
                    }
                }
                Err(e) => error.set(Some(e.to_string())),
            }
        });
    }));
    let mut tools = saved
        .read()
        .as_ref()
        .map(|view| {
            view.tools
                .iter()
                .map(|id| (id.clone(), id.clone()))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    if let Some(inventory) = try_consume_context::<PermissionToolCatalog>()
        .and_then(|c| c.0.read().as_ref().filter(|v| v.source.current()).cloned())
    {
        tools.extend(inventory.tools)
    }
    tools.sort_by(|a, b| a.0.cmp(&b.0));
    tools.dedup_by(|a, b| a.0 == b.0);
    let current = draft();
    let mut agent_tools = tools.clone();
    if let Some(d) = &current {
        for rule in &d.policy.rules {
            if !agent_tools.iter().any(|(id, _)| id == &rule.tool) {
                agent_tools.push((rule.tool.clone(), rule.tool.clone()));
            }
        }
    }
    agent_tools.sort_by_key(|(id, _)| tool_order(id));
    let stale = current.as_ref().is_some_and(|d| !d.source.current());
    let busy = pending();
    let blocked = busy || stale;
    let store = Store {
        app,
        draft,
        saved,
        error,
        pending,
        flight,
    };
    if !compact {
        return desktop::page(desktop::Page {
            app,
            store,
            refresh,
            current,
            agent_tools,
            tools,
            stale,
            blocked,
            editing,
            on_connect,
        });
    }
    rsx! {Section {class:"grid gap-7",inert:if active{None}else{Some("")},aria_hidden:(!active).to_string(),
        oncompositionstart:move |_|draft.with_mut(|d|if let Some(d)=d{d.activity.composition(true)}),
        oncompositionend:move |_|draft.with_mut(|d|if let Some(d)=d{d.activity.composition(false)}),
        crate::features::exported_tools::ProviderToolsPanel {app,active,on_connect,compact}
        Section {class:"grid gap-2",aria_label:"Agent tools",
            h2 {class:"flex min-h-7 items-center text-[13px] font-medium text-kanto-muted",
                Button {class:"bg-transparent text-left",aria_label:"About tool permissions",onclick:move |_|permissions_open.set(true),"Agent tools"}
            }
            if let Some(e)=error(){p {role:"alert","{e}"}}
            if stale {p {role:"alert","The machine or session changed. Discard your edits to continue."}}
            if let Some(d)=current {
                if saved().is_some_and(|v|v.revision!=d.view.revision){p {role:"alert","Permissions changed elsewhere. Review the differences or discard your edits."}}
                Div {class:"overflow-hidden rounded-xl border border-kanto-border bg-kanto-panel",
                    for (id, _) in agent_tools.iter().filter(|(id,_)| !external_tool(id)) {
                        PolicyToolRow {key:"{id}",tool:id.clone(),rule:d.policy.rules.iter().find(|r|r.tool==*id).cloned(),disabled:blocked,
                            on_edit:move |id:String|editing.set(Some(id)),
                            on_toggle:move |(id,enabled):(String,bool)|mutate(draft,|d|toggle_rule(&mut d.policy,id,enabled))}
                    }
                }
                Div {class:"settings-external-tools-heading mt-5 flex min-h-7 flex-wrap items-center justify-between gap-2",
                    h2 {class:"text-xs font-medium text-kanto-muted","MCP and extension tools"}
                    Div {class:"flex items-center gap-2",
                        Select {class:"kanto-input",aria_label:"Tool",value:selected(),disabled:blocked,onchange:move |e:FormEvent|selected.set(e.value()),
                            option {value:"","Choose a tool"}
                            for (id,label) in tools.iter().filter(|(id,_)|external_tool(id) && !d.policy.rules.iter().any(|r|r.tool==*id)){option {value:id.clone(),"{label}"}}
                        }
                        Button {class:"kanto-button",disabled:blocked || selected().is_empty() || !tools.iter().any(|(id,_)|id==&selected()) || d.policy.rules.iter().any(|r|r.tool==selected()),onclick:move |_|{
                            let id=selected();if id.is_empty(){return}mutate(draft,|d|d.policy.rules.push(ToolRule::unrestricted(id.clone())));editing.set(Some(id));selected.set(String::new())
                        },if !compact {crate::components::shared::icons::IconPlus {}} else {"+ "} "Add rule"}
                    }
                }
                Div {class:"overflow-hidden rounded-xl border border-kanto-border bg-kanto-panel",
                    for rule in d.policy.rules.iter().filter(|r|external_tool(&r.tool)) {
                        PolicyToolRow {key:"{rule.tool}",tool:rule.tool.clone(),rule:Some(rule.clone()),disabled:blocked,
                            on_edit:move |id:String|editing.set(Some(id)),
                            on_toggle:move |(id,enabled):(String,bool)|mutate(draft,|d|toggle_rule(&mut d.policy,id,enabled))}
                    }
                    if !d.policy.rules.iter().any(|r|external_tool(&r.tool)) {p {class:"p-8 text-center text-xs text-kanto-muted",if tools.iter().any(|(id,_)|external_tool(id)) {"No rules. Tools keep their default permissions."} else {"No MCP servers or extensions with tools."}}}
                }
                if let Some(id)=editing() {
                    RuleEditor {key: "{id}/{d.view.revision}",rule:d.policy.rules.iter().find(|r|r.tool==id).cloned().unwrap_or_else(||ToolRule::unrestricted(id.clone())),disabled:blocked,compact,
                        on_close:move |_|editing.set(None),
                        on_change:move |next:ToolRule|mutate(draft,|d|{if let Some(r)=d.policy.rules.iter_mut().find(|r|r.tool==next.tool){*r=next}else{d.policy.rules.push(next)}}),
                        on_remove:move |id:String|{mutate(draft,|d|d.policy.rules.retain(|r|r.tool!=id));editing.set(None);}}
                }
                if d.dirty() || busy || stale {
                Div {class:"mt-4 flex flex-wrap gap-2",
                    Button {class:"kanto-button",disabled:busy,onclick:move |_|{if pending(){return}flight.set(Default::default());draft.set(None);saved.set(None);error.set(None);refresh+=1},"Discard changes"}
                    Button {class:"kanto-button",disabled:blocked || !d.dirty() || d.activity.composing,onclick:{let d=d.clone();move |_|confirm.set(Some(d.clone()))},"Review & save permissions…"}
                }
                }
                if active && permissions_open() {
                crate::features::dialogs::SettingsDialog {title:"Permissions",desktop:!compact,on_close:move |_|permissions_open.set(false),
                    p {class:"settings-release-help","Enabled does not mean allowed. Rules can only narrow what a tool can do."}
                    p {class:"settings-release-help","File access is limited to the project. Shell commands and MCP servers aren't confined to it."}
                    p {class:"settings-release-help","Inherit keeps the default. Deny blocks."}
                    Button {class:"kanto-button",disabled:stale,onclick:move |_|refresh+=1,"Compare saved policy"}
                }}
            }else if error().is_some(){Button {class:"kanto-button",onclick:move |_|refresh+=1,"Retry"}}
        }
        crate::primitives::motion::Presented { open: confirm().is_some(),
        if let Some(confirmed)=confirm() {
            ConfirmSettingsActionDialog {title:"Save tool permissions?".to_owned(),description:"Applies to your account on the selected machine. Changes apply to new actions.".to_owned(),action:"Save permissions".to_owned(),on_cancel:move |_|confirm.set(None),on_confirm:move |_|{
                let d=confirmed.clone();confirm.set(None);save(store,d);
            }}
        }
        }
    }}
}
/// The signals one save reads and settles.
#[derive(Clone, Copy, PartialEq)]
struct Store {
    app: Signal<AppState>,
    draft: Signal<Option<Draft>>,
    saved: Signal<Option<ToolPolicyView>>,
    error: Signal<Option<String>>,
    pending: Signal<bool>,
    flight: Signal<Edit>,
}
/// Sends `d` once, unless the draft moved on, the source changed or a save is running.
fn save(store: Store, d: Draft) {
    let Store {
        app,
        mut draft,
        mut saved,
        mut error,
        mut pending,
        mut flight,
    } = store;
    if *pending.peek()
        || !d.source.current()
        || !d.dirty()
        || d.activity.composing
        || !draft
            .peek()
            .as_ref()
            .is_some_and(|current| current.activity.accepts(&d.activity.edit))
    {
        return;
    }
    let edit = d.activity.edit.clone();
    let source = d.source.clone();
    let operation = Edit::default();
    flight.set(operation.clone());
    pending.set(true);
    let revision = d.view.revision;
    spawn(async move {
        let unchanged = || {
            *flight.peek() == operation
                && draft
                    .peek()
                    .as_ref()
                    .is_some_and(|d| d.view.revision == revision && d.activity.accepts(&edit))
        };
        if source.revalidate().await.is_err() || !source.current() || !unchanged() {
            // Nothing was sent: release the save for this operation only.
            if *flight.peek() == operation {
                pending.set(false)
            }
            return;
        }
        let r = match source.endpoint() {
            Ok(e) => {
                e.save_tool_policy(SaveToolPolicy {
                    expected_revision: revision,
                    policy: d.policy,
                })
                .await
            }
            Err(e) => Err(e),
        };
        if source.revalidate().await.is_err() || !source.current() || !unchanged() {
            return;
        }
        if super::settings_services::write_settled(&r)
            || matches!(
                &r,
                Err(kanto_client::connection::ClientError::Refused { status: 400, .. })
            )
        {
            pending.set(false)
        };
        match r {
            Ok(v) => {
                draft.set(Some(Draft {
                    source,
                    activity: Default::default(),
                    policy: v.policy.clone(),
                    view: v.clone(),
                }));
                saved.set(Some(v));
                error.set(None)
            }
            Err(e) => crate::features::notice::show(
                app,
                format!("{e} Edits remain. No automatic retry or grant expansion occurred."),
            ),
        }
    });
}
fn mutate(mut draft: Signal<Option<Draft>>, f: impl FnOnce(&mut Draft)) {
    draft.with_mut(|d| {
        if let Some(d) = d {
            if d.source.current() {
                f(d);
                d.activity.edited()
            }
        }
    })
}
fn external_tool(id: &str) -> bool {
    id.starts_with("mcp:") || id.starts_with("extension:")
}
fn tool_presentation(id: &str) -> (&str, &'static str, &'static str) {
    let (label, hint) = match tool_display(id) {
        Some(display) => display,
        None => (id, ""),
    };
    let icon = match id {
        "command_run" => "prompt",
        "file_patch" | "file_write" => "edit",
        "web_search" => "search",
        "web_fetch" | "browser" => "globe",
        "subagent_start" => "users",
        "todo_write" => "checks",
        _ => "extensions",
    };
    (label, hint, icon)
}

fn toggle_rule(policy: &mut ToolPolicy, tool: String, enabled: bool) {
    policy.set_tool_on(&tool, enabled);
}
#[component]
fn PolicyToolRow(
    tool: String,
    rule: Option<ToolRule>,
    disabled: bool,
    on_edit: EventHandler<String>,
    on_toggle: EventHandler<(String, bool)>,
) -> Element {
    let (label, hint, icon) = tool_presentation(&tool);
    let label = label.to_owned();
    let enabled = rule.as_ref().map_or_else(
        || ToolApproval::for_tool(&tool).is_on(),
        |r| r.approval.is_on(),
    );
    let edit = tool.clone();
    let toggle = tool.clone();
    rsx! {
        Div {class:"settings-tool-row flex items-center gap-3 border-b border-kanto-border",
            span {class:"grid size-7 shrink-0 place-items-center rounded-md bg-kanto-raised",crate::features::settings_controls::SettingsMenuIcon {name:icon}}
            Button {class:"min-w-0 flex-1 bg-transparent text-left",disabled,onclick:move |_|on_edit.call(edit.clone()),
                span {class:"block font-medium","{label}"}
                small {class:"text-kanto-muted",
                    span {class:"settings-tool-id","{tool}",if !hint.is_empty(){" · "}}
                    "{hint}"
                }
            }
            Input {class:"settings-tool-switch",r#type:"checkbox",role:"switch",value:tool.clone(),aria_label:format!("Turn {label} on or off"),checked:enabled,disabled,onchange:move |e:FormEvent|on_toggle.call((toggle.clone(),e.checked()))}
        }
    }
}
#[component]
fn RuleEditor(
    rule: ToolRule,
    disabled: bool,
    on_change: EventHandler<ToolRule>,
    on_remove: EventHandler<String>,
    on_close: EventHandler<()>,
    #[props(default = true)] compact: bool,
) -> Element {
    let enabled = rule.clone();
    let rule_edit = rule.clone();
    let removal = rule.tool.clone();
    let value = match rule.approval {
        ToolApproval::Default => "default",
        ToolApproval::Off => "off",
        ToolApproval::AlwaysAllow => "always_allow",
    };
    rsx! {crate::features::dialogs::SettingsDialog {title:tool_presentation(&rule.tool).0.to_owned(),subtitle:if compact {String::new()} else {rule.tool.clone()},desktop:!compact,blocked:disabled,on_close,
        Section {class:if compact {"grid gap-2 border-b border-kanto-border py-3"} else {"settings-rule-form grid gap-2"},
        Div {class:"flex flex-wrap gap-3",label {Input {class:"settings-tool-switch",r#type:"checkbox",role:"switch",checked:rule.approval.is_on(),disabled,onchange:move |e:FormEvent|{let mut r=enabled.clone();r.set_on(e.checked());on_change.call(r)}},"Enabled"}}
        label { "When it asks",
            Select { class: "kanto-input", value, disabled,
                onchange: move |e: FormEvent| {
                    let mut r = rule_edit.clone();
                    r.set_approval(match e.value().as_str() { "off" => ToolApproval::Off, "always_allow" => ToolApproval::AlwaysAllow, _ => ToolApproval::Default });
                    on_change.call(r);
                },
                option { value: "default", "{kanto_frontend_shared::presentation::tool_policy::rule_label(ToolApproval::Default)}" }
                option { value: "always_allow", "{kanto_frontend_shared::presentation::tool_policy::rule_label(ToolApproval::AlwaysAllow)}" }
                option { value: "off", "{kanto_frontend_shared::presentation::tool_policy::rule_label(ToolApproval::Off)}" }
            }
        }
        if !compact { h3 {class:"settings-rule-limit-heading","Limit to"} }
        Div {class:if compact {"contents"} else {"settings-card"},
        for restriction in Restriction::ALL.into_iter().filter(|restriction| *restriction != Restriction::Projects) {
            RuleTargets { key: "{rule.tool}/{restriction:?}", rule: rule.clone(), restriction, name: kanto_frontend_shared::presentation::tool_policy::restriction_label(restriction), disabled, on_change, compact }
        }
        }
        if !compact { p {class:"settings-release-help","One per line. Empty blocks everything."} }
        Div {class:if compact {"flex justify-between gap-2"} else {"settings-modal-actions"},
            Button {class:if compact {"kanto-button"} else {"kanto-button settings-danger"},disabled,onclick:move |_|on_remove.call(removal.clone()),if external_tool(&rule.tool){"Remove rule"}else{"Reset to default"}}
            if !compact { span {class:"settings-modal-grow"} }
            Button {class:if compact {"kanto-button"} else {"kanto-button settings-primary"},disabled,onclick:move |_|on_close.call(()),"Done"}
        }
    }}}
}
#[component]
fn RuleTargets(
    rule: ToolRule,
    restriction: Restriction,
    name: &'static str,
    disabled: bool,
    compact: bool,
    on_change: EventHandler<ToolRule>,
) -> Element {
    let list = restriction_list(&rule, restriction);
    let restricted = list.is_some();
    let mut text = use_signal(|| list.map(|v| v.join("\n")).unwrap_or_default());
    let toggled = rule.clone();
    let edited = rule;
    let toggle = move |event: FormEvent| {
        let mut rule = toggled.clone();
        text.set(String::new());
        set_restriction(&mut rule, restriction, event.checked().then(Vec::new));
        on_change.call(rule);
    };
    let input = move |event: FormEvent| {
        let mut rule = edited.clone();
        let value = event.value();
        set_restriction(
            &mut rule,
            restriction,
            Some(restriction_lines(&value, restriction)),
        );
        text.set(value);
        on_change.call(rule);
    };
    rsx! {
        Div { class: if compact { "grid gap-1" } else { "sk-field" },
            label {
                Input { class: "settings-tool-switch", r#type: "checkbox", role: "switch",
                    checked: restricted, disabled, onchange: toggle }
                "Restrict {name}"
            }
            if restricted {
                Textarea { class: if compact { "kanto-input min-h-16" } else { "sk-input mono" },
                    rows: "3", aria_label: name, value: text(), disabled, oninput: input }
                p { class: "text-xs text-kanto-muted", "One per line. Empty blocks everything." }
            }
        }
    }
}

fn restriction_lines(text: &str, restriction: Restriction) -> Vec<String> {
    text.lines()
        .filter(|line| {
            if matches!(restriction, Restriction::Paths | Restriction::Programs) {
                !line.is_empty()
            } else {
                !line.trim().is_empty()
            }
        })
        .map(|line| {
            // Surrounding whitespace is never part of a hostname. Paths and
            // executable names, on the other hand, are matched byte for byte.
            if restriction == Restriction::Hosts {
                line.trim().to_owned()
            } else {
                line.to_owned()
            }
        })
        .collect()
}
#[cfg(all(test, target_os = "linux", not(target_arch = "wasm32")))]
mod paired_tests;
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn runtime_tool_names_have_the_designed_order_and_labels() {
        for (index, (id, label)) in [
            ("command_run", "Run commands"),
            ("file_patch", "Edit files"),
            ("web_fetch", "Read web pages"),
            ("browser", "Browser"),
            ("subagent_start", "Subagents"),
            ("todo_write", "Todo list"),
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(tool_order(id), index as u8);
            assert_eq!(tool_presentation(id).0, label);
        }
        assert_eq!(tool_order("file_read"), 6);
    }
    #[test]
    fn switching_a_tool_preserves_grants_approval_and_limits() {
        let mut rule = ToolRule::unrestricted("command_run".into());
        rule.set_approval(ToolApproval::AlwaysAllow);
        rule.paths = Some(vec![]);
        let mut policy = ToolPolicy {
            internet: true,
            rules: vec![rule.clone()],
        };
        toggle_rule(&mut policy, rule.tool.clone(), false);
        assert!(!policy.rules[0].approval.is_on());
        toggle_rule(&mut policy, rule.tool.clone(), true);
        assert_eq!(policy.rules, vec![rule]);
    }
    #[test]
    fn enabling_default_does_not_add_a_grant_and_disabling_only_narrows_it() {
        let mut policy = ToolPolicy::default();
        toggle_rule(&mut policy, "command_run".into(), true);
        assert!(policy.rules.is_empty());
        toggle_rule(&mut policy, "command_run".into(), false);
        assert_eq!(policy.rules.len(), 1);
        assert!(!policy.rules[0].approval.is_on());
        assert_eq!(policy.rules[0].approval, ToolApproval::Off);
    }
    #[test]
    fn empty_constraint_is_deny_not_unrestricted() {
        let mut r = ToolRule {
            tool: "file_read".into(),
            approval: ToolApproval::Off,
            previous_approval: None,
            projects: None,
            paths: None,
            programs: None,
            hosts: None,
        };
        set_restriction(
            &mut r,
            Restriction::Paths,
            Some(restriction_lines("\n\n", Restriction::Paths)),
        );
        assert_eq!(r.paths, Some(vec![]));
        assert_eq!(r.approval, ToolApproval::Off);
        set_restriction(&mut r, Restriction::Paths, None);
        assert!(r.paths.is_none());
        assert_eq!(
            restriction_lines("src\n\nlib\n", Restriction::Paths),
            ["src", "lib"]
        );
        assert_eq!(
            restriction_lines(" src \n\n \nlib \n", Restriction::Paths),
            [" src ", " ", "lib "]
        );
        assert_eq!(
            restriction_lines(" /bin/my program \n\t\n", Restriction::Programs),
            [" /bin/my program ", "\t"]
        );
        assert_eq!(
            restriction_lines(" example.com \n \n", Restriction::Hosts),
            ["example.com"]
        );
    }
}
