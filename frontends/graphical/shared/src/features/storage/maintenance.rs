//! Measured usage and previewed cleanup through the existing runtime owner.
use crate::primitives::controls::{Button, Div, Input};
use crate::{
    features::{
        draft::{Activity, Edit},
        run_view,
        settings_services::{write_settled, RequestOwner},
    },
    models::AppState,
};
use dioxus::prelude::*;
use kanto_client::connection::ClientError;
use kanto_contracts::data_maintenance::*;

// Shared with Diagnostics; this is an ORIGINAL source, never today's epoch on
// an old reply. Callers separately freshly validate its RequestOwner.
#[derive(Clone)]
pub(crate) struct RequestStamp {
    pub source: run_view::Source,
    pub generation: u64,
}
impl RequestStamp {
    pub fn capture(app: Signal<AppState>, generation: u64) -> Self {
        Self {
            source: run_view::capture(app),
            generation,
        }
    }
    pub fn current(&self, generation: u64) -> bool {
        self.generation == generation && self.source.runtime_current()
    }
}
fn measured(value: &ByteMeasurement) -> String {
    match value.bytes {
        Some(bytes) => format!(
            "{bytes} bytes{}, observed {}, {}",
            if value.complete {
                ""
            } else {
                " (partial lower bound)"
            },
            value.observed_at,
            value.explanation
        ),
        None => format!("Not measured, {}", value.explanation),
    }
}
fn compact_bytes(value: &ByteMeasurement) -> String {
    let Some(bytes) = value.bytes else {
        return "Not measured".into();
    };
    format!(
        "{}{}",
        if value.complete { "" } else { "At least " },
        size(u128::from(bytes))
    )
}
/// A byte count in the largest unit that keeps it above one.
fn size(bytes: u128) -> String {
    if bytes < 1024 {
        return format!("{bytes} {}", if bytes == 1 { "byte" } else { "bytes" });
    }
    let (amount, unit) = if bytes >= 1024 * 1024 * 1024 {
        (bytes as f64 / (1024.0 * 1024.0 * 1024.0), "GB")
    } else if bytes >= 1024 * 1024 {
        (bytes as f64 / (1024.0 * 1024.0), "MB")
    } else {
        (bytes as f64 / 1024.0, "KB")
    };
    format!("{amount:.1} {unit}")
}
#[derive(Clone)]
struct Flight {
    id: Edit,
    owner: RequestOwner,
    edit: Edit,
    revision: i64,
    intent: Intent,
}
#[derive(Clone)]
enum Intent {
    Retention(SaveRetentionRequest),
    Preview(CleanupPreviewRequest),
    Apply(ApplyCleanupRequest),
    Cancel(ApplyCleanupRequest),
}
#[derive(Default)]
pub(crate) struct MaintenanceEditor {
    owner: Option<RequestOwner>,
    usage: Option<StorageUsageView>,
    preview: Option<CleanupPreview>,
    result: Option<CleanupResult>,
    days: String,
    activity: Activity,
    dirty: bool,
    flight: Option<Flight>,
    read: Option<Edit>,
    error: Option<String>,
}
impl MaintenanceEditor {
    fn owns(&self, flight: &Flight) -> bool {
        self.flight.as_ref().is_some_and(|f| f.id == flight.id)
    }
    fn current(&self, flight: &Flight) -> bool {
        self.owns(flight)
            && self
                .usage
                .as_ref()
                .is_some_and(|u| u.retention.revision == flight.revision)
            && match &flight.intent {
                Intent::Apply(r) | Intent::Cancel(r) => self
                    .preview
                    .as_ref()
                    .is_some_and(|p| p.id == r.preview_id && p.revision == r.expected_revision),
                _ => true,
            }
    }
}
fn refresh(mut editor: Signal<MaintenanceEditor>, owner: RequestOwner) {
    if !owner.current() || editor.peek().read.is_some() {
        return;
    }
    let read = Edit::default();
    let edit = editor.peek().activity.edit.clone();
    let operation = editor.peek().flight.as_ref().map(|f| f.id.clone());
    let revision = editor.peek().usage.as_ref().map(|u| u.retention.revision);
    editor.write().read = Some(read.clone());
    owner.clone().spawn(async move {
        let fence=||editor.try_peek().is_ok_and(|e|e.read.as_ref()==Some(&read) && e.activity.accepts(&edit) && e.flight.as_ref().map(|f|f.id.clone())==operation && e.usage.as_ref().map(|u|u.retention.revision)==revision);
        let response=async {
            owner.revalidate().await?;if !fence(){return Err(ClientError::StaleContext);}
            let result=owner.endpoint()?.storage_usage().await;
            owner.revalidate().await.map_err(|_|ClientError::StaleContext)?;
            if !owner.current() || !fence(){return Err(ClientError::StaleContext);}result
        }.await;
        let current=owner.current() && fence();
        if editor.try_peek().is_err(){return;}
        editor.with_mut(|e|{
            if e.read.as_ref() != Some(&read) {
                return;
            }
            e.read = None;
            // A write that settled during this read already set its own feedback.
            if e.flight.as_ref().map(|f| &f.id) != operation.as_ref() {
                return;
            }
            if !current {
                e.error = Some("Usage could not be loaded. Your edits and preview were kept.".into());
                return;
            }
            match response {
                Ok(value) if value.retention.revision>0 && (1..=3650).contains(&value.retention.usage_cache_days) && revision.is_none_or(|r|value.retention.revision>=r)=>{
                    // During Unknown this is only observation. It cannot change
                    // the captured policy/preview or settle an original write.
                    if e.flight.is_some(){e.error=Some("Usage was loaded, but the earlier change is still waiting for a result.".into());return;}
                    if !e.dirty && !e.activity.composing{e.days=value.retention.usage_cache_days.to_string();}
                    e.usage=Some(value);e.error=None;
                },
                _=>e.error=Some("Could not load usage; your data and edits were kept.".into()),
            }
        });
    });
}
fn submit(mut editor: Signal<MaintenanceEditor>, owner: RequestOwner, intent: Intent) {
    if !owner.current()
        || editor.peek().flight.is_some()
        || editor.peek().read.is_some()
        || editor.peek().activity.composing
    {
        return;
    }
    let Some(revision) = editor.peek().usage.as_ref().map(|u| u.retention.revision) else {
        return;
    };
    let flight = Flight {
        id: Default::default(),
        owner,
        edit: editor.peek().activity.edit.clone(),
        revision,
        intent,
    };
    editor.write().flight = Some(flight.clone());
    let notices = crate::features::notice::current_notices();
    // Drops this flight and says the change never started.
    let unsent = move |mut editor: Signal<MaintenanceEditor>, flight: &Flight| {
        if editor.with_mut(|e| e.owns(flight) && e.flight.take().is_some()) {
            notices.show("The change could not start; your edits and preview were kept.");
        }
    };
    flight.owner.clone().spawn(async move {
        let fresh=flight.owner.revalidate().await;
        if editor.try_peek().is_err(){return;}
        if fresh.is_err() || !editor.try_peek().is_ok_and(|e|e.current(&flight) && e.activity.accepts(&flight.edit)) {
            unsent(editor, &flight);return;
        }
        let endpoint=match flight.owner.endpoint(){Ok(endpoint)=>endpoint,Err(_)=>{unsent(editor, &flight);return;}};
        let response=match &flight.intent {
            Intent::Retention(r)=>endpoint.save_retention(r.clone()).await.map(Reply::Retention),
            Intent::Preview(r)=>endpoint.preview_cleanup(r.clone()).await.map(Reply::Preview),
            Intent::Apply(r)=>endpoint.apply_cleanup(r.clone()).await.map(Reply::Cleanup),
            Intent::Cancel(r)=>endpoint.cancel_cleanup(r.clone()).await.map(Reply::Cleanup),
        };
        let fresh=flight.owner.revalidate().await;
        if editor.try_peek().is_err(){return;}
        let failure: Option<&str> = editor.with_mut(|e|{
            if !e.owns(&flight){return None;}
            if fresh.is_err() || !flight.owner.current() || !e.current(&flight){return Some("The change may have gone through; your edits and preview were kept.");}
            match response {
                Ok(Reply::Retention(policy)) if matches!(&flight.intent,Intent::Retention(r) if policy.revision==r.expected_revision.saturating_add(1) && policy.usage_cache_days==r.usage_cache_days)=>{
                    if let Some(u)=&mut e.usage{u.retention=policy;}if e.activity.accepts(&flight.edit){e.dirty=false;}e.preview=None;e.flight=None;None
                },
                Ok(Reply::Preview(preview)) if matches!(&flight.intent,Intent::Preview(r) if preview.retention_revision==r.expected_retention_revision && preview.revision>0 && !preview.id.is_empty())=>{e.preview=Some(preview);e.result=None;e.flight=None;None},
                Ok(Reply::Cleanup(result))
                    if result.outcome != MaintenanceOutcome::Unknown
                        && matches!(&flight.intent, Intent::Apply(r) | Intent::Cancel(r) if result.preview_id == r.preview_id) =>
                {
                    e.result = Some(result);
                    e.preview = None;
                    e.flight = None;
                    None
                },
                Err(ClientError::Rejected(410))=>{e.preview=None;e.flight=None;Some("This cleanup preview expired. Create a fresh preview.")},
                Err(ref error) if maintenance_refused(error)=>{e.flight=None;Some("The server refused the change; your edits and preview were kept.")},
                _=>Some("Couldn't confirm the result."),
            }
        });
        if let Some(message) = failure {
            notices.show(message);
        }
    });
}
fn maintenance_refused(error: &ClientError) -> bool {
    write_settled::<()>(&Err(error.clone()))
        || matches!(error, ClientError::Rejected(410 | 423 | 429))
}

mod desktop;

enum Reply {
    Retention(RetentionPolicy),
    Preview(CleanupPreview),
    Cleanup(CleanupResult),
}
#[component]
pub(crate) fn StorageMaintenancePanel(
    app: Signal<AppState>,
    #[props(default = true)] active: bool,
    #[props(default)] editor: Option<Signal<MaintenanceEditor>>,
    #[props(default)] storage_path: String,
    #[props(default = true)] memory_local: bool,
    #[props(default = true)] compact: bool,
    #[props(default)] external: bool,
) -> Element {
    let local = use_signal(MaintenanceEditor::default);
    let mut options_open = use_signal(|| false);
    let mut editor = editor
        .or_else(try_consume_context::<Signal<MaintenanceEditor>>)
        .unwrap_or(local);
    if editor.peek().owner.is_none() {
        editor.write().owner = Some(RequestOwner::runtime(run_view::capture(app)));
    }
    let _context = {
        let state = app.read();
        (
            state.runtime.selection_epoch.clone(),
            state.auth.selection_epoch.clone(),
            state.chat_sessions.authority.clone(),
        )
    };
    let owner = editor.peek().owner.as_ref().unwrap().clone();
    let current = owner.current();
    let load_owner = owner.clone();
    use_effect(use_reactive!(|active| {
        if active
            && editor.peek().usage.is_none()
            && editor.peek().read.is_none()
            && editor.peek().error.is_none()
        {
            refresh(editor, load_owner.clone());
        }
    }));
    if !compact {
        return rsx! { desktop::DesktopStorage { editor, active, storage_path, memory_local, external } };
    }
    let value = editor.read();
    let busy = value.flight.is_some();
    let reading = value.read.is_some();
    let refresh_owner = owner.clone();
    let retention_owner = owner.clone();
    let preview_owner = owner.clone();
    let apply_owner = owner.clone();
    let cancel_owner = owner;
    rsx! {
        section {aria_label:"Storage",
            Div {class:"overflow-hidden rounded-xl border border-kanto-border bg-kanto-panel",
                StorageFact {label:"Database size",icon:Some("storage"),on_open:move |_|options_open.set(true),value:value.usage.as_ref().map(|u|compact_bytes(&u.sqlite)).unwrap_or_default()}
                StorageFact {label:"Attachments",icon:Some("files"),value:storage_path}
                if memory_local {StorageFact {label:"Memory index",icon:Some("memory"),value:"Local"}}
                if let Some(usage)=&value.usage {
                    StorageFact {label:"Files",value:compact_bytes(&usage.local_files)}
                    StorageFact {label:"Saved items",value:usage.saved_count.to_string()}
                }
            }
            if let Some(usage)=&value.usage {p {class:"mt-2 text-[11px] text-kanto-muted","Manual cleanup can remove usage snapshots and provider response events older than {usage.retention.usage_cache_days} days."}}
            if let Some(message)=value.error.clone(){p {role:"alert",class:"mt-3 text-xs text-kanto-danger","{message}"}}
            if active && options_open() {
            crate::features::dialogs::SettingsDialog {title:"Storage options",blocked:busy || value.activity.composing,on_close:move |_|options_open.set(false),
            p {class:"mt-2 text-xs text-kanto-muted","Measuring needs administrator access."}
            Button {class:"kanto-button mt-3",disabled:!active || !current || reading,onclick:move |_|refresh(editor,refresh_owner.clone()),"Refresh"}
            if let Some(message)=value.error.clone(){p {role:"alert",class:"mt-3 text-xs text-kanto-danger","{message}"}}
            if busy {p {role:"status","Another change is still running."}}
            Div {hidden:!current,inert:(!current).then_some(""),
                if let Some(usage)=value.usage.clone(){
                    dl {class:"mt-3 text-sm",dt {"Database"} dd {"{measured(&usage.sqlite)}"} dt {"Write-ahead log"} dd {"{measured(&usage.wal)}"} dt {"Shared memory"} dd {"{measured(&usage.shared_memory)}"} dt {"Local files"} dd {"{measured(&usage.local_files)}"} dt {"Attachments"} dd {"{usage.attachment_count} attachments, {usage.attachment_stored_bytes} bytes stored, {usage.saved_count} saved items"}}
                    Div {oncompositionstart:move |_|editor.write().activity.composition(true),oncompositionend:move |_|editor.write().activity.composition(false),
                        label {class:"kanto-setting-row kanto-setting-stack",span {"Cleanup age for usage snapshots and provider response events (days)"}
                            Input {class:"kanto-field",r#type:"number",min:"1",max:"3650",value:value.days.clone(),disabled:!active,oninput:move |event:FormEvent|editor.with_mut(|e|{e.days=event.value();e.dirty=true;e.activity.edited();})}
                        }
                    }
                    p {class:"text-xs text-kanto-muted","Cleanup removes old usage snapshots and stored provider response events, not chats or files."}
                    div {class:"mt-3 flex flex-wrap gap-2",
                        Button {class:"kanto-button",disabled:!active || busy || reading || !value.dirty || value.activity.composing,onclick:move |_|{
                            let Some(days)=editor.peek().days.parse::<u16>().ok().filter(|d|(1..=3650).contains(d)) else{crate::features::notice::show(app,"Enter 1–3650 days; your input was kept.");return;};
                            let Some(revision)=editor.peek().usage.as_ref().map(|u|u.retention.revision)else{return;};submit(editor,retention_owner.clone(),Intent::Retention(SaveRetentionRequest {expected_revision:revision,usage_cache_days:days}));
                        },"Save retention"}
                        Button {class:"kanto-button",disabled:!active || busy || !value.dirty || value.activity.composing,onclick:move |_|editor.with_mut(|e|if e.flight.is_none() && !e.activity.composing{if let Some(u)=&e.usage{e.days=u.retention.usage_cache_days.to_string();e.dirty=false;e.activity.edited();}}),"Discard retention edit"}
                        Button {class:"kanto-button",disabled:!active || busy || reading || value.activity.composing,onclick:move |_|{let Some(revision)=editor.peek().usage.as_ref().map(|u|u.retention.revision)else{return;};submit(editor,preview_owner.clone(),Intent::Preview(CleanupPreviewRequest {expected_retention_revision:revision,max_rows:MAX_CLEANUP_ROWS}));},"Preview cleanup"}
                    }
                    ul {class:"mt-3 text-xs text-kanto-muted",for item in usage.preservation{li {"{item}"}}}
                }
                if let Some(preview)=value.preview.clone(){
                    div {class:"mt-4 border-t border-kanto-border pt-3",h3 {"Cleanup preview"}
                        p {class:"text-sm","{preview.usage_snapshot_rows} usage snapshots, {preview.response_event_rows} provider response events, {preview.candidate_bytes} bytes, expires {preview.expires_at}"}
                        if preview.more_available {p {class:"text-xs text-kanto-muted","More items remain outside this preview."}}
                        p {class:"text-xs text-kanto-muted","The database file may not get smaller."}
                        div {class:"mt-3 flex gap-2",
                            Button {class:"kanto-button",disabled:!active || busy || reading || value.activity.composing,onclick:move |_|{let Some(p)=editor.peek().preview.clone()else{return;};submit(editor,cancel_owner.clone(),Intent::Cancel(ApplyCleanupRequest {preview_id:p.id,expected_revision:p.revision}));},"Cancel preview"}
                            Button {class:"kanto-button",disabled:!active || busy || reading || value.activity.composing || preview.candidate_rows==0,onclick:move |_|{let Some(p)=editor.peek().preview.clone()else{return;};submit(editor,apply_owner.clone(),Intent::Apply(ApplyCleanupRequest {preview_id:p.id,expected_revision:p.revision}));},"Apply this cleanup"}
                        }
                    }
                }
                if let Some(result) = value.result.clone() {
                    match result.outcome {
                        MaintenanceOutcome::Applied => rsx! {
                            p { role: "status", class: "mt-3 text-xs text-kanto-muted",
                                "{result.deleted_rows} records removed, {result.deleted_payload_bytes} bytes"
                            }
                        },
                        MaintenanceOutcome::Cancelled => rsx! {
                            p { role: "status", class: "mt-3 text-xs text-kanto-muted", "Cleanup cancelled." }
                        },
                        MaintenanceOutcome::Unknown => rsx! {},
                    }
                }
            }
            if !current {p {"The machine or session changed. Your edits weren't applied."}}
            }}
        }
    }
}
#[component]
fn StorageFact(
    label: &'static str,
    value: String,
    #[props(default)] icon: Option<&'static str>,
    #[props(default)] on_open: Option<EventHandler<()>>,
) -> Element {
    let content = rsx! {
        if let Some(icon)=icon {span {class:"grid size-7 shrink-0 place-items-center rounded-md bg-kanto-raised",crate::features::settings_controls::SettingsMenuIcon {name:icon}}}
        span {span {class:"block text-[13px] font-medium","{label}"} small {class:"block text-xs text-kanto-muted","{value}"}}
    };
    if let Some(on_open) = on_open {
        rsx! { Button {class:"settings-tool-row flex w-full items-center gap-3 border-b border-kanto-border bg-transparent text-left",aria_label:"Database size and storage options",onclick:move |_|on_open.call(()),{content}} }
    } else {
        rsx! { Div {class:"settings-tool-row flex items-center gap-3 border-b border-kanto-border",{content}} }
    }
}
#[cfg(all(test, target_os = "linux", not(target_arch = "wasm32")))]
mod paired_tests;
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compact_measurements_keep_unknown_and_partial_sizes_distinct() {
        let mut value = ByteMeasurement {
            bytes: Some(1024 * 1024),
            observed_at: 1,
            complete: true,
            explanation: String::new(),
        };
        assert_eq!(compact_bytes(&value), "1.0 MB");
        value.complete = false;
        assert_eq!(compact_bytes(&value), "At least 1.0 MB");
        value.bytes = None;
        assert_eq!(compact_bytes(&value), "Not measured");
    }
    #[test]
    fn absent_measurements_are_not_zero_usage() {
        assert!(measured(&ByteMeasurement {
            bytes: None,
            observed_at: 1,
            complete: false,
            explanation: "unavailable".into()
        })
        .starts_with("Not measured"));
    }
}
