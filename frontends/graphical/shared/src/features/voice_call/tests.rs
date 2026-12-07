use super::{
    actions,
    state::{Phase, Turn},
    *,
};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

#[test]
fn releasing_sends_the_clip_but_closing_stops_capture_without_sending() {
    fn fixture() -> Element {
        let media = super::super::media_interaction::ForegroundMedia(use_signal(Default::default));
        let mut voice = provide(media);
        use_hook(move || {
            let owner = super::super::media_interaction::resource_owner(media);
            owner.set_foreground(true);
            let lease = owner.claim().unwrap();
            let released = Arc::new(AtomicBool::new(false));
            {
                let mut state = voice.state.write();
                state.open = true;
                state.phase = Phase::Live;
                state.turn = Turn::Holding {
                    turn: 1,
                    pointer: None,
                    release: released.clone(),
                };
            }
            assert!(voice.state.peek().turn.is_holding(1));
            actions::release(voice, None);
            assert!(released.load(Ordering::Acquire));
            assert!(lease.active(), "release lets the capture finish normally");
            released.store(false, Ordering::Release);
            actions::close(voice);
            assert!(!lease.active());
            assert!(
                !voice.state.peek().turn.is_holding(1),
                "a completed clip arriving after Close must fail the capture completion check"
            );
            assert!(
                !released.load(Ordering::Acquire),
                "closing must not upload a held clip"
            );
            assert!(!voice.state.peek().open);
            assert!(
                matches!(voice.state.peek().phase, Phase::Live),
                "hiding is not hanging up"
            );
            assert!(actions::blocks_retirement(voice));
            voice.state.write().phase = Phase::Ended(None);
            assert!(!actions::blocks_retirement(voice));
        });
        rsx! {}
    }
    VirtualDom::new(fixture).rebuild_in_place();
}

#[cfg(target_os = "linux")]
#[test]
fn close_rejects_a_completed_clip_before_the_capture_callback() {
    use super::state::Call;
    use crate::{features::run_view, models::AppState};
    use futures_util::FutureExt;
    use kanto_client::{
        calls::MIN_TURN_BYTES, connection::ClientError, in_process::InProcessConnection,
    };

    fn fixture() -> Element {
        let app = use_signal(AppState::default);
        let media = super::super::media_interaction::ForegroundMedia(use_signal(Default::default));
        let mut voice = provide(media);
        use_hook(move || {
            let call = Call {
                source: run_view::capture(app),
                endpoint: InProcessConnection::from_dispatch(|path, _, _| {
                    assert_eq!(path, "/api/calls/release", "cancelled clip must not upload");
                    Box::pin(async { Err(ClientError::Offline) })
                }),
                id: "call-fixture".into(),
                devices: Default::default(),
                start: None,
                view: None,
            };
            {
                let mut state = voice.state.write();
                state.open = true;
                state.call = Some(call.clone());
                state.phase = Phase::Live;
                state.turn = Turn::Holding {
                    turn: 1,
                    pointer: None,
                    release: Arc::new(AtomicBool::new(false)),
                };
            }
            let completed = Ok(vec![0; MIN_TURN_BYTES]);
            actions::close(voice);
            actions::complete_capture(voice, call, 1, completed)
                .now_or_never()
                .expect("late capture must settle without waiting");
            assert!(matches!(voice.state.peek().turn, Turn::Quiet));
        });
        VNode::empty()
    }

    let mut dom = VirtualDom::new(fixture);
    dom.rebuild_in_place();
    dom.render_immediate_to_vec();
}
