//! Connectors on the selected machine. A save may carry new credentials;
//! only the safe saved definition ever comes back.

use crate::api::*;
use crate::machines::{self, describe};
use kanto_client::{connection::ClientError, connectors::ConnectorConnection, machines_client};
use kanto_contracts::connectors::*;
use kanto_frontend_shared::presentation::connectors::status_label;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use sha2::{Digest, Sha256};

fn parse<T: DeserializeOwned>(request: &str) -> Result<T, String> {
    serde_json::from_str(request).map_err(|_| describe(ClientError::InvalidRequest))
}

fn safe_json(value: &impl Serialize) -> Result<String, String> {
    serde_json::to_string(value).map_err(|_| describe(ClientError::InvalidResponse))
}

fn key(prefix: &str, value: &impl Serialize) -> Result<String, String> {
    let bytes = serde_json::to_vec(value).map_err(|_| describe(ClientError::InvalidRequest))?;
    use std::fmt::Write as _;
    let mut key = format!("{prefix}_");
    for byte in Sha256::digest(bytes) {
        write!(&mut key, "{byte:02x}").expect("writing to a String cannot fail");
    }
    Ok(key)
}

fn action_error(error: ClientError) -> String {
    match error {
        // Existing connector endpoint messages can contain internal details.
        ClientError::Refused { .. } => describe(ClientError::InvalidRequest),
        other => describe(other),
    }
}

pub(crate) async fn save(
    machine_id: String,
    request: String,
) -> Result<PhoneConnectorDetail, String> {
    let request = parse(&request).map_err(|_| "connector_refused".to_owned())?;
    let connection = machines::connection(&machine_id)?;
    save_on(&connection, request).await
}

async fn save_on(
    connection: &impl ConnectorConnection,
    request: SaveConnector,
) -> Result<PhoneConnectorDetail, String> {
    let draft = request.draft.clone();
    let view = connection
        .save_connector(request)
        .await
        .map_err(|error| match error {
            ClientError::Conflict => "connector_conflict".into(),
            ClientError::InvalidRequest | ClientError::Refused { status: 400, .. } => {
                "connector_refused".into()
            }
            other => action_error(other),
        })?;
    if view.definition.draft != draft || view.binding.bot_id != draft.bot_id {
        return Err(describe(ClientError::InvalidResponse));
    }
    detail_view(view)
}

fn detail_view(view: ConnectorView) -> Result<PhoneConnectorDetail, String> {
    Ok(PhoneConnectorDetail {
        id: view.definition.id,
        revision: view.definition.revision,
        draft: safe_json(&view.definition.draft)?,
        bot_id: view.definition.draft.bot_id,
        active_connection_id: view.binding.connection_id,
        binding_revision: view.binding.revision,
        credential_configured: view.credential_configured,
        platform_identity: view.platform_identity,
        last_activity_at: view.last_activity_at,
        status: status_label(view.status).to_owned(),
        explanation: view.explanation,
    })
}

pub(crate) async fn detail(
    machine_id: String,
    connection_id: String,
) -> Result<PhoneConnectorDetail, String> {
    let connection = machines::connection(&machine_id)?;
    let view = selected(&connection, &connection_id)
        .await?
        .ok_or_else(|| "connector_removed".to_owned())?;
    detail_view(view)
}

async fn selected(
    connection: &impl ConnectorConnection,
    id: &str,
) -> Result<Option<ConnectorView>, String> {
    Ok(connection
        .connectors()
        .await
        .map_err(describe)?
        .into_iter()
        .find(|view| view.definition.id == id))
}

pub(crate) async fn test_message(
    machine_id: String,
    request: PhoneConnectorTest,
) -> Result<PhoneConnectorDelivery, String> {
    let connection = machines::connection(&machine_id)?;
    let principal = machines_client::paired_principal(&machine_id).map_err(describe)?;
    test_on(&connection, &principal, request).await
}

async fn test_on(
    connection: &impl ConnectorConnection,
    principal: &str,
    request: PhoneConnectorTest,
) -> Result<PhoneConnectorDelivery, String> {
    let expected = key("send", &(principal, &request.operation_id))?;
    let view = connection
        .test_connector_message(TestConnectorMessage {
            operation_id: request.operation_id,
            connection: ConnectorRevision {
                id: request.connection_id,
                expected_revision: request.expected_revision,
            },
            expected_binding_revision: request.expected_binding_revision,
            destination: ExternalDestination {
                source_id: request.destination.source_id,
                conversation_id: request.destination.conversation_id,
                thread_id: request.destination.thread_id,
                direct: request.destination.direct,
            },
            text: request.text,
        })
        .await
        .map_err(action_error)?;
    if view.id != expected {
        return Err(describe(ClientError::InvalidResponse));
    }
    Ok(PhoneConnectorDelivery {
        id: view.id,
        state: match view.state {
            DeliveryState::Pending => PhoneDeliveryState::Pending,
            DeliveryState::Claimed => PhoneDeliveryState::Claimed,
            DeliveryState::Sent => PhoneDeliveryState::Sent,
            DeliveryState::Rejected => PhoneDeliveryState::Rejected,
            DeliveryState::Unknown => PhoneDeliveryState::Unknown,
            DeliveryState::Blocked => PhoneDeliveryState::Blocked,
        },
        explanation: view.explanation,
    })
}

pub(crate) async fn activity(
    machine_id: String,
    id: String,
    after: i64,
    limit: u16,
) -> Result<PhoneConnectorActivityPage, String> {
    let connection = machines::connection(&machine_id)?;
    activity_on(&connection, id, after, limit).await
}

async fn activity_on(
    connection: &impl ConnectorConnection,
    id: String,
    after: i64,
    limit: u16,
) -> Result<PhoneConnectorActivityPage, String> {
    let page = connection
        .connector_activity(ConnectorActivityRequest { id, after, limit })
        .await
        .map_err(describe)?;
    Ok(PhoneConnectorActivityPage {
        items: page
            .items
            .into_iter()
            .map(|item| PhoneConnectorActivity {
                sequence: item.sequence,
                connection_id: item.connection_id,
                kind: item.kind,
                at: item.at,
                explanation: item.explanation,
                work_id: item.work_id,
            })
            .collect(),
        next: page.next,
        has_more: page.has_more,
    })
}

fn grant_key(connection_id: &str, restrictions: &ConnectorRestrictions) -> Result<String, String> {
    key(
        "grant",
        &(
            connection_id,
            &restrictions.destination,
            &restrictions.sender_id,
        ),
    )
}

pub(crate) async fn grants(
    machine_id: String,
    connection_id: String,
    after: Option<String>,
    limit: u16,
) -> Result<PhoneSenderGrantPage, String> {
    let connection = machines::connection(&machine_id)?;
    let page = connection
        .sender_grants(SenderGrantRequest {
            connection_id: connection_id.clone(),
            after,
            limit,
        })
        .await
        .map_err(describe)?;
    let items = page
        .items
        .into_iter()
        .map(|item| {
            if item.id != grant_key(&connection_id, &item.restrictions)? {
                return Err(describe(ClientError::InvalidResponse));
            }
            Ok(PhoneSenderGrant {
                id: item.id,
                revision: item.revision,
                enabled: item.enabled,
                restrictions: safe_json(&item.restrictions)?,
                requires_reconfirmation: item.requires_reconfirmation,
                explanation: item.explanation,
            })
        })
        .collect::<Result<_, String>>()?;
    Ok(PhoneSenderGrantPage {
        items,
        next_after: page.next_after,
        has_more: page.has_more,
    })
}

pub(crate) async fn save_grant(
    machine_id: String,
    request: String,
) -> Result<PhoneSenderGrantReceipt, String> {
    let request: SaveSenderGrant = parse(&request)?;
    let expected = grant_key(&request.connection.id, &request.restrictions)?;
    let connection = machines::connection(&machine_id)?;
    let receipt = connection
        .save_sender_grant(request)
        .await
        .map_err(action_error)?;
    if receipt.id != expected {
        return Err(describe(ClientError::InvalidResponse));
    }
    Ok(PhoneSenderGrantReceipt {
        id: receipt.id,
        revision: receipt.revision,
    })
}

pub(crate) async fn revoke_grant(
    machine_id: String,
    id: String,
    expected_revision: i64,
    confirmed: bool,
) -> Result<(), String> {
    let connection = machines::connection(&machine_id)?;
    connection
        .revoke_sender_grant(RevokeSenderGrant {
            id,
            expected_revision,
            confirmed,
        })
        .await
        .map_err(action_error)
}

/// The configured connectors, leaving out the ones that were removed.
pub(crate) async fn list(machine_id: String) -> Result<Vec<ConnectorRow>, String> {
    let connection = machines::connection(&machine_id)?;
    let views = connection.connectors().await.map_err(describe)?;
    Ok(views
        .into_iter()
        .filter(|view| view.status != ConnectorStatus::Retired)
        .map(|view| ConnectorRow {
            id: view.definition.id,
            label: view.definition.draft.label,
            service: view.definition.draft.service.label().to_owned(),
            status: status_label(view.status).to_owned(),
            explanation: view.explanation,
        })
        .collect())
}

pub(crate) async fn check(machine_id: String, request: String) -> Result<String, String> {
    let request: ConnectorRevision = parse(&request)?;
    let check = machines::connection(&machine_id)?
        .check_connector(request)
        .await
        .map_err(action_error)?;
    Ok(check.identity)
}

pub(crate) async fn activate(machine_id: String, request: String) -> Result<(), String> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Activation {
        Reconnect(ConnectorRevision),
        Switch(SwitchConnector),
    }

    let request: Activation = parse(&request)?;
    let connection = machines::connection(&machine_id)?;
    match request {
        Activation::Reconnect(request) => connection
            .connector_lifecycle(ConnectorLifecycle {
                id: request.id,
                expected_revision: request.expected_revision,
                action: LifecycleAction::Reconnect,
            })
            .await
            .map_err(action_error),
        Activation::Switch(request) => {
            let (Some(id), Some(expected_revision), Some(previous)) = (
                request.connection_id.as_ref(),
                request.expected_connection_revision,
                request.expected_connection_id.as_ref(),
            ) else {
                return Err(describe(ClientError::InvalidRequest));
            };
            if id == previous {
                return Err(describe(ClientError::InvalidRequest));
            }
            connection
                .check_connector(ConnectorRevision {
                    id: id.clone(),
                    expected_revision,
                })
                .await
                .map_err(action_error)?;
            connection
                .switch_connector(request)
                .await
                .map(|_| ())
                .map_err(action_error)
        }
    }
}

pub(crate) async fn pair_code(
    machine_id: String,
    id: String,
    expected_revision: i64,
) -> Result<ConnectorPairCodeView, String> {
    let code = machines::connection(&machine_id)?
        .issue_connector_pair_code(ConnectorRevision {
            id,
            expected_revision,
        })
        .await
        .map_err(action_error)?;
    Ok(ConnectorPairCodeView {
        code: code.code,
        expires_at: code.expires_at,
    })
}

pub(crate) async fn pair_candidates(
    machine_id: String,
    id: String,
    expected_revision: i64,
) -> Result<Vec<PhoneConnectorPairCandidate>, String> {
    pair_candidates_on(
        &machines::connection(&machine_id)?,
        ConnectorRevision {
            id,
            expected_revision,
        },
    )
    .await
}

async fn pair_candidates_on(
    connection: &impl ConnectorConnection,
    request: ConnectorRevision,
) -> Result<Vec<PhoneConnectorPairCandidate>, String> {
    Ok(connection
        .connector_pair_candidates(request)
        .await
        .map_err(action_error)?
        .into_iter()
        .map(|row| PhoneConnectorPairCandidate {
            sender_id: row.sender_id,
            destination: PhoneConnectorDestination {
                source_id: row.destination.source_id,
                conversation_id: row.destination.conversation_id,
                thread_id: row.destination.thread_id,
                direct: row.destination.direct,
            },
        })
        .collect())
}

pub(crate) async fn remove(
    machine_id: String,
    id: String,
    expected_revision: i64,
) -> Result<(), String> {
    machines::connection(&machine_id)?
        .connector_lifecycle(ConnectorLifecycle {
            id,
            expected_revision,
            action: LifecycleAction::Remove,
        })
        .await
        .map_err(action_error)
}

/// Reconnects a connector that gave up. Its revision is read first; an edit made
/// meanwhile makes the machine refuse, and the refusal is what the row shows.
pub(crate) async fn reconnect(machine_id: String, connection_id: String) -> Result<(), String> {
    let connection = machines::connection(&machine_id)?;
    let view = selected(&connection, &connection_id)
        .await?
        .ok_or_else(|| "That connector no longer exists.".to_owned())?;
    connection
        .connector_lifecycle(ConnectorLifecycle {
            id: connection_id,
            expected_revision: view.definition.revision,
            action: LifecycleAction::Reconnect,
        })
        .await
        .map_err(describe)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_client::in_process::{InProcessBody, InProcessConnection};
    use serde_json::json;

    #[tokio::test]
    async fn connectors_keep_the_saved_target_for_edits_tests_and_activity() {
        let connection = InProcessConnection::from_dispatch(|path, body, _| {
            let request = &body["request"];
            let result = match path {
                "/api/connectors/save" => {
                    assert_eq!(request["id"], "saved");
                    assert_eq!(request["expected_revision"], 7);
                    assert!(request["replacement"].is_null());
                    assert_eq!(request["draft"]["access"]["sender_ids"], json!(["sender"]));
                    assert_eq!(request["draft"]["access"]["actions"], json!(["send_text"]));
                    json!({
                        "definition":{"id":"saved","revision":8,"draft":request["draft"]},
                        "status":"saved","binding":{"bot_id":"bot","revision":4,"connection_id":"saved"},
                        "credential_configured":true,"explanation":""
                    })
                }
                "/api/connectors/test" => {
                    assert_eq!(
                        request["connection"],
                        json!({"id":"saved","expected_revision":8})
                    );
                    assert_eq!(request["expected_binding_revision"], 4);
                    assert_eq!(request["destination"]["conversation_id"], "room");
                    json!({"id":"send_5ef81d5ceaccb25af139571ce68aa77e187bcd9fd37ce0aa5be48e6e9d9e8f53","state":"pending","explanation":""})
                }
                "/api/connectors/activity" => {
                    assert_eq!(request, &json!({"id":"saved","after":19,"limit":10}));
                    json!({"items":[{"sequence":20,"connection_id":"saved","kind":"delivery","at":1,"explanation":""}],"next":20,"has_more":true})
                }
                _ => panic!("unexpected route: {path}"),
            };
            Box::pin(async move { Ok(InProcessBody::from_bytes(result.to_string().into_bytes())) })
        });
        let draft = ConnectorDraft {
            service: ConnectorService::Discord,
            label: "Renamed".into(),
            bot_id: "bot".into(),
            access: ConnectorAccess {
                destinations: vec![ExternalDestination {
                    source_id: "guild".into(),
                    conversation_id: "room".into(),
                    thread_id: None,
                    direct: false,
                }],
                sender_ids: vec!["sender".into()],
                actions: vec![ConnectorAction::SendText],
                ..Default::default()
            },
        };
        let saved = save_on(
            &connection,
            SaveConnector {
                operation_id: "edit".into(),
                id: Some("saved".into()),
                expected_revision: Some(7),
                draft: draft.clone(),
                replacement: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(parse::<ConnectorDraft>(&saved.draft).unwrap(), draft);
        let delivery = test_on(
            &connection,
            "user",
            PhoneConnectorTest {
                operation_id: "explicit-test".into(),
                connection_id: saved.id.clone(),
                expected_revision: saved.revision,
                expected_binding_revision: saved.binding_revision,
                destination: PhoneConnectorDestination {
                    source_id: "guild".into(),
                    conversation_id: "room".into(),
                    thread_id: None,
                    direct: false,
                },
                text: "Test".into(),
            },
        )
        .await
        .unwrap();
        assert_eq!(delivery.state, PhoneDeliveryState::Pending);
        assert!(
            activity_on(&connection, saved.id, 19, 10)
                .await
                .unwrap()
                .has_more
        );
    }

    #[tokio::test]
    async fn pair_candidates_keep_the_exact_sender_and_chat() {
        let connection = InProcessConnection::from_dispatch(|path, body, _| {
            assert_eq!(path, "/api/connectors/pair/candidates");
            assert_eq!(body["request"], json!({"id":"saved","expected_revision":3}));
            let result = json!([{"sender_id":"812","destination":{
                "source_id":"812","conversation_id":"812","thread_id":null,"direct":true}}]);
            Box::pin(async move { Ok(InProcessBody::from_bytes(result.to_string().into_bytes())) })
        });
        let rows = pair_candidates_on(
            &connection,
            ConnectorRevision {
                id: "saved".into(),
                expected_revision: 3,
            },
        )
        .await
        .unwrap();
        assert_eq!(
            rows,
            vec![PhoneConnectorPairCandidate {
                sender_id: "812".into(),
                destination: PhoneConnectorDestination {
                    source_id: "812".into(),
                    conversation_id: "812".into(),
                    thread_id: None,
                    direct: true,
                },
            }]
        );
    }
}
