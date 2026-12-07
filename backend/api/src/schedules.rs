//! Exposes scheduled-prompt configuration, timezone resolution and occurrence activity.
//! `list_schedules`, `save_schedule`, `resolve_schedule_time`, `run_schedule_now`,
//! and `schedule_activity` call the runtime with the verified user.
//! It does not run timers or execute scheduled prompts;
//! `kanto_runtime::schedules` owns timing and normal tasks and runs execute the work.
use dioxus::prelude::*;
use kanto_contracts::schedules::*;

#[post("/api/settings/schedules/list", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn list_schedules(
    after: Option<String>,
    filter: Option<ScheduleListFilter>,
) -> Result<SchedulePage, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let store = crate::resources::store().await.map_err(error)?;
        kanto_runtime::schedules::list(&store.database, &principal, after, filter)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = (after, filter);
        unreachable!("generated transport")
    }
}
#[post("/api/settings/schedules/upcoming", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn upcoming_schedules() -> Result<Vec<UpcomingSchedule>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let store = crate::resources::store().await.map_err(error)?;
        kanto_runtime::schedules::upcoming(&store.database, &principal)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("generated transport")
}

#[post("/api/settings/schedules/load", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn load_schedule(id: String) -> Result<ScheduleView, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let store = crate::resources::store().await.map_err(error)?;
        kanto_runtime::schedules::load(&store.database, &principal, id)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = id;
        unreachable!("generated transport")
    }
}
#[post("/api/settings/schedules/resolve-time", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn resolve_schedule_time(
    request: ResolveScheduleTime,
) -> Result<ResolvedScheduleTime, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let store = crate::resources::store().await.map_err(error)?;
        kanto_runtime::schedules::resolve_time(&store.database, &principal, request)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = request;
        unreachable!("generated transport")
    }
}
#[post("/api/settings/schedules/operation-id", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn schedule_operation_id() -> Result<String, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let store = crate::resources::store().await.map_err(error)?;
        kanto_runtime::schedules::allocate_id(&store.database, &principal)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    {
        unreachable!("generated transport")
    }
}
#[post("/api/settings/schedules/save", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn save_schedule(request: SaveSchedule) -> Result<ScheduleView, ServerFnError> {
    #[cfg(feature = "server")]
    {
        kanto_runtime::schedules::save(&caller, request)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = request;
        unreachable!("generated transport")
    }
}
#[post("/api/settings/schedules/pause", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn pause_schedule(request: PauseSchedule) -> Result<ScheduleView, ServerFnError> {
    #[cfg(feature = "server")]
    {
        kanto_runtime::schedules::pause(&caller, request)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = request;
        unreachable!("generated transport")
    }
}
#[post("/api/settings/schedules/retire", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn retire_schedule(request: ScheduleMutation) -> Result<ScheduleView, ServerFnError> {
    #[cfg(feature = "server")]
    {
        kanto_runtime::schedules::retire(&caller, request)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = request;
        unreachable!("generated transport")
    }
}
#[post("/api/settings/schedules/run-now", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn run_schedule_now(request: RunScheduleNow) -> Result<OccurrenceView, ServerFnError> {
    #[cfg(feature = "server")]
    {
        kanto_runtime::schedules::run_now(&caller, request)
            .await
            .map_err(run_now_error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = request;
        unreachable!("generated transport")
    }
}
#[post("/api/settings/schedules/decide", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn decide_schedule_occurrence(
    request: DecideScheduleOccurrence,
) -> Result<OccurrenceView, ServerFnError> {
    #[cfg(feature = "server")]
    {
        kanto_runtime::schedules::decide_occurrence(&caller, request)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = request;
        unreachable!("generated transport")
    }
}

#[post("/api/settings/schedules/activity", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn schedule_activity(
    id: String,
    before: Option<i64>,
) -> Result<OccurrencePage, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let store = crate::resources::store().await.map_err(error)?;
        kanto_runtime::schedules::activity(&store.database, &principal, id, before)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = (id, before);
        unreachable!("generated transport")
    }
}
#[post("/api/settings/schedules/support", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn schedule_support() -> Result<ScheduleSupport, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let store = crate::resources::store().await.map_err(error)?;
        kanto_runtime::schedules::load_support(&store.database, &principal)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    {
        unreachable!("generated transport")
    }
}
#[cfg(feature = "server")]
fn run_now_error(source: anyhow::Error) -> ServerFnError {
    use kanto_runtime::schedules::Failure;

    let (code, message) = match source.downcast_ref::<Failure>() {
        Some(Failure::Conflict) => (409, "The schedule changed. Reload before running it."),
        Some(_) => return error(source),
        None => (
            503,
            "Couldn't confirm the schedule run. Check its activity before trying again.",
        ),
    };
    ServerFnError::ServerError {
        code,
        message: message.into(),
        details: None,
    }
}

#[cfg(feature = "server")]
fn error(error: anyhow::Error) -> ServerFnError {
    use kanto_runtime::schedules::Failure;
    let (code,message)=match error.downcast_ref::<Failure>() {
        Some(Failure::Conflict)=>(409,error.to_string()),
        Some(Failure::Invalid(_))=>(400,error.to_string()),
        Some(Failure::Unavailable)=>(403,"You can't use this schedule.".into()),
        Some(Failure::Unsupported(_))=>(422,error.to_string()),
        None=>(503,"Couldn't confirm the schedule change. Your edits were kept; reload before trying again.".into()),
    };
    ServerFnError::ServerError {
        code,
        message,
        details: None,
    }
}
