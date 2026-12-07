//! Goal mode for a root run. While the chat has a goal, an agent that ends its turn with
//! open todos is sent straight back to work.

use super::RunContext;
use crate::runs::context::AdmittedRunRequest;
use crate::storage::db::queries;
use kanto_contracts::todos::{open_summary, Todo, TodoStatus};

pub(super) enum GoalStep {
    /// The run ends here.
    Finish(Option<kanto_contracts::conversations::ChatGoal>),
    /// One line telling the agent to keep going.
    SendBack(String),
}

fn active_goal(
    request: &AdmittedRunRequest,
    depth: i64,
) -> Option<&kanto_contracts::conversations::ChatGoal> {
    request
        .goal
        .as_ref()
        .filter(|goal| goal.value.as_deref().is_some_and(|v| !v.trim().is_empty()))
        .filter(|_| {
            depth == 0
                && request.chat_id > 0
                && request.mode != kanto_contracts::runs::AgentRunMode::Plan
        })
}

/// The safety cap: before another model turn, stop a goal that has used up its turns.
/// Returns the note shown to the user as the run's answer.
pub(super) async fn stop_at_turn_limit(
    context: &RunContext<'_>,
    request: &AdmittedRunRequest,
    run_id: &str,
    depth: i64,
    turns_done: usize,
) -> anyhow::Result<Option<String>> {
    if active_goal(request, depth).is_none() {
        return Ok(None);
    }
    let limit = request
        .configuration
        .as_ref()
        .map_or(200, |c| c.preferences.context.goal_turn_limit) as usize;
    if turns_done < limit {
        return Ok(None);
    }
    let todos = queries::todos::load_todos(context.database, request.chat_id).await?;
    let mut note = format!("Stopped at the goal's limit of {limit} turns.");
    if let Some(open) = open_summary(&todos) {
        note = format!("{note} {open}.");
    }
    say(context, run_id, note.clone()).await?;
    Ok(Some(note))
}

/// Decide what happens when the agent ends its turn without calling tools.
/// `todos_written` is whether this run saved a list: a finished list left over
/// from an earlier goal must not complete a new one.
pub(super) async fn after_final_answer(
    context: &RunContext<'_>,
    request: &AdmittedRunRequest,
    run_id: &str,
    depth: i64,
    answer: &str,
    todos_written: bool,
) -> anyhow::Result<GoalStep> {
    let Some(goal) = active_goal(request, depth) else {
        return Ok(GoalStep::Finish(None));
    };
    let chat_id = request.chat_id;
    let todos = queries::todos::load_todos(context.database, chat_id).await?;
    if let Some(open) = open_summary(&todos) {
        // The agent is asking the user something; the answer is theirs to give.
        if answer.trim_end().ends_with(['?', '？']) {
            return Ok(GoalStep::Finish(None));
        }
        let tools = crate::tools::registry::declared_tools(
            context.database,
            &context.credentials,
            &context.handles.provider_operations,
            request,
        )
        .await?;
        if !tools
            .direct
            .iter()
            .chain(&tools.deferred)
            .any(|tool| tool.name == "todo_write")
        {
            say(context, run_id, format!("{open}. This run cannot update todos with its current access and tool restrictions. The goal remains active.")).await?;
            return Ok(GoalStep::Finish(None));
        }
        return Ok(GoalStep::SendBack(format!(
            "{open}. Keep going, or mark one blocked and say why."
        )));
    }
    let blocked: Vec<&Todo> = todos
        .iter()
        .filter(|todo| todo.status == TodoStatus::Blocked)
        .collect();
    if !blocked.is_empty() {
        let lines = blocked
            .iter()
            .map(|todo| {
                format!(
                    "- {}: {}",
                    todo.content,
                    todo.reason.as_deref().unwrap_or("")
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        say(
            context,
            run_id,
            format!("Blocked, waiting on you:\n{lines}"),
        )
        .await?;
    } else if todos_written && !todos.is_empty() {
        // Only the owner that commits successful settlement may clear this goal.
        return Ok(GoalStep::Finish(Some(goal.clone())));
    }
    Ok(GoalStep::Finish(None))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn unavailable_todo_writes_do_not_repeat_goal_inference() {
        use kanto_contracts::runs::access::AccessScope;
        for read_only in [true, false] {
            let f = crate::runs::admission::original_authority::tests::fixture().await;
            let accepted = f.queue("restricted-goal").await;
            let db = &f.resources.store.database;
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
                    request.chat_id,
                    0,
                    Some("Finish the parser"),
                )
                .await
                .unwrap(),
            );
            if read_only {
                request.access_scope = Some(AccessScope::ReadOnly);
            } else {
                request.allowed_tools = Some(vec!["file_read".into()]);
            }
            let todos: Vec<Todo> = serde_json::from_value(
                serde_json::json!([{"content":"Write parser", "status":"pending"}]),
            )
            .unwrap();
            queries::todos::save_todos(db, request.chat_id, &todos)
                .await
                .unwrap();
            assert!(matches!(
                after_final_answer(
                    &f.context(),
                    &request,
                    &accepted.run_id,
                    0,
                    "Finished.",
                    false
                )
                .await
                .unwrap(),
                GoalStep::Finish(None)
            ));
            assert!(
                crate::conversations::goals::load_chat_goal(db, request.chat_id)
                    .await
                    .unwrap()
                    .value
                    .is_some()
            );
            f.close().await;
        }
    }
}

/// Add a closing note to the run's answer, live and in the chat.
async fn say(context: &RunContext<'_>, run_id: &str, text: String) -> anyhow::Result<()> {
    crate::runs::events::append_event(
        context.database,
        run_id,
        &kanto_contracts::runs::AgentEvent::AssistantDelta { text: text.clone() },
    )
    .await?;
    crate::storage::db::queries::runs::reasoning::persist_answer_segment(
        context.database,
        run_id,
        &text,
        None,
    )
    .await
}
