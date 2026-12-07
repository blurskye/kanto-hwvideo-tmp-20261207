//! Browser session calls on the selected runtime. The client sends profile, command and
//! grant requests and decodes bounded views and stream events. It never starts a browser,
//! a helper or a profile directory, and it never sees a host browser profile.
use crate::connection::{ClientError, ClientSession, Reply};
use kanto_contracts::attachments::Attachment;
use kanto_contracts::browser::*;
use serde_json::json;
use std::future::Future;

/// Stream events for one session. Dropping the stream stops reading only; the browser
/// keeps running in the runtime.
pub trait BrowserEvents {
    fn next(&mut self) -> impl Future<Output = Result<Option<BrowserStreamEvent>, ClientError>>;
}

pub trait BrowserSessionConnection {
    type Events: BrowserEvents;
    fn browser_profiles(
        &self,
    ) -> impl Future<Output = Result<BrowserResult<BrowserProfiles>, ClientError>>;
    fn change_browser_profiles(
        &self,
        request: ChangeBrowserProfiles,
    ) -> impl Future<Output = Result<BrowserResult<BrowserProfiles>, ClientError>>;
    fn clear_browsing_data(
        &self,
    ) -> impl Future<Output = Result<BrowserResult<ClearedBrowsingData>, ClientError>> {
        async { Err(ClientError::Incompatible) }
    }
    fn browser_adblock(
        &self,
    ) -> impl Future<Output = Result<BrowserResult<BrowserAdblock>, ClientError>> {
        async { Err(ClientError::Incompatible) }
    }
    fn change_browser_adblock(
        &self,
        _request: ChangeBrowserAdblock,
    ) -> impl Future<Output = Result<BrowserResult<BrowserAdblockSaved>, ClientError>> {
        async { Err(ClientError::Incompatible) }
    }
    fn browser_page_shields(
        &self,
        _request: BrowserPageShieldsRequest,
    ) -> impl Future<Output = Result<BrowserResult<BrowserPageShields>, ClientError>> {
        async { Err(ClientError::Incompatible) }
    }
    fn browser_session(
        &self,
        request: BrowserSessionRequest,
    ) -> impl Future<Output = Result<BrowserResult<BrowserSessionView>, ClientError>>;
    fn hand_back_browser(
        &self,
        profile: String,
        lease: BrowserInputLease,
    ) -> impl Future<Output = Result<BrowserResult<BrowserSessionView>, ClientError>> {
        self.browser_session(BrowserSessionRequest {
            profile,
            action: BrowserSessionAction::Control {
                control: BrowserControl::Release { lease },
            },
        })
    }

    fn browser_selection(
        &self,
        request: BrowserSelectionRequest,
    ) -> impl Future<Output = Result<BrowserResult<Option<String>>, ClientError>>;
    fn set_browser_grant(
        &self,
        profile: String,
        grant: BrowserGrant,
    ) -> impl Future<Output = Result<BrowserResult<BrowserGrant>, ClientError>>;
    fn list_browser_downloads(
        &self,
        profile: String,
    ) -> impl Future<Output = Result<BrowserResult<Vec<BrowserDownload>>, ClientError>>;
    fn save_browser_download(
        &self,
        request: BrowserDownloadSaveRequest,
    ) -> impl Future<Output = Result<BrowserResult<Attachment>, ClientError>>;
    fn discard_browser_download(
        &self,
        request: BrowserDownloadRef,
    ) -> impl Future<Output = Result<BrowserResult<()>, ClientError>>;
    fn browser_session_stream(
        &self,
        profile: String,
    ) -> impl Future<Output = Result<Self::Events, ClientError>>;
    /// Sends a WebRTC input offer for a session this client is watching and returns the
    /// runtime's answer. While it is connected, the session stream carries live video.
    fn browser_session_video(
        &self,
        request: BrowserVideoRequest,
    ) -> impl Future<Output = Result<BrowserResult<BrowserVideoAnswer>, ClientError>>;
}

#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
use crate::service::{Body, Deadline, FramedJson, ServiceConnection, Transport};

#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
impl<T: Transport> BrowserSessionConnection for ServiceConnection<T> {
    type Events = BrowserStream<T::Body>;

    async fn browser_profiles(&self) -> Result<BrowserResult<BrowserProfiles>, ClientError> {
        checked_profiles(self.json("/api/browser/profiles", json!({})).await?, None)
    }

    async fn change_browser_profiles(
        &self,
        request: ChangeBrowserProfiles,
    ) -> Result<BrowserResult<BrowserProfiles>, ClientError> {
        let reply = self
            .json_with(
                "/api/browser/profiles/change",
                json!({"request": request}),
                Deadline::Unary(BROWSER_PROFILE_DEADLINE),
                crate::service::MAX_RESPONSE,
            )
            .await?;
        checked_profiles(reply, Some(&request))
    }

    async fn browser_adblock(&self) -> Result<BrowserResult<BrowserAdblock>, ClientError> {
        checked_adblock(self.json("/api/browser/adblock", json!({})).await?)
    }

    async fn change_browser_adblock(
        &self,
        request: ChangeBrowserAdblock,
    ) -> Result<BrowserResult<BrowserAdblockSaved>, ClientError> {
        let reply: BrowserResult<BrowserAdblockSaved> = self
            .json_with(
                "/api/browser/adblock/change",
                json!({"request": request}),
                // Adding a list downloads it first.
                Deadline::Unary(std::time::Duration::from_secs(60)),
                crate::service::MAX_RESPONSE,
            )
            .await?;
        if matches!(&reply, Ok(saved) if !saved.settings.is_valid()) {
            return Err(ClientError::InvalidResponse);
        }
        Ok(reply)
    }

    async fn browser_page_shields(
        &self,
        request: BrowserPageShieldsRequest,
    ) -> Result<BrowserResult<BrowserPageShields>, ClientError> {
        check_profile(&request.profile)?;
        if request.tab == 0 {
            return Err(ClientError::InvalidRequest);
        }
        self.json_with(
            "/api/browser/session/shields",
            json!({"request": request}),
            Deadline::Unary(std::time::Duration::from_secs(30)),
            crate::service::MAX_RESPONSE,
        )
        .await
    }

    async fn clear_browsing_data(&self) -> Result<BrowserResult<ClearedBrowsingData>, ClientError> {
        let reply: BrowserResult<ClearedBrowsingData> = self
            .json_with(
                "/api/browser/data/clear",
                json!({}),
                Deadline::Unary(std::time::Duration::from_secs(150)),
                crate::service::MAX_RESPONSE,
            )
            .await?;
        if matches!(&reply, Ok(cleared) if !(1..=64).contains(&cleared.profiles)) {
            return Err(ClientError::InvalidResponse);
        }
        Ok(reply)
    }

    async fn browser_session(
        &self,
        request: BrowserSessionRequest,
    ) -> Result<BrowserResult<BrowserSessionView>, ClientError> {
        let default_open =
            request.profile.is_empty() && matches!(request.action, BrowserSessionAction::Open);
        if !default_open {
            check_profile(&request.profile)?;
        }
        if let BrowserSessionAction::Input { command, .. } = &request.action {
            command
                .validate()
                .map_err(|_| ClientError::InvalidRequest)?;
        }
        let reply = self
            .json_with(
                "/api/browser/session",
                json!({"request": request}),
                Deadline::Unary(std::time::Duration::from_secs(150)),
                crate::service::MAX_RESPONSE,
            )
            .await?;
        checked_view(reply, (!default_open).then_some(request.profile.as_str()))
    }

    async fn browser_selection(
        &self,
        request: BrowserSelectionRequest,
    ) -> Result<BrowserResult<Option<String>>, ClientError> {
        check_profile(&request.profile)?;
        if request.tab == 0 {
            return Err(ClientError::InvalidRequest);
        }
        let reply = self
            .json_with(
                "/api/browser/session/selection",
                json!({"request": request}),
                Deadline::Unary(std::time::Duration::from_secs(90)),
                crate::service::MAX_RESPONSE,
            )
            .await?;
        checked_selection(reply)
    }

    async fn set_browser_grant(
        &self,
        profile: String,
        grant: BrowserGrant,
    ) -> Result<BrowserResult<BrowserGrant>, ClientError> {
        check_profile(&profile)?;
        self.json_with(
            "/api/browser/session/grant",
            json!({"request": BrowserGrantRequest { profile, grant }}),
            Deadline::Unary(std::time::Duration::from_secs(45)),
            crate::service::MAX_RESPONSE,
        )
        .await
    }

    async fn list_browser_downloads(
        &self,
        profile: String,
    ) -> Result<BrowserResult<Vec<BrowserDownload>>, ClientError> {
        check_profile(&profile)?;
        self.json(
            "/api/browser/downloads/list",
            json!({"request": BrowserProfileRef { profile }}),
        )
        .await
    }

    async fn save_browser_download(
        &self,
        request: BrowserDownloadSaveRequest,
    ) -> Result<BrowserResult<Attachment>, ClientError> {
        check_profile(&request.profile)?;
        if !valid_download_id(&request.id) {
            return Err(ClientError::InvalidRequest);
        }
        let reply: BrowserResult<Attachment> = self
            .json_with(
                "/api/browser/downloads/save",
                json!({"request": request}),
                Deadline::Unary(std::time::Duration::from_secs(130)),
                crate::service::MAX_RESPONSE,
            )
            .await?;
        if reply.as_ref().is_ok_and(|attachment| {
            !crate::attachments::live_attachment(attachment, &request.project_directory_id)
                || attachment.chat_id != request.chat_id
        }) {
            return Err(ClientError::InvalidResponse);
        }
        Ok(reply)
    }

    async fn discard_browser_download(
        &self,
        request: BrowserDownloadRef,
    ) -> Result<BrowserResult<()>, ClientError> {
        check_profile(&request.profile)?;
        if !valid_download_id(&request.id) {
            return Err(ClientError::InvalidRequest);
        }
        self.json(
            "/api/browser/downloads/discard",
            json!({"request": request}),
        )
        .await
    }

    async fn browser_session_stream(&self, profile: String) -> Result<Self::Events, ClientError> {
        check_profile(&profile)?;
        let body = self
            .0
            .post(
                "/api/browser/session/stream",
                json!({"request": BrowserProfileRef { profile: profile.clone() }}),
                Deadline::Stream,
            )
            .await?;
        Ok(BrowserStream {
            frames: FramedJson::new(body),
            profile,
        })
    }

    async fn browser_session_video(
        &self,
        request: BrowserVideoRequest,
    ) -> Result<BrowserResult<BrowserVideoAnswer>, ClientError> {
        check_profile(&request.profile)?;
        if request.input_offer.len() > MAX_SDP {
            return Err(ClientError::InvalidRequest);
        }
        let reply: BrowserResult<BrowserVideoAnswer> = self
            .json("/api/browser/session/webrtc", json!({"request": request}))
            .await?;
        match reply {
            Ok(answer) if answer.input_answer.len() > MAX_SDP => Err(ClientError::InvalidResponse),
            reply => Ok(reply),
        }
    }
}

#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
pub struct BrowserStream<B> {
    frames: FramedJson<B, BrowserStreamEvent>,
    profile: String,
}

#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
impl<B: Body> BrowserEvents for BrowserStream<B> {
    async fn next(&mut self) -> Result<Option<BrowserStreamEvent>, ClientError> {
        let mut event = self.frames.next_item().await?;
        if let Some(event) = &mut event {
            if !stream_event_bounded(event, &self.profile) {
                self.frames.close();
                return Err(ClientError::InvalidResponse);
            }
            if let BrowserStreamEvent::Status { view, .. } = event {
                sanitize_icons(view);
            }
        }
        Ok(event)
    }
}

impl<C: BrowserSessionConnection> ClientSession<C> {
    pub async fn browser_session(
        &self,
        request: BrowserSessionRequest,
    ) -> Reply<BrowserResult<BrowserSessionView>> {
        self.reply(self.connection().browser_session(request).await)
    }
    pub async fn clear_browsing_data(&self) -> Reply<BrowserResult<ClearedBrowsingData>> {
        self.reply(self.connection().clear_browsing_data().await)
    }
    pub async fn browser_adblock(&self) -> Reply<BrowserResult<BrowserAdblock>> {
        self.reply(self.connection().browser_adblock().await)
    }
    pub async fn change_browser_adblock(
        &self,
        request: ChangeBrowserAdblock,
    ) -> Reply<BrowserResult<BrowserAdblockSaved>> {
        self.reply(self.connection().change_browser_adblock(request).await)
    }
    pub async fn browser_page_shields(
        &self,
        request: BrowserPageShieldsRequest,
    ) -> Reply<BrowserResult<BrowserPageShields>> {
        self.reply(self.connection().browser_page_shields(request).await)
    }

    pub async fn hand_back_browser(
        &self,
        profile: String,
        lease: BrowserInputLease,
    ) -> Reply<BrowserResult<BrowserSessionView>> {
        self.reply(self.connection().hand_back_browser(profile, lease).await)
    }

    pub async fn set_browser_grant(
        &self,
        profile: String,
        grant: BrowserGrant,
    ) -> Reply<BrowserResult<BrowserGrant>> {
        self.reply(self.connection().set_browser_grant(profile, grant).await)
    }
    pub async fn list_browser_downloads(
        &self,
        profile: String,
    ) -> Reply<BrowserResult<Vec<BrowserDownload>>> {
        self.reply(self.connection().list_browser_downloads(profile).await)
    }
    pub async fn save_browser_download(
        &self,
        request: BrowserDownloadSaveRequest,
    ) -> Reply<BrowserResult<Attachment>> {
        self.reply(self.connection().save_browser_download(request).await)
    }
    pub async fn discard_browser_download(
        &self,
        request: BrowserDownloadRef,
    ) -> Reply<BrowserResult<()>> {
        self.reply(self.connection().discard_browser_download(request).await)
    }
    pub async fn browser_session_stream(&self, profile: String) -> Reply<C::Events> {
        self.reply(self.connection().browser_session_stream(profile).await)
    }
    pub async fn browser_session_video(
        &self,
        request: BrowserVideoRequest,
    ) -> Reply<BrowserResult<BrowserVideoAnswer>> {
        self.reply(self.connection().browser_session_video(request).await)
    }
}

fn checked_adblock(
    reply: BrowserResult<BrowserAdblock>,
) -> Result<BrowserResult<BrowserAdblock>, ClientError> {
    if matches!(&reply, Ok(settings) if !settings.is_valid()) {
        Err(ClientError::InvalidResponse)
    } else {
        Ok(reply)
    }
}

fn checked_selection(
    reply: BrowserResult<Option<String>>,
) -> Result<BrowserResult<Option<String>>, ClientError> {
    if matches!(&reply, Ok(Some(text)) if text.is_empty() || text.len() > MAX_BROWSER_SELECTION) {
        Err(ClientError::InvalidResponse)
    } else {
        Ok(reply)
    }
}

fn checked_profiles(
    reply: BrowserResult<BrowserProfiles>,
    request: Option<&ChangeBrowserProfiles>,
) -> Result<BrowserResult<BrowserProfiles>, ClientError> {
    let Ok(view) = &reply else {
        return Ok(reply);
    };
    let find = |id: &str| view.profiles.iter().find(|profile| profile.id == id);
    let mut ids = std::collections::HashSet::new();
    let bounded = !view.profiles.is_empty()
        && view.profiles.iter().all(|profile| {
            valid_profile(&profile.id)
                && profile.id != DEFAULT_PROFILE
                && ids.insert(profile.id.as_str())
                && !profile.name.is_empty()
                && profile.name.len() <= 64
                && profile
                    .folder_path
                    .as_ref()
                    .is_none_or(|path| path.starts_with('/') && path.len() <= 4096)
        })
        && find(&view.default_profile).is_some()
        && view
            .agent_profile
            .as_deref()
            .is_none_or(|id| find(id).is_some());
    let matches = request.is_none_or(|request| {
        request.expected_revision.checked_add(1) == Some(view.revision)
            && match &request.change {
                BrowserProfileChange::Create { name } => view
                    .profiles
                    .iter()
                    .any(|profile| profile.name == name.trim()),
                BrowserProfileChange::Rename { id, name } => {
                    find(id).is_some_and(|profile| profile.name == name.trim())
                }
                BrowserProfileChange::Delete { id } => find(id).is_none(),
                BrowserProfileChange::SetDefault { id } => view.default_profile == *id,
                BrowserProfileChange::SetAgent { id } => &view.agent_profile == id,
            }
    });
    if bounded && matches {
        Ok(reply)
    } else {
        Err(ClientError::InvalidResponse)
    }
}

fn check_profile(profile: &str) -> Result<(), ClientError> {
    if valid_profile(profile) {
        Ok(())
    } else {
        Err(ClientError::InvalidRequest)
    }
}

/// A view must describe the profile that was asked for, within the wire bounds.
fn checked_view(
    reply: BrowserResult<BrowserSessionView>,
    profile: Option<&str>,
) -> Result<BrowserResult<BrowserSessionView>, ClientError> {
    let mut view = match reply {
        Ok(view) => view,
        Err(error) => return Ok(Err(error)),
    };
    let bounded = view_bounded(&view, profile.unwrap_or_default());
    if bounded {
        sanitize_icons(&mut view);
        Ok(Ok(view))
    } else {
        Err(ClientError::InvalidResponse)
    }
}

fn view_bounded(view: &BrowserSessionView, profile: &str) -> bool {
    (view.profile == profile
        || (profile.is_empty() && valid_profile(&view.profile) && view.profile != DEFAULT_PROFILE))
        && view.revision >= 1
        && view.tabs.len() <= MAX_TABS
        && view.url.len() <= MAX_URL
        && view
            .tabs
            .iter()
            .all(|tab| tab.id >= 1 && tab.url.len() <= MAX_URL)
}

fn sanitize_icons(view: &mut BrowserSessionView) {
    use base64::{engine::general_purpose::STANDARD, Engine as _};

    for tab in &mut view.tabs {
        if tab.icon.as_deref().is_some_and(|icon| {
            icon.len() > 48 * 1024
                || !icon.split_once(',').is_some_and(|(kind, encoded)| {
                    matches!(
                        kind,
                        "data:image/png;base64"
                            | "data:image/jpeg;base64"
                            | "data:image/gif;base64"
                            | "data:image/webp;base64"
                            | "data:image/x-icon;base64"
                            | "data:image/vnd.microsoft.icon;base64"
                            | "data:image/bmp;base64"
                            | "data:image/avif;base64"
                    ) && !encoded.is_empty()
                        && STANDARD.decode(encoded).is_ok()
                })
        }) {
            tab.icon = None;
        }
    }
}

fn stream_event_bounded(event: &BrowserStreamEvent, profile: &str) -> bool {
    match event {
        BrowserStreamEvent::Status { view, .. } => view_bounded(view, profile),
        BrowserStreamEvent::Frame { data, .. } => data.len() <= MAX_FRAME_DATA,
        BrowserStreamEvent::Video {
            data,
            scroll,
            encoder,
            ..
        } => {
            data.len() <= MAX_VIDEO_DATA
                && scroll.is_none_or(|scroll| scroll_bounded(&scroll))
                && encoder
                    .as_ref()
                    .is_none_or(|encoder| encoder.name.len() <= MAX_ENCODER_NAME)
        }
        BrowserStreamEvent::Wheel(verdict) => verdict_bounded(verdict),
        BrowserStreamEvent::Layer { data, .. } => data.len() <= MAX_LAYER_DATA,
        BrowserStreamEvent::Sound { data } => data.len() <= MAX_SOUND_DATA,
        BrowserStreamEvent::Gap { .. } | BrowserStreamEvent::Ended { .. } => true,
    }
}

/// Boxes a wheel answer may name; the browser sends at most 16 of each.
const MAX_WHEEL_BOXES: usize = 16;

fn scroll_bounded(scroll: &BrowserVideoScroll) -> bool {
    scroll.page.is_none_or(|page| {
        let values = [
            page.x, page.y, page.to_x, page.to_y, page.min_x, page.min_y, page.max_x, page.max_y,
        ];
        values.iter().all(|value| value.is_finite())
            && page.min_x <= page.max_x
            && page.min_y <= page.max_y
    })
}

fn verdict_bounded(verdict: &BrowserWheelVerdict) -> bool {
    [verdict.x, verdict.y, verdict.notch_x, verdict.notch_y]
        .iter()
        .all(|value| value.is_finite())
        && verdict.fixed.len() <= MAX_WHEEL_BOXES
        && verdict.sticky.len() <= MAX_WHEEL_BOXES
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selected_text_reply_is_bounded_in_bytes() {
        assert!(checked_selection(Ok(None)).is_ok());
        assert!(checked_selection(Ok(Some("é".repeat(MAX_BROWSER_SELECTION / 2)))).is_ok());
        assert!(checked_selection(Ok(Some("é".repeat(MAX_BROWSER_SELECTION / 2 + 1)))).is_err());
    }

    #[test]
    fn profile_change_reply_must_match_requested_identity_and_revision() {
        let roster = BrowserProfiles {
            revision: 4,
            default_profile: "work".into(),
            agent_profile: None,
            profiles: vec![SavedBrowserProfile {
                folder_path: None,
                id: "work".into(),
                name: "Work".into(),
                agent_grant: BrowserGrant::None,
            }],
        };
        let mut request = ChangeBrowserProfiles {
            expected_revision: 3,
            change: BrowserProfileChange::SetDefault { id: "work".into() },
        };
        assert!(checked_profiles(Ok(roster.clone()), Some(&request)).is_ok());
        request.change = BrowserProfileChange::SetDefault { id: "other".into() };
        assert!(checked_profiles(Ok(roster.clone()), Some(&request)).is_err());
        request.change = BrowserProfileChange::SetDefault { id: "work".into() };
        request.expected_revision = 4;
        assert!(checked_profiles(Ok(roster), Some(&request)).is_err());
    }

    fn view(profile: &str) -> BrowserSessionView {
        BrowserSessionView {
            agent_busy: false,
            waiting_for_you: None,
            profile: profile.into(),
            session: 1,
            revision: 1,
            phase: BrowserPhase::Running,
            detail: None,
            agent_grant: BrowserGrant::None,
            input_owner: BrowserInputOwner::Agent,
            input_lease: None,
            holds_input: false,
            file_chooser: None,
            url: "about:blank".into(),
            title: String::new(),
            tabs: Vec::new(),
            created_tab: None,
            viewport_width: 1280,
            viewport_height: 800,
        }
    }

    #[test]
    fn replies_for_another_profile_are_refused() {
        assert!(checked_view(Ok(view("sandbox")), Some("sandbox")).is_ok());
        let status = BrowserStreamEvent::Status {
            view: view("sandbox"),
            viewer: None,
        };
        assert!(stream_event_bounded(&status, "sandbox"));
        assert!(!stream_event_bounded(&status, "work"));
        assert_eq!(
            checked_view(Ok(view("work")), Some("sandbox")),
            Err(ClientError::InvalidResponse)
        );
        assert_eq!(
            checked_view(Err(BrowserError::NotRunning), Some("sandbox")),
            Ok(Err(BrowserError::NotRunning))
        );
    }

    #[test]
    fn oversized_frames_are_refused_before_decoding_reaches_a_view() {
        let frame = BrowserStreamEvent::Frame {
            sequence: 1,
            replayed: false,
            tab: 1,
            width: 1280,
            height: 800,
            fallback: true,
            data: "a".repeat(MAX_FRAME_DATA + 1),
        };
        assert!(!stream_event_bounded(&frame, "sandbox"));
        assert!(stream_event_bounded(
            &BrowserStreamEvent::Gap { missed: 3 },
            "sandbox"
        ));
    }

    #[test]
    fn a_configuration_names_its_encoder_in_at_most_64_bytes() {
        let config = |name: String| BrowserStreamEvent::Video {
            width: 1280,
            height: 800,
            part: BrowserVideoPart::Config,
            hidden: false,
            data: "AQ==".into(),
            scroll: None,
            timing: None,
            encoder: Some(BrowserVideoEncoder {
                name,
                hardware: true,
                copies: None,
            }),
        };
        assert!(stream_event_bounded(
            &config("h264_vaapi".into()),
            "sandbox"
        ));
        assert!(stream_event_bounded(
            &config("x".repeat(MAX_ENCODER_NAME)),
            "sandbox"
        ));
        assert!(!stream_event_bounded(
            &config("x".repeat(MAX_ENCODER_NAME + 1)),
            "sandbox"
        ));
    }
}
