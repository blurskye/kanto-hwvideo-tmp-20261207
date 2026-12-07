//! Scoped ordinary portable backup/import. Protected custody is a distinct,
//! unsupported operation, never a DB/WAL copy or a pretend encrypted bundle.
use crate::primitives::controls::{Button, Input};
use crate::{
    features::storage::maintenance::RequestStamp, models::AppState, platform::clipboard::Clipboard,
};
use base64::Engine;
use dioxus::prelude::*;
use kanto_client::{
    bots::BotConnection, connection::ClientError, data_maintenance::import_apply_refused,
};
use kanto_contracts::{bots::Bot, data_maintenance::*};

enum ImportOutcome {
    Imported(ImportResult),
    Refused,
    Unknown,
}

impl ImportOutcome {
    fn classify(response: Result<ImportResult, ClientError>) -> Self {
        match response {
            Ok(value) => Self::Imported(value),
            Err(error) if import_apply_refused(&error) => Self::Refused,
            Err(_) => Self::Unknown,
        }
    }

    fn message(&self) -> Option<String> {
        let count = |n, noun| format!("{n} {noun}{}", if n == 1 { "" } else { "s" });
        match self {
            Self::Imported(value) => {
                match (value.new_chat_ids.len(), value.imported_agent_ids.len()) {
                    (0, 0) => None,
                    (chats, 0) => Some(format!("Imported {}", count(chats, "chat"))),
                    (0, agents) => Some(format!("Imported {}", count(agents, "agent"))),
                    (chats, agents) => Some(format!(
                        "Imported {} and {}",
                        count(chats, "chat"),
                        count(agents, "agent")
                    )),
                }
            }
            Self::Refused => Some("Couldn't import".into()),
            Self::Unknown => None,
        }
    }
}

#[component]
/// One name collision as the mock's value row: the name, then Choose / Skip /
/// Replace (when the backend allows it) / Keep both.
fn ImportConflictChoices(
    collision: ImportCollision,
    mut decisions: Signal<Vec<ImportDecision>>,
    disabled: bool,
    #[props(default)] compact: bool,
) -> Element {
    use crate::components::shared::dropdown::{Dropdown, DropdownOption};
    let key = collision.key.clone();
    let choice = decisions
        .read()
        .iter()
        .find(|d| d.key == key)
        .map(|d| d.choice);
    let selected = match choice {
        Some(ImportChoice::Skip) => "skip",
        Some(ImportChoice::KeepBoth) => "keep_both",
        Some(ImportChoice::Replace) => "replace",
        None => "",
    };
    let option = |value: &str, label: &str| DropdownOption {
        value: value.to_owned(),
        label: label.to_owned(),
    };
    let mut options = vec![option("skip", "Skip")];
    if collision.can_replace {
        options.push(option("replace", "Replace"));
    }
    options.push(option("keep_both", "Keep both"));
    let on_change = move |value: String| {
        let value = match value.as_str() {
            "skip" => Some(ImportChoice::Skip),
            "keep_both" => Some(ImportChoice::KeepBoth),
            "replace" => Some(ImportChoice::Replace),
            _ => None,
        };
        let mut choices = decisions.write();
        choices.retain(|d| d.key.preview_id == key.preview_id && d.key != key);
        if let Some(choice) = value {
            choices.push(ImportDecision {
                key: key.clone(),
                choice,
            });
        }
    };
    let aria_label = format!("Name collision: {}", collision.name);
    if compact {
        return rsx! {
            Dropdown { value: selected, options, aria_label, placeholder: "Choose".to_owned(), disabled,
                row: collision.name.clone(), on_change }
        };
    }
    rsx! {
        crate::features::settings::kit::SkRow { title: collision.name.clone(),
            end: rsx! { div { class: "sk-control",
                Dropdown { value: selected, options, aria_label, placeholder: "Choose".to_owned(), disabled, on_change }
            } } }
    }
}

fn accept_bots(
    previous: &mut Option<(RequestStamp, Vec<Bot>)>,
    stamp: RequestStamp,
    read: Result<Vec<Bot>, ClientError>,
) {
    if let Ok(bots) = read {
        *previous = Some((stamp, bots));
    }
}

fn preview_count(items: u16, messages: u16) -> String {
    let item = if items == 1 { "item" } else { "items" };
    let message = if messages == 1 { "message" } else { "messages" };
    format!("{items} {item} and {messages} {message}")
}

const BACKUP_TOO_LARGE: &str = "That file is over 8 MiB.";

fn parse_import(text: &str) -> Result<PortableBackup, &'static str> {
    if text.len() > MAX_BACKUP_BYTES {
        return Err(BACKUP_TOO_LARGE);
    }
    serde_json::from_str(text).map_err(|_| "This isn't a supported Kanto export.")
}

enum ImportDraft {
    Backup(PortableBackup),
    Shortcuts(crate::features::shortcuts::Bindings),
}

impl ImportDraft {
    fn parse(
        text: &str,
        platform: kanto_frontend_shared::commands::shortcuts::ShortcutPlatform,
    ) -> Result<Self, &'static str> {
        if text.len() > MAX_BACKUP_BYTES {
            return Err(BACKUP_TOO_LARGE);
        }
        match parse_import(text) {
            Ok(backup) => Ok(Self::Backup(backup)),
            Err(message) => crate::features::shortcuts::Bindings::parse(text, platform)
                .map(Self::Shortcuts)
                .map_err(|_| message),
        }
    }
}

fn preview_request(
    backup: PortableBackup,
    destination: Option<String>,
) -> Result<ImportPreviewRequest, &'static str> {
    let destination_bot_id = match &backup.data {
        PortableData::Transcripts(_) => destination.filter(|id| !id.is_empty()),
        PortableData::AgentProfiles(_) => None,
    };
    if matches!(&backup.data, PortableData::Transcripts(_)) && destination_bot_id.is_none() {
        return Err("Choose a bot to import the chats into.");
    }
    Ok(ImportPreviewRequest {
        backup,
        destination_bot_id,
    })
}
#[component]
pub(crate) fn BackupImportSettingsPanel(
    app: Signal<AppState>,
    #[props(default = true)] active: bool,
    #[props(default = true)] compact: bool,
) -> Element {
    let mut bot_choices = use_signal(|| None::<(RequestStamp, Vec<Bot>)>);
    let mut refresh_bots = use_signal(|| 0u64);
    let mut scope = use_signal(|| "agents".to_owned());
    let mut export_bot_id = use_signal(String::new);
    let mut import_bot_id = use_signal(String::new);
    let mut input = use_signal(String::new);
    let mut draft = use_signal(|| None::<Result<ImportDraft, &'static str>>);
    let mut import_open = use_signal(|| false);
    let mut input_name = use_signal(|| None::<String>);
    let mut filename = use_signal(String::new);
    let mut paste = use_signal(|| false);
    let mut file_reading = use_signal(|| false);
    use_effect(move || {
        if input_name.peek().is_none() {
            input_name.set(Some(crate::features::attachments::acquisition::input_name()));
        }
    });
    let mut output = use_signal(String::new);
    let mut export_source = use_signal(|| None::<RequestStamp>);
    let mut preview = use_signal(|| None::<ImportPreview>);
    let decisions = use_signal(Vec::<ImportDecision>::new);
    let mut result = use_signal(|| None::<String>);
    let mut shortcut_import_pending = use_signal(|| false);
    let shortcut_failed = use_signal(|| false);
    let mut source = use_signal(|| None::<RequestStamp>);
    let mut generation = use_signal(|| 0u64);
    let mut busy = use_signal(|| false);
    let mut unknown = use_signal(|| false);
    let clipboard = try_consume_context::<Clipboard>().unwrap_or_default();
    let shortcuts = try_consume_context::<crate::features::shortcuts::Shortcuts>();
    let platform = crate::platform::input::shortcut_platform();
    let mut shortcut_preview = use_signal(|| None::<ShortcutPreview>);
    let (account, machine) = {
        let state = app.read();
        (
            state.auth.selection_epoch.clone(),
            state.runtime.selection_epoch.clone(),
        )
    };
    let importing_chats = matches!(
        draft.read().as_ref(),
        Some(Ok(ImportDraft::Backup(PortableBackup {
            data: PortableData::Transcripts(_),
            ..
        })))
    );
    let wants_bots = active && (scope() == "transcripts" || (import_open() && importing_chats));
    let choices = bot_choices
        .read()
        .clone()
        .filter(|(stamp, _)| stamp.current(stamp.generation));
    let bots_current = choices.is_some();
    let bots = choices.map(|(_, bots)| bots).unwrap_or_default();
    use_resource(use_reactive!(|wants_bots, account, machine| {
        let request = refresh_bots();
        let stamp = RequestStamp::capture(app, request);
        let _ = (account, machine);
        async move {
            if !wants_bots {
                return;
            }
            let response = super::appearance::retry_device_read(|| async {
                if !stamp.current(*refresh_bots.peek()) {
                    return Err(ClientError::Offline);
                }
                stamp
                    .source
                    .connection
                    .endpoint
                    .as_ref()
                    .map_err(Clone::clone)?
                    .bots()
                    .await
            })
            .await;
            if stamp.current(*refresh_bots.peek()) && response.is_ok() {
                accept_bots(&mut bot_choices.write(), stamp, response);
            }
        }
    }));
    use_effect(move || {
        if shortcut_import_pending() && shortcuts.is_some_and(|owner| !(owner.saving)()) {
            shortcut_import_pending.set(false);
            if !*shortcut_failed.peek() {
                shortcut_preview.set(None);
                import_open.set(false);
            }
        }
    });
    let current = source
        .read()
        .as_ref()
        .is_some_and(|s| s.current(generation()));
    let export_current = export_source
        .read()
        .as_ref()
        .is_some_and(|s| s.current(s.generation));
    let export_bots = bots.clone();
    let export = move |_| {
        if !active || busy() {
            return;
        }
        if scope() == "shortcuts" {
            let Some(owner) = shortcuts.filter(|o| (o.ready)() && !(o.saving)()) else {
                return;
            };
            match serde_json::to_string_pretty(&*owner.value.peek()) {
                Ok(text) => {
                    #[cfg(target_arch = "wasm32")]
                    if let Err(message) = download_export(&text) {
                        crate::features::notice::show(app, message);
                        return;
                    }
                    output.set(text);
                    export_source.set(Some(RequestStamp::capture(app, 0)));
                }
                Err(_) => crate::features::notice::show(
                    app,
                    "Couldn't create the keyboard shortcuts export.",
                ),
            }
            return;
        }
        let selection = if scope() == "agents" {
            BackupScope::AgentProfiles
        } else {
            if !export_bots.iter().any(|b| b.id == export_bot_id()) {
                crate::features::notice::show(app, "Choose a bot to export its chats.");
                return;
            }
            BackupScope::BotTranscripts {
                bot_id: export_bot_id(),
            }
        };
        let stamp = RequestStamp::capture(app, 0);
        busy.set(true);
        spawn(async move {
            let response = async {
                stamp
                    .source
                    .connection
                    .endpoint
                    .as_ref()
                    .map_err(Clone::clone)?
                    .export_backup(ExportRequest { scope: selection })
                    .await
            }
            .await;
            if !stamp.current(0) {
                busy.set(false);
                return;
            }
            match response {
                Ok(bundle) => match serde_json::to_string(&bundle) {
                    Ok(text) => {
                        #[cfg(target_arch = "wasm32")]
                        if let Err(message) = download_export(&text) {
                            crate::features::notice::show(app, message);
                        }
                        output.set(text);
                        export_source.set(Some(stamp));
                    }
                    Err(_) => crate::features::notice::show(
                        app,
                        "Couldn't create the export. Nothing was copied.",
                    ),
                },
                Err(_) => crate::features::notice::show(app, "The export didn't finish."),
            }
            busy.set(false);
        });
    };
    let bots_for_import = bots.clone();
    let make_preview = move |_| {
        if !active || busy() || unknown() || file_reading() || shortcut_import_pending() {
            return;
        }
        shortcut_preview.set(None);
        let request = match draft.peek().as_ref() {
            Some(Ok(ImportDraft::Shortcuts(after))) => {
                let Some(owner) = shortcuts.filter(|o| (o.ready)() && !(o.saving)()) else {
                    crate::features::notice::show(app, "Keyboard shortcuts aren't available yet.");
                    return;
                };
                shortcut_preview.set(Some(ShortcutPreview {
                    before: owner.value.peek().clone(),
                    after: after.clone(),
                    text: input(),
                }));
                preview.set(None);
                return;
            }
            Some(Ok(ImportDraft::Backup(backup))) => {
                let destination = import_bot_id();
                let destination = (bots_current
                    && bots_for_import.iter().any(|bot| bot.id == destination))
                .then_some(destination);
                match preview_request(backup.clone(), destination) {
                    Ok(request) => request,
                    Err(message) => {
                        crate::features::notice::show(app, message);
                        return;
                    }
                }
            }
            Some(Err(message)) => {
                crate::features::notice::show(app, *message);
                return;
            }
            None => return,
        };
        generation += 1;
        let stamp = RequestStamp::capture(app, generation());
        busy.set(true);
        result.set(None);
        spawn(async move {
            let response = async {
                stamp
                    .source
                    .connection
                    .endpoint
                    .as_ref()
                    .map_err(Clone::clone)?
                    .preview_import(request)
                    .await
            }
            .await;
            if !stamp.current(generation()) {
                busy.set(false);
                return;
            }
            match response {
                Ok(value) => {
                    preview.set(Some(value));
                    source.set(Some(stamp));
                    unknown.set(false);
                }
                Err(_) => crate::features::notice::show(
                    app,
                    "This file can't be imported. Nothing was changed.",
                ),
            }
            busy.set(false);
        });
    };
    let apply = move |_| {
        if !active || busy() || file_reading() || shortcut_import_pending() {
            return;
        }
        if let Some(value) = shortcut_preview() {
            if unknown() {
                return;
            }
            let Some(owner) = shortcuts else {
                return;
            };
            if !value.current(&input(), &owner.value.peek()) || !(owner.ready)() || (owner.saving)()
            {
                crate::features::notice::show(app, "Preview the shortcuts again.");
                return;
            }
            shortcut_import_pending.set(owner.change(
                value.after,
                platform,
                app.into(),
                shortcut_failed,
            ));
            return;
        }
        if !current {
            return;
        }
        let Some(value) = preview() else {
            return;
        };
        if !value.ready(&decisions()) {
            return;
        }
        generation += 1;
        let stamp = RequestStamp::capture(app, generation());
        // Retain the preview and footer during this write, but bind them to
        // its new generation and the same runtime as the request.
        source.set(Some(stamp.clone()));
        busy.set(true);
        let observing = unknown();
        let request = value.apply_request(&decisions(), observing);
        spawn(async move {
            let response = async {
                stamp
                    .source
                    .connection
                    .endpoint
                    .as_ref()
                    .map_err(Clone::clone)?
                    .apply_import(request)
                    .await
            }
            .await;
            if !stamp.current(generation()) {
                busy.set(false);
                return;
            }
            source.set(Some(stamp));
            let outcome = if observing && response.is_err() {
                ImportOutcome::Unknown
            } else {
                ImportOutcome::classify(response)
            };
            let message = outcome.message();
            match outcome {
                ImportOutcome::Imported(value) => {
                    if !value.new_chat_ids.is_empty() {
                        app.with_mut(crate::features::projects::state::invalidate_chat_list_epoch);
                    }
                    if !value.imported_agent_ids.is_empty() {
                        crate::features::configuration::reload(app);
                    }
                    result.set(message);
                    preview.set(None);
                    unknown.set(false);
                    import_open.set(false);
                }
                ImportOutcome::Refused => {
                    unknown.set(false);
                    if let Some(message) = message {
                        crate::features::notice::show(app, message);
                    }
                }
                ImportOutcome::Unknown => {
                    unknown.set(true);
                    result.set(None);
                    app.with_mut(crate::features::projects::state::invalidate_chat_list_epoch);
                }
            }
            busy.set(false);
        });
    };
    let copying = clipboard.clone();
    let copy = move |_| {
        if !active || !export_current {
            return;
        }
        let text = output();
        let writing = copying.write(text);
        spawn(async move {
            if writing.await.is_err() {
                crate::features::notice::show(
                    app,
                    "Copy didn't finish. Choose a smaller export and try again.",
                );
            }
        });
    };
    let show_download = export_current && !output.read().is_empty();
    let download = if show_download && (compact || cfg!(not(target_arch = "wasm32"))) {
        let class = if compact {
            "kanto-button mt-2 inline-flex"
        } else {
            "sk-btn"
        };
        {
            let href = export_url(&output.read());
            rsx! {
                a { class, href, download: "kanto-export.json", "Download export" }
            }
        }
    } else {
        rsx! {}
    };
    if !compact {
        return rsx! {
            desktop::DesktopBackup {
                app, active, bots, bots_current, scope, export_bot_id, import_bot_id, input, import_open, input_name, file_reading, download, show_download,
                importing_chats, export_current,
                set_input: move |text: String| {
                    draft.set((!text.is_empty()).then(|| ImportDraft::parse(&text, platform)));
                    input.set(text);
                },
                preview, decisions, shortcut_preview, result, generation, busy, unknown, current, shortcut_import_pending,
                shortcuts: shortcuts.is_some(),
                export: EventHandler::new(export),
                make_preview: EventHandler::new(make_preview),
                apply: EventHandler::new(apply),
            }
        };
    }
    rsx! {
        section {class:"settings-backup",aria_label:"Import and export",
            h2 {class:"mb-2 text-xs font-medium text-kanto-muted","Export"}
            div {class:"rounded-xl border border-kanto-border bg-kanto-panel px-3",
                label {class:"kanto-setting-row border-b border-kanto-border",span {class:"settings-row-icon settings-desktop-icon",crate::features::settings_controls::SettingsMenuIcon {name:"download"}} span {class:"flex-1","What to export"} select {class:"kanto-field",value:scope(),disabled:!active||busy(),onchange:move |event:FormEvent|scope.set(event.value()),option {value:"agents","Agent profiles"} option {value:"transcripts","Bot chats"} if shortcuts.is_some() { option {value:"shortcuts","Keyboard shortcuts"} }}}
                if scope()=="transcripts" {
                    Button {class:"kanto-button mt-2",disabled:!active||busy()||unknown(),onclick:move |_|refresh_bots += 1,"Load bots"}
                    label {class:"kanto-setting-row",span {"Bot"} select {class:"kanto-field",value:export_bot_id(),disabled:!active||busy()||!bots_current,onchange:move |event:FormEvent|export_bot_id.set(event.value()),option {value:"","Choose a bot"} for bot in bots.iter(){option {value:bot.id.clone(),"{bot.name}"}}}}
                }
                div {class:"kanto-setting-row",
                    span {class:"grid gap-1",span {"Download export"} small {class:"text-xs text-kanto-muted","Leaves out sign-ins, secrets and drafts"}}
                    Button {class:"kanto-button",disabled:!active||busy()||unknown(),onclick:export,"Export"}
                }
            }
            if show_download {
                p {class:"mt-3 text-xs text-kanto-muted","{output.read().len()} bytes · not encrypted, keep it private"}
                {download}
                if crate::platform::clipboard::can_copy_text(&output.read()) {
                    details { class: "settings-release-more", summary { "Copy export instead" }
                        Button { class: "kanto-button mt-2", disabled: !active, onclick: copy, "Copy JSON" }
                    }
                }
            }
            h2 {class:"mb-2 mt-7 text-xs font-medium text-kanto-muted","Import"}
            div {class:"kanto-setting-row rounded-xl border border-kanto-border bg-kanto-panel px-3",
                span {class:"settings-row-icon settings-desktop-icon",crate::features::settings_controls::SettingsMenuIcon {name:"file-code"}}
                span {class:"grid gap-1",span {class:"text-[13px] font-medium","Import an export"} small {class:"text-xs text-kanto-muted","Agent profiles, bot chats or keyboard shortcuts"}}
                if let Some(message) = result().filter(|_| current) { span {role:"status",class:"text-xs text-kanto-muted","{message}"} }
                Button {class:"kanto-button",disabled:!active || busy() || file_reading(),onclick:move |_| import_open.set(true),"Import"}
            }
            if import_open() {
            crate::features::dialogs::SettingsDialog {title:if compact {"Import an export"} else {"Import file"},desktop:!compact,blocked:busy() || file_reading() || shortcut_import_pending(),on_close:move |_|import_open.set(false),
            form {class:"sk-file",onsubmit:move |e:FormEvent|e.prevent_default(),
                input {r#type:"hidden",name:crate::features::attachments::acquisition::RETURN_TICKET,value:input_name()}
                label {class:"kanto-button sk-file-button","Choose file",
                    Input {class:"sr-only",r#type:"file",aria_label:"Import file",name:input_name(),accept:".json,application/json",disabled:!active || busy() || unknown() || file_reading() || input_name().is_none(),
                        onchange:move |event:FormEvent| {
                            use crate::features::attachments::acquisition;
                            if !active || busy() || unknown() || file_reading() { return; }
                            let Some(name)=input_name() else { return; };
                            let Some(mut files)=acquisition::returned_files(&event,&name) else { return; };
                            input_name.set(Some(acquisition::input_name()));
                            if files.is_empty() { return; }
                            if files.len()!=1 {crate::features::notice::show(app, "Choose one export file.");return;}
                            let file=files.remove(0);
                            if file.size()>MAX_BACKUP_BYTES as u64 {crate::features::notice::show(app, BACKUP_TOO_LARGE);return;}
                            let chosen = file.name();
                            let stamp=RequestStamp::capture(app,generation());
                            file_reading.set(true);
                            spawn(async move {
                                let read=file.read_string().await;
                                file_reading.set(false);
                                if !stamp.current(generation()) {return;}
                                match read {
                                    Ok(text) if text.len()<=MAX_BACKUP_BYTES => {
                                        draft.set(Some(ImportDraft::parse(&text, platform)));
                                        input.set(text);
                                        filename.set(chosen);
                                        paste.set(false);
                                        preview.set(None);
                                        shortcut_preview.set(None);
                                    },
                                    _=>crate::features::notice::show(app, "Could not read the export file as UTF-8 JSON (up to 8 MiB)."),
                                }
                            });
                        }
                    }
                }
                span {class:"sk-file-name", if file_reading() {crate::components::shared::loading::LoadingMark { label: "Reading file" }} else if filename().is_empty() {"No file"} else {"{filename}"} }
            }
            if importing_chats {
            Button {class:"kanto-button mt-2",disabled:!active||busy()||unknown(),onclick:move |_|refresh_bots += 1,"Load bots for chat import"}
            label {class:"kanto-setting-row",span {"Add chats to"} select {class:"kanto-field",value:import_bot_id(),disabled:!active||busy()||!bots_current||unknown(),onchange:move |event:FormEvent|{import_bot_id.set(event.value());preview.set(None);},option {value:"","Choose a bot"} for bot in bots.iter(){option {value:bot.id.clone(),"{bot.name}"}}}}
            }
            Button {class:"kanto-button", r#type:"button", aria_expanded:paste(), onclick:move |_| paste.toggle(), "Paste JSON"}
            if paste() {
                textarea {class:"kanto-field mt-2 w-full min-h-32 resize-none",aria_label:"Portable backup JSON to import",value:input(),disabled:!active||busy()||unknown()||file_reading(),oninput:move |event:FormEvent| {
                    let text = event.value();
                    if text.len() > MAX_BACKUP_BYTES {
                        crate::features::notice::show(app, BACKUP_TOO_LARGE);
                        return;
                    }
                    preview.set(None);
                    shortcut_preview.set(None);
                    draft.set((!text.is_empty()).then(|| ImportDraft::parse(&text, platform)));
                    input.set(text);
                    filename.set(String::new());
                }}
            }
            div {class:"mt-3 flex flex-wrap gap-2",
                Button {class:"kanto-button",disabled:!active||busy()||file_reading()||input().is_empty()||unknown(),onclick:make_preview,"Preview"}
                Button {class:"kanto-button",disabled:!active||busy()||unknown(),onclick:move |_|{input.set(String::new());filename.set(String::new());draft.set(None);preview.set(None);shortcut_preview.set(None);},"Clear"}
            }
            if let Some(value)=shortcut_preview() {
                div {class:"mt-4 rounded-xl border border-kanto-border bg-kanto-panel p-3",
                    p {"Keyboard shortcuts"}
                    p {class:"text-xs text-kanto-muted","Replaces this device's custom shortcuts."}
                    if value.text != input() {p {role:"status","The file changed. Preview again."}}
                    Button {class:"kanto-button sk-busy-control",disabled:!active || busy() || shortcut_import_pending() || value.text != input(),aria_busy:shortcut_import_pending(),onclick:apply,
                        crate::features::settings::kit::BusyLabel { label: "Import", busy: shortcut_import_pending() }
                    }
                }
            }
            if let Some(value)=preview().filter(|_| current) {
                    div {class:"mt-4 border-t border-kanto-border pt-3",
                        p { {preview_count(value.items, value.messages)} }
                        if let Some(reason) = value.blocked_reason.as_ref() {
                            p {role:"alert",class:"text-xs text-kanto-danger","{reason}"}
                        }
                        for collision in value.collisions.iter() {
                            ImportConflictChoices { collision: collision.clone(), decisions, compact: true, disabled: !active || busy() || unknown() || !value.can_apply }
                        }
                        Button {class:"kanto-button mt-3 sk-busy-control",disabled:!active||busy()||!value.ready(&decisions()),aria_busy:busy(),onclick:apply,
                            crate::features::settings::kit::BusyLabel { label: if unknown() { "See what was imported" } else { "Import" }, busy: busy() }
                        }
                    }
            }
            }
            }
            p {class:"mt-7 text-xs text-kanto-muted","This isn't a full restore. Providers, other settings and attachments aren't included."}
        }
    }
}
mod desktop;

#[derive(Clone)]
struct ShortcutPreview {
    before: crate::features::shortcuts::Bindings,
    after: crate::features::shortcuts::Bindings,
    text: String,
}
impl ShortcutPreview {
    fn current(&self, text: &str, before: &crate::features::shortcuts::Bindings) -> bool {
        self.text == text && self.before == *before
    }
}
fn export_url(text: &str) -> String {
    format!(
        "data:application/json;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(text.as_bytes())
    )
}
#[cfg(target_arch = "wasm32")]
fn download_export(text: &str) -> Result<(), &'static str> {
    use wasm_bindgen::JsCast;
    let document = web_sys::window()
        .and_then(|w| w.document())
        .ok_or("Could not start the download. Use Download export below.")?;
    let link = document
        .create_element("a")
        .map_err(|_| "Could not create the download.")?;
    link.set_attribute("href", &export_url(text))
        .map_err(|_| "Could not prepare the download.")?;
    link.set_attribute("download", "kanto-export.json")
        .map_err(|_| "Could not name the download.")?;
    let link = link
        .dyn_into::<web_sys::HtmlElement>()
        .map_err(|_| "Could not start the download.")?;
    let body = document.body().ok_or("Could not start the download.")?;
    body.append_child(&link)
        .map_err(|_| "Could not start the download.")?;
    link.click();
    link.remove();
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shortcut_file_roundtrip_uses_conflict_validation_and_rejects_a_changed_preview() {
        use crate::features::shortcuts::{Bindings, Chord};
        use kanto_frontend_shared::commands::shortcuts::{ShortcutAction, ShortcutPlatform};
        let platform = ShortcutPlatform::WindowsLinux;
        let bindings = Bindings::default()
            .changed(
                ShortcutAction::NewChat,
                Some(0),
                Some(Chord {
                    key: "j".into(),
                    control: true,
                    meta: false,
                    alt: true,
                    shift: false,
                }),
                platform,
            )
            .unwrap();
        let text = serde_json::to_string_pretty(&bindings).unwrap();
        let after = Bindings::parse(&text, platform).unwrap();
        assert_eq!(
            after.chords(ShortcutAction::NewChat, platform),
            bindings.chords(ShortcutAction::NewChat, platform)
        );
        let preview = ShortcutPreview {
            before: Bindings::default(),
            after,
            text: text.clone(),
        };
        assert!(preview.current(&text, &Bindings::default()));
        assert!(!preview.current(&(text + " "), &Bindings::default()));
        assert!(!preview.current(&preview.text, &bindings));
        assert!(Bindings::parse(r#"{"secret":"not a keymap"}"#, platform).is_err());
    }
    #[test]
    fn download_preserves_exact_export_bytes() {
        let text = "日本語\r\n🦀";
        let url = export_url(text);
        let encoded = url.strip_prefix("data:application/json;base64,").unwrap();
        assert_eq!(
            base64::engine::general_purpose::STANDARD
                .decode(encoded)
                .unwrap(),
            text.as_bytes()
        );
    }
    #[test]
    fn definite_import_refusals_allow_a_fresh_preview_but_lost_responses_do_not() {
        assert!(import_apply_refused(&ClientError::Conflict));
        assert!(import_apply_refused(&ClientError::Rejected(410)));
        assert!(!import_apply_refused(&ClientError::Offline));
        assert!(!import_apply_refused(&ClientError::Rejected(503)));
        assert!(!import_apply_refused(&ClientError::InvalidResponse));
    }
    #[test]
    fn backup_import_feedback_reports_applied_refused_and_unknown_results() {
        let applied = ImportResult {
            preview_id: "preview".into(),
            expected_revision: 1,
            decisions: Vec::new(),
            outcome: MaintenanceOutcome::Applied,
            new_chat_ids: vec![7],
            imported_agent_ids: vec!["disabled-agent".into()],
            verified: true,
        };
        let success = ImportOutcome::classify(Ok(applied.clone()));
        assert_eq!(
            success.message().as_deref(),
            Some("Imported 1 chat and 1 agent")
        );
        let mut single = applied.clone();
        single.imported_agent_ids.clear();
        assert_eq!(
            ImportOutcome::Imported(single).message().as_deref(),
            Some("Imported 1 chat")
        );
        let mut agents = applied.clone();
        agents.new_chat_ids.clear();
        agents
            .imported_agent_ids
            .push("another-disabled-agent".into());
        assert_eq!(
            ImportOutcome::Imported(agents).message().as_deref(),
            Some("Imported 2 agents")
        );
        assert!(matches!(success, ImportOutcome::Imported(value) if value == applied));
        let refused = ImportOutcome::classify(Err(ClientError::Conflict));
        assert_eq!(refused.message().as_deref(), Some("Couldn't import"));
        let unknown = ImportOutcome::classify(Err(ClientError::Offline));
        assert_eq!(unknown.message(), None);
    }

    #[test]
    fn failed_prerequisite_read_keeps_previous_bot_choices() {
        fn scene() -> Element {
            let app = use_signal(AppState::default);
            let previous = RequestStamp::capture(app, 1);
            let bot: Bot = serde_json::from_value(serde_json::json!({
                "id": "bot", "name": "Helper", "icon": "", "instructions": "", "agent_id": "",
                "provider": "", "model": "", "thinking_variant": "", "created_at": 0
            }))
            .unwrap();
            let mut choices = Some((previous, vec![bot.clone()]));
            accept_bots(
                &mut choices,
                RequestStamp::capture(app, 2),
                Err(ClientError::Offline),
            );
            let (stamp, bots) = choices.unwrap();
            assert_eq!(stamp.generation, 1);
            assert_eq!(bots, vec![bot]);
            rsx! {}
        }
        VirtualDom::new(scene).rebuild_in_place();
    }

    #[test]
    fn compact_boundary_export_can_be_parsed_for_import() {
        let mut bundle = PortableBackup {
            format_version: 1,
            exported_at: 1,
            data: PortableData::Transcripts(vec![PortableChat {
                source_id: 1,
                title: "Boundary".into(),
                messages: vec![PortableMessage {
                    role: PortableRole::Assistant,
                    text: String::new(),
                    created_at: "now".into(),
                }],
            }]),
            sha256: "a".repeat(64),
            exclusions: Vec::new(),
        };
        let overhead = serde_json::to_string(&bundle).unwrap().len();
        if let PortableData::Transcripts(chats) = &mut bundle.data {
            chats[0].messages[0].text = "x".repeat(MAX_BACKUP_BYTES - overhead);
        }
        let text = serde_json::to_string(&bundle).unwrap();
        assert_eq!(text.len(), MAX_BACKUP_BYTES);
        assert!(serde_json::to_string_pretty(&bundle).unwrap().len() > MAX_BACKUP_BYTES);
        assert_eq!(
            preview_request(parse_import(&text).unwrap(), Some("bot".into()))
                .unwrap()
                .backup,
            bundle
        );
        assert_eq!(
            parse_import(&(text + " ")).unwrap_err(),
            "That file is over 8 MiB."
        );
    }

    #[test]
    fn rejected_import_never_normalizes_or_replaces_mounted_input() {
        let input = "\r\n日本語 e\u{301} 👩🏽‍💻\n".to_owned();
        let before = input.as_bytes().to_vec();
        assert!(parse_import(&input).is_err());
        assert_eq!(input.as_bytes(), before);
    }
    #[test]
    fn credential_payload_is_not_an_ordinary_import() {
        let value = r#"{"format_version":1,"exported_at":1,"data":{"agent_profiles":[]},"sha256":"not-real","exclusions":[],"credentials":{"token":"private"}}"#;
        assert!(parse_import(value).is_err());
    }
}
