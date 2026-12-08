//! Exposes saved provider pools, model aliases, readiness checks and routing activity.
//! `list_provider_pools`, `save_provider_pool`, `preflight_provider_pool` and
//! `provider_pool_activity` pass the verified user to runtime pool operations.
//! It does not choose request routes or substitute models;
//! `kanto_runtime::providers::pools` owns routing and account-access rules.
use dioxus::prelude::*;
use kanto_contracts::providers::pools::*;

#[post("/api/provider/pools/list", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn list_provider_pools(request: ListPools) -> Result<PoolPage, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let store = crate::resources::store().await.map_err(public_error)?;
        kanto_runtime::providers::pools::list(&store.database, principal.user_id(), request)
            .await
            .map_err(public_error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = request;
        unreachable!("generated authenticated transport")
    }
}
#[post("/api/provider/pools/load", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn load_provider_pool(pool_id: String) -> Result<PoolView, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let store = crate::resources::store().await.map_err(public_error)?;
        kanto_runtime::providers::pools::load(&store.database, principal.user_id(), &pool_id)
            .await
            .map_err(public_error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = pool_id;
        unreachable!("generated authenticated transport")
    }
}
#[post("/api/provider/pools/save", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn save_provider_pool(request: SavePool) -> Result<PoolView, ServerFnError> {
    #[cfg(feature = "server")]
    {
        kanto_runtime::providers::pools::save(&caller, request)
            .await
            .map_err(public_error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = request;
        unreachable!("generated authenticated transport")
    }
}
#[post("/api/provider/pools/retire", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn retire_provider_pool(request: PoolRevision) -> Result<PoolView, ServerFnError> {
    #[cfg(feature = "server")]
    {
        kanto_runtime::providers::pools::retire(&caller, request)
            .await
            .map_err(public_error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = request;
        unreachable!("generated authenticated transport")
    }
}
#[post("/api/provider/pools/duplicate", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn duplicate_provider_pool(request: DuplicatePool) -> Result<PoolView, ServerFnError> {
    #[cfg(feature = "server")]
    {
        kanto_runtime::providers::pools::duplicate(&caller, request)
            .await
            .map_err(public_error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = request;
        unreachable!("generated authenticated transport")
    }
}
#[post("/api/provider/pools/preflight", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn preflight_provider_pool(
    request: PreflightPool,
) -> Result<PoolPreflight, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let store = crate::resources::store().await.map_err(public_error)?;
        kanto_runtime::providers::pools::preflight(&store.database, principal.user_id(), request)
            .await
            .map_err(public_error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = request;
        unreachable!("generated authenticated transport")
    }
}

#[post("/api/provider/pools/activity", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn provider_pool_activity(
    request: PoolActivityRequest,
) -> Result<PoolActivityPage, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let store = crate::resources::store().await.map_err(public_error)?;
        kanto_runtime::providers::pools::activity(&store.database, principal.user_id(), request)
            .await
            .map_err(public_error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = request;
        unreachable!("generated authenticated transport")
    }
}
#[cfg(feature = "server")]
pub(crate) async fn activity_for(
    db: &kanto_runtime::storage::db::Database,
    principal: &kanto_runtime::identity::Principal,
    request: PoolActivityRequest,
) -> Result<PoolActivityPage, ServerFnError> {
    kanto_runtime::providers::pools::activity(db, principal.user_id(), request)
        .await
        .map_err(public_error)
}

// Supplied-resource helpers are also the authenticated Iroh/SSR assembly seam.
#[cfg(feature = "server")]
pub(crate) async fn list_for(
    db: &kanto_runtime::storage::db::Database,
    principal: &kanto_runtime::identity::Principal,
    request: ListPools,
) -> Result<PoolPage, ServerFnError> {
    kanto_runtime::providers::pools::list(db, principal.user_id(), request)
        .await
        .map_err(public_error)
}
#[cfg(feature = "server")]
pub(crate) async fn load_for(
    db: &kanto_runtime::storage::db::Database,
    principal: &kanto_runtime::identity::Principal,
    pool: &str,
) -> Result<PoolView, ServerFnError> {
    kanto_runtime::providers::pools::load(db, principal.user_id(), pool)
        .await
        .map_err(public_error)
}
#[cfg(feature = "server")]
pub(crate) async fn preflight_for(
    db: &kanto_runtime::storage::db::Database,
    principal: &kanto_runtime::identity::Principal,
    request: PreflightPool,
) -> Result<PoolPreflight, ServerFnError> {
    kanto_runtime::providers::pools::preflight(db, principal.user_id(), request)
        .await
        .map_err(public_error)
}
#[cfg(feature = "server")]
fn public_error(error: anyhow::Error) -> ServerFnError {
    use kanto_runtime::providers::pools::Failure;
    let (code, message) = match error.downcast_ref::<Failure>() {
        Some(Failure::Denied) => (403, "Pool or account is not authorized.".into()),
        Some(Failure::Conflict) => (409, error.to_string()),
        Some(Failure::Invalid(_)) => (400, error.to_string()),
        Some(
            Failure::Unavailable(_)
            | Failure::PoolBusy
            | Failure::NoRoutes(_)
            | Failure::RetryUnsafe,
        ) => (409, error.to_string()),
        None => (
            503,
            "Couldn't confirm the pool change. Your edits were kept; reload before trying again."
                .into(),
        ),
    };
    ServerFnError::ServerError {
        code,
        message,
        details: None,
    }
}
