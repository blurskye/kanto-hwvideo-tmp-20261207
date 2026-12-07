//! Questions through the same scripted provider and native loop as worker tests.
use super::*;
use kanto_contracts::runs::questions::{AnswerQuestion, PendingQuestion, QuestionStatus};

async fn start_question(h: &Harness, mode: AgentRunMode) -> PendingQuestion {
    start_run_and_wait_for_question(h, mode, "ASK-USER-TEST").await
}

pub(super) async fn start_run_and_wait_for_question(
    h: &Harness,
    mode: AgentRunMode,
    prompt: &str,
) -> PendingQuestion {
    start_question_with_access(h, mode, prompt, AccessScope::ReadOnly).await
}

async fn start_question_with_access(
    h: &Harness,
    mode: AgentRunMode,
    prompt: &str,
    access_scope: AccessScope,
) -> PendingQuestion {
    accepted_fixture::queue(
        &h.resources,
        &h.caller,
        AgentChatIntent {
            codemode: None,
            chat_id: 1,
            prompt: prompt.into(),
            mode,
            access_scope,
            preferred_provider_id: Some("custom".into()),
            preferred_account_id: Some(ACCOUNT.into()),
            preferred_model_id: Some(MODEL.into()),
            project_directory_id: None,
            agent_id: Some("lead".into()),
            bot_id: None,
            thinking_variant: None,
            speed_variant: None,
            attachment_ids: vec![],
            model_selection: None,
            worktree: None,
        },
        ROOT,
    )
    .await;
    ensure_run_started(&accepted_fixture::context(&h.resources, &h.caller), ROOT)
        .await
        .unwrap();
    // A read can lose a race with a result being written; the next poll sees it.
    let mut waiting;
    until!(h, "question", {
        waiting = pending_question(h).await;
        waiting.is_some()
    });
    waiting.unwrap()
}

pub(super) async fn pending_question(h: &Harness) -> Option<PendingQuestion> {
    let run = crate::runs::service::latest_active(h.database(), 1)
        .await
        .expect("load the active run while waiting for a question")?;
    run.pending_questions.into_iter().next()
}

#[tokio::test]
async fn ask_user_waits_without_spending_budget_and_delivers_custom_answer_in_plan_mode() {
    use crate::storage::db::queries::{runs::submissions::fixture::execution_facts, tasks};

    let h = Harness::start(false, 1, false).await;
    let baseline = crate::device_notifications::page(
        h.database(),
        h.caller.principal(),
        "fixture-runtime",
        kanto_contracts::device_notifications::NotificationPageRequest {
            after: None,
            limit: 32,
        },
    )
    .await
    .unwrap()
    .baseline;
    let q = start_question(&h, AgentRunMode::Plan).await;
    for _ in 0..2 {
        let page = crate::device_notifications::page(
            h.database(),
            h.caller.principal(),
            "fixture-runtime",
            kanto_contracts::device_notifications::NotificationPageRequest {
                after: Some(baseline),
                limit: 32,
            },
        )
        .await
        .unwrap();
        assert_eq!(page.events.len(), 1);
        assert_eq!(page.open_requests, [format!("question:{}", q.id)]);
        assert_eq!(
            page.events[0].kind,
            kanto_contracts::device_preferences::NotificationKind::Question
        );
        assert_eq!(page.events[0].event_id, format!("question:{}", q.id));
    }
    let snapshot = crate::runs::observation::snapshot(&h.resources, &h.caller, ROOT)
        .await
        .unwrap();
    assert_eq!(snapshot.pending_questions, vec![q.clone()]);

    let deadline = execution_facts(h.database(), ROOT).await.deadline;
    // Give the pending wait more elapsed time than the whole budget, without
    // slowing startup or editing the accepted deadline.
    let created_at = q.created_at - 3600;
    sqlx::query("update pending_questions set created_at=$2 where id=$1 and status='pending'")
        .bind(&q.id)
        .bind(created_at)
        .execute(h.database().sqlite_pool().unwrap())
        .await
        .unwrap();
    assert!(
        tasks::model_budget_current(h.database(), ROOT, deadline + 1)
            .await
            .unwrap()
    );
    assert!(
        !crate::tasks::deadline::chat_expired(h.database(), ROOT, deadline + 1)
            .await
            .unwrap()
    );
    assert_eq!(h.script.requests.lock().unwrap().len(), 1);
    assert_eq!(h.status(ROOT).await, Some(RunLifecycleState::Running));
    let answer = AnswerQuestion {
        question_id: q.id.clone(),
        answers: vec![vec!["Green".into()]],
    };
    let answered = crate::runs::questions::answer(&h.resources, &h.caller, answer.clone())
        .await
        .unwrap();
    assert_eq!(answered.status, QuestionStatus::Answered);
    assert_eq!(execution_facts(h.database(), ROOT).await.deadline, deadline);
    assert_eq!(
        tasks::accepted_deadline(h.database(), ROOT).await.unwrap(),
        Some(deadline + answered.answered_at.unwrap() - created_at)
    );
    let repeated = crate::runs::questions::answer(&h.resources, &h.caller, answer.clone())
        .await
        .unwrap();
    assert_eq!(repeated, answered);
    let conflict = crate::runs::questions::answer(
        &h.resources,
        &h.caller,
        AnswerQuestion {
            answers: vec![vec!["Red".into()]],
            ..answer
        },
    )
    .await
    .unwrap_err();
    assert!(conflict.is::<crate::runs::questions::AnswerConflict>());
    for _ in 0..2 {
        let feed = crate::attention::feed(
            h.database(),
            h.caller.principal(),
            Default::default(),
            i64::MAX,
        )
        .await
        .unwrap();
        assert!(!feed
            .rows
            .iter()
            .any(|row| row.event_id == format!("question:{}", q.id)));
        let page = crate::device_notifications::page(
            h.database(),
            h.caller.principal(),
            "fixture-runtime",
            kanto_contracts::device_notifications::NotificationPageRequest {
                after: Some(baseline),
                limit: 32,
            },
        )
        .await
        .unwrap();
        assert!(page.open_requests.is_empty());
    }
    original_fixture::terminal(h.database(), ROOT).await;
    assert_eq!(
        h.status(ROOT).await,
        Some(RunLifecycleState::Completed),
        "{}",
        h.explain().await
    );
    assert_eq!(h.script.requests.lock().unwrap().len(), 2);
    let events = crate::runs::events::events_after(h.database(), ROOT, 0)
        .await
        .unwrap();
    assert!(events.iter().any(|(_, e)| matches!(e, kanto_contracts::runs::AgentEvent::QuestionUpdated { question } if question.status == QuestionStatus::Answered)));
    let result =
        crate::storage::db::queries::runs::questions::for_call(h.database(), ROOT, "question-call")
            .await
            .unwrap()
            .unwrap();
    assert_eq!(result.answers, Some(vec![vec!["Green".into()]]));
    h.close().await;
}

#[tokio::test]
async fn saved_secret_answers_are_redacted_before_the_row_and_event_are_written() {
    use crate::credentials::named::NamedSecrets;
    use kanto_contracts::secrets::{
        SaveSecretRequest, SecretConsumer, SecretConsumerKind, SecretDefinition, SecretInput,
    };

    const VALUE: &str = "fixture-secret-in-answer";
    let h = Harness::start(false, 1, false).await;
    NamedSecrets::new(h.database().clone(), h.resources.credentials.clone())
        .save(
            h.caller.principal(),
            SaveSecretRequest {
                id: "fixture-secret".into(),
                expected_revision: None,
                definition: SecretDefinition {
                    owner: kanto_contracts::secrets::SecretOwner::You,
                    metadata: None,
                    name: "ANSWER_SECRET".into(),
                    expires_at: None,
                    consumers: vec![SecretConsumer {
                        kind: SecretConsumerKind::ToolEnvironment,
                        id: "command_run".into(),
                        slot: "ANSWER_SECRET".into(),
                    }],
                },
                replacement: Some(SecretInput::new(VALUE.into())),
            },
            crate::storage::unix_timestamp().unwrap() as i64,
        )
        .await
        .unwrap();
    let question = start_question_with_access(
        &h,
        AgentRunMode::Build,
        "ASK-USER-SECRET-TEST",
        AccessScope::AutoReview,
    )
    .await;
    let ack = crate::runs::questions::answer(
        &h.resources,
        &h.caller,
        AnswerQuestion {
            question_id: question.id,
            answers: vec![vec![VALUE.into()]],
        },
    )
    .await
    .unwrap();
    let expected = Some(vec![vec!["[secret ANSWER_SECRET]".to_owned()]]);
    assert_eq!(ack.answers, expected);
    let stored =
        crate::storage::db::queries::runs::questions::for_call(h.database(), ROOT, "question-call")
            .await
            .unwrap()
            .unwrap();
    assert_eq!(stored.answers, expected);
    let events = crate::runs::events::events_after(h.database(), ROOT, 0)
        .await
        .unwrap();
    assert!(events.iter().any(|(_, event)| matches!(
        event,
        kanto_contracts::runs::AgentEvent::QuestionUpdated { question }
            if question.status == QuestionStatus::Answered && question.answers == expected
    )));
    original_fixture::terminal(h.database(), ROOT).await;
    assert_eq!(h.status(ROOT).await, Some(RunLifecycleState::Completed));
    h.close().await;
}

#[tokio::test]
async fn asking_and_answering_a_question_touch_the_person_who_is_asked() {
    use crate::storage::db::queries::runs::questions;

    let h = Harness::start(false, 1, false).await;
    let person = h.caller.principal().user_id().to_owned();
    accepted_fixture::queue(
        &h.resources,
        &h.caller,
        Harness::root_intent(None, AccessScope::ReadOnly),
        ROOT,
    )
    .await;
    assert!(lifecycle::mark_running(h.database(), ROOT).await.unwrap());
    drop(h.database().signals().take_touched());

    // There is no execution to resume or settle; both signals must come from
    // the exact committed question write.
    let q = PendingQuestion {
        id: "attention-question".into(),
        chat_id: 1,
        run_id: ROOT.into(),
        tool_call_id: "question-call".into(),
        handoff: None,
        questions: serde_json::from_value(json!([{
            "question": "Allow?",
            "options": [{"label": "Allow"}, {"label": "Refuse"}]
        }]))
        .unwrap(),
        created_at: crate::storage::unix_timestamp().unwrap() as i64,
        answers: None,
        answered_at: None,
        status: QuestionStatus::Pending,
    };
    let mut tx = h.database().write_transaction().await.unwrap();
    questions::insert_in(&mut tx, &q).await.unwrap();
    tx.commit().await.unwrap();
    assert!(h.database().signals().take_touched().contains(&person));
    crate::runs::questions::answer(
        &h.resources,
        &h.caller,
        AnswerQuestion {
            question_id: q.id,
            answers: vec![vec!["Allow".into()]],
        },
    )
    .await
    .unwrap();
    assert!(h.database().signals().take_touched().contains(&person));
    h.close().await;
}

#[tokio::test]
async fn a_saved_secret_is_removed_before_settling_a_question() {
    use crate::storage::db::queries::runs::questions;
    use kanto_contracts::secrets::{
        SaveSecretRequest, SecretConsumer, SecretDefinition, SecretInput,
    };

    let fixture = crate::runs::admission::original_authority::tests::fixture().await;
    let db = &fixture.resources.store.database;
    let accepted = fixture.queue("question-run").await;
    assert!(crate::runs::lifecycle::mark_running(db, &accepted.run_id)
        .await
        .unwrap());

    let secret = "5931";
    let secrets = crate::credentials::named::NamedSecrets::new(
        db.clone(),
        fixture.resources.credentials.clone(),
    );
    secrets
        .save(
            fixture.caller.principal(),
            SaveSecretRequest {
                id: "question-token".into(),
                expected_revision: None,
                definition: SecretDefinition {
                    owner: kanto_contracts::secrets::SecretOwner::You,
                    metadata: None,
                    name: "QUESTION_TOKEN".into(),
                    consumers: vec![SecretConsumer::shell()],
                    expires_at: None,
                },
                replacement: Some(SecretInput::new(secret.into())),
            },
            crate::storage::unix_timestamp().unwrap() as i64,
        )
        .await
        .unwrap();

    let question = PendingQuestion {
        id: "secret-question".into(),
        chat_id: accepted.chat_id,
        run_id: accepted.run_id,
        tool_call_id: "question-call".into(),
        handoff: None,
        questions: serde_json::from_value(json!([{
            "question": "Which color?",
            "options": [{"label": "Red"}, {"label": "Blue"}]
        }]))
        .unwrap(),
        created_at: crate::storage::unix_timestamp().unwrap() as i64,
        answers: None,
        answered_at: None,
        status: QuestionStatus::Pending,
    };
    let mut tx = db.write_transaction().await.unwrap();
    questions::insert_in(&mut tx, &question).await.unwrap();
    tx.commit().await.unwrap();

    let answered = crate::runs::questions::answer(
        &fixture.resources,
        &fixture.caller,
        AnswerQuestion {
            question_id: question.id,
            answers: vec![vec![secret.into()]],
        },
    )
    .await
    .unwrap();
    assert_eq!(
        answered.answers,
        Some(vec![vec!["[secret QUESTION_TOKEN]".into()]])
    );
    let stored = questions::for_call(db, &question.run_id, &question.tool_call_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.answers, answered.answers);
    let events = crate::runs::events::events_after(db, &question.run_id, 0)
        .await
        .unwrap();
    assert!(events.iter().any(|(_, event)| matches!(
        event,
        kanto_contracts::runs::AgentEvent::QuestionUpdated { question }
            if question.status == QuestionStatus::Answered && question.answers == answered.answers
    )));
    fixture.close().await;
}

#[tokio::test]
async fn ask_user_preserves_comma_label_selections_in_model_responses() {
    for (answers, expected) in [
        (
            vec![vec!["A".to_string(), "B".to_string()]],
            "\"Question\" = [\"A\",\"B\"]",
        ),
        (vec![vec!["A, B".to_string()]], "\"Question\" = [\"A, B\"]"),
    ] {
        let h = Harness::start(false, 1, false).await;
        let question =
            start_run_and_wait_for_question(&h, AgentRunMode::Build, "ASK-USER-COMMA-TEST").await;
        crate::runs::questions::answer(
            &h.resources,
            &h.caller,
            AnswerQuestion {
                question_id: question.id,
                answers,
            },
        )
        .await
        .unwrap();
        original_fixture::terminal(h.database(), ROOT).await;
        assert_eq!(
            h.status(ROOT).await,
            Some(RunLifecycleState::Completed),
            "{}",
            h.explain().await
        );
        let requests = h.script.requests.lock().unwrap().clone();
        assert!(requests.iter().any(
            |request| request["messages"]
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m["role"] == "tool"
                    && m["tool_call_id"] == "question-call"
                    && m["content"] == expected)
        ));
        h.close().await;
    }
}

#[tokio::test]
async fn dismissing_questions_resumes_the_run_without_an_answer() {
    use kanto_contracts::runs::{questions::DismissQuestion, AgentEvent};

    let h = Harness::start(false, 1, false).await;
    let question =
        start_run_and_wait_for_question(&h, AgentRunMode::Build, "ASK-USER-COMMA-TEST").await;
    let dismissed = crate::runs::questions::dismiss(
        &h.resources,
        &h.caller,
        DismissQuestion {
            run_id: ROOT.into(),
            question_id: question.id.clone(),
        },
    )
    .await
    .unwrap();
    assert_eq!(dismissed.status, QuestionStatus::Dismissed);
    assert_eq!(dismissed.answers, None);
    let conflict = crate::runs::questions::answer(
        &h.resources,
        &h.caller,
        AnswerQuestion {
            question_id: question.id,
            answers: vec![vec!["A".into()]],
        },
    )
    .await
    .unwrap_err();
    assert!(conflict.is::<crate::runs::questions::AnswerConflict>());
    original_fixture::terminal(h.database(), ROOT).await;
    assert_eq!(h.status(ROOT).await, Some(RunLifecycleState::Completed));
    let requests = h.script.requests.lock().unwrap().clone();
    assert!(requests[1]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .any(|message| {
            message["tool_call_id"] == "question-call"
                && message["content"] == r#"{"dismissed":true}"#
        }));
    let events = crate::runs::events::events_after(h.database(), ROOT, 0)
        .await
        .unwrap();
    assert!(events.iter().any(|(_, event)| {
        matches!(event, AgentEvent::QuestionUpdated { question } if question == &dismissed)
    }));
    let presentation: String = sqlx::query_scalar(
        "select tool_presentation_json from messages where tool_name='ask_user'",
    )
    .fetch_one(h.database().sqlite_pool().unwrap())
    .await
    .unwrap();
    let presentation: kanto_contracts::tools::ToolPresentation =
        serde_json::from_str(&presentation).unwrap();
    assert_eq!(presentation.question, Some(dismissed));
    h.close().await;
}

#[tokio::test]
async fn ask_user_stop_cancels_pending_question_and_records_stopped_result() {
    let h = Harness::start(false, 1, false).await;
    let q = start_question(&h, AgentRunMode::Build).await;
    cancellation::request_cancellation(h.database(), ROOT)
        .await
        .unwrap();
    original_fixture::terminal(h.database(), ROOT).await;
    let stored =
        crate::storage::db::queries::runs::questions::for_call(h.database(), ROOT, "question-call")
            .await
            .unwrap()
            .unwrap();
    assert_eq!(stored.status, QuestionStatus::Cancelled);
    assert_eq!(stored.id, q.id);
    assert!(crate::runs::events::events_after(h.database(), ROOT, 0).await.unwrap().iter().any(|(_,e)| matches!(e,
        kanto_contracts::runs::AgentEvent::ToolResult { output, ok: false, outcome: Some(outcome), .. } if output == "The user stopped the run." && *outcome != kanto_contracts::runs::ToolOutcome::Success)));
    assert_eq!(h.script.requests.lock().unwrap().len(), 1);
    h.close().await;
}

#[tokio::test]
async fn ask_user_restart_cancels_question_without_replaying_model() {
    let h = Harness::start(false, 1, false).await;
    // Persist an interrupted running call with no live waiter, as a dead daemon leaves it.
    let request = accepted_fixture::queue(
        &h.resources,
        &h.caller,
        AgentChatIntent {
            codemode: None,
            chat_id: 1,
            prompt: "ASK-USER-TEST".into(),
            mode: AgentRunMode::Build,
            access_scope: AccessScope::ReadOnly,
            preferred_provider_id: Some("custom".into()),
            preferred_account_id: Some(ACCOUNT.into()),
            preferred_model_id: Some(MODEL.into()),
            project_directory_id: None,
            agent_id: Some("lead".into()),
            bot_id: None,
            thinking_variant: None,
            speed_variant: None,
            attachment_ids: vec![],
            model_selection: None,
            worktree: None,
        },
        ROOT,
    )
    .await;
    lifecycle::mark_running(h.database(), ROOT).await.unwrap();
    crate::runs::events::append_event(
        h.database(),
        ROOT,
        &kanto_contracts::runs::AgentEvent::ToolStarted {
            call_id: "question-call".into(),
            name: "ask_user".into(),
            target: None,
            presentation_json: None,
        },
    )
    .await
    .unwrap();
    let input: kanto_contracts::runs::questions::AskUser =
        serde_json::from_value(json!({"questions":[{
            "question":"Which color?", "options":[{"label":"Red"},{"label":"Blue"}]
        }]}))
        .unwrap();
    let q = PendingQuestion {
        id: "restart-question".into(),
        chat_id: request.chat_id(),
        run_id: ROOT.into(),
        tool_call_id: "question-call".into(),
        handoff: None,
        questions: input.questions,
        created_at: crate::storage::unix_timestamp().unwrap() as i64,
        answers: None,
        answered_at: None,
        status: QuestionStatus::Pending,
    };
    let mut tx = h.database().write_transaction().await.unwrap();
    crate::storage::db::queries::runs::questions::insert_in(&mut tx, &q)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    ensure_run_started(&h.resources.run_context(), ROOT)
        .await
        .unwrap();
    assert_eq!(h.status(ROOT).await, Some(RunLifecycleState::Interrupted));
    assert_eq!(
        crate::storage::db::queries::runs::questions::for_call(h.database(), ROOT, "question-call")
            .await
            .unwrap()
            .unwrap()
            .status,
        QuestionStatus::Cancelled
    );
    assert!(h.script.requests.lock().unwrap().is_empty());
    let raw: String = sqlx::query_scalar(
        "select tool_presentation_json from messages where tool_name='ask_user'",
    )
    .fetch_one(h.database().sqlite_pool().unwrap())
    .await
    .unwrap();
    let presentation: kanto_contracts::tools::ToolPresentation =
        serde_json::from_str(&raw).unwrap();
    assert_eq!(
        presentation.question.unwrap().status,
        QuestionStatus::Cancelled
    );
    h.close().await;
}

#[tokio::test]
async fn bot_ask_restart_closes_the_wait_without_replaying_model() {
    use kanto_contracts::bots::{BotAsk, BotAskAnswer, BotScope, NewBot};
    let h = Harness::start(false, 1, false).await;
    let bot = crate::bots::create(
        h.database(),
        h.caller.principal(),
        &NewBot {
            name: "Fixture bot".into(),
            agent_id: "lead".into(),
            ask_first: vec![BotScope::Commands],
            tag: None,
            browser: false,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let request = accepted_fixture::queue(
        &h.resources,
        &h.caller,
        AgentChatIntent {
            chat_id: 0,
            prompt: "run a command".into(),
            agent_id: Some("lead".into()),
            bot_id: Some(bot.id.clone()),
            preferred_provider_id: Some("custom".into()),
            preferred_account_id: Some(ACCOUNT.into()),
            preferred_model_id: Some(MODEL.into()),
            codemode: None,
            project_directory_id: None,
            mode: AgentRunMode::Build,
            access_scope: AccessScope::ReadOnly,
            thinking_variant: None,
            speed_variant: None,
            attachment_ids: Vec::new(),
            model_selection: None,
            worktree: None,
        },
        ROOT,
    )
    .await;
    assert!(lifecycle::mark_running(h.database(), ROOT).await.unwrap());
    let q = crate::storage::db::queries::runs::bot_asks::pending_for_principal;
    let ask = BotAsk {
        id: "restart-bot-ask".into(),
        run_id: ROOT.into(),
        bot_id: bot.id,
        chat_id: request.chat_id(),
        call_id: Some("command".into()),
        scope: BotScope::Commands,
        action: "run a command".into(),
        command: Some("git status".into()),
        command_truncated: Some(false),
        created_at: crate::storage::unix_timestamp().unwrap() as i64,
        answer: None,
    };
    let mut tx = h.database().write_transaction().await.unwrap();
    crate::storage::db::queries::runs::bot_asks::insert_in(&mut tx, &ask)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let principal = h.caller.principal().user_id();
    assert_eq!(q(h.database(), principal, 10).await.unwrap().len(), 1);
    let notifications = crate::device_notifications::page(
        h.database(),
        h.caller.principal(),
        "fixture-runtime",
        kanto_contracts::device_notifications::NotificationPageRequest {
            after: Some(0),
            limit: 32,
        },
    )
    .await
    .unwrap();
    assert_eq!(notifications.events.len(), 1);
    assert_eq!(notifications.events[0].event_id, "bot-ask:restart-bot-ask");
    assert_eq!(
        notifications.events[0].kind,
        kanto_contracts::device_preferences::NotificationKind::BotAsk
    );
    ensure_run_started(&h.resources.run_context(), ROOT)
        .await
        .unwrap();
    assert_eq!(h.status(ROOT).await, Some(RunLifecycleState::Interrupted));
    assert!(q(h.database(), principal, 10).await.unwrap().is_empty());
    assert!(crate::runs::events::events_after(h.database(), ROOT, 0)
        .await
        .unwrap()
        .iter()
        .any(|(_, e)| matches!(
            e,
            kanto_contracts::runs::AgentEvent::BotAskUpdated {
                waiting: None,
                outcome: Some(BotAskAnswer::Stopped),
                ..
            }
        )));
    assert!(h.script.requests.lock().unwrap().is_empty());
    h.close().await;
}

#[tokio::test]
async fn handoffs_are_persisted_in_attention_until_answered() {
    use kanto_contracts::{attention::AttentionKind, runs::questions::HandoffTarget};
    for (prompt, target) in [
        ("HANDOFF-BROWSER", HandoffTarget::Browser),
        ("HANDOFF-DESKTOP", HandoffTarget::Desktop),
    ] {
        let h = Harness::start(false, 1, false).await;
        accepted_fixture::consent(&h.resources, &h.caller, 10, 8, 30).await;
        let question = start_run_and_wait_for_question(&h, AgentRunMode::Plan, prompt).await;
        let feed = crate::attention::feed(
            h.database(),
            h.caller.principal(),
            Default::default(),
            i64::MAX,
        )
        .await
        .unwrap();
        assert!(feed.rows.iter().any(|row| matches!(&row.kind, AttentionKind::Question { question: pending } if pending.id == question.id && pending.handoff == Some(target))));
        crate::runs::questions::answer(
            &h.resources,
            &h.caller,
            AnswerQuestion {
                question_id: question.id.clone(),
                answers: vec![vec!["Done".into()]],
            },
        )
        .await
        .unwrap();
        let feed = crate::attention::feed(
            h.database(),
            h.caller.principal(),
            Default::default(),
            i64::MAX,
        )
        .await
        .unwrap();
        assert!(!feed
            .rows
            .iter()
            .any(|row| row.event_id == format!("question:{}", question.id)));
        original_fixture::terminal(h.database(), ROOT).await;
        assert_eq!(h.status(ROOT).await, Some(RunLifecycleState::Completed));
        let requests = h.script.requests.lock().unwrap().clone();
        let delivered: Vec<_> = requests
            .iter()
            .flat_map(|input| input["messages"].as_array().unwrap())
            .filter(|message| {
                message["role"] == "tool" && message["tool_call_id"] == "handoff-call"
            })
            .collect();
        assert_eq!(delivered.len(), 1);
        assert_eq!(delivered[0]["content"], r#""Done?" = ["Done"]"#);
        h.close().await;
    }
}
