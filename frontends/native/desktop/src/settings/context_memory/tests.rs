use super::known::{place_and_when, Answer, How, Known};
use super::*;
use gpui::{AppContext, TestAppContext};
use kanto_contracts::memory::{
    ForgetMemoryResult, MemoryFact, ProviderEmbeddingConsent, ScopedMemoryMatch,
};
use kanto_contracts::providers::catalog::ModelProtocol;

fn session() -> Session {
    Session {
        runtime_id: "a".repeat(32),
        ..crate::settings::tests::session()
    }
}

fn page(cx: &mut TestAppContext) -> Entity<ContextMemoryPage> {
    crate::settings::tests::runtime(cx);
    cx.new(|cx| ContextMemoryPage::new(session(), cx))
}

fn snapshot(revision: i64, settings: MemorySettings) -> MemorySettingsSnapshot {
    MemorySettingsSnapshot { revision, settings }
}

fn descriptor(id: &str, provider: bool, ready: bool) -> EmbeddingDescriptor {
    EmbeddingDescriptor {
        id: id.into(),
        label: id.into(),
        source: "Test".into(),
        dimensions: 3,
        ready,
        provider: provider.then(|| ProviderEmbeddingConsent {
            provider_id: "openai".into(),
            account_id: "main".into(),
            model_id: id.into(),
            protocol: ModelProtocol::OpenAiCompatible,
            dimensions: 3,
            consented_revision: 1,
        }),
    }
}

/// The settings the page's save on its way carries.
fn sent(page: &ContextMemoryPage) -> (SubmitMemoryOperation, MemorySettingsSnapshot) {
    let sent = page.pending.clone().expect("a save on its way");
    let MemoryOperationIntent::Settings(save) = &sent.intent else {
        panic!("a settings save");
    };
    let value = save.value.clone();
    (sent, value)
}

fn status(sent: &SubmitMemoryOperation, outcome: MemoryOperationOutcome) -> MemoryOperationStatus {
    MemoryOperationStatus {
        reference: sent.reference.clone(),
        expected_revision: Some(1),
        outcome,
    }
}

#[gpui::test]
fn a_change_saves_at_once_and_the_next_waits_for_its_answer(cx: &mut TestAppContext) {
    page(cx).update(cx, |page, cx| {
        page.show(snapshot(1, MemorySettings::default()), cx);
        page.set_layer(true, true, cx);
        let (submitted, value) = sent(page);
        assert_eq!(value.revision, 1);
        assert!(value.settings.layers.agent);
        page.set_layer(false, false, cx);
        assert!(page.draft.as_ref().unwrap().layers.file);
        page.busy = false;
        let confirmed = snapshot(2, value.settings.clone());
        page.answered(
            Ok(status(
                &submitted,
                MemoryOperationOutcome::ConfirmedSettings(confirmed),
            )),
            cx,
        );
        assert!(page.pending.is_none());
        assert_eq!(page.saved.as_ref().unwrap().revision, 2);
        assert!(page.saved_tick.is_some());
        assert_eq!(page.error, None);
    });
}

#[gpui::test]
fn an_unanswered_save_is_checked_never_sent_again(cx: &mut TestAppContext) {
    page(cx).update(cx, |page, cx| {
        page.show(snapshot(1, MemorySettings::default()), cx);
        page.set_layer(true, true, cx);
        let (submitted, _) = sent(page);
        page.answered(Ok(status(&submitted, MemoryOperationOutcome::Unknown)), cx);
        assert_eq!(page.error, Some(UNCONFIRMED));
        assert!(!page.can_retry);
        assert!(page.pending.as_ref() == Some(&submitted));
        page.set_layer(false, false, cx);
        assert!(page.pending.as_ref() == Some(&submitted));
        page.answered(
            Ok(status(&submitted, MemoryOperationOutcome::NotObserved)),
            cx,
        );
        assert_eq!(page.error, Some(NOT_OBSERVED));
        assert!(page.can_retry);
    });
}

#[gpui::test]
fn a_stale_change_stays_until_it_is_discarded(cx: &mut TestAppContext) {
    page(cx).update(cx, |page, cx| {
        page.show(snapshot(1, MemorySettings::default()), cx);
        page.set_layer(true, true, cx);
        let (submitted, _) = sent(page);
        page.answered(
            Ok(status(
                &submitted,
                MemoryOperationOutcome::Refused(MemoryOperationRefusal::VersionConflict),
            )),
            cx,
        );
        assert!(page.conflict);
        assert_eq!(page.error, Some(STALE));
        page.busy = false;
        let mut elsewhere = MemorySettings::default();
        elsewhere.layers.file = false;
        page.show(snapshot(3, elsewhere.clone()), cx);
        assert_eq!(page.saved.as_ref().unwrap().revision, 3);
        assert!(page.draft.as_ref().unwrap().layers.agent);
        page.discard(cx);
        assert_eq!(page.draft.as_ref(), Some(&elsewhere));
        assert_eq!(page.error, None);
        assert!(!page.conflict);
    });
}

#[gpui::test]
fn a_refused_save_puts_the_saved_settings_back_and_says_so_in_the_toast(cx: &mut TestAppContext) {
    page(cx).update(cx, |page, cx| {
        page.show(snapshot(1, MemorySettings::default()), cx);
        page.set_layer(true, true, cx);
        page.answered(Err(ClientError::InvalidRequest), cx);
        assert!(page.pending.is_none());
        assert_eq!(page.draft.as_ref(), Some(&MemorySettings::default()));
        assert_eq!(page.error, None);
        assert_eq!(crate::toast::shown(cx).as_deref(), Some(SAVE_FAILED));
    });
}

#[gpui::test]
fn embeddings_start_with_a_providers_model_never_a_download(cx: &mut TestAppContext) {
    page(cx).update(cx, |page, cx| {
        page.descriptors = vec![descriptor("local", false, false)].into();
        page.show(snapshot(1, MemorySettings::default()), cx);
        page.set_embeddings(true, cx);
        assert!(page.pending.is_none());
        assert!(page.switched_on);
        page.descriptors = vec![
            descriptor("local", false, false),
            descriptor("cloud", true, true),
        ]
        .into();
        page.set_embeddings(true, cx);
        let (_, value) = sent(page);
        assert_eq!(
            value.settings.embedding_descriptor.as_deref(),
            Some("cloud")
        );
        assert!(value.settings.provider_embedding.is_some());
        assert_eq!(page.wanted, None);
    });
}

#[gpui::test]
fn a_local_model_downloads_once_its_pick_is_saved(cx: &mut TestAppContext) {
    page(cx).update(cx, |page, cx| {
        page.descriptors = vec![descriptor("local", false, false)].into();
        page.show(snapshot(1, MemorySettings::default()), cx);
        page.pick_embedding(0, cx);
        assert_eq!(page.wanted.as_deref(), Some("local"));
        assert!(page.setup.is_none());
        let (submitted, value) = sent(page);
        page.busy = false;
        page.answered(
            Ok(status(
                &submitted,
                MemoryOperationOutcome::ConfirmedSettings(snapshot(2, value.settings)),
            )),
            cx,
        );
        assert_eq!(page.wanted, None);
        assert!(page.downloading("local"));
        let operation = page.setup.as_ref().unwrap().operation_id.clone();
        page.setup_answered(
            &operation,
            Some(EmbeddingInitialization {
                operation_id: operation.clone(),
                descriptor_id: "local".into(),
                state: EmbeddingInitializationState::Failed,
                download: None,
            }),
            true,
            cx,
        );
        assert!(page.setup_failed_for("local"));
        assert!(!page.setup_failed_for("cloud"));
    });
}

fn fact(id: &str, scope: &str) -> MemoryFact {
    MemoryFact {
        id: id.into(),
        scope: scope.into(),
        path: vec!["personal".into(), "health".into()],
        text: "Green tea, no sugar".into(),
        at: 100,
    }
}

#[test]
fn a_match_says_where_it_sits_and_when() {
    let path = vec!["personal".to_owned(), "health".to_owned()];
    assert_eq!(place_and_when(&path, 100, 340), "Personal › Health · 4m");
    assert_eq!(place_and_when(&[], 100, 110), "now");
}

#[gpui::test]
fn only_this_layers_memories_are_listed(cx: &mut TestAppContext) {
    crate::settings::tests::runtime(cx);
    let yours = cx.new(|cx| Known::yours(session(), cx));
    yours.update(cx, |known, _| {
        known.found(
            "tea".into(),
            vec![
                fact("mine", "you"),
                fact("scout", "bot:scout"),
                fact("lab", "project:3"),
            ],
        );
        let found = &known.found.as_ref().unwrap().1;
        assert_eq!(found.len(), 1);
        assert_eq!(
            (found[0].id.as_str(), found[0].scope.as_str()),
            ("mine", "you")
        );
    });
    let scout = cx.new(|cx| Known::of(session(), "bot:scout".into(), cx));
    scout.update(cx, |known, _| {
        known.found(
            "tea".into(),
            vec![fact("mine", "you"), fact("scout", "bot:scout")],
        );
        let found = &known.found.as_ref().unwrap().1;
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, "scout");
    });
}

#[gpui::test]
fn every_way_to_search_works_without_a_chat(cx: &mut TestAppContext) {
    crate::settings::tests::runtime(cx);
    let known = cx.new(|cx| Known::yours(session(), cx));
    known.update(cx, |known, cx| {
        assert_eq!(known.how(), How::Keywords);
        known.set_embeddings(true, cx);
        assert_eq!(known.how(), How::Meaning);
        known.set_embeddings(false, cx);
        assert_eq!(known.how(), How::Keywords);
        // Meaning goes with embeddings; the memory agent stays.
        known.picked = Some(How::Meaning);
        assert_eq!(known.how(), How::Keywords);
        known.picked = Some(How::Agent);
        assert_eq!(known.how(), How::Agent);
    });
}

#[gpui::test]
fn the_memory_agent_answers_only_the_question_sent(cx: &mut TestAppContext) {
    crate::settings::tests::runtime(cx);
    let known = cx.new(|cx| Known::yours(session(), cx));
    known.update(cx, |known, cx| {
        known.picked = Some(How::Agent);
        // Without a question nothing is asked.
        known.ask(cx);
        assert!(!known.asking);
        known
            .input
            .update(cx, |input, cx| input.set_text("tea", cx));
        known.ask(cx);
        assert!(known.asking, "the question is sent without a chat");
        known.answer = Some(Answer {
            question: "tea".into(),
            text: "Green, no sugar.".into(),
            matches: Vec::new(),
        });
        // Anything that searches again drops the answer and the question on its way.
        known.search(cx);
        assert!(known.answer.is_none());
        assert!(!known.asking);
        assert!(known.found.is_none());
    });
}

#[gpui::test]
fn every_match_can_be_forgotten_and_goes_once_it_is(cx: &mut TestAppContext) {
    crate::settings::tests::runtime(cx);
    let known = cx.new(|cx| Known::yours(session(), cx));
    known.update(cx, |known, cx| {
        known.count = Some(3);
        known.found("tea".into(), vec![fact("a", "you"), fact("b", "you")]);
        known.answer = Some(Answer {
            question: "tea".into(),
            text: "Green, no sugar.".into(),
            matches: vec![ScopedMemoryMatch {
                id: "a".into(),
                scope: "you".into(),
                text: "Green tea".into(),
            }],
        });
        known.forget("a", cx);
        assert!(known.forgetting.contains("a"));
        // A second click while it is on its way sends nothing more.
        known.forget("a", cx);
        assert_eq!(known.forgetting.len(), 1);
        known.forgotten("a", Ok(ForgetMemoryResult { forgotten: true }), cx);
        assert!(known.forgetting.is_empty());
        let ids: Vec<_> = known
            .found
            .as_ref()
            .unwrap()
            .1
            .iter()
            .map(|f| f.id.as_str())
            .collect();
        assert_eq!(ids, ["b"]);
        assert!(known.answer.as_ref().unwrap().matches.is_empty());
        assert_eq!(known.count, Some(2));

        // Already gone elsewhere: it leaves the list, and the count stays.
        known.forget("b", cx);
        known.forgotten("b", Ok(ForgetMemoryResult { forgotten: false }), cx);
        assert!(known.found.as_ref().unwrap().1.is_empty());
        assert_eq!(known.count, Some(2));
    });
}

#[gpui::test]
fn a_failed_forget_keeps_the_match_and_says_so_in_a_toast(cx: &mut TestAppContext) {
    crate::settings::tests::runtime(cx);
    let known = cx.new(|cx| Known::yours(session(), cx));
    known.update(cx, |known, cx| {
        known.count = Some(1);
        known.found("tea".into(), vec![fact("a", "you")]);
        known.forget("a", cx);
        known.forgotten("a", Err(ClientError::Offline), cx);
        assert!(known.forgetting.is_empty());
        assert_eq!(known.found.as_ref().unwrap().1.len(), 1);
        assert_eq!(known.count, Some(1));
        assert_eq!(
            crate::toast::shown(cx).as_deref(),
            Some("Couldn't forget it.")
        );
    });
}
