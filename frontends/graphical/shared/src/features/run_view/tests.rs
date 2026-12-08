use super::*;
use crate::features::chat_sessions::{pending_send, state};
use crate::primitives::controls::Div;
use futures_util::FutureExt;
use kanto_contracts::runs::{
    submissions::{
        ComposerAdmission, ComposerDraftDisposition, ComposerStartup, ComposerSubmissionReceipt,
        ComposerSubmissionReference,
    },
    StartedAgentRun,
};

pub(super) fn admission(reference: ComposerSubmissionReference, chat_id: i64) -> ComposerAdmission {
    ComposerAdmission {
        receipt: ComposerSubmissionReceipt {
            reference,
            run: StartedAgentRun {
                run_id: "accepted-run".into(),
                chat_id,
                title: "Accepted elsewhere".into(),
            },
            user_message_id: 10,
            accepted_at: 42,
            draft: ComposerDraftDisposition::NotSubmitted,
        },
        startup: ComposerStartup::BoundaryFailed,
    }
}

#[test]
fn late_acceptance_is_discoverable_and_does_not_replace_newer_intent() {
    fn fixture() -> Element {
        let relay = crate::features::authority_retirement::provide();
        crate::features::authority_retirement::provide_root_authority(&relay.capture());
        let mut app = use_signal(AppState::default);
        use_hook(move || {
            app.with_mut(|s| {
                s.auth.binding = Some(kanto_contracts::identity::SessionBinding {
                    runtime_id: "a".repeat(32),
                    principal_id: "alice".into(),
                    session_id: "b".repeat(64),
                });
                state::synchronize(s);
                s.chat.pending_submission = Some(Edit::default());
                s.chat.pending_run_chat_id = Some(0);
            });
            let (send, reference) = pending_send::retain_pending_for_test(app);
            assert!(send.source.current());
            app.write()
                .runtime
                .set_model_override("provider", "b".into());
            app.write()
                .runtime
                .set_model_override("provider", "a".into());
            assert!(
                !send.source.current(),
                "returning pins must not revive old intent"
            );

            app.with_mut(|s| state::activate(s, 42)).unwrap();
            app.write().chat.input = "newer draft".into();
            let newer_owner = crate::features::chat_sessions::active_owner(&app.peek());
            crate::features::conversations::run::message_sent(send, admission(reference, 7))
                .now_or_never()
                .expect("a late acceptance settles without a view read");
            assert_eq!(app.peek().projects.chats[0].id, 7);
            assert_eq!(app.peek().chat.selected_chat, 42);
            assert_eq!(app.peek().chat.input, "newer draft");
            assert_eq!(
                crate::features::chat_sessions::active_owner(&app.peek()),
                newer_owner
            );
            assert!(app.peek().chat.submission_notice.is_none());

            app.with_mut(|s| state::activate(s, 7)).unwrap();
            assert!(app.peek().chat.pending_submission.is_none());
            assert!(app.peek().chat.pending_run_chat_id.is_none());
            assert!(app.peek().chat.submission_notice.is_some());

            app.with_mut(|s| state::activate(s, 0)).unwrap();
            app.write().chat.pending_submission = Some(Edit::default());
            let (old_send, reference) = pending_send::retain_pending_for_test(app);
            app.write().auth.binding = Some(kanto_contracts::identity::SessionBinding {
                runtime_id: "1".repeat(32),
                principal_id: "another-principal".into(),
                session_id: "2".repeat(64),
            });
            crate::features::conversations::run::message_sent(old_send, admission(reference, 8))
                .now_or_never()
                .expect("a different owner never reconciles the old view");
            assert!(app.peek().projects.chats.iter().all(|chat| chat.id != 8));

            let loading = capture(app);
            app.write().chat.loading_chat = true;
            app.write()
                .runtime
                .set_thinking_override(kanto_contracts::providers::ThinkingVariant::Default);
            assert!(!loading.current());
            loading.release_loading();
            assert!(!app.peek().chat.loading_chat);
            app.write().chat.clear_attachments();
            app.write().chat.loading_chat = true;
            loading.release_loading();
            assert!(
                app.peek().chat.loading_chat,
                "an earlier load cannot settle a newer loading generation"
            );
        });
        rsx! { Div {} }
    }
    VirtualDom::new(fixture).rebuild_in_place();
}
