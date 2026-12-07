//! Owns the in-process API connection used while server-rendering the shared graphical app.
//! `attach` captures the authenticated router for render requests, and
//! `in_process_connection` forwards calls and session cookies through that router.
//! It does not bypass authentication or read storage directly; API guards verify
//! every call and runtime domain modules perform the requested work.

use dioxus::fullstack::FullstackContext;
use dioxus::server::axum::{
    self,
    body::{Body, BodyDataStream, Bytes},
    http::{header, HeaderValue, Method, Request},
    Router,
};
use futures_util::StreamExt;
use kanto_api::auth::http::{browser_session_binding, HttpState};
use kanto_client::connection::ClientError;
use kanto_client::in_process::{InProcessBody, InProcessConnection};
use kanto_client::service::{check_response_body, Body as ClientBody, Deadline};
use kanto_runtime::identity::Principal;
use serde_json::Value;
use std::future::Future;
use tokio::time::{timeout_at, Instant};
use tower::ServiceExt;

struct ResponseBody(BodyDataStream);

impl ClientBody<Bytes> for ResponseBody {
    async fn chunk(&mut self) -> Result<Option<Bytes>, ClientError> {
        self.0
            .next()
            .await
            .map(|chunk| chunk.map_err(|_| ClientError::Offline))
            .transpose()
    }
}

/// Authenticated router captured for request-scoped in-process dispatch.
#[derive(Clone)]
pub(crate) struct InProcessRouter(Router);

/// Install the request extension that lets SSR composition reach the router.
/// The captured router excludes this layer, so dispatch re-runs the real gate.
pub(crate) fn attach(app: Router) -> Router {
    let in_process = InProcessRouter(app.clone());
    app.layer(axum::Extension(in_process))
}

/// Build the connection for the current render request. Every call carries the
/// forwarded credential and the expected runtime/principal/session labels; no
/// canonical state is read here and no principal captured at render start is
/// accepted without the gate re-authenticating the actual session.
pub fn in_process_connection() -> Result<InProcessConnection, ClientError> {
    let context = FullstackContext::current().ok_or(ClientError::Offline)?;
    let router = context
        .extension::<InProcessRouter>()
        .ok_or(ClientError::Offline)?;
    let state = context
        .extension::<HttpState>()
        .ok_or(ClientError::Offline)?;
    let principal = context.extension::<Principal>();
    let (host, cookies, session) = {
        let parts = context.parts_mut();
        let session = browser_session_binding(&parts.headers)
            .map_err(|_| ClientError::Unauthorized)?
            .map(|binding| HeaderValue::from_str(&binding))
            .transpose()
            .map_err(|_| ClientError::InvalidRequest)?;
        (
            parts.headers.get(header::HOST).cloned(),
            parts
                .headers
                .get_all(header::COOKIE)
                .iter()
                .cloned()
                .collect::<Vec<_>>(),
            session,
        )
    };
    // A navigation GET may omit Host in synthetic fixtures; derive it from the
    // deployment origin so the gate still verifies a real same-origin request.
    let host = host
        .or_else(|| {
            state
                .origin()
                .split_once("://")
                .map(|(_, rest)| rest.split('/').next().unwrap_or_default())
                .filter(|host| !host.is_empty())
                .and_then(|host| HeaderValue::from_str(host).ok())
        })
        .ok_or(ClientError::Offline)?;
    let origin = HeaderValue::from_str(state.origin()).map_err(|_| ClientError::Offline)?;
    let runtime_id = HeaderValue::from_str(&state.runtime_id).map_err(|_| ClientError::Offline)?;
    let dispatch_context = context.clone();
    Ok(InProcessConnection::from_http_dispatch(
        principal
            .as_ref()
            .map(|principal| principal.user_id().to_owned()),
        move |method: &str, path: &str, body: Value, deadline: Deadline| {
            let method =
                Method::from_bytes(method.as_bytes()).map_err(|_| ClientError::InvalidRequest);
            let router = router.clone();
            let principal = principal.clone();
            let host = host.clone();
            let origin = origin.clone();
            let runtime_id = runtime_id.clone();
            let cookies = cookies.clone();
            let session = session.clone();
            let context = dispatch_context.clone();
            let path = path.to_owned();
            Box::pin(async move {
                let expires = match deadline {
                    Deadline::Unary(limit) => Some(Instant::now() + limit),
                    Deadline::Stream => None,
                };
                let payload = serde_json::to_vec(&body).map_err(|_| ClientError::InvalidRequest)?;
                let mut request = Request::builder()
                    .method(method?)
                    .uri(path)
                    .header("host", host)
                    .header("origin", origin)
                    .header("content-type", "application/json")
                    .body(Body::from(payload))
                    .map_err(|_| ClientError::InvalidRequest)?;
                for cookie in cookies {
                    request.headers_mut().append(header::COOKIE, cookie);
                }
                request.headers_mut().insert("x-kanto-runtime", runtime_id);
                if let Some(principal) = principal {
                    request
                        .headers_mut()
                        .insert("x-kanto-principal", principal_header(&principal)?);
                }
                if let Some(session) = session {
                    request.headers_mut().insert("x-kanto-session", session);
                }
                // Browser sessions stay cookie-backed: the dispatched router runs its
                // real authentication gate for this request, re-checking the forwarded
                // credential and current grants on every dispatch. No in-process
                // verified-device bypass is attached here, so a revoked, expired or
                // logged-out session fails closed instead of reusing the principal
                // captured at render start.
                let response = before_deadline(expires, router.0.oneshot(request))
                    .await?
                    .map_err(|_| ClientError::Offline)?;
                // Login/setup responses commit cookies on the SSR response, exactly
                // as the browser transport commits them through the cookie store.
                for value in response.headers().get_all(header::SET_COOKIE) {
                    context.add_response_header(header::SET_COOKIE, value.clone());
                }
                let (parts, body) = response.into_parts();
                let mut body = ResponseBody(body.into_data_stream());
                let check = check_response_body(
                    parts.status.as_u16(),
                    parts
                        .headers
                        .get(header::CONTENT_TYPE)
                        .and_then(|value| value.to_str().ok()),
                    matches!(deadline, Deadline::Stream),
                    &mut body,
                );
                before_deadline(expires, check).await??;
                Ok(InProcessBody::from_stream(futures_util::stream::unfold(
                    Some(body),
                    move |body| async move {
                        let mut body = body?;
                        match before_deadline(expires, body.chunk()).await {
                            Ok(Ok(Some(bytes))) => Some((Ok(bytes.to_vec()), Some(body))),
                            Ok(Ok(None)) => None,
                            Ok(Err(error)) | Err(error) => Some((Err(error), None)),
                        }
                    },
                )))
            })
        },
    ))
}

fn principal_header(principal: &Principal) -> Result<HeaderValue, ClientError> {
    HeaderValue::from_str(principal.user_id()).map_err(|_| ClientError::InvalidRequest)
}

async fn before_deadline<T>(
    expires: Option<Instant>,
    operation: impl Future<Output = T>,
) -> Result<T, ClientError> {
    match expires {
        Some(expires) if Instant::now() >= expires => Err(ClientError::Offline),
        Some(expires) => timeout_at(expires, operation)
            .await
            .map_err(|_| ClientError::Offline),
        None => Ok(operation.await),
    }
}

// The fixtures make owner-only folders the Unix way.
#[cfg(all(test, unix))]
mod tests;
