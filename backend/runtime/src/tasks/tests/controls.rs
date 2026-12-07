use super::*;
use crate::runs::lifecycle::{self, TerminalStatus};
use kanto_contracts::{runs::RunLifecycleState, tasks::controls::SteerTask};

#[tokio::test]
async fn steering_receipts_are_ordered_idempotent_and_applied_only_at_boundaries() {
    let db = database().await;
    let principal = db.caller.principal().clone();
    let input = input("steering");
    let task = admit(&db, &principal, &input, prepared(&input))
        .await
        .unwrap();
    let steer = SteerTask {
        task_id: task.task_id,
        operation_id: "first".into(),
        message: "Verify the boundary, not just the status.".into(),
    };
    let receipt = steering::submit(&db.caller, &steer).await.unwrap();
    assert_eq!(receipt.sequence, 1);
    assert_eq!(receipt.applied_message_id, None);
    assert_eq!(steering::submit(&db.caller, &steer).await.unwrap(), receipt);
    assert!(steering::submit(
        &db.caller,
        &SteerTask {
            message: "different".into(),
            ..steer.clone()
        }
    )
    .await
    .is_err());
    assert!(steering::submit(&db.other, &steer).await.is_err());
    let second = SteerTask {
        operation_id: "second".into(),
        message: "Retain the evidence.".into(),
        ..steer.clone()
    };
    assert_eq!(
        steering::submit(&db.caller, &second)
            .await
            .unwrap()
            .sequence,
        2
    );
    assert!(
        steering::apply(&db, &task.run_id, false).await.is_err(),
        "Queued work has not applied a message"
    );
    lifecycle::mark_running(&db, &task.run_id).await.unwrap();
    let messages = steering::apply(&db, &task.run_id, false).await.unwrap();
    assert_eq!(
        messages
            .iter()
            .map(|m| m.content.as_str())
            .collect::<Vec<_>>(),
        [steer.message.as_str(), second.message.as_str()]
    );
    assert!(steering::apply(&db, &task.run_id, false)
        .await
        .unwrap()
        .is_empty());
    let receipts = steering::list(&db, &principal, task.task_id, 0)
        .await
        .unwrap();
    assert!(receipts.iter().all(|r| r.applied_message_id.is_some()));
    assert!(receipts[0].applied_message_id < receipts[1].applied_message_id);
    assert!(steering::apply(&db, &task.run_id, true)
        .await
        .unwrap()
        .is_empty());
    assert_eq!(
        crate::runs::service::inspect(&db, &task.run_id)
            .await
            .unwrap()
            .unwrap()
            .phase,
        lifecycle::RunPhase::Settling
    );
    crate::runs::workers::inspect(&db, principal.user_id(), task.chat_id)
        .await
        .unwrap();
    for phase in [None, Some(lifecycle::RunPhase::Checks)] {
        if let Some(phase) = phase {
            lifecycle::update_phase(&db, &task.run_id, phase, 0)
                .await
                .unwrap();
        }
        assert!(steering::submit(
            &db.caller,
            &SteerTask {
                operation_id: "too-late".into(),
                ..second.clone()
            }
        )
        .await
        .is_err());
    }
    assert!(
        steering::submit(&db.caller, &steer)
            .await
            .unwrap()
            .applied_message_id
            .is_some(),
        "A lost acknowledgement still reconciles after sealing"
    );
}

#[tokio::test]
async fn revoked_session_cannot_steer_a_task_owned_by_the_same_user() {
    use crate::identity::caller::AuthenticatedCaller;

    let db = database().await;
    let principal = db.caller.principal();
    let input = input("revoked-steering");
    let task = admit(&db, principal, &input, prepared(&input))
        .await
        .unwrap();
    let identity = db.resources.store.identity();
    let session = identity
        .issue_session("owner", crate::storage::unix_timestamp().unwrap() as i64)
        .await
        .unwrap();
    let caller = AuthenticatedCaller::from_session(db.resources.clone(), session.token.clone())
        .await
        .unwrap();
    identity.revoke_session(&session.token).await.unwrap();
    let steer = SteerTask {
        task_id: task.task_id,
        operation_id: "revoked-steering-message".into(),
        message: "Do not queue this message.".into(),
    };
    assert!(steering::submit(&caller, &steer).await.is_err());
    assert!(steering::list(&db, principal, task.task_id, 0)
        .await
        .unwrap()
        .is_empty());
    assert_eq!(
        steering::submit(&db.caller, &steer).await.unwrap().sequence,
        1
    );
}

#[tokio::test]
async fn task_result_and_terminal_events_commit_together_and_ack_is_not_acceptance() {
    let db = database().await;
    let principal = db.caller.principal().clone();
    let input = input("result");
    let task = admit(&db, &principal, &input, prepared(&input))
        .await
        .unwrap();
    let p = db.sqlite_pool().expect("sqlite fixture");
    sqlx::query("create trigger reject_result before insert on task_results begin select raise(abort,'result fixture failure'); end").execute(p).await.unwrap();
    assert!(
        lifecycle::settle(&db, &task.run_id, TerminalStatus::Completed, None)
            .await
            .is_err()
    );
    assert_eq!(
        lifecycle::status(&db, &task.run_id).await.unwrap(),
        Some(RunLifecycleState::Queued)
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("select count(*) from agent_run_events where run_id=$1")
            .bind(&task.run_id)
            .fetch_one(p)
            .await
            .unwrap(),
        0
    );
    assert!(delivery::inspect(&db, &principal, task.task_id)
        .await
        .unwrap()
        .is_none());
    sqlx::query("drop trigger reject_result")
        .execute(p)
        .await
        .unwrap();
    lifecycle::settle(&db, &task.run_id, TerminalStatus::Completed, None)
        .await
        .unwrap();
    let result = delivery::inspect(&db, &principal, task.task_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(result.handle, task);
    assert!(result.through_message_id > 0);
    assert!(delivery::inspect(&db, db.other.principal(), task.task_id)
        .await
        .is_err());
    assert_eq!(
        inspect(&db, &principal, task.task_id)
            .await
            .unwrap()
            .acceptance_criteria,
        input.acceptance_criteria
    );
    assert!(
        !lifecycle::settle(&db, &task.run_id, TerminalStatus::Failed, Some("late"))
            .await
            .unwrap()
    );
    assert_eq!(
        delivery::inspect(&db, &principal, task.task_id)
            .await
            .unwrap()
            .unwrap(),
        result
    );
    // A continued task has no current result until its new run settles.
    sqlx::query("insert into agent_runs(id,chat_id,request_json,status,lifecycle_status,previous_run_id) select 'continued-result',chat_id,request_json,'queued','queued',id from agent_runs where id=$1")
        .bind(&task.run_id).execute(p).await.unwrap();
    sqlx::query("update task_executions set run_id='continued-result' where task_id=$1")
        .bind(task.task_id)
        .execute(p)
        .await
        .unwrap();
    assert!(delivery::inspect(&db, &principal, task.task_id)
        .await
        .unwrap()
        .is_none());
}

#[tokio::test]
async fn chat_steering_reaches_a_running_worker_in_its_own_chat() {
    use crate::storage::db::queries::runs::fixture::{
        insert_agent_run, insert_agent_run_with_parent,
    };
    use kanto_contracts::conversations::steering::SteerChat;

    let db = database().await;
    let main = crate::conversations::service::create_chat(&db, "Main")
        .await
        .unwrap();
    let worker = crate::conversations::service::create_chat(&db, "Worker")
        .await
        .unwrap();
    let request = |chat| {
        serde_json::json!({
            "chat_id": chat, "prompt": "Start", "execution_principal": "owner"
        })
        .to_string()
    };
    insert_agent_run(&db, "main", main, &request(main))
        .await
        .unwrap();
    insert_agent_run_with_parent(
        &db,
        "child",
        worker,
        &request(worker),
        Some("main"),
        "main",
        1,
    )
    .await
    .unwrap();
    lifecycle::mark_running(&db, "main").await.unwrap();
    lifecycle::mark_running(&db, "child").await.unwrap();
    let input = SteerChat {
        run_id: "child".into(),
        text: "Compare both sources".into(),
        attachments: vec![],
        client_id: "send-now".into(),
    };
    assert!(steering::submit_chat(&db.caller, worker, &input)
        .await
        .unwrap());
    assert!(steering::apply(&db, "main", false)
        .await
        .unwrap()
        .is_empty());
    let delivered = steering::apply(&db, "child", false).await.unwrap();
    assert_eq!(delivered.len(), 1);
    assert_eq!(delivered[0].content, input.text);
}

#[tokio::test]
async fn chat_steering_applies_once_at_the_next_boundary() {
    use kanto_contracts::{attachments::UploadAttachment, conversations::steering::SteerChat};
    let db = database().await;
    let chat = crate::conversations::service::create_chat(&db, "Chat")
        .await
        .unwrap();
    let run = "chat-turn";
    sqlx::query("insert into workspaces(id,principal_id,label,path,device,inode) values('proj','owner','proj','proj','1','1')")
        .execute(db.sqlite_pool().unwrap()).await.unwrap();
    crate::storage::db::queries::runs::fixture::insert_agent_run(
        &db, run, chat,
        &serde_json::json!({"chat_id": chat, "prompt": "Start", "execution_principal": "owner", "workspace_id": "proj"}).to_string(),
    ).await.unwrap();
    lifecycle::mark_running(&db, run).await.unwrap();
    let root = &db.resources.data_dir;
    let blobs = &db.resources.handles.blobs;
    let file = crate::attachments::tests::upload(
        &db,
        root,
        blobs,
        db.caller.principal(),
        UploadAttachment {
            project_directory_id: "proj".into(),
            chat_id: Some(chat),
            name: "notes.txt".into(),
            content_type: "text/plain".into(),
            data_base64: "bm90ZXM=".into(),
        },
    )
    .await
    .unwrap()
    .file;
    let input = SteerChat {
        run_id: run.into(),
        text: "Read my notes".into(),
        attachments: vec![file.id.clone()],
        client_id: "send-now".into(),
    };
    let wrong_run = SteerChat {
        run_id: "previous-run".into(),
        ..input.clone()
    };
    assert!(!steering::submit_chat(&db.caller, chat, &wrong_run)
        .await
        .unwrap());
    for _ in 0..2 {
        assert!(steering::submit_chat(&db.caller, chat, &input)
            .await
            .unwrap());
    }
    let (_, request, ..) = crate::runs::service::load_execution(&db, run)
        .await
        .unwrap()
        .unwrap();
    let read = || {
        crate::attachments::service::run_text(&db, root, blobs, &request, Some(run), &file.id, 0)
    };
    assert!(read().await.is_err());
    assert!(crate::conversations::service::load_chat(&db, chat)
        .await
        .unwrap()
        .is_empty());

    let delivered = steering::apply(&db, run, false).await.unwrap();
    assert_eq!(delivered.len(), 1);
    assert!(
        delivered[0].content.starts_with(&input.text) && delivered[0].content.contains(&file.id)
    );
    assert_eq!(read().await.unwrap(), "notes");
    let page = crate::conversations::transcript::page(
        &db,
        db.caller.principal(),
        &kanto_contracts::conversations::transcript::TranscriptRequest {
            chat_id: chat,
            before: None,
            through: i64::MAX,
            limit: 5,
        },
        None,
    )
    .await
    .unwrap();
    let [row] = page.entries.as_slice() else {
        panic!("expected one delivered message")
    };
    assert!(row.message.steered);
    assert_eq!(row.message.role, "user");
    assert_eq!(row.message.content, input.text);
    assert_eq!(row.message.attachments, vec![file]);

    assert!(steering::apply(&db, run, true).await.unwrap().is_empty());
    assert!(steering::submit_chat(&db.caller, chat, &input)
        .await
        .unwrap());
    assert!(!steering::submit_chat(
        &db.caller,
        chat,
        &SteerChat {
            client_id: "too-late".into(),
            ..input
        }
    )
    .await
    .unwrap());
}
