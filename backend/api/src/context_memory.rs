//! Exposes scoped memory inspection and embedding setup.
//! Typed settings and record mutations are in `original`.
//! It does not implement memory storage, search or embedding jobs;
//! `kanto_runtime::memory` owns those operations and their access checks.
use dioxus::prelude::*;
pub mod original;
#[cfg(feature = "server")]
use dioxus::server::axum::Extension;
use kanto_contracts::memory::{MemoryIndexState, MemoryPage, MemorySettingsSnapshot};
#[cfg(feature = "server")]
use kanto_runtime::identity::caller::AuthenticatedCaller;
#[cfg(feature = "server")]
use kanto_runtime::identity::Principal;

#[post("/api/settings/context/memory/load", principal: Extension<Principal>)]
pub async fn context_memory_settings() -> Result<MemorySettingsSnapshot, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let r = crate::resources::current().map_err(|_| unavailable())?;
        let s = kanto_runtime::memory::service::MemoryService::for_principal(
            &r.store.database,
            &r.data_dir,
            &r.credential_store,
            &principal,
            None,
        )
        .await
        .map_err(|_| denied())?;
        s.settings_snapshot().await.map_err(|_| unavailable())
    }
    #[cfg(not(feature = "server"))]
    unreachable!("generated authenticated transport")
}
/// Count learned facts without exposing the memory tree or any folder contents.
#[post("/api/settings/context/memory/knowledge-count", principal: Extension<Principal>)]
pub async fn memory_knowledge_count() -> Result<u64, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let r = crate::resources::current().map_err(|_| unavailable())?;
        let s = kanto_runtime::memory::service::MemoryService::for_principal(
            &r.store.database,
            &r.data_dir,
            &r.credential_store,
            &principal,
            None,
        )
        .await
        .map_err(|_| denied())?;
        s.knowledge_count().await.map_err(|_| unavailable())
    }
    #[cfg(not(feature = "server"))]
    unreachable!("generated authenticated transport")
}

#[post("/api/settings/context/memory/search", principal: Extension<Principal>)]
pub async fn search_memory_facts(
    scope: Option<String>,
    query: String,
    after: Option<String>,
) -> Result<kanto_contracts::memory::MemoryFactPage, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let r = crate::resources::current().map_err(|_| unavailable())?;
        let service = kanto_runtime::memory::service::MemoryService::for_principal(
            &r.store.database,
            &r.data_dir,
            &r.credential_store,
            &principal,
            None,
        )
        .await
        .map_err(|_| denied())?;
        service
            .search_knowledge(scope.as_deref(), &query, after.as_deref())
            .await
            .map_err(|_| unavailable())
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = (scope, query, after);
        unreachable!("generated authenticated transport")
    }
}

#[post("/api/settings/context/memory/inspect", principal: Extension<Principal>)]
pub async fn inspect_context_memories(
    chat_id: i64,
    query: String,
    after: Option<String>,
) -> Result<MemoryPage, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let r = crate::resources::current().map_err(|_| unavailable())?;
        let s = kanto_runtime::memory::service::MemoryService::for_principal(
            &r.store.database,
            &r.data_dir,
            &r.credential_store,
            &principal,
            Some(chat_id),
        )
        .await
        .map_err(|_| denied())?;
        s.inspect(&query, after.as_deref(), 100)
            .await
            .map_err(|_| unavailable())
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = (chat_id, query, after);
        unreachable!("generated authenticated transport")
    }
}
#[post("/api/settings/context/memory/meaning", principal: Extension<Principal>, caller: Extension<AuthenticatedCaller>)]
pub async fn search_context_memories_by_meaning(
    chat_id: i64,
    query: String,
) -> Result<kanto_contracts::memory::MemoryMeaningMatches, ServerFnError> {
    #[cfg(feature = "server")]
    {
        caller.verify().await.map_err(|_| denied())?;
        let r = crate::resources::current().map_err(|_| unavailable())?;
        let service = kanto_runtime::memory::service::MemoryService::for_principal(
            &r.store.database,
            &r.data_dir,
            &r.credential_store,
            &principal,
            Some(chat_id),
        )
        .await
        .map_err(|_| denied())?;
        let result = service
            .search_by_meaning(&query, &r.handles.lifecycle)
            .await
            .map_err(|_| unavailable())?;
        caller.verify().await.map_err(|_| denied())?;
        Ok(result)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = (chat_id, query);
        unreachable!("generated authenticated transport")
    }
}

/// Search by meaning without choosing or creating a chat.
#[post("/api/settings/context/memory/search-meaning", caller: Extension<AuthenticatedCaller>)]
pub async fn search_memory_by_meaning(
    scope: Option<String>,
    query: String,
    after: Option<String>,
) -> Result<kanto_contracts::memory::MemoryFactPage, ServerFnError> {
    kanto_runtime::memory::service::MemoryService::search_knowledge_by_meaning(
        &caller,
        scope.as_deref(),
        &query,
        after.as_deref(),
    )
    .await
    .map_err(|_| {
        ServerFnError::new(
            "Couldn't search by meaning. Check the local embedding model in Memory settings.",
        )
    })
}

/// Ask the configured memory agent in Settings rather than in a chat.
#[post("/api/settings/context/memory/ask-scoped", caller: Extension<AuthenticatedCaller>)]
pub async fn ask_scoped_memory_agent(
    scope: Option<String>,
    question: String,
) -> Result<kanto_contracts::memory::ScopedMemoryAnswer, ServerFnError> {
    kanto_runtime::memory::service::MemoryService::ask_scoped_memory_agent(
        &caller,
        scope.as_deref(),
        &question,
    )
    .await
    .map_err(|_| {
        ServerFnError::new("Couldn't ask the memory agent. Check the memory mode and model.")
    })
}

/// Forget the current saved fact in the named Settings scope.
#[post("/api/settings/context/memory/forget", caller: Extension<AuthenticatedCaller>)]
pub async fn forget_scoped_memory(
    scope: String,
    id: String,
) -> Result<kanto_contracts::memory::ForgetMemoryResult, ServerFnError> {
    let forgotten =
        kanto_runtime::memory::service::MemoryService::forget_knowledge(&caller, &scope, &id)
            .await
            .map_err(|_| ServerFnError::new("Couldn't forget that memory."))?;
    Ok(kanto_contracts::memory::ForgetMemoryResult { forgotten })
}

/// Read scrubbed memory.md text, with no write or chat side effects.
#[post("/api/settings/context/memory/file/read", caller: Extension<AuthenticatedCaller>)]
pub async fn read_memory_file(
    scope: String,
) -> Result<kanto_contracts::memory::MemoryFileContents, ServerFnError> {
    let content = kanto_runtime::memory::service::MemoryService::read_memory_file(&caller, &scope)
        .await
        .map_err(|_| ServerFnError::new("Couldn't open that memory file."))?;
    Ok(kanto_contracts::memory::MemoryFileContents { content })
}

#[post("/api/settings/context/memory/ask", caller: Extension<AuthenticatedCaller>)]
pub async fn ask_memory_agent(
    chat_id: i64,
    question: String,
) -> Result<kanto_contracts::memory::MemoryAgentAnswer, ServerFnError> {
    #[cfg(feature = "server")]
    {
        if chat_id < 0
            || question.trim().is_empty()
            || question.trim().len() > kanto_contracts::memory::MAX_QUERY_BYTES
        {
            return Err(ServerFnError::ServerError {
                code: 400,
                message: "Choose a valid memory question.".into(),
                details: None,
            });
        }
        caller.verify().await.map_err(|_| denied())?;
        kanto_runtime::memory::service::MemoryService::ask_memory_agent(&caller, chat_id, &question)
            .await
            .map_err(|_| {
                ServerFnError::new(
                    "Couldn't ask the memory agent. Check the memory mode, chat and model.",
                )
            })
    }
    #[cfg(not(feature = "server"))]
    unreachable!("generated transport")
}

/// Index status for one chat's memories, or every memory the user owns without a chat.
#[post("/api/settings/context/memory/index", principal: Extension<Principal>)]
pub async fn context_memory_index(chat_id: Option<i64>) -> Result<MemoryIndexState, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let r = crate::resources::current().map_err(|_| unavailable())?;
        let s = kanto_runtime::memory::service::MemoryService::for_principal(
            &r.store.database,
            &r.data_dir,
            &r.credential_store,
            &principal,
            chat_id,
        )
        .await
        .map_err(|_| denied())?;
        s.index_state().await.map_err(|_| unavailable())
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = chat_id;
        unreachable!("generated authenticated transport")
    }
}
#[post("/api/settings/context/memory/export", principal: Extension<Principal>)]
pub async fn export_context_memory(
    chat_id: i64,
    after: Option<String>,
) -> Result<MemoryPage, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let r = crate::resources::current().map_err(|_| unavailable())?;
        let s = kanto_runtime::memory::service::MemoryService::for_principal(
            &r.store.database,
            &r.data_dir,
            &r.credential_store,
            &principal,
            Some(chat_id),
        )
        .await
        .map_err(|_| denied())?;
        s.export_page(after.as_deref())
            .await
            .map_err(|_| unavailable())
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = (chat_id, after);
        unreachable!("generated authenticated transport")
    }
}
#[post("/api/settings/context/memory/initialize-embedding", principal: Extension<Principal>, live: Extension<AuthenticatedCaller>)]
pub async fn initialize_context_embedding(
    operation_id: String,
    revision: i64,
    descriptor_id: String,
) -> Result<kanto_contracts::memory::EmbeddingInitialization, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let r = crate::resources::current().map_err(|_| unavailable())?;
        if live.principal() != &*principal {
            return Err(denied());
        }
        kanto_runtime::memory::embedding::initialize_for_settings(
            r.store.database.clone(),
            r.data_dir.clone(),
            (*live).clone(),
            r.credentials.clone(),
            r.handles.lifecycle.clone(),
            operation_id,
            revision,
            descriptor_id,
        )
        .await
        .map_err(|error| {
            if error.is::<kanto_runtime::memory::embedding::EmbeddingRevisionConflict>() {
                conflict()
            } else {
                unavailable()
            }
        })
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = (operation_id, revision, descriptor_id);
        unreachable!("generated authenticated transport")
    }
}
/// Rebuild only the selected local embedding space for the given visible memory scope.
#[post("/api/settings/context/memory/reembed", caller: Extension<AuthenticatedCaller>)]
pub async fn reembed_context_memory(
    request: kanto_contracts::memory::ReembedMemory,
) -> Result<kanto_contracts::memory::ReembeddedMemory, ServerFnError> {
    #[cfg(feature = "server")]
    {
        caller.verify().await.map_err(|_| denied())?;
        kanto_runtime::memory::embedding::reembed_for_settings(&caller, request)
            .await
            .map_err(|error| {
                if error.is::<kanto_runtime::memory::embedding::EmbeddingRevisionConflict>() {
                    conflict()
                } else {
                    unavailable()
                }
            })
    }
    #[cfg(not(feature = "server"))]
    unreachable!("generated authenticated transport")
}

#[post("/api/settings/context/memory/embedding-status", principal: Extension<Principal>)]
pub async fn inspect_context_embedding(
    operation_id: String,
) -> Result<kanto_contracts::memory::EmbeddingInitialization, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let r = crate::resources::current().map_err(|_| unavailable())?;
        kanto_runtime::memory::embedding::inspect_initialization(
            &r.store.database,
            &principal,
            &operation_id,
        )
        .await
        .map_err(|_| unavailable())
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = operation_id;
        unreachable!("generated authenticated transport")
    }
}
#[cfg(feature = "server")]
fn denied() -> ServerFnError {
    ServerFnError::ServerError {
        code: 403,
        message: "Memory scope is not authorized by the current runtime.".into(),
        details: None,
    }
}
#[cfg(feature = "server")]
fn conflict() -> ServerFnError {
    let message =
        "Couldn't confirm the memory change. Your edits were kept; reload before trying again.";
    dioxus::fullstack::FullstackContext::commit_http_status(
        dioxus::fullstack::StatusCode::CONFLICT,
        Some(message.to_owned()),
    );
    ServerFnError::ServerError {
        code: 409,
        message: message.into(),
        details: None,
    }
}
#[cfg(feature = "server")]
fn unavailable() -> ServerFnError {
    ServerFnError::ServerError {
        code: 503,
        message: "Couldn't load memories.".into(),
        details: None,
    }
}
