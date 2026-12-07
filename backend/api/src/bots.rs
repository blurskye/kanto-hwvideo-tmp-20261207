//! Exposes requests for the authenticated user's saved bots and their chat threads.
//! `list_bots`, `create_bot`, `update_bot`, `delete_bot` and `bot_thread` are the entry points,
//! `list_bot_changes`, `discard_bot_changes` and `merge_bot_changes` handle a bot copy's changes,
//! and `add_chat_bot` and `remove_chat_bot` the bots in a chat.
//! It does not implement bot validation, persistence or thread binding;
//! `kanto_runtime::bots` owns those rules.
use dioxus::prelude::*;
#[cfg(feature = "server")]
use dioxus::server::axum::Extension;
#[cfg(feature = "server")]
use kanto_contracts::bots::UpdateBot as UpdateBotRequest;
use kanto_contracts::bots::{
    Bot, BotBelongings, BotChange, BotChangeTarget, BotCursor, BotMerge, BotPage, NewBot,
};
#[cfg(feature = "server")]
use kanto_runtime::identity::{caller::AuthenticatedCaller, Principal};

#[post("/api/bots/list", principal: Extension<Principal>)]
pub async fn list_bots(after: Option<BotCursor>) -> Result<BotPage, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let store = crate::resources::store().await.map_err(error)?;
        kanto_runtime::bots::page(&store.database, &principal, after.as_ref())
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("the client invokes the authenticated backend")
}

/// When the owner last wrote to each bot, for ordering bot rows.
#[post("/api/bots/activity", principal: Extension<Principal>)]
pub async fn bot_activity() -> Result<Vec<kanto_contracts::bots::BotActivity>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let store = crate::resources::store().await.map_err(error)?;
        kanto_runtime::bots::activity(&store.database, &principal)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("the client invokes the authenticated backend")
}

#[post("/api/bots/create", principal: Extension<Principal>)]
pub async fn create_bot(draft: NewBot) -> Result<Bot, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let store = crate::resources::store().await.map_err(error)?;
        kanto_runtime::bots::validate_new_bot_provider(&store.database, &principal, &draft)
            .await
            .map_err(|failure| ServerFnError::ServerError {
                code: 400,
                message: failure.to_string(),
                details: None,
            })?;
        kanto_runtime::bots::create(&store.database, &principal, &draft)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("the client invokes the authenticated backend")
}

#[post("/api/bots/update", principal: Extension<Principal>)]
pub async fn update_bot(request: serde_json::Value) -> Result<Bot, ServerFnError> {
    #[cfg(feature = "server")]
    {
        // Decode at ingress so a missing revision is HTTP 400, not the
        // server-function framework's generic deserialization HTTP 500.
        let request: UpdateBotRequest =
            serde_json::from_value(request).map_err(|_| ServerFnError::ServerError {
                code: 400,
                message: "A bot update needs its id, saved revision and editable fields.".into(),
                details: None,
            })?;
        let store = crate::resources::store().await.map_err(error)?;
        kanto_runtime::bots::update(&store.database, &principal, &request)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("the client invokes the authenticated backend")
}

/// Read the bot context shown in its workspace, including secret names only.
#[post("/api/bots/context", caller: Extension<AuthenticatedCaller>)]
pub async fn bot_context(id: String) -> Result<kanto_contracts::bots::BotContext, ServerFnError> {
    #[cfg(feature = "server")]
    {
        kanto_runtime::bots::bot_context(&caller, &id)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("the client invokes the authenticated backend")
}

#[post("/api/bots/projects/made", caller: Extension<AuthenticatedCaller>)]
pub async fn bot_made_projects(id: String) -> Result<Vec<String>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        kanto_runtime::bots::bot_made_projects(&caller, &id)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("the client invokes the authenticated backend")
}

#[post("/api/bots/belongings", principal: Extension<Principal>)]
pub async fn bot_belongings(id: String) -> Result<BotBelongings, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let store = crate::resources::store().await.map_err(error)?;
        kanto_runtime::bots::belongings(&store.database, &principal, &id)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("the client invokes the authenticated backend")
}

#[post("/api/bots/delete", principal: Extension<Principal>)]
pub async fn delete_bot(
    id: String,
    projects: Option<kanto_contracts::bots::BotProjectDeletion>,
) -> Result<(), ServerFnError> {
    #[cfg(feature = "server")]
    {
        let store = crate::resources::store().await.map_err(error)?;
        kanto_runtime::bots::delete(
            &store.database,
            &principal,
            &id,
            projects.unwrap_or_default(),
        )
        .await
        .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("the client invokes the authenticated backend")
}

#[post("/api/bots/chats", caller: Extension<AuthenticatedCaller>)]
pub async fn bot_started_chats(
    id: String,
    before: Option<i64>,
) -> Result<kanto_contracts::bots::BotStartedChats, ServerFnError> {
    #[cfg(feature = "server")]
    {
        kanto_runtime::bots::started_chats(&caller, &id, before)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("generated transport")
}

/// The newest thread this bot owns, so tapping a bot reopens its own history.
#[post("/api/bots/thread", principal: Extension<Principal>)]
pub async fn bot_thread(id: String) -> Result<Option<i64>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let store = crate::resources::store().await.map_err(error)?;
        kanto_runtime::bots::newest_chat(&store.database, &principal, &id)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("the client invokes the authenticated backend")
}

/// Count the saved hooks belonging to a bot.
#[post("/api/bots/hooks/count", caller: Extension<AuthenticatedCaller>)]
pub async fn bot_hook_count(id: String) -> Result<u64, ServerFnError> {
    #[cfg(feature = "server")]
    {
        kanto_runtime::bots::hook_count(&caller, &id)
            .await
            .map_err(error)?
            .ok_or_else(|| ServerFnError::ServerError {
                code: 404,
                message: "Bot is unavailable.".into(),
                details: None,
            })
    }
    #[cfg(not(feature = "server"))]
    unreachable!("the client invokes the authenticated backend")
}

/// Every bot copy that differs from its project.
#[post("/api/bots/changes/list", principal: Extension<Principal>)]
pub async fn list_bot_changes() -> Result<Vec<BotChange>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let store = crate::resources::store().await.map_err(error)?;
        kanto_runtime::bots::changes::list(&store.database, &principal)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("the client invokes the authenticated backend")
}

/// What one bot left in its copies, for its page.
#[post("/api/bots/changes/of", principal: Extension<Principal>)]
pub async fn bot_copy_changes(id: String) -> Result<Vec<BotChange>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let store = crate::resources::store().await.map_err(error)?;
        kanto_runtime::bots::changes::list_for_bot(&store.database, &principal, &id)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("the client invokes the authenticated backend")
}

/// What a bot did lately, newest first, for its Recent list.
#[post("/api/bots/events", principal: Extension<Principal>)]
pub async fn bot_events(
    id: String,
    before: Option<kanto_contracts::bots::BotEventCursor>,
) -> Result<kanto_contracts::bots::BotEvents, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let store = crate::resources::store().await.map_err(error)?;
        kanto_runtime::bots::events(&store.database, &principal, &id, before)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("the client invokes the authenticated backend")
}

/// Put another of the person's bots in a chat. Returns the chat's bots, lead first.
#[post("/api/chats/bots/add", principal: Extension<Principal>)]
pub async fn add_chat_bot(chat_id: i64, bot_id: String) -> Result<Vec<String>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let store = crate::resources::store().await.map_err(error)?;
        kanto_runtime::bots::chat_bots::add(&store.database, &principal, chat_id, &bot_id)
            .await
            .map_err(refusal)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("the client invokes the authenticated backend")
}

/// List changed paths of a single authorized recorded copy.
#[post("/api/bots/changes/review", caller: Extension<AuthenticatedCaller>)]
pub async fn review_bot_changes(
    target: BotChangeTarget,
) -> Result<kanto_contracts::bots::BotChangeReview, ServerFnError> {
    #[cfg(feature = "server")]
    {
        kanto_runtime::bots::changes::review(&caller, target)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("the client invokes the authenticated backend")
}

/// Read bounded before/after text for one reviewed path.
#[post("/api/bots/changes/file", caller: Extension<AuthenticatedCaller>)]
pub async fn bot_change_file(
    request: kanto_contracts::bots::BotChangeFileRequest,
) -> Result<kanto_contracts::bots::BotChangeFile, ServerFnError> {
    #[cfg(feature = "server")]
    {
        kanto_runtime::bots::changes::review_file(&caller, request)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("the client invokes the authenticated backend")
}

/// Restore a bot copy to the current project.
#[post("/api/bots/changes/discard", caller: Extension<AuthenticatedCaller>)]
pub async fn discard_bot_changes(target: BotChangeTarget) -> Result<(), ServerFnError> {
    #[cfg(feature = "server")]
    {
        kanto_runtime::bots::changes::discard(&caller, target, None)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("the client invokes the authenticated backend")
}

/// Discard the reviewed copy, but not changes made after it was reviewed.
#[post("/api/bots/changes/discard-reviewed", caller: Extension<AuthenticatedCaller>)]
pub async fn discard_reviewed_bot_changes(
    target: BotChangeTarget,
    expected_revision: String,
) -> Result<(), ServerFnError> {
    #[cfg(feature = "server")]
    {
        kanto_runtime::bots::changes::discard(&caller, target, Some(expected_revision))
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("the client invokes the authenticated backend")
}

/// Take a bot out of a chat. The last one leaving makes it a plain chat.
#[post("/api/chats/bots/remove", principal: Extension<Principal>)]
pub async fn remove_chat_bot(chat_id: i64, bot_id: String) -> Result<Vec<String>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let store = crate::resources::store().await.map_err(error)?;
        kanto_runtime::bots::chat_bots::remove(&store.database, &principal, chat_id, &bot_id)
            .await
            .map_err(refusal)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("the client invokes the authenticated backend")
}

/// Merge a worktree copy's changes into the project; the reply says what landed.
#[post("/api/bots/changes/merge", caller: Extension<AuthenticatedCaller>)]
pub async fn merge_bot_changes(target: BotChangeTarget) -> Result<BotMerge, ServerFnError> {
    #[cfg(feature = "server")]
    {
        kanto_runtime::bots::changes::merge(&caller, target)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("the client invokes the authenticated backend")
}

/// A plain-message refusal answers 400 with its text; a storage fault stays a server error.
#[cfg(feature = "server")]
fn refusal(failure: anyhow::Error) -> ServerFnError {
    if kanto_runtime::runs::admission::is_refusal(&failure) {
        ServerFnError::ServerError {
            code: 400,
            message: format!("{failure:#}"),
            details: None,
        }
    } else {
        error(failure)
    }
}

#[cfg(feature = "server")]
fn error(error: anyhow::Error) -> ServerFnError {
    use kanto_runtime::bots::UpdateError;
    if let Some(failure) = error.downcast_ref::<UpdateError>() {
        ServerFnError::ServerError {
            code: match failure {
                UpdateError::Conflict => 409,
                UpdateError::NotFound => 404,
                UpdateError::InvalidRevision => 400,
            },
            message: failure.to_string(),
            details: None,
        }
    } else if let Some(failure) =
        error.downcast_ref::<kanto_runtime::bots::changes::ChangeUnavailable>()
    {
        ServerFnError::ServerError {
            code: 404,
            message: failure.to_string(),
            details: None,
        }
    } else {
        ServerFnError::new(format!("{error:#}"))
    }
}

#[cfg(all(test, feature = "server"))]
mod tests;

#[cfg(feature = "server")]
pub(crate) async fn answer_ask(
    dioxus::server::axum::extract::Path(id): dioxus::server::axum::extract::Path<String>,
    Extension(resources): Extension<crate::resources::RuntimeResources>,
    Extension(caller): Extension<kanto_runtime::identity::caller::AuthenticatedCaller>,
    dioxus::server::axum::Json(answer): dioxus::server::axum::Json<
        kanto_contracts::bots::AnswerBotAsk,
    >,
) -> Result<dioxus::server::axum::Json<()>, (dioxus::server::axum::http::StatusCode, &'static str)>
{
    kanto_runtime::runs::bot_asks::answer(&resources, &caller, &id, answer.allow)
        .await
        .map(|()| dioxus::server::axum::Json(()))
        .map_err(|error| {
            use dioxus::server::axum::http::StatusCode;
            if error.is::<kanto_runtime::runs::bot_asks::AnswerConflict>() {
                (StatusCode::CONFLICT, "This request was already answered.")
            } else {
                (
                    StatusCode::FORBIDDEN,
                    "Couldn't answer the request. Try again.",
                )
            }
        })
}
