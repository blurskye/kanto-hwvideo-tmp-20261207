use super::*;
use crate::in_process::{InProcessBody, InProcessConnection};
use std::sync::{Arc, Mutex};
fn submitted() -> SubmitMemoryOperation {
    let intent = MemoryOperationIntent::Settings(SaveMemorySettings {
        operation_id: "original-save".into(),
        value: kanto_contracts::memory::MemorySettingsSnapshot {
            revision: 4,
            settings: Default::default(),
        },
    });
    SubmitMemoryOperation {
        reference: reference("a".repeat(32), &intent).unwrap(),
        intent,
    }
}
#[tokio::test]
async fn lost_ack_uses_only_status_and_missing_remains_unknown() {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let seen = calls.clone();
    let connection = InProcessConnection::from_dispatch(move |path, body, _| {
        seen.lock().unwrap().push(path.to_owned());
        let result = match path {
            SUBMIT => Err(ClientError::Offline),
            STATUS => {
                assert!(body.get("intent").is_none());
                assert!(body.get("principal").is_none());
                let r: MemoryOperationReference =
                    serde_json::from_value(body["reference"].clone()).unwrap();
                Ok(InProcessBody::from_bytes(
                    serde_json::to_vec(&MemoryOperationStatus {
                        reference: r,
                        expected_revision: None,
                        outcome: MemoryOperationOutcome::NotObserved,
                    })
                    .unwrap(),
                ))
            }
            _ => panic!("no fallback/replay"),
        };
        Box::pin(async move { result })
    });
    let submitted = submitted();
    assert!(matches!(
        connection.submit_memory_operation(submitted.clone()).await,
        Err(ClientError::Offline)
    ));
    let status = connection
        .memory_operation_status(submitted.reference)
        .await
        .unwrap();
    assert!(!status.definitive());
    assert_eq!(*calls.lock().unwrap(), [SUBMIT, STATUS]);
}
#[tokio::test]
async fn foreign_original_status_and_corrupt_request_fingerprint_are_rejected_without_replay() {
    let connection = InProcessConnection::from_dispatch(|path, body, _| {
        assert_eq!(path, STATUS);
        let mut r: MemoryOperationReference =
            serde_json::from_value(body["reference"].clone()).unwrap();
        r.operation_id = "other".into();
        let bytes = serde_json::to_vec(&MemoryOperationStatus {
            reference: r,
            expected_revision: None,
            outcome: MemoryOperationOutcome::Unknown,
        })
        .unwrap();
        Box::pin(async move { Ok(InProcessBody::from_bytes(bytes)) })
    });
    let mut submitted = submitted();
    assert!(matches!(
        connection
            .memory_operation_status(submitted.reference.clone())
            .await,
        Err(ClientError::InvalidResponse)
    ));
    submitted.reference.fingerprint = "c".repeat(64);
    assert!(matches!(
        connection.submit_memory_operation(submitted).await,
        Err(ClientError::InvalidRequest)
    ));
}
