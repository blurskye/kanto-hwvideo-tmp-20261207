//! Settings › Memory: how agents remember, the memory agent, and what it
//! knows.
use crate::{
    features::{
        run_view,
        settings_services::{retry_read, RequestOwner},
    },
    models::AppState,
    primitives::controls::{Button, Form, Input},
};
use dioxus::prelude::*;
use kanto_client::connection::ClientError;
use kanto_contracts::{
    memory::{
        EmbeddingDescriptor, MemoryKind, MemoryLayers, MemorySettings, StoredMemory,
        UpdateMemoryRequest,
    },
    memory::{EmbeddingInitializationState, MemoryPage, MemorySettingsSnapshot},
    providers::pools::ModelSelection,
};
use kanto_frontend_shared::memory::{agent_model_name, mode_label, RecordFields};
mod agent_model;
mod original;
mod page;
mod records;
mod requests;
mod state;
use kanto_contracts::memory::operations::*;
use state::*;

/// The SAME feature-owned signal graph may be allocated in the existing root
/// and passed through Settings. No secret Debug/Serialize and no second feed.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct MemoryEditor {
    owner: Signal<Option<MemoryOwners>>,
    draft: Signal<Option<SettingsDraft>>,
    records: Signal<RecordPages>,
    descriptors: Signal<Vec<EmbeddingDescriptor>>,
    query: Signal<String>,
    query_generation: Signal<u64>,
    records_generation: Signal<u64>,
    /// How many memories the memory agent keeps, for What it knows.
    known: Signal<Option<u64>>,
    initialization_intent: Signal<Option<EmbeddingIntent>>,
    initialization: Signal<Option<kanto_contracts::memory::EmbeddingInitialization>>,
    initialization_generation: Signal<u64>,
    error: Signal<Option<String>>,
    retry: Signal<u64>,
    reviewed: Signal<Option<SettingsReview>>,
    review_generation: Signal<u64>,
}
#[derive(Clone)]
struct MemoryOwners {
    runtime: RequestOwner,
    view: RequestOwner,
    chat: i64,
}
impl MemoryEditor {
    pub(crate) fn new() -> Self {
        Self::in_scope(dioxus::core::current_scope_id())
    }
    /// Parent physical-root retirement guards consume custody, never grants.
    pub(crate) fn blocks_retirement(&self) -> bool {
        !self.draft.try_peek().is_ok_and(|d| {
            d.as_ref()
                .is_none_or(|d| !d.pending && !d.composing && !d.dirty())
        }) || !self.records.try_peek().is_ok_and(|records| {
            records.retained.iter().all(|r| {
                r.editor
                    .try_peek()
                    .is_ok_and(|e| e.flight.is_none() && !e.composing && !e.dirty())
            })
        }) || !self.initialization_intent.try_peek().is_ok_and(|intent| {
            intent.is_none()
                || self.initialization.try_peek().is_ok_and(|state| {
                    state.as_ref().is_some_and(|s| {
                        matches!(
                            s.state,
                            EmbeddingInitializationState::Completed
                                | EmbeddingInitializationState::Failed
                        )
                    })
                })
        })
    }
    fn in_scope(scope: ScopeId) -> Self {
        Self {
            owner: Signal::new_in_scope(None, scope),
            draft: Signal::new_in_scope(None, scope),
            records: Signal::new_in_scope(RecordPages::default(), scope),
            descriptors: Signal::new_in_scope(vec![], scope),
            query: Signal::new_in_scope(String::new(), scope),
            query_generation: Signal::new_in_scope(0, scope),
            records_generation: Signal::new_in_scope(0, scope),
            known: Signal::new_in_scope(None, scope),
            initialization_intent: Signal::new_in_scope(None, scope),
            initialization: Signal::new_in_scope(None, scope),
            initialization_generation: Signal::new_in_scope(0, scope),
            error: Signal::new_in_scope(None, scope),
            retry: Signal::new_in_scope(0, scope),
            reviewed: Signal::new_in_scope(None, scope),
            review_generation: Signal::new_in_scope(0, scope),
        }
    }
}
#[component]
pub(crate) fn MemorySettingsPanel(
    chat_id: i64,
    #[props(default)] editor: Option<MemoryEditor>,
    #[props(default)] compact: bool,
) -> Element {
    let app = use_context::<Signal<AppState>>();
    let source = use_hook(move || run_view::capture(app));
    let scope = source.connection.owner;
    let mut retained = use_hook(move || {
        editor
            .or_else(try_consume_context::<MemoryEditor>)
            .unwrap_or_else(|| MemoryEditor::in_scope(scope))
    });
    if retained.owner.peek().is_none() {
        retained.owner.set(Some(MemoryOwners {
            runtime: RequestOwner::runtime(source.clone()),
            view: RequestOwner::view(source.clone()),
            chat: source.chat_id,
        }));
    }
    let owners = retained.owner.peek().as_ref().unwrap().clone();
    let runtime = owners.runtime;
    let MemoryEditor {
        mut draft,
        records,
        mut descriptors,
        mut known,
        initialization_intent,
        initialization,
        initialization_generation,
        error,
        mut retry,
        mut reviewed,
        review_generation,
        ..
    } = retained;
    let mut error = error;
    // Visibility reacts to actual identity/scope epochs; authority still comes
    // from the ORIGINAL capture and is checked synchronously at every effect.
    let _context = {
        let state = app.read();
        (
            state.runtime.selection_epoch.clone(),
            state.auth.selection_epoch.clone(),
            state.chat_sessions.authority.clone(),
            state.ui.project_selection_view.clone(),
            state.chat.selected_chat,
            state.chat.attachment_epoch,
            state.projects.selected_id.clone(),
        )
    };
    let load_runtime = runtime.clone();
    use_effect(move || {
        let generation = retry();
        let runtime = load_runtime.clone();
        spawn(async move {
            let current = || runtime.current() && generation == retry();
            if draft.peek().is_none() {
                let result = retry_read(current, || requests::settings(&runtime, current)).await;
                if !current() {
                    return;
                }
                if draft.peek().is_none() {
                    match result {
                        Ok(value) => {
                            draft.set(Some(SettingsDraft::new(value)));
                            error.set(None);
                        }
                        Err(_) => {
                            error.set(Some("Couldn't load memory settings.".into()));
                            return;
                        }
                    }
                }
            }
            let descriptor_read = async {
                if let Ok(items) =
                    retry_read(current, || requests::descriptors(&runtime, current)).await
                {
                    if current() {
                        descriptors.set(items);
                    }
                }
            };
            let count_read = async {
                if let Ok(count) =
                    retry_read(current, || requests::knowledge_count(&runtime, current)).await
                {
                    if current() {
                        known.set(Some(count));
                    }
                }
            };
            futures_util::join!(descriptor_read, count_read);
        });
    });
    // A forgotten memory leaves What it knows: count again once it is gone.
    let forgotten = use_memo(move || {
        records
            .read()
            .retained
            .iter()
            .filter(|r| r.observed.lifecycle == kanto_contracts::memory::MemoryLifecycle::Deleted)
            .count()
    });
    let count_runtime = runtime.clone();
    use_effect(move || {
        if forgotten() == 0 {
            return;
        }
        let runtime = count_runtime.clone();
        let generation = *retry.peek();
        spawn(async move {
            let current = || runtime.current() && generation == *retry.peek();
            if let Ok(count) = requests::knowledge_count(&runtime, current).await {
                if current() {
                    known.set(Some(count));
                }
            }
        });
    });
    // Initial loading already fetches the descriptors. A confirmed mode
    // change repeats that load; a same-mode save only refreshes consent-bound
    // choices. Observing the initial revision must not issue a second read.
    let saved_binding = use_memo(move || {
        draft
            .read()
            .as_ref()
            .map(|d| (d.base.revision, d.base.settings.layers))
    });
    let mut seen_binding = use_signal(|| None);
    let descriptor_owner = runtime.clone();
    use_effect(move || {
        let Some((revision, mode)) = saved_binding() else {
            return;
        };
        let previous = *seen_binding.peek();
        seen_binding.set(Some((revision, mode)));
        let Some((old_revision, old_mode)) = previous else {
            return;
        };
        if old_mode != mode {
            retry += 1;
            return;
        }
        if old_revision == revision {
            return;
        }
        let owner = descriptor_owner.clone();
        spawn(async move {
            let fence = || {
                owner.current()
                    && draft
                        .peek()
                        .as_ref()
                        .is_some_and(|d| d.base.revision == revision)
            };
            if let Ok(items) = retry_read(fence, || requests::descriptors(&owner, fence)).await {
                if owner.current() && fence() {
                    descriptors.set(items);
                }
            }
        });
    });
    // Each finished change saves once; a refused save waits for the next
    // change instead of retrying in a loop.
    let mut tried = use_signal(|| None::<u64>);
    let auto_owner = runtime.clone();
    use_effect(move || {
        let Some(edit) = draft.read().as_ref().map(|d| d.request().map(|_| d.edit)) else {
            tried.set(None);
            return;
        };
        if let Some(edit) = edit.filter(|edit| *tried.peek() != Some(*edit)) {
            tried.set(Some(edit));
            let owner = auto_owner.clone();
            spawn(async move { save_settings(draft, error, owner) });
        }
    });
    page::page(page::Page {
        app,
        editor: retained,
        runtime: runtime.clone(),
        chat_id,
        compact,
    })
}

fn setup_for_selection(
    draft: &SettingsDraft,
    intent: Option<EmbeddingIntent>,
    state: Option<kanto_contracts::memory::EmbeddingInitialization>,
) -> bool {
    let selected = draft.value.embedding_descriptor.as_ref();
    draft.value.layers.agent
        && selected.is_some()
        && selected == draft.base.settings.embedding_descriptor.as_ref()
        && intent.as_ref().is_none_or(|intent| {
            state.as_ref().is_some_and(|state| {
                intent.accepts(state)
                    && (state.state == EmbeddingInitializationState::Failed
                        || state.state == EmbeddingInitializationState::Completed
                            && selected != Some(&intent.descriptor))
            })
        })
}

/// A setup whose start wasn't confirmed: one quiet line and a check. A
/// running setup shows on the embedding model's row instead.
#[component]
fn PendingEmbeddingSetup(editor: MemoryEditor) -> Element {
    let Some(intent) = (editor.initialization_intent)() else {
        return rsx! {};
    };
    let state = (editor.initialization)().filter(|state| intent.accepts(state));
    if state
        .as_ref()
        .is_some_and(|s| s.state != EmbeddingInitializationState::Unknown)
    {
        return rsx! {};
    }
    rsx! {
        div { class: "sk-context-alert",
            p { role: "status", class: "sk-alert", "Couldn't confirm the embedding model setup." }
            Button { r#type: "button", class: "sk-btn",
                disabled: !intent.owner.current(),
                onclick: move |_| check_embedding(editor.initialization_intent, editor.initialization, editor.initialization_generation, editor.error),
                "Check"
            }
        }
    }
}

#[component]
fn SettingsReviewActions(editor: MemoryEditor) -> Element {
    let MemoryEditor {
        mut draft,
        mut reviewed,
        review_generation,
        descriptors,
        mut error,
        ..
    } = editor;
    let (Some(value), Some(review)) = (draft(), reviewed()) else {
        return rsx! {};
    };
    let ready = !value.pending
        && review.current(&value, review_generation())
        && review.saved.revision >= value.base.revision;
    let summary = saved_summary(&review.saved.settings, &descriptors.peek());
    let generation = review.generation;
    let use_version = EventHandler::new(move |keep_edits: bool| {
        let Some(review) = reviewed
            .peek()
            .clone()
            .filter(|review| review.generation == generation)
        else {
            return;
        };
        draft.with_mut(|draft| {
            if let Some(d) = draft.as_mut().filter(|d| {
                !d.pending
                    && review.current(d, *review_generation.peek())
                    && review.saved.revision >= d.base.revision
            }) {
                d.use_reviewed(review.saved, keep_edits);
                reviewed.set(None);
                error.set(None);
            }
        });
    });
    let button = "sk-btn";
    rsx! {
        p { class: "sk-note", "Saved version: {summary}. Your edits are unchanged." }
        div { class: "sk-toolbar",
            if value.dirty() {
                Button { class: button, disabled: !ready,
                    onclick: move |_| use_version.call(true), "Keep my edits on this version" }
            }
            Button { class: button, disabled: !ready, onclick: move |_| use_version.call(false),
                if value.dirty() { "Discard edits and reload" } else { "Use saved version" }
            }
        }
    }
}

/// The saved settings in one plain line, for comparing with unsaved edits.
fn saved_summary(settings: &MemorySettings, descriptors: &[EmbeddingDescriptor]) -> String {
    let mut parts = vec![mode_label(settings.layers).to_owned()];
    if settings.layers.agent {
        parts.push(format!("agent model: {}", agent_model_name(settings, None)));
    }
    if settings.layers.agent {
        parts.push(match &settings.embedding_descriptor {
            None => "embeddings off".into(),
            Some(id) => format!(
                "embeddings: {}",
                descriptors
                    .iter()
                    .find(|d| &d.id == id)
                    .map_or("saved model", |d| d.label.as_str())
            ),
        });
    }
    parts.join(" · ")
}

fn embedding_current(
    intent: Signal<Option<EmbeddingIntent>>,
    original: &EmbeddingIntent,
    generation: Signal<u64>,
    expected: u64,
) -> bool {
    generation() == expected
        && intent.try_peek().is_ok_and(|value| {
            value.as_ref().is_some_and(|i| {
                i.operation == original.operation
                    && i.revision == original.revision
                    && i.descriptor == original.descriptor
            })
        })
}
fn initialize_embedding(
    draft: Signal<Option<SettingsDraft>>,
    mut initialization_intent: Signal<Option<EmbeddingIntent>>,
    mut initialization: Signal<Option<kanto_contracts::memory::EmbeddingInitialization>>,
    mut generation: Signal<u64>,
    mut error: Signal<Option<String>>,
    owner: RequestOwner,
) {
    if !owner.current() {
        return;
    }
    let Some(d) = draft.peek().clone().filter(|d| {
        !d.pending
            && !d.composing
            && d.value.embedding_descriptor == d.base.settings.embedding_descriptor
    }) else {
        return;
    };
    if !setup_for_selection(
        &d,
        initialization_intent.peek().clone(),
        initialization.peek().clone(),
    ) {
        return;
    }
    let Some(descriptor) = d
        .base
        .settings
        .embedding_descriptor
        .clone()
        .filter(|id| !id.starts_with("provider-"))
    else {
        return;
    };
    let intent = EmbeddingIntent {
        owner,
        operation: memory_mutation_id("embedding", &descriptor),
        revision: d.base.revision,
        descriptor,
        edit: d.edit,
    };
    initialization.set(None);
    initialization_intent.set(Some(intent.clone()));
    generation += 1;
    let expected = generation();
    intent.owner.clone().spawn(async move {
        let fence = || {
            embedding_current(initialization_intent, &intent, generation, expected)
                && draft.peek().as_ref().is_some_and(|d| {
                    d.edit == intent.edit
                        && !d.composing
                        && d.base.revision == intent.revision
                        && d.base.settings.embedding_descriptor.as_ref() == Some(&intent.descriptor)
                })
        };
        let response = requests::initialize(
            &intent.owner,
            fence,
            intent.operation.clone(),
            intent.revision,
            intent.descriptor.clone(),
        )
        .await;
        if !embedding_current(initialization_intent, &intent, generation, expected) {
            return;
        }
        match response {
            requests::Attempt::NotDispatched(_) => {
                initialization_intent.set(None);
                error.set(Some(
                    "The embedding model could not be set up. Nothing was downloaded.".into(),
                ));
            }
            requests::Attempt::Received(Err(ClientError::Conflict)) => {
                initialization_intent.set(None);
                initialization.set(None);
                error.set(Some("Setup was refused because the saved embedding settings changed. Review saved version before trying again.".into()));
            }
            requests::Attempt::Received(Ok(value))
                if intent.owner.current() && intent.accepts(&value) =>
            {
                initialization.set(Some(value));
                error.set(None);
            }
            _ => error.set(Some(
                "Couldn't tell if setup started. Use Check setup status.".into(),
            )),
        }
    });
}
fn check_embedding(
    mut intent: Signal<Option<EmbeddingIntent>>,
    mut state: Signal<Option<kanto_contracts::memory::EmbeddingInitialization>>,
    mut generation: Signal<u64>,
    mut error: Signal<Option<String>>,
) {
    let Some(original) = intent.peek().clone() else {
        return;
    };
    generation += 1;
    let expected = generation();
    original.owner.clone().spawn(async move {
        let result = requests::embedding_status(
            &original.owner,
            || embedding_current(intent, &original, generation, expected),
            original.operation.clone(),
        )
        .await;
        if !original.owner.current() || !embedding_current(intent, &original, generation, expected)
        {
            return;
        }
        match result {
            Ok(value) if original.accepts(&value) => {
                state.set(Some(value));
                error.set(None);
            }
            _ => error.set(Some("Couldn't confirm the search model setup.".into())),
        }
    });
}
fn save_settings(
    mut draft: Signal<Option<SettingsDraft>>,
    mut error: Signal<Option<String>>,
    owner: RequestOwner,
) {
    let Some(current) = draft.peek().clone() else {
        return;
    };
    if !owner.current() {
        return;
    }
    let Some(request) = current.request() else {
        return;
    };
    let Ok(operation_id) = original::operation_id() else {
        error.set(Some("Could not start the save. Nothing was sent.".into()));
        return;
    };
    let Ok(original) = original::capture(MemoryOperationIntent::Settings(SaveMemorySettings {
        operation_id,
        value: request.clone(),
    })) else {
        return;
    };
    let flight = SettingsFlight {
        id: Default::default(),
        owner,
        request,
        edit: current.edit,
    };
    draft.with_mut(|d| {
        if let Some(d) = d {
            d.pending = true;
            d.flight = Some(flight.clone());
            d.original = Some(original.clone());
            d.receipt = None;
            d.checking = false;
        }
    });
    flight.owner.clone().spawn(async move {
        let response = requests::submit(
            &flight.owner,
            || {
                draft
                    .try_peek()
                    .is_ok_and(|d| d.as_ref().is_some_and(|d| d.current(&flight)))
            },
            original.submitted.clone(),
        )
        .await;
        if !draft.peek().as_ref().is_some_and(|d| d.owns(&flight)) {
            return;
        }
        match response {
            requests::Attempt::NotDispatched(_) => {
                draft.with_mut(|d| {
                    if let Some(d) = d {
                        if d.owns(&flight) {
                            d.pending = false;
                            d.flight = None;
                        }
                    }
                });
                error.set(Some("The save was not sent. Your edits were kept.".into()));
            }
            requests::Attempt::Received(Ok(status))
                if original::settle_settings(draft, &flight, &original, status.clone()) =>
            {
                error.set(
                    if matches!(status.outcome, MemoryOperationOutcome::Refused(_)) {
                        Some(
                            "The save was refused. Review the saved version; your edits were kept."
                                .into(),
                        )
                    } else {
                        None
                    },
                );
            }
            _ => error.set(Some(
                "Couldn't tell if it saved. Use Check or retry save.".into(),
            )),
        }
    });
}
fn review_settings(
    draft: Signal<Option<SettingsDraft>>,
    mut reviewed: Signal<Option<SettingsReview>>,
    mut generation: Signal<u64>,
    mut error: Signal<Option<String>>,
    owner: RequestOwner,
) {
    let Some(d) = draft.peek().clone() else {
        return;
    };
    if d.composing || !owner.current() {
        return;
    }
    generation += 1;
    let expected = generation();
    let edit = d.edit;
    let revision = d.base.revision;
    let operation = d.flight.as_ref().map(|f| f.id.clone());
    owner.clone().spawn(async move {
        let fence = || {
            generation() == expected
                && draft.peek().as_ref().is_some_and(|d| {
                    d.edit == edit
                        && !d.composing
                        && d.base.revision == revision
                        && d.flight.as_ref().map(|f| f.id.clone()) == operation
                })
        };
        let result = requests::settings(&owner, fence).await;
        if !owner.current() || !fence() {
            return;
        }
        match result {
            Ok(saved) if saved.revision >= revision => {
                reviewed.set(Some(SettingsReview {
                    saved,
                    owner,
                    edit,
                    revision,
                    operation,
                    generation: expected,
                }));
                error.set(None);
            }
            _ => error.set(Some(
                "Couldn't load memory settings. Your edits were kept.".into(),
            )),
        }
    });
}
pub(crate) fn memory_mutation_id(operation: &str, id: &str) -> String {
    format!(
        "ui:{operation}:{id}:{}",
        crate::platform::clock::now_nanos()
    )
}

#[cfg(all(test, target_os = "linux", not(target_arch = "wasm32")))]
mod original_tests;
#[cfg(all(test, target_os = "linux", not(target_arch = "wasm32")))]
mod paired_tests;
#[cfg(test)]
mod tests;
