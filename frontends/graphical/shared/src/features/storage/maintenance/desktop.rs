//! Storage on the wide layout: one card of facts. Usage history opens its
//! retention and the cleanup preview.
use super::*;
use crate::features::settings::kit::{SkCard, SkRow, SkSection};

/// The database with its write-ahead log and shared memory, as one size.
fn database(usage: &StorageUsageView) -> String {
    let parts = [&usage.sqlite, &usage.wal, &usage.shared_memory];
    let Some(main) = usage.sqlite.bytes else {
        return "Not measured".into();
    };
    let total = u128::from(main)
        + u128::from(usage.wal.bytes.unwrap_or(0))
        + u128::from(usage.shared_memory.bytes.unwrap_or(0));
    let complete = parts.iter().all(|p| p.complete && p.bytes.is_some());
    format!("{}{}", if complete { "" } else { "At least " }, size(total))
}

#[component]
pub(super) fn DesktopStorage(
    editor: Signal<MaintenanceEditor>,
    active: bool,
    storage_path: String,
    memory_local: bool,
    external: bool,
) -> Element {
    let mut history = use_signal(|| false);
    let value = editor.read();
    let fact = |text: String| rsx! { span { class: "sk-value", "{text}" } };
    let usage = value.usage.clone();
    let error = value.error.clone();
    let reading = value.read.is_some();
    let owner = value.owner.clone();
    drop(value);
    let can_retry = active && !reading && owner.as_ref().is_some_and(RequestOwner::current);
    rsx! {
        SkSection { title: "Storage",
            SkCard {
                SkRow { title: "Database",
                    end: fact(if external { "External".into() } else { usage.as_ref().map(database).unwrap_or_default() }) }
                SkRow { title: "Files", end: fact(usage.as_ref().map(|u| compact_bytes(&u.local_files)).unwrap_or_default()) }
                if let Some(usage) = &usage {
                    SkRow { title: "Saved items", end: fact(usage.saved_count.to_string()) }
                }
                SkRow { title: "Attachments", end: rsx! { span { class: "sk-value mono", title: storage_path.clone(), "{storage_path}" } } }
                if memory_local {
                    SkRow { title: "Memory index", end: fact("On this machine".into()) }
                } else {
                    SkRow { title: "Memory index", end: fact("Unsupported".into()) }
                }
                if let Some(usage) = &usage {
                    SkRow { title: "Usage history", onclick: move |_| history.set(true),
                        end: fact(format!("{} days", usage.retention.usage_cache_days)) }
                }
            }
            if let Some(message) = error.filter(|_| !history()) {
                p { role: "alert", class: "sk-alert", style: "margin-top:8px", "{message}" }
                if usage.is_none() {
                    Button { r#type: "button", class: "sk-btn ghost", disabled: !can_retry,
                        onclick: move |_| if let Some(owner) = owner.clone() { refresh(editor, owner); },
                        "Try again" }
                }
            }
        }
        if active && history() {
            UsageHistory { editor, on_close: move |_| history.set(false) }
        }
    }
}

/// Set the cleanup age, then preview and remove older snapshots and response events.
#[component]
fn UsageHistory(mut editor: Signal<MaintenanceEditor>, on_close: EventHandler<()>) -> Element {
    let notices = crate::features::notice::use_notices();
    let Some(owner) = editor.peek().owner.clone() else {
        return rsx! {};
    };
    let value = editor.read();
    let reading = value.read.is_some();
    let busy = value.flight.is_some() || reading;
    let composing = value.activity.composing;
    let dirty = value.dirty;
    let days = value.days.clone();
    let preview = value.preview.clone();
    let result = value.result.clone();
    let error = value.error.clone();
    drop(value);
    let save_owner = owner.clone();
    let save = move || {
        let parsed = editor.peek().days.trim().parse::<u16>();
        let Some(days) = parsed.ok().filter(|days| (1..=3650).contains(days)) else {
            notices.show("Use 1–3650 days.");
            return;
        };
        let Some(revision) = editor.peek().usage.as_ref().map(|u| u.retention.revision) else {
            return;
        };
        submit(
            editor,
            save_owner.clone(),
            Intent::Retention(SaveRetentionRequest {
                expected_revision: revision,
                usage_cache_days: days,
            }),
        );
    };
    let mut save_click = save.clone();
    let mut save_key = save;
    let preview_owner = owner.clone();
    let refresh_owner = owner.clone();
    let can_refresh = !reading && !composing && owner.current();
    let cleanup = move |cancel: bool| {
        let Some(p) = editor.peek().preview.clone() else {
            return;
        };
        let request = ApplyCleanupRequest {
            preview_id: p.id,
            expected_revision: p.revision,
        };
        submit(
            editor,
            owner.clone(),
            if cancel {
                Intent::Cancel(request)
            } else {
                Intent::Apply(request)
            },
        );
    };
    let cancel_preview = cleanup.clone();
    let close = move |_| {
        editor.with_mut(|e| {
            if e.flight.is_none() && !e.activity.composing {
                if let Some(u) = &e.usage {
                    e.days = u.retention.usage_cache_days.to_string();
                }
                e.dirty = false;
            }
        });
        on_close.call(());
    };
    rsx! {
        crate::features::dialogs::SettingsDialog { title: "Usage history", desktop: true, blocked: busy || composing, on_close: close,
            footer: rsx! {
                Button { r#type: "button", class: "sk-btn", disabled: !can_refresh,
                    onclick: move |_| refresh(editor, refresh_owner.clone()), "Refresh" }
                span { class: "grow" }
                if let Some(preview) = preview.clone() {
                    Button { r#type: "button", class: "sk-btn", disabled: busy, onclick: move |_| cancel_preview(true), "Cancel preview" }
                    Button { r#type: "button", class: "sk-btn primary", disabled: busy || preview.candidate_rows == 0, onclick: move |_| cleanup(false), "Clean up" }
                } else {
                    Button { r#type: "button", class: "sk-btn", disabled: busy || dirty || composing,
                        onclick: move |_| {
                            let Some(revision) = editor.peek().usage.as_ref().map(|u| u.retention.revision) else { return; };
                            submit(editor, preview_owner.clone(), Intent::Preview(CleanupPreviewRequest { expected_retention_revision: revision, max_rows: MAX_CLEANUP_ROWS }));
                        },
                        "Preview cleanup" }
                    Button { r#type: "button", class: "sk-btn primary", disabled: busy || !dirty || composing, onclick: move |_| save_click(), "Save" }
                }
            },
            div { class: "sk-form",
                oncompositionstart: move |_| editor.write().activity.composition(true),
                oncompositionend: move |_| editor.write().activity.composition(false),
                label { class: "sk-field", span { "Cleanup age for usage snapshots and provider response events (days)" }
                    Input { class: "sk-input", r#type: "number", min: "1", max: "3650", value: days, disabled: busy || preview.is_some(), aria_label: "Cleanup age for usage snapshots and provider response events (days)",
                        oninput: move |event: FormEvent| editor.with_mut(|e| { e.days = event.value(); e.dirty = true; e.activity.edited(); }),
                        onkeydown: move |event: KeyboardEvent| if event.key() == Key::Enter && !event.is_composing() { event.prevent_default(); save_key(); } }
                }
                p { class: "sk-note", "Cleanup removes old usage snapshots and stored provider response events. Chats and files stay." }
                if let Some(preview) = preview {
                    {
                        let bytes = size(u128::from(preview.candidate_bytes));
                        rsx! {
                            SkCard {
                                SkRow { title: format!("{} usage snapshots, {} provider response events", preview.usage_snapshot_rows, preview.response_event_rows),
                                    meta: if preview.more_available { format!("{bytes}, more remain after this") } else { bytes } }
                            }
                            p { class: "sk-note", "The database file may not get smaller." }
                        }
                    }
                }
                if let Some(result) = result {
                    match result.outcome {
                        MaintenanceOutcome::Applied => rsx! {
                            p { role: "status", class: "sk-note", "Removed {result.deleted_rows} records, {size(u128::from(result.deleted_payload_bytes))}" }
                        },
                        MaintenanceOutcome::Cancelled => rsx! {
                            p { role: "status", class: "sk-note", "Cleanup cancelled." }
                        },
                        MaintenanceOutcome::Unknown => rsx! {},
                    }
                }
                if let Some(message) = error { p { role: "alert", class: "sk-alert", "{message}" } }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn measured(bytes: u64) -> ByteMeasurement {
        ByteMeasurement {
            bytes: Some(bytes),
            observed_at: 1,
            complete: true,
            explanation: String::new(),
        }
    }

    #[test]
    fn wide_storage_is_one_card_of_facts_with_usage_history() {
        fn scene() -> Element {
            let editor = use_signal(|| MaintenanceEditor {
                usage: Some(StorageUsageView {
                    sqlite: measured(1024 * 1024),
                    wal: measured(32 * 1024),
                    shared_memory: measured(32 * 1024),
                    local_files: measured(256 * 1024),
                    saved_bytes: measured(0),
                    memory_index_bytes: measured(0),
                    attachment_stored_bytes: 0,
                    attachment_count: 0,
                    saved_count: 3,
                    retention: RetentionPolicy {
                        revision: 1,
                        usage_cache_days: 30,
                    },
                    preservation: Vec::new(),
                }),
                ..Default::default()
            });
            rsx! { DesktopStorage { editor, active: false, storage_path: "/var/lib/kanto/attachments", memory_local: true, external: false } }
        }
        let mut dom = VirtualDom::new(scene);
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        for text in [
            "Storage",
            "Database",
            "1.1 MB",
            "Files",
            "256.0 KB",
            "Saved items",
            "/var/lib/kanto/attachments",
            "On this machine",
            "Usage history",
            "30 days",
        ] {
            assert!(html.contains(text), "missing {text}: {html}");
        }
        let partial = StorageUsageView {
            sqlite: measured(1024),
            wal: ByteMeasurement {
                bytes: None,
                ..measured(0)
            },
            shared_memory: measured(0),
            local_files: measured(0),
            saved_bytes: measured(0),
            memory_index_bytes: measured(0),
            attachment_stored_bytes: 0,
            attachment_count: 0,
            saved_count: 0,
            retention: RetentionPolicy {
                revision: 1,
                usage_cache_days: 30,
            },
            preservation: Vec::new(),
        };
        assert_eq!(database(&partial), "At least 1.0 KB");
    }
}
