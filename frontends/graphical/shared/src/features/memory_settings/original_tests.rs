//! SAME registered RootAuthority/issued paired transport and exact native drafts.
//! Fixture evidence only; physical browser IME/Undo stays parent acceptance.
use super::records::mutate_record;
use super::*;
use crate::features::settings_services::paired_tests::{mount, pump, Transport, EXACT};
use kanto_client::connection::ClientError;
use kanto_contracts::memory::{MemoryLifecycle, MemoryScope};
use std::{cell::RefCell, rc::Rc};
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
        id: "record".into(),
        version: 2,
        scope: MemoryScope::Session,
        scope_id: 1,
        owner_id: String::new(),
        title: EXACT.into(),
        folder: "personal".into(),
        kind: MemoryKind::Decision,
        when: None,
        content: EXACT.into(),
        pinned: false,
        lifecycle: MemoryLifecycle::Active,
        provenance: "user".into(),
        sources: vec![],
        desired_embedding_space: None,
        updated_at: "now".into(),
    }
}
fn outcome(submitted: &SubmitMemoryOperation) -> MemoryOperationStatus {
    let outcome = match &submitted.intent {
        MemoryOperationIntent::Settings(r) => {
            MemoryOperationOutcome::ConfirmedSettings(MemorySettingsSnapshot {
                revision: r.value.revision + 1,
                settings: r.value.settings.clone(),
            })
        }
        MemoryOperationIntent::Correct(r) => {
            let mut m = memory();
            m.version = r.expected_version + 1;
            m.title = r.title.clone();
            m.folder = r.folder.clone();
            m.kind = r.kind;
            m.when = r.when.clone();
            m.content = r.content.clone();
            m.pinned = r.pinned;
            m.sources = vec![kanto_contracts::memory::MemorySource {
                source_type: "user".into(),
                chat_id: r.chat_id,
                call_id: None,
                note: "Explicit durable memory correction".into(),
            }];
            m.desired_embedding_space = Some("new-embedding-space".into());
            MemoryOperationOutcome::ConfirmedMemory(m)
        }
        MemoryOperationIntent::Delete(r) => {
            let mut m = memory();
            m.version = r.expected_version + 1;
            m.content.clear();
            m.lifecycle = MemoryLifecycle::Deleted;
            m.desired_embedding_space = Some("new-embedding-space".into());
            MemoryOperationOutcome::ConfirmedMemory(m)
        }
        _ => panic!("no other effect"),
    };
    MemoryOperationStatus {
        reference: submitted.reference.clone(),
        expected_revision: Some(submitted.intent.expected_revision()),
        outcome,
    }
}
fn transport(error: ClientError, missing: bool) -> Transport {
    let stored = Rc::new(RefCell::new(None::<SubmitMemoryOperation>));
    Transport::new(move |path, body| match path {
        SUBMIT => {
            let submitted: SubmitMemoryOperation =
                serde_json::from_value(body["submitted"].clone()).unwrap();
            if let Some(original) = stored.borrow().as_ref() {
                assert!(
                    original == &submitted,
                    "retry must keep the original identity and bytes"
                );
                assert!(missing, "observed operations only need a status read");
                return Ok(serde_json::to_vec(&outcome(&submitted)).unwrap());
            }
            *stored.borrow_mut() = Some(submitted);
            Err(error.clone())
        }
        STATUS => {
            let original = stored.borrow();
            let original = original.as_ref().unwrap();
            let reference: MemoryOperationReference =
                serde_json::from_value(body["reference"].clone()).unwrap();
            assert_eq!(reference, original.reference);
            assert!(body.get("intent").is_none());
            let value = if missing {
                MemoryOperationStatus {
                    reference,
                    expected_revision: None,
                    outcome: MemoryOperationOutcome::NotObserved,
                }
            } else {
                outcome(original)
            };
            Ok(serde_json::to_vec(&value).unwrap())
        }
        _ => panic!("no fallback/metadata proof: {path}"),
    })
}
fn calls(t: &Transport) -> Vec<String> {
    t.calls
        .borrow()
        .iter()
        .filter(|p| p.as_str() != "/api/auth/status")
        .cloned()
        .collect()
}
#[tokio::test]
async fn same_root_memory_retirement_custody_includes_dirty_composing_and_original_unknown() {
    let t = transport(ClientError::Offline, false);
    let (dom, probe) = mount(t.owner().await);
    dom.in_scope(ScopeId::APP, || {
        let retained = consume_context::<MemoryEditor>();
        let guard = crate::features::workspace::capture_retirement(probe.borrow().app);
        assert!(!retained.blocks_retirement());
        let mut draft = retained.draft;
        draft.set(Some(SettingsDraft::new(settings())));
        assert!(!retained.blocks_retirement());
        draft.with_mut(|d| {
            let d = d.as_mut().unwrap();
            d.value.layers = MemoryLayers::OFF;
            d.edited();
        });
        assert!(retained.blocks_retirement());
        assert!(crate::features::workspace::retirement_blocked(guard));
        draft.with_mut(|d| {
            let d = d.as_mut().unwrap();
            d.value.layers = d.base.settings.layers;
            d.composing = true;
        });
        assert!(retained.blocks_retirement());
        assert!(crate::features::workspace::retirement_blocked(guard));
        draft.with_mut(|d| {
            let d = d.as_mut().unwrap();
            d.composing = false;
            d.pending = true;
        });
        assert!(retained.blocks_retirement());
        draft.with_mut(|d| d.as_mut().unwrap().pending = false);
        assert!(!retained.blocks_retirement());
        let original = memory();
        let mut records = retained.records;
        let scope = records.origin_scope();
        records.write().publish(
            MemoryPage {
                records: vec![original],
                more: false,
            },
            false,
            scope,
        );
        let mut editor = records.peek().retained[0].editor;
        editor.write().content = EXACT.to_owned() + " newer";
        assert!(retained.blocks_retirement());
        assert!(crate::features::workspace::retirement_blocked(guard));
        editor.with_mut(|e| {
            e.content = e.base.content.clone();
            e.composing = true;
        });
        assert!(retained.blocks_retirement());
        editor.write().composing = false;
        assert!(!retained.blocks_retirement());
    });
}

#[tokio::test]
async fn real_registered_root_lost_ack_409_then_status_settles_exact_custody_and_keeps_newer_ime_bytes(
) {
    for error_value in [
        ClientError::Offline,
        ClientError::Conflict,
        ClientError::Forbidden,
    ] {
        let t = transport(error_value, false);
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
        let original = draft.peek().as_ref().unwrap().original.clone().unwrap();
        assert!(draft.peek().as_ref().unwrap().pending);
        draft.with_mut(|d| {
            let d = d.as_mut().unwrap();
            d.value.layers = MemoryLayers::OFF;
            d.edited();
            d.composing = true;
        });
        dom.in_scope(ScopeId::APP, || original::check_settings(draft, error));
        pump(&mut dom);
        let d = draft.peek();
        let d = d.as_ref().unwrap();
        assert!(!d.pending && d.flight.is_none());
        assert!(d.receipt.as_ref().unwrap().matches(&original.submitted));
        assert_eq!(d.value.layers, MemoryLayers::OFF);
        assert!(d.composing);
        assert_eq!(d.base.revision, 5);
        assert_eq!(calls(&t), [SUBMIT, STATUS]);
    }
}
#[tokio::test]
async fn confirmed_delete_keeps_native_bytes_and_preexisting_or_newer_correction_custody() {
    for preexisting in [false, true] {
        let t = transport(ClientError::Offline, false);
        let (mut dom, probe) = mount(t.owner().await);
        let owner = RequestOwner::view(probe.borrow().source.clone().unwrap());
        let (mut editor, records, generation, error) = dom.in_scope(ScopeId::APP, || {
            (
                Signal::new(RecordEditor::new(memory())),
                Signal::new(RecordPages::default()),
                Signal::new(0u64),
                Signal::new(None::<String>),
            )
        });
        if preexisting {
            editor.with_mut(|e| {
                e.content = format!("{EXACT} unsaved correction\r");
                e.edited();
            });
        }
        let before = editor.peek().content.clone();
        let e = editor.peek().clone();
        let flight = RecordFlight {
            identity: Default::default(),
            owner,
            request: RecordRequest::Delete {
                chat: 1,
                id: e.base.id.clone(),
                version: e.base.version,
                mutation: "original-pristine-delete".into(),
            },
            edit: e.edit,
        };
        dom.in_scope(ScopeId::APP, || {
            mutate_record(editor, flight, records, generation, error)
        });
        pump(&mut dom);
        dom.in_scope(ScopeId::APP, || {
            original::check_record(editor, records, error)
        });
        pump(&mut dom);
        assert!(editor.peek().flight.is_none());
        assert_eq!(editor.peek().base.lifecycle, MemoryLifecycle::Deleted);
        assert_eq!(editor.peek().content.as_bytes(), before.as_bytes());
        assert_eq!(editor.peek().dirty(), preexisting);
        editor.with_mut(|e| {
            e.content = EXACT.into();
            e.edited();
            e.content = before;
            e.edited();
        });
        assert!(
            editor.peek().dirty(),
            "newer/ABA native edits are never the acknowledged deletion"
        );
        assert_eq!(calls(&t), [SUBMIT, STATUS]);
    }
}

#[tokio::test]
async fn missing_original_status_retries_exact_request_after_changing_models() {
    let t = transport(ClientError::Offline, true);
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
    dom.in_scope(ScopeId::APP, || save_settings(draft, error, owner.clone()));
    pump(&mut dom);
    let mut app = probe.borrow().app.unwrap();
    app.write().runtime.selection_epoch = Default::default();
    assert!(!owner.current());
    let flight = draft.peek().as_ref().unwrap().flight.clone().unwrap();
    dom.in_scope(ScopeId::APP, || original::check_settings(draft, error));
    pump(&mut dom);
    assert!(!draft.peek().as_ref().unwrap().owns(&flight));
    assert!(!draft.peek().as_ref().unwrap().pending);
    assert_eq!(draft.peek().as_ref().unwrap().base.revision, 5);
    assert_eq!(draft.peek().as_ref().unwrap().value.layers.file, true);
    assert!(!draft.peek().as_ref().unwrap().dirty());
    assert_eq!(calls(&t), [SUBMIT, STATUS, SUBMIT]);
}
#[tokio::test]
async fn delayed_status_runtime_auth_project_aba_cannot_settle_or_publish_to_a_new_view() {
    for auth in [false, true] {
        let t = transport(ClientError::Offline, false);
        let (mut dom, probe) = mount(t.owner().await);
        let mut app = probe.borrow().app.unwrap();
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
        let flight = draft.peek().as_ref().unwrap().flight.clone().unwrap();
        let release = t.delay(STATUS);
        dom.in_scope(ScopeId::APP, || original::check_settings(draft, error));
        pump(&mut dom);
        if auth {
            app.write().auth.selection_epoch = Default::default();
            app.write().auth.selection_epoch = Default::default();
        } else {
            app.write().runtime.selection_epoch = Default::default();
            app.write().runtime.selection_epoch = Default::default();
        }
        release.send(()).unwrap();
        pump(&mut dom);
        assert!(draft.peek().as_ref().unwrap().owns(&flight));
        assert!(draft.peek().as_ref().unwrap().pending);
        assert_eq!(draft.peek().as_ref().unwrap().base.revision, 4);
        assert_eq!(calls(&t), [SUBMIT, STATUS]);
    }
}
#[tokio::test]
async fn original_read_after_actual_root_retirement_releases_only_custody_never_effect_authority() {
    let t = transport(ClientError::Offline, false);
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
    dom.in_scope(ScopeId::APP, || save_settings(draft, error, owner.clone()));
    pump(&mut dom);
    let relay = probe.borrow().relay.clone().unwrap();
    dom.in_scope(ScopeId::APP, || relay.retire(&relay.capture()).unwrap());
    assert!(!owner.current());
    dom.in_scope(ScopeId::APP, || original::check_settings(draft, error));
    pump(&mut dom);
    assert!(!draft.peek().as_ref().unwrap().pending);
    assert_eq!(
        draft.peek().as_ref().unwrap().base.revision,
        4,
        "retained result never projects through a retired root"
    );
    dom.in_scope(ScopeId::APP, || save_settings(draft, error, owner));
    pump(&mut dom);
    assert_eq!(calls(&t), [SUBMIT, STATUS]);
}
#[tokio::test]
async fn original_correction_and_delete_status_keep_newer_composition_exact_and_do_not_use_row_absence(
) {
    for deletion in [false, true] {
        let t = transport(ClientError::Conflict, false);
        let (mut dom, probe) = mount(t.owner().await);
        let owner = RequestOwner::view(probe.borrow().source.clone().unwrap());
        let (mut editor, records, generation, error) = dom.in_scope(ScopeId::APP, || {
            (
                Signal::new(RecordEditor::new(memory())),
                Signal::new(RecordPages::default()),
                Signal::new(0u64),
                Signal::new(None::<String>),
            )
        });
        editor.write().content = format!("{EXACT} original correction\r");
        editor.write().edited();
        let e = editor.peek().clone();
        let request = if deletion {
            RecordRequest::Delete {
                chat: 1,
                id: e.base.id.clone(),
                version: e.base.version,
                mutation: "original-delete".into(),
            }
        } else {
            RecordRequest::Correct(UpdateMemoryRequest {
                chat_id: 1,
                id: e.base.id.clone(),
                expected_version: e.base.version,
                title: e.title.clone(),
                folder: e.folder.clone(),
                kind: e.base.kind,
                when: None,
                content: e.content.clone(),
                pinned: e.base.pinned,
                mutation_id: "original-correct".into(),
                provenance: None,
            })
        };
        let flight = RecordFlight {
            identity: Default::default(),
            owner,
            request,
            edit: e.edit,
        };
        dom.in_scope(ScopeId::APP, || {
            mutate_record(editor, flight.clone(), records, generation, error)
        });
        pump(&mut dom);
        assert!(editor.peek().owns(&flight));
        editor.write().content = EXACT.into();
        editor.write().edited();
        editor.write().composing = true;
        dom.in_scope(ScopeId::APP, || {
            original::check_record(editor, records, error)
        });
        pump(&mut dom);
        assert!(editor.peek().flight.is_none());
        assert_eq!(editor.peek().content.as_bytes(), EXACT.as_bytes());
        assert!(editor.peek().composing);
        assert_eq!(editor.peek().base.version, 3);
        assert_eq!(calls(&t), [SUBMIT, STATUS]);
    }
}
