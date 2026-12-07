//! Dictation from the mic beside send: a clip from this machine's microphone becomes text at the
//! end of the draft, written by the saved transcription model. Only an administrator with the
//! microphone and provider upload allowed in Settings › Media can dictate; otherwise the mic is off.
use super::*;
use crate::composer::DictationView;
use crate::recorder::{Recorder, BYTES_PER_SECOND, WAV_HEADER};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use kanto_client::media_settings::MediaSettingsConnection;
use kanto_contracts::media_settings::{
    Dictation, MediaKind, MediaSettingsView, DICTATION_MAX_BYTES,
};
use std::time::Instant;

pub(super) enum Dictating {
    Listening {
        recorder: Recorder,
        since: Instant,
        _limit: Task<()>,
    },
    Writing,
}

/// Saved media settings that let this machine dictate, with the clip's longest length in seconds.
/// `microphone`: this machine has something to listen with.
fn allowed(view: &MediaSettingsView, microphone: bool) -> Option<u64> {
    let privacy = &view.settings.privacy;
    (privacy.allow_microphone
        && privacy.allow_provider_upload
        && view
            .settings
            .selections
            .get(MediaKind::Transcription)
            .is_some()
        && microphone)
        .then(|| {
            u64::from(privacy.capture_limit_seconds.max(1))
                .min((DICTATION_MAX_BYTES / BYTES_PER_SECOND) as u64 - 1)
        })
}

impl ChatView {
    /// A chat opened or a new one started: drop any clip and read whether dictation is allowed.
    /// A failed read (no administrator, offline) leaves the mic off, quietly.
    pub(super) fn reset_dictation(&mut self, cx: &mut Context<Self>) {
        self.dictation = None;
        self.dictation_task = None;
        let connection = self.session.connection.clone();
        // Looking for a microphone can take a moment, so it is asked off the UI thread.
        let request = net::spawn(cx, async move {
            let settings = connection.load_media_settings().await;
            (settings, crate::recorder::available())
        });
        self.dictation_read = Some(cx.spawn(async move |this, cx| {
            let (result, microphone) = request.await;
            this.update(cx, |chat, cx| {
                chat.dictation_limit = result
                    .ok()
                    .as_ref()
                    .and_then(|view| allowed(view, microphone));
                chat.sync_dictation(cx);
            })
            .ok();
        }));
        self.sync_dictation(cx);
    }

    pub(super) fn sync_dictation(&mut self, cx: &mut Context<Self>) {
        let view = match &self.dictation {
            Some(Dictating::Listening { since, .. }) => DictationView::Listening(*since),
            Some(Dictating::Writing) => DictationView::Writing,
            None if self.dictation_limit.is_some() => DictationView::Ready,
            None => DictationView::Off,
        };
        self.composer
            .update(cx, |composer, cx| composer.set_dictation(view, cx));
    }

    /// The mic: start listening, or stop and drop the clip as the mock's mic does.
    pub(super) fn toggle_dictation(&mut self, cx: &mut Context<Self>) {
        match self.dictation {
            Some(Dictating::Listening { .. }) => self.cancel_dictation(cx),
            Some(Dictating::Writing) => {}
            None => self.start_dictation(cx),
        }
    }

    fn start_dictation(&mut self, cx: &mut Context<Self>) {
        let Some(limit) = self.dictation_limit else {
            return;
        };
        match Recorder::start() {
            Ok(recorder) => {
                let epoch = self.epoch;
                // The clip ends itself at the saved length, as if Done were pressed.
                let limit = cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(Duration::from_secs(limit))
                        .await;
                    this.update(cx, |chat, cx| {
                        if chat.epoch == epoch {
                            chat.finish_dictation(cx);
                        }
                    })
                    .ok();
                });
                self.dictation = Some(Dictating::Listening {
                    recorder,
                    since: Instant::now(),
                    _limit: limit,
                });
            }
            Err(_) => crate::toast::show("Couldn't use the microphone.", cx),
        }
        self.sync_dictation(cx);
    }

    pub(super) fn cancel_dictation(&mut self, cx: &mut Context<Self>) {
        if matches!(self.dictation, Some(Dictating::Listening { .. })) {
            self.dictation = None;
            self.sync_dictation(cx);
        }
    }

    /// Done: stop listening and write down what was said.
    pub(super) fn finish_dictation(&mut self, cx: &mut Context<Self>) {
        let recorder = match self.dictation.take() {
            Some(Dictating::Listening { recorder, .. }) => recorder,
            other => {
                self.dictation = other;
                return;
            }
        };
        self.dictation = Some(Dictating::Writing);
        let epoch = self.epoch;
        let connection = self.session.connection.clone();
        let request = net::spawn(cx, async move {
            let clip = tokio::task::spawn_blocking(move || recorder.finish())
                .await
                .map_err(|_| ())?
                .map_err(|_| ())?;
            if clip.len() <= WAV_HEADER || clip.len() > DICTATION_MAX_BYTES {
                return Err(());
            }
            // The revision and consent as saved now, not as they were when the chat opened.
            let view = connection.load_media_settings().await.map_err(|_| ())?;
            // A clip was just recorded, so this machine has a microphone.
            allowed(&view, true).ok_or(())?;
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |since| since.as_nanos());
            let result = connection
                .dictate(Dictation {
                    operation_id: format!("media-dictation-{stamp:x}-{:x}", std::process::id()),
                    settings_revision: view.revision,
                    content_type: "audio/wav".into(),
                    audio_base64: STANDARD.encode(&clip),
                    language: None,
                })
                .await
                .map_err(|_| ())?;
            Ok(result.text)
        });
        self.dictation_task = Some(cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |chat, cx| chat.on_dictated(epoch, result, cx))
                .ok();
        }));
        self.sync_dictation(cx);
    }

    fn on_dictated(
        &mut self,
        epoch: u64,
        result: Result<Option<String>, ()>,
        cx: &mut Context<Self>,
    ) {
        self.dictation = None;
        self.dictation_task = None;
        self.sync_dictation(cx);
        if self.epoch != epoch {
            return;
        }
        match result {
            Ok(Some(words)) if !words.trim().is_empty() => {
                let draft = self.composer.read(cx).text(cx);
                let text = with_dictation(&draft, words.trim());
                self.composer
                    .update(cx, |composer, cx| composer.set_text(&text, cx));
                self.set_draft_text(self.chat_id.unwrap_or(0), text, cx);
                self.sync_composer(cx);
            }
            Ok(_) => crate::toast::show("Nothing was heard.", cx),
            Err(()) => crate::toast::show("Couldn't write that down.", cx),
        }
    }
}

/// What was said goes at the end of the draft, after one space.
pub(super) fn with_dictation(draft: &str, words: &str) -> String {
    if draft.trim().is_empty() {
        words.to_owned()
    } else {
        format!("{} {words}", draft.trim_end())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dictated_words_follow_the_draft_after_one_space() {
        assert_eq!(with_dictation("", "Check the cache."), "Check the cache.");
        assert_eq!(
            with_dictation("Also:  \n", "check the cache."),
            "Also: check the cache."
        );
    }
}
