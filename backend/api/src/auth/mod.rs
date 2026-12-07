//! Owns sign-in and sign-out responses, session cookies and HTTP caller verification.
//! `auth_status`, `login` and `logout` expose authentication operations, and
//! `http` supplies the request guards.
//! Password hashing, saved sessions and revocation belong to
//! `kanto_runtime::identity`, not this transport module.
use dioxus::prelude::*;
pub use kanto_contracts::identity::{AuthStatus, SessionBinding};
#[cfg(feature = "server")]
pub(crate) mod caller;
#[cfg(feature = "server")]
pub(crate) mod connector_grants;
#[cfg(feature = "server")]
pub mod http;
#[cfg(feature = "server")]
use dioxus::server::axum::Extension;
#[cfg(feature = "server")]
use http::HttpState;

pub type LoginResponse = (
    dioxus::fullstack::SetHeader<dioxus::fullstack::SetCookie>,
    dioxus::fullstack::Json<SessionBinding>,
);

#[post("/api/auth/status", state: Extension<HttpState>, principal: Option<Extension<kanto_runtime::identity::Principal>>, session: Option<Extension<http::VerifiedSession>>)]
pub async fn auth_status() -> Result<AuthStatus, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let principal = principal.map(|value| value.0);
        let username = match principal.as_ref() {
            Some(principal) => state
                .identity
                .username(principal)
                .await
                .map_err(unavailable)?,
            None => None,
        };
        let principal_id = principal.as_ref().map(|p| p.user_id().to_owned());
        let has_password = match principal_id.as_deref() {
            Some(principal) => state
                .identity
                .has_password(principal)
                .await
                .map_err(unavailable)?,
            None => false,
        };
        let binding = principal_id
            .as_deref()
            .zip(session.as_ref())
            .map(|(principal, session)| binding(&state, principal, &session.token));
        Ok(AuthStatus {
            setup_required: !state
                .identity
                .owner_configured()
                .await
                .map_err(unavailable)?,
            authenticated: principal_id.is_some(),
            principal_id,
            username,
            runtime_id: state.runtime_id.clone(),
            binding,
            has_password,
        })
    }
    #[cfg(not(feature = "server"))]
    unreachable!("the generated client invokes the backend")
}

#[post("/api/auth/login", state: Extension<HttpState>)]
pub async fn login(username: String, password: String) -> Result<LoginResponse, ServerFnError> {
    #[cfg(feature = "server")]
    {
        use kanto_runtime::identity::AuthError;
        let session = state
            .identity
            .login(&username, &password, http::now().map_err(status_error)?)
            .await
            .map_err(|error| ServerFnError::ServerError {
                code: match error {
                    AuthError::InvalidCredentials => 401,
                    AuthError::InvalidNewPassword => 400,
                    AuthError::RateLimited => 429,
                    AuthError::Unavailable(_) => 503,
                },
                message: error.to_string(),
                details: None,
            })?;
        session_response(&state, session)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("the generated client invokes the backend")
}

#[post("/api/auth/logout", state: Extension<HttpState>, session: Option<Extension<http::VerifiedSession>>)]
pub async fn logout() -> Result<
    (
        dioxus::fullstack::SetHeader<dioxus::fullstack::SetCookie>,
        dioxus::fullstack::Json<()>,
    ),
    ServerFnError,
> {
    #[cfg(feature = "server")]
    {
        if let Some(session) = session {
            state
                .identity
                .revoke_session(&session.token)
                .await
                .map_err(unavailable)?;
        }
        Ok((cookie_header(&state, "", 0)?, dioxus::fullstack::Json(())))
    }
    #[cfg(not(feature = "server"))]
    unreachable!("the generated client invokes the backend")
}

/// Sets the password this owner signs in with remotely. Only an admin session
/// reaches this route. Replacing a password needs the current one; the identity
/// service decides that, so a session alone cannot take over remote sign-in.
#[post("/api/auth/password", state: dioxus::server::axum::Extension<HttpState>, caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn set_owner_password(
    password: String,
    current_password: Option<String>,
) -> Result<(), ServerFnError> {
    #[cfg(feature = "server")]
    {
        use kanto_runtime::identity::AuthError;
        let now = http::now().map_err(status_error)?;
        state
            .identity
            .change_password(&caller, current_password.as_deref(), &password, now)
            .await
            .map_err(|error| match error {
                AuthError::InvalidNewPassword => ServerFnError::ServerError {
                    code: 400,
                    message: error.to_string(),
                    details: None,
                },
                AuthError::InvalidCredentials => ServerFnError::ServerError {
                    code: 401,
                    message: "Current password is incorrect.".into(),
                    details: None,
                },
                AuthError::RateLimited => ServerFnError::ServerError {
                    code: 429,
                    message: "Too many password attempts. Try again later.".into(),
                    details: None,
                },
                _ => unavailable(error),
            })
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = (password, current_password);
        unreachable!("the generated client invokes the backend")
    }
}

#[cfg(feature = "server")]
fn binding(state: &HttpState, principal: &str, token: &str) -> SessionBinding {
    SessionBinding {
        runtime_id: state.runtime_id.clone(),
        principal_id: principal.to_owned(),
        session_id: kanto_runtime::identity::session_binding(token),
    }
}
#[cfg(feature = "server")]
pub fn session_response(
    state: &HttpState,
    session: kanto_runtime::identity::Session,
) -> Result<LoginResponse, ServerFnError> {
    let binding = binding(state, &session.principal_id, &session.token);
    Ok((
        cookie_header(
            state,
            &session.token,
            kanto_runtime::identity::SESSION_SECONDS,
        )?,
        dioxus::fullstack::Json(binding),
    ))
}
#[cfg(feature = "server")]
fn cookie_header(
    state: &HttpState,
    token: &str,
    seconds: i64,
) -> Result<dioxus::fullstack::SetHeader<dioxus::fullstack::SetCookie>, ServerFnError> {
    dioxus::fullstack::SetHeader::new(state.policy.cookie(token, seconds)).map_err(unavailable)
}
#[cfg(feature = "server")]
fn unavailable(_: impl std::fmt::Display) -> ServerFnError {
    ServerFnError::ServerError {
        code: 503,
        message: "Identity service is unavailable.".into(),
        details: None,
    }
}
#[cfg(feature = "server")]
fn status_error(status: dioxus::server::axum::http::StatusCode) -> ServerFnError {
    ServerFnError::ServerError {
        code: status.as_u16(),
        message: status
            .canonical_reason()
            .unwrap_or("Authentication failed")
            .into(),
        details: None,
    }
}
