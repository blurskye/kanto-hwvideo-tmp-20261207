//! Exposes bot connector settings, message tests, delivery status and sender permissions.
//! `list_connectors`, `save_connector`, `switch_connector`, `test_connector_message`
//! and `save_connector_sender_grant` use the verified caller and supplied connector runtime.
//! It does not implement platform messaging or connector access rules;
//! `kanto_runtime::integrations::communication` owns those behaviors.
use dioxus::prelude::*;
#[cfg(feature = "server")]
use dioxus::server::axum::Extension;
use kanto_contracts::connectors::*;
#[cfg(feature = "server")]
use kanto_runtime::{
    identity::{caller::AuthenticatedCaller, Principal},
    integrations::communication::{ConnectorRefused, ConnectorRevisionConflict, ConnectorRuntime},
};

#[post("/api/connectors/list", principal: Extension<Principal>, runtime: Extension<ConnectorRuntime>)]
pub async fn list_connectors() -> Result<Vec<ConnectorView>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        runtime.list(&principal).await.map_err(error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("authenticated backend operation")
}
#[post("/api/connectors/save", caller: Extension<AuthenticatedCaller>, runtime: Extension<ConnectorRuntime>)]
pub async fn save_connector(request: SaveConnector) -> Result<ConnectorView, ServerFnError> {
    #[cfg(feature = "server")]
    {
        runtime.save(&caller, request).await.map_err(save_error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("authenticated backend operation")
}
#[post("/api/connectors/switch", caller: Extension<AuthenticatedCaller>, runtime: Extension<ConnectorRuntime>)]
pub async fn switch_connector(
    request: SwitchConnector,
) -> Result<BotConnectorBinding, ServerFnError> {
    #[cfg(feature = "server")]
    {
        runtime.switch(&caller, request).await.map_err(error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("authenticated backend operation")
}
#[post("/api/connectors/lifecycle", caller: Extension<AuthenticatedCaller>, runtime: Extension<ConnectorRuntime>)]
pub async fn connector_lifecycle(request: ConnectorLifecycle) -> Result<(), ServerFnError> {
    #[cfg(feature = "server")]
    {
        runtime.lifecycle(&caller, request).await.map_err(error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("authenticated backend operation")
}
#[post("/api/connectors/check", caller: Extension<AuthenticatedCaller>, runtime: Extension<ConnectorRuntime>)]
pub async fn check_connector(request: ConnectorRevision) -> Result<CredentialCheck, ServerFnError> {
    #[cfg(feature = "server")]
    {
        runtime.check(&caller, request).await.map_err(error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("authenticated backend operation")
}
#[post("/api/connectors/pair/code", caller: Extension<AuthenticatedCaller>, runtime: Extension<ConnectorRuntime>)]
pub async fn issue_connector_pair_code(
    request: ConnectorRevision,
) -> Result<ConnectorPairCode, ServerFnError> {
    #[cfg(feature = "server")]
    {
        runtime
            .issue_pair_code(&caller, request)
            .await
            .map_err(revision_error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("authenticated backend operation")
}

#[post("/api/connectors/pair/candidates", caller: Extension<AuthenticatedCaller>, runtime: Extension<ConnectorRuntime>)]
pub async fn connector_pair_candidates(
    request: ConnectorRevision,
) -> Result<Vec<ConnectorPairCandidate>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        runtime
            .pair_candidates(&caller, request)
            .await
            .map_err(revision_error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("authenticated backend operation")
}

#[post("/api/connectors/test", caller: Extension<AuthenticatedCaller>, runtime: Extension<ConnectorRuntime>)]
pub async fn test_connector_message(
    request: TestConnectorMessage,
) -> Result<DeliveryView, ServerFnError> {
    #[cfg(feature = "server")]
    {
        runtime
            .test_message(&caller, request)
            .await
            .map_err(|failure| {
                if let Some(refusal) = failure.downcast_ref::<ConnectorRefused>() {
                    ServerFnError::ServerError {
                        code: 400,
                        message: refusal.to_string(),
                        details: None,
                    }
                } else {
                    revision_error(failure)
                }
            })
    }
    #[cfg(not(feature = "server"))]
    unreachable!("authenticated backend operation")
}
#[post("/api/connectors/delivery", principal: Extension<Principal>, runtime: Extension<ConnectorRuntime>)]
pub async fn connector_delivery(
    request: ConnectorDeliveryRequest,
) -> Result<Option<DeliveryView>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        runtime
            .inspect_delivery(&principal, request)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("authenticated backend operation")
}
#[post("/api/connectors/activity", principal: Extension<Principal>, runtime: Extension<ConnectorRuntime>)]
pub async fn connector_activity(
    request: ConnectorActivityRequest,
) -> Result<ConnectorActivityPage, ServerFnError> {
    #[cfg(feature = "server")]
    {
        runtime.activity(&principal, request).await.map_err(error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("authenticated backend operation")
}
#[post("/api/connectors/grants/list", principal: Extension<Principal>, runtime: Extension<ConnectorRuntime>, session: Extension<kanto_runtime::integrations::communication::GrantSession>)]
pub async fn connector_sender_grants(
    request: SenderGrantRequest,
) -> Result<SenderGrantPage, ServerFnError> {
    #[cfg(feature = "server")]
    {
        runtime
            .sender_grants(
                &principal,
                &session,
                &request.connection_id,
                request.after.as_deref(),
                request.limit,
            )
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("authenticated backend operation")
}
#[post("/api/connectors/grants/save", principal: Extension<Principal>, runtime: Extension<ConnectorRuntime>, session: Extension<kanto_runtime::integrations::communication::GrantSession>)]
pub async fn save_connector_sender_grant(
    request: SaveSenderGrant,
) -> Result<SenderGrantReceipt, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let (id, revision) = runtime
            .save_sender_grant(
                &principal,
                &session,
                request.connection,
                request.expected_revision,
                request.restrictions,
                request.confirmed,
            )
            .await
            .map_err(|failure| {
                if failure
                    .downcast_ref::<kanto_runtime::policy::GrantRefused>()
                    .is_some()
                {
                    ServerFnError::ServerError {
                        code: 400,
                        message: failure.to_string(),
                        details: None,
                    }
                } else {
                    error(failure)
                }
            })?;
        Ok(SenderGrantReceipt { id, revision })
    }
    #[cfg(not(feature = "server"))]
    unreachable!("authenticated backend operation")
}
#[post("/api/connectors/grants/revoke", principal: Extension<Principal>, runtime: Extension<ConnectorRuntime>, session: Extension<kanto_runtime::integrations::communication::GrantSession>)]
pub async fn revoke_connector_sender_grant(
    request: RevokeSenderGrant,
) -> Result<(), ServerFnError> {
    #[cfg(feature = "server")]
    {
        if !request.confirmed {
            return Err(ServerFnError::new(
                "Connector sender revoke requires explicit consequence confirmation.",
            ));
        }
        runtime
            .revoke_sender_grant(&principal, &session, &request.id, request.expected_revision)
            .await
            .map_err(|failure| {
                if failure.is::<kanto_runtime::policy::SenderGrantRevisionConflict>() {
                    ServerFnError::ServerError {
                        code: 409,
                        message: failure.to_string(),
                        details: None,
                    }
                } else {
                    error(failure)
                }
            })
    }
    #[cfg(not(feature = "server"))]
    unreachable!("authenticated backend operation")
}
#[cfg(feature = "server")]
fn revision_error(failure: anyhow::Error) -> ServerFnError {
    if failure.is::<ConnectorRevisionConflict>() {
        ServerFnError::ServerError {
            code: 409,
            message: failure.to_string(),
            details: None,
        }
    } else {
        error(failure)
    }
}

#[cfg(feature = "server")]
fn error(error: anyhow::Error) -> ServerFnError {
    ServerFnError::new(safe_message(error))
}

#[cfg(feature = "server")]
fn safe_message(error: anyhow::Error) -> String {
    // Domain/adapter diagnostics contain only reviewed static support messages;
    // never include driver/request/source error chains or upstream bodies/URLs.
    let text = error.to_string();
    let reviewed = [
        "Connector",
        "Bot binding",
        "Check the current",
        "Enter ",
        "Choose ",
        "Updates ",
        "Invalid ",
        "Use exact ",
        "Telegram ",
        "Discord ",
        "Slack ",
        "This ",
        "Another ",
        "Original ",
        "Destination/",
        "Message ",
        "Operation ID",
        "At most ",
        "Platform ",
        "External ",
        "Attachment ",
    ];
    if reviewed.iter().any(|prefix| text.starts_with(prefix)) {
        text
    } else {
        "Couldn't complete the connector change. Your edits were kept; check Diagnostics before trying again.".into()
    }
}

#[cfg(feature = "server")]
fn save_error(failure: anyhow::Error) -> ServerFnError {
    if failure.is::<ConnectorRevisionConflict>() {
        return revision_error(failure);
    }
    ServerFnError::ServerError {
        code: 503,
        message: "Couldn't confirm the connector save.".into(),
        details: None,
    }
}
