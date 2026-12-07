//! Call IDs reject stale replies; retries always use the original endpoint and request.
use super::{
    audio,
    state::{Call, Consent, Devices, Phase, State, Step, Turn},
    VoiceCall,
};
use crate::{
    features::{
        conversations::composer::access, media_interaction, media_settings::MediaDevicePreferences,
        run_view, secrets,
    },
    models::AppState,
    platform::media_audio::{self, MediaOwner, PcmPlayback},
};
use dioxus::prelude::*;
use kanto_client::{
    calls::{CallConnection, CallEvent, CallEvents, MAX_TURN_SECONDS},
    connection::ClientError,
    media_settings::MediaSettingsConnection,
};
use kanto_contracts::conversations::calls::{
    CallEndReason, CallStart, CallState, CallView, StartCall,
};
use std::{
    rc::Rc,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};

const NOT_CONFIRMED: &str = "Not confirmed yet. Check the call or try again.";
const TURN_NOT_CONFIRMED: &str =
    "This turn is not confirmed. Retry sends the same turn again; discard drops it.";
const OUTPUT_STOPPED: &str = "Audio stopped. Keep the app open to continue.";

pub(super) fn open(app: Signal<AppState>, mut voice: VoiceCall) {
    voice.state.write().open = true;
    let source = run_view::capture(app);
    source.clone().spawn(async move {
        let Ok(endpoint) = source.endpoint() else {
            return;
        };
        let Ok(view) = endpoint.load_media_settings().await else {
            return;
        };
        if source.current() {
            if let Ok(mut state) = voice.state.try_write() {
                state.consent = Some(Consent {
                    microphone: view.settings.privacy.allow_microphone,
                    upload: view.settings.privacy.allow_provider_upload,
                    voice: view.settings.realtime.voice,
                });
            }
        }
    });
}

pub(super) fn close(mut voice: VoiceCall) {
    cancel_hold(voice);
    voice.state.write().open = false;
}

pub(super) fn start(app: Signal<AppState>, mut voice: VoiceCall) {
    {
        let state = voice.state.peek();
        if !state.can_start() {
            return;
        }
        if !state.consent.as_ref().is_some_and(Consent::allows_call) {
            drop(state);
            return set_error(
                voice,
                "Turn on microphone and provider upload in Media & voice settings.",
            );
        }
    }
    let source = run_view::capture(app);
    let endpoint = match source.endpoint() {
        Ok(endpoint) => endpoint.clone(),
        Err(error) => return set_error(voice, &error.to_string()),
    };
    let request = match start_request(app, source.chat_id) {
        Ok(request) => request,
        Err(text) => return set_error(voice, &text),
    };
    let call = Call {
        source,
        endpoint,
        id: request.operation_id.clone(),
        devices: devices(),
        start: Some(request),
        view: None,
    };
    {
        let mut state = voice.state.write();
        state.call = Some(call.clone());
        state.turn = Turn::Quiet;
        state.last_turn = 0;
        state.cursor = Default::default();
    }
    request_call(voice, call, Phase::Starting);
}

pub(super) fn check(voice: VoiceCall) {
    if let Some(call) = snapshot(voice, |phase| matches!(phase, Phase::Unresolved)) {
        request_call(voice, call, Phase::Checking);
    }
}
pub(super) fn try_again(voice: VoiceCall) {
    if let Some(call) = snapshot(voice, |phase| matches!(phase, Phase::Unresolved)) {
        let phase = if call.start.is_some() {
            Phase::Starting
        } else {
            Phase::Ending
        };
        request_call(voice, call, phase);
    }
}
pub(super) fn end_unconfirmed(voice: VoiceCall) {
    if let Some(call) = snapshot(voice, |phase| matches!(phase, Phase::Unresolved)) {
        end_call(voice, call);
    }
}
pub(super) fn hang_up(voice: VoiceCall) {
    if let Some(call) = snapshot(voice, |phase| matches!(phase, Phase::Live)) {
        end_call(voice, call);
    }
}

// One request is in flight at a time. A read never resubmits a start or an upload.
fn request_call(voice: VoiceCall, call: Call, phase: Phase) {
    update(voice, &call.id, |state| {
        state.phase = phase.clone();
        state.error = None;
        state.notice = None;
    });
    call.source.clone().spawn(async move {
        let result = match phase {
            Phase::Starting => match call.endpoint.start_call(call.start.clone().unwrap()).await {
                Ok(result) => Ok(result),
                Err(_) => call.endpoint.call_view(call.id.clone()).await,
            },
            Phase::Ending => match call.endpoint.end_call(call.id.clone()).await {
                Ok(view) => Ok(CallStart::Accepted(view)),
                Err(error) => match call.endpoint.call_view(call.id.clone()).await {
                    Ok(status @ CallStart::Refused { .. }) => Ok(status),
                    Ok(CallStart::Accepted(view)) if view.state == CallState::Ended => {
                        Ok(CallStart::Accepted(view))
                    }
                    _ => Err(error),
                },
            },
            _ => call.endpoint.call_view(call.id.clone()).await,
        };
        match result {
            Ok(CallStart::Accepted(view)) => adopt(voice, call, view),
            Ok(CallStart::Refused { message, .. }) => {
                update(voice, &call.id, |state| {
                    state.call = None;
                    state.phase = Phase::Idle;
                    state.error = Some(message);
                });
            }
            Err(_) => unresolved(voice, &call.id, NOT_CONFIRMED),
        }
    });
}

fn adopt(voice: VoiceCall, mut call: Call, view: CallView) {
    if !current(voice, &call.id) {
        return;
    }
    if view.state == CallState::Ended {
        return finish(voice, &call.id, view.end_reason);
    }
    if call.start.is_none() {
        return if view.state == CallState::Active {
            end_call(voice, call)
        } else {
            unresolved(voice, &call.id, NOT_CONFIRMED)
        };
    }
    if call.source.chat_id > 0 && call.source.chat_id != view.chat_id {
        return unresolved(voice, &call.id, "The call opened in a different chat.");
    }
    if call.source.chat_id == 0 {
        let source = if call.source.current() && in_place(&call) {
            crate::features::conversations::materialize_pending(
                &call.source,
                view.chat_id,
                "Voice call",
            )
        } else {
            None
        };
        let Some(source) = source else {
            return end_call(voice, call);
        };
        call.source = source;
    }
    if !in_place(&call) {
        return end_call(voice, call);
    }
    call.view = Some(view.clone());
    update(voice, &call.id, |state| state.call = Some(call.clone()));
    if view.state == CallState::Unknown {
        return unresolved(voice, &call.id, NOT_CONFIRMED);
    }
    update(voice, &call.id, |state| {
        state.call = Some(call.clone());
        state.phase = Phase::Live;
        state.error = None;
    });
    call.source.clone().spawn(follow(voice, call));
}

fn end_call(voice: VoiceCall, mut call: Call) {
    call.start = None;
    update(voice, &call.id, |state| {
        drop_output(state);
        state.call = Some(call.clone());
        state.turn = Turn::Quiet;
    });
    media_interaction::interrupt(voice.media);
    request_call(voice, call, Phase::Ending);
}

fn finish(voice: VoiceCall, id: &str, reason: Option<CallEndReason>) {
    if update(voice, id, |state| {
        drop_output(state);
        state.phase = Phase::Ended(reason);
        state.turn = Turn::Quiet;
        state.error = None;
    })
    .is_some()
    {
        media_interaction::interrupt(voice.media);
    }
}

pub(super) fn settle_if_left(voice: VoiceCall) {
    if let Some(call) = snapshot(voice, |phase| matches!(phase, Phase::Live)) {
        if !in_place(&call) {
            end_call(voice, call);
        }
    }
}

pub(super) fn press(voice: VoiceCall, pointer: Option<i32>) {
    let Some(call) = snapshot(voice, |phase| matches!(phase, Phase::Live)) else {
        return;
    };
    let owner = media_interaction::resource_owner(voice.media);
    let Ok(owner_generation) = owner.generation() else {
        return;
    };
    let release = Arc::new(AtomicBool::new(false));
    let turn = update(voice, &call.id, |state| {
        if !state.open || !matches!(state.turn, Turn::Quiet) {
            return None;
        }
        state.last_turn += 1;
        state.turn = Turn::Holding {
            turn: state.last_turn,
            pointer,
            release: release.clone(),
        };
        state.cursor.interrupt();
        drop_output(state);
        Some(state.last_turn)
    })
    .flatten();
    let Some(turn) = turn else { return };
    let endpoint = call.endpoint.clone();
    let id = call.id.clone();
    call.source.clone().spawn(async move {
        let _ = endpoint.interrupt_call(id, turn).await;
    });
    call.source.clone().spawn(async move {
        let limit = call
            .view
            .as_ref()
            .unwrap()
            .capture_limit_seconds
            .min(MAX_TURN_SECONDS);
        let result = async {
            let mut attempts = 0;
            let lease = loop {
                match owner.claim_at(&owner_generation) {
                    Err(ClientError::InvalidRequest) if attempts < 50 => {
                        attempts += 1;
                        futures_timer::Delay::new(Duration::from_millis(20)).await;
                    }
                    result => break result?,
                }
            };
            media_audio::capture_turn(lease, call.devices.capture.clone(), limit, release).await
        }
        .await;
        complete_capture(voice, call, turn, result).await;
    });
}

pub(super) async fn complete_capture(
    voice: VoiceCall,
    call: Call,
    turn: u32,
    result: Result<Vec<u8>, ClientError>,
) {
    if !current(voice, &call.id) || !voice.state.peek().turn.is_holding(turn) {
        return;
    }
    if !live(voice, &call.id) {
        update(voice, &call.id, |state| state.turn = Turn::Quiet);
        release_held(call, turn);
        return;
    }
    match result {
        Ok(clip) if !clip.is_empty() => send(voice, call, turn, Rc::new(clip)).await,
        result => {
            update(voice, &call.id, |state| {
                state.turn = Turn::Quiet;
                if result.is_err() {
                    state.error = Some("The microphone stopped. Nothing was sent.".into());
                }
            });
            release_held(call, turn);
        }
    }
}

pub(super) fn release(voice: VoiceCall, pointer: Option<i32>) {
    if let Turn::Holding {
        pointer: held,
        release,
        ..
    } = &voice.state.peek().turn
    {
        if *held == pointer {
            release.store(true, Ordering::Release);
        }
    }
}
pub(super) fn cancel_pointer(voice: VoiceCall, pointer: i32) {
    if matches!(voice.state.peek().turn, Turn::Holding { pointer: Some(held), .. } if held == pointer)
    {
        cancel_hold(voice);
    }
}
pub(super) fn cancel_hold(mut voice: VoiceCall) {
    let (call, turn) = {
        let mut state = voice.state.write();
        let Turn::Holding { turn, .. } = state.turn else {
            return;
        };
        state.turn = Turn::Quiet;
        (state.call.clone(), turn)
    };
    media_interaction::interrupt(voice.media);
    if let Some(call) = call {
        release_held(call, turn);
    }
}
pub(super) fn resend(voice: VoiceCall) {
    let Some(call) = snapshot(voice, |phase| matches!(phase, Phase::Live)) else {
        return;
    };
    let Turn::Unconfirmed { turn, clip } = voice.state.peek().turn.clone() else {
        return;
    };
    call.source.clone().spawn(async move {
        if live(voice, &call.id)
            && matches!(voice.state.peek().turn, Turn::Unconfirmed { turn: held, .. } if held == turn)
        {
            send(voice, call, turn, clip).await;
        }
    });
}
pub(super) fn discard(voice: VoiceCall) {
    let Some(call) = snapshot(voice, |phase| matches!(phase, Phase::Live)) else {
        return;
    };
    let Turn::Unconfirmed { turn, .. } = voice.state.peek().turn.clone() else {
        return;
    };
    update(voice, &call.id, |state| {
        state.turn = Turn::Quiet;
        state.error = None;
        state.notice = Some("Turn dropped. It was not sent again.".into());
    });
    release_held(call, turn);
}
fn release_held(call: Call, turn: u32) {
    call.source.clone().spawn(async move {
        let _ = call.endpoint.release_call(call.id, turn).await;
    });
}
async fn send(voice: VoiceCall, call: Call, turn: u32, clip: Rc<Vec<u8>>) {
    if !live(voice, &call.id) {
        return;
    }
    if clip.len() < kanto_contracts::conversations::calls::MIN_TURN_BYTES {
        update(voice, &call.id, |state| {
            state.turn = Turn::Quiet;
            state.error = None;
            state.notice = Some("Hold push-to-talk a little longer. Nothing was sent.".into());
        });
        release_held(call, turn);
        return;
    }
    update(voice, &call.id, |state| state.turn = Turn::Sending { turn });
    let result = call
        .endpoint
        .upload_voice_turn(call.id.clone(), turn, clip.to_vec())
        .await;
    if !current(voice, &call.id)
        || !matches!(voice.state.peek().turn, Turn::Sending { turn: sent } if sent == turn)
    {
        return;
    }
    update(voice, &call.id, |state| match result {
        Ok(receipt) => {
            state.turn = Turn::Quiet;
            state.error = None;
            state.notice = Some(
                if receipt.steering {
                    "Added to the run in progress."
                } else {
                    "Sent."
                }
                .into(),
            );
        }
        Err(_) => {
            state.turn = Turn::Unconfirmed { turn, clip };
            state.error = Some(TURN_NOT_CONFIRMED.into());
        }
    });
}

async fn follow(voice: VoiceCall, call: Call) {
    let mut failures = 0;
    while live(voice, &call.id) {
        if let Ok(mut events) = call.endpoint.call_stream(call.id.clone()).await {
            while let Ok(Some(event)) = events.next().await {
                if !live(voice, &call.id) {
                    return;
                }
                failures = 0;
                match event {
                    CallEvent::Audio {
                        response,
                        sequence,
                        pcm16,
                    } => {
                        play(voice, &call, &response, sequence, &pcm16).await;
                    }
                    CallEvent::State(view) if view.id == call.id => {
                        if view.state != CallState::Active {
                            adopt(voice, call.clone(), view);
                            return;
                        }
                        update(voice, &call.id, |state| {
                            state.call.as_mut().unwrap().view = Some(view)
                        });
                    }
                    CallEvent::Ended(reason) => {
                        finish(voice, &call.id, Some(reason));
                        return;
                    }
                    _ => {}
                }
            }
        }
        if !live(voice, &call.id) {
            return;
        }
        failures += 1;
        if failures > 4 {
            unresolved(
                voice,
                &call.id,
                "The call connection was lost. Check the call.",
            );
            return;
        }
        futures_timer::Delay::new(Duration::from_millis(500 * failures)).await;
        if let Ok(CallStart::Accepted(view)) = call.endpoint.call_view(call.id.clone()).await {
            if !live(voice, &call.id) {
                return;
            }
            if view.state != CallState::Active {
                adopt(voice, call, view);
                return;
            }
        }
    }
}

async fn play(voice: VoiceCall, call: &Call, response: &str, sequence: u64, pcm16: &[u8]) {
    let Some(step) = update(voice, &call.id, |state| {
        state.cursor.accept(response, sequence)
    }) else {
        return;
    };
    match step {
        Step::Drop => return,
        Step::Break | Step::Restart => {
            if let Some(output) = &voice.state.peek().output {
                output.flush();
            }
            if step == Step::Break {
                return;
            }
        }
        Step::Play => {}
    }
    let turn = voice.state.peek().last_turn;
    if !playback_current(voice, &call.id, turn) {
        return;
    }
    let output = voice
        .state
        .peek()
        .output
        .clone()
        .filter(|output| output.active());
    let output = match output {
        Some(output) => output,
        None => {
            let owner = media_interaction::resource_owner(voice.media);
            match open_output(&owner, call.devices.playback.clone()).await {
                Ok(output) => {
                    let output = Rc::new(output);
                    if !playback_current(voice, &call.id, turn) {
                        output.stop();
                        return;
                    }
                    update(voice, &call.id, |state| state.output = Some(output.clone()));
                    output
                }
                Err(error) => {
                    fail_playback(voice, &call.id, &describe_output(&error));
                    return;
                }
            }
        }
    };
    for piece in audio::output_pcm(pcm16).chunks(audio::PIECE_BYTES) {
        let mut polls = 0;
        loop {
            if !playback_current(voice, &call.id, turn) {
                return;
            }
            if !output.active() {
                fail_playback(voice, &call.id, OUTPUT_STOPPED);
                return;
            }
            if output.free_bytes() >= piece.len() {
                break;
            }
            if polls == 300 {
                fail_playback(
                    voice,
                    &call.id,
                    "Audio could not keep up, so this reply was stopped.",
                );
                return;
            }
            polls += 1;
            futures_timer::Delay::new(Duration::from_millis(10)).await;
        }
        if !matches!(output.push(piece), Ok(0)) {
            fail_playback(voice, &call.id, OUTPUT_STOPPED);
            return;
        }
    }
}
fn playback_current(voice: VoiceCall, id: &str, turn: u32) -> bool {
    live(voice, id) && {
        let state = voice.state.peek();
        state.last_turn == turn && !matches!(state.turn, Turn::Holding { .. })
    }
}
async fn open_output(
    owner: &MediaOwner,
    device: Option<String>,
) -> Result<PcmPlayback, ClientError> {
    let mut attempts = 0;
    loop {
        match PcmPlayback::open(
            owner,
            device.clone(),
            audio::OUTPUT_RATE,
            audio::OUTPUT_CHANNELS,
        )
        .await
        {
            Err(ClientError::InvalidRequest) if attempts < 50 => {
                attempts += 1;
                futures_timer::Delay::new(Duration::from_millis(20)).await;
            }
            result => return result,
        }
    }
}
fn fail_playback(voice: VoiceCall, id: &str, text: &str) {
    update(voice, id, |state| {
        drop_output(state);
        state.cursor.interrupt();
        state.error = Some(text.into());
    });
}
fn drop_output(state: &mut State) {
    if let Some(output) = state.output.take() {
        output.stop();
    }
}
fn unresolved(voice: VoiceCall, id: &str, text: &str) {
    update(voice, id, |state| {
        drop_output(state);
        state.phase = Phase::Unresolved;
        state.error = Some(text.into());
    });
}
fn current(voice: VoiceCall, id: &str) -> bool {
    voice
        .state
        .try_peek()
        .is_ok_and(|state| state.call.as_ref().is_some_and(|call| call.id == id))
}
fn live(voice: VoiceCall, id: &str) -> bool {
    current(voice, id) && matches!(voice.state.peek().phase, Phase::Live)
}
fn update<T>(mut voice: VoiceCall, id: &str, edit: impl FnOnce(&mut State) -> T) -> Option<T> {
    let mut state = voice.state.try_write().ok()?;
    state
        .call
        .as_ref()
        .is_some_and(|call| call.id == id)
        .then(|| edit(&mut state))
}
fn snapshot(voice: VoiceCall, phase: impl FnOnce(&Phase) -> bool) -> Option<Call> {
    let state = voice.state.peek();
    if phase(&state.phase) {
        state.call.clone()
    } else {
        None
    }
}
fn set_error(mut voice: VoiceCall, text: &str) {
    let mut state = voice.state.write();
    state.notice = None;
    state.error = Some(text.into());
}
fn in_place(call: &Call) -> bool {
    call.source.app.try_peek().is_ok_and(|app| {
        app.chat.selected_chat as i64 == call.source.chat_id
            && app
                .projects
                .selected_id
                .as_deref()
                .filter(|id| !id.is_empty())
                == call.project()
    }) && call.source.retained_endpoint().is_ok()
}
fn start_request(app: Signal<AppState>, chat_id: i64) -> Result<StartCall, String> {
    let access_scope = access::capture(app)?;
    let state = app.peek();
    let agent = state.effective_agent_id();
    Ok(StartCall {
        operation_id: format!("call-{}", secrets::new_id()),
        chat_id,
        agent_id: (!agent.is_empty()).then_some(agent),
        access_scope,
        project_directory_id: state
            .projects
            .selected_id
            .clone()
            .filter(|id| !id.is_empty()),
        transcribe: false,
    })
}
fn devices() -> Devices {
    try_consume_context::<MediaDevicePreferences>()
        .map(|preferences| {
            let saved = preferences.0.peek();
            Devices {
                capture: saved.capture.clone(),
                playback: saved.playback.clone(),
            }
        })
        .unwrap_or_default()
}
pub(crate) fn blocks_retirement(voice: VoiceCall) -> bool {
    voice
        .state
        .try_peek()
        .map(|state| !state.can_start())
        .unwrap_or(true)
}
pub(crate) fn revoke_physical(mut voice: VoiceCall) {
    if let Ok(mut state) = voice.state.try_write() {
        drop_output(&mut state);
    }
    if voice.media.0.try_peek().is_ok() {
        media_interaction::interrupt(voice.media);
    }
}
/// Starts a call in this chat: the composer's call button, or the phone drawer's Call.
pub(crate) fn start_call(app: Signal<AppState>) {
    if let Some(voice) = try_consume_context::<VoiceCall>() {
        open(app, voice);
    }
}
fn describe_output(error: &ClientError) -> String {
    match error {
        ClientError::InvalidRequest => "Audio is busy or the app is in the background.".into(),
        ClientError::Incompatible => media_audio::support_reason().into(),
        #[cfg(target_arch = "wasm32")]
        ClientError::Forbidden => media_audio::support_reason().into(),
        other => other.to_string(),
    }
}
