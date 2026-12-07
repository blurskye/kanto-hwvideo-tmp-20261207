use crate::{
    features::{
        dialogs::ConfirmSettingsActionDialog,
        draft::{Activity, Edit},
        run_view, session,
        settings::kit::{MenuButton, MenuItem, SkCard, SkRow},
    },
    models::AppState,
    primitives::controls::{Button, Div, Form, Input, Section, Textarea},
};
use dioxus::prelude::*;
use kanto_client::{connection::ClientError, extension_settings::ExtensionSettingsConnection};
use kanto_contracts::extension_settings::*;
use std::rc::Rc;

mod desktop;

fn endpoint(source: &run_view::Source) -> Result<&session::Endpoint, ClientError> {
    if !source.runtime_current() {
        return Err(ClientError::StaleContext);
    }
    source.connection.endpoint.as_ref().map_err(Clone::clone)
}

#[derive(Clone)]
struct PackageDraft {
    source: run_view::Source,
    activity: Activity,
    expected: Option<i64>,
    id: String,
    name: String,
    version: String,
    text: String,
    from_file: bool,
    file: Option<Rc<PackageFile>>,
}

struct PackageFile {
    name: Option<String>,
    json: String,
    bundle: ExtensionBundle,
}

impl PackageDraft {
    fn instructions(&self) -> ExtensionBundle {
        ExtensionBundle::Instructions {
            id: self.id.clone(),
            name: self.name.clone(),
            version: self.version.clone(),
            text: self.text.clone(),
        }
    }

    fn request(&self) -> Option<InstallExtension> {
        let bundle = if self.from_file {
            self.file.as_ref()?.bundle.clone()
        } else {
            self.instructions()
        };
        Some(InstallExtension {
            expected_revision: self.expected,
            bundle,
        })
    }

    fn edit_as_json(&mut self) {
        let bundle = self.instructions();
        if let Ok(json) = serde_json::to_string_pretty(&bundle) {
            self.file = Some(Rc::new(PackageFile {
                name: None,
                json,
                bundle,
            }));
            self.from_file = true;
            self.activity.edited();
        }
    }
}
#[derive(Clone)]
struct ConfigDraft {
    source: run_view::Source,
    activity: Activity,
    view: ExtensionView,
    enabled: bool,
    grants: Vec<String>,
    instructions: bool,
    versions_more: bool,
}
impl ConfigDraft {
    fn dirty(&self) -> bool {
        self.enabled != self.view.enabled
            || self.grants != self.view.allowed_tools
            || self.instructions != self.view.instructions_granted
    }
}
#[derive(Clone)]
enum Removal {
    Uninstall(ExtensionRef),
    Rollback(ExtensionRef, i64),
}
#[component]
pub(crate) fn ExtensionsSettingsPanel(
    app: Signal<AppState>,
    #[props(default = true)] active: bool,
    #[props(default = true)] compact: bool,
) -> Element {
    session::provide();
    let mut items = use_signal(|| None::<ExtensionPage>);
    let mut search = use_signal(String::new);
    let mut package = use_signal(|| None::<PackageDraft>);
    let mut editor_open = use_signal(|| false);
    let mut config = use_signal(|| None::<ConfigDraft>);
    let mut error = use_signal(|| None::<String>);
    let notices = crate::features::notice::use_notices();
    let mut pending = use_signal(|| false);
    let mut refresh = use_signal(|| 0u64);
    let mut flight = use_signal(Edit::default);
    let mut loads = use_signal(Edit::default);
    let mut metadata_source = use_signal(|| None::<run_view::Source>);
    let mut removal = use_signal(|| None::<(run_view::Source, Removal)>);
    let identity = use_memo(move || {
        let s = app.read();
        (
            s.auth.owner_identity(),
            s.auth.selection_epoch.clone(),
            s.runtime.selection_epoch.clone(),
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
        spawn(async move {
            let result = match endpoint(&source) {
                Ok(e) => e.list_extensions(None).await,
                Err(e) => Err(e),
            };
            if !source.runtime_current() || *loads.peek() != generation {
                return;
            }
            match result {
                Ok(page) => {
                    metadata_source.set(Some(source.clone()));
                    items.set(Some(page));
                    error.set(None)
                }
                Err(e) => {
                    items.set(None);
                    error.set(Some(e.to_string()))
                }
            }
        });
    }));
    let mut begin = move |from_file: bool| {
        let source = run_view::capture(app);
        if pending()
            || !source.runtime_current()
            || package.peek().is_some()
            || config.peek().as_ref().is_some_and(|d| d.dirty())
        {
            return;
        }
        editor_open.set(true);
        package.set(Some(PackageDraft {
            source,
            activity: Default::default(),
            expected: None,
            id: format!("bundle-{}", crate::features::secrets::new_id()),
            name: String::new(),
            version: "1".into(),
            text: String::new(),
            from_file,
            file: None,
        }));
    };
    let mut save_package = move |_: ()| {
        let Some(d) = package.peek().clone() else {
            return;
        };
        if pending() || !d.source.runtime_current() || d.activity.composing {
            return;
        }
        let Some(request) = d.request() else {
            return;
        };
        let source = d.source.clone();
        let edit = d.activity.edit.clone();
        let operation = Edit::default();
        flight.set(operation.clone());
        pending.set(true);
        error.set(None);
        spawn(async move {
            let result = match endpoint(&source) {
                Ok(e) => e.install_extension(request).await,
                Err(e) => Err(e),
            };
            if *flight.peek() != operation {
                return;
            }
            pending.set(false);
            if !source.runtime_current()
                || !package
                    .peek()
                    .as_ref()
                    .is_some_and(|d| d.activity.accepts(&edit))
            {
                return;
            }
            match result {
                Ok(_) => {
                    package.set(None);
                    config.set(None);
                    editor_open.set(false);
                    refresh += 1;
                }
                Err(e) => notices.show(format!(
                    "{e} Your import text was kept. Check the installed extensions before importing again."
                )),
            }
        });
    };
    let mut save_config = move |_: ()| {
        let Some(d) = config.peek().clone() else {
            return;
        };
        if pending() || !d.dirty() || !d.source.runtime_current() || d.activity.composing {
            return;
        }
        let request = ConfigureExtension {
            reference: d.view.reference.clone(),
            policy_revision: d.view.policy_revision,
            enabled: d.enabled,
            allowed_tools: d.grants.clone(),
            instructions_granted: d.instructions,
        };
        let edit = d.activity.edit.clone();
        let source = d.source.clone();
        let operation = Edit::default();
        flight.set(operation.clone());
        pending.set(true);
        spawn(async move {
            let result = match endpoint(&source) {
                Ok(e) => e.configure_extension(request).await,
                Err(e) => Err(e),
            };
            if *flight.peek() != operation {
                return;
            }
            pending.set(false);
            if !source.runtime_current()
                || !config
                    .peek()
                    .as_ref()
                    .is_some_and(|d| d.activity.accepts(&edit))
            {
                return;
            }
            match result {
                Ok(v) => {
                    config.set(Some(ConfigDraft {
                        source,
                        activity: Default::default(),
                        enabled: v.enabled,
                        grants: v.allowed_tools.clone(),
                        instructions: v.instructions_granted,
                        versions_more: v.versions.len() == 32,
                        view: v,
                    }));
                    refresh += 1
                }
                Err(e) => notices.show(e.to_string()),
            }
        });
    };
    let _ = identity.read();
    let stale = package
        .read()
        .as_ref()
        .is_some_and(|d| !d.source.runtime_current())
        || config
            .read()
            .as_ref()
            .is_some_and(|d| !d.source.runtime_current());
    let busy = pending();
    let metadata_stale = metadata_source
        .read()
        .as_ref()
        .is_some_and(|s| !s.runtime_current());
    let blocked = busy || stale || metadata_stale;
    let retained = package.read().is_some() || config.read().as_ref().is_some_and(|d| d.dirty());
    // Update starts from the installed bundle; instruction text is read back first.
    let mut start_update = move |view: ExtensionView| {
        let Some(draft) = config.peek().clone() else {
            return;
        };
        let source = draft.source;
        if pending() || !source.runtime_current() || draft.view.reference != view.reference {
            return;
        }
        let operation = Edit::default();
        flight.set(operation.clone());
        pending.set(true);
        spawn(async move {
            let result = if view.kind == ExtensionKind::Instructions {
                match endpoint(&source) {
                    Ok(e) => {
                        e.inspect_extension_instructions(view.reference.clone())
                            .await
                    }
                    Err(e) => Err(e),
                }
            } else {
                Ok(String::new())
            };
            if *flight.peek() != operation {
                return;
            }
            pending.set(false);
            if !source.runtime_current() {
                return;
            }
            match result {
                Ok(text) => {
                    editor_open.set(true);
                    package.set(Some(PackageDraft {
                        source,
                        activity: Default::default(),
                        expected: Some(view.reference.revision),
                        id: view.reference.id.clone(),
                        name: view.name.clone(),
                        version: view.version.clone(),
                        text,
                        from_file: view.kind == ExtensionKind::Wasm,
                        file: None,
                    }))
                }
                Err(e) => {
                    notices.show(e.to_string());
                    if !compact {
                        crate::primitives::focus::request(desktop::MORE_BUTTON_ID);
                    }
                }
            }
        });
    };
    let mut load_versions = move |_: ()| {
        let Some(d) = config.peek().clone() else {
            return;
        };
        let source = d.source.clone();
        let reference = d.view.reference.clone();
        let before = d.view.versions.last().copied();
        if pending() || !source.runtime_current() {
            return;
        }
        let operation = Edit::default();
        flight.set(operation.clone());
        pending.set(true);
        spawn(async move {
            let result = match endpoint(&source) {
                Ok(e) => e.extension_versions(reference.clone(), before).await,
                Err(e) => Err(e),
            };
            if *flight.peek() != operation {
                return;
            }
            pending.set(false);
            if !source.runtime_current() {
                return;
            }
            match result {
                Ok(page) => config.with_mut(|d| {
                    if let Some(d) = d {
                        if d.view.reference == reference {
                            d.view.versions.extend(page.revisions);
                            d.versions_more = page.next_before.is_some();
                        }
                    }
                }),
                Err(e) => notices.show(e.to_string()),
            }
        });
    };
    let removal_dialog = rsx! {
        crate::primitives::motion::Presented { open: removal().is_some(),
        if let Some((action_source,action))=removal() {
            ConfirmSettingsActionDialog {title:"Change installed extension?".to_owned(),description:"Applies to your account on the selected machine. Uninstalling removes all versions.".to_owned(),action:"Confirm change".to_owned(),on_cancel:move |_|removal.set(None),on_confirm:move |_|{
                let source=action_source.clone();if pending() || stale || !source.runtime_current(){return}let action=action.clone();removal.set(None);pending.set(true);let operation=Edit::default();flight.set(operation.clone());
                spawn(async move {let result=match endpoint(&source){Ok(e)=>match action {Removal::Uninstall(r)=>e.uninstall_extension(r).await,Removal::Rollback(r,version_revision)=>e.rollback_extension(RollbackExtension {reference:r,version_revision}).await.map(|_|())},Err(e)=>Err(e)};
                    if *flight.peek()!=operation{return}pending.set(false);if !source.runtime_current(){return}match result {Ok(())=>{config.set(None);refresh+=1},Err(e)=>notices.show(e.to_string())}
                });
            }}
        }
        }
    };
    if !compact {
        return desktop::page(desktop::Page {
            app,
            active,
            items,
            search,
            package,
            editor_open,
            config,
            error,
            pending,
            refresh,
            flight,
            loads,
            removal,
            blocked,
            retained,
            stale: stale || metadata_stale,
            begin: EventHandler::new(move |from_file: bool| begin(from_file)),
            save_package: EventHandler::new(save_package),
            save_config: EventHandler::new(save_config),
            start_update: EventHandler::new(start_update),
            load_versions: EventHandler::new(load_versions),
            removal_dialog,
        });
    }
    rsx! {Section {class:"sk-page",inert:if active{None}else{Some("")},aria_hidden:(!active).to_string(),
        oncompositionstart:move |_|{package.with_mut(|d|if let Some(d)=d{d.activity.composition(true)});config.with_mut(|d|if let Some(d)=d{d.activity.composition(true)})},
        oncompositionend:move |_|{package.with_mut(|d|if let Some(d)=d{d.activity.composition(false)});config.with_mut(|d|if let Some(d)=d{d.activity.composition(false)})},
        div { class: "sk-section-head", h2 { "Extensions" } }
        if let Some(e)=error(){p {role:"alert",class:"sk-alert","{e}"}}
        if stale || metadata_stale {p {role:"alert",class:"sk-alert","The machine or session changed. Discard your edits to continue."}}
        if items.read().as_ref().is_some_and(|p|p.items.len()>4) || !search().is_empty() {
            Input {class:"sk-input sk-list-search",r#type:"search",aria_label:"Search installed extensions",placeholder:"Search extensions",value:search(),oninput:move |e:FormEvent|search.set(e.value())}
        }
        if error().is_some() { Button {r#type:"button",class:"sk-btn",disabled:busy,onclick:move |_|refresh+=1,"Retry"} }
        if !editor_open() && (package().is_some() || config().is_some()) {
            Button {r#type:"button",class:"sk-btn",onclick:move |_|editor_open.set(true),"Continue editing"}
        }
        if let Some(page)=items() {
            SkCard {
                for v in page.items.iter().filter(|v|format!("{} {} {}",v.name,v.reference.id,v.version).to_lowercase().contains(&search().to_lowercase())).cloned() {
                    SkRow {key:"{v.reference.id}",title:v.name.clone(),icon:"puzzle",meta:desktop::row_meta(&v, true),
                        onclick:(!blocked && !retained).then(|| { let v=v.clone(); EventHandler::new(move |()| {
                            editor_open.set(true);
                            config.set(Some(ConfigDraft {source:run_view::capture(app),activity:Default::default(),enabled:v.enabled,grants:v.allowed_tools.clone(),instructions:v.instructions_granted,versions_more:v.versions.len()==32,view:v.clone()}));
                        }) }),
                        end: rsx! { if !v.enabled { span { class: "sk-chip", "Off" } } },
                    }
                }
                if page.items.is_empty() { p { class: "sk-empty-line", "No extensions yet" } }
                MenuButton { label: "Add extension", row: true, disabled: blocked || retained,
                    items: vec![MenuItem::new("bundle", "Instruction bundle").icon("file"), MenuItem::new("file", "Extension file").icon("download")],
                    on_pick: move |value: String| begin(value == "file") }
            }
            if let Some(after)=page.next_after {
                Button {r#type:"button",class:"sk-btn ghost sk-more",disabled:busy,onclick:move |_|{
                    let source=run_view::capture(app);let after=after.clone();let generation=loads.peek().clone();
                    spawn(async move {let r=match endpoint(&source){Ok(e)=>e.list_extensions(Some(after)).await,Err(e)=>Err(e)};
                        if !source.runtime_current() || *loads.peek()!=generation{return}
                        match r {Ok(next)=>items.with_mut(|p|if let Some(p)=p {for row in next.items {if !p.items.iter().any(|v|v.reference.id==row.reference.id){p.items.push(row)}}p.next_after=next.next_after}),Err(e)=>notices.show(e.to_string())}
                    });
                },"Show more"}
            }
        }else if error().is_none(){crate::components::shared::loading::Loading { label: "Loading installed extensions" }}
        if editor_open() {
        if let Some(d)=package() {
            crate::features::dialogs::SettingsDialog {title:if d.expected.is_some(){"Update bundle"}else if d.from_file{"Import extension"}else{"Add instruction bundle"},desktop:!compact,subtitle:if compact {""} else {"Starts off"},blocked:busy || d.activity.composing,on_close:move |_|editor_open.set(false),
                p {class:"text-xs text-kanto-muted","Extensions add tools or instructions. Imported ones start off, with no permissions. Only import files you have reviewed."}
                if d.from_file {
                    ExtensionFileInput { package, disabled: blocked }
                    if let Some(file) = &d.file { details { summary { "Extension JSON" } pre { class: "max-h-60 overflow-auto whitespace-pre-wrap break-words text-xs", "{file.json}" } } }
                }else{
                    label {"Name",Input {class:"kanto-input",value:d.name.clone(),disabled:blocked,oninput:move |e:FormEvent|package.with_mut(|d|if let Some(d)=d{d.name=e.value();d.activity.edited()})}}
                    label {"Version",Input {class:"kanto-input",value:d.version.clone(),disabled:blocked,oninput:move |e:FormEvent|package.with_mut(|d|if let Some(d)=d{d.version=e.value();d.activity.edited()})}}
                    label {"Instructions",Textarea {class:"kanto-input min-h-40",value:d.text.clone(),disabled:blocked || d.text.contains('\r'),oninput:move |e:FormEvent|package.with_mut(|d|if let Some(d)=d{d.text=e.value();d.activity.edited()}),oncompositionstart:move |_|package.with_mut(|d|if let Some(d)=d{d.activity.composing=true}),oncompositionend:move |_|package.with_mut(|d|if let Some(d)=d{d.activity.composing=false})}}
                }
                if !d.from_file && d.text.contains('\r') {
                    p {class:"text-xs text-kanto-muted","These instructions use Windows line endings, so they're read-only here. Edit the extension JSON instead."}
                    Button {class:"kanto-button",disabled:blocked || d.activity.composing,onclick: move |_| package.with_mut(|d| if let Some(d) = d { d.edit_as_json(); }),"Edit as JSON"}
                }
                p {class:"text-xs text-kanto-muted","Review the tools and code before installing. Updating clears permissions."}
                Div {class:if compact {"flex gap-2"} else {"settings-modal-actions"},Button {class:"kanto-button",disabled:busy && !stale,onclick:move |_|{flight.set(Default::default());pending.set(false);package.set(None);error.set(None);refresh+=1},if compact {"Discard import"} else {"Cancel"}}
                    Button {class:if compact {"kanto-button"} else {"kanto-button settings-primary"},disabled: blocked || d.activity.composing || (d.from_file && d.file.is_none()), onclick: move |_| save_package(()), "Install"}}
            }
        }
        }
        if editor_open() && package().is_none() {
        if let Some(d)=config() {
            crate::features::dialogs::SettingsDialog {title:d.view.name.clone(),desktop:!compact,blocked:busy || d.activity.composing,on_close:move |_|{if config.peek().as_ref().is_some_and(|d|!d.dirty()){config.set(None);}editor_open.set(false);},
                p {class:"text-xs text-kanto-muted","Version {d.view.version} (install {d.view.reference.revision})"}
                label {class:"kanto-setting-row rounded-xl border border-kanto-border bg-kanto-panel px-3",span {"On"},Input {class:"settings-tool-switch",r#type:"checkbox",role:"switch",aria_label:"On",checked:d.enabled,disabled:blocked,onchange:move |e:FormEvent|config.with_mut(|d|if let Some(d)=d{d.enabled=e.checked();d.activity.edited()})}}
                if d.view.kind==ExtensionKind::Instructions {label {Input {class:"settings-tool-switch",r#type:"checkbox",role:"switch",checked:d.instructions,disabled:blocked,onchange:move |e:FormEvent|config.with_mut(|d|if let Some(d)=d{d.instructions=e.checked();d.activity.edited()})},"Allow its instructions to be included in context"}}
                for tool in d.view.available_tools.clone() {label {Input {class:"settings-tool-switch",r#type:"checkbox",role:"switch",checked:d.grants.contains(&tool),disabled:blocked,onchange:{let tool=tool.clone();move |e:FormEvent|config.with_mut(|d|if let Some(d)=d{d.grants.retain(|v|v!=&tool);if e.checked(){d.grants.push(tool.clone())}d.activity.edited()})}},"Allow {tool}"}}
                Div {class:"flex flex-wrap gap-2",
                    Button {class:"kanto-button",disabled:busy && !stale,onclick:move |_|{flight.set(Default::default());pending.set(false);config.set(None);refresh+=1},"Close extension"}
                    Button {class:"kanto-button",disabled:blocked || !d.dirty(),onclick:move |_|save_config(()),"Save"}
                    Button {class:"kanto-button",disabled:blocked || d.dirty() || package.peek().is_some(),onclick:{let view=d.view.clone();move |_|start_update(view.clone())},"Update"}
                    Button {class:"kanto-button",disabled:blocked || d.dirty(),onclick:{let r=d.view.reference.clone();move |_|removal.set(Some((run_view::capture(app),Removal::Uninstall(r.clone()))))},"Uninstall…"}
                }
                Section {class:"grid gap-2",h2 {class:"text-xs text-kanto-muted","Versions"}p {class:"text-xs text-kanto-muted","Rolling back reinstalls an earlier version, turned off with no permissions."}
                    for version in d.view.versions.clone() {Button {class:"kanto-button",disabled:blocked || d.dirty(),onclick:{let r=d.view.reference.clone();move |_|removal.set(Some((run_view::capture(app),Removal::Rollback(r.clone(),version))))},"Restore install {version}…"}}
                    if d.versions_more {Button {class:"kanto-button",disabled:blocked,onclick:move |_|load_versions(()),"Load older versions"}}
                }
            }
        }
        }
        {removal_dialog}
    }}
}
#[component]
fn ExtensionFileInput(
    package: Signal<Option<PackageDraft>>,
    disabled: bool,
    /// Wide layout: a "Choose file" button and the chosen file's name.
    #[props(default)]
    desktop: bool,
) -> Element {
    use crate::features::attachments::acquisition;
    let mut name = use_signal(|| None::<String>);
    let mut reading = use_signal(|| false);
    let mut chosen = use_signal(String::new);
    let notices = crate::features::notice::use_notices();
    let file = package.read().as_ref().and_then(|draft| draft.file.clone());
    let display_name = file
        .as_ref()
        .and_then(|file| file.name.clone())
        .unwrap_or_else(|| chosen());
    use_effect(move || {
        if name.peek().is_none() {
            name.set(Some(acquisition::input_name()));
        }
    });
    let input_name = name();
    let picker = rsx! {
        Input {
            class: if desktop { "sk-visually-hidden" } else { "kanto-input" },
            r#type: "file",
            name: name(),
            accept: ".json,application/json",
            disabled: disabled || reading() || name().is_none(),
            onchange: move |event: FormEvent| {
                if disabled || reading() {
                    return;
                }
                let Some(input_name) = input_name.as_deref() else { return; };
                let Some(mut files) = acquisition::returned_files(&event, input_name) else { return; };
                name.set(Some(acquisition::input_name()));
                if files.is_empty() {
                    return;
                }
                let (source, submitted, expected, id) = {
                    let mut draft = package.write();
                    let Some(draft) = draft.as_mut().filter(|d| d.source.runtime_current()) else { return; };
                    draft.file = None;
                    draft.activity.edited();
                    (draft.source.clone(), draft.activity.edit.clone(), draft.expected, draft.id.clone())
                };
                chosen.set(String::new());
                if files.len() != 1 {
                    notices.show("Choose one extension file.");
                    return;
                }
                let file = files.remove(0);
                let filename = file.name();
                chosen.set(filename.clone());
                if file.size() > 16 * 1024 * 1024 {
                    notices.show("The extension file is over 16 MiB.");
                    return;
                }
                reading.set(true);
                spawn(async move {
                    let result = file.read_string().await;
                    reading.set(false);
                    if !source.runtime_current()
                        || !package.peek().as_ref().is_some_and(|d| d.activity.accepts(&submitted))
                    {
                        return;
                    }
                    let parsed = match result {
                        Ok(json) if json.len() <= 16 * 1024 * 1024 => match serde_json::from_str::<ExtensionBundle>(&json) {
                            Ok(bundle) if expected.is_none() || bundle.id() == id => {
                                Ok(PackageFile { name: Some(filename), json, bundle })
                            }
                            Ok(_) => Err("An update must keep the installed ID."),
                            Err(_) => Err("Choose a Kanto extension JSON file."),
                        },
                        _ => Err("Could not read the extension file as UTF-8 JSON (up to 16 MiB)."),
                    };
                    match parsed {
                        Ok(file) => package.with_mut(|d| {
                            if let Some(d) = d {
                                d.file = Some(Rc::new(file));
                            }
                        }),
                        Err(message) => notices.show(message),

                    }
                });
            }
        }
    };
    rsx! {
        Form { onsubmit: move |e: FormEvent| e.prevent_default(),
            input { r#type: "hidden", name: acquisition::RETURN_TICKET, value: name() }
            if desktop {
                div { class: "sk-field", span { "File" }
                    div { class: "sk-inline ext-file",
                        label { class: "sk-btn", aria_disabled: (disabled || reading()).to_string(), "Choose file", {picker} }
                        span { class: "ext-file-name", "{display_name}" }
                    }
                }
            } else {
                label { "Extension file", {picker} }
            }
            if reading() { crate::components::shared::loading::Loading { label: "Reading extension file" } }
            if let Some(file) = file {
                p { class: if desktop { "sk-note" } else { "text-xs" }, {preview(&file.bundle)} }
            }
        }
    }
}
fn preview(bundle: &ExtensionBundle) -> String {
    match bundle {
        ExtensionBundle::Instructions {id,name,version,text}=>format!("{name} ({id}) version {version}; {} bytes of text; its instructions stay off until you allow them.",text.len()),
        ExtensionBundle::Wasm {manifest,modules}=>format!("{} ({}) version {}; {} modules / {} bytes; declared tools: {}. Only restricted modules with no host access can be installed.",manifest.name,manifest.id,manifest.version,modules.len(),modules.iter().map(|m|m.bytes.len()).sum::<usize>(),manifest.contributes.tools.iter().map(|t|t.id.as_str()).collect::<Vec<_>>().join(", ")),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[derive(Default)]
    struct Probe {
        app: Option<Signal<AppState>>,
        scope: Option<ScopeId>,
    }
    impl PartialEq for Probe {
        fn eq(&self, o: &Self) -> bool {
            std::ptr::eq(self, o)
        }
    }
    fn root(p: std::rc::Rc<std::cell::RefCell<Probe>>) -> Element {
        let app = use_signal(AppState::default);
        let owner = dioxus::core::current_scope_id();
        use_context_provider(|| session::Connection {
            endpoint: Err(kanto_client::connection::ClientError::Offline),
            owner,
            run_observer: Default::default(),
        });
        use_hook(|| {
            p.borrow_mut().app = Some(app);
            p.borrow_mut().scope = Some(owner)
        });
        rsx! {}
    }
    #[test]
    fn exact_import_text_and_held_ack_survive_runtime_aba_without_touching_composer() {
        let p = std::rc::Rc::new(std::cell::RefCell::new(Probe::default()));
        let mut dom = VirtualDom::new_with_props(root, p.clone());
        dom.rebuild_in_place();
        let mut app = p.borrow().app.unwrap();
        let scope = p.borrow().scope.unwrap();
        dom.in_scope(scope, || {
            app.write().chat.input = "draft🦀\r\n".into();
            let mut d = PackageDraft {
                source: run_view::capture(app),
                activity: Default::default(),
                expected: None,
                id: "rules".into(),
                name: "Rules".into(),
                version: "1".into(),
                text: "\r\n字🦀\n".into(),
                from_file: false,
                file: None,
            };
            let submitted = d.activity.edit.clone();
            d.activity.edited();
            assert!(!d.activity.accepts(&submitted));
            app.write().runtime.selection_epoch = Default::default();
            app.write().runtime.selection_epoch = Default::default();
            assert!(!d.source.runtime_current());
            assert_eq!(
                d.request().unwrap().bundle,
                ExtensionBundle::Instructions {
                    id: "rules".into(),
                    name: "Rules".into(),
                    version: "1".into(),
                    text: "\r\n字🦀\n".into()
                }
            );
            assert_eq!(app.peek().chat.input, "draft🦀\r\n");
        });
    }
}
