use super::*;
use kanto_contracts::media_settings::MediaSettings;

fn view(microphone: bool, upload: bool, model: bool) -> MediaSettingsView {
    let mut settings = MediaSettings::default();
    settings.privacy.allow_microphone = microphone;
    settings.privacy.allow_provider_upload = upload;
    settings.selections.transcription =
        model.then(
            || kanto_contracts::providers::pools::ModelSelection::PoolAlias {
                pool_id: "p".into(),
                alias_id: "a".into(),
                revision: 1,
            },
        );
    MediaSettingsView {
        revision: 1,
        settings,
    }
}

#[test]
fn the_mic_needs_microphone_upload_consent_and_a_transcription_model() {
    assert!(allows(&view(true, true, true)));
    assert!(!allows(&view(false, true, true)));
    assert!(!allows(&view(true, false, true)));
    assert!(!allows(&view(true, true, false)));
}

#[test]
fn the_listening_clock_reads_minutes_and_seconds() {
    assert_eq!(clock(0.0), "0:00");
    assert_eq!(clock(3_400.0), "0:03");
    assert_eq!(clock(75_000.0), "1:15");
    assert_eq!(clock(-5.0), "0:00");
}

fn row(phase: Phase) -> String {
    fn scene(phase: Phase) -> Element {
        let media = ForegroundMedia(use_signal(|| State {
            phase,
            ..State::default()
        }));
        rsx! { DictationRow { media } }
    }
    let mut dom = VirtualDom::new_with_props(scene, phase);
    dom.rebuild_in_place();
    dioxus::ssr::render(&dom)
}

#[test]
fn the_row_says_listening_with_cancel_and_done_then_writing_it_down() {
    assert!(!row(Phase::Idle).contains("dictation-label"));
    let listening = row(Phase::Listening { since: now_ms() });
    assert!(listening.contains("Listening"));
    assert!(listening.contains("Cancel dictation"));
    assert!(listening.contains(">Done<"));
    let writing = row(Phase::Writing);
    assert!(writing.contains("Writing it down…"));
    assert!(!writing.contains("Done"));
}

#[test]
fn cancel_drops_the_clip_and_stops_listening() {
    fn scene() -> Element {
        let media = ForegroundMedia(use_signal(|| State {
            phase: Phase::Listening { since: 0.0 },
            stop_clip: Some(Arc::new(AtomicBool::new(false))),
            ..State::default()
        }));
        let stop_clip = media.0.peek().stop_clip.clone().unwrap();
        let flight = media.0.peek().flight.clone();
        cancel(media);
        assert!(stop_clip.load(Ordering::Acquire));
        assert_eq!(media.0.peek().phase, Phase::Idle);
        assert!(media.0.peek().flight != flight);
        assert!(!blocks_retirement(media));
        rsx! {}
    }
    VirtualDom::new(scene).rebuild_in_place();
}
