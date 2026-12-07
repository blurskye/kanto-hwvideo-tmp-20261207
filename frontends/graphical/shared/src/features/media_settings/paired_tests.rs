use super::*;
use crate::features::settings_services::{
    paired_tests::{mount, mount_panel, pump, Transport, EXACT},
    RequestOwner,
};
fn panel(app: Signal<AppState>) -> Element {
    rsx! {MediaSettingsPanel {app, compact: true}}
}
fn desktop_panel(app: Signal<AppState>) -> Element {
    rsx! {MediaSettingsPanel {app}}
}
fn transport() -> Transport {
    Transport::new(|path, _| match path {
        "/api/settings/media/load" => Ok(serde_json::to_vec(&MediaSettingsView {
            revision: 3,
            settings: Default::default(),
        })
        .unwrap()),
        "/api/settings/media/choices" => Ok(serde_json::to_vec(&MediaChoices {
            choices: vec![MediaChoice {
                supports_image_edit: false,
                kind: MediaKind::Speech,
                label: "Paired media route".into(),
                model_name: "speech".into(),
                selection: kanto_contracts::providers::pools::ModelSelection::PoolAlias {
                    pool_id: "fixture-pool".into(),
                    alias_id: "speech".into(),
                    revision: 3,
                },
                available: false,
                reason: Some("Fixture metadata, not an accepted engine".into()),
            }],
            partial: false,
        })
        .unwrap()),
        _ => panic!("unexpected effect: {path}"),
    })
}
#[tokio::test]
async fn actual_media_panel_uses_genuine_pair_and_fresh_checks_without_acquisition_or_inference() {
    let transport = transport();
    let (mut dom, probe) = mount_panel(transport.owner().await, Some(panel));
    pump(&mut dom);
    assert!(probe.borrow().app.unwrap().peek().auth.binding.is_none());
    assert!(dioxus::ssr::render(&dom).contains("Paired media route"));
    let calls = transport.calls.borrow();
    for path in ["/api/settings/media/load", "/api/settings/media/choices"] {
        let at = calls.iter().position(|p| p == path).unwrap();
        assert_eq!(calls[at - 1], "/api/auth/status");
        assert_eq!(calls[at + 1], "/api/auth/status");
    }
    assert!(calls.iter().all(|p| matches!(
        p.as_str(),
        "/api/auth/status" | "/api/settings/media/load" | "/api/settings/media/choices"
    )));
}
#[tokio::test]
async fn media_settings_desktop_page_uses_rows_and_dropdowns() {
    let transport = transport();
    let (mut dom, _) = mount_panel(transport.owner().await, Some(desktop_panel));
    pump(&mut dom);
    let html = dioxus::ssr::render(&dom);
    for label in [
        "Microphone",
        "Use the microphone",
        "Read replies aloud",
        "Media",
        "Image generation",
        "Video generation",
        "Transcription",
        "Realtime voice",
        "Speech model",
        "Send media to the provider",
    ] {
        assert!(html.contains(label), "missing {label}");
    }
    assert!(!html.contains("Speaker"));
    assert!(!html.contains("<select"));
    // Nothing is chosen, so no row opens options and nothing is saved.
    assert!(!html.contains("sk-chevron"));
    assert!(!transport
        .calls
        .borrow()
        .iter()
        .any(|p| p == "/api/settings/media/save"));
}
#[tokio::test]
async fn failed_postload_proof_never_acquires_route_metadata_or_publishes_old_reply() {
    let transport = transport();
    let owner = transport.owner().await;
    let release = transport.delay("/api/settings/media/load");
    let (mut dom, _) = mount_panel(owner, Some(panel));
    pump(&mut dom);
    transport.status.borrow_mut().authenticated = false;
    release.send(()).unwrap();
    pump(&mut dom);
    assert!(!dioxus::ssr::render(&dom).contains("Paired media route"));
    assert!(!transport
        .calls
        .borrow()
        .iter()
        .any(|p| p == "/api/settings/media/choices"));
}
#[tokio::test]
async fn original_media_draft_is_runtime_scoped_but_device_choices_and_exact_composer_are_independent(
) {
    let transport = transport();
    let (_dom, probe) = mount(transport.owner().await);
    let mut app = probe.borrow().app.unwrap();
    app.write().chat.input = EXACT.into();
    let source = RequestOwner::runtime(probe.borrow().source.clone().unwrap());
    assert_eq!(source.revalidate().await, Ok(()));
    let view = MediaSettingsView {
        revision: 3,
        settings: Default::default(),
    };
    let mut draft = Draft {
        baseline: view.settings.clone(),
        view,
        source,
        activity: Default::default(),
    };
    draft.view.settings.speech.voice = "echo".into();
    draft.activity.edited();
    draft.activity.composition(true);
    let device = media_audio::DevicePreferences {
        capture: Some("this-device-capture".into()),
        playback: Some("this-device-playback".into()),
    };
    app.write().ui.project_selection_view = Default::default();
    app.write().ui.project_selection_view = Default::default();
    assert!(draft.source.current());
    app.write().runtime.selection_epoch = Default::default();
    app.write().runtime.selection_epoch = Default::default();
    assert!(!draft.source.current());
    assert_eq!(draft.view.revision, 3);
    assert_eq!(draft.view.settings.speech.voice, "echo");
    assert!(draft.activity.composing);
    assert_eq!(app.peek().chat.input.as_bytes(), EXACT.as_bytes());
    assert_eq!(device.capture.as_deref(), Some("this-device-capture"));
}
