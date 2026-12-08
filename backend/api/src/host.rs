//! Assembles authenticated HTTP routes, static assets and optional server-rendered pages.
//! `ssr_frontend` and `headless_frontend` choose presentation, `router_with`
//! attaches supplied services and runtime resources, and `http_security` sets origin policy.
//! It does not open canonical storage or own the executor's lifetime; daemon
//! startup supplies those resources.

use crate::{auth::http::HttpState, resources::RuntimeResources};
use dioxus::server::{
    axum::{
        self,
        extract::DefaultBodyLimit,
        http::StatusCode,
        middleware,
        routing::{any, get, post, put},
        Router,
    },
    DioxusRouterExt, FullstackState, ServeConfig,
};
use kanto_contracts::daemon::MAX_APPLICATION_BODY;
use std::{net::SocketAddr, path::Path};

mod admission;
#[cfg(target_os = "linux")]
pub(crate) mod harness_mcp;
pub mod model_serving;
/// Route an external engine uses to reach Kanto's tools.
pub const ENGINE_MCP_PATH: &str = "/api/harness_mcp/mcp";

#[cfg(unix)]
mod language;
#[cfg(unix)]
pub use language::LanguageRuntime;

/// Keep static services distinct from application routes, including the SSR fallback.
/// Axum deliberately omits MatchedPath for nest_service, so it cannot identify assets.
pub struct Frontend {
    application: Router,
    assets: Router,
}

pub fn ssr_frontend(app: fn() -> dioxus::prelude::Element) -> Frontend {
    Frontend {
        application: Router::new()
            .serve_api_application(ServeConfig::new(), app)
            .route_layer(middleware::from_fn(admission::decode)),
        assets: Router::new()
            .serve_static_assets()
            .with_state(FullstackState::headless()),
    }
}

pub fn headless_frontend() -> Frontend {
    Frontend {
        application: Router::new()
            .register_server_functions()
            .route_layer(middleware::from_fn(admission::decode))
            .with_state(FullstackState::headless())
            .route(
                "/",
                get(|| async { "Kanto Bot runtime. Use a Kanto client to connect." }),
            ),
        assets: Router::new(),
    }
}

pub fn router(frontend: Frontend, resources: RuntimeResources, security: HttpState) -> Router {
    router_with(frontend, resources, security, Router::new())
}

pub fn router_with(
    frontend: Frontend,
    resources: RuntimeResources,
    security: HttpState,
    services: Router,
) -> Router {
    #[cfg(target_os = "linux")]
    let frontend = Frontend {
        application: frontend.application.merge(harness_mcp::router()),
        assets: frontend.assets,
    };
    let application = frontend
        .application
        .merge(crate::compatibility::router(resources.store.clone()))
        .merge(services)
        .route(
            "/api/settings/mcp/save",
            post(crate::mcp_settings::save_mcp_settings),
        )
        .route(
            "/media/attachments/{runtime}/{session}/{project}/{id}",
            get(crate::attachments::media::serve),
        )
        .route(
            "/api/bots/asks/{id}",
            axum::routing::post(crate::bots::answer_ask),
        )
        .route("/health", get(|| async { "ok" }))
        .route(
            "/api/chats/{id}/read",
            put(crate::conversations::read::mark_read),
        )
        .route(
            "/api/projects/access",
            get(crate::projects::access::read).put(crate::projects::access::save),
        )
        .route(
            "/api/chats/{id}/steer",
            post(crate::conversations::steering::steer_chat),
        )
        .route(
            kanto_contracts::daemon::admission::SUBMIT_COMPOSER,
            post(crate::agent_runtime::submissions::submit_original_composer),
        )
        .route(
            kanto_contracts::daemon::admission::SEND_UNSENT,
            post(crate::agent_runtime::submissions::send_unsent_message),
        )
        .route(
            "/api/agent/run/question/dismiss",
            post(crate::agent_runtime::questions::dismiss_question),
        )
        .route(
            "/api/runs/{id}/resume-at-reset",
            put(crate::agent_runtime::resume::set_at_reset),
        )
        .route(
            "/api/runs/{id}/resume",
            post(crate::agent_runtime::resume::on_account),
        )
        // Unknown API methods must not enter the frontend's GET-only/SSR
        // fallback (which otherwise produces 405 before the API gate runs).
        // Static registered routes retain precedence and their real handlers.
        .route(
            "/api/{*unregistered}",
            any(|| async { StatusCode::NOT_FOUND }),
        )
        .layer(DefaultBodyLimit::max(MAX_APPLICATION_BODY))
        .layer(middleware::from_fn_with_state(
            security.clone(),
            crate::auth::http::gate,
        ))
        // The gate captures revocable account/connector caller proof from this
        // SAME owner before any decoder or handler. This handle grants nothing.
        .layer(axum::Extension(resources));
    application.merge(frontend.assets.layer(middleware::from_fn_with_state(
        security,
        crate::auth::http::asset_gate,
    )))
}

/// Origin and development-proxy policy for authenticated ingress. The daemon
/// launches with an explicit listener address; this never reads an untrusted
/// Forwarded/X-Forwarded-* header.
pub fn http_security(
    store: &kanto_runtime::storage::installed::DurableStore,
    data_dir: &Path,
    listener: SocketAddr,
    configured_origin: Option<String>,
    development_proxy: Option<SocketAddr>,
) -> anyhow::Result<(HttpState, String)> {
    // Pinned dx rewrites Host to the private listener, but preserves the browser
    // Origin. These two addresses come from launcher configuration, never from
    // spoofable Forwarded/X-Forwarded-* or x-proxied-by-dioxus headers.
    let development_proxy = development_proxy.filter(|proxy| {
        listener.ip().is_loopback() && proxy.ip().is_loopback() && proxy.port() != 0
    });
    let origin = configured_origin
        .unwrap_or_else(|| format!("http://{}", development_proxy.unwrap_or(listener)));
    let mut security = HttpState::new(store, data_dir.to_owned(), &origin)?;
    if development_proxy.is_some() {
        security.policy.allow_development_proxy(listener)?;
    }
    let origin = security.origin().to_owned();
    Ok((security, origin))
}

#[cfg(test)]
mod tests;
