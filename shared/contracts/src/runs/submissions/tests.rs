use super::*;

const PROMPT: &str = " 雪 e\u{301}\r\n👩‍💻│\r\n\n";

fn request() -> SubmitComposerRun {
    SubmitComposerRun {
        reference: ComposerSubmissionReference {
            runtime_id: "a".repeat(32),
            nonce: "original-submission-106".into(),
        },
        intent: serde_json::from_value(
            serde_json::json!({"prompt": PROMPT, "access_scope":"read_only"}),
        )
        .unwrap(),
        composer_draft: Some(ComposerDraft {
            chat_id: 0,
            revision: 7,
            text: PROMPT.into(),
        }),
    }
}

#[test]
fn original_submission_roundtrip_keeps_exact_text_and_rejects_authority() {
    let original = request();
    let wire = serde_json::to_string(&original).unwrap();
    let decoded: SubmitComposerRun = serde_json::from_str(&wire).unwrap();
    assert_eq!(decoded, original);
    assert_eq!(decoded.intent.prompt.as_bytes(), PROMPT.as_bytes());
    assert_eq!(
        decoded.composer_draft.as_ref().unwrap().text.as_bytes(),
        PROMPT.as_bytes()
    );
    assert!(!format!("{original:?}").contains('雪'));
    let base = serde_json::to_value(&original).unwrap();
    for field in [
        "principal",
        "session",
        "execution_principal",
        "configuration",
        "instructions",
        "limits",
        "credentials",
    ] {
        let mut forged = base.clone();
        forged[field] = serde_json::json!(null);
        assert!(
            serde_json::from_value::<SubmitComposerRun>(forged).is_err(),
            "{field}"
        );
    }
    for field in [
        "execution_principal",
        "configuration",
        "instructions",
        "limits",
        "credential",
    ] {
        let mut forged = base.clone();
        forged["intent"][field] = serde_json::json!(null);
        assert!(
            serde_json::from_value::<SubmitComposerRun>(forged).is_err(),
            "nested {field}"
        );
    }
}

#[test]
fn nonce_is_an_exact_bounded_expectation_not_an_authority_field() {
    let valid = request().reference;
    assert!(valid.is_valid());
    for nonce in [
        "short".to_owned(),
        "x".repeat(129),
        "contains blank nonce".into(),
        "雪".repeat(16),
        "control\nnonce-106".into(),
    ] {
        assert!(!ComposerSubmissionReference {
            nonce,
            ..valid.clone()
        }
        .is_valid());
    }
    let mut wire = serde_json::to_value(valid).unwrap();
    wire["principal_id"] = serde_json::json!("owner");
    assert!(serde_json::from_value::<ComposerSubmissionReference>(wire).is_err());
}

#[test]
fn not_observed_is_not_a_rejection_or_an_execution_success() {
    let absent = ComposerSubmissionStatus::NotObserved;
    let wire = serde_json::to_value(&absent).unwrap();
    assert_eq!(wire, serde_json::json!({"status":"not_observed"}));
    assert_eq!(
        serde_json::from_value::<ComposerSubmissionStatus>(wire).unwrap(),
        absent
    );
    assert!(serde_json::from_value::<ComposerSubmissionStatus>(
        serde_json::json!({"status":"rejected"})
    )
    .is_err());
    for (startup, name) in [
        (ComposerStartup::BoundaryReturned, "boundary_returned"),
        (ComposerStartup::BoundaryFailed, "boundary_failed"),
        (
            ComposerStartup::NotAttemptedForObservedAcceptance,
            "not_attempted_for_observed_acceptance",
        ),
    ] {
        let wire = serde_json::json!(name);
        assert_eq!(serde_json::to_value(startup).unwrap(), wire);
        assert_eq!(
            serde_json::from_value::<ComposerStartup>(wire).unwrap(),
            startup
        );
    }
}
