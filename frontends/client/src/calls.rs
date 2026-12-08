//! Realtime call requests on the selected runtime. The client sends typed requests,
//! checks every reply against the identity it sent, and decodes stream audio to PCM.
//! It holds no provider key and opens no provider socket. It never resubmits a start or
//! a turn by itself; retrying is always the feature owner's explicit choice.
use crate::{
    connection::ClientError,
    service::{Body, Deadline, FramedJson, ServiceConnection, Transport, MAX_RESPONSE},
};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use kanto_contracts::conversations::calls::{
    valid_call_id, CallEndReason, CallPress, CallRef, CallStart, CallStreamEvent, CallView,
    StartCall, VoiceTurnReceipt, VoiceTurnUpload,
};
use serde_json::json;
use std::{future::Future, time::Duration};

pub use kanto_contracts::conversations::calls::MIN_TURN_BYTES;

/// Longest clip one turn uploads. A longer hold ends the capture at this limit.
pub const MAX_TURN_SECONDS: u16 = 30;
/// Realtime audio is mono PCM16 at 24 kHz, two bytes per sample.
pub const TURN_BYTES_PER_SECOND: usize = 24_000 * 2;
const MAX_TURN_BYTES: usize = MAX_TURN_SECONDS as usize * TURN_BYTES_PER_SECOND;
/// One decoded audio event is about five seconds at most. Larger events are refused.
const MAX_AUDIO_EVENT_BYTES: usize = 256 * 1024;
const MAX_TEXT_BYTES: usize = 256;
/// An upload carries its clip as base64, so it gets longer than an ordinary call.
const TURN_DEADLINE: Duration = Duration::from_secs(60);

/// One stream event with its audio decoded. Audio stays PCM16 mono at 24 kHz.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CallEvent {
    Audio {
        response: String,
        sequence: u64,
        pcm16: Vec<u8>,
    },
    ResponseAudioDone {
        response: String,
    },
    State(CallView),
    Ended(CallEndReason),
}

/// Stream events for one call. Dropping the stream stops reading only; the runtime keeps
/// the call and its work.
pub trait CallEvents {
    fn next(&mut self) -> impl Future<Output = Result<Option<CallEvent>, ClientError>>;
}

pub trait CallConnection {
    type Events: CallEvents;
    /// `request.operation_id` is the call ID. Retrying the same request returns the existing
    /// call, so a lost reply is answered by `call_view` with that same ID.
    fn start_call(
        &self,
        request: StartCall,
    ) -> impl Future<Output = Result<CallStart, ClientError>>;
    fn call_view(&self, call_id: String) -> impl Future<Output = Result<CallStart, ClientError>>;
    fn upload_voice_turn(
        &self,
        call_id: String,
        turn: u32,
        pcm16: Vec<u8>,
    ) -> impl Future<Output = Result<VoiceTurnReceipt, ClientError>>;
    /// Holds output for one push-to-talk press. The runtime refuses a press whose turn is closed.
    fn interrupt_call(
        &self,
        call_id: String,
        turn: u32,
    ) -> impl Future<Output = Result<CallView, ClientError>>;
    /// Clears a held push-to-talk press without admitting a turn, and closes it for this turn.
    fn release_call(
        &self,
        call_id: String,
        turn: u32,
    ) -> impl Future<Output = Result<CallView, ClientError>>;
    fn end_call(&self, call_id: String) -> impl Future<Output = Result<CallView, ClientError>>;
    fn call_stream(
        &self,
        call_id: String,
    ) -> impl Future<Output = Result<Self::Events, ClientError>>;
}

impl<T: Transport> CallConnection for ServiceConnection<T> {
    type Events = FramedJson<T::Body, CallStreamEvent>;

    async fn start_call(&self, request: StartCall) -> Result<CallStart, ClientError> {
        check_call_id(&request.operation_id)?;
        // Zero asks the runtime to create an empty chat in this same accepted start.
        if request.chat_id < 0 {
            return Err(ClientError::InvalidRequest);
        }
        let expected = request.operation_id.clone();
        let wanted_chat = request.chat_id;
        let result: CallStart = self
            .json("/api/calls/start", json!({"request": request}))
            .await?;
        let result = checked_start(result, &expected)?;
        if let CallStart::Accepted(view) = &result {
            if !binds_start(wanted_chat, view) {
                return Err(ClientError::InvalidResponse);
            }
        }
        Ok(result)
    }

    async fn call_view(&self, call_id: String) -> Result<CallStart, ClientError> {
        check_call_id(&call_id)?;
        let result: CallStart = self
            .json(
                "/api/calls/view",
                json!({"request": CallRef { call_id: call_id.clone() }}),
            )
            .await?;
        checked_start(result, &call_id)
    }

    async fn upload_voice_turn(
        &self,
        call_id: String,
        turn: u32,
        pcm16: Vec<u8>,
    ) -> Result<VoiceTurnReceipt, ClientError> {
        check_call_id(&call_id)?;
        if pcm16.len() < MIN_TURN_BYTES
            || pcm16.len() > MAX_TURN_BYTES
            || !pcm16.len().is_multiple_of(2)
        {
            return Err(ClientError::InvalidRequest);
        }
        let request = VoiceTurnUpload {
            call_id,
            turn,
            pcm16_b64: STANDARD.encode(&pcm16),
        };
        let receipt: VoiceTurnReceipt = self
            .json_with(
                "/api/calls/turn",
                json!({"request": request}),
                Deadline::Unary(TURN_DEADLINE),
                MAX_RESPONSE,
            )
            .await?;
        if receipt.turn != turn {
            return Err(ClientError::InvalidResponse);
        }
        Ok(receipt)
    }

    async fn interrupt_call(&self, call_id: String, turn: u32) -> Result<CallView, ClientError> {
        press_reply(self, "/api/calls/interrupt", call_id, turn).await
    }

    async fn release_call(&self, call_id: String, turn: u32) -> Result<CallView, ClientError> {
        press_reply(self, "/api/calls/release", call_id, turn).await
    }

    async fn end_call(&self, call_id: String) -> Result<CallView, ClientError> {
        call_reply(self, "/api/calls/end", call_id).await
    }

    async fn call_stream(&self, call_id: String) -> Result<Self::Events, ClientError> {
        check_call_id(&call_id)?;
        let body = self
            .0
            .post(
                "/api/calls/stream",
                json!({"request": CallRef { call_id }}),
                Deadline::Stream,
            )
            .await?;
        Ok(FramedJson::new(body))
    }
}

impl<B: Body> CallEvents for FramedJson<B, CallStreamEvent> {
    async fn next(&mut self) -> Result<Option<CallEvent>, ClientError> {
        match self.next_item().await? {
            Some(event) => decode_event(event).map(Some),
            None => Ok(None),
        }
    }
}

/// A start for an existing chat keeps that chat. A start for a new chat (zero) must name the
/// chat the runtime created in that same start.
fn binds_start(wanted_chat: i64, view: &CallView) -> bool {
    if wanted_chat == 0 {
        view.chat_id >= 1
    } else {
        view.chat_id == wanted_chat
    }
}

/// A press reply names the call and the monotonic turn of the press it answers.
async fn press_reply<T: Transport>(
    connection: &ServiceConnection<T>,
    path: &'static str,
    call_id: String,
    turn: u32,
) -> Result<CallView, ClientError> {
    check_call_id(&call_id)?;
    if turn == 0 {
        return Err(ClientError::InvalidRequest);
    }
    let press = CallPress {
        call_id: call_id.clone(),
        turn,
    };
    let view: CallView = connection.json(path, json!({"request": press})).await?;
    checked_view(view, &call_id)
}

/// A call-level reply: a view that must describe the call that was asked for.
async fn call_reply<T: Transport>(
    connection: &ServiceConnection<T>,
    path: &'static str,
    call_id: String,
) -> Result<CallView, ClientError> {
    check_call_id(&call_id)?;
    let view: CallView = connection
        .json(
            path,
            json!({"request": CallRef { call_id: call_id.clone() }}),
        )
        .await?;
    checked_view(view, &call_id)
}

fn decode_event(event: CallStreamEvent) -> Result<CallEvent, ClientError> {
    Ok(match event {
        CallStreamEvent::Audio {
            response,
            sequence,
            pcm16_b64,
        } => {
            check_response_id(&response)?;
            let pcm16 = STANDARD
                .decode(pcm16_b64)
                .map_err(|_| ClientError::InvalidResponse)?;
            if pcm16.is_empty()
                || pcm16.len() > MAX_AUDIO_EVENT_BYTES
                || !pcm16.len().is_multiple_of(2)
            {
                return Err(ClientError::InvalidResponse);
            }
            CallEvent::Audio {
                response,
                sequence,
                pcm16,
            }
        }
        CallStreamEvent::ResponseAudioDone { response } => {
            check_response_id(&response)?;
            CallEvent::ResponseAudioDone { response }
        }
        CallStreamEvent::State { view } => CallEvent::State(bounded_view(view)?),
        CallStreamEvent::Ended { reason } => CallEvent::Ended(reason),
    })
}

fn checked_start(result: CallStart, expected: &str) -> Result<CallStart, ClientError> {
    match result {
        CallStart::Accepted(view) => checked_view(view, expected).map(CallStart::Accepted),
        CallStart::Refused { call_id, message } => {
            if call_id != expected
                || check_call_id(&call_id).is_err()
                || message.is_empty()
                || message.len() > 1024
            {
                return Err(ClientError::InvalidResponse);
            }
            Ok(CallStart::Refused { call_id, message })
        }
    }
}

fn checked_view(view: CallView, expected: &str) -> Result<CallView, ClientError> {
    if view.id != expected {
        return Err(ClientError::InvalidResponse);
    }
    bounded_view(view)
}

fn bounded_view(view: CallView) -> Result<CallView, ClientError> {
    let texts = [
        &view.provider_id,
        &view.account_id,
        &view.model,
        &view.voice,
    ];
    let bounded = check_call_id(&view.id).is_ok()
        && view.chat_id >= 1
        && view.capture_limit_seconds >= 1
        && texts.iter().all(|text| text.len() <= MAX_TEXT_BYTES)
        && view
            .transcription_model
            .as_ref()
            .is_none_or(|text| text.len() <= MAX_TEXT_BYTES);
    if bounded {
        Ok(view)
    } else {
        Err(ClientError::InvalidResponse)
    }
}

fn check_call_id(id: &str) -> Result<(), ClientError> {
    if valid_call_id(id) {
        Ok(())
    } else {
        Err(ClientError::InvalidRequest)
    }
}

fn check_response_id(response: &str) -> Result<(), ClientError> {
    if (1..=MAX_TEXT_BYTES).contains(&response.len()) {
        Ok(())
    } else {
        Err(ClientError::InvalidResponse)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_contracts::conversations::calls::CallState;

    fn view(id: &str) -> CallView {
        CallView {
            id: id.into(),
            chat_id: 7,
            state: CallState::Active,
            provider_id: "openai".into(),
            account_id: "account".into(),
            model: "realtime".into(),
            voice: "marin".into(),
            transcription_model: None,
            capture_limit_seconds: 30,
            ends_at: 0,
            end_reason: None,
        }
    }

    #[test]
    fn a_start_reply_names_the_chat_the_start_asked_for() {
        assert!(binds_start(0, &view("call-a")));
        assert!(binds_start(7, &view("call-a")));
        assert!(!binds_start(8, &view("call-a")));
    }

    #[test]
    fn call_identities_are_bounded_plain_ids() {
        assert!(check_call_id("call-1a2b-3").is_ok());
        assert!(check_call_id(&"a".repeat(128)).is_ok());
        assert!(check_call_id("").is_err());
        assert!(check_call_id(&"a".repeat(129)).is_err());
        assert!(check_call_id("call id").is_err());
        assert!(check_call_id("call/1").is_err());
    }

    #[test]
    fn a_reply_about_another_call_is_refused() {
        assert!(checked_view(view("call-a"), "call-a").is_ok());
        assert_eq!(
            checked_view(view("call-b"), "call-a"),
            Err(ClientError::InvalidResponse)
        );
    }

    #[test]
    fn stream_audio_decodes_to_whole_samples_and_stays_bounded() {
        let pcm = vec![1u8, 0, 2, 0];
        let event = CallStreamEvent::Audio {
            response: "r1".into(),
            sequence: 3,
            pcm16_b64: STANDARD.encode(&pcm),
        };
        assert_eq!(
            decode_event(event).unwrap(),
            CallEvent::Audio {
                response: "r1".into(),
                sequence: 3,
                pcm16: pcm,
            }
        );
        let odd = CallStreamEvent::Audio {
            response: "r1".into(),
            sequence: 4,
            pcm16_b64: STANDARD.encode([1u8, 2, 3]),
        };
        assert_eq!(decode_event(odd), Err(ClientError::InvalidResponse));
        let oversized = CallStreamEvent::Audio {
            response: "r1".into(),
            sequence: 5,
            pcm16_b64: STANDARD.encode(vec![0u8; MAX_AUDIO_EVENT_BYTES + 2]),
        };
        assert_eq!(decode_event(oversized), Err(ClientError::InvalidResponse));
    }
    #[test]
    fn refused_start_is_bound_to_the_requested_id_without_a_fabricated_chat() {
        let refusal = CallStart::Refused {
            call_id: "call-a".into(),
            message: "The call did not start.".into(),
        };
        assert_eq!(checked_start(refusal.clone(), "call-a").unwrap(), refusal);
        assert_eq!(
            checked_start(refusal.clone(), "call-b"),
            Err(ClientError::InvalidResponse)
        );
        let wire = serde_json::to_value(&refusal).unwrap();
        assert_eq!(
            wire,
            json!({"refused":{"call_id":"call-a","message":"The call did not start."}})
        );
        assert_eq!(serde_json::from_value::<CallStart>(wire).unwrap(), refusal);
        assert!(serde_json::from_value::<CallStart>(json!({"accepted":null})).is_err());
    }
}
