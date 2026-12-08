//! Authenticated chat-owned background command controls.
#[cfg(feature = "server")]
use crate::auth::http::ContinuationAuthority;
#[cfg(feature = "server")]
use dioxus::server::axum::Extension;
use dioxus::{fullstack::JsonStream, prelude::*};
use kanto_contracts::tools::project::{BackgroundJob, JobOutput, JobOutputRequest};
#[cfg(feature = "server")]
use kanto_runtime::identity::Principal;

#[post("/api/conversations/jobs", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn list_background_jobs(
    chat_id: i64,
    before: Option<String>,
) -> Result<Vec<BackgroundJob>, ServerFnError> {
    #[cfg(all(feature = "server", target_os = "linux"))]
    {
        let resources =
            crate::resources::current().map_err(|e| ServerFnError::new(e.to_string()))?;
        kanto_runtime::execution::command::jobs::list(
            &resources.store.database,
            &principal,
            chat_id,
            before.as_deref(),
        )
        .await
        .map_err(|_| ServerFnError::ServerError {
            code: 403,
            message: "Background commands are not authorized for this chat.".into(),
            details: None,
        })
    }
    #[cfg(not(all(feature = "server", target_os = "linux")))]
    {
        let _ = (chat_id, before);
        Err(ServerFnError::new(
            "Background commands are unavailable on this runtime.",
        ))
    }
}

#[post("/api/conversations/jobs/stop", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn stop_background_job(chat_id: i64, job_id: String) -> Result<JobOutput, ServerFnError> {
    #[cfg(all(feature = "server", target_os = "linux"))]
    {
        let resources =
            crate::resources::current().map_err(|e| ServerFnError::new(e.to_string()))?;
        use kanto_runtime::execution::command::jobs;
        jobs::stop(&resources, &caller, chat_id, &job_id)
            .await
            .map_err(|error| {
                if let Some(refusal) = error.downcast_ref::<jobs::JobForbidden>() {
                    ServerFnError::ServerError {
                        code: 403,
                        message: refusal.to_string(),
                        details: None,
                    }
                } else {
                    ServerFnError::new(error.to_string())
                }
            })
    }
    #[cfg(not(all(feature = "server", target_os = "linux")))]
    {
        let _ = (chat_id, job_id);
        Err(ServerFnError::new(
            "Background commands are unavailable on this runtime.",
        ))
    }
}

#[post("/api/conversations/jobs/output/stream", principal: Extension<Principal>, authority: Extension<ContinuationAuthority>)]
pub async fn stream_background_job_output(
    request: JobOutputRequest,
) -> Result<JsonStream<JobOutput>, ServerFnError> {
    #[cfg(all(feature = "server", target_os = "linux"))]
    {
        use kanto_runtime::execution::command::jobs;
        if !request.is_valid() {
            return Err(ServerFnError::ServerError {
                code: 400,
                message: "Invalid background command output request.".into(),
                details: None,
            });
        }
        let resources =
            crate::resources::current().map_err(|error| ServerFnError::new(error.to_string()))?;
        let forbidden = || ServerFnError::ServerError {
            code: 403,
            message: "Background command output is not authorized.".into(),
            details: None,
        };
        authority.revalidate().await.map_err(|_| forbidden())?;
        jobs::authorize_job(
            &resources.store.database,
            &principal,
            request.chat_id,
            &request.job_id,
        )
        .await
        .map_err(|_| forbidden())?;

        let offset = request.after_offset;
        let events = futures_util::stream::unfold(
            Some((resources, principal.0, authority.0, request, offset)),
            |state| async move {
                let (resources, principal, authority, request, offset) = state?;
                let output = tokio::select! {
                    () = resources.handles.lifecycle.wait_for_stop() => return None,
                    result = async {
                        authority.revalidate().await?;
                        let output = jobs::read_owned(
                            &resources, &principal, request.chat_id, &request.job_id, offset,
                        ).await?;
                        authority.revalidate().await?;
                        Ok::<_, anyhow::Error>(output)
                    } => result.ok()?,
                };
                let next_offset = output.next_offset;
                // Running frames also act as a heartbeat. A terminal frame ends
                // the stream; disconnect never stops the command.
                let next = (output.status == "running").then_some((
                    resources,
                    principal,
                    authority,
                    request,
                    Some(next_offset),
                ));
                Some((output, next))
            },
        );
        Ok(JsonStream::new(events))
    }
    #[cfg(all(feature = "server", not(target_os = "linux")))]
    {
        let _ = (principal, authority, request);
        Err(ServerFnError::new(
            "Background commands are unavailable on this runtime.",
        ))
    }
    #[cfg(not(feature = "server"))]
    unreachable!("client calls verified background command ingress")
}

#[cfg(all(test, feature = "server", target_os = "linux"))]
mod tests;
