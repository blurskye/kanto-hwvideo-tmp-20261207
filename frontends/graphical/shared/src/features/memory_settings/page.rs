//! Settings › Memory on both layouts, after the mock's MemoryPanel: how agents
//! remember (bots always have both), the memory agent (its model and how it
//! searches), then what it knows, each memory forgettable. Memory folders are
//! the agents' own and are never shown here. Everything saves at once; what
//! every agent is told is in Settings › Prompts.
use super::*;
use crate::components::shared::dropdown::{Dropdown, DropdownOption};
use crate::features::conversations::composer::{RuntimePicker, RuntimePickerOption};
use crate::features::provider_catalog::state::RuntimePickerView as RuntimePickerKind;
use crate::features::settings::kit::{SkCard, SkRow, SkSaved, SkSwitch};
use kanto_contracts::memory::{
    EmbeddingDownloadProgress, MemoryIndexState, MemoryLifecycle, ReembedMemory,
};

const STYLE: &str = include_str!("../../../assets/settings-memory.css");
const FOLDER_HINT: &str =
    "The agent keeps its own memory.md and notes. memory.md is sent every session";
const AGENT_HINT: &str = "A second agent that reads every chat, learns, updates and deletes memories, and adds what matters when needed";

pub(super) struct Page {
    pub app: Signal<AppState>,
    pub editor: MemoryEditor,
    pub runtime: RequestOwner,
    pub chat_id: i64,
    pub compact: bool,
}

/// The embedding model's line while it downloads: "Downloading 40%" once the
/// size is known (each file counts the same), else "Downloading".
pub(super) fn download_meta(progress: Option<&EmbeddingDownloadProgress>) -> String {
    let percent = progress.and_then(|p| {
        let total = p.bytes_total.filter(|total| *total > 0)?;
        let files = f64::from(p.files_total.max(1));
        let current = (p.bytes_received.min(total) as f64) / (total as f64);
        let done = (f64::from(p.files_completed.min(p.files_total)) + current) / files;
        Some((done * 100.0).floor().clamp(0.0, 100.0) as u8)
    });
    percent.map_or_else(
        || "Downloading".to_owned(),
        |percent| format!("Downloading {percent}%"),
    )
}

/// How far a rebuild is: the share of its notes the index has embedded, while
/// some still wait. None once nothing waits.
pub(super) fn embedded_share(index: &MemoryIndexState) -> Option<u8> {
    let left = index.pending + index.leased;
    if left == 0 {
        return None;
    }
    let total = left + index.committed;
    Some(((index.committed * 100) / total).min(99) as u8)
}

/// "12 memories. Embed them …": the ask before embeddings go on.
pub(super) fn embed_ask(count: u64) -> String {
    let what = if count == 1 {
        "1 memory".to_owned()
    } else {
        format!("{count} memories")
    };
    format!("{what}. Embed them to search by meaning, or start over with nothing learned.")
}

/// Start over: forgets every memory in this scope, one confirmed delete each,
/// at the version just read. Stops at the first one that isn't forgotten.
async fn forget_everything(owner: RequestOwner, chat: i64) -> Result<(), ClientError> {
    const MAX_PAGES: usize = 200;
    let mut found = Vec::new();
    let mut after = None;
    for _ in 0..MAX_PAGES {
        let page = requests::export(&owner, || true, chat, after.clone()).await?;
        after = page.records.last().map(|record| record.id.clone());
        found.extend(
            page.records
                .into_iter()
                .filter(|record| record.lifecycle != MemoryLifecycle::Deleted)
                .map(|record| (record.id, record.version)),
        );
        if !page.more || after.is_none() {
            break;
        }
    }
    for (id, version) in found {
        let captured = original::capture(MemoryOperationIntent::Delete(DeleteMemory {
            chat_id: chat,
            id,
            expected_version: version,
            mutation_id: original::operation_id()?,
            confirmed: true,
        }))?;
        match requests::submit(&owner, || true, captured.submitted).await {
            requests::Attempt::Received(Ok(status))
                if !matches!(status.outcome, MemoryOperationOutcome::Refused(_)) => {}
            requests::Attempt::Received(Err(error)) | requests::Attempt::NotDispatched(error) => {
                return Err(error)
            }
            requests::Attempt::Received(Ok(_)) => return Err(ClientError::Conflict),
        }
    }
    Ok(())
}

pub(super) fn page(page: Page) -> Element {
    rsx! {
        style { dangerous_inner_html: STYLE }
        MemoryPage { app: page.app, editor: page.editor, runtime: page.runtime, chat_id: page.chat_id, compact: page.compact }
    }
}

#[component]
fn MemoryPage(
    app: Signal<AppState>,
    editor: MemoryEditor,
    runtime: RequestOwner,
    chat_id: i64,
    compact: bool,
) -> Element {
    let MemoryEditor {
        mut draft,
        descriptors,
        initialization_intent,
        initialization,
        initialization_generation,
        mut error,
        reviewed,
        review_generation,
        mut retry,
        mut known,
        mut query,
        mut query_generation,
        mut records,
        ..
    } = editor;
    // Turning embeddings on while it knows something asks first.
    let mut asking = use_signal(|| false);
    let mut clearing = use_signal(|| false);
    // "Embed them": once the picked local model is ready, what it knows is
    // embedded again; the index is then read every few seconds until done.
    let mut embed_wanted = use_signal(|| false);
    let mut embedding = use_signal(|| None::<u8>);
    let mut index_generation = use_signal(|| 0u64);
    // Embeddings switched on before a model is picked.
    let mut switched_on = use_signal(|| false);
    // A local model picked here downloads once the pick is saved; one that was
    // saved before is never downloaded unasked.
    let mut wanted = use_signal(|| None::<String>);
    let mut embed_open = use_signal(|| false);
    // Every failure on the loaded page lands in `error`: the notice says it and
    // the page keeps only the button that recovers. A failed load stays below.
    use_effect(move || {
        if let Some(message) = error() {
            if draft.peek().is_some() {
                crate::features::notice::show(app, message);
            }
        }
    });
    let setup_owner = runtime.clone();
    use_effect(move || {
        let Some(id) = wanted() else {
            return;
        };
        let Some(d) = draft() else {
            return;
        };
        if d.pending || d.base.settings.embedding_descriptor.as_ref() != Some(&id) {
            return;
        }
        wanted.set(None);
        if setup_for_selection(
            &d,
            initialization_intent.peek().clone(),
            initialization.peek().clone(),
        ) {
            initialize_embedding(
                draft,
                initialization_intent,
                initialization,
                initialization_generation,
                error,
                setup_owner.clone(),
            );
        }
    });
    // A running setup is checked every few seconds until it finishes.
    use_effect(move || {
        let Some(intent) = initialization_intent() else {
            return;
        };
        let running = initialization()
            .filter(|s| intent.accepts(s))
            .is_some_and(|s| {
                matches!(
                    s.state,
                    EmbeddingInitializationState::Accepted | EmbeddingInitializationState::Running
                )
            });
        if !running {
            return;
        }
        let expected = *initialization_generation.peek();
        spawn(async move {
            futures_timer::Delay::new(std::time::Duration::from_secs(3)).await;
            if *initialization_generation.peek() == expected {
                check_embedding(
                    initialization_intent,
                    initialization,
                    initialization_generation,
                    error,
                );
            }
        });
    });
    let reembed_owner = runtime.clone();
    use_effect(move || {
        if !embed_wanted() {
            return;
        }
        let Some(d) = draft() else {
            return;
        };
        let Some(descriptor) = d.base.settings.embedding_descriptor.clone() else {
            return;
        };
        if d.pending || d.value.embedding_descriptor.as_ref() != Some(&descriptor) {
            return;
        }
        // A provider's model embeds on its side; only a local one is rebuilt here.
        let local = descriptors
            .peek()
            .iter()
            .any(|entry| entry.id == descriptor && entry.provider.is_none());
        if !local {
            embed_wanted.set(false);
            return;
        }
        let set_up = initialization().is_some_and(|state| {
            state.descriptor_id == descriptor
                && state.state == EmbeddingInitializationState::Completed
        });
        let ready = set_up
            || descriptors
                .peek()
                .iter()
                .any(|entry| entry.id == descriptor && entry.ready);
        if !ready {
            return;
        }
        embed_wanted.set(false);
        let owner = reembed_owner.clone();
        let request = ReembedMemory {
            operation_id: memory_mutation_id("reembed", &descriptor),
            revision: d.base.revision,
            // With no chat open, every memory you own is rebuilt.
            chat_id: (chat_id > 0).then_some(chat_id),
        };
        owner.clone().spawn(async move {
            match requests::reembed(&owner, || true, request).await {
                requests::Attempt::Received(Ok(done)) if done.queued > 0 => {
                    embedding.set(Some(0));
                    index_generation += 1;
                }
                // Nothing to embed, or it couldn't start: quiet.
                _ => {}
            }
        });
    });
    // While a rebuild runs, its share is read every few seconds.
    let index_owner = runtime.clone();
    use_effect(move || {
        let expected = index_generation();
        if expected == 0 || embedding.peek().is_none() {
            return;
        }
        let owner = index_owner.clone();
        owner.clone().spawn(async move {
            futures_timer::Delay::new(std::time::Duration::from_secs(3)).await;
            if *index_generation.peek() != expected {
                return;
            }
            match requests::index(&owner, || true, (chat_id > 0).then_some(chat_id)).await {
                Ok(index) => {
                    let share = embedded_share(&index);
                    embedding.set(share);
                    if share.is_some() {
                        index_generation += 1;
                    }
                }
                // A failed read stops the line rather than show a stale share.
                Err(_) => embedding.set(None),
            }
        });
    });
    // "Saved" shows for a moment after each confirmed save.
    let mut saved = use_signal(|| false);
    let mut seen = use_signal(|| None::<i64>);
    use_effect(move || {
        let Some(revision) = draft.read().as_ref().map(|d| d.base.revision) else {
            return;
        };
        let before = *seen.peek();
        seen.set(Some(revision));
        if before.is_some_and(|before| before < revision) {
            saved.set(true);
            spawn(async move {
                futures_timer::Delay::new(std::time::Duration::from_millis(1600)).await;
                if *seen.peek() == Some(revision) {
                    saved.set(false);
                }
            });
        }
    });
    let Some(value) = draft() else {
        return rsx! {
            section { class: "sk-page mem-page", aria_label: "Memory",
                if let Some(message) = error() {
                    div { class: "sk-context-alert",
                        p { role: "alert", class: "sk-alert", "{message}" }
                        Button { r#type: "button", class: "sk-btn", disabled: !runtime.current(),
                            onclick: move |_| { error.set(None); retry += 1; }, "Retry" }
                    }
                } else {
                    crate::features::settings::kit::SettingsSkeleton {}
                }
            }
        };
    };
    let current = runtime.current();
    let locked = !current || value.pending || value.composing;
    let layers = value.value.layers;
    let picked = value.value.embedding_descriptor.clone();
    let listed = descriptors();
    let choice = listed
        .iter()
        .find(|d| Some(&d.id) == picked.as_ref())
        .cloned();
    let embeddings = picked.is_some() || switched_on();
    let state = initialization_intent()
        .and_then(|intent| {
            initialization()
                .filter(|s| intent.accepts(s) && Some(&intent.descriptor) == picked.as_ref())
        })
        .map(|s| s.state);
    let downloading = matches!(
        state,
        Some(EmbeddingInitializationState::Accepted | EmbeddingInitializationState::Running)
    );
    let failed = state == Some(EmbeddingInitializationState::Failed);
    let local = choice.as_ref().is_some_and(|d| d.provider.is_none());
    let ready = choice
        .as_ref()
        .is_some_and(|d| d.ready || d.provider.is_some())
        || state == Some(EmbeddingInitializationState::Completed);
    let embeddings_meta = if !embeddings {
        "Off: searches memories by their words".to_owned()
    } else if picked.is_none() {
        "Needs an embedding model".to_owned()
    } else if !ready {
        "Searches by words until the model is downloaded".to_owned()
    } else if let Some(share) = embedding() {
        format!("Embedding what it knows {share}%")
    } else {
        "Searches memories by meaning".to_owned()
    };
    let progress = initialization().and_then(|state| state.download);
    let model_meta = if downloading {
        download_meta(progress.as_ref())
    } else if failed {
        "Couldn't download it".to_owned()
    } else if local {
        "Runs on this machine".to_owned()
    } else {
        String::new()
    };
    let mut options = listed
        .iter()
        .map(|d| DropdownOption {
            value: d.id.clone(),
            label: d.label.clone(),
        })
        .collect::<Vec<_>>();
    // The wide picker groups the models by where they come from.
    let mut choices = listed
        .iter()
        .map(|d| RuntimePickerOption {
            value: d.id.clone(),
            provider_id: d.provider.as_ref().map(|p| p.provider_id.clone()),
            label: d.label.clone(),
            detail: d.source.clone(),
            notice: None,
            group: None,
        })
        .collect::<Vec<_>>();
    if let Some(id) = picked
        .as_ref()
        .filter(|id| !listed.iter().any(|d| &d.id == *id))
    {
        options.push(DropdownOption {
            value: id.clone(),
            label: "Saved model, not available".into(),
        });
        choices.push(RuntimePickerOption {
            value: id.clone(),
            provider_id: None,
            label: "Saved model".into(),
            detail: String::new(),
            notice: None,
            group: Some("Not available"),
        });
    }
    let embed_label = choices
        .iter()
        .find(|c| Some(&c.value) == picked.as_ref())
        .map_or_else(|| "Choose a model".to_owned(), |c| c.label.clone());
    let mut set_layers = move |next: MemoryLayers| {
        draft.with_mut(|d| {
            if let Some(d) = d {
                d.value.layers = next;
                d.edited();
            }
        })
    };
    let mut turn_on = move |on: bool| {
        switched_on.set(on);
        if !on {
            embed_wanted.set(false);
            embedding.set(None);
        }
        draft.with_mut(|d| {
            if let Some(d) = d {
                if on {
                    // A provider's model first; a local one is never downloaded unasked.
                    if d.value.embedding_descriptor.is_none() {
                        let first = descriptors
                            .peek()
                            .iter()
                            .find(|d| d.provider.is_some())
                            .cloned();
                        if let Some(first) = first {
                            d.value.embedding_descriptor = Some(first.id);
                            d.value.provider_embedding = first.provider;
                        }
                    }
                } else {
                    d.value.embedding_descriptor = None;
                    d.value.provider_embedding = None;
                }
                d.edited();
            }
        })
    };
    let knows = known().unwrap_or(0);
    let set_embeddings = move |on: bool| {
        if on && knows > 0 {
            asking.set(true);
        } else {
            turn_on(on);
        }
    };
    let embed_them = move |_| {
        asking.set(false);
        embed_wanted.set(true);
        turn_on(true);
    };
    let start_over_owner = runtime.clone();
    let start_over = move |_| {
        if clearing() {
            return;
        }
        clearing.set(true);
        let owner = start_over_owner.clone();
        owner.clone().spawn(async move {
            let result = forget_everything(owner.clone(), chat_id).await;
            clearing.set(false);
            asking.set(false);
            match result {
                Ok(()) => {
                    query.set(String::new());
                    query_generation += 1;
                    records.set(RecordPages::default());
                    turn_on(true);
                    if let Ok(count) = requests::knowledge_count(&owner, || true).await {
                        known.set(Some(count));
                    }
                }
                Err(_) => crate::features::notice::show(app, "Couldn't forget what it knows."),
            }
        });
    };
    let pick_listed = listed.clone();
    let mut pick = move |id: String| {
        let Some(descriptor) = pick_listed.iter().find(|d| d.id == id).cloned() else {
            return;
        };
        if !descriptor.ready && descriptor.provider.is_none() {
            wanted.set(Some(descriptor.id.clone()));
        }
        // A new local model embeds what it knows again once it is ready.
        if descriptor.provider.is_none() && knows > 0 {
            embed_wanted.set(true);
        }
        draft.with_mut(|d| {
            if let Some(d) = d {
                // Picking a provider's model is the consent to send it memories.
                d.value.provider_embedding = descriptor.provider.clone();
                d.value.embedding_descriptor = Some(descriptor.id);
                d.edited();
            }
        })
    };
    let review_owner = runtime.clone();
    let retry_owner = runtime.clone();
    let model_picker = if compact {
        rsx! {
            Dropdown { aria_label: "Embedding model", value: picked.clone().unwrap_or_default(), options: options.clone(),
                placeholder: Some("Choose a model".to_owned()), searchable: true, disabled: locked,
                row: Some("Embedding model".to_owned()), row_icon: Some("layers".to_owned()),
                on_change: pick }
        }
    } else {
        rsx! {
            RuntimePicker { kind: RuntimePickerKind::Model, field: true, label: embed_label, aria_label: "Embedding model",
                open: embed_open(), disabled: locked, options: choices, selected_value: picked.clone().unwrap_or_default(),
                on_toggle: move |_| embed_open.toggle(), on_close: move |_| embed_open.set(false),
                on_select: move |next: String| { embed_open.set(false); pick(next); } }
        }
    };
    rsx! {
        section { class: "sk-page mem-page", aria_label: "Memory",
            oncompositionstart: move |_| draft.with_mut(|d| if let Some(d) = d { d.composing = true; d.edited(); }),
            oncompositionend: move |_| draft.with_mut(|d| if let Some(d) = d { d.composing = false; d.edited(); }),
            if error().is_some() {
                div { class: "sk-context-alert",
                    Button { r#type: "button", class: "sk-btn", disabled: locked,
                        onclick: move |_| review_settings(draft, reviewed, review_generation, error, review_owner.clone()),
                        "Review saved version" }
                }
            }
            SettingsReviewActions { editor }
            if value.pending {
                div { class: "sk-context-alert",
                    Button { r#type: "button", class: "sk-btn", disabled: value.checking,
                        onclick: move |_| original::check_settings(draft, error), "Check saved settings" }
                }
            }
            section { aria_label: "How agents remember",
                div { class: "sk-section-head", h2 { "How agents remember" } SkSaved { on: saved() } }
                SkCard {
                    SkRow { title: "Memory folder", meta: FOLDER_HINT, icon: "folder",
                        end: rsx! { SkSwitch { label: "Memory folder", value: layers.file, disabled: locked,
                            on_change: move |on: bool| set_layers(MemoryLayers { file: on, agent: layers.agent }) } } }
                    SkRow { title: "Memory agent", meta: AGENT_HINT, icon: "brain",
                        end: rsx! { SkSwitch { label: "Memory agent", value: layers.agent, disabled: locked,
                            on_change: move |on: bool| set_layers(MemoryLayers { file: layers.file, agent: on }) } } }
                }
                p { class: "sk-note mem-reads", "Bots always have both." }
            }
            section { aria_label: "Memory agent",
                div { class: "sk-section-head", h2 { "Memory agent" } }
                SkCard {
                    agent_model::AgentModelPicker { app, draft, active: current && !locked, compact }
                    SkRow { title: "Embeddings", icon: "search", meta: embeddings_meta,
                        end: rsx! { SkSwitch { label: "Embeddings", value: embeddings, disabled: locked, on_change: set_embeddings } } }
                    if embeddings {
                        if compact {
                            {model_picker}
                        } else {
                            SkRow { title: "Embedding model", icon: "layers", meta: model_meta,
                                end: model_picker }
                        }
                    }
                }
                if failed {
                    div { class: "sk-context-alert",
                        p { role: "status", class: "sk-alert", "Couldn't download the embedding model." }
                        Button { r#type: "button", class: "sk-btn", disabled: locked,
                            onclick: move |_| initialize_embedding(draft, initialization_intent, initialization, initialization_generation, error, retry_owner.clone()),
                            "Try again" }
                    }
                }
                PendingEmbeddingSetup { editor }
            }
            records::Known { editor, chat_id, embeddings: embeddings && picked.is_some() }
        }
        if asking() {
            crate::features::settings_controls::SettingsModal { title: "Embed what it knows?", open: true, compact,
                on_close: move |_| if !clearing() { asking.set(false) },
                footer: rsx! {
                    if !compact { span { class: "grow" } }
                    Button { r#type: "button", class: "sk-btn danger", disabled: clearing(), onclick: start_over, "Start over" }
                    Button { r#type: "button", class: "sk-btn sk-form-action primary", disabled: clearing(), onclick: embed_them, "Embed them" }
                },
                p { class: "sk-note", {embed_ask(knows)} }
            }
        }
    }
}
