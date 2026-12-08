//! Worker tools exercised by the real loop and loopback scripted provider.
use super::*;

#[derive(Clone, Copy)]
pub(super) enum Scenario {
    Stop,
    Steer,
    Continue(bool),
    Tools,
    Worktree(u8),
    Depth,
    Defaults,
}

const MEMORY_QUESTION: &str = "What is my favourite colour?";

fn result<'a>(input: &'a Value, id: &str) -> Option<&'a str> {
    input["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["role"] == "tool" && m["tool_call_id"] == id)
        .and_then(|m| m["content"].as_str())
}
fn handle(input: &Value, id: &str) -> String {
    serde_json::from_str::<Value>(result(input, id).unwrap()).unwrap()["run_id"]
        .as_str()
        .unwrap()
        .to_owned()
}
fn has_user(input: &Value, text: &str) -> bool {
    input["messages"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["role"] == "user" && m["content"] == text)
}
fn delegate(id: &str, task: &str, background: bool) -> String {
    call(
        id,
        "subagent_start",
        json!({"agent_id":"worker","task":task,"background":background}),
    )
}
impl Scenario {
    pub(super) async fn answer(self, script: &Script, input: &Value) -> String {
        let worker = !has_user(input, ROOT_TASK);
        match self {
            Self::Stop if worker => {
                if has_user(input, "SIBLING") {
                    return text("SIBLING-DONE");
                }
                if has_user(input, "LEAF") {
                    open(&script.worker_gate).await;
                    return text("LEAF-DONE");
                }
                if result(input, "leaf").is_none() {
                    return delegate("leaf", "LEAF", true);
                }
                if result(input, "worker-list").is_none() {
                    return call("worker-list", "subagent_list", json!({}));
                }
                if result(input, "forbidden-stop").is_none() {
                    return call("forbidden-stop", "subagent_stop", json!({"run_id":ROOT}));
                }
                open(&script.worker_gate).await;
                text("BRANCH-DONE")
            }
            Self::Stop => {
                if result(input, "sibling").is_none() {
                    return delegate("sibling", "SIBLING", false);
                }
                if result(input, "branch").is_none() {
                    return delegate("branch", "BRANCH\nsecond line", true);
                }
                open(&script.root_gate).await;
                if result(input, "root-list").is_none() {
                    return call("root-list", "subagent_list", json!({}));
                }
                if result(input, "stop").is_none() {
                    return call(
                        "stop",
                        "subagent_stop",
                        json!({"run_id":handle(input,"branch")}),
                    );
                }
                text("ROOT-DONE")
            }
            Self::Steer if worker => {
                if has_user(input, "REDIRECT 日本語") {
                    return text("STEERED");
                }
                open(&script.worker_gate).await;
                text("BEFORE-STEERING")
            }
            Self::Steer => {
                if result(input, "worker").is_none() {
                    return delegate("worker", "WORK", true);
                }
                if result(input, "message").is_none() {
                    return call(
                        "message",
                        "subagent_message",
                        json!({"run_id":handle(input,"worker"),"message":"REDIRECT 日本語"}),
                    );
                }
                text("ROOT-DONE")
            }
            Self::Continue(_) if worker => {
                if has_user(input, "CONTINUE") {
                    text("CONTINUED")
                } else {
                    text("ORIGINAL-ANSWER")
                }
            }
            Self::Continue(background) => {
                if result(input, "worker").is_none() {
                    return delegate("worker", "ORIGINAL-TASK", false);
                }
                if result(input, "list").is_none() {
                    return call("list", "subagent_list", json!({}));
                }
                if result(input, "continue").is_none() {
                    let list: Value = serde_json::from_str(result(input, "list").unwrap()).unwrap();
                    return call(
                        "continue",
                        "subagent_message",
                        json!({"run_id":list["workers"][0]["run_id"],"message":"CONTINUE","background":background}),
                    );
                }
                text("ROOT-DONE")
            }
            Self::Tools if worker => {
                if result(input, "denied").is_none() {
                    return call(
                        "denied",
                        "file_patch",
                        json!({"patch":"*** Begin Patch\n*** Add File: forbidden.txt\n+no\n*** End Patch"}),
                    );
                }
                text("RESTRICTED-DONE")
            }
            Self::Tools => {
                if result(input, "worker").is_none() {
                    delegate("worker", "RESTRICTED-TASK", false)
                } else {
                    text("ROOT-DONE")
                }
            }
            Self::Defaults if !worker => {
                if result(input, "worker").is_none() {
                    return delegate("worker", "DEFAULTS-TASK", false);
                }
                if result(input, "ask").is_none() {
                    return call("ask", "ask_memory", json!({"question": MEMORY_QUESTION}));
                }
                text("ROOT-DONE")
            }
            Self::Defaults if has_user(input, "DEFAULTS-TASK") => text("WORKER-DONE"),
            // The memory agent: it searches with the question as asked.
            Self::Defaults => match result(input, "search") {
                None => call(
                    "search",
                    "memory",
                    json!({"operation":"search","query":MEMORY_QUESTION}),
                ),
                Some(found) if found.contains("indigo") => text("HIT"),
                Some(_) => text("MISS"),
            },
            Self::Depth if worker => {
                if has_user(input, "LEAF") {
                    return text("LEAF-DONE");
                }
                if result(input, "leaf").is_none() {
                    return delegate("leaf", "LEAF", false);
                }
                text("BRANCH-DONE")
            }
            Self::Depth => {
                if result(input, "branch").is_none() {
                    return delegate("branch", "BRANCH", false);
                }
                if result(input, "list").is_none() {
                    return call("list", "subagent_list", json!({}));
                }
                if result(input, "continue").is_none() {
                    let list: Value = serde_json::from_str(result(input, "list").unwrap()).unwrap();
                    let leaf = list["workers"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|row| row["task"] == "LEAF")
                        .unwrap();
                    return call(
                        "continue",
                        "subagent_message",
                        json!({"run_id": leaf["run_id"], "message": "CONTINUE"}),
                    );
                }
                text("ROOT-DONE")
            }
            Self::Worktree(mode) if worker => {
                if result(input, "read").is_none() {
                    return call("read", "file_read", json!({"path":"seed.txt"}));
                }
                if mode > 0 && result(input, "write").is_none() {
                    return call(
                        "write",
                        "file_patch",
                        json!({"patch":"*** Begin Patch\n*** Add File: changed.txt\n+worker change\n*** End Patch"}),
                    );
                }
                if mode == 2 {
                    // The test commits in the checkout while the worker waits here.
                    open(&script.worker_gate).await;
                }
                text("WORKTREE-DONE")
            }
            Self::Worktree(mode) => {
                if result(input, "worker").is_none() {
                    return call(
                        "worker",
                        "subagent_start",
                        json!({"agent_id":"worker","task":"TREE-TASK","isolation":"worktree","background":mode == 1}),
                    );
                }
                text("ROOT-DONE")
            }
        }
    }
}

async fn harness(scenario: Scenario) -> Harness {
    let h = Harness::start(false, 4, true).await;
    if matches!(scenario, Scenario::Stop) {
        h.script.allow_disconnect.store(true, Ordering::Relaxed);
    }
    *h.script.controls.lock().unwrap() = Some(scenario);
    accepted_fixture::consent(&h.resources, &h.caller, 50, 40, 120).await;
    h
}
async fn tool_output(h: &Harness, id: &str) -> String {
    let output = h
        .script
        .requests
        .lock()
        .unwrap()
        .iter()
        .rev()
        .find_map(|input| result(input, id).map(str::to_owned));
    output.unwrap_or_else(|| panic!("Model never received tool result {id}"))
}
// A run in this fixture can be admitted for 120 seconds. Give it time to
// settle and deliver the commit notification, but fail if anything is left.
const SETTLEMENT_WAIT: Duration = Duration::from_secs(150);
// The provider barriers must be reached well within the fixture's run budget.
const REQUEST_WAIT: Duration = Duration::from_secs(60);

async fn complete(h: &Harness) {
    use kanto_contracts::events::AppEvent;
    use tokio::sync::broadcast::error::RecvError;

    let mut changes = h.database().signals().subscribe();
    let settled = tokio::time::timeout(SETTLEMENT_WAIT, async {
        loop {
            let active = h
                .count(
                    "select count(*) from agent_runs where lifecycle_status in ('queued','running','cancelling')",
                )
                .await;
            if active == 0 {
                return;
            }
            loop {
                match changes.recv().await {
                    Ok(change) if matches!(change.event, AppEvent::RunSettled { .. }) => break,
                    Ok(_) => continue,
                    Err(RecvError::Lagged(_)) => break,
                    Err(RecvError::Closed) => panic!("run settlement notifications closed"),
                }
            }
        }
    })
    .await;
    if settled.is_err() {
        panic!(
            "timed out waiting for all runs to settle\n{}",
            h.explain().await
        );
    }
}

async fn wait_for_request(h: &Harness, what: &str, matches: impl Fn(&Value) -> bool) {
    let mut changed = h.script.requests_changed.subscribe();
    let reached = tokio::time::timeout(REQUEST_WAIT, async {
        loop {
            if h.script.requests.lock().unwrap().iter().any(&matches) {
                return;
            }
            changed
                .changed()
                .await
                .expect("fixture request notifications closed");
        }
    })
    .await;
    if reached.is_err() {
        panic!("timed out waiting for {what}\n{}", h.explain().await);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn list_workers_scopes_descendants_and_stop_worker_cancels_subtree() {
    let h = harness(Scenario::Stop).await;
    h.start_root().await;
    wait_for_request(&h, "worker's refused stop", |input| {
        result(input, "forbidden-stop").is_some()
    })
    .await;
    // Both worker and grandchild are held in actual provider requests.
    wait_for_request(&h, "leaf provider request", |input| has_user(input, "LEAF")).await;
    let listed: Value = serde_json::from_str(&tool_output(&h, "worker-list").await).unwrap();
    assert_eq!(listed["workers"].as_array().unwrap().len(), 1);
    assert_eq!(listed["workers"][0]["task"], "LEAF");
    assert!(tool_output(&h, "forbidden-stop")
        .await
        .contains("not a descendant"));
    h.script.root_gate.send_replace(true);
    original_fixture::terminal(h.database(), ROOT).await;
    complete(&h).await;
    let listed: Value = serde_json::from_str(&tool_output(&h, "root-list").await).unwrap();
    assert_eq!(listed["workers"].as_array().unwrap().len(), 3);
    let rows = listed["workers"].as_array().unwrap();
    assert_eq!(
        rows.iter().find(|row| row["task"] == "SIBLING").unwrap()["result"],
        "SIBLING-DONE"
    );
    assert!(rows.iter().any(|row| row["task"] == "BRANCH"));
    assert_ne!(
        rows[0]["status"], "completed",
        "active workers are listed first"
    );
    for row in listed["workers"].as_array().unwrap() {
        assert_eq!(row["agent_id"], "worker");
        assert!(row["started_at"].is_string() && row["last_activity"].is_string());
    }
    let stopped: Value = serde_json::from_str(&tool_output(&h, "stop").await).unwrap();
    assert_eq!(stopped["status"], "cancelled");
    assert_eq!(
        h.count("select count(*) from agent_runs where lifecycle_status='cancelled'")
            .await,
        2
    );
    assert_eq!(h.status(ROOT).await, Some(RunLifecycleState::Completed));
    h.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn message_worker_applies_running_steering_at_the_next_boundary() {
    let h = harness(Scenario::Steer).await;
    h.start_root().await;
    original_fixture::terminal(h.database(), ROOT).await;
    assert!(tool_output(&h, "message").await.contains("message_queued"));
    assert_eq!(
        h.count("select count(*) from worker_steering where applied_message_id is not null")
            .await,
        0
    );
    h.script.worker_gate.send_replace(true);
    complete(&h).await;
    assert_eq!(
        h.count("select count(*) from worker_steering where applied_message_id is not null")
            .await,
        1
    );
    assert_eq!(
        h.count("select count(*) from messages where role='assistant' and content='STEERED'")
            .await,
        1
    );
    h.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn message_worker_continues_foreground_and_background_with_own_history() {
    for background in [false, true] {
        let h = harness(Scenario::Continue(background)).await;
        h.start_root().await;
        original_fixture::terminal(h.database(), ROOT).await;
        complete(&h).await;
        let links: Vec<(String,i64,i64)> = sqlx::query_as("select r.id,r.chat_id,p.chat_id from agent_runs r join agent_runs p on p.id=r.previous_run_id where r.parent_run_id is not null")
            .fetch_all(h.database().sqlite_pool().unwrap()).await.unwrap();
        assert_eq!(links.len(), 1, "{}", h.explain().await);
        assert_eq!(links[0].1, links[0].2);
        assert_eq!(
            h.status(&links[0].0).await,
            Some(RunLifecycleState::Completed)
        );
        let requests = h.script.requests.lock().unwrap().clone();
        let continued = requests
            .iter()
            .find(|input| has_user(input, "CONTINUE"))
            .unwrap();
        assert!(has_user(continued, "ORIGINAL-TASK"));
        assert!(!has_user(continued, ROOT_TASK));
        assert!(continued["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["role"] == "assistant" && m["content"] == "ORIGINAL-ANSWER"));
        if background {
            let output: Value = serde_json::from_str(&tool_output(&h, "continue").await).unwrap();
            assert_eq!(output["run_id"], links[0].0);
            h.dispatch_twice().await;
            complete(&h).await;
            assert_eq!(
                h.count("select count(*) from root_reports where consumed_message_id is not null")
                    .await,
                1
            );
            assert!(h.script.requests_containing("CONTINUED") > 0);
        } else {
            assert!(tool_output(&h, "continue").await.contains("CONTINUED"));
        }
        h.close().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_grandchild_is_refused_when_continued_from_above_its_parent() {
    let h = harness(Scenario::Depth).await;
    h.start_root().await;
    complete(&h).await;
    // The root did not start this grandchild, so the continuation is refused before
    // any attempt starts. A started attempt sends the new message as a user message.
    assert!(tool_output(&h, "continue")
        .await
        .contains("Continue this worker from the run one level above it."));
    let continued = h
        .script
        .requests
        .lock()
        .unwrap()
        .iter()
        .filter(|input| has_user(input, "CONTINUE"))
        .count();
    assert_eq!(continued, 0);
    h.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn profile_tools_intersect_parent_declarations_and_block_undeclared_calls() {
    let h = harness(Scenario::Tools).await;
    let mut configuration = crate::configuration::service::load(h.database(), h.caller.principal())
        .await
        .unwrap();
    for agent in &mut configuration.agents {
        agent.tools = Some(if agent.id == "lead" {
            vec!["subagent_start".into(), "file_read".into()]
        } else {
            vec!["file_read".into(), "file_patch".into()]
        });
    }
    crate::configuration::service::save_verified(&h.resources, &h.caller, configuration)
        .await
        .unwrap();
    h.start_root().await;
    original_fixture::terminal(h.database(), ROOT).await;
    let requests = h.script.requests.lock().unwrap().clone();
    let worker = requests
        .iter()
        .find(|input| has_user(input, "RESTRICTED-TASK"))
        .unwrap();
    let names: Vec<&str> = worker["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["function"]["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["file_read"]);
    let denied = tool_output(&h, "denied").await;
    assert!(
        denied.contains("not allowed") || denied.contains("not declared"),
        "{denied}"
    );
    assert_eq!(h.status(ROOT).await, Some(RunLifecycleState::Completed));
    h.close().await;
}

async fn git(root: &std::path::Path, args: &[&str]) -> String {
    let mut command = tokio::process::Command::new("git");
    command.env_clear();
    for key in ["PATH", "SystemRoot", "WINDIR"] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    let output = tokio::time::timeout(
        Duration::from_secs(10),
        command
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", root.join(".no-global-git-config"))
            .env("GIT_TERMINAL_PROMPT", "0")
            .args([
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.test",
                "-c",
                "commit.gpgSign=false",
                "-c",
                "core.hooksPath=.no-fixture-hooks",
            ])
            .args(args)
            .current_dir(root)
            .kill_on_drop(true)
            .output(),
    )
    .await
    .expect("fixture Git command timed out")
    .expect("run fixture Git command");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires real Git commands in a non-root user-systemd session"]
async fn worktree_isolation_runs_inside_checkout_cleans_or_keeps_changes_and_commits() {
    for mode in 0..=2 {
        let h = harness(Scenario::Worktree(mode)).await;
        let root = h.fixture.root.join("project");
        std::fs::create_dir(&root).unwrap();
        git(&root, &["init", "--template="]).await;
        std::fs::create_dir_all(root.join(".git/info")).unwrap();
        std::fs::write(root.join("seed.txt"), "original seed").unwrap();
        git(&root, &["add", "seed.txt"]).await;
        git(&root, &["commit", "-m", "initial"]).await;
        let directory = crate::projects::selection::select(
            h.database(),
            h.caller.principal(),
            kanto_contracts::projects::ProjectTarget::Directory(root.to_str().unwrap().into()),
            None,
        )
        .await
        .unwrap()
        .directory
        .unwrap();
        h.start_root_in(Some(directory.id), AccessScope::FullAccess)
            .await;
        if mode == 2 {
            until!(
                h,
                "worker holds after writing",
                h.script
                    .requests
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|input| result(input, "write").is_some())
            );
            let stored: String = sqlx::query_scalar(
                "select request_json from agent_runs where parent_run_id is not null limit 1",
            )
            .fetch_one(h.database().sqlite_pool().unwrap())
            .await
            .unwrap();
            let stored: Value = serde_json::from_str(&stored).unwrap();
            let checkout = root.join(stored["worktree"]["path"].as_str().unwrap());
            git(&checkout, &["add", "changed.txt"]).await;
            git(&checkout, &["commit", "-m", "worker"]).await;
            h.script.worker_gate.send_replace(true);
        }
        original_fixture::terminal(h.database(), ROOT).await;
        complete(&h).await;
        let delegated = tool_output(&h, "worker").await;
        assert!(
            delegated.contains("WORKTREE-DONE") || delegated.contains("\"status\":\"running\""),
            "worktree delegation did not start: {delegated}"
        );
        assert!(tool_output(&h, "read").await.contains("original seed"));
        let (child_id, stored): (String, String) = sqlx::query_as(
            "select id,request_json from agent_runs where parent_run_id is not null limit 1",
        )
        .fetch_one(h.database().sqlite_pool().unwrap())
        .await
        .unwrap();
        let stored: Value = serde_json::from_str(&stored).unwrap();
        let relative = stored["worktree"]["path"].as_str().unwrap();
        let branch = stored["worktree"]["branch"].as_str().unwrap();
        let target = root.join(relative);
        assert_eq!(
            stored["worktree"]["owner"].as_str(),
            Some(child_id.as_str())
        );
        assert_eq!(relative, format!(".kanto/worktrees/run-{child_id}"));
        assert_eq!(branch, format!("kanto/run-{child_id}"));
        assert!(!root.join("changed.txt").exists());
        assert_eq!(
            std::fs::read_to_string(root.join(".git/info/exclude"))
                .unwrap()
                .lines()
                .filter(|line| *line == ".kanto/worktrees/")
                .count(),
            1
        );
        let branches = git(&root, &["branch", "--list", "kanto/*"]).await;
        if mode == 0 {
            assert!(!target.exists());
            assert!(branches.is_empty());
        } else {
            assert_eq!(
                std::fs::read_to_string(target.join("changed.txt")).unwrap(),
                "worker change\n"
            );
            assert!(branches.contains(branch));
            if mode == 1 {
                h.dispatch_twice().await;
                complete(&h).await;
                let report: String = sqlx::query_scalar("select content from root_reports")
                    .fetch_one(h.database().sqlite_pool().unwrap())
                    .await
                    .unwrap();
                assert!(report.contains(target.to_str().unwrap()) && report.contains(branch));
            } else {
                assert_eq!(git(&target, &["log", "-1", "--format=%s"]).await, "worker");
                let output = tool_output(&h, "worker").await;
                assert!(output.contains(target.to_str().unwrap()) && output.contains(branch));
            }
        }
        h.close().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires real Git commands in a non-root user-systemd session"]
async fn worktree_isolation_without_git_fails_clearly() {
    let h = harness(Scenario::Worktree(0)).await;
    let root = h.fixture.root.join("not-git");
    std::fs::create_dir(&root).unwrap();
    let directory = crate::projects::selection::select(
        h.database(),
        h.caller.principal(),
        kanto_contracts::projects::ProjectTarget::Directory(root.to_str().unwrap().into()),
        None,
    )
    .await
    .unwrap()
    .directory
    .unwrap();
    // Isolation needs a full-access run; a project-only run is refused before git starts.
    h.start_root_in(Some(directory.id), AccessScope::FullAccess)
        .await;
    original_fixture::terminal(h.database(), ROOT).await;
    let output = tool_output(&h, "worker").await;
    assert!(
        output.contains("not a git repository"),
        "expected Git's missing-repository error, not a supervisor or authority refusal: {output}"
    );
    assert_eq!(
        h.count("select count(*) from agent_runs where parent_run_id is not null and lifecycle_status='failed'")
            .await,
        1,
        "checkout failure retains its admitted child and terminal outcome"
    );
    h.close().await;
}

/// A read-only run may not create an isolated checkout: git would run the
/// repository's own filters and fsmonitor, which are programs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn worktree_isolation_is_refused_for_read_only_runs() {
    let h = harness(Scenario::Worktree(0)).await;
    let root = h.fixture.root.join("project-only");
    std::fs::create_dir(&root).unwrap();
    let directory = crate::projects::selection::select(
        h.database(),
        h.caller.principal(),
        kanto_contracts::projects::ProjectTarget::Directory(root.to_str().unwrap().into()),
        None,
    )
    .await
    .unwrap()
    .directory
    .unwrap();
    h.start_root_in(Some(directory.id), AccessScope::ReadOnly)
        .await;
    original_fixture::terminal(h.database(), ROOT).await;
    assert!(tool_output(&h, "worker")
        .await
        .contains("Read only can't run commands outside the sandbox"));
    assert_eq!(
        h.count("select count(*) from agent_runs where parent_run_id is not null")
            .await,
        0
    );
    h.close().await;
}

/// The subagent inherits the chat's model, while memory uses its explicit route.
/// Neither worker creates a visible chat.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn blank_subagent_models_and_first_memory_questions_work_and_the_runs_stay_out_of_the_sidebar(
) {
    use crate::memory::service::MemoryService;
    use kanto_contracts::{
        memory::{MemoryKind, MemoryLayers, MemoryScope, MemorySettings, RememberMemoryRequest},
        providers::{catalog::ModelProtocol, pools::ModelSelection},
    };

    for (scope, memory_model) in [
        (AccessScope::WorkspaceWrite, MODEL),
        (AccessScope::WorkspaceWrite, MEMORY_MODEL),
        (AccessScope::ReadOnly, MEMORY_MODEL),
    ] {
        let h = harness(Scenario::Defaults).await;
        let mut configuration =
            crate::configuration::service::load(h.database(), h.caller.principal())
                .await
                .unwrap();
        for agent in configuration.agents.iter_mut().filter(|a| a.id == "worker") {
            agent.provider = String::new();
            agent.model = String::new();
        }
        crate::configuration::service::save_verified(&h.resources, &h.caller, configuration)
            .await
            .unwrap();
        let memory = MemoryService::for_principal(
            h.database(),
            &h.resources.data_dir,
            &h.resources.credential_store,
            h.caller.principal(),
            Some(1),
        )
        .await
        .unwrap();
        let revision = memory.settings_snapshot().await.unwrap().revision;
        memory
            .save_settings_snapshot(kanto_contracts::memory::MemorySettingsSnapshot {
                revision,
                settings: MemorySettings {
                    layers: MemoryLayers::LEARNER,
                    agent_model: Some(ModelSelection::Direct {
                        provider_id: "custom".into(),
                        account_id: ACCOUNT.into(),
                        model_id: memory_model.into(),
                        protocol: ModelProtocol::OpenAiCompatible,
                    }),
                    ..Default::default()
                },
            })
            .await
            .unwrap();
        memory
            .remember(RememberMemoryRequest {
                chat_id: 1,
                title: "Favourite colour".into(),
                folder: String::new(),
                kind: MemoryKind::Fact,
                when: None,
                content: "The user's favourite colour is indigo".into(),
                pinned: false,
                scope: Some(MemoryScope::User),
                mutation_id: "defaults-memory".into(),
                call_id: None,
                provenance: Some("user".into()),
            })
            .await
            .unwrap();

        accepted_fixture::queue_with_saved_memory(
            &h.resources,
            &h.caller,
            Harness::root_intent(None, scope),
            ROOT,
        )
        .await;
        let context = accepted_fixture::context(&h.resources, &h.caller);
        ensure_run_started(&context, ROOT).await.unwrap();
        original_fixture::terminal(h.database(), ROOT).await;
        complete(&h).await;
        assert_eq!(h.status(ROOT).await, Some(RunLifecycleState::Completed));
        assert!(tool_output(&h, "worker").await.contains("WORKER-DONE"));
        let snapshot: String = sqlx::query_scalar(
            "select request_json from agent_runs where parent_run_id=$1 and json_extract(request_json,'$.memory_worker')=1",
        )
        .bind(ROOT)
        .fetch_one(h.database().sqlite_pool().unwrap())
        .await
        .unwrap();
        let worker =
            crate::runs::context::AdmittedRunRequest::decode_stored_snapshot(&snapshot).unwrap();
        let expected_model = memory_model;
        assert_eq!(worker.preferred_model_id(), Some(expected_model));
        assert_eq!(worker.preferred_account_id(), Some(ACCOUNT));
        {
            let requests = h.script.requests.lock().unwrap();
            let memory_request = requests
                .iter()
                .find(|input| has_user(input, MEMORY_QUESTION))
                .expect("the memory worker reached inference");
            assert_eq!(memory_request["model"], expected_model);
            let tools = memory_request["tools"].as_array().unwrap();
            assert_eq!(tools.len(), 1);
            assert_eq!(tools[0]["function"]["name"], "memory");
        }
        assert!(
            tool_output(&h, "ask").await.contains("HIT"),
            "the memory agent's first search missed"
        );
        assert_eq!(
            h.count("select count(*) from agent_runs where parent_run_id is not null and lifecycle_status='completed' and json_extract(request_json,'$.prompt') not like 'Review this completed turn only for durable user preferences,%'")
                .await,
            2,
            "{}",
            h.explain().await
        );

        let chats = h.count("select count(*) from chats").await;
        let listed = crate::storage::db::queries::conversations::sidebar::list_chats(h.database())
            .await
            .unwrap();
        assert!(
            chats >= 3,
            "the worker and the memory agent have chats of their own"
        );
        assert_eq!(
            listed.iter().map(|chat| chat.id).collect::<Vec<_>>(),
            [1],
            "only the user's chat is listed: {listed:?}"
        );
        h.close().await;
    }
}
