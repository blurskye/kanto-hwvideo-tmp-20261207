//! Genuine issued pair + registered original root.
use super::records::{forget, mutate_record, search_by_meaning};
use super::*;
use crate::features::settings_services::paired_tests::{
    mount, mount_panel, pump, pump_until, Transport, EXACT,
};
use kanto_client::connection::ClientError;
use kanto_contracts::memory::{MemoryLifecycle, MemoryScope};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};
fn settings() -> MemorySettingsSnapshot {
    MemorySettingsSnapshot {
        revision: 4,
        settings: MemorySettings {
            layers: MemoryLayers::LEARNER,
            ..MemorySettings::default()
        },
    }
}
fn memory() -> StoredMemory {
    StoredMemory {
        id: "record-a".into(),
        version: 2,
        scope: MemoryScope::Session,
        scope_id: 1,
        owner_id: String::new(),
        title: EXACT.into(),
        folder: "personal/health".into(),
        kind: MemoryKind::Decision,
        when: Some("when it rains".into()),
        content: EXACT.into(),
        pinned: false,
        lifecycle: MemoryLifecycle::Active,
        provenance: "explicit user".into(),
        sources: vec![],
        desired_embedding_space: None,
        updated_at: "now".into(),
    }
}
fn transport() -> Transport {
    Transport::new(|path, body| match path {
        "/api/settings/context/memory/load" => Ok(serde_json::to_vec(&settings()).unwrap()),
        "/api/provider/pools/list" => Err(ClientError::Offline),
        "/api/embeddings/descriptors" => {
            Ok(serde_json::to_vec(&Vec::<EmbeddingDescriptor>::new()).unwrap())
        }
        "/api/settings/context/memory/inspect" => Ok(serde_json::to_vec(&MemoryPage {
            records: vec![memory()],
            more: false,
        })
        .unwrap()),
        "/api/settings/context/memory/knowledge-count" => Ok(b"1".to_vec()),
        SUBMIT => {
            let submitted: SubmitMemoryOperation =
                serde_json::from_value(body["submitted"].clone()).unwrap();
            let outcome = match &submitted.intent {
                MemoryOperationIntent::Settings(r) => {
                    let mut value = r.value.clone();
                    value.revision += 1;
                    MemoryOperationOutcome::ConfirmedSettings(value)
                }
                MemoryOperationIntent::Correct(r) => {
                    let mut saved = memory();
                    saved.version = r.expected_version + 1;
                    saved.title = r.title.clone();
                    saved.folder = r.folder.clone();
                    saved.kind = r.kind;
                    saved.when = r.when.clone();
                    saved.content = r.content.clone();
                    saved.pinned = r.pinned;
                    MemoryOperationOutcome::ConfirmedMemory(saved)
                }
                MemoryOperationIntent::Delete(r) => {
                    assert!(r.confirmed);
                    let mut saved = memory();
                    saved.version = r.expected_version + 1;
                    saved.content.clear();
                    saved.lifecycle = MemoryLifecycle::Deleted;
                    MemoryOperationOutcome::ConfirmedMemory(saved)
                }
                _ => panic!("no other memory effect"),
            };
            Ok(serde_json::to_vec(&MemoryOperationStatus {
                reference: submitted.reference,
                expected_revision: Some(submitted.intent.expected_revision()),
                outcome,
            })
            .unwrap())
        }
        _ => panic!("unexpected effect: {path}"),
    })
}
fn panel(_: Signal<AppState>) -> Element {
    rsx! {MemorySettingsPanel {chat_id:1, compact: true}}
}
fn private_calls(transport: &Transport) -> Vec<String> {
    transport
        .calls
        .borrow()
        .iter()
        .filter(|p| p.as_str() != "/api/auth/status")
        .cloned()
        .collect()
}
#[tokio::test]
async fn actual_composed_memory_panel_validates_each_read_and_never_enables_downloads_or_infers() {
    let t = transport();
    let (mut dom, probe) = mount_panel(t.owner().await, Some(panel));
    pump(&mut dom);
    assert_eq!(
        private_calls(&t),
        [
            "/api/settings/context/memory/load",
            "/api/embeddings/descriptors",
            "/api/settings/context/memory/knowledge-count"
        ]
    );
    for call in t
        .calls
        .borrow()
        .windows(3)
        .filter(|w| w[1] != "/api/auth/status")
    {
        assert_eq!(call[0], "/api/auth/status");
        assert_eq!(call[2], "/api/auth/status");
    }
    let app = probe.borrow().app.unwrap();
    assert!(app.peek().auth.binding.is_none());
}
#[tokio::test]
async fn failed_fresh_memory_read_proof_stops_publication_and_next_private_request() {
    let t = transport();
    let release = t.delay("/api/settings/context/memory/load");
    let (mut dom, _) = mount_panel(t.owner().await, Some(panel));
    pump(&mut dom);
    t.status.borrow_mut().authenticated = false;
    release.send(()).unwrap();
    pump(&mut dom);
    assert_eq!(private_calls(&t), ["/api/settings/context/memory/load"]);
    let html = dioxus::ssr::render(&dom);
    assert!(
        html.contains("role=\"alert\"") && html.contains("Couldn&#39;t load memory settings"),
        "{html}"
    );
    assert!(!html.contains("How agents remember"));
}
#[tokio::test]
async fn settings_positive_exact_cas_and_lost_ack_or_edit_aba_retain_original_request() {
    for stale in [0, 1, 2, 3, 4] {
        let t = transport();
        let (mut dom, probe) = mount(t.owner().await);
        let mut app = probe.borrow().app.unwrap();
        let owner = RequestOwner::runtime(probe.borrow().source.clone().unwrap());
        assert_eq!(owner.revalidate().await, Ok(()));
        let (mut draft, error) = dom.in_scope(ScopeId::APP, || {
            (
                Signal::new(Some(SettingsDraft::new(settings()))),
                Signal::new(None::<String>),
            )
        });
        draft.write().as_mut().unwrap().value.layers.file = true;
        draft.write().as_mut().unwrap().edited();
        app.write().chat.input = EXACT.into();
        app.write().chat.draft_activity.composition(true);
        let release = t.delay(SUBMIT);
        dom.in_scope(ScopeId::APP, || save_settings(draft, error, owner));
        pump(&mut dom);
        let original = draft.peek().as_ref().unwrap().flight.clone().unwrap();
        let original_pair = app
            .peek()
            .auth
            .owner_identity()
            .unwrap()
            .paired()
            .unwrap()
            .clone();
        match stale {
            1 => {
                t.status.borrow_mut().authenticated = false;
            }
            2 => {
                app.write().runtime.selection_epoch = Default::default();
                app.write().runtime.selection_epoch = Default::default();
            }
            3 => {
                draft.with_mut(|d| {
                    let d = d.as_mut().unwrap();
                    d.value.layers.file = false;
                    d.edited();
                    d.value.layers.file = true;
                    d.edited();
                    d.composing = true;
                });
            }
            4 => {
                let replacement = t.owner().await;
                app.with_mut(|s| {
                    s.auth.set_paired_owner(replacement);
                    crate::features::chat_sessions::state::synchronize(s);
                });
                app.with_mut(|s| {
                    s.auth.set_paired_owner(original_pair);
                    crate::features::chat_sessions::state::synchronize(s);
                });
            }
            _ => {}
        }
        release.send(()).unwrap();
        pump(&mut dom);
        let d = draft.peek();
        let d = d.as_ref().unwrap();
        if stale == 0 {
            assert!(!d.pending && d.flight.is_none());
            assert_eq!(d.base.revision, 5);
            assert_eq!(d.base.settings.layers, MemoryLayers::BOTH);
        } else {
            assert!(d.pending);
            assert!(d.owns(&original));
            assert_eq!(d.base.revision, 4);
            assert_eq!(d.flight.as_ref().unwrap().request, original.request);
            assert!(d.request().is_none());
        }
        assert_eq!(app.peek().chat.input.as_bytes(), EXACT.as_bytes());
        assert!(app.peek().chat.draft_activity.composing);
        assert_eq!(private_calls(&t).len(), 1);
    }
}
#[tokio::test]
async fn original_edit_change_during_fresh_preflight_prevents_dispatch_without_releasing_replacement(
) {
    let t = transport();
    let (mut dom, probe) = mount(t.owner().await);
    let owner = RequestOwner::runtime(probe.borrow().source.clone().unwrap());
    let (mut draft, error) = dom.in_scope(ScopeId::APP, || {
        (
            Signal::new(Some(SettingsDraft::new(settings()))),
            Signal::new(None::<String>),
        )
    });
    draft.write().as_mut().unwrap().value.layers.file = true;
    draft.write().as_mut().unwrap().edited();
    let release = t.delay("/api/auth/status");
    dom.in_scope(ScopeId::APP, || save_settings(draft, error, owner));
    pump(&mut dom);
    draft.with_mut(|d| {
        let d = d.as_mut().unwrap();
        d.value.layers.file = false;
        d.edited();
    });
    release.send(()).unwrap();
    pump(&mut dom);
    assert!(private_calls(&t).is_empty());
    assert!(!draft.peek().as_ref().unwrap().pending);
    assert_eq!(draft.peek().as_ref().unwrap().value.layers.file, false);
}
#[tokio::test]
async fn scoped_record_correction_and_deletion_positive_or_project_aba_keep_exact_frozen_identity()
{
    for deletion in [false, true] {
        for stale in [false, true] {
            let t = transport();
            let (mut dom, probe) = mount(t.owner().await);
            let mut app = probe.borrow().app.unwrap();
            let owner = RequestOwner::view(probe.borrow().source.clone().unwrap());
            assert_eq!(owner.revalidate().await, Ok(()));
            let (mut editor, mut records, generation, error) = dom.in_scope(ScopeId::APP, || {
                (
                    Signal::new(RecordEditor::new(memory())),
                    Signal::new(RecordPages::default()),
                    Signal::new(0u64),
                    Signal::new(None::<String>),
                )
            });
            let scope = records.origin_scope();
            dom.in_scope(ScopeId::APP, || {
                records.write().publish(
                    MemoryPage {
                        records: vec![memory()],
                        more: false,
                    },
                    false,
                    scope,
                )
            });
            editor.write().content = format!("{EXACT}new\r");
            editor.write().edited();
            let d = editor.peek().clone();
            let request = if deletion {
                RecordRequest::Delete {
                    chat: 1,
                    id: d.base.id.clone(),
                    version: d.base.version,
                    mutation: "original-delete".into(),
                }
            } else {
                RecordRequest::Correct(UpdateMemoryRequest {
                    chat_id: 1,
                    id: d.base.id.clone(),
                    expected_version: d.base.version,
                    title: d.title.clone(),
                    folder: d.folder.clone(),
                    kind: d.base.kind,
                    when: None,
                    content: d.content.clone(),
                    pinned: d.base.pinned,
                    mutation_id: "original-correct".into(),
                    provenance: None,
                })
            };
            let flight = RecordFlight {
                identity: Default::default(),
                owner,
                request,
                edit: d.edit,
            };
            let release = t.delay(SUBMIT);
            dom.in_scope(ScopeId::APP, || {
                mutate_record(editor, flight.clone(), records, generation, error)
            });
            pump(&mut dom);
            if stale {
                app.with_mut(|s| {
                    s.projects.selected_id = Some("project-b".into());
                    s.ui.project_selection_view = Default::default();
                });
                app.with_mut(|s| {
                    s.projects.selected_id = Some("project-a".into());
                    s.ui.project_selection_view = Default::default();
                });
                editor.write().content = EXACT.into();
                editor.write().edited();
                editor.write().composing = true;
            }
            release.send(()).unwrap();
            pump(&mut dom);
            if stale {
                assert!(editor.peek().owns(&flight));
                assert_eq!(editor.peek().base.version, 2);
                assert_eq!(editor.peek().content.as_bytes(), EXACT.as_bytes());
                assert!(editor.peek().composing);
                assert_eq!(records.peek().page.as_ref().unwrap().records.len(), 1);
            } else {
                assert!(editor.peek().flight.is_none());
                assert_eq!(editor.peek().base.version, 3);
                assert_eq!(
                    records.peek().page.as_ref().unwrap().records.len(),
                    if deletion { 0 } else { 1 }
                );
            }
            assert_eq!(private_calls(&t).len(), 1);
        }
    }
}
#[tokio::test]
async fn meaning_matches_keep_their_rank_and_a_late_answer_without_fresh_proof_is_dropped() {
    let mut second = memory();
    second.id = "record-0".into();
    let ranked = kanto_contracts::memory::MemoryMeaningMatches {
        records: vec![memory(), second.clone()],
        by_meaning: true,
    };
    let seen = Rc::new(RefCell::new(Vec::new()));
    let sink = seen.clone();
    let t = Transport::new(move |path, body| {
        assert_eq!(path, "/api/settings/context/memory/meaning");
        sink.borrow_mut().push(body);
        Ok(serde_json::to_vec(&ranked).unwrap())
    });
    let (mut dom, probe) = mount(t.owner().await);
    let owner = RequestOwner::view(probe.borrow().source.clone().unwrap());
    let (query, edit, records, generation) = dom.in_scope(ScopeId::APP, || {
        (
            Signal::new("coffee\r\n▎".to_owned()),
            Signal::new(0u64),
            Signal::new(RecordPages::default()),
            Signal::new(0u64),
        )
    });
    dom.in_scope(ScopeId::APP, || {
        search_by_meaning(owner.clone(), 1, query, edit, records, generation)
    });
    pump(&mut dom);
    assert_eq!(seen.borrow()[0]["chat_id"], 1);
    assert_eq!(seen.borrow()[0]["query"], "coffee\r\n▎");
    {
        let pages = records.peek();
        assert_eq!(pages.query, "coffee\r\n▎");
        let ids: Vec<_> = pages
            .page
            .as_ref()
            .unwrap()
            .records
            .iter()
            .map(|m| m.id.clone())
            .collect();
        // Ranked, not sorted by id.
        assert_eq!(ids, ["record-a", "record-0"]);
        assert!(!pages.page.as_ref().unwrap().more);
    }
    let mut query = query;
    let release = t.delay("/api/settings/context/memory/meaning");
    query.set("tea".into());
    dom.in_scope(ScopeId::APP, || {
        search_by_meaning(owner, 1, query, edit, records, generation)
    });
    pump(&mut dom);
    t.status.borrow_mut().authenticated = false;
    release.send(()).unwrap();
    pump(&mut dom);
    assert_eq!(records.peek().query, "coffee\r\n▎");
    assert_eq!(t.calls.borrow().last().unwrap(), "/api/auth/status");
    let source = probe.borrow().source.clone().unwrap();
    assert!(
        requests::records(&RequestOwner::view(source), || true, 1, String::new(), None)
            .await
            .is_err()
    );
}
#[tokio::test]
async fn embedding_unknown_is_inspected_by_original_id_without_regenerating_or_replaying_download()
{
    use kanto_contracts::memory::{EmbeddingInitialization, EmbeddingInitializationState};
    let t = Transport::new(|path, body| match path {
        "/api/settings/context/memory/embedding-status" => {
            assert_eq!(body["operation_id"], "original-init");
            Ok(serde_json::to_vec(&EmbeddingInitialization {
                operation_id: "original-init".into(),
                descriptor_id: "saved-descriptor".into(),
                state: EmbeddingInitializationState::Completed,
                download: None,
            })
            .unwrap())
        }
        _ => panic!("unexpected effect: {path}"),
    });
    let (mut dom, probe) = mount(t.owner().await);
    let owner = RequestOwner::runtime(probe.borrow().source.clone().unwrap());
    let (intent, state, generation, error) = dom.in_scope(ScopeId::APP, || {
        (
            Signal::new(Some(EmbeddingIntent {
                owner,
                operation: "original-init".into(),
                revision: 4,
                descriptor: "saved-descriptor".into(),
                edit: 0,
            })),
            Signal::new(None::<EmbeddingInitialization>),
            Signal::new(0u64),
            Signal::new(None::<String>),
        )
    });
    dom.in_scope(ScopeId::APP, || {
        check_embedding(intent, state, generation, error)
    });
    pump(&mut dom);
    assert_eq!(
        state.peek().as_ref().unwrap().state,
        EmbeddingInitializationState::Completed
    );
    assert_eq!(intent.peek().as_ref().unwrap().operation, "original-init");
    assert_eq!(
        private_calls(&t),
        ["/api/settings/context/memory/embedding-status"]
    );
}
#[tokio::test]
async fn typed_error_is_freshly_validated_and_retired_original_root_cannot_dispatch() {
    let t = Transport::new(|_, _| Err(ClientError::Offline));
    let (dom, probe) = mount(t.owner().await);
    let source = probe.borrow().source.clone().unwrap();
    let owner = RequestOwner::runtime(source.clone());
    assert!(matches!(
        requests::settings(&owner, || true).await,
        Err(ClientError::Offline)
    ));
    assert_eq!(t.calls.borrow().last().unwrap(), "/api/auth/status");
    let relay = probe.borrow().relay.clone().unwrap();
    dom.in_scope(ScopeId::APP, || relay.retire(&relay.capture()).unwrap());
    let count = t.calls.borrow().len();
    assert!(requests::settings(&owner, || true).await.is_err());
    let fresh = dom.in_scope(ScopeId::APP, || {
        RequestOwner::runtime(run_view::capture(source.app))
    });
    assert!(requests::settings(&fresh, || true).await.is_err());
    assert_eq!(t.calls.borrow().len(), count);
}
#[tokio::test]
async fn initialization_revision_refusal_releases_the_pending_intent_and_keeps_the_draft() {
    let t = Transport::new(|path, _| match path {
        "/api/settings/context/memory/initialize-embedding" => Err(ClientError::Conflict),
        _ => panic!("unexpected effect: {path}"),
    });
    let (mut dom, probe) = mount(t.owner().await);
    let owner = RequestOwner::runtime(probe.borrow().source.clone().unwrap());
    let mut base = settings();
    base.settings.embedding_descriptor = Some("saved-descriptor".into());
    let (draft, intent, state, generation, error) = dom.in_scope(ScopeId::APP, || {
        (
            Signal::new(Some(SettingsDraft::new(base.clone()))),
            Signal::new(None),
            Signal::new(None),
            Signal::new(0),
            Signal::new(None),
        )
    });
    dom.in_scope(ScopeId::APP, || {
        initialize_embedding(draft, intent, state, generation, error, owner)
    });
    pump(&mut dom);
    assert!(intent.peek().is_none());
    assert!(state.peek().is_none());
    assert_eq!(draft.peek().as_ref().unwrap().base, base);
    assert!(error
        .peek()
        .as_ref()
        .unwrap()
        .contains("Review saved version"));
}

#[tokio::test]
async fn original_initialization_unknown_retains_id_and_inspects_without_replaying_or_replacing_newer_draft(
) {
    use kanto_contracts::memory::{EmbeddingInitialization, EmbeddingInitializationState};
    let operation = Rc::new(RefCell::new(None::<String>));
    let stored = operation.clone();
    let t = Transport::new(move |path, body| match path {
        "/api/settings/context/memory/initialize-embedding" => {
            assert!(stored.borrow().is_none());
            *stored.borrow_mut() = Some(body["operation_id"].as_str().unwrap().into());
            Err(ClientError::Offline)
        }
        "/api/settings/context/memory/embedding-status" => {
            assert_eq!(body["operation_id"].as_str(), stored.borrow().as_deref());
            Ok(serde_json::to_vec(&EmbeddingInitialization {
                operation_id: stored.borrow().clone().unwrap(),
                descriptor_id: "saved-descriptor".into(),
                state: EmbeddingInitializationState::Completed,
                download: None,
            })
            .unwrap())
        }
        _ => panic!("unexpected effect: {path}"),
    });
    let (mut dom, probe) = mount(t.owner().await);
    let owner = RequestOwner::runtime(probe.borrow().source.clone().unwrap());
    let mut base = settings();
    base.settings.embedding_descriptor = Some("saved-descriptor".into());
    let (mut draft, intent, state, generation, error) = dom.in_scope(ScopeId::APP, || {
        (
            Signal::new(Some(SettingsDraft::new(base))),
            Signal::new(None::<EmbeddingIntent>),
            Signal::new(None::<EmbeddingInitialization>),
            Signal::new(0u64),
            Signal::new(None::<String>),
        )
    });
    dom.in_scope(ScopeId::APP, || {
        initialize_embedding(draft, intent, state, generation, error, owner.clone())
    });
    pump(&mut dom);
    let original = intent.peek().clone().unwrap();
    assert!(state.peek().is_none());
    assert_eq!(original.operation, operation.borrow().clone().unwrap());
    draft.with_mut(|d| {
        let d = d.as_mut().unwrap();
        d.value.layers = MemoryLayers::OFF;
        d.edited();
        d.composing = true;
        d.value.embedding_descriptor = Some("newer-unsaved-descriptor".into());
    });
    dom.in_scope(ScopeId::APP, || {
        initialize_embedding(draft, intent, state, generation, error, owner)
    });
    pump(&mut dom);
    dom.in_scope(ScopeId::APP, || {
        check_embedding(intent, state, generation, error)
    });
    pump(&mut dom);
    assert_eq!(
        intent.peek().as_ref().unwrap().operation,
        original.operation
    );
    assert_eq!(
        state.peek().as_ref().unwrap().state,
        EmbeddingInitializationState::Completed
    );
    assert_eq!(
        draft.peek().as_ref().unwrap().value.layers,
        MemoryLayers::OFF
    );
    assert!(draft.peek().as_ref().unwrap().composing);
    assert_eq!(
        private_calls(&t),
        [
            "/api/settings/context/memory/initialize-embedding",
            "/api/settings/context/memory/embedding-status"
        ]
    );
}
#[tokio::test]
async fn generic_memory_conflict_is_unknown_not_receipt_of_a_refused_post_commit_readback() {
    let t = Transport::new(|_, _| Err(ClientError::Conflict));
    let (mut dom, probe) = mount(t.owner().await);
    let owner = RequestOwner::runtime(probe.borrow().source.clone().unwrap());
    let (mut draft, error) = dom.in_scope(ScopeId::APP, || {
        (
            Signal::new(Some(SettingsDraft::new(settings()))),
            Signal::new(None::<String>),
        )
    });
    draft.write().as_mut().unwrap().value.layers.file = true;
    draft.write().as_mut().unwrap().edited();
    dom.in_scope(ScopeId::APP, || save_settings(draft, error, owner));
    pump(&mut dom);
    assert!(
        draft.peek().as_ref().unwrap().pending && draft.peek().as_ref().unwrap().flight.is_some()
    );
    assert_eq!(private_calls(&t).len(), 1);
}
fn retained_panel(mut app: Signal<AppState>) -> Element {
    let editor = use_context_provider(MemoryEditor::new);
    let owner = use_hook(move || RequestOwner::runtime(run_view::capture(app)));
    let control = app.read().chat.input.clone();
    use_effect(move || {
        let control = app.read().chat.input.clone();
        if control == "save-retained" && editor.draft.peek().as_ref().is_some_and(|d| !d.pending) {
            let mut draft = editor.draft;
            draft.with_mut(|d| {
                let d = d.as_mut().unwrap();
                d.value.layers.file = true;
                d.edited();
            });
            save_settings(draft, editor.error, owner.clone());
        }
    });
    rsx! {if control!="hide-child"{MemorySettingsPanel {chat_id:1, compact: true}}}
}
#[tokio::test]
async fn root_supplied_same_memory_graph_retains_unknown_across_child_disposal_and_reopen_without_replay(
) {
    let t = transport();
    let (mut dom, probe) = mount_panel(t.owner().await, Some(retained_panel));
    pump(&mut dom);
    let mut app = probe.borrow().app.unwrap();
    let release = t.delay(SUBMIT);
    app.write().chat.input = "save-retained".into();
    pump(&mut dom);
    assert_eq!(
        private_calls(&t)
            .iter()
            .filter(|p| p.as_str() == SUBMIT)
            .count(),
        1
    );
    app.write().chat.input = "hide-child".into();
    pump(&mut dom);
    t.status.borrow_mut().authenticated = false;
    release.send(()).unwrap();
    pump(&mut dom);
    t.status.borrow_mut().authenticated = true;
    app.write().chat.input = "reopen-child".into();
    pump(&mut dom);
    let html = dioxus::ssr::render(&dom);
    // The unknown save keeps only its recovery button; the words were a notice.
    assert!(html.contains(">Check saved settings<"), "{html}");
    let folder = html.split("aria-label=\"Memory folder\"").nth(1).unwrap();
    assert!(folder.split('>').next().unwrap().contains("checked"));
    assert_eq!(
        private_calls(&t)
            .iter()
            .filter(|p| p.as_str() == SUBMIT)
            .count(),
        1
    );
}

/// Whether the switch with this label is on in the rendered page.
fn switched_on(html: &str, label: &str) -> bool {
    let after = html
        .split(&format!("aria-label=\"{label}\""))
        .nth(1)
        .unwrap_or_else(|| panic!("no {label} switch"));
    after.split('>').next().unwrap().contains("checked")
}
#[tokio::test]
async fn how_agents_remember_is_two_switches_then_the_memory_agent() {
    let t = transport();
    let (mut dom, _) = mount_panel(t.owner().await, Some(panel));
    pump(&mut dom);
    let html = dioxus::ssr::render(&dom);
    let mut from = 0;
    for label in [
        "How agents remember",
        "Memory folder",
        "Memory agent",
        "Bots always have both.",
        "aria-label=\"Memory agent model\"",
        "Embeddings",
        "What it knows",
        "Search what it knows",
    ] {
        let at = html[from..]
            .find(label)
            .unwrap_or_else(|| panic!("{label} is missing or out of order"));
        from += at;
    }
    assert!(!switched_on(&html, "Memory folder"));
    assert!(switched_on(&html, "Memory agent"));
    assert!(!switched_on(&html, "Embeddings"));
    assert!(html.contains("Off: searches memories by their words"));
    // The phone's model row is the mock's sheet row: its name and value, no line under it.
    assert!(!html.contains("Recalls and learns"), "{html}");
    for old in [
        "Mode",
        "Saved memories",
        "Export",
        "Memory budget (tokens)",
        "Enable memory",
    ] {
        assert!(!html.contains(&format!(">{old}<")), "{old} is still shown");
    }
}

#[tokio::test]
async fn with_both_switches_off_what_it_knows_can_still_be_searched() {
    let html = page_for(
        MemorySettings {
            layers: MemoryLayers::OFF,
            ..MemorySettings::default()
        },
        3,
    )
    .await;
    assert!(!switched_on(&html, "Memory folder"));
    assert!(!switched_on(&html, "Memory agent"));
    assert!(html.contains("Search what it knows"));
    assert!(html.contains("<span class=\"sk-count\">3</span>"));
    assert!(!html.contains("Nothing learned yet"));
}

#[tokio::test]
async fn opening_the_page_reads_the_count_but_lists_no_memories() {
    let t = Transport::new(move |path, _| match path {
        "/api/settings/context/memory/load" => Ok(serde_json::to_vec(&MemorySettingsSnapshot {
            revision: 4,
            settings: MemorySettings {
                layers: MemoryLayers::OFF,
                ..MemorySettings::default()
            },
        })
        .unwrap()),
        "/api/embeddings/descriptors" => {
            Ok(serde_json::to_vec(&Vec::<EmbeddingDescriptor>::new()).unwrap())
        }
        "/api/settings/context/memory/knowledge-count" => Ok(b"0".to_vec()),
        "/api/provider/pools/list" => Err(ClientError::Offline),
        _ => panic!("unexpected effect on open: {path}"),
    });
    let (mut dom, _) = mount_panel(t.owner().await, Some(panel));
    pump(&mut dom);
    let calls = private_calls(&t);
    assert!(calls.contains(&"/api/settings/context/memory/knowledge-count".to_string()));
    assert!(!calls.contains(&"/api/settings/context/memory/inspect".to_string()));
    assert!(!calls.contains(&"/api/settings/context/memory/index".to_string()));
    let html = dioxus::ssr::render(&dom);
    assert!(html.contains("Nothing learned yet"));
    assert!(!html.contains("Search what it knows"));
    assert!(!html.contains("class=\"sk-count\""));
}

#[tokio::test]
async fn failed_record_page_keeps_the_search_and_old_records_until_recovery() {
    let first = Cell::new(true);
    let t = Transport::new(move |path, body| {
        assert_eq!(path, "/api/settings/context/memory/inspect");
        assert_eq!(body["after"], "record-a");
        if first.replace(false) {
            return Err(ClientError::Offline);
        }
        let mut next = memory();
        next.id = "record-b".into();
        Ok(serde_json::to_vec(&MemoryPage {
            records: vec![next],
            more: false,
        })
        .unwrap())
    });
    let (mut dom, probe) = mount(t.owner().await);
    let owner = RequestOwner::view(probe.borrow().source.clone().unwrap());
    let records = dom.in_scope(ScopeId::APP, || {
        let records = Signal::new(RecordPages {
            query: "find".into(),
            after: Some("record-a".into()),
            page: Some(MemoryPage {
                records: vec![memory()],
                more: true,
            }),
            ..RecordPages::default()
        });
        super::records::search_records(
            owner,
            1,
            Signal::new("find".into()),
            Signal::new(0),
            records,
            Signal::new(0),
            true,
        );
        records
    });
    pump(&mut dom);
    assert!(records.peek().can_append("find"));
    assert_eq!(
        records.peek().page.as_ref().unwrap().records,
        vec![memory()]
    );
    pump_until(&mut dom, |_| !records.peek().can_append("find")).await;
    let resolved = records.peek();
    assert_eq!(resolved.query, "find");
    assert_eq!(resolved.page.as_ref().unwrap().records[1].id, "record-b");
    assert!(!resolved.can_append("find"));
}

fn cited() -> kanto_contracts::memory::MemoryAgentMatch {
    kanto_contracts::memory::MemoryAgentMatch {
        id: "record-a".into(),
        version: 2,
        text: "It rains on Tuesdays.".into(),
    }
}

#[tokio::test]
async fn the_memory_agent_answers_the_question_sent_and_a_newer_one_drops_it() {
    use super::records::{ask, Asked};
    let t = Transport::new(move |path, body| {
        assert_eq!(path, "/api/settings/context/memory/ask");
        assert_eq!(body["chat_id"], 1);
        assert_eq!(body["question"], "When does it rain?");
        Ok(
            serde_json::to_vec(&kanto_contracts::memory::MemoryAgentAnswer {
                answer: "On Tuesdays.".into(),
                matches: vec![cited()],
            })
            .unwrap(),
        )
    });
    let (mut dom, probe) = mount(t.owner().await);
    let owner = RequestOwner::view(probe.borrow().source.clone().unwrap());
    let (asked, generation) = dom.in_scope(ScopeId::APP, || {
        let (asked, generation) = (Signal::new(Asked::Nothing), Signal::new(0u64));
        ask(
            owner.clone(),
            1,
            "  When does it rain? ".into(),
            generation,
            asked,
        );
        (asked, generation)
    });
    assert_eq!(*asked.peek(), Asked::Asking);
    pump_until(&mut dom, |_| *asked.peek() != Asked::Asking).await;
    assert_eq!(
        *asked.peek(),
        Asked::Answer("On Tuesdays.".into(), vec![cited()])
    );

    // Typing again before the answer lands drops it: the question is sent
    // and held, a newer one replaces it, then its answer arrives too late.
    let asks = |t: &Transport| {
        t.calls
            .borrow()
            .iter()
            .filter(|p| p.ends_with("/memory/ask"))
            .count()
    };
    let release = t.delay("/api/settings/context/memory/ask");
    let (asked, mut generation) = dom.in_scope(ScopeId::APP, || {
        ask(owner, 1, "When does it rain?".into(), generation, asked);
        (asked, generation)
    });
    assert_eq!(*asked.peek(), Asked::Asking);
    pump_until(&mut dom, |_| asks(&t) == 2).await;
    dom.in_scope(ScopeId::APP, || {
        generation += 1;
        let mut asked = asked;
        asked.set(Asked::Nothing);
    });
    release.send(()).unwrap();
    // The late answer is checked once more against the owner, then dropped.
    let checked_after = |t: &Transport| {
        let calls = t.calls.borrow();
        calls
            .iter()
            .rposition(|p| p.ends_with("/memory/ask"))
            .is_some_and(|at| at + 1 < calls.len())
    };
    pump_until(&mut dom, |_| checked_after(&t)).await;
    pump(&mut dom);
    assert_eq!(*asked.peek(), Asked::Nothing);
}

/// The saved settings and how many memories there are, for a page that only reads.
async fn page_for(settings: MemorySettings, known: u64) -> String {
    let t = Transport::new(move |path, _| match path {
        "/api/settings/context/memory/load" => Ok(serde_json::to_vec(&MemorySettingsSnapshot {
            revision: 4,
            settings: settings.clone(),
        })
        .unwrap()),
        "/api/embeddings/descriptors" => {
            Ok(serde_json::to_vec(&Vec::<EmbeddingDescriptor>::new()).unwrap())
        }
        "/api/settings/context/memory/knowledge-count" => Ok(known.to_string().into_bytes()),
        "/api/provider/pools/list" => Err(ClientError::Offline),
        _ => panic!("unexpected effect: {path}"),
    });
    let (mut dom, _) = mount_panel(t.owner().await, Some(panel));
    pump(&mut dom);
    dioxus::ssr::render(&dom)
}
#[tokio::test]
async fn agent_mode_has_one_model_control_that_starts_with_flash() {
    let html = page_for(
        MemorySettings {
            layers: MemoryLayers::LEARNER,
            ..MemorySettings::default()
        },
        0,
    )
    .await;
    assert!(html.contains("Memory agent model"));
    assert!(html.contains("DeepSeek V4.1 Flash"));
    assert!(!html.contains("Choose a model"));
}
#[tokio::test]
async fn a_saved_embedding_model_that_is_not_ready_searches_by_words_quietly() {
    let off = page_for(
        MemorySettings {
            layers: MemoryLayers::LEARNER,
            ..MemorySettings::default()
        },
        0,
    )
    .await;
    assert!(!off.contains("Embedding model"));
    assert!(!off.contains("Refresh index status"));
    assert!(!off.contains("Indexing:"));
    let on = page_for(
        MemorySettings {
            layers: MemoryLayers::LEARNER,
            embedding_descriptor: Some("space".into()),
            ..MemorySettings::default()
        },
        0,
    )
    .await;
    assert!(switched_on(&on, "Embeddings"));
    assert!(on.contains("Embedding model"));
    assert!(on.contains("Searches by words until the model is downloaded"));
    assert!(!on.contains("Downloading"));
    assert!(!on.contains("Refresh index status"));
    assert!(!on.contains("Indexing:"));
}
#[tokio::test]
async fn forget_sends_one_confirmed_delete_and_drops_the_match() {
    let t = transport();
    let (mut dom, probe) = mount(t.owner().await);
    let owner = RequestOwner::view(probe.borrow().source.clone().unwrap());
    let (mut records, generation, error) = dom.in_scope(ScopeId::APP, || {
        (
            Signal::new(RecordPages::default()),
            Signal::new(0u64),
            Signal::new(None::<String>),
        )
    });
    let scope = records.origin_scope();
    dom.in_scope(ScopeId::APP, || {
        records.write().publish(
            MemoryPage {
                records: vec![memory()],
                more: false,
            },
            false,
            scope,
        )
    });
    let editor = records.peek().retained[0].editor;
    dom.in_scope(ScopeId::APP, || {
        forget(owner.clone(), editor, 1, records, generation, error)
    });
    // A second press while it is on its way sends nothing more.
    dom.in_scope(ScopeId::APP, || {
        forget(owner, editor, 1, records, generation, error)
    });
    pump(&mut dom);
    assert!(editor.peek().flight.is_none());
    assert_eq!(editor.peek().base.lifecycle, MemoryLifecycle::Deleted);
    assert!(records.peek().page.as_ref().unwrap().records.is_empty());
    assert_eq!(
        records.peek().retained[0].observed.lifecycle,
        MemoryLifecycle::Deleted
    );
    assert!(error.peek().is_none());
    assert_eq!(private_calls(&t), [SUBMIT]);
}
#[tokio::test]
async fn forgetting_a_cited_match_sends_its_version_and_drops_it_from_the_answer() {
    use super::records::{forget_match, Asked};
    let t = transport();
    let (mut dom, probe) = mount(t.owner().await);
    let owner = RequestOwner::view(probe.borrow().source.clone().unwrap());
    let (asked, forgetting, known, error) = dom.in_scope(ScopeId::APP, || {
        (
            Signal::new(Asked::Answer("On Tuesdays.".into(), vec![cited()])),
            Signal::new(Vec::<String>::new()),
            Signal::new(Some(3u64)),
            Signal::new(None::<String>),
        )
    });
    dom.in_scope(ScopeId::APP, || {
        forget_match(owner.clone(), 1, cited(), asked, forgetting, known, error)
    });
    // A second press while it is on its way sends nothing more.
    dom.in_scope(ScopeId::APP, || {
        forget_match(owner, 1, cited(), asked, forgetting, known, error)
    });
    pump_until(&mut dom, |_| forgetting.peek().is_empty()).await;
    assert_eq!(
        *asked.peek(),
        Asked::Answer("On Tuesdays.".into(), Vec::new())
    );
    assert_eq!(*known.peek(), Some(2));
    assert!(error.peek().is_none());
    assert_eq!(private_calls(&t), [SUBMIT]);
}
fn desktop_panel(app: Signal<AppState>) -> Element {
    let editor = use_context_provider(MemoryEditor::new);
    use_effect(move || {
        if app.read().chat.input == "edit-desktop" {
            let mut draft = editor.draft;
            draft.with_mut(|d| {
                if let Some(d) = d.as_mut().filter(|d| !d.value.layers.file) {
                    d.value.layers.file = true;
                    d.edited();
                }
            });
        }
    });
    rsx! {MemorySettingsPanel {chat_id:1}}
}
#[tokio::test]
async fn memory_settings_desktop_rows_save_each_change_once() {
    let t = transport();
    let (mut dom, probe) = mount_panel(t.owner().await, Some(desktop_panel));
    pump(&mut dom);
    let html = dioxus::ssr::render(&dom);
    for label in [
        "Memory folder",
        "Memory agent",
        "Embeddings",
        "What it knows",
        "Search what it knows",
    ] {
        assert!(html.contains(label), "missing {label}");
    }
    assert!(!html.contains("<select"));
    assert!(!html.contains("Memory size"));
    assert!(!html.contains(">Save<"));
    let submits = |t: &Transport| {
        private_calls(t)
            .iter()
            .filter(|p| p.as_str() == SUBMIT)
            .count()
    };
    assert_eq!(submits(&t), 0);
    let mut app = probe.borrow().app.unwrap();
    app.write().chat.input = "edit-desktop".into();
    pump(&mut dom);
    pump(&mut dom);
    assert_eq!(submits(&t), 1);
}
