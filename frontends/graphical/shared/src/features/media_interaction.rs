//! Dictation from the composer: the mic records one clip, `dictate` turns it
//! into text, and the composer inserts that text as an ordinary edit. Nothing
//! is sent to the chat. The mic stays off unless Media & voice allows the
//! microphone and provider upload and a transcription model is chosen.
use crate::{
    features::{draft::Edit, media_settings::MediaDevicePreferences, run_view},
    models::AppState,
    platform::media_audio,
    primitives::controls::Button,
};
use base64::Engine;
use dioxus::prelude::*;
use kanto_client::{connection::ClientError, media_settings::MediaSettingsConnection};
use kanto_contracts::media_settings::{
    Dictation as DictationRequest, MediaSettingsView, MediaState,
};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct ForegroundMedia(pub Signal<State>);

/// Where a dictation is: off, listening since a moment (unix ms), or turning
/// the clip into text.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) enum Phase {
    #[default]
    Idle,
    Listening {
        since: f64,
    },
    Writing,
}

#[derive(Clone, Default)]
pub(crate) struct State {
    owner: media_audio::MediaOwner,
    /// Names the dictation in flight; a cancelled one no longer matches.
    flight: Edit,
    pub(crate) phase: Phase,
    /// Raising it ends the clip and keeps the audio.
    stop_clip: Option<Arc<AtomicBool>>,
    /// Text that came back and waits for the composer.
    dictation: Option<Dictation>,
    /// The draft whose insertion was already tried, so it is not tried twice.
    insertion: Option<Edit>,
}

/// One dictated text, for the draft that was open when the mic started.
#[derive(Clone)]
pub(crate) struct Dictation {
    media: ForegroundMedia,
    id: Edit,
    source: run_view::Source,
    edit: Edit,
    pub text: String,
}
impl PartialEq for Dictation {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}
impl Dictation {
    fn new(media: ForegroundMedia, source: run_view::Source, edit: Edit, text: String) -> Self {
        Self {
            media,
            id: Edit::default(),
            source,
            edit,
            text,
        }
    }
    fn retained(&self, state: &State) -> bool {
        state.dictation.as_ref().is_some_and(|d| d.id == self.id)
    }
    /// Still the retained text, for the same runtime and the same draft.
    pub(crate) fn can_insert(&self) -> bool {
        self.media
            .0
            .try_peek()
            .is_ok_and(|state| self.retained(&state))
            && self.source.current()
            && self
                .source
                .app
                .peek()
                .chat
                .draft_activity
                .accepts(&self.edit)
    }
    /// The parent calls its mounted editor's insert with this exact string.
    /// This feature never sets chat.input (IME and Undo stay with the editor).
    pub(crate) fn text_for_current_editor(&self) -> Result<&str, ClientError> {
        if self.can_insert() {
            Ok(&self.text)
        } else {
            Err(ClientError::StaleContext)
        }
    }
    /// Takes the insertion slot before the caller awaits anything, so a rapid
    /// second activation for the same draft is refused.
    pub(crate) fn claim_insertion(&self) -> Result<(), ClientError> {
        if !self.can_insert() {
            return Err(ClientError::StaleContext);
        }
        let mut media = self.media;
        let mut state = media.0.try_write().map_err(|_| ClientError::StaleContext)?;
        if state.insertion.as_ref() == Some(&self.edit) {
            return Err(ClientError::InvalidRequest);
        }
        state.insertion = Some(self.edit.clone());
        Ok(())
    }
    /// The insert settled, in or not: the text is done with.
    pub(crate) fn finish_insertion(&self) {
        let mut media = self.media;
        if let Ok(mut state) = media.0.try_write() {
            if self.retained(&state) {
                state.dictation = None;
                state.insertion = None;
            }
        };
    }
}

pub(crate) fn provide() -> ForegroundMedia {
    // Capture inheritance ONCE, before providing this scope's context. A later
    // render sees our own provided context; it must not change lifecycle ownership
    // or hook order. Only the real root installs foreground/disposal listeners.
    let state = use_signal(State::default);
    let preferences = use_signal(media_audio::DevicePreferences::default);
    let inherited_preferences = use_hook(try_consume_context::<MediaDevicePreferences>);
    use_context_provider(|| inherited_preferences.unwrap_or(MediaDevicePreferences(preferences)));
    let injected = use_hook(try_consume_context::<ForegroundMedia>);
    let own = injected.unwrap_or(ForegroundMedia(state));
    use_context_provider(|| own);
    if injected.is_none() {
        media_audio::foreground(resource_owner(own));
    }
    own
}
pub(crate) fn resource_owner(media: ForegroundMedia) -> media_audio::MediaOwner {
    media.0.peek().owner.clone()
}
/// A clip being recorded or written down, or text not yet in the composer,
/// keeps the runtime it belongs to. A disposed/unreadable owner is not an empty one.
pub(crate) fn blocks_retirement(media: ForegroundMedia) -> bool {
    media
        .0
        .try_peek()
        .map(|state| state.phase != Phase::Idle || state.dictation.is_some())
        .unwrap_or(true)
}
pub(crate) fn interrupt(mut media: ForegroundMedia) {
    media.0.write().owner.interrupt();
}

/// Media & voice lets the mic run: microphone and provider upload allowed and
/// a transcription model chosen. Reading the settings needs the admin.
pub(crate) fn allows(view: &MediaSettingsView) -> bool {
    let settings = &view.settings;
    settings.privacy.allow_microphone
        && settings.privacy.allow_provider_upload
        && settings.selections.transcription.is_some()
}

/// Whether the mic may start, read again when Media & voice is saved.
fn use_allowed(app: Signal<AppState>) -> Memo<bool> {
    let key = use_memo(move || {
        let state = app.read();
        (state.auth.owner_identity(), state.ui.media_revision)
    });
    let allowed = use_resource(move || {
        let _ = key();
        let source = run_view::capture(app);
        async move {
            let view = source.endpoint().ok()?.load_media_settings().await.ok()?;
            Some(allows(&view))
        }
    });
    use_memo(move || (*allowed.read()).flatten().unwrap_or(false))
}

fn now_ms() -> f64 {
    crate::platform::clock::now_millis()
}

/// "m:ss" for the listening row.
pub(crate) fn clock(ms: f64) -> String {
    let seconds = (ms.max(0.0) / 1000.0) as u64;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

fn failure(error: &ClientError) -> &'static str {
    match error {
        ClientError::Incompatible => "Dictation isn’t available on this device.",
        ClientError::InvalidRequest => {
            "Couldn’t use the microphone. Check that it’s allowed in Settings."
        }
        _ => "Couldn’t turn that into text.",
    }
}

/// Opens the mic for the open draft. Done (or the mic's stop) writes it down.
pub(crate) fn start(app: Signal<AppState>, mut media: ForegroundMedia) {
    let source = run_view::capture(app);
    if !source.current()
        || app.peek().chat.draft_activity.composing
        || media.0.peek().phase != Phase::Idle
    {
        return;
    }
    let device =
        try_consume_context::<MediaDevicePreferences>().and_then(|p| p.0.peek().capture.clone());
    let generation = match media.0.peek().owner.generation() {
        Ok(generation) => generation,
        Err(error) => {
            crate::features::notice::show(app, failure(&error));
            return;
        }
    };
    let edit = app.peek().chat.draft_activity.edit.clone();
    let token = Edit::default();
    let stop = Arc::new(AtomicBool::new(false));
    {
        let mut state = media.0.write();
        state.flight = token.clone();
        state.phase = Phase::Listening { since: now_ms() };
        state.stop_clip = Some(stop.clone());
    }
    let owns = move |token: &Edit| media.0.try_peek().is_ok_and(|s| s.flight == *token);
    source.clone().spawn(async move {
        let result = async {
            let endpoint = source.endpoint()?.clone();
            let saved = endpoint.load_media_settings().await?;
            if !allows(&saved) {
                return Err(ClientError::Forbidden);
            }
            let lease = media.0.peek().owner.claim_at(&generation)?;
            let pcm = media_audio::capture_turn(
                lease,
                device,
                saved.settings.privacy.capture_limit_seconds,
                stop,
            )
            .await?;
            if !owns(&token) {
                return Ok(None);
            }
            let wav = media_audio::wav(&pcm, media_audio::TURN_RATE)?;
            if let Ok(mut state) = media.0.try_write() {
                state.phase = Phase::Writing;
                state.stop_clip = None;
            }
            let result = endpoint
                .dictate(DictationRequest {
                    operation_id: format!("media-{}", crate::features::secrets::new_id()),
                    settings_revision: saved.revision,
                    content_type: "audio/wav".into(),
                    audio_base64: base64::engine::general_purpose::STANDARD.encode(wav),
                    language: None,
                })
                .await?;
            // The text counts only once the operation completed.
            match (result.operation.state, result.text) {
                (MediaState::Completed, Some(text)) => Ok(Some(text)),
                _ => Err(ClientError::InvalidResponse),
            }
        }
        .await;
        if !owns(&token) {
            return;
        }
        if let Ok(mut state) = media.0.try_write() {
            state.phase = Phase::Idle;
            state.stop_clip = None;
        }
        if !source.current() {
            return;
        }
        match result {
            Ok(Some(text)) if !text.trim().is_empty() => {
                let dictation = Dictation::new(media, source, edit, text);
                let mut state = media.0.write();
                state.dictation = Some(dictation);
                state.insertion = None;
            }
            Ok(_) | Err(ClientError::StaleContext) => {}
            Err(error) => crate::features::notice::show(app, failure(&error)),
        }
    });
}

/// Done: ends the clip and writes down what was heard.
pub(crate) fn stop(media: ForegroundMedia) {
    if let Some(stop) = &media.0.peek().stop_clip {
        stop.store(true, Ordering::Release);
    }
}

/// Cancel: ends the clip and drops it; nothing is written down.
pub(crate) fn cancel(mut media: ForegroundMedia) {
    stop(media);
    let mut state = media.0.write();
    if state.phase != Phase::Idle {
        state.flight = Edit::default();
        state.phase = Phase::Idle;
        state.stop_clip = None;
    }
}

/// Hands each new text to the composer once, and stops listening when the
/// chat changes ("leaving the chat ends what was listening there").
pub(crate) fn use_dictation(
    app: Signal<AppState>,
    media: ForegroundMedia,
    on_insert: EventHandler<Dictation>,
) {
    let ready = media.0.read().dictation.clone();
    use_effect(use_reactive!(|ready| {
        if let Some(dictation) = ready {
            if dictation.can_insert() {
                on_insert.call(dictation);
            } else {
                dictation.finish_insertion();
            }
        }
    }));
    let chat = app.read().chat.selected_chat;
    let mut seen = use_signal(|| chat);
    use_effect(use_reactive!(|chat| {
        if *seen.peek() != chat {
            seen.set(chat);
            cancel(media);
        }
    }));
}

/// The mic beside send (and the phone drawer's Dictate row). One tap opens
/// it; a tap while listening cancels, as in the mock.
#[component]
pub(crate) fn DictationMic(
    app: Signal<AppState>,
    media: ForegroundMedia,
    class: String,
    /// Menu rows name the action beside the icon.
    #[props(default)]
    labelled: bool,
) -> Element {
    let allowed = use_allowed(app);
    let phase = media.0.read().phase;
    let listening = matches!(phase, Phase::Listening { .. });
    let label = if listening {
        "Stop dictation"
    } else {
        "Dictate"
    };
    rsx! {
        Button {
            r#type: "button",
            class: if phase != Phase::Idle { format!("{class} recording") } else { class },
            aria_label: label,
            title: label,
            aria_pressed: listening,
            aria_busy: phase == Phase::Writing,
            disabled: phase == Phase::Writing || (phase == Phase::Idle && !allowed()),
            onclick: move |_| {
                if media.0.peek().phase == Phase::Idle {
                    start(app, media);
                } else {
                    cancel(media);
                }
            },
            crate::components::shared::icons::IconMic {}
            if labelled {
                if listening { "Stop" } else { "Dictate" }
            }
        }
    }
}

/// The composer's listening row: Listening, the level, the time, Cancel and
/// Done; then "Writing it down…" while the clip becomes text.
#[component]
pub(crate) fn DictationRow(media: ForegroundMedia) -> Element {
    let phase = media.0.read().phase;
    let reduced = try_consume_context::<crate::features::appearance::Appearance>()
        .is_some_and(|a| a.value().reduce_motion(*a.system.read()));
    let mut now = use_signal(now_ms);
    use_future(move || async move {
        loop {
            futures_timer::Delay::new(std::time::Duration::from_millis(250)).await;
            if matches!(media.0.peek().phase, Phase::Listening { .. }) {
                now.set(now_ms());
            }
        }
    });
    rsx! {
        document::Stylesheet { href: asset!("/assets/dictation.css") }
        match phase {
            Phase::Idle => rsx! {},
            Phase::Listening { since } => rsx! {
                div { class: "dictation", role: "status", aria_live: "polite", "data-reduced": reduced.to_string(),
                    span { class: "dictation-dot", aria_hidden: "true" }
                    span { class: "dictation-label", "Listening" }
                    span { class: "voice-level", aria_hidden: "true", i {} i {} i {} i {} i {} }
                    span { class: "dictation-time", {clock(now() - since)} }
                    button { r#type: "button", class: "dictation-cancel", aria_label: "Cancel dictation", title: "Cancel",
                        onclick: move |_| cancel(media),
                        crate::features::settings::kit::SkIcon { name: "x".to_string(), size: 14 }
                    }
                    button { r#type: "button", class: "dictation-done", onclick: move |_| stop(media), "Done" }
                }
            },
            Phase::Writing => rsx! {
                div { class: "dictation", role: "status", aria_live: "polite", "data-reduced": reduced.to_string(),
                    span { class: "k-spinner dictation-spinner", aria_hidden: "true" }
                    span { class: "dictation-label", "Writing it down…" }
                }
            },
        }
    }
}

#[cfg(test)]
mod tests;
