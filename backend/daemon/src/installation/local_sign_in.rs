//! Sign-in for this computer's own user and one-time browser links. The private
//! socket proves the caller is the local user (see `private_socket`). No HTTP
//! header, Origin, Host or TCP connection can make a caller local, and an agent
//! command that reaches TCP gets only what any unauthenticated caller gets.
use super::private_socket::LocalIngress;
use dioxus::server::axum::{
    extract::{Extension, Query},
    http::{header, StatusCode},
    response::{Html, IntoResponse, Response},
    routing::get,
    Form, Json, Router,
};
use kanto_api::auth::{http::HttpState, session_response, LoginResponse};
use kanto_contracts::daemon::WebSignIn;
use kanto_runtime::identity::{Principal, SESSION_SECONDS};
use serde::Deserialize;

/// The OS login name labels the first owner. It is display text, never proof.
fn owner_name() -> String {
    // Windows names the signed-in account in USERNAME.
    ["USER", "LOGNAME", "USERNAME"]
        .iter()
        .find_map(|name| std::env::var(name).ok())
        .map(|name| name.trim().to_owned())
        .filter(|name| (2..=64).contains(&name.len()))
        .unwrap_or_else(|| "owner".into())
}

fn unavailable() -> StatusCode {
    StatusCode::SERVICE_UNAVAILABLE
}

/// Signs this computer's user in, creating the owner on first use. Refused unless
/// the caller came over the private socket.
pub(super) async fn local_session(
    Extension(security): Extension<HttpState>,
    local: Option<Extension<LocalIngress>>,
) -> Result<LoginResponse, StatusCode> {
    let _local = local.ok_or(StatusCode::NOT_FOUND)?;
    let identity = &security.identity;
    let now = kanto_platform::clock::unix_timestamp();
    let owner = match identity.owner_user_id().await.map_err(|_| unavailable())? {
        Some(owner) => owner,
        None => match identity
            .initialize_local_owner(&security.data_dir, &owner_name(), now)
            .await
        {
            Ok(owner) => owner,
            // A concurrent local start may have claimed the single owner first.
            Err(_) => identity
                .owner_user_id()
                .await
                .map_err(|_| unavailable())?
                .ok_or_else(unavailable)?,
        },
    };
    let session = identity
        .issue_session(&owner, now)
        .await
        .map_err(|_| unavailable())?;
    session_response(&security, session).map_err(|_| unavailable())
}

/// A one-time browser sign-in link for the caller's own (owner) session. Minted
/// only over the private socket, so a browser never gets one from TCP.
pub(super) async fn web_link(
    Extension(security): Extension<HttpState>,
    Extension(principal): Extension<Principal>,
    local: Option<Extension<LocalIngress>>,
) -> Result<Json<WebSignIn>, StatusCode> {
    let _local = local.ok_or(StatusCode::NOT_FOUND)?;
    let now = kanto_platform::clock::unix_timestamp();
    let token = security
        .identity
        .create_web_link(principal.user_id(), now)
        .await
        .map_err(|_| unavailable())?;
    Ok(Json(WebSignIn {
        url: format!("{}/api/auth/link?token={token}", security.origin()),
    }))
}

#[derive(Deserialize)]
struct LinkQuery {
    token: String,
}

pub(super) fn routes() -> Router {
    Router::new().route(
        "/api/auth/link",
        get(confirm_web_link).post(redeem_web_link),
    )
}

async fn confirm_web_link(Query(query): Query<LinkQuery>) -> Response {
    // Only URL-safe token characters are interpolated into the form.
    if query.token.len() != 43
        || !query
            .token
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
    {
        return link_refused();
    }
    let page = format!(
        r#"<!doctype html><meta charset="utf-8"><meta name="referrer" content="origin"><title>Kanto</title><form method="post" action="/api/auth/link"><input type="hidden" name="token" value="{}"><button type="submit">Sign in</button></form>"#,
        query.token,
    );
    ([(header::CACHE_CONTROL, "no-store")], Html(page)).into_response()
}

/// Only a form submission spends the link and creates a session.
async fn redeem_web_link(
    Extension(security): Extension<HttpState>,
    Form(query): Form<LinkQuery>,
) -> Response {
    match security.identity.redeem_web_link(&query.token).await {
        Ok(Some(session)) => {
            let cookie = security.policy.cookie(&session.token, SESSION_SECONDS);
            (
                StatusCode::OK,
                [
                    (header::SET_COOKIE, cookie),
                    (header::CACHE_CONTROL, "no-store".to_owned()),
                ],
                Html(SIGNED_IN),
            )
                .into_response()
        }
        Ok(None) => link_refused(),
        Err(_) => (unavailable(), [(header::CACHE_CONTROL, "no-store")]).into_response(),
    }
}

fn link_refused() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        [(header::CACHE_CONTROL, "no-store")],
        Html(LINK_REFUSED),
    )
        .into_response()
}

// Meta refresh, not a redirect: a SameSite=Strict cookie is sent on the follow-up
// navigation only when that navigation starts from this origin's own page.
const SIGNED_IN: &str = "<!doctype html><meta charset=\"utf-8\"><meta name=\"referrer\" content=\"no-referrer\"><meta http-equiv=\"refresh\" content=\"0; url=/\"><title>Kanto</title><p>Signed in. Opening Kanto.</p>";
const LINK_REFUSED: &str = "<!doctype html><meta charset=\"utf-8\"><title>Kanto</title><p>This sign-in link has expired or was already used. Run <code>kanto web</code> for a new one.</p>";
