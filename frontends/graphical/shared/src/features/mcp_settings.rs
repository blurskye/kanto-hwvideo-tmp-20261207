//! MCP settings owns retained drafts and explicitly authorized discovery. No automatic installs or grants.
use crate::{
    features::{
        dialogs::ConfirmSettingsActionDialog,
        draft::{Activity, Edit},
        hooks::{join_command, split_command},
        run_view, session,
    },
    models::AppState,
    primitives::controls::{Button, Div, Input, Section, Select, Textarea},
};
use dioxus::prelude::*;
use kanto_client::{
    mcp_settings::McpSettingsConnection, permissions_settings::PermissionsSettingsConnection,
    secrets::SecretsConnection,
};
use kanto_contracts::{
    mcp_settings::*,
    secrets::*,
    tools::policy::{SaveToolPolicy, ToolApproval, ToolPolicyView, ToolRule},
};
mod desktop;
pub(crate) use desktop::tool_label;
/// Plain help text. RSX text is a format string, so these braces must not appear inline.
const ENVIRONMENT_EXAMPLE: &str = r#"Example: [{"name":"API_KEY","secret":{"id":"my-key","revision":1}}]. Use saved secret references, not their values."#;
#[derive(Clone)]
struct Draft {
    source: run_view::Source,
    activity: Activity,
    expected: Option<i64>,
    definition: McpDefinition,
    json: Option<String>,
    // Only the wide editor accepts an unparsed command line.
    command: Option<String>,
    environment: String,
}
impl Draft {
    fn from_server(source: run_view::Source, view: &McpServerView) -> Self {
        let environment = match &view.definition.transport {
            McpTransport::Stdio { environment, .. } => {
                serde_json::to_string_pretty(environment).unwrap_or_else(|_| "[]".into())
            }
            McpTransport::StreamableHttp { .. } => "[]".into(),
        };
        Self {
            source,
            activity: Activity::default(),
            expected: Some(view.reference.revision),
            definition: view.definition.clone(),
            json: None,
            command: None,
            environment,
        }
    }

    fn set_local(&mut self, local: bool) {
        if local == matches!(self.definition.transport, McpTransport::Stdio { .. }) {
            return;
        }
        self.command = None;
        self.environment = "[]".into();
        self.definition.transport = if local {
            McpTransport::Stdio {
                executable: String::new(),
                arguments: vec![],
                project_id: String::new(),
                environment: vec![],
            }
        } else {
            McpTransport::StreamableHttp {
                endpoint: String::new(),
                bearer: None,
            }
        };
    }

    /// What Save sends: a pasted MCP config is imported (its environment
    /// values become secrets); anything else saves one definition.
    fn request(&self) -> Result<Saving, String> {
        if let Some(json) = &self.json {
            if json.trim().is_empty() {
                return Err("Paste an MCP config.".into());
            }
            return Ok(Saving::Import(ImportMcpServers {
                json: SecretInput::new(json.clone()),
                project_id: None,
            }));
        }
        let mut definition = self.definition.clone();
        if let McpTransport::Stdio {
            executable,
            arguments,
            environment,
            ..
        } = &mut definition.transport
        {
            if let Some(command) = &self.command {
                let mut words = split_command(command)?.into_iter();
                *executable = words.next().unwrap_or_default();
                *arguments = words.collect();
            }
            *environment = serde_json::from_str(&self.environment).map_err(|_| {
                "Environment must be a JSON array of secret names, not values.".to_owned()
            })?;
        }
        Ok(Saving::Definition(SaveMcpServer {
            expected_revision: self.expected,
            definition,
        }))
    }
}
enum Saving {
    Definition(SaveMcpServer),
    Import(ImportMcpServers),
}
#[derive(Clone)]
struct Grants {
    source: run_view::Source,
    activity: Activity,
    view: McpServerView,
    enabled: bool,
    tools: Vec<String>,
}
impl Grants {
    fn dirty(&self) -> bool {
        self.enabled != self.view.enabled || self.tools != self.view.allowed_tools
    }
}
#[derive(Clone)]
enum Action {
    Remove(McpRef),
    Discover(McpRef, String),
}
#[component]
pub(crate) fn McpSettingsPanel(
    app: Signal<AppState>,
    #[props(default = true)] active: bool,
    #[props(default = true)] compact: bool,
) -> Element {
    session::provide();
    let mut page = use_signal(|| None::<McpPage>);
    let mut refs = use_signal(Vec::<SecretView>::new);
    let mut partial = use_signal(|| false);
    let mut draft = use_signal(|| None::<Draft>);
    let mut editor_open = use_signal(|| false);
    let mut grants = use_signal(|| None::<Grants>);
    let mut search = use_signal(String::new);
    let mut error = use_signal(|| None::<String>);
    let notices = crate::features::notice::use_notices();
    let mut pending = use_signal(|| false);
    let mut refresh = use_signal(|| 0u64);
    let mut loads = use_signal(Edit::default);
    let mut flight = use_signal(Edit::default);
    let mut metadata_source = use_signal(|| None::<run_view::Source>);
    let mut action = use_signal(|| None::<(run_view::Source, Action)>);
    let mut last_discovery = use_signal(|| None::<(run_view::Source, DiscoverMcpTools)>);
    let mut discovery_receipt = use_signal(|| None::<McpDiscoveryView>);
    // Each tool's Off / On / Always allow is its rule in the tool policy.
    let mut policy = use_signal(|| None::<ToolPolicyView>);
    let identity = use_memo(move || {
        let s = app.read();
        (
            s.auth.binding.clone(),
            s.auth.selection_epoch.clone(),
            s.runtime.selection_epoch.clone(),
            s.projects.selected_id.clone(),
        )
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
        refs.set(vec![]);
        policy.set(None);
        spawn(async move {
            let r = match source.endpoint() {
                Ok(e) => e.load_tool_policy().await,
                Err(e) => Err(e),
            };
            if !source.current() || *loads.peek() != generation {
                return;
            }
            // Without the policy the tool pickers stay disabled; the list still loads.
            policy.set(r.ok());
            let r = match source.endpoint() {
                Ok(e) => e.list_mcp_settings(None).await,
                Err(e) => Err(e),
            };
            if !source.current() || *loads.peek() != generation {
                return;
            }
            match r {
                Ok(v) => {
                    metadata_source.set(Some(source.clone()));
                    page.set(Some(v));
                    error.set(None)
                }
                Err(e) => {
                    page.set(None);
                    error.set(Some(e.to_string()))
                }
            }
            let r = match source.endpoint() {
                Ok(e) => e.list_secrets(None, None).await,
                Err(e) => Err(e),
            };
            if !source.current() || *loads.peek() != generation {
                return;
            }
            match r {
                Ok(v) => {
                    partial.set(v.next_after.is_some());
                    refs.set(v.items)
                }
                Err(e) => {
                    refs.set(vec![]);
                    error.set(Some(format!("Couldn't load secrets: {e}")))
                }
            }
        });
    }));
    let stale = draft.read().as_ref().is_some_and(|d| !d.source.current())
        || grants.read().as_ref().is_some_and(|g| !g.source.current());
    let busy = pending();
    let metadata_stale = metadata_source
        .read()
        .as_ref()
        .is_some_and(|s| !s.current());
    let blocked = busy || stale || metadata_stale;
    let retained = draft.read().is_some() || grants.read().as_ref().is_some_and(|g| g.dirty());
    let mut add = move |import: bool, local: bool| {
        if pending() || retained {
            return;
        }
        editor_open.set(true);
        let definition = McpDefinition {
            id: format!("mcp-{}", crate::features::secrets::new_id()),
            label: String::new(),
            transport: if local {
                McpTransport::Stdio {
                    executable: String::new(),
                    arguments: vec![],
                    project_id: String::new(),
                    environment: vec![],
                }
            } else {
                McpTransport::StreamableHttp {
                    endpoint: String::new(),
                    bearer: None,
                }
            },
        };
        draft.set(Some(Draft {
            source: run_view::capture(app),
            activity: Default::default(),
            expected: None,
            json: import.then(String::new),
            definition,
            command: None,
            environment: "[]".into(),
        }));
    };
    let mut save = move |_: ()| {
        let Some(d) = draft.peek().clone() else {
            return;
        };
        if pending() || !d.source.current() || d.activity.composing {
            return;
        }
        let request = match d.request() {
            Ok(r) => r,
            Err(e) => {
                notices.show(e);
                return;
            }
        };
        let source = d.source.clone();
        let edit = d.activity.edit.clone();
        let operation = Edit::default();
        flight.set(operation.clone());
        pending.set(true);
        spawn(async move {
            let import = matches!(request, Saving::Import(_));
            let result = match source.endpoint() {
                Ok(e) => match request {
                    Saving::Definition(request) => e.save_mcp_settings(request).await.map(|_| ()),
                    Saving::Import(request) => e.import_mcp_settings(request).await.map(|_| ()),
                },
                Err(e) => Err(e),
            };
            if !source.current()
                || *flight.peek() != operation
                || !draft
                    .peek()
                    .as_ref()
                    .is_some_and(|d| d.activity.accepts(&edit))
            {
                return;
            }
            pending.set(false);
            match result {
                Ok(()) => {
                    draft.set(None);
                    grants.set(None);
                    editor_open.set(false);
                    refresh += 1;
                    error.set(None)
                }
                Err(_) if import => notices.show("Couldn't import these servers."),
                Err(e) => notices.show(format!("{e} Couldn't confirm the change. Your edits were kept; refresh before continuing.")),
            }
        });
    };
    let mut save_grants = move |_: ()| {
        let Some(g) = grants.peek().clone() else {
            return;
        };
        if pending() || !g.source.current() || !g.dirty() || g.activity.composing {
            return;
        }
        let source = g.source.clone();
        let edit = g.activity.edit.clone();
        let operation = Edit::default();
        flight.set(operation.clone());
        pending.set(true);
        spawn(async move {
            let result = match source.endpoint() {
                Ok(e) => {
                    e.configure_mcp_settings(ConfigureMcpServer {
                        reference: g.view.reference,
                        policy_revision: g.view.policy_revision,
                        expected_discovery: None,
                        enabled: g.enabled,
                        allowed_tools: g.tools,
                    })
                    .await
                }
                Err(e) => Err(e),
            };
            if !source.current()
                || *flight.peek() != operation
                || !grants
                    .peek()
                    .as_ref()
                    .is_some_and(|g| g.activity.accepts(&edit))
            {
                return;
            }
            pending.set(false);
            match result {
                Ok(v) => {
                    grants.set(Some(Grants {
                        source,
                        activity: Default::default(),
                        enabled: v.enabled,
                        tools: v.allowed_tools.clone(),
                        view: v,
                    }));
                    refresh += 1;
                    error.set(None)
                }
                Err(e) => notices.show(e.to_string()),
            }
        });
    };
    // A row's switch turns its server on or off at once, keeping its tools.
    let mut set_enabled = move |(view, on): (McpServerView, bool)| {
        if pending() || retained {
            return;
        }
        let source = run_view::capture(app);
        let operation = Edit::default();
        flight.set(operation.clone());
        pending.set(true);
        spawn(async move {
            let result = match source.endpoint() {
                Ok(e) => {
                    e.configure_mcp_settings(ConfigureMcpServer {
                        reference: view.reference,
                        policy_revision: view.policy_revision,
                        expected_discovery: None,
                        enabled: on,
                        allowed_tools: view.allowed_tools,
                    })
                    .await
                }
                Err(e) => Err(e),
            };
            if !source.current() || *flight.peek() != operation {
                return;
            }
            pending.set(false);
            match result {
                Ok(_) => refresh += 1,
                Err(e) => notices.show(e.to_string()),
            }
        });
    };
    // A tool's picker saves its rule at once, then reads the server back so
    // its on count and policy revision match.
    let set_approval = move |(name, approval): (String, ToolApproval)| {
        let Some(g) = grants.peek().clone() else {
            return;
        };
        let Some(current) = policy.peek().clone() else {
            return;
        };
        if pending() || !g.source.current() {
            return;
        }
        let key = g.view.reference.tool_policy_key(&name);
        let mut next = current.policy.clone();
        match next.rules.iter_mut().find(|rule| rule.tool == key) {
            Some(rule) => rule.set_approval(approval),
            None => {
                let mut rule = ToolRule::unrestricted(key.clone());
                rule.set_approval(approval);
                next.rules.push(rule);
            }
        }
        // A rule that says only what the tool does anyway is no rule at all.
        next.rules
            .retain(|rule| rule.tool != key || *rule != ToolRule::unrestricted(key.clone()));
        let source = g.source.clone();
        let server = g.view.reference.id.clone();
        let operation = Edit::default();
        flight.set(operation.clone());
        pending.set(true);
        spawn(async move {
            let result = async {
                let endpoint = source.endpoint()?;
                let saved = endpoint
                    .save_tool_policy(SaveToolPolicy {
                        expected_revision: current.revision,
                        policy: next,
                    })
                    .await?;
                if *flight.peek() == operation && source.current() {
                    policy.set(Some(saved));
                }
                read_discovered_server(endpoint, page, &server).await
            }
            .await;
            if *flight.peek() != operation || !source.current() {
                return;
            }
            pending.set(false);
            match result {
                Ok(row) => {
                    apply_discovery(page, grants, &server, row);
                    error.set(None)
                }
                Err(_) => {
                    notices.show("Couldn't save the tool's setting.");
                    refresh += 1;
                }
            }
        });
    };
    let discovery = last_discovery().filter(|(source, _)| source.current());
    let receipt = discovery_receipt();
    let check_discovery = EventHandler::new(move |()| {
        let Some((source, request)) = last_discovery.peek().clone() else {
            return;
        };
        if pending() || !source.current() {
            return;
        }
        let operation = Edit::default();
        flight.set(operation.clone());
        pending.set(true);
        spawn(async move {
            let result = async {
                let endpoint = source.endpoint()?;
                let Some(receipt) = endpoint.inspect_mcp_discovery(request.operation_id).await?
                else {
                    return Ok(());
                };
                if receipt.reference != request.reference {
                    return Err(kanto_client::connection::ClientError::InvalidResponse);
                }
                if *flight.peek() != operation || !source.current() {
                    return Ok(());
                }
                let terminal = matches!(
                    receipt.state,
                    DiscoveryState::Confirmed | DiscoveryState::Unknown
                );
                discovery_receipt.set(Some(receipt));
                if terminal {
                    let row = read_discovered_server(endpoint, page, &request.reference.id).await?;
                    if *flight.peek() == operation && source.current() {
                        apply_discovery(page, grants, &request.reference.id, row);
                    }
                }
                Ok(())
            }
            .await;
            if *flight.peek() == operation && source.current() {
                pending.set(false);
                if let Err(e) = result {
                    notices.show(format!("Couldn't check discovery: {e}"));
                }
            }
        });
    });
    let discovery_status = discovery.map(|(_, request)| DiscoveryStatus {
        reference: request.reference,
        receipt,
        busy,
        check: check_discovery,
    });
    let confirm = rsx! {
        crate::primitives::motion::Presented { open: action().is_some(),
            if let Some((action_source, selected)) = action() {
                ConfirmSettingsActionDialog {
                    title: "MCP operation on selected machine?",
                    description: match &selected {
                        Action::Remove(_) => "Removes this server. Tool calls already running may finish.",
                        Action::Discover(_, _) => "Connects to this server (or starts its local command) to list its tools. Local commands aren't sandboxed.",
                    }.to_owned(),
                    action: "Confirm operation",
                    on_cancel: move |_| action.set(None),
                    on_confirm: move |_| {
                        if pending() || stale || !action_source.current() { return; }
                        let source = action_source.clone();
                        let selected = selected.clone();
                        let operation = Edit::default();
                        action.set(None);
                        flight.set(operation.clone());
                        pending.set(true);
                        spawn(async move {
                            match selected {
                                Action::Remove(reference) => {
                                    let result = match source.endpoint() {
                                        Ok(endpoint) => endpoint.remove_mcp_settings(reference).await,
                                        Err(error) => Err(error),
                                    };
                                    if !source.current() || *flight.peek() != operation { return; }
                                    pending.set(false);
                                    match result {
                                        Ok(()) => {
                                            grants.set(None);
                                            refresh += 1;
                                            error.set(None);
                                        }
                                        Err(e) => notices.show(e.to_string()),
                                    }
                                }
                                Action::Discover(reference, operation_id) => {
                                    let request = DiscoverMcpTools { reference, operation_id };
                                    last_discovery.set(Some((source.clone(), request.clone())));
                                    discovery_receipt.set(None);
                                    let result = match source.endpoint() {
                                        Ok(endpoint) => endpoint.discover_mcp_settings(request.clone()).await,
                                        Err(error) => Err(error),
                                    };
                                    if !source.current() || *flight.peek() != operation { return; }
                                    pending.set(false);
                                    match result {
                                        Ok(view) => {
                                            apply_discovery(page, grants, &request.reference.id, Some(view));
                                            discovery_receipt.set(Some(McpDiscoveryView {
                                                operation_id: request.operation_id,
                                                reference: request.reference,
                                                state: DiscoveryState::Confirmed,
                                            }));
                                            error.set(None);
                                        }
                                        Err(e) => notices.show(format!("Couldn't confirm discovery: {e}")),
                                    }
                                }
                            }
                        });
                    },
                }
            }
        }
    };
    let in_grants = editor_open()
        && draft.peek().is_none()
        && grants.peek().as_ref().is_some_and(|g| {
            g.source.current()
                && discovery_status
                    .as_ref()
                    .is_some_and(|status| status.reference.id == g.view.reference.id)
        });
    let operations = rsx! {
        if !in_grants {
            if let Some(status) = discovery_status.as_ref() { {status.render()} }
        }
        {confirm}
    };
    let discovery_status = discovery_status.filter(|_| in_grants);
    if !compact {
        return desktop::page(desktop::Page {
            app,
            active,
            page,
            refs,
            partial,
            draft,
            editor_open,
            grants,
            search,
            error,
            pending,
            refresh,
            loads,
            flight,
            action,
            discovery_status,
            blocked,
            retained,
            stale: stale || metadata_stale,
            save: EventHandler::new(save),
            save_grants: EventHandler::new(save_grants),
            set_approval: EventHandler::new(set_approval),
            policy: policy(),
            operations,
            add: EventHandler::new(move |import: bool| add(import, false)),
            set_enabled: EventHandler::new(set_enabled),
        });
    }
    rsx! {Section {class:"grid gap-2",inert:if active{None}else{Some("")},aria_hidden:(!active).to_string(),
        oncompositionstart:move |_|{draft.with_mut(|d|if let Some(d)=d{d.activity.composition(true)});grants.with_mut(|g|if let Some(g)=g{g.activity.composition(true)})},
        oncompositionend:move |_|{draft.with_mut(|d|if let Some(d)=d{d.activity.composition(false)});grants.with_mut(|g|if let Some(g)=g{g.activity.composition(false)})},
        div {class:"sk-section-head",h2 {"MCP servers"}}
        if let Some(e)=error(){p {role:"alert","{e}"}}
        if stale || metadata_stale {p {role:"alert","The machine or session changed. Discard your edits to continue."}}
        if page.read().as_ref().is_some_and(|p|p.items.len()>4) || !search().is_empty() {
            Input {class:"kanto-input",aria_label:"Search configured MCP servers",placeholder:"Search servers",value:search(),oninput:move |e:FormEvent|search.set(e.value())}
        }
        if error().is_some() { Button {class:"kanto-button",disabled:busy,onclick:move |_|refresh+=1,"Retry"} }
        if !editor_open() && (draft().is_some() || grants().is_some()) {
            Button {class:"kanto-button",onclick:move |_|editor_open.set(true),"Continue editing"}
        }
        if let Some(p)=page() {
            crate::features::settings::kit::SkCard {
                for v in p.items.iter().filter(|v|format!("{} {}",v.definition.label,v.reference.id).to_lowercase().contains(&search().to_lowercase())).cloned() {
                    crate::features::settings::kit::SkRow {key:"{v.reference.id}",title:v.definition.label.clone(),icon:"plug",meta:desktop::row_meta(&v),
                        onclick:(!blocked && !retained).then(|| { let v=v.clone(); EventHandler::new(move |()| {
                            editor_open.set(true);
                            grants.set(Some(Grants {source:run_view::capture(app),activity:Default::default(),enabled:v.enabled,tools:v.allowed_tools.clone(),view:v.clone()}));
                        }) }),
                        end: rsx! {
                            if desktop::location(&v.definition).is_empty() { span { class: "sk-chip warn", "Needs a command" } }
                            else { crate::features::settings::kit::SkSwitch { label: format!("Use {}", v.definition.label), value: v.enabled, disabled: blocked || retained,
                                on_change: { let v = v.clone(); move |on: bool| set_enabled((v.clone(), on)) } } }
                        },
                    }
                }
                if p.items.is_empty() { p { class: "sk-empty-line", "No servers yet" } }
                crate::features::settings::kit::MenuButton { label: "Add server", row: true, disabled: blocked || retained,
                    items: vec![crate::features::settings::kit::MenuItem::new("server", "New server").icon("plug"), crate::features::settings::kit::MenuItem::new("json", "Import JSON…").icon("download")],
                    on_pick: move |value: String| add(value == "json", false) }
            }
            if let Some(after)=p.next_after {p {class:"text-xs text-kanto-muted","Searches loaded servers only. Load more to search the rest."}
                Button {class:"kanto-button",disabled:busy,onclick:move |_|{let source=run_view::capture(app);let after=after.clone();let generation=loads.peek().clone();spawn(async move {let r=match source.endpoint(){Ok(e)=>e.list_mcp_settings(Some(after)).await,Err(e)=>Err(e)};if !source.current() || *loads.peek()!=generation{return}match r {Ok(next)=>page.with_mut(|p|if let Some(p)=p{for row in next.items {if !p.items.iter().any(|v|v.reference.id==row.reference.id){p.items.push(row)}}p.next_after=next.next_after}),Err(e)=>notices.show(e.to_string())}});},"Load more"}
            }
        }
        if editor_open() {
        if let Some(d)=draft() {
            crate::features::dialogs::SettingsDialog {title:if d.expected.is_some(){"Edit definition"}else if d.json.is_some(){"Import server"}else{"Add server"},desktop:!compact,subtitle:if compact {""} else {"Starts off"},blocked:busy || d.activity.composing,on_close:move |_|editor_open.set(false),
                if compact { p {class:"text-xs text-kanto-muted","Starts off"} }
                Div {class:"grid gap-4",
                if d.json.is_none() {
                    label {class:"grid gap-1","Name",Input {class:"kanto-input",value:d.definition.label.clone(),disabled:blocked,oninput:move |e:FormEvent|edit(draft,|d|d.definition.label=e.value())}}
                    label {class:"grid gap-1","Runs",Select {class:"kanto-input",disabled:blocked,value:if matches!(d.definition.transport,McpTransport::Stdio{..}){"local"}else{"https"},
                        onchange:move |e:FormEvent|edit(draft,|d|d.set_local(e.value()=="local")),
                        option {value:"https","Remote"} option {value:"local","Local command"}
                    }}
                }
                if let Some(json)=d.json.clone() {
                    label {class:"grid gap-1","Server JSON",Textarea {class:"kanto-input min-h-40",value:json,disabled:blocked,oninput:move |e:FormEvent|draft.with_mut(|d|if let Some(d)=d{d.json=Some(e.value());d.activity.edited()})}}
                    p {class:"text-xs text-kanto-muted","Environment values are saved as secrets. Servers aren't sandboxed."}
                }else{
                    if let McpTransport::StreamableHttp {endpoint,bearer}=d.definition.transport.clone() {
                        label {class:"grid gap-1","Address",Input {class:"kanto-input",value:endpoint,disabled:blocked,oninput:move |e:FormEvent|edit(draft,|d|if let McpTransport::StreamableHttp {endpoint,..}=&mut d.definition.transport{*endpoint=e.value()})}}
                        label {class:"grid gap-1","Sign in with",Select {class:"kanto-input",value:bearer.as_ref().map(|r|format!("{}:{}",r.id,r.revision)).unwrap_or_default(),disabled:blocked,
                            onchange:move |e:FormEvent|edit(draft,|d|if let McpTransport::StreamableHttp {bearer,..}=&mut d.definition.transport{*bearer=e.value().rsplit_once(':').and_then(|(id,rev)|rev.parse().ok().map(|revision|SecretRef {id:id.into(),revision}))}),
                            option {value:"","Nothing"}
                            if let Some(r)=bearer.clone().filter(|r|!eligible(&refs(),&d.definition.id).iter().any(|v|v.reference==*r)){option {value:"{r.id}:{r.revision}",disabled:true,"Saved secret is no longer available"}}
                            for secret in eligible(&refs(),&d.definition.id){option {value:"{secret.reference.id}:{secret.reference.revision}","{secret.definition.name}"}}
                        }}
                    }
                    if let McpTransport::Stdio {executable,arguments,project_id,..}=d.definition.transport.clone() {
                        label { class: "grid gap-1", "Command"
                            Input { class: "kanto-input", value: executable, disabled: blocked,
                                oninput: move |e: FormEvent| edit(draft, |d| if let McpTransport::Stdio { executable, .. } = &mut d.definition.transport {
                                    *executable = e.value();
                                }) }
                        }
                        fieldset { class: "grid gap-1", disabled: blocked,
                            legend { "Arguments" }
                            for (index, argument) in arguments.into_iter().enumerate() {
                                Div { key: "{index}", class: "flex items-center gap-2",
                                    Textarea { class: "kanto-input min-w-0 flex-1", rows: "1", value: argument,
                                        aria_label: format!("Argument {}", index + 1),
                                        oninput: move |e: FormEvent| edit(draft, |d| {
                                            if let McpTransport::Stdio { arguments, .. } = &mut d.definition.transport {
                                                if let Some(argument) = arguments.get_mut(index) {
                                                    *argument = e.value();
                                                }
                                            }
                                        }) }
                                    Button { r#type: "button", class: "kanto-button", aria_label: format!("Remove argument {}", index + 1),
                                        onclick: move |_| edit(draft, |d| {
                                            if let McpTransport::Stdio { arguments, .. } = &mut d.definition.transport {
                                                if index < arguments.len() {
                                                    arguments.remove(index);
                                                }
                                            }
                                        }), "Remove" }
                                }
                            }
                            Button { r#type: "button", class: "kanto-button",
                                onclick: move |_| edit(draft, |d| {
                                    if let McpTransport::Stdio { arguments, .. } = &mut d.definition.transport {
                                        arguments.push(String::new());
                                    }
                                }), "Add argument" }
                        }
                        details {class:"settings-release-more",summary {"Advanced"}
                        label {class:"grid gap-1","Discovery project ID (optional)",Input {class:"kanto-input",value:project_id,disabled:blocked,oninput:move |e:FormEvent|edit(draft,|d|if let McpTransport::Stdio {project_id,..}=&mut d.definition.transport{*project_id=e.value()})}}
                        EnvironmentEditor { draft, value: d.environment.clone(), blocked, compact: true }
                        }
                    }
                    p {class:"text-xs text-kanto-muted","Save first, then choose this server under Secrets."}
                    if partial(){p {class:"text-xs text-kanto-muted","Only the first 100 secrets are listed here; use Secrets to see the rest."}}
                }
                }
                Div {class:if compact {"mt-5 flex justify-end gap-2"} else {"settings-modal-actions"},
                    if d.expected.is_none() && d.json.is_none() {Button {class:"kanto-button mr-auto",disabled:blocked,onclick:move |_|edit(draft,|d|d.json=Some(String::new())),"Import JSON"}}
                    Button {class:"kanto-button",disabled:busy && !stale,onclick:move |_|{flight.set(Default::default());pending.set(false);draft.set(None);editor_open.set(false);refresh+=1},"Cancel"}
                    Button {class:if compact {"kanto-button"} else {"kanto-button settings-primary"},disabled:blocked || d.activity.composing,onclick:move |_|save(()),"Save"}
                }
            }
        }
        }
        if editor_open() && draft().is_none() {
        if let Some(g)=grants() {
            crate::features::dialogs::SettingsDialog {title:g.view.definition.label.clone(),desktop:!compact,blocked:busy || g.activity.composing,on_close:move |_|{if grants.peek().as_ref().is_some_and(|g|!g.dirty()){grants.set(None);}editor_open.set(false);},
                Div {class:"overflow-hidden rounded-xl border border-kanto-border bg-kanto-panel",
                    label {class:"settings-tool-row flex items-center justify-between",span {"On"},Input {class:"settings-tool-switch",r#type:"checkbox",role:"switch",checked:g.enabled,disabled:blocked,onchange:move |e:FormEvent|{grants.with_mut(|g|if let Some(g)=g{g.enabled=e.checked();g.activity.edited()});save_grants(())}}}
                    Div {class:"settings-tool-row flex items-center justify-between",
                        span {"Tools",small {class:"block text-kanto-muted",if g.view.discovery==DiscoveryState::Confirmed{"{g.view.tools.len()} found"}else{"Not checked yet"}}}
                        Button {class:"kanto-button",disabled:blocked || g.dirty() || !g.view.enabled || g.view.discovery==DiscoveryState::Pending,onclick:{let r=g.view.reference.clone();move |_|action.set(Some((run_view::capture(app),Action::Discover(r.clone(),crate::features::secrets::new_id()))))},"Find tools"}
                    }
                }
                if let Some(status) = discovery_status.as_ref() { {status.render()} }
                for tool in g.view.tools.clone() {
                    crate::components::shared::dropdown::Dropdown { key: "{tool.name}",
                        value: desktop::approval_key(policy().map_or(ToolApproval::Off, |p| p.policy.approval(&g.view.reference.tool_policy_key(&tool.name)))).to_owned(),
                        options: desktop::approval_options(), aria_label: tool_label(&tool.name),
                        row: Some(tool_label(&tool.name)), row_icon: Some("wrench".to_owned()),
                        disabled: blocked || g.dirty() || g.view.discovery != DiscoveryState::Confirmed || policy().is_none(),
                        on_change: { let name = tool.name.clone(); move |next: String| if let Some(approval) = desktop::parse_approval(&next) {
                            let mut set_approval = set_approval;
                            set_approval((name.clone(), approval));
                        } } }
                    details {summary {"{tool.name} schema / description"}p {"{tool.description}"}pre {class:"whitespace-pre-wrap break-all text-xs","{tool.input_schema}"}}
                }
                Div {class:"flex flex-wrap gap-2",
                    Button {class:"kanto-button",disabled:busy && !stale,onclick:move |_|{flight.set(Default::default());pending.set(false);grants.set(None);refresh+=1},"Close"}
                    Button {class:"kanto-button",disabled:blocked || g.dirty() || draft.peek().is_some(),onclick:{let view=g.view.clone();move |_|{draft.set(Some(Draft::from_server(run_view::capture(app),&view)))}},"Edit definition"}
                    Button {class:"kanto-button",disabled:blocked || g.dirty(),onclick:{let r=g.view.reference.clone();move |_|action.set(Some((run_view::capture(app),Action::Remove(r.clone()))))},"Remove…"}
                }
            }
        }
        }
        {operations}
    }}
}
#[component]
fn EnvironmentEditor(
    draft: Signal<Option<Draft>>,
    value: String,
    blocked: bool,
    #[props(default)] compact: bool,
) -> Element {
    rsx! {
        label { class: if compact { "grid gap-1" } else { "sk-field" },
            span { "Environment secrets (JSON)" }
            Textarea { class: if compact { "kanto-input" } else { "sk-input mono" },
                value, disabled: blocked,
                oninput: move |e: FormEvent| edit(draft, |d| d.environment = e.value()) }
            small { "{ENVIRONMENT_EXAMPLE}" }
        }
    }
}

struct DiscoveryStatus {
    reference: McpRef,
    receipt: Option<McpDiscoveryView>,
    busy: bool,
    check: EventHandler<()>,
}

impl DiscoveryStatus {
    fn render(&self) -> Element {
        let check = self.check;
        let revision = self.reference.revision;
        let message = match self.receipt.as_ref().map(|receipt| receipt.state) {
            Some(DiscoveryState::Confirmed) => "Tool discovery finished.",
            Some(DiscoveryState::Unknown) => "Tool discovery couldn't be confirmed.",
            _ if self.busy => "Finding tools…",
            _ => "Tool discovery hasn't been confirmed.",
        };
        rsx! {
            div {
                p { role: "status", "{message} Submitted version: {revision}." }
                Button { class: "kanto-button", disabled: self.busy,
                    onclick: move |_| check.call(()), "Check discovery status" }
            }
        }
    }
}

async fn read_discovered_server(
    endpoint: &impl McpSettingsConnection,
    page: Signal<Option<McpPage>>,
    server: &str,
) -> Result<Option<McpServerView>, kanto_client::connection::ClientError> {
    let mut after = page.peek().as_ref().and_then(|page| {
        page.items
            .iter()
            .rev()
            .find(|row| row.reference.id.as_str() < server)
            .map(|row| row.reference.id.clone())
    });
    loop {
        let next = endpoint.list_mcp_settings(after).await?;
        if let Some(row) = next
            .items
            .into_iter()
            .find(|row| row.reference.id.as_str() >= server)
        {
            return Ok((row.reference.id == server).then_some(row));
        }
        let Some(cursor) = next.next_after else {
            return Ok(None);
        };
        after = Some(cursor);
    }
}

fn apply_discovery(
    mut page: Signal<Option<McpPage>>,
    mut grants: Signal<Option<Grants>>,
    server: &str,
    view: Option<McpServerView>,
) {
    page.with_mut(|page| {
        if let Some(page) = page {
            if let Some(index) = page.items.iter().position(|row| row.reference.id == server) {
                if let Some(view) = &view {
                    page.items[index] = view.clone();
                } else {
                    page.items.remove(index);
                }
            }
        }
    });
    grants.with_mut(|grants| {
        if grants
            .as_ref()
            .is_some_and(|g| g.source.current() && g.view.reference.id == server && !g.dirty())
        {
            if let Some(view) = view {
                if let Some(g) = grants.as_mut() {
                    g.enabled = view.enabled;
                    g.tools = view.allowed_tools.clone();
                    g.view = view;
                }
            } else {
                *grants = None;
            }
        }
    });
}

fn edit(mut draft: Signal<Option<Draft>>, f: impl FnOnce(&mut Draft)) {
    draft.with_mut(|d| {
        if let Some(d) = d {
            if d.source.current() {
                f(d);
                d.activity.edited()
            }
        }
    })
}
fn eligible(refs: &[SecretView], server: &str) -> Vec<SecretView> {
    refs.iter()
        .filter(|s| {
            s.state == SecretState::Configured
                && s.definition.owner == SecretOwner::You
                && s.definition.consumers.contains(&SecretConsumer {
                    kind: SecretConsumerKind::McpEnvironment,
                    id: server.into(),
                    slot: "BEARER_TOKEN".into(),
                })
        })
        .cloned()
        .collect()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_consumer_slot_cannot_select_another_server_secret() {
        let s = SecretView {
            reference: SecretRef {
                id: "secret".into(),
                revision: 1,
            },
            definition: SecretDefinition {
                metadata: None,
                name: "Token".into(),
                owner: SecretOwner::You,
                consumers: vec![SecretConsumer {
                    kind: SecretConsumerKind::McpEnvironment,
                    id: "a".into(),
                    slot: "BEARER_TOKEN".into(),
                }],
                expires_at: None,
            },
            state: SecretState::Configured,
            updated_at: 1,
        };
        assert_eq!(eligible(&[s.clone()], "a").len(), 1);
        assert!(eligible(&[s], "b").is_empty());
    }

    #[test]
    fn a_tool_offers_off_on_and_always_allow_and_each_choice_reads_back() {
        let labels: Vec<_> = desktop::approval_options()
            .into_iter()
            .map(|o| o.label)
            .collect();
        assert_eq!(labels, ["Off", "On", "Always allow"]);
        for option in desktop::approval_options() {
            let approval = desktop::parse_approval(&option.value).expect("every option parses");
            assert_eq!(desktop::approval_key(approval), option.value);
        }
        assert_eq!(desktop::parse_approval("allow"), None);
    }
}
