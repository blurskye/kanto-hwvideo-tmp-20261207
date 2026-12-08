//! A column-only next-send preference mutation, not a runtime-selection save.
use dioxus::prelude::*;
#[cfg(feature = "server")]
use dioxus::server::axum::Extension;
#[cfg(feature = "server")]
use kanto_contracts::projects::ProjectSelection;
use kanto_contracts::runs::access::ChatAccessChoice;
#[cfg(feature = "server")]
use kanto_runtime::identity::{caller::AuthenticatedCaller, Principal};

#[post("/api/conversations/access", caller: Extension<AuthenticatedCaller>)]
pub async fn save_chat_access(request: ChatAccessChoice) -> Result<(), ServerFnError> {
    #[cfg(feature = "server")]
    {
        let reject = |code, message: String| ServerFnError::ServerError {
            code,
            message,
            details: None,
        };
        if request.chat_id <= 0 {
            return Err(reject(400, "Choose a saved chat.".into()));
        }
        if !caller.principal().is_admin() {
            return Err(reject(
                403,
                "Chat access preference is not authorized.".into(),
            ));
        }
        let resources = crate::resources::current()
            .map_err(|_| reject(503, "Chat storage is unavailable.".into()))?;
        kanto_runtime::policy::access::save_chat_access(
            &resources,
            &caller,
            request.chat_id,
            request.access_scope,
        )
        .await
        .map_err(|error| {
            if error.is::<kanto_runtime::identity::caller::CallerRevoked>() {
                reject(403, error.to_string())
            } else {
                reject(
                    409,
                    "Couldn't save the chat's access. Check that a model is selected, then try again."
                        .into(),
                )
            }
        })
    }
    #[cfg(not(feature = "server"))]
    unreachable!("generated authenticated transport")
}

/// Chat ownership for every chat-scoped ingress route. The chat's project, bot
/// and task bindings must all belong to this administrator: the same checks
/// run admission applies before it starts work. A foreign chat gets the same
/// answer as a missing one, so the route does not reveal which chats exist.
#[cfg(feature = "server")]
pub(crate) async fn authorize_chat(
    database: &kanto_runtime::storage::db::Database,
    principal: &Principal,
    chat_id: i64,
) -> Result<ProjectSelection, ServerFnError> {
    scoped_project(database, principal, chat_id)
        .await
        .map_err(|_| ServerFnError::ServerError {
            code: 503,
            message: "Chat storage is temporarily unavailable.".into(),
            details: None,
        })?
        .ok_or_else(|| ServerFnError::ServerError {
            code: 404,
            message: "Chat is unavailable.".into(),
            details: None,
        })
}

#[cfg(feature = "server")]
pub(crate) async fn chat_in_scope(
    database: &kanto_runtime::storage::db::Database,
    principal: &Principal,
    chat_id: i64,
) -> anyhow::Result<bool> {
    Ok(scoped_project(database, principal, chat_id)
        .await?
        .is_some())
}

#[cfg(feature = "server")]
async fn scoped_project(
    database: &kanto_runtime::storage::db::Database,
    principal: &Principal,
    chat_id: i64,
) -> anyhow::Result<Option<ProjectSelection>> {
    if !principal.is_admin() || chat_id <= 0 {
        return Ok(None);
    }
    let checks = async {
        kanto_runtime::tasks::authorize_chat(database, principal, chat_id).await?;
        kanto_runtime::bots::resolve_for_run(database, principal, chat_id, None).await?;
        kanto_runtime::projects::selection::for_chat(database, principal.user_id(), chat_id).await
    }
    .await;
    match checks {
        Ok(project) => Ok(Some(project)),
        Err(error) if error.is::<kanto_runtime::conversations::ChatUnavailable>() => Ok(None),
        Err(error) => Err(error),
    }
}

#[cfg(all(test, feature = "server", unix))]
mod tests;
