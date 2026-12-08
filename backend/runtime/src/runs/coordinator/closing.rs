//! Combine root reports with steering and goal checks at a final-answer boundary.
use super::RunContext;
use crate::runs::context::AdmittedRunRequest;
use kanto_contracts::providers::wire::{ChatMessage, ChatRole};

pub(super) enum AfterAnswer {
    Finish(Option<kanto_contracts::conversations::ChatGoal>),
    Continue(Vec<ChatMessage>),
}

pub(super) async fn after_answer(
    context: &RunContext<'_>,
    request: &AdmittedRunRequest,
    run: &str,
    depth: i64,
    answer: &str,
    todos_written: bool,
    mut updates: Vec<ChatMessage>,
) -> anyhow::Result<AfterAnswer> {
    updates.extend(crate::tasks::steering::apply(context.database, run, false).await?);
    if !updates.is_empty() {
        return Ok(AfterAnswer::Continue(updates));
    }
    match super::goal::after_final_answer(context, request, run, depth, answer, todos_written)
        .await?
    {
        super::goal::GoalStep::Finish(goal) => {
            // Goal evaluation can await tools/storage. Apply anything that arrived
            // meanwhile, sealing only when this attempt will actually finish.
            let updates = crate::tasks::steering::apply(context.database, run, true).await?;
            if updates.is_empty() {
                Ok(AfterAnswer::Finish(goal))
            } else {
                Ok(AfterAnswer::Continue(updates))
            }
        }
        super::goal::GoalStep::SendBack(line) => {
            let update = ChatMessage::text(ChatRole::SystemUpdate, line);
            crate::runs::context::record_update(context.database, request, &update).await?;
            Ok(AfterAnswer::Continue(vec![update]))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn goal_continuation_keeps_task_steering_open() {
        let f = crate::runs::admission::original_authority::tests::fixture().await;
        let accepted = f.queue("goal-steering").await;
        let db = &f.resources.store.database;
        crate::storage::db::test_support::seed_task(db, 71, "Goal").await;
        crate::storage::db::test_support::attach_task_execution(
            db,
            71,
            "goal-task",
            &accepted.run_id,
            accepted.chat_id,
        )
        .await;
        let limits = kanto_contracts::tasks::TaskLimits {
            model_attempts: 1,
            tool_calls: 1,
            parallel_workers: 1,
            elapsed_seconds: 60,
        };
        sqlx::query("update task_executions set limits_json=$1 where task_id=71")
            .bind(serde_json::to_string(&limits).unwrap())
            .execute(db.sqlite_pool().unwrap())
            .await
            .unwrap();
        crate::runs::lifecycle::mark_running(db, &accepted.run_id)
            .await
            .unwrap();
        let mut request = crate::runs::service::load_execution(db, &accepted.run_id)
            .await
            .unwrap()
            .unwrap()
            .1;
        request.goal = Some(
            crate::conversations::goals::save_chat_goal(
                &f.caller,
                accepted.chat_id,
                0,
                Some("Finish the parser"),
            )
            .await
            .unwrap(),
        );
        let todos: Vec<kanto_contracts::todos::Todo> = serde_json::from_value(
            serde_json::json!([{"content":"Write parser", "status":"pending"}]),
        )
        .unwrap();
        crate::storage::db::queries::todos::save_todos(db, accepted.chat_id, &todos)
            .await
            .unwrap();
        assert!(matches!(
            after_answer(
                &f.context(),
                &request,
                &accepted.run_id,
                0,
                "Working.",
                false,
                Vec::new(),
            )
            .await
            .unwrap(),
            AfterAnswer::Continue(_)
        ));
        let steer = kanto_contracts::tasks::controls::SteerTask {
            task_id: 71,
            operation_id: "during-goal".into(),
            message: "Check the parser too".into(),
        };
        crate::tasks::steering::submit(&f.caller, &steer)
            .await
            .unwrap();
        let applied = crate::tasks::steering::apply(db, &accepted.run_id, false)
            .await
            .unwrap();
        assert_eq!(applied[0].content, steer.message);
        f.close().await;
    }
}
