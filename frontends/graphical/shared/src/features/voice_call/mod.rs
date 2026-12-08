//! Realtime voice calls in the open chat. A call is a mode of this chat, not a second
//! assistant: its turns and replies run through the chat's ordinary run view. One call is open
//! at a time. Its push-to-talk clip and its audio output go through the foreground media owner,
//! so dictation, browser audio and calls never run physical audio together.
mod actions;
mod audio;
mod state;
#[cfg(test)]
mod tests;
mod view;

pub(crate) use actions::{blocks_retirement, revoke_physical, start_call};
pub(crate) use view::CallControls;

use super::media_interaction::ForegroundMedia;
use dioxus::prelude::*;

/// Handle to the root's call owner. Copies share one state.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct VoiceCall {
    state: Signal<state::State>,
    media: ForegroundMedia,
}

/// Installed once in the root, after the media owner, so calls share its one audio lease.
pub(crate) fn provide(media: ForegroundMedia) -> VoiceCall {
    let state = use_signal(state::State::default);
    let voice = VoiceCall { state, media };
    use_context_provider(|| voice);
    voice
}
