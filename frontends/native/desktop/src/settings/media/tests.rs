use super::*;
use gpui::{AppContext, TestAppContext};

fn session() -> Session {
    Session {
        machine: None,
        connection: kanto_client::http::HttpConnection::new("http://localhost:9", "test")
            .unwrap()
            .into(),
        runtime_id: "test".into(),
    }
}

#[gpui::test]
fn reload_preserves_media_draft_and_original_revision(cx: &mut TestAppContext) {
    let page = cx.new(|cx| MediaPage::new(session(), cx));
    page.update(cx, |page, cx| {
        let saved = MediaSettingsView {
            revision: 1,
            settings: MediaSettings::default(),
        };
        page.accept(saved.clone(), cx);
        page.set_flag(Flag::Microphone, true, cx);
        page.accept(
            MediaSettingsView {
                revision: 2,
                ..saved
            },
            cx,
        );
        assert!(page.draft.as_ref().unwrap().privacy.allow_microphone);
        assert_eq!(page.base_revision, 1);
        assert_eq!(page.saved.as_ref().unwrap().revision, 2);
        page.discard(cx);
        assert!(!page.draft.as_ref().unwrap().privacy.allow_microphone);
        assert_eq!(page.base_revision, 2);
    });
}

#[gpui::test]
fn failed_media_reload_and_rejected_save_keep_the_draft(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::toast::install(cx);
    });
    let page = cx.new(|cx| MediaPage::new(session(), cx));
    page.update(cx, |page, cx| {
        page.accept(
            MediaSettingsView {
                revision: 1,
                settings: MediaSettings::default(),
            },
            cx,
        );
        page.set_choice(Field::SpeechVoice, "nova".into(), cx);
        let draft = page.draft.clone().unwrap();
        page.finish_read(
            Err(ClientError::Offline),
            Err(ClientError::Offline),
            true,
            cx,
        );
        assert_eq!(page.draft.as_ref(), Some(&draft));
        assert!(page.message.is_none());
        let raw = page.raw_text(cx);
        page.finish_save(Err(ClientError::Offline), &draft, &raw, cx);
        assert_eq!(page.draft.as_ref(), Some(&draft));
        assert!(page.message.is_none());
        assert_eq!(
            crate::toast::shown(cx).as_deref(),
            Some("Couldn't save the media settings.")
        );
    });
}

#[test]
fn disabled_media_model_has_only_its_name_and_no_selection_action() {
    let choice = MediaChoice {
        kind: MediaKind::Image,
        label: "Test model".into(),
        model_name: "Test model".into(),
        selection: ModelSelection::PoolAlias {
            pool_id: "test".into(),
            alias_id: "test".into(),
            revision: 1,
        },
        available: false,
        supports_image_edit: false,
        reason: Some("private details".into()),
    };
    assert_eq!(model_option(&choice), ("Test model", None));
}

#[gpui::test]
fn dismissing_media_options_keeps_unsaved_changes(cx: &mut TestAppContext) {
    let page = cx.new(|cx| MediaPage::new(session(), cx));
    page.update(cx, |page, cx| {
        page.accept(
            MediaSettingsView {
                revision: 1,
                settings: MediaSettings::default(),
            },
            cx,
        );
        page.inspecting = Some(MediaKind::Speech);
        page.set_choice(Field::SpeechVoice, "nova".into(), cx);
        assert!(page.dismiss_dialog(cx));
        assert!(page.inspecting.is_none());
        assert_eq!(page.draft.as_ref().unwrap().speech.voice, "nova");
        assert!(!page.dismiss_dialog(cx));
    });
}
