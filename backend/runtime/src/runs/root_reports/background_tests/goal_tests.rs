//! Goal mode through the real native loop and the scripted loopback provider:
//! an agent that stops with open todos is sent back; it stops on blocked todos,
//! on a question and at the turn cap, and a finished goal is cleared.
use super::*;

#[derive(Clone, Copy)]
pub(super) enum Scenario {
    /// Stops early with two open todos, is sent back, then finishes them.
    Finishes,
    /// Marks one todo blocked after being sent back.
    Blocks,
    /// Ends its turn by asking the user a question while todos are open.
    Asks,
    /// Keeps claiming it is done with todos still open.
    Stalls,
    /// Never stops calling tools, each call different from the last.
    Churns,
    /// Keeps calling tools after every todo is completed.
    ChurnsAfterDone,
}

fn result(input: &Value, id: &str) -> bool {
    input["messages"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["role"] == "tool" && m["tool_call_id"] == id)
}

fn sent_back(input: &Value) -> bool {
    input["messages"]
        .to_string()
        .contains("todos are still open")
}

fn write(id: &str, todos: Value) -> String {
    call(id, "todo_write", json!({ "todos": todos }))
}

impl Scenario {
    pub(super) fn answer(self, input: &Value) -> String {
        assert!(input["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["function"]["name"] == "todo_write"));
        let open = json!([
            {"content":"Write the parser","status":"pending"},
            {"content":"Test it","status":"pending"}
        ]);
        if !result(input, "plan") {
            return write("plan", open);
        }
        match self {
            Self::Finishes => {
                if !sent_back(input) {
                    return text("All finished.");
                }
                if !result(input, "finish") {
                    return write(
                        "finish",
                        json!([
                            {"content":"Write the parser","status":"completed"},
                            {"content":"Test it","status":"completed"}
                        ]),
                    );
                }
                text("ALL-DONE")
            }
            Self::Blocks => {
                if !sent_back(input) {
                    return text("All finished.");
                }
                if !result(input, "block") {
                    return write(
                        "block",
                        json!([
                            {"content":"Write the parser","status":"completed"},
                            {"content":"Test it","status":"blocked","reason":"Needs the test database password"}
                        ]),
                    );
                }
                text("I need the password.")
            }
            Self::Asks => text("Which database should the parser use?"),
            Self::Stalls => text("All finished."),
            Self::ChurnsAfterDone => {
                let done = input["messages"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|m| m["role"] == "tool")
                    .count();
                write(
                    &format!("churn-{done}"),
                    json!([{"content": format!("Step {done}"), "status":"completed"}]),
                )
            }
            Self::Churns => {
                let done = input["messages"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|m| m["role"] == "tool")
                    .count();
                write(
                    &format!("churn-{done}"),
                    json!([{"content": format!("Step {done}"), "status":"pending"}]),
                )
            }
        }
    }
}

async fn harness(scenario: Scenario, turn_limit: Option<u32>) -> Harness {
    let h = Harness::start(false, 1, false).await;
    *h.script.goal.lock().unwrap() = Some(scenario);
    accepted_fixture::consent(&h.resources, &h.caller, 50, 40, 120).await;
    if let Some(limit) = turn_limit {
        let mut configuration =
            crate::configuration::service::load(h.database(), h.caller.principal())
                .await
                .unwrap();
        configuration.preferences.context.goal_turn_limit = limit;
        crate::configuration::service::save_verified(&h.resources, &h.caller, configuration)
            .await
            .unwrap();
    }
    crate::conversations::goals::save_chat_goal(&h.caller, 1, 0, Some("Build the parser"))
        .await
        .unwrap();
    h.start_root().await;
    original_fixture::terminal(h.database(), ROOT).await;
    assert_eq!(
        h.status(ROOT).await,
        Some(RunLifecycleState::Completed),
        "{}",
        h.explain().await
    );
    h
}

async fn goal(h: &Harness) -> Option<String> {
    crate::conversations::goals::load_chat_goal(h.database(), 1)
        .await
        .unwrap()
        .value
}

async fn last_note(h: &Harness) -> String {
    sqlx::query_scalar(
        "select content from messages where chat_id=1 and role='assistant' and provider_payload_json is null order by id desc limit 1",
    )
    .fetch_one(h.database().sqlite_pool().unwrap())
    .await
    .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_that_stops_early_is_sent_back_and_a_finished_goal_is_cleared() {
    let h = harness(Scenario::Finishes, None).await;
    let requests = h.script.requests.lock().unwrap().clone();
    assert_eq!(requests.len(), 4, "plan, early stop, finish, done");
    assert!(requests[2]["messages"].to_string().contains(
        "2 todos are still open: Write the parser; Test it. Keep going, or mark one blocked and say why."
    ));
    assert!(requests[0]["messages"]
        .to_string()
        .contains("Current user goal"));
    assert_eq!(goal(&h).await, None);
    assert_eq!(last_note(&h).await, "Goal complete: Build the parser");
    h.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn blocked_todos_end_the_run_and_are_listed_for_the_user() {
    let h = harness(Scenario::Blocks, None).await;
    assert_eq!(h.script.requests.lock().unwrap().len(), 4);
    assert_eq!(
        last_note(&h).await,
        "Blocked, waiting on you:\n- Test it: Needs the test database password"
    );
    assert_eq!(goal(&h).await.as_deref(), Some("Build the parser"));
    // Live readers get the note as an answer event, not only after a reload.
    let streamed: i64 = sqlx::query_scalar(
        "select count(*) from agent_run_events where json_extract(event_json,'$.type')='assistant_delta' and json_extract(event_json,'$.text') like 'Blocked, waiting on you:%'",
    )
    .fetch_one(h.database().sqlite_pool().unwrap())
    .await
    .unwrap();
    assert_eq!(streamed, 1);
    h.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_question_ends_the_run_without_sending_the_agent_back() {
    let h = harness(Scenario::Asks, None).await;
    assert_eq!(h.script.requests.lock().unwrap().len(), 2);
    assert_eq!(goal(&h).await.as_deref(), Some("Build the parser"));
    h.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_turn_limit_stops_an_agent_that_keeps_stalling() {
    let h = harness(Scenario::Stalls, Some(3)).await;
    assert_eq!(h.script.requests.lock().unwrap().len(), 3);
    assert_eq!(
        last_note(&h).await,
        "Stopped at the goal's limit of 3 turns. 2 todos are still open: Write the parser; Test it."
    );
    assert_eq!(goal(&h).await.as_deref(), Some("Build the parser"));
    h.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_turn_limit_also_stops_an_agent_that_keeps_calling_tools() {
    let h = harness(Scenario::Churns, Some(3)).await;
    assert_eq!(h.script.requests.lock().unwrap().len(), 3);
    assert!(last_note(&h)
        .await
        .starts_with("Stopped at the goal's limit of 3 turns."));
    assert_eq!(goal(&h).await.as_deref(), Some("Build the parser"));
    h.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_turn_limit_applies_when_no_todos_are_open() {
    let h = harness(Scenario::ChurnsAfterDone, Some(3)).await;
    assert_eq!(h.script.requests.lock().unwrap().len(), 3);
    assert_eq!(
        last_note(&h).await,
        "Stopped at the goal's limit of 3 turns."
    );
    let saved = crate::conversations::goals::load_chat_goal(h.database(), 1)
        .await
        .unwrap();
    assert_eq!(saved.value.as_deref(), Some("Build the parser"));
    assert_eq!(saved.revision, 1);
    assert_eq!(
        h.count("select count(*) from messages where chat_id=1 and role='assistant' and content like 'Goal complete:%'")
            .await,
        0
    );
    h.close().await;
}
