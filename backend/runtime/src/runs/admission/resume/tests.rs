use super::*;
use crate::runs::{
    admission::original_authority::tests::{fixture, terminal, Fixture},
    lifecycle,
};
use kanto_contracts::runs::ResumedRun;
use kanto_contracts::runs::RunLifecycleState;

async fn stopped(f: &Fixture, resets_at: i64) -> StartedAgentRun {
    let mut tx = f
        .resources
        .store
        .database
        .write_transaction()
        .await
        .unwrap();
    let chat = chat_admission::insert_chat(&mut tx, "Question", None)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let mut intent = super::super::original_authority::tests::intent();
    intent.chat_id = chat;
    let context = f.context();
    let prepared = super::super::prepare_agent_chat(
        context.database,
        &context.data_dir,
        &context.credential_store,
        &context.credentials,
        &context.handles,
        f.caller.principal(),
        intent,
        super::super::AdmissionScope::Conversation,
    )
    .await
    .unwrap();
    let old = super::super::persist_queued_chat_fixture(
        &context,
        f.caller.principal(),
        prepared,
        "limit-stopped",
    )
    .await
    .unwrap();
    assert!(lifecycle::mark_running(context.database, &old.run_id)
        .await
        .unwrap());
    assert!(lifecycle::settle_with_stop(
        context.database,
        &old.run_id,
        lifecycle::TerminalStatus::Failed,
        None,
        None,
        Some(&RunStop::UsageLimit {
            provider: "custom".into(),
            account_id: "original-account".into(),
            account_label: "Disposable original authority".into(),
            model: "original-model".into(),
            resets_at: Some(resets_at),
        })
    )
    .await
    .unwrap());
    StartedAgentRun {
        run_id: old.run_id,
        chat_id: chat,
        title: old.title,
    }
}

#[tokio::test]
async fn resume_at_reset_requires_opt_in_and_admits_once_at_the_reset() {
    let f = fixture().await;
    let reset = unix_timestamp().unwrap() as i64 + 3;
    let old = stopped(&f, reset).await;
    let c = f.context();
    let mut after = 0;
    tick_at(&c, reset, &mut after).await.unwrap();
    assert!(service::inspect(c.database, &old.run_id)
        .await
        .unwrap()
        .unwrap()
        .latest_continuation_run_id
        .is_none());
    let armed = set_at_reset(&c, f.caller.principal(), &old.run_id, true)
        .await
        .unwrap();
    assert!(armed.can_resume);
    tick_at(&c, reset - 1, &mut after).await.unwrap();
    assert!(service::inspect(c.database, &old.run_id)
        .await
        .unwrap()
        .unwrap()
        .latest_continuation_run_id
        .is_none());
    set_at_reset(&c, f.caller.principal(), &old.run_id, false)
        .await
        .unwrap();
    tick_at(&f.resources.run_context(), reset, &mut after)
        .await
        .unwrap();
    assert!(service::inspect(c.database, &old.run_id)
        .await
        .unwrap()
        .unwrap()
        .latest_continuation_run_id
        .is_none());
    set_at_reset(&c, f.caller.principal(), &old.run_id, true)
        .await
        .unwrap();
    tick_at(&f.resources.run_context(), reset, &mut after)
        .await
        .unwrap();
    tick_at(&f.resources.run_context(), reset + 1, &mut after)
        .await
        .unwrap();
    let read = service::inspect(c.database, &old.run_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        read.usage_limit.unwrap().resumed.unwrap(),
        ResumedRun {
            at: Some(reset),
            account_label: Some("Disposable original authority".into()),
            trigger: Some(kanto_contracts::runs::ResumeTrigger::AtReset),
        }
    );
    let next = read.latest_continuation_run_id.unwrap();
    terminal(c.database, &next).await;
    let (status, request, _, _, _) = service::load_execution(c.database, &next)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(status, RunLifecycleState::Completed);
    let bodies = f.bodies.lock().unwrap();
    assert_eq!(bodies.len(), 1);
    assert_eq!(bodies[0]["model"], "original-model");
    drop(bodies);
    let continuations: i64 =
        sqlx::query_scalar("select count(*) from agent_runs where chat_id=$1 and id<>$2")
            .bind(old.chat_id)
            .bind(&old.run_id)
            .fetch_one(c.database.sqlite_pool().unwrap())
            .await
            .unwrap();
    assert_eq!(continuations, 1);
    assert_eq!(
        (request.chat_id, request.preferred_account_id.as_deref()),
        (old.chat_id, Some("original-account"))
    );
    f.close().await;
}

#[tokio::test]
async fn cancelling_an_armed_usage_stop_prevents_reset_continuation() {
    let f = fixture().await;
    // The fixture's chat budget is 60 seconds; arm a reset within it.
    let reset = unix_timestamp().unwrap() as i64 + 10;
    let old = stopped(&f, reset).await;
    let context = f.context();
    set_at_reset(&context, f.caller.principal(), &old.run_id, true)
        .await
        .unwrap();
    crate::runs::cancellation::request_cancellation(context.database, &old.run_id)
        .await
        .unwrap();
    let mut after = 0;
    tick_at(&context, reset, &mut after).await.unwrap();
    let run = service::inspect(context.database, &old.run_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(run.status, RunLifecycleState::Failed);
    assert!(!run.usage_limit.unwrap().resume_at_reset);
    assert!(run.latest_continuation_run_id.is_none());
    f.close().await;
}

#[tokio::test]
async fn resume_on_another_account_continues_the_same_chat_and_records_the_account() {
    let f = fixture().await;
    let c = f.context();
    crate::providers::accounts::service::connect_account(
        c.database, &c.credentials, "owner",
        &kanto_contracts::providers::accounts::ConnectProviderAccountRequest {
            operation_id: "resume-other-connect".into(), expected_revision: None,
            region: String::new(), method: String::new(), id: "other-account".into(),
            provider_id: "custom".into(), label: "Other".into(),
            credential: serde_json::json!({
                "api_key":"fixture-only", "models_url":format!("{}/models", f.origin),
                "inference_url":format!("{}/chat/completions", f.origin), "protocol":"openai_compatible"
            }).to_string(),
        }, &f.caller,
    ).await.unwrap();
    let old = stopped(&f, unix_timestamp().unwrap() as i64 + 60).await;
    let next = on_account(&c, f.caller.principal(), &old.run_id, "other-account")
        .await
        .unwrap();
    terminal(c.database, &next.run_id).await;
    let (status, request, _, _, _) = service::load_execution(c.database, &next.run_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(status, RunLifecycleState::Completed);
    assert_eq!(next.chat_id, old.chat_id);
    assert_eq!(
        request.preferred_model_id.as_deref(),
        Some("original-model")
    );
    assert_eq!(
        request.preferred_account_id.as_deref(),
        Some("other-account")
    );
    let request = kanto_contracts::conversations::transcript::TranscriptRequest {
        chat_id: old.chat_id,
        before: None,
        through: i64::MAX,
        limit: 20,
    };
    let page =
        crate::conversations::transcript::page(c.database, f.caller.principal(), &request, None)
            .await
            .unwrap();
    let notice = page
        .entries
        .into_iter()
        .find_map(|entry| entry.usage_limit)
        .unwrap();
    assert_eq!(notice.run_id, old.run_id);
    assert!(!notice.state.can_resume);
    let resumed = notice.state.resumed.unwrap();
    assert_eq!(resumed.account_label.as_deref(), Some("Other"));
    assert_eq!(
        resumed.trigger,
        Some(kanto_contracts::runs::ResumeTrigger::OtherAccount)
    );
    f.close().await;
}
