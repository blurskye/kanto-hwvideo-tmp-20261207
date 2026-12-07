//! Exposes requests to start, inspect, observe and cancel saved agent runs.
//! `start_agent_run`, `inspect_agent_run`, `exact_run_snapshot`, `stream_agent_run`
//! and `cancel_agent_run` verify callers and pass operations to the runtime.
//! It does not implement the agent loop; `kanto_runtime::runs` owns execution,
//! and losing a stream subscriber does not cancel that work.

pub mod questions;
#[cfg(feature = "server")]
pub(crate) mod resume;
pub mod submissions;
#[cfg(all(test, feature = "server", unix))]
#[path = "agent_runtime/tail/integration_tests.rs"]
mod tail_tests;

use dioxus::fullstack::JsonStream;
#[cfg(feature = "server")]
use dioxus::prelude::dioxus_server;
use dioxus::prelude::{dioxus_fullstack, post, ServerFnError};

#[cfg(feature = "server")]
use std::time::Duration;

#[cfg(all(test, feature = "server", target_os = "linux"))]
mod delegation_tests;

pub use kanto_contracts::runs::AgentChatIntent;
#[cfg(feature = "server")]
use kanto_contracts::runs::RunLifecycleState;
#[cfg(feature = "server")]
pub(crate) use kanto_runtime::runs::context::AdmittedRunRequest;

/// Test-only fixture rebinding over the serialized admitted snapshot. Production
/// ingress still cannot construct or edit admitted execution.
#[cfg(all(feature = "server", test))]
pub(crate) fn rebind_admitted(
    request: &AdmittedRunRequest,
    edit: impl FnOnce(&mut serde_json::Value),
) -> AdmittedRunRequest {
    let mut value = serde_json::to_value(request).unwrap();
    edit(&mut value);
    serde_json::from_value(value).unwrap()
}

pub use kanto_contracts::runs::{
    ActiveAgentRun, AgentEvent, AgentRunInspection, SequencedAgentEvent, StartedAgentRun,
};

#[cfg(feature = "server")]
fn server_error(error: impl std::fmt::Display) -> ServerFnError {
    ServerFnError::new(error.to_string())
}

/// A run's status when its chat belongs to the caller. Missing and foreign runs
/// both return None, so the answer does not reveal which runs exist.
#[cfg(feature = "server")]
async fn visible_run(
    database: &kanto_runtime::storage::db::Database,
    principal: &kanto_runtime::identity::Principal,
    run_id: &str,
) -> Result<Option<AgentRunInspection>, ServerFnError> {
    let Some(run) = kanto_runtime::runs::service::inspect(database, run_id)
        .await
        .map_err(server_error)?
    else {
        return Ok(None);
    };
    let visible = crate::conversations::access::chat_in_scope(database, principal, run.chat_id)
        .await
        .map_err(|_| ServerFnError::new("Chat storage is unavailable."))?;
    Ok(visible.then_some(run))
}

/// The runtime loop's context: request-supplied canonical resources and the
/// derived run context. Background tasks capture the owned resources they need
/// before detaching; there is no process-global store.
#[cfg(feature = "server")]
pub(crate) async fn run_context() -> Result<crate::resources::RuntimeResources, ServerFnError> {
    crate::resources::current().map_err(server_error)
}

/// Start a durable backend run. The endpoint only verifies the caller, decodes
/// public intent and calls runtime admission; preparation, authority rechecks
/// and the atomic chat/run writes live in `kanto_runtime::runs::admission`.
// Keep this literal aligned with contracts::daemon::admission::START_RUN.
// A versioned admission path prevents execution on an access-unaware daemon.
#[post("/api/v2/agent/run/start", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>, caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn start_agent_run(
    request: AgentChatIntent,
    composer_draft: Option<kanto_contracts::conversations::drafts::ComposerDraft>,
) -> Result<StartedAgentRun, ServerFnError> {
    #[cfg(feature = "server")]
    {
        kanto_runtime::runs::admission::validate_intent(&request).map_err(|message| {
            ServerFnError::ServerError {
                message,
                code: 400,
                details: None,
            }
        })?;
        let resources = crate::resources::current().map_err(server_error)?;
        if caller.principal() != &*principal || !caller.runtime_matches(&resources) {
            return Err(ServerFnError::ServerError {
                code: 403,
                message: "Run caller does not match this installed runtime.".into(),
                details: None,
            });
        }
        // Runtime admission owns the original caller/lifecycle reservation and
        // SAME-writer capture. Ingress supplies the sealed caller, not a grant.
        let context = resources
            .run_context()
            .with_authenticated_admission(caller.0);
        let admitted = kanto_runtime::runs::admission::admit_agent_chat_with_draft(
            &context,
            &principal,
            request,
            kanto_runtime::runs::admission::AdmissionScope::Conversation,
            composer_draft,
        )
        .await
        .map_err(submissions::admission_error)?;
        return Ok(StartedAgentRun {
            run_id: admitted.run_id,
            chat_id: admitted.chat_id,
            title: admitted.title,
        });
    }

    #[cfg(not(feature = "server"))]
    {
        let _ = request;
        Err(ServerFnError::new("Backend unavailable."))
    }
}

#[post("/api/agent/run/active", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn active_agent_run(chat_id: i64) -> Result<Option<ActiveAgentRun>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let store = crate::resources::store().await.map_err(server_error)?;
        crate::conversations::access::authorize_chat(&store.database, &principal, chat_id).await?;
        let active = kanto_runtime::runs::service::latest_active(&store.database, chat_id)
            .await
            .map_err(server_error)?;
        // A shared chat's run belongs to the principal that started it; others see nothing.
        let active = match active {
            Some(active) => {
                let visible =
                    kanto_runtime::tasks::run_in_scope(&store.database, &principal, &active.run_id)
                        .await
                        .map_err(server_error)?;
                visible.then_some(active)
            }
            None => None,
        };
        // Observation never grants startup/recovery authority. Admission and
        // the existing daemon/coordinator owner alone start accepted work.
        return Ok(active);
    }

    #[cfg(not(feature = "server"))]
    {
        let _ = chat_id;
        Ok(None)
    }
}

#[post("/api/agent/workers", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn inspect_workers(
    chat_id: i64,
) -> Result<kanto_contracts::runs::workers::WorkerTree, ServerFnError> {
    #[cfg(feature = "server")]
    {
        use kanto_runtime::runs::workers::{inspect, InspectError};
        if !principal.is_admin() {
            return Err(worker_inspection_error(InspectError::Forbidden));
        }
        let store = crate::resources::store()
            .await
            .map_err(|_| worker_inspection_error(InspectError::Unavailable))?;
        crate::conversations::access::authorize_chat(&store.database, &principal, chat_id).await?;
        inspect(&store.database, principal.user_id(), chat_id)
            .await
            .map_err(worker_inspection_error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = chat_id;
        unreachable!("generated client invokes backend")
    }
}

#[cfg(feature = "server")]
fn worker_inspection_error(error: kanto_runtime::runs::workers::InspectError) -> ServerFnError {
    use kanto_runtime::runs::workers::InspectError::*;
    let (code, message) = match error {
        InvalidChat => (400, "Choose a saved chat."),
        Forbidden => (403, "Worker access is not authorized."),
        Unavailable => (503, "Workers are temporarily unavailable."),
    };
    ServerFnError::ServerError {
        code,
        message: message.into(),
        details: None,
    }
}

/// Runs across every chat the caller may see, newest first, for a time window.
#[post("/api/runs/list", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn list_runs(
    request: kanto_contracts::runs::history::RunListRequest,
) -> Result<kanto_contracts::runs::history::RunPage, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let store = crate::resources::store().await.map_err(server_error)?;
        kanto_runtime::runs::history::list(&store.database, &principal, request)
            .await
            .map_err(run_history_error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = request;
        unreachable!("the generated client invokes the backend")
    }
}

#[post("/api/runs/active-chats", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn active_run_chats() -> Result<Vec<i64>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        use kanto_runtime::runs::history::Failure;
        let store = crate::resources::store().await.map_err(server_error)?;
        return kanto_runtime::runs::history::active_chats(&store.database, &principal)
            .await
            .map_err(|failure| ServerFnError::ServerError {
                code: match failure {
                    Failure::Forbidden => 403,
                    _ => 503,
                },
                message: failure.to_string(),
                details: None,
            });
    }
    #[cfg(not(feature = "server"))]
    unreachable!("the generated client invokes the backend")
}

#[post("/api/runs/active-roots", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn list_active_root_runs(
    request: kanto_contracts::runs::history::RunListRequest,
) -> Result<kanto_contracts::runs::history::RunPage, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let store = crate::resources::store().await.map_err(server_error)?;
        kanto_runtime::runs::history::list_active_roots(&store.database, &principal, request)
            .await
            .map_err(run_history_error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = request;
        unreachable!("generated client invokes backend")
    }
}

#[cfg(feature = "server")]
fn run_history_error(failure: kanto_runtime::runs::history::Failure) -> ServerFnError {
    use kanto_runtime::runs::history::Failure;
    ServerFnError::ServerError {
        code: match failure {
            Failure::Invalid(_) => 400,
            Failure::Forbidden => 403,
            Failure::Unavailable => 503,
        },
        message: failure.to_string(),
        details: None,
    }
}

#[post("/api/agent/run/inspect", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn inspect_agent_run(
    run_id: String,
) -> Result<Option<AgentRunInspection>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        if !principal.is_admin() {
            return Err(ServerFnError::ServerError {
                message: "Run access is not authorized.".into(),
                code: 403,
                details: None,
            });
        }
        let store = crate::resources::store().await.map_err(server_error)?;
        if !kanto_runtime::tasks::run_in_scope(&store.database, &principal, &run_id)
            .await
            .map_err(server_error)?
        {
            return Ok(None);
        }
        return visible_run(&store.database, &principal, &run_id).await;
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = run_id;
        unreachable!("the generated client invokes the backend")
    }
}

#[post("/api/agent/run/cancel", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn cancel_agent_run(run_id: String) -> Result<(), ServerFnError> {
    #[cfg(feature = "server")]
    {
        let resources = run_context().await?;
        if !caller.runtime_matches(&resources) {
            return Err(ServerFnError::new("Run access is not authorized."));
        }
        let changed = kanto_runtime::runs::cancellation::request_cancellation_by(&caller, &run_id)
            .await
            .map_err(server_error)?;
        if !changed {
            return Ok(());
        }
        let context = resources.run_context();
        kanto_runtime::runs::coordinator::ensure_run_started(&context, &run_id)
            .await
            .map_err(server_error)?;
        return Ok(());
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = run_id;
        unreachable!("the generated client invokes the backend")
    }
}

/// Literal paths match contracts::daemon::observation. No legacy fallback.
#[post("/api/v3/agent/run/snapshot", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>, caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn exact_run_snapshot(run_id: String) -> Result<ActiveAgentRun, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let resources = run_context().await?;
        if caller.principal() != &*principal
            || run_id.is_empty()
            || run_id.len() > 256
            || run_id.chars().any(char::is_control)
        {
            return Err(ServerFnError::new("Run observation is not authorized."));
        }
        return kanto_runtime::runs::observation::snapshot(&resources, &caller, &run_id)
            .await
            .map_err(server_error);
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = run_id;
        unreachable!("the generated client invokes the backend")
    }
}

#[post("/api/v3/agent/run/stream", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>, caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn stream_agent_run(
    run_id: String,
    after_sequence: i64,
) -> Result<JsonStream<SequencedAgentEvent>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let resources = run_context().await?;
        if caller.principal() != &*principal
            || after_sequence < 0
            || run_id.is_empty()
            || run_id.len() > 256
            || run_id.chars().any(char::is_control)
        {
            return Err(ServerFnError::new("Run observation is not authorized."));
        }
        let reader = kanto_runtime::runs::observation::retain(&resources, &caller, &run_id)
            .await
            .map_err(server_error)?;
        // Pull-driven, one committed event at a time. There is no detached
        // producer/unbounded queue and observation never starts/restarts work.
        // SAME pre-stop reader survives owned terminal drain, not revocation.
        let lifecycle = resources.handles.lifecycle.clone();
        let changes = resources.store.database.signals().subscribe_run(&run_id);
        let facts = futures_util::stream::unfold(
            (reader, changes, after_sequence),
            move |(reader, mut changes, cursor)| {
                let lifecycle = lifecycle.clone();
                async move {
                    loop {
                        let observed = match reader.next(cursor).await {
                            Ok(observed) => observed,
                            // A failed/revoked reader is NOT a durable AgentEvent
                            // error or execution failure. EOF without a committed
                            // terminal fact remains interrupted/unknown to clients.
                            Err(_) => return None,
                        };
                        if let Some(event) = observed.event {
                            let next = event.sequence;
                            return Some((event, (reader, changes, next)));
                        }
                        if kanto_runtime::runs::lifecycle::is_terminal(observed.status) {
                            return None;
                        }
                        // Queued work has no attempt to drain, so a stopping runtime
                        // closes this body now. Started work keeps draining to its
                        // terminal fact.
                        if observed.status == RunLifecycleState::Queued && lifecycle.is_stopping() {
                            return None;
                        }
                        // Recheck the caller and durable cursor after this
                        // run changes or the heartbeat expires.
                        tokio::select! {
                            _ = changes.changed() => {},
                            _ = tokio::time::sleep(Duration::from_secs(1)) => {},
                            _ = lifecycle.wait_for_stop(),
                                if observed.status == RunLifecycleState::Queued => {},
                        }
                    }
                }
            },
        );
        return Ok(JsonStream::new(facts));
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = (run_id, after_sequence);
        unreachable!("the generated client invokes the backend")
    }
}
