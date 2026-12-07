//! Exposes the list of things that need the owner, and marking one seen.
//! `attention_list` gathers the connector and secret views only this layer can
//! reach and hands them to the runtime feed; `dismiss_attention` records a seen mark.
//! It does not decide what needs attention or answer anything;
//! `kanto_runtime::attention` owns the rows and each domain owns its own action.
#[cfg(feature = "server")]
use crate::resources::RuntimeResources;
use dioxus::prelude::*;
#[cfg(feature = "server")]
use dioxus::{logger::tracing, server::axum::Extension};
use kanto_contracts::attention::*;
#[cfg(feature = "server")]
use kanto_runtime::{
    identity::{caller::AuthenticatedCaller, Principal},
    integrations::communication::ConnectorRuntime,
};

#[post("/api/attention/list", principal: Extension<Principal>, connectors: Option<Extension<ConnectorRuntime>>)]
pub async fn attention_list(
    after: Option<AttentionCursor>,
) -> Result<AttentionPage, ServerFnError> {
    #[cfg(feature = "server")]
    {
        if after
            .as_ref()
            .is_some_and(|cursor| cursor.band > 4 || !valid_event_id(&cursor.event_id))
        {
            return Err(ServerFnError::ServerError {
                code: 400,
                message: "Couldn't load the next page.".into(),
                details: None,
            });
        }
        let feed = current_feed(&principal, connectors.as_ref().map(|value| &value.0)).await?;
        kanto_runtime::attention::page(feed, after.as_ref()).map_err(unavailable)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = after;
        unreachable!("generated transport")
    }
}
/// The list as this person sees it now. The event stream also reads it for the
/// initial count and after missing events.
#[cfg(feature = "server")]
pub(crate) async fn current_feed(
    principal: &Principal,
    connectors: Option<&ConnectorRuntime>,
) -> Result<AttentionFeed, ServerFnError> {
    let resources = crate::resources::current().map_err(unavailable)?;
    let now = now()?;
    // Custody can be locked or missing; that must not hide an approval that waits.
    // Settings > Secrets shows the fault itself.
    let secrets = crate::secrets::owner().await.ok();
    let outside = outside(
        &resources.handles,
        principal,
        connectors,
        secrets.as_ref(),
        now,
    )
    .await;
    kanto_runtime::attention::feed(&resources.store.database, principal, outside, now)
        .await
        .map_err(unavailable)
}
/// The connector and secret views for one person, as only this layer can read them.
#[cfg(feature = "server")]
async fn outside(
    handles: &kanto_runtime::resources::RuntimeHandles,
    principal: &Principal,
    connectors: Option<&ConnectorRuntime>,
    secrets: Option<&kanto_runtime::credentials::named::NamedSecrets>,
    now: i64,
) -> kanto_runtime::attention::Outside {
    let mut outside = kanto_runtime::attention::Outside::default();
    if principal.is_admin() {
        outside.browser_takeovers = handles.browsers.takeovers(principal.user_id());
        if let Some(connectors) = connectors {
            match connectors.list(principal).await {
                Ok(rows) => outside.connectors = rows,
                Err(error) => {
                    tracing::warn!(%error, "Connector rows were left out of the attention feed");
                }
            }
        }
        if let Some(secrets) = secrets {
            match secrets.list_every(principal, now).await {
                Ok(rows) => outside.secrets = rows,
                Err(error) => {
                    tracing::warn!(%error, "Secret rows were left out of the attention feed")
                }
            }
        }
    }
    outside
}
/// What the machine's attention watcher reads for each person it checks. It owns its
/// handles because no request is running; a read that fails counts as nothing to
/// report, so a missing connector never hides a question.
#[cfg(feature = "server")]
pub fn outside_source(
    resources: &RuntimeResources,
    connectors: Option<std::sync::Arc<ConnectorRuntime>>,
) -> kanto_runtime::attention::OutsideSource {
    let secrets = std::sync::Arc::new(kanto_runtime::credentials::named::NamedSecrets::new(
        resources.store.database.clone(),
        resources.credentials.clone(),
    ));
    let handles = resources.handles.clone();
    std::sync::Arc::new(move |principal: Principal, now| {
        let (handles, connectors, secrets) = (handles.clone(), connectors.clone(), secrets.clone());
        Box::pin(async move {
            outside(
                &handles,
                &principal,
                connectors.as_deref(),
                Some(&secrets),
                now,
            )
            .await
        })
    })
}
#[post("/api/attention/dismiss", caller: Extension<AuthenticatedCaller>)]
pub async fn dismiss_attention(event_id: String) -> Result<(), ServerFnError> {
    #[cfg(feature = "server")]
    {
        let now = now()?;
        kanto_runtime::attention::dismiss(&caller, &event_id, now)
            .await
            .map_err(
                |error| match error.downcast_ref::<kanto_runtime::attention::NotAnEvent>() {
                    Some(refusal) => ServerFnError::ServerError {
                        code: 400,
                        message: refusal.to_string(),
                        details: None,
                    },
                    None => unavailable(error),
                },
            )
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = event_id;
        unreachable!("generated transport")
    }
}
#[cfg(feature = "server")]
fn now() -> Result<i64, ServerFnError> {
    kanto_runtime::storage::unix_timestamp()
        .ok()
        .and_then(|n| i64::try_from(n).ok())
        .ok_or_else(|| unavailable(()))
}
#[cfg(feature = "server")]
fn unavailable(_: impl std::fmt::Debug) -> ServerFnError {
    // Driver and domain diagnostics stay out of the reply.
    ServerFnError::ServerError {
        code: 503,
        message: "Couldn't load what needs you.".into(),
        details: None,
    }
}
