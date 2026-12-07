//! The call keeps its original endpoint; the daemon owns its durable state.
use crate::{
    features::{run_view::Source, session::Endpoint},
    platform::media_audio::PcmPlayback,
};
use kanto_contracts::conversations::calls::{CallEndReason, CallView, StartCall};
use std::{
    rc::Rc,
    sync::{atomic::AtomicBool, Arc},
};

#[derive(Default)]
pub(crate) struct State {
    pub(crate) open: bool,
    pub(crate) phase: Phase,
    pub(crate) call: Option<Call>,
    pub(crate) consent: Option<Consent>,
    pub(crate) error: Option<String>,
    pub(crate) notice: Option<String>,
    pub(crate) output: Option<Rc<PcmPlayback>>,
    pub(crate) cursor: Cursor,
    pub(crate) turn: Turn,
    pub(crate) last_turn: u32,
}

impl State {
    pub(crate) fn can_start(&self) -> bool {
        matches!(self.phase, Phase::Idle | Phase::Ended(_))
    }
}

#[derive(Clone, Default)]
pub(crate) enum Phase {
    #[default]
    Idle,
    Starting,
    Checking,
    Unresolved,
    Ending,
    Live,
    Ended(Option<CallEndReason>),
}

#[derive(Clone)]
pub(crate) struct Call {
    pub(crate) source: Source,
    pub(crate) endpoint: Endpoint,
    pub(crate) id: String,
    pub(crate) devices: Devices,
    // None means only the hang-up may be retried, never the start.
    pub(crate) start: Option<StartCall>,
    pub(crate) view: Option<CallView>,
}

impl Call {
    pub(crate) fn project(&self) -> Option<&str> {
        self.start
            .as_ref()
            .and_then(|start| start.project_directory_id.as_deref())
    }
}

#[derive(Clone, Default)]
pub(crate) enum Turn {
    #[default]
    Quiet,
    Holding {
        turn: u32,
        pointer: Option<i32>,
        release: Arc<AtomicBool>,
    },
    Sending {
        turn: u32,
    },
    Unconfirmed {
        turn: u32,
        clip: Rc<Vec<u8>>,
    },
}

impl Turn {
    pub(super) fn is_holding(&self, turn: u32) -> bool {
        matches!(self, Self::Holding { turn: held, .. } if *held == turn)
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Consent {
    pub(crate) microphone: bool,
    pub(crate) upload: bool,
    pub(crate) voice: String,
}
impl Consent {
    pub(crate) fn allows_call(&self) -> bool {
        self.microphone && self.upload
    }
}

#[derive(Clone, Default)]
pub(crate) struct Devices {
    pub(crate) capture: Option<String>,
    pub(crate) playback: Option<String>,
}

#[derive(Clone, Default)]
pub(crate) struct Cursor {
    response: Option<String>,
    next: u64,
    dropping: bool,
}
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Step {
    Play,
    Restart,
    Break,
    Drop,
}
impl Cursor {
    pub(crate) fn accept(&mut self, response: &str, sequence: u64) -> Step {
        let restart = self.dropping || self.response.is_none();
        let switched = self.response.as_deref() != Some(response);
        if switched {
            self.response = Some(response.to_owned());
            self.next = sequence;
            self.dropping = false;
        }
        if self.dropping {
            return Step::Drop;
        }
        let Some(next) = sequence.checked_add(1).filter(|_| sequence == self.next) else {
            self.dropping = true;
            return Step::Break;
        };
        self.next = next;
        if switched && restart {
            Step::Restart
        } else {
            Step::Play
        }
    }
    pub(crate) fn interrupt(&mut self) {
        self.dropping = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn consecutive_responses_append_without_discarding_queued_speech() {
        let mut cursor = Cursor::default();
        assert_eq!(cursor.accept("r1", 0), Step::Restart);
        assert_eq!(cursor.accept("r1", 1), Step::Play);
        assert_eq!(cursor.accept("r2", 0), Step::Play);
        assert_eq!(cursor.accept("r2", 1), Step::Play);
    }
    #[test]
    fn a_gap_ends_the_response_and_its_later_audio_is_dropped() {
        let mut cursor = Cursor::default();
        assert_eq!(cursor.accept("r1", 0), Step::Restart);
        assert_eq!(cursor.accept("r1", 2), Step::Break);
        assert_eq!(cursor.accept("r1", 3), Step::Drop);
    }
    #[test]
    fn an_interrupt_drops_late_audio_of_that_response_only() {
        let mut cursor = Cursor::default();
        assert_eq!(cursor.accept("r1", 0), Step::Restart);
        cursor.interrupt();
        assert_eq!(cursor.accept("r1", 1), Step::Drop);
        assert_eq!(cursor.accept("r2", 0), Step::Restart);
    }
}
