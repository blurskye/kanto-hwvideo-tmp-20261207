//! Authenticated browser session routes. The verified principal owns every session, and
//! the verified session credential or paired device names the client that holds or views
//! it. These handlers decode requests and call the runtime's browser service, which checks
//! grants, input ownership and bounds. The AgentFox engine streams its own pictures, which
//! the runtime relays to viewers; the stream carries state and silent fallback pictures.
#[cfg(feature = "server")]
use crate::auth::http::ContinuationAuthority;
use dioxus::fullstack::JsonStream;
#[cfg(feature = "server")]
use dioxus::prelude::dioxus_server;
use dioxus::prelude::{dioxus_fullstack, post, ServerFnError};
#[cfg(feature = "server")]
use dioxus::server::axum::Extension;
use kanto_contracts::attachments::Attachment;
use kanto_contracts::browser::*;
#[cfg(feature = "server")]
use kanto_runtime::identity::caller::AuthenticatedCaller;
#[cfg(feature = "server")]
use kanto_runtime::identity::Principal;
#[cfg(feature = "server")]
use kanto_runtime::projects::effect::LiveAuthority;
#[cfg(feature = "server")]
use std::sync::Arc;

#[post("/api/browser/session", principal: Extension<Principal>, caller: Extension<AuthenticatedCaller>, continuation: Extension<ContinuationAuthority>)]
pub async fn browser_session(
    request: BrowserSessionRequest,
) -> Result<BrowserResult<BrowserSessionView>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        use kanto_runtime::browser::service;
        let resources = runtime_resources()?;
        let database = &resources.store.database;
        let handles = &resources.handles;
        let data_dir = &resources.data_dir;
        let owner = principal.user_id();
        let profile = &request.profile;
        let client = continuation.browser_client();
        let result = match request.action {
            BrowserSessionAction::Open => {
                service::open_human(
                    &resources,
                    &caller.0,
                    (!profile.is_empty()).then_some(profile.as_str()),
                )
                .await
            }
            BrowserSessionAction::View => service::view(database, handles, owner, profile).await,
            BrowserSessionAction::Close => {
                let authority = person_authority(continuation.0);
                service::close(handles, owner, profile, authority).await
            }
            action => {
                let Some(client) = client.as_deref() else {
                    return Ok(Err(BrowserError::Unauthorized));
                };
                let upload_caller = matches!(
                    &action,
                    BrowserSessionAction::Input {
                        command: BrowserCommand::ChooseFiles { .. },
                        ..
                    }
                )
                .then(|| caller.0.clone());
                let authority = person_authority(continuation.0);
                match action {
                    BrowserSessionAction::Input { lease, command } => {
                        service::person_command(
                            database,
                            data_dir,
                            handles,
                            &principal.0,
                            profile,
                            client,
                            authority,
                            upload_caller,
                            lease,
                            command,
                        )
                        .await
                    }
                    BrowserSessionAction::Resize {
                        width,
                        height,
                        device_scale_factor,
                    } => {
                        service::resize(
                            handles,
                            owner,
                            profile,
                            client,
                            authority,
                            BrowserCommand::Resize {
                                width,
                                height,
                                device_scale_factor,
                            },
                        )
                        .await
                    }
                    BrowserSessionAction::Control { control } => {
                        service::control(handles, owner, profile, client, authority, control).await
                    }
                    BrowserSessionAction::KeyPicture => {
                        service::key_picture(handles, owner, profile, client, authority).await
                    }
                    _ => unreachable!(),
                }
            }
        };
        Ok(result.map(|mut view| {
            if let Some(client) = client.as_deref() {
                service::show_client_input(handles, owner, client, &mut view);
            }
            view
        }))
    }
    #[cfg(not(feature = "server"))]
    unreachable!("client calls verified browser ingress")
}

#[post("/api/browser/session/selection", principal: Extension<Principal>, continuation: Extension<ContinuationAuthority>)]
pub async fn browser_selection(
    request: BrowserSelectionRequest,
) -> Result<BrowserResult<Option<String>>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let resources = runtime_resources()?;
        let Some(client) = continuation.browser_client() else {
            return Ok(Err(BrowserError::Unauthorized));
        };
        let authority = person_authority(continuation.0);
        Ok(kanto_runtime::browser::service::selection(
            &resources.handles,
            principal.user_id(),
            &client,
            authority,
            request,
        )
        .await)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("client calls verified browser ingress")
}

/// Live input for a session over WebRTC. The body is the viewer's complete input offer.
/// While it is connected, the session stream carries the live picture and sound.
#[post("/api/browser/session/webrtc", principal: Extension<Principal>, continuation: Extension<ContinuationAuthority>)]
pub async fn browser_session_video(
    request: BrowserVideoRequest,
) -> Result<BrowserResult<BrowserVideoAnswer>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let resources = runtime_resources()?;
        let Some(client) = continuation.browser_client() else {
            return Ok(Err(BrowserError::Unauthorized));
        };
        let authority = person_authority(continuation.0);
        Ok(kanto_runtime::browser::service::video(
            &resources.handles,
            principal.user_id(),
            &client,
            authority,
            &request,
        )
        .await)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("client calls verified browser ingress")
}

#[post("/api/browser/profiles", principal: Extension<Principal>, continuation: Extension<ContinuationAuthority>)]
pub async fn browser_profiles() -> Result<BrowserResult<BrowserProfiles>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let resources = runtime_resources()?;
        let authority = person_authority(continuation.0);
        Ok(kanto_runtime::browser::service::browser_profiles(
            &resources.store.database,
            &resources.handles,
            &resources.data_dir,
            &principal.0,
            authority,
        )
        .await)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("client calls verified browser ingress")
}

#[post("/api/browser/adblock", principal: Extension<Principal>, continuation: Extension<ContinuationAuthority>)]
pub async fn browser_adblock() -> Result<BrowserResult<BrowserAdblock>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let resources = runtime_resources()?;
        let authority = person_authority(continuation.0);
        Ok(kanto_runtime::browser::adblock::browser_adblock(
            &resources.store.database,
            &principal.0,
            authority,
        )
        .await)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("client calls verified browser ingress")
}

#[post("/api/browser/adblock/change", caller: Extension<AuthenticatedCaller>)]
pub async fn change_browser_adblock(
    request: ChangeBrowserAdblock,
) -> Result<BrowserResult<BrowserAdblockSaved>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        Ok(kanto_runtime::browser::adblock::change_browser_adblock(caller.0, request).await)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("client calls verified browser ingress")
}

/// What the ad blocker stopped on the page a tab shows, for the address box's shield.
#[post("/api/browser/session/shields", principal: Extension<Principal>, continuation: Extension<ContinuationAuthority>)]
pub async fn browser_page_shields(
    request: BrowserPageShieldsRequest,
) -> Result<BrowserResult<BrowserPageShields>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let resources = runtime_resources()?;
        let Some(client) = continuation.browser_client() else {
            return Ok(Err(BrowserError::Unauthorized));
        };
        let authority = person_authority(continuation.0);
        Ok(kanto_runtime::browser::adblock::page_shields(
            &resources.handles,
            principal.user_id(),
            &client,
            authority,
            request,
        )
        .await)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("client calls verified browser ingress")
}

#[post("/api/browser/profiles/change", caller: Extension<AuthenticatedCaller>)]
pub async fn change_browser_profiles(
    request: ChangeBrowserProfiles,
) -> Result<BrowserResult<BrowserProfiles>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        Ok(kanto_runtime::browser::service::change_browser_profiles(caller.0, request).await)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("client calls verified browser ingress")
}

#[post("/api/browser/data/clear", caller: Extension<AuthenticatedCaller>)]
pub async fn clear_browsing_data() -> Result<BrowserResult<ClearedBrowsingData>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        Ok(kanto_runtime::browser::service::clear_browsing_data(caller.0).await)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("client calls verified browser ingress")
}

#[post("/api/browser/session/grant", caller: Extension<AuthenticatedCaller>)]
pub async fn set_browser_grant(
    request: BrowserGrantRequest,
) -> Result<BrowserResult<BrowserGrant>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        Ok(
            kanto_runtime::browser::service::set_grant(&caller.0, &request.profile, request.grant)
                .await,
        )
    }
    #[cfg(not(feature = "server"))]
    unreachable!("client calls verified browser ingress")
}

/// The owner's downloads for one profile. The list works while the browser is closed.
#[post("/api/browser/downloads/list", principal: Extension<Principal>)]
pub async fn list_browser_downloads(
    request: BrowserProfileRef,
) -> Result<BrowserResult<Vec<BrowserDownload>>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let resources = runtime_resources()?;
        Ok(kanto_runtime::browser::service::list_downloads(
            &resources.store.database,
            principal.user_id(),
            &request.profile,
        )
        .await)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("client calls verified browser ingress")
}

/// Saves one of the owner's ready downloads as an attachment of the project and chat named.
#[post("/api/browser/downloads/save", principal: Extension<Principal>, caller: Extension<AuthenticatedCaller>)]
pub async fn save_browser_download(
    request: BrowserDownloadSaveRequest,
) -> Result<BrowserResult<Attachment>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let resources = runtime_resources()?;
        Ok(kanto_runtime::browser::service::save_download(
            &resources.store.database,
            &resources.data_dir,
            &resources.handles,
            &principal.0,
            &caller.0,
            &request,
        )
        .await)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("client calls verified browser ingress")
}

/// Removes one of the owner's unsaved downloads and its file.
#[post("/api/browser/downloads/discard", caller: Extension<AuthenticatedCaller>)]
pub async fn discard_browser_download(
    request: BrowserDownloadRef,
) -> Result<BrowserResult<()>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        Ok(kanto_runtime::browser::service::discard_download(
            &caller.0,
            &request.profile,
            &request.id,
        )
        .await)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("client calls verified browser ingress")
}

/// Live frames, audio and state for one session. Starting or viewing never depends on
/// this stream: closing it does not stop the browser, though it ends any input this
/// client holds.
#[post("/api/browser/session/stream", principal: Extension<Principal>, continuation: Extension<ContinuationAuthority>)]
pub async fn browser_session_stream(
    request: BrowserProfileRef,
) -> Result<JsonStream<BrowserStreamEvent>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let resources = runtime_resources()?;
        let subscription = match continuation.browser_client() {
            Some(client) => kanto_runtime::browser::service::subscribe(
                &resources.handles,
                principal.user_id(),
                &request.profile,
                &client,
            ),
            None => Err(BrowserError::Unauthorized),
        };
        let authority = person_authority(continuation.0);
        let lifecycle = resources.handles.lifecycle.clone();
        let events: futures_util::stream::BoxStream<'static, BrowserStreamEvent> =
            match subscription {
                Ok(subscription) => Box::pin(futures_util::stream::unfold(
                    Some((
                        subscription,
                        authority,
                        lifecycle,
                        tokio::time::Instant::now(),
                    )),
                    |state| async move {
                        let (mut subscription, authority, lifecycle, mut next_check) = state?;
                        loop {
                            tokio::select! {
                                () = lifecycle.wait_for_stop() => return None,
                                event = subscription.next() => {
                                    let event = event?;
                                    // Revalidate a continuous stream on a fixed cadence,
                                    // rather than querying authentication for every PCM
                                    // packet. A gap also forces the next frame to recheck.
                                    if tokio::time::Instant::now() >= next_check {
                                        if authority().await.is_err() {
                                            return Some((BrowserStreamEvent::Ended { detail: "Browser viewing authorization ended.".into() }, None));
                                        }
                                        next_check = tokio::time::Instant::now() + std::time::Duration::from_secs(1);
                                    }
                                    if matches!(&event, BrowserStreamEvent::Gap { .. }) { next_check = tokio::time::Instant::now(); }
                                    return Some((event, Some((subscription, authority, lifecycle, next_check))));
                                }
                                _ = tokio::time::sleep_until(next_check) => {
                                    if authority().await.is_err() {
                                        return Some((BrowserStreamEvent::Ended { detail: "Browser viewing authorization ended.".into() }, None));
                                    }
                                    next_check = tokio::time::Instant::now() + std::time::Duration::from_secs(1);
                                }
                            }
                        }
                    },
                )),
                // A viewer that finds no session learns why in the stream itself.
                Err(error) => Box::pin(futures_util::stream::once(async move {
                    BrowserStreamEvent::Ended {
                        detail: error.to_string(),
                    }
                })),
            };
        Ok(JsonStream::new(events))
    }
    #[cfg(not(feature = "server"))]
    unreachable!("client calls verified browser ingress")
}

/// Rechecks the caller right before each browser effect.
#[cfg(feature = "server")]
fn person_authority(captured: ContinuationAuthority) -> LiveAuthority {
    let authority: LiveAuthority = Arc::new(move || {
        let captured = captured.clone();
        Box::pin(async move { captured.revalidate().await })
    });
    authority
}

#[cfg(feature = "server")]
fn runtime_resources() -> Result<kanto_runtime::resources::RuntimeResources, ServerFnError> {
    crate::resources::current().map_err(|_| ServerFnError::new("Runtime resources unavailable."))
}
