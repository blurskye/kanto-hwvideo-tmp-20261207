//! Exposes chat history, sidebar records, saved agent profiles and app preferences.
//! `create_chat`, `list_projects` and `list_agents` are the main read and
//! creation entry points.
//! It does not own database queries or execute sidebar task notes; runtime domain
//! modules own persistence, and revisioned settings changes use `configuration`.
#[cfg(feature = "server")]
use dioxus::prelude::dioxus_server;
use dioxus::prelude::{dioxus_fullstack, post, ServerFnError};
pub use kanto_contracts::configuration::StoredAgent;

pub use kanto_contracts::conversations::sessions::{
    ChatContextUsage, ChatRuntimeSelection, DefaultRuntimeSelection, StoredChatSummary,
    StoredProject,
};

#[cfg(feature = "server")]
async fn store() -> Result<kanto_runtime::storage::installed::DurableStore, ServerFnError> {
    crate::resources::store().await.map_err(server_error)
}

#[cfg(feature = "server")]
fn server_error(error: impl std::fmt::Display) -> ServerFnError {
    ServerFnError::new(error.to_string())
}

#[post("/api/app/chats", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn chat_summaries(chat_ids: Vec<i64>) -> Result<Vec<StoredChatSummary>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        if chat_ids.len() > 100 || chat_ids.iter().any(|id| *id <= 0) {
            return Err(ServerFnError::ServerError {
                code: 400,
                message: "Choose up to 100 saved chats.".into(),
                details: None,
            });
        }
        let store = store().await?;
        let mut chat_ids = chat_ids;
        chat_ids.sort_unstable();
        chat_ids.dedup();
        let mut authorized = Vec::new();
        for id in chat_ids {
            if crate::conversations::access::authorize_chat(&store.database, &principal, id)
                .await
                .is_ok()
            {
                authorized.push(id);
            }
        }
        kanto_runtime::conversations::service::chat_summaries(
            &store.database,
            &principal,
            &authorized,
        )
        .await
        .map_err(server_error)
    }

    #[cfg(not(feature = "server"))]
    {
        let _ = chat_ids;
        Ok(Vec::new())
    }
}

#[post("/api/app/chat/create", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn create_chat(title: String, bot_id: Option<String>) -> Result<i64, ServerFnError> {
    #[cfg(feature = "server")]
    {
        return kanto_runtime::conversations::service::create_owned_chat(
            &caller,
            &title,
            bot_id.as_deref(),
        )
        .await
        .map_err(|error| {
            if error.is::<kanto_runtime::conversations::ChatUnavailable>() {
                ServerFnError::ServerError {
                    code: 404,
                    message: "Bot is unavailable.".into(),
                    details: None,
                }
            } else {
                server_error(error)
            }
        });
    }

    #[cfg(not(feature = "server"))]
    {
        let _ = (title, bot_id);
        Err(ServerFnError::new("Backend unavailable."))
    }
}

#[post("/api/app/chat/fork", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn fork_chat(
    chat_id: i64,
    through_message_id: i64,
) -> Result<StoredChatSummary, ServerFnError> {
    #[cfg(feature = "server")]
    {
        use kanto_runtime::conversations::forks;
        return forks::fork_chat(&caller, chat_id, through_message_id)
            .await
            .map_err(|error| {
                if error.is::<forks::ChatUnavailable>() {
                    ServerFnError::ServerError {
                        code: 404,
                        message: error.to_string(),
                        details: None,
                    }
                } else {
                    server_error(error)
                }
            });
    }

    #[cfg(not(feature = "server"))]
    {
        let _ = (chat_id, through_message_id);
        Err(ServerFnError::new("Backend unavailable."))
    }
}

#[post("/api/app/chat/runtime/save", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn save_chat_runtime(selection: ChatRuntimeSelection) -> Result<(), ServerFnError> {
    #[cfg(feature = "server")]
    {
        if !valid_runtime_selection(&selection) {
            return Err(ServerFnError::ServerError {
                code: 400,
                message: "Choose a valid chat and model.".into(),
                details: None,
            });
        }
        let store = store().await?;
        crate::conversations::access::authorize_chat(
            &store.database,
            caller.principal(),
            selection.chat_id,
        )
        .await?;
        return kanto_runtime::conversations::service::save_chat_runtime(&caller, &selection)
            .await
            .map_err(|error| {
                let (code, message) = if error.is::<kanto_runtime::conversations::ChatUnavailable>()
                {
                    (404, "Chat is unavailable.")
                } else {
                    (503, "The model selection was not confirmed.")
                };
                ServerFnError::ServerError {
                    code,
                    message: message.into(),
                    details: None,
                }
            });
    }

    #[cfg(not(feature = "server"))]
    {
        let _ = selection;
        Err(ServerFnError::new("Backend unavailable."))
    }
}

#[cfg(feature = "server")]
fn valid_runtime_selection(selection: &ChatRuntimeSelection) -> bool {
    use kanto_contracts::providers::pools::ModelSelection;

    // Match the model ID limit for saved configuration and model settings.
    const MAX_MODEL_ID_BYTES: usize = 512;
    let valid_id = |id: &str, limit: usize| id.len() <= limit && !id.chars().any(char::is_control);
    let required_id = |id: &str| !id.trim().is_empty() && valid_id(id, 256);
    let valid_model_id = |id: &str| valid_id(id, MAX_MODEL_ID_BYTES);
    let required_model_id = |id: &str| !id.trim().is_empty() && valid_model_id(id);
    valid_id(&selection.agent_id, 256)
        && valid_id(&selection.provider_id, 256)
        && valid_model_id(&selection.model_id)
        && match &selection.model_selection {
            Some(ModelSelection::Direct {
                provider_id,
                account_id,
                model_id,
                ..
            }) => {
                required_id(provider_id) && required_id(account_id) && required_model_id(model_id)
            }
            Some(ModelSelection::PoolAlias {
                pool_id,
                alias_id,
                revision,
            }) => required_id(pool_id) && required_id(alias_id) && *revision > 0,
            None => required_id(&selection.provider_id) && required_model_id(&selection.model_id),
        }
}

#[post("/api/app/runtime/default/load")]
pub async fn load_default_runtime() -> Result<Option<DefaultRuntimeSelection>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        return Ok(crate::configuration::load_configuration()
            .await?
            .default_runtime);
    }

    #[cfg(not(feature = "server"))]
    Ok(None)
}

#[post("/api/app/chat/context-usage", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn load_chat_context_usage(
    chat_id: i64,
) -> Result<Option<ChatContextUsage>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        if chat_id <= 0 {
            return Ok(None);
        }
        let store = store().await?;
        crate::conversations::access::authorize_chat(&store.database, &principal, chat_id).await?;
        return kanto_runtime::runs::usage::load_chat_context_usage(&store.database, chat_id)
            .await
            .map_err(server_error);
    }

    #[cfg(not(feature = "server"))]
    {
        let _ = chat_id;
        Ok(None)
    }
}

#[post("/api/app/chat/runtime/load", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn load_chat_runtime(
    chat_id: i64,
) -> Result<Option<ChatRuntimeSelection>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        if chat_id <= 0 {
            return Ok(None);
        }
        let store = store().await?;
        crate::conversations::access::authorize_chat(&store.database, &principal, chat_id).await?;
        return store.load_chat_runtime(chat_id).await.map_err(server_error);
    }

    #[cfg(not(feature = "server"))]
    {
        let _ = chat_id;
        Ok(None)
    }
}

#[post("/api/app/projects", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn list_projects() -> Result<Vec<StoredProject>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let store = store().await?;
        return kanto_runtime::projects::selection::list(&store.database, &principal)
            .await
            .map_err(server_error);
    }

    #[cfg(not(feature = "server"))]
    Ok(Vec::new())
}

#[post("/api/app/agents")]
pub async fn list_agents() -> Result<Vec<StoredAgent>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        return Ok(crate::configuration::load_configuration().await?.agents);
    }

    #[cfg(not(feature = "server"))]
    Ok(Vec::new())
}

#[post("/api/app/project/create", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn create_project(title: String, location: Option<String>) -> Result<i64, ServerFnError> {
    #[cfg(feature = "server")]
    {
        return kanto_runtime::projects::service::create_for_caller(
            &caller,
            &title,
            location.as_deref(),
        )
        .await
        .map_err(server_error);
    }

    #[cfg(not(feature = "server"))]
    {
        let _ = (title, location);
        Err(ServerFnError::new("Backend unavailable."))
    }
}
