use super::*;
fn request() -> SubmitMemoryOperation {
    let intent = MemoryOperationIntent::Settings(SaveMemorySettings {
        operation_id: "original".into(),
        value: MemorySettingsSnapshot {
            revision: 4,
            settings: Default::default(),
        },
    });
    SubmitMemoryOperation {
        reference: MemoryOperationReference {
            runtime_id: "a".repeat(32),
            operation_id: "original".into(),
            fingerprint: "b".repeat(64),
        },
        intent,
    }
}
#[test]
fn exact_receipt_requires_reference_revision_and_result_not_equal_metadata() {
    let submitted = request();
    let MemoryOperationIntent::Settings(r) = &submitted.intent else {
        panic!("settings");
    };
    let mut value = r.value.clone();
    value.revision += 1;
    let status = MemoryOperationStatus {
        reference: submitted.reference.clone(),
        expected_revision: Some(4),
        outcome: MemoryOperationOutcome::ConfirmedSettings(value.clone()),
    };
    assert!(status.matches(&submitted));
    let mut wrong = status.clone();
    wrong.reference.operation_id = "other".into();
    assert!(!wrong.matches(&submitted));
    wrong = status.clone();
    wrong.expected_revision = Some(3);
    let mut wrong_value = value.clone();
    wrong_value.revision = 4;
    wrong.outcome = MemoryOperationOutcome::ConfirmedSettings(wrong_value);
    assert!(wrong.valid_for(&submitted.reference));
    assert!(!wrong.matches(&submitted));
    wrong = status.clone();
    value.settings.layers = MemoryLayers::LEARNER;
    wrong.outcome = MemoryOperationOutcome::ConfirmedSettings(value);
    assert!(!wrong.matches(&submitted));
    let unknown = MemoryOperationStatus {
        reference: submitted.reference.clone(),
        expected_revision: None,
        outcome: MemoryOperationOutcome::NotObserved,
    };
    assert!(unknown.matches(&submitted));
    assert!(!unknown.definitive());
}
#[test]
fn public_original_wire_rejects_asserted_principal_grants_and_protected_caller() {
    let submitted = request();
    for key in ["principal", "grants", "session", "caller"] {
        let mut json = serde_json::to_value(&submitted).unwrap();
        json[key] = "fabricated".into();
        assert!(serde_json::from_value::<SubmitMemoryOperation>(json).is_err());
        let mut json = serde_json::to_value(&submitted.reference).unwrap();
        json[key] = "fabricated".into();
        assert!(serde_json::from_value::<MemoryOperationReference>(json).is_err());
    }
    let mut request = serde_json::to_value(UpdateMemoryRequest {
        chat_id: 7,
        id: "record".into(),
        expected_version: 1,
        title: "原".into(),
        folder: "personal/health".into(),
        kind: MemoryKind::Decision,
        when: None,
        content: " 日本 e\u{301}\r\n\r▎\n".into(),
        pinned: true,
        mutation_id: "original-correct".into(),
        provenance: None,
    })
    .unwrap();
    request["execution_principal"] = "owner".into();
    assert!(serde_json::from_value::<UpdateMemoryRequest>(request).is_err());
}
#[test]
fn memory_receipts_confirm_the_exact_intent() {
    let intent = MemoryOperationIntent::Delete(DeleteMemory {
        chat_id: 7,
        id: "record".into(),
        expected_version: 3,
        mutation_id: "original-delete".into(),
        confirmed: true,
    });
    let submitted = SubmitMemoryOperation {
        reference: MemoryOperationReference {
            runtime_id: "a".repeat(32),
            operation_id: "original-delete".into(),
            fingerprint: "b".repeat(64),
        },
        intent,
    };
    let memory = StoredMemory {
        id: "record".into(),
        version: 4,
        scope: MemoryScope::Session,
        scope_id: 7,
        owner_id: String::new(),
        title: "原".into(),
        folder: "personal/health".into(),
        kind: MemoryKind::Decision,
        when: None,
        content: String::new(),
        pinned: false,
        lifecycle: MemoryLifecycle::Deleted,
        provenance: "user".into(),
        sources: vec![],
        desired_embedding_space: None,
        updated_at: "now".into(),
    };
    let mut status = MemoryOperationStatus {
        reference: submitted.reference.clone(),
        expected_revision: Some(3),
        outcome: MemoryOperationOutcome::ConfirmedMemory(memory.clone()),
    };
    assert!(status.matches(&submitted));
    let mut newer = memory.clone();
    newer.version = 5;
    status.outcome = MemoryOperationOutcome::ConfirmedMemory(newer);
    assert!(!status.matches(&submitted));
    let mut invalid = memory.clone();
    invalid.content = "not deleted".into();
    status.outcome = MemoryOperationOutcome::ConfirmedMemory(invalid);
    assert!(!status.matches(&submitted));

    let mut remembered = StoredMemory {
        version: 1,
        content: "Remember this".into(),
        lifecycle: MemoryLifecycle::Active,
        ..memory
    };
    let submitted = SubmitMemoryOperation {
        reference: MemoryOperationReference {
            operation_id: "original-remember".into(),
            ..submitted.reference
        },
        intent: MemoryOperationIntent::Remember(RememberMemoryRequest {
            chat_id: 7,
            title: remembered.title.clone(),
            folder: remembered.folder.clone(),
            kind: remembered.kind,
            when: remembered.when.clone(),
            content: remembered.content.clone(),
            pinned: remembered.pinned,
            scope: Some(MemoryScope::Session),
            mutation_id: "original-remember".into(),
            call_id: None,
            provenance: None,
        }),
    };
    status.reference = submitted.reference.clone();
    status.expected_revision = Some(0);
    status.outcome = MemoryOperationOutcome::ConfirmedMemory(remembered.clone());
    assert!(status.matches(&submitted));
    remembered.scope_id = 8;
    status.outcome = MemoryOperationOutcome::ConfirmedMemory(remembered.clone());
    assert!(!status.matches(&submitted));
    remembered.scope_id = 7;
    remembered.scope = MemoryScope::User;
    status.outcome = MemoryOperationOutcome::ConfirmedMemory(remembered);
    assert!(!status.matches(&submitted));
}
