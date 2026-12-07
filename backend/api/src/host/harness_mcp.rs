//! HTTP framing only. Runtime owns capability, original run/physical authority
//! and the private observation queue/scoped MCP executor. No public issuance.
use super::{axum, Router, RuntimeResources, ENGINE_MCP_PATH};
use axum::{
    body::to_bytes,
    extract::{Extension, Request},
    http::{Method, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
    routing::post,
    Json,
};
use kanto_runtime::harness_mcp::http::{McpRequestProof, MCP_BODY_LIMIT, MCP_PROTOCOL_VERSION};
use std::time::Duration;

pub(super) fn router() -> Router {
    Router::new().route(ENGINE_MCP_PATH, post(receive_mcp))
}

/// Called by the ordinary application auth gate AFTER deployment origin/Host/
/// CSRF policy, with one strictly decoded bearer credential. Cookie/account
/// login and VerifiedDevice never substitute for either engine capability.
pub(crate) async fn gate(mut request: Request, next: Next, token: String) -> Response {
    if request.uri().query().is_some() {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let Some(resources) = request.extensions().get::<RuntimeResources>().cloned() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    match request.uri().path() {
        ENGINE_MCP_PATH => {
            let proof = match resources
                .handles
                .engine_plugins
                .authorize_mcp(&resources, &token)
                .await
            {
                Ok(proof) => proof,
                Err(_) => return StatusCode::UNAUTHORIZED.into_response(),
            };
            request.extensions_mut().remove::<McpRequestProof>();
            request.extensions_mut().insert(proof);
        }
        _ => return StatusCode::NOT_FOUND.into_response(),
    }
    if request.method() != Method::POST {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    next.run(request).await
}
fn json_content(request: &Request) -> bool {
    let content = request
        .headers()
        .get_all("content-type")
        .iter()
        .collect::<Vec<_>>();
    content.len() == 1
        && content[0].to_str().is_ok_and(|value| {
            value
                .split(';')
                .next()
                .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("application/json"))
        })
}
fn accepts(request: &Request, media: &str) -> bool {
    request.headers().get_all("accept").iter().any(|header| {
        header.to_str().is_ok_and(|value| {
            value.split(',').any(|part| {
                let mut fields = part.trim().split(';');
                fields
                    .next()
                    .is_some_and(|kind| kind.trim().eq_ignore_ascii_case(media))
                    && fields.all(|parameter| match parameter.trim().split_once('=') {
                        Some((key, value)) if key.trim().eq_ignore_ascii_case("q") => value
                            .trim()
                            .parse::<f32>()
                            .is_ok_and(|q| q > 0.0 && q <= 1.0),
                        _ => true,
                    })
            })
        })
    })
}
async fn receive_mcp(Extension(proof): Extension<McpRequestProof>, request: Request) -> Response {
    if !json_content(&request) {
        return StatusCode::UNSUPPORTED_MEDIA_TYPE.into_response();
    }
    let sessions = request
        .headers()
        .get_all("mcp-session-id")
        .iter()
        .collect::<Vec<_>>();
    let versions = request
        .headers()
        .get_all("mcp-protocol-version")
        .iter()
        .collect::<Vec<_>>();
    if sessions.len() > 1 || versions.len() > 1 {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let session = match sessions.first() {
        Some(header) => match header.to_str() {
            Ok(value) => Some(value.to_owned()),
            Err(_) => return StatusCode::BAD_REQUEST.into_response(),
        },
        None => None,
    };
    if versions
        .first()
        .is_some_and(|value| value.to_str().ok() != Some(MCP_PROTOCOL_VERSION))
        || (session.is_some() && versions.is_empty())
    {
        return StatusCode::BAD_REQUEST.into_response();
    }
    // MCP 2025-11-25 POST clients must support BOTH possible response types,
    // even when this scoped server chooses one JSON response and no SSE GET.
    if !accepts(&request, "application/json") || !accepts(&request, "text/event-stream") {
        return StatusCode::NOT_ACCEPTABLE.into_response();
    }
    let Ok(reserved) = proof.reserve_request(session.as_deref()).await else {
        return (StatusCode::CONFLICT, "The MCP request isn't available.").into_response();
    };
    let bytes = tokio::select! {
        biased;
        _=proof.wait_for_close()=>return (StatusCode::CONFLICT,"The MCP connection closed before the request was confirmed.").into_response(),
        body=tokio::time::timeout(
            Duration::from_secs(10),
            to_bytes(request.into_body(), MCP_BODY_LIMIT - 1),
        )=>match body {
            Ok(Ok(bytes)) => bytes,
            Ok(Err(_)) => return StatusCode::PAYLOAD_TOO_LARGE.into_response(),
            Err(_) => return StatusCode::REQUEST_TIMEOUT.into_response(),
        },
    };
    let received = reserved.receive(&bytes, session.as_deref());
    drop(bytes);
    match received.await {
        Ok(received) => {
            let mut response = match received.payload {
                Some(payload) => Json(payload).into_response(),
                None => StatusCode::ACCEPTED.into_response(),
            };
            if let Some(session) = received.session_id {
                let Ok(session) = session.parse() else {
                    return StatusCode::INTERNAL_SERVER_ERROR.into_response();
                };
                response.headers_mut().insert("mcp-session-id", session);
            }
            response
        }
        Err(_) => (StatusCode::CONFLICT, "The MCP request isn't available.").into_response(),
    }
}
