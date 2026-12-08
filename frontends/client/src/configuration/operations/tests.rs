//! Actual typed ServiceConnection requests, without old-route fallback/retry.
use super::*;
use crate::in_process::{InProcessBody, InProcessConnection};
use std::{cell::RefCell, rc::Rc};
fn submitted() -> SubmitConfigurationOperation {
    let configuration = Configuration {
        revision: 7,
        machine_name: Some("Original".into()),
        preferences: kanto_contracts::configuration::AppPreferences {
            prompts: {
                let mut prompts = kanto_contracts::prompts::PromptSettings::default();
                prompts.set_personal_text(
                    kanto_contracts::configuration::SISYPHUS_AGENT_ID,
                    " 日本 👩‍💻 e\u{301}\r\n\r▎\n".into(),
                );
                prompts
            },
            chat_budget: None,
            ..Default::default()
        },
        ..Default::default()
    };
    SubmitConfigurationOperation {
        reference: reference("a".repeat(32), "b".repeat(64), &configuration).unwrap(),
        configuration,
    }
}
fn accepted(submitted: &SubmitConfigurationOperation) -> ConfigurationOperationStatus {
    let mut configuration = submitted.configuration.clone();
    configuration.revision += 1;
    ConfigurationOperationStatus::Accepted(ConfigurationOperationReceipt {
        reference: submitted.reference.clone(),
        expected_revision: submitted.configuration.revision,
        configuration,
    })
}
#[tokio::test]
async fn lost_ack_read_reconciles_actual_transport_with_exact_intent_and_one_submit_write() {
    let original = submitted();
    let row = Rc::new(RefCell::new(None::<ConfigurationOperationStatus>));
    let calls = Rc::new(RefCell::new(Vec::new()));
    let writes = Rc::new(RefCell::new(0));
    let expected = original.clone();
    let stored = row.clone();
    let trace = calls.clone();
    let effects = writes.clone();
    let endpoint = InProcessConnection::from_dispatch(move |path, body, streaming| {
        assert!(!streaming);
        trace.borrow_mut().push(path.to_owned());
        let result = match path {
            SUBMIT => {
                let request: SubmitConfigurationOperation =
                    serde_json::from_value(body["submitted"].clone()).unwrap();
                assert!(request == expected);
                assert!(body.get("principal").is_none());
                *effects.borrow_mut() += 1;
                *stored.borrow_mut() = Some(accepted(&request));
                Err(ClientError::Offline)
            }
            STATUS => {
                let reference: ConfigurationOperationReference =
                    serde_json::from_value(body["reference"].clone()).unwrap();
                assert_eq!(reference, expected.reference);
                Ok(InProcessBody::from_bytes(
                    serde_json::to_vec(stored.borrow().as_ref().unwrap()).unwrap(),
                ))
            }
            _ => panic!("old-route fallback or unexpected request: {path}"),
        };
        Box::pin(async move { result })
    });
    assert!(endpoint
        .submit_configuration_operation(original.clone())
        .await
        .is_err());
    let status = endpoint
        .configuration_operation_status(original.reference.clone())
        .await
        .unwrap();
    assert!(status.matches(&original));
    assert_eq!(*writes.borrow(), 1);
    assert_eq!(&*calls.borrow(), &[SUBMIT, STATUS]);
    assert!(original.configuration.preferences.chat_budget.is_none());
}
#[tokio::test]
async fn wrong_reference_receipt_mutated_text_unknown_fields_and_missing_route_never_fallback() {
    let original = submitted();
    for mode in ["nonce", "text", "extra", "unsupported"] {
        let expected = original.clone();
        let calls = Rc::new(RefCell::new(Vec::new()));
        let trace = calls.clone();
        let endpoint = InProcessConnection::from_dispatch(move |path, _, _| {
            trace.borrow_mut().push(path.to_owned());
            assert_eq!(path, SUBMIT);
            let mut status = accepted(&expected);
            if let ConfigurationOperationStatus::Accepted(receipt) = &mut status {
                match mode {
                    "nonce" => receipt.reference.nonce = "c".repeat(64),
                    "text" => receipt.configuration.set_primary_agent_prompt_text({
                        let mut text = receipt.configuration.primary_agent_prompt_text().to_owned();
                        text.push('\n');
                        text
                    }),
                    _ => {}
                }
            }
            let mut wire = serde_json::to_value(status).unwrap();
            if mode == "extra" {
                wire["Accepted"]["grant"] = true.into();
            }
            let result = if mode == "unsupported" {
                Err(ClientError::Rejected(404))
            } else {
                Ok(InProcessBody::from_bytes(
                    serde_json::to_vec(&wire).unwrap(),
                ))
            };
            Box::pin(async move { result })
        });
        let result = endpoint
            .submit_configuration_operation(original.clone())
            .await;
        assert!(matches!(
            result,
            Err(ClientError::InvalidResponse | ClientError::Incompatible)
        ));
        assert_eq!(&*calls.borrow(), &[SUBMIT]);
    }
}
#[tokio::test]
async fn different_intent_under_same_fingerprint_fails_before_transport_and_not_observed_stays_unknown(
) {
    let original = submitted();
    let expected = original.reference.clone();
    let calls = Rc::new(RefCell::new(Vec::new()));
    let trace = calls.clone();
    let endpoint = InProcessConnection::from_dispatch(move |path, _, _| {
        trace.borrow_mut().push(path.to_owned());
        assert_eq!(path, STATUS);
        let body = serde_json::to_vec(&ConfigurationOperationStatus::NotObserved {
            reference: expected.clone(),
        })
        .unwrap();
        Box::pin(async move { Ok(InProcessBody::from_bytes(body)) })
    });
    let mut changed = original.clone();
    changed.configuration.set_primary_agent_prompt_text({
        let mut text = changed.configuration.primary_agent_prompt_text().to_owned();
        text.push('\r');
        text
    });
    assert!(matches!(
        endpoint.submit_configuration_operation(changed).await,
        Err(ClientError::InvalidRequest)
    ));
    assert!(calls.borrow().is_empty());
    assert!(matches!(
        endpoint
            .configuration_operation_status(original.reference)
            .await
            .unwrap(),
        ConfigurationOperationStatus::NotObserved { .. }
    ));
    assert_eq!(&*calls.borrow(), &[STATUS]);
}
