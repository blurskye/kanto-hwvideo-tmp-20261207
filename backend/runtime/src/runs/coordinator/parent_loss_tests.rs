//! Parent-loss recovery of an actual native child with a failed tool receipt.
//!
//! The coordinator owns the saved parent; its native delegation tool admits
//! and runs the child. A successful read precedes a physical write whose
//! receipt fails selectively. Child cleanup hits the SAME fault and retires
//! without terminalizing. The parent then exhausts its original model budget
//! and retires normally. Recovery must not hide the unresolved child evidence
//! behind Interrupted/Done, replay either effect, or acquire new authority.
#![cfg(unix)]

use super::*;
use crate::resources::RuntimeLifecycle;
use crate::runs::{cancellation, events, lifecycle, service};
use crate::storage::db::{
    queries::{conversations, runs as repository},
    test_support,
};
use futures_util::FutureExt;
use kanto_contracts::{
    configuration::StoredAgent,
    providers::{
        accounts::ConnectProviderAccountRequest,
        usage::reporting::{Granularity, UsageQuery},
    },
    runs::{access::AccessScope, AgentChatIntent, ToolOutcome},
    tools::ToolPresentation,
};
use serde_json::{json, Value};
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::sync::watch;

use crate::accepted_fixture;
#[path = "../admission/delegated_connectors/tests/positive_fixture.rs"]
mod original_fixture;

const WAIT: Duration = Duration::from_secs(60);
const PARENT: &str = "parent-loss-run";
const MODEL: &str = "fixture-model";
const ACCOUNT: &str = "parent-loss-account";
const LEAD: &str = "  lead ROLE 雪 e\u{301}\r\nline\rfinal ▎\n\n";
const PROMPT: &str = "  original parent 雪 e\u{301}\r\nline\rfinal ▎\n\n";
// Native delegation's string argument is present without boundary whitespace;
// all interior bytes must survive admission and the child's independent chat.
const ASSIGNMENT: &str = "Read then write only this assignment 雪 e\u{301}\r\nline\rfinal ▎";
const INPUT: &str = "  readable 雪 e\u{301} 👩‍💻\r\nline\rfinal ▎\n\n";
const OUTPUT: &str = "  written 雪 e\u{301} 👩‍💻\nline\nfinal ▎\n\n";
const THINKING: &str = "  received reasoning 雪 e\u{301} 👩‍💻\r\nline\rfinal ▎\n\n";
const READ_PATH: &str = "received-雪.txt";
const WRITE_PATH: &str = "written-雪.txt";
const READ_ID: &str = "child-read";
const WRITE_ID: &str = "child-write";

fn write_arguments() -> Value {
    let lines: String = OUTPUT.lines().map(|line| format!("+{line}\n")).collect();
    json!({"patch": format!("*** Begin Patch\n*** Add File: {WRITE_PATH}\n{lines}*** End Patch")})
}

async fn bounded<T>(future: impl Future<Output = T>) -> T {
    tokio::time::timeout(WAIT, future)
        .await
        .expect("native parent-loss fixture exceeded its 60-second bound")
}

// Panic must not strand either scripted response or leave the installed
// runtime admitting new work. Normal teardown also joins through its owner.
struct StopOnDrop(Arc<RuntimeLifecycle>);
impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.request_stop();
    }
}

struct ScriptedProvider {
    posts: Arc<AtomicUsize>,
    read_release: watch::Sender<bool>,
    write_release: watch::Sender<bool>,
    task: Option<tokio::task::JoinHandle<()>>,
}
impl Drop for ScriptedProvider {
    fn drop(&mut self) {
        self.read_release.send_replace(true);
        self.write_release.send_replace(true);
        if let Some(task) = &self.task {
            task.abort();
        }
    }
}
impl ScriptedProvider {
    async fn start() -> (Self, String) {
        let listener = bounded(tokio::net::TcpListener::bind("127.0.0.1:0"))
            .await
            .unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let posts = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&posts);
        let (read_release, mut read_wait) = watch::channel(false);
        let (write_release, mut write_wait) = watch::channel(false);
        let task = tokio::spawn(async move {
            loop {
                let (mut socket, _) = bounded(listener.accept()).await.unwrap();
                let (headers, body) = bounded(super::http_fixture::request(&mut socket))
                    .await
                    .unwrap();
                assert!(headers
                    .lines()
                    .any(|line| line.eq_ignore_ascii_case("authorization: Bearer fixture-only")));
                let (kind, body) = if headers.starts_with("GET /models ") {
                    (
                        "application/json",
                        json!({"data":[original_fixture::descriptor(MODEL)]}).to_string(),
                    )
                } else {
                    assert!(headers.starts_with("POST /chat/completions "));
                    let input: Value = serde_json::from_slice(&body).unwrap();
                    assert_eq!(input["model"], MODEL);
                    let messages = input["messages"].as_array().unwrap();
                    let ordinal = counted.fetch_add(1, Ordering::SeqCst) + 1;
                    let (id, name, arguments) = match ordinal {
                        1 => {
                            assert!(messages
                                .iter()
                                .any(|message| message["role"] == "user"
                                    && message["content"] == PROMPT));
                            (
                                "parent-delegation",
                                "subagent_start",
                                json!({"agent_id":"worker", "task":ASSIGNMENT}),
                            )
                        }
                        2 => {
                            assert!(messages.iter().any(|message| message["role"] == "user"
                                && message["content"] == ASSIGNMENT));
                            assert!(!messages.iter().any(|message| message["content"] == PROMPT));
                            bounded(read_wait.wait_for(|released| *released))
                                .await
                                .unwrap();
                            (READ_ID, "file_read", json!({"path":READ_PATH}))
                        }
                        3 => {
                            assert!(messages.iter().any(|message| message["role"] == "tool"
                                && message["tool_call_id"] == READ_ID));
                            bounded(write_wait.wait_for(|released| *released))
                                .await
                                .unwrap();
                            (WRITE_ID, "file_patch", write_arguments())
                        }
                        _ => panic!(
                            "recovery sent new provider work instead of reconciling evidence"
                        ),
                    };
                    assert!(input["tools"].as_array().unwrap().iter().any(|tool| tool
                        .pointer("/function/name")
                        .and_then(Value::as_str)
                        == Some(name)));
                    (
                        "text/event-stream",
                        super::http_fixture::tool(
                            id,
                            name,
                            arguments,
                            if ordinal == 3 { THINKING } else { "" },
                            "",
                        ),
                    )
                };
                bounded(super::http_fixture::response(
                    &mut socket,
                    "200 OK",
                    kind,
                    "",
                    &body,
                ))
                .await
                .unwrap();
            }
        });
        (
            Self {
                posts,
                read_release,
                write_release,
                task: Some(task),
            },
            origin,
        )
    }

    async fn reached(&self, ordinal: usize) {
        bounded(async {
            while self.posts.load(Ordering::SeqCst) < ordinal {
                assert!(
                    !self.task.as_ref().unwrap().is_finished(),
                    "scripted provider stopped early"
                );
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        assert_eq!(self.posts.load(Ordering::SeqCst), ordinal);
    }

    async fn close(mut self) {
        let task = self.task.take().unwrap();
        task.abort();
        assert!(bounded(task).await.unwrap_err().is_cancelled());
    }
}

async fn canonical(
    database: &Database,
    run: &str,
    chat: i64,
) -> (Value, Vec<crate::conversations::StoredMessage>) {
    (
        serde_json::to_value(
            bounded(events::events_after(database, run, 0))
                .await
                .unwrap(),
        )
        .unwrap(),
        bounded(conversations::load_chat(database, chat))
            .await
            .unwrap(),
    )
}

// Reservation IDs come from the actual usage owner, not synthetic receipt
// keys. Preserve charged token/state facts as well as accepted chat counters.
async fn routing_receipts(database: &Database, deadline: i64) -> Value {
    let query = UsageQuery {
        from: deadline - 120,
        until: deadline + 1,
        granularity: Granularity::Hour,
        utc_offset_minutes: 0,
        provider_id: None,
        account_id: Some(ACCOUNT.into()),
        pool_id: None,
        alias_id: None,
        model_id: None,
        project_id: None,
        agent_id: None,
        operation: None,
        origin: None,
        outcome: None,
        search: String::new(),
        cursor: None,
        page_size: 20,
    };
    let (attempts, truncated) = bounded(
        crate::storage::db::queries::providers::usage_reporting::report_rows(
            database, "owner", &query,
        ),
    )
    .await
    .unwrap();
    assert!(!truncated);
    assert!(
        attempts.len() >= 3,
        "actual provider attempts own their usage receipts"
    );
    let mut reservations = Vec::new();
    for attempt in &attempts {
        assert_eq!(attempt.route.account_id, ACCOUNT);
        assert_eq!(attempt.route.model_id, MODEL);
        let settlement = bounded(
            crate::storage::db::queries::providers::pools::tests::consumer_reservation_settlement(
                database,
                &attempt.attempt_id,
            ),
        )
        .await;
        reservations.push((&attempt.attempt_id, settlement));
    }
    serde_json::to_value((&attempts, reservations)).unwrap()
}

fn terminal_event(event: &AgentEvent) -> bool {
    matches!(
        event,
        AgentEvent::RunCompleted
            | AgentEvent::RunFailed { .. }
            | AgentEvent::RunInterrupted { .. }
            | AgentEvent::RunCancelled { .. }
            | AgentEvent::Done
    )
}

async fn recover_after_parent_retirement_inner(
    fixture: &test_support::Fixture,
    resources: &crate::resources::RuntimeResources,
    caller: &crate::identity::caller::AuthenticatedCaller,
    peer: &ScriptedProvider,
    origin: &str,
    cancel: bool,
) {
    let database = &fixture.database;
    bounded(crate::providers::accounts::service::connect_account(
        database,
        &resources.credentials,
        "owner",
        &ConnectProviderAccountRequest {
            region: String::new(),
            method: String::new(),
            operation_id: "parent-loss-connect".into(),
            expected_revision: None,
            id: ACCOUNT.into(),
            provider_id: "custom".into(),
            label: "Owned native parent loss".into(),
            credential: json!({"api_key":"fixture-only", "models_url":format!("{origin}/models"),
                "inference_url":format!("{origin}/chat/completions"), "protocol":"openai_compatible"})
            .to_string(),
        },
        &caller,
    ))
    .await
    .unwrap();
    // The child_execution_tests fixture's SAME explicit limits, normal worker
    // stack and saved policy. Nothing is raised after acceptance or recovery.
    bounded(accepted_fixture::consent(&resources, &caller, 3, 8, 60)).await;
    let mut configuration = bounded(crate::configuration::service::load(
        database,
        caller.principal(),
    ))
    .await
    .unwrap();
    configuration.preferences.subagents_enabled = true;
    // These scenarios drive direct tool calls; the default codemode is Only.
    configuration.preferences.model_rules.all.codemode =
        Some(kanto_contracts::configuration::Codemode::Off);
    configuration.set_primary_agent_prompt_text(original_fixture::CUSTOM.into());
    for (id, prompt, main) in [
        ("lead", LEAD, true),
        ("worker", original_fixture::WORKER, false),
    ] {
        configuration.agents.push(StoredAgent {
            tools: None,
            id: id.into(),
            name: id.into(),
            is_main_agent: main,
            is_subagent: !main,
            description: String::new(),
            icon: String::new(),
            provider: "custom".into(),
            model: MODEL.into(),
            default_thinking_variant: "Default".into(),
            prompt: prompt.into(),
            tail: None,
            model_selection: None,
        });
    }
    let saved = bounded(crate::configuration::service::save_verified(
        &resources,
        &caller,
        configuration,
    ))
    .await
    .unwrap();
    let project = fixture.root.join("native-parent-loss-project");
    std::fs::create_dir(&project).unwrap();
    std::fs::write(project.join(READ_PATH), INPUT).unwrap();
    let selection = bounded(crate::projects::selection::select(
        database,
        caller.principal(),
        kanto_contracts::projects::ProjectTarget::Directory(project.to_str().unwrap().into()),
        None,
    ))
    .await
    .unwrap();
    let directory = selection.directory.unwrap().id;
    let parent = bounded(accepted_fixture::queue(
        &resources,
        &caller,
        AgentChatIntent {
            codemode: None,
            chat_id: 1,
            prompt: PROMPT.into(),
            mode: AgentRunMode::Build,
            access_scope: AccessScope::WorkspaceWrite,
            preferred_provider_id: Some("custom".into()),
            preferred_account_id: Some(ACCOUNT.into()),
            preferred_model_id: Some(MODEL.into()),
            project_directory_id: Some(directory.clone()),
            agent_id: Some("lead".into()),
            bot_id: None,
            thinking_variant: None,
            speed_variant: None,
            attachment_ids: vec![],
            model_selection: None,
            worktree: None,
        },
        PARENT,
    ))
    .await;
    assert_eq!(
        parent.instructions.as_deref().unwrap().as_bytes(),
        original_fixture::root_instructions(&[LEAD]).as_bytes()
    );
    let context = accepted_fixture::context(&resources, &caller);
    let parent_raw = bounded(repository::agent_run_execution(database, PARENT))
        .await
        .unwrap()
        .unwrap()
        .1;
    bounded(ensure_run_started(&context, PARENT)).await.unwrap();
    peer.reached(2).await;
    let starts = bounded(events::events_after(database, PARENT, 0))
        .await
        .unwrap();
    let children = starts
        .iter()
        .filter_map(|(_, event)| match event {
            AgentEvent::ChildRunStarted {
                run_id,
                agent_id,
                depth,
                ..
            } => Some((run_id, agent_id, *depth)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(children.len(), 1);
    let (child_id, agent, depth) = children[0];
    assert_eq!((agent.as_str(), depth), ("worker", 1));
    let live_spawn_id = starts.iter().rev().find_map(|(_, event)| match event {
        AgentEvent::ToolStarted {
            name,
            presentation_json: Some(raw),
            ..
        } if name == "subagent_start" => {
            let presentation = serde_json::from_str::<ToolPresentation>(raw).unwrap();
            match presentation.project_details {
                Some(kanto_contracts::tools::project::ProjectToolDetails::StartedWorker {
                    run_id,
                }) => Some(run_id),
                _ => None,
            }
        }
        _ => None,
    });
    assert_eq!(live_spawn_id.as_deref(), Some(child_id.as_str()));
    let (status, child, lineage, root, depth) =
        bounded(service::load_execution(database, child_id))
            .await
            .unwrap()
            .unwrap();
    assert_eq!(status, RunLifecycleState::Running);
    assert_eq!(
        (lineage.as_deref(), root.as_str(), depth),
        (Some(PARENT), PARENT, 1)
    );
    assert_ne!(child.chat_id, parent.chat_id);
    assert_eq!(child.execution_principal(), parent.execution_principal());
    assert_eq!(child.execution_principal(), Some("owner"));
    assert_eq!(child.agent_id.as_deref(), Some("worker"));
    assert_eq!(
        child.project_directory_id.as_deref(),
        Some(directory.as_str())
    );
    assert_eq!(child.access_scope(), parent.access_scope());
    assert_eq!(child.preferred_provider_id, parent.preferred_provider_id);
    assert_eq!(child.preferred_account_id.as_deref(), Some(ACCOUNT));
    assert_eq!(child.preferred_model_id.as_deref(), Some(MODEL));
    assert_eq!(child.catalog_revision, parent.catalog_revision);
    assert!(child.catalog_revision.is_some());
    // The fixture model has no reasoning variants. Admission freezes the worker's
    // normalized "None", independent of the parent's unset override.
    assert_eq!(parent.thinking_variant, None);
    assert_eq!(
        child.thinking_variant,
        Some(crate::providers::ThinkingVariant::None)
    );
    assert_eq!(child.speed_variant, None);
    assert_eq!(child.bot_id(), None);
    assert_eq!(child.memory_settings, parent.memory_settings);
    assert!(child
        .memory_settings
        .as_ref()
        .is_none_or(|memory| !memory.settings.layers.agent));
    assert!(service::incomplete_snapshot_reason(&child).is_none());
    assert_eq!(child.prompt.as_bytes(), ASSIGNMENT.as_bytes());
    assert_eq!(
        child.instructions.as_deref().unwrap().as_bytes(),
        original_fixture::worker_instructions(&[original_fixture::WORKER]).as_bytes()
    );
    let child_raw = bounded(repository::agent_run_execution(database, child_id))
        .await
        .unwrap()
        .unwrap()
        .1;
    assert!(run_has_external_owner(&fixture.root, PARENT).unwrap());
    assert!(run_has_external_owner(&fixture.root, child_id).unwrap());
    let live = canonical(database, child_id, child.chat_id).await;
    let live_parent = canonical(database, PARENT, parent.chat_id).await;
    bounded(ensure_run_started(&context, child_id))
        .await
        .unwrap();
    bounded(ensure_run_started(&context, PARENT)).await.unwrap();
    assert_eq!(
        canonical(database, child_id, child.chat_id).await,
        live,
        "recovery cannot project over the actual child owner while its parent is live"
    );
    assert_eq!(
        canonical(database, PARENT, parent.chat_id).await,
        live_parent
    );
    assert_eq!(peer.posts.load(Ordering::SeqCst), 2);

    peer.read_release.send_replace(true);
    peer.reached(3).await;
    let read_events = bounded(events::events_after(database, child_id, 0))
        .await
        .unwrap();
    let read_result = read_events
        .iter()
        .filter_map(|(_, event)| match event {
            AgentEvent::ToolResult {
                call_id,
                name,
                output,
                ok,
                outcome,
                ..
            } if call_id == READ_ID => Some((name.as_str(), output.as_str(), *ok, *outcome)),
            _ => None,
        })
        .collect::<Vec<_>>();
    let expected_read =
        "Read file, lines 1-3. EOF.\n1:   readable 雪 e\u{301} 👩‍💻\r\n2: line\rfinal ▎\n3: \n";
    assert_eq!(
        read_result,
        vec![("file_read", expected_read, true, Some(ToolOutcome::Success))]
    );
    let read_rows = bounded(conversations::load_chat(database, child.chat_id))
        .await
        .unwrap();
    assert_eq!(read_rows.iter().filter(|row| row.role == "tool").count(), 1);
    assert!(!project.join(WRITE_PATH).exists());
    bounded(conversations::tool_receipt_fault::install(
        database,
        child.chat_id,
    ))
    .await
    .unwrap();
    peer.write_release.send_replace(true);
    // Normal child cleanup must propagate the selective receipt failure. No
    // abort, hand-authored lifecycle/result or direct recovery helper creates
    // the ownerless child. The actual parent then refuses a fourth model turn.
    bounded(async {
        while resources.handles.lifecycle.outstanding() != 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    assert_eq!(
        bounded(lifecycle::status(database, PARENT)).await.unwrap(),
        Some(RunLifecycleState::Failed)
    );
    assert_eq!(bounded(lifecycle::status(database, child_id)).await.unwrap(), Some(RunLifecycleState::Running),
        "if native cleanup already settled the child, this fixture needs a supported lifetime seam, not synthetic evidence");
    assert!(!run_has_external_owner(&fixture.root, PARENT).unwrap());
    assert!(!run_has_external_owner(&fixture.root, child_id).unwrap());
    assert_eq!(peer.posts.load(Ordering::SeqCst), 3);
    assert_eq!(
        std::fs::read(project.join(READ_PATH)).unwrap(),
        INPUT.as_bytes()
    );
    assert_eq!(
        std::fs::read(project.join(WRITE_PATH)).unwrap(),
        OUTPUT.as_bytes()
    );
    let pending = bounded(events::events_after(database, child_id, 0))
        .await
        .unwrap();
    assert!(!pending.iter().any(|(_, event)| terminal_event(event)));
    assert!(pending
        .iter()
        .any(|(_, event)| matches!(event, AgentEvent::RuntimeSelected {
        provider_id, model_id,
    } if provider_id == "custom" && model_id == MODEL)));
    assert!(!pending.iter().any(|(_, event)| matches!(event,
        AgentEvent::ToolResult { call_id, .. } if call_id == WRITE_ID)));
    let arguments = pending
        .iter()
        .filter_map(|(_, event)| match event {
            AgentEvent::ToolArgumentsDelta { call_id, delta } if call_id == WRITE_ID => {
                Some(delta.as_str())
            }
            _ => None,
        })
        .collect::<String>();
    assert_eq!(
        arguments.as_bytes(),
        write_arguments().to_string().as_bytes()
    );
    let presentations = pending
        .iter()
        .filter_map(|(_, event)| match event {
            AgentEvent::ToolStarted {
                call_id,
                name,
                target,
                presentation_json: Some(presentation),
            } if call_id == WRITE_ID => {
                assert_eq!(name, "file_patch");
                assert_eq!(target.as_deref(), Some(WRITE_PATH));
                Some(presentation.clone())
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(presentations.len(), 1);
    let presentation: ToolPresentation = serde_json::from_str(&presentations[0]).unwrap();
    assert_eq!(presentation.arguments, write_arguments());
    let parent_rows = bounded(conversations::load_chat(database, parent.chat_id))
        .await
        .unwrap();
    let delegation = parent_rows
        .iter()
        .find(|row| row.role == "tool" && row.tool_name.as_deref() == Some("subagent_start"))
        .unwrap();
    assert_eq!(
        delegation.tool_success, None,
        "a child with a refused receipt has an unconfirmed result"
    );
    assert!(
        delegation
            .content
            .contains(&format!("Couldn't confirm worker {child_id} finished")),
        "the real parent's result must identify the unconfirmed child"
    );
    assert!(
        parent_rows
            .iter()
            .all(|row| !row.content.contains(THINKING) && !row.content.contains(OUTPUT)),
        "child reasoning and write content are not projected into the parent's transcript"
    );
    let before = canonical(database, child_id, child.chat_id).await;
    let budget = bounded(repository::submissions::fixture::execution_facts(
        database, PARENT,
    ))
    .await;
    assert_eq!(
        (
            budget.model_used,
            budget.tool_used,
            budget.model_limit,
            budget.tool_limit
        ),
        (3, 3, 3, 8)
    );
    let routing = routing_receipts(database, budget.deadline).await;
    let routing_counts = bounded(
        crate::storage::db::queries::providers::pools::tests::consumer_reservation_counts(database),
    )
    .await;
    if cancel {
        assert!(
            bounded(cancellation::request_cancellation(database, child_id))
                .await
                .unwrap()
        );
    }
    let retryable = canonical(database, child_id, child.chat_id).await;
    for _ in 0..2 {
        let error = bounded(ensure_run_started(&context, child_id)).await
            .expect_err("unresolved tool evidence must fail BEFORE the parent-loss/cancellation terminal shortcut");
        assert!(format!("{error:#}").contains(conversations::tool_receipt_fault::MESSAGE));
        assert_eq!(
            bounded(lifecycle::status(database, child_id))
                .await
                .unwrap(),
            Some(if cancel {
                RunLifecycleState::Cancelling
            } else {
                RunLifecycleState::Running
            })
        );
        assert_eq!(
            canonical(database, child_id, child.chat_id).await,
            retryable,
            "failed projection must leave received evidence and terminal settlement retryable"
        );
        assert!(
            !run_has_external_owner(&fixture.root, child_id).unwrap(),
            "failed recovery releases its own claim"
        );
        assert_eq!(
            bounded(repository::submissions::fixture::execution_facts(
                database, PARENT
            ))
            .await,
            budget
        );
        assert_eq!(routing_receipts(database, budget.deadline).await, routing);
        assert_eq!(peer.posts.load(Ordering::SeqCst), 3);
    }
    bounded(conversations::tool_receipt_fault::clear(database))
        .await
        .unwrap();
    bounded(ensure_run_started(&context, child_id))
        .await
        .unwrap();
    let expected = if cancel {
        RunLifecycleState::Cancelled
    } else {
        RunLifecycleState::Interrupted
    };
    assert_eq!(
        bounded(lifecycle::status(database, child_id))
            .await
            .unwrap(),
        Some(expected)
    );
    let recovered_events = bounded(events::events_after(database, child_id, 0))
        .await
        .unwrap();
    assert_eq!(
        &recovered_events[..pending.len()],
        pending.as_slice(),
        "original native evidence bytes were not rewritten"
    );
    let results = recovered_events
        .iter()
        .filter_map(|(sequence, event)| match event {
            AgentEvent::ToolResult {
                call_id,
                name,
                target,
                output,
                ok,
                outcome,
                presentation_json,
                ..
            } if call_id == WRITE_ID => Some((
                *sequence,
                name,
                target,
                output,
                *ok,
                *outcome,
                presentation_json,
            )),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        results.len(),
        1,
        "one canonical result closes the native call for feed replay"
    );
    let (sequence, name, target, output, ok, outcome, recovered_presentation) = results[0];
    assert_eq!(name, "file_patch");
    assert_eq!(target.as_deref(), Some(WRITE_PATH));
    assert!(!ok);
    assert_eq!(
        outcome,
        Some(ToolOutcome::Unknown),
        "missing receipt is not goal success or confirmed rollback"
    );
    assert_eq!(
        recovered_presentation.as_deref(),
        Some(presentations[0].as_str())
    );
    assert!(output.contains(if cancel { "Cancelled" } else { "Interrupted" }));
    assert_eq!(
        recovered_events
            .iter()
            .filter(|(_, event)| matches!(event, AgentEvent::Done))
            .count(),
        1
    );
    assert_eq!(
        recovered_events
            .iter()
            .filter(|(_, event)| matches!(event, AgentEvent::RunCancelled { .. }))
            .count(),
        usize::from(cancel)
    );
    assert_eq!(
        recovered_events
            .iter()
            .filter(|(_, event)| matches!(event, AgentEvent::RunInterrupted { .. }))
            .count(),
        usize::from(!cancel)
    );
    assert!(!recovered_events.iter().any(|(_, event)| matches!(
        event,
        AgentEvent::RunCompleted | AgentEvent::RunFailed { .. }
    )));
    assert!(
        recovered_events
            .iter()
            .filter(|(_, event)| terminal_event(event))
            .all(|(terminal_sequence, _)| *terminal_sequence > sequence),
        "receipt/result must precede terminal replay"
    );
    let rows = bounded(conversations::load_chat(database, child.chat_id))
        .await
        .unwrap();
    assert_eq!(&rows[..read_rows.len()], read_rows.as_slice());
    let receipts = rows
        .iter()
        .filter(|row| row.role == "tool" && row.tool_name.as_deref() == Some("file_patch"))
        .collect::<Vec<_>>();
    assert_eq!(receipts.len(), 1);
    let receipt = receipts[0];
    assert_eq!(
        receipt.tool_success, None,
        "unfinished evidence remains explicitly unknown"
    );
    assert_eq!(receipt.content, *output);
    assert_eq!(receipt.tool_presentation_json, *recovered_presentation);
    let replay: ChatMessage =
        serde_json::from_str(receipt.provider_payload_json.as_deref().unwrap()).unwrap();
    assert_eq!(replay.role, ChatRole::Tool);
    assert_eq!(replay.tool_call_id.as_deref(), Some(WRITE_ID));
    assert_eq!(replay.tool_name.as_deref(), Some("file_patch"));
    assert_eq!(replay.content, *output);
    assert_eq!(
        rows.iter()
            .filter(|row| row.role == "thinking")
            .map(|row| row.content.as_str())
            .collect::<Vec<_>>(),
        [THINKING]
    );
    assert_eq!(
        recovered_events
            .iter()
            .filter_map(|(_, event)| match event {
                AgentEvent::ThinkingDelta { text } => Some(text.as_str()),
                _ => None,
            })
            .collect::<String>()
            .as_bytes(),
        THINKING.as_bytes()
    );
    let settled = canonical(database, child_id, child.chat_id).await;
    assert_ne!(settled, before);
    for _ in 0..2 {
        bounded(ensure_run_started(&context, child_id))
            .await
            .unwrap();
        assert_eq!(
            canonical(database, child_id, child.chat_id).await,
            settled,
            "repeated coordinator recovery must not duplicate or rewrite evidence"
        );
        assert_eq!(
            bounded(repository::submissions::fixture::execution_facts(
                database, PARENT
            ))
            .await,
            budget,
            "no model/tool resend, refund, new debit, deadline or snapshot replacement"
        );
        assert_eq!(routing_receipts(database, budget.deadline).await, routing);
        assert_eq!(
            bounded(
                crate::storage::db::queries::providers::pools::tests::consumer_reservation_counts(
                    database
                )
            )
            .await,
            routing_counts
        );
        assert_eq!(
            bounded(repository::agent_run_execution(database, PARENT))
                .await
                .unwrap()
                .unwrap()
                .1,
            parent_raw
        );
        assert_eq!(
            bounded(repository::agent_run_execution(database, child_id))
                .await
                .unwrap()
                .unwrap()
                .1,
            child_raw
        );
        assert_eq!(
            bounded(conversations::load_chat(database, parent.chat_id))
                .await
                .unwrap(),
            parent_rows
        );
        assert_eq!(
            bounded(crate::configuration::service::load(
                database,
                caller.principal()
            ))
            .await
            .unwrap(),
            saved
        );
        assert_eq!(
            std::fs::read(project.join(READ_PATH)).unwrap(),
            INPUT.as_bytes()
        );
        assert_eq!(
            std::fs::read(project.join(WRITE_PATH)).unwrap(),
            OUTPUT.as_bytes()
        );
        assert_eq!(peer.posts.load(Ordering::SeqCst), 3);
    }
}

async fn recover_after_parent_retirement(cancel: bool) {
    let fixture = bounded(test_support::Fixture::sqlite()).await;
    bounded(test_support::seed_user(&fixture.database, "owner")).await;
    let (resources, caller) = bounded(accepted_fixture::resources(&fixture)).await;
    let _stop = StopOnDrop(Arc::clone(&resources.handles.lifecycle));
    let (peer, origin) = ScriptedProvider::start().await;
    let result = AssertUnwindSafe(recover_after_parent_retirement_inner(
        &fixture, &resources, &caller, &peer, &origin, cancel,
    ))
    .catch_unwind()
    .await;
    // Join even after assertion failure; abort alone does not retire owners.
    peer.read_release.send_replace(true);
    peer.write_release.send_replace(true);
    let shutdown = tokio::time::timeout(WAIT, resources.shutdown_owned_work(WAIT)).await;
    peer.close().await;
    assert!(shutdown
        .expect("Original native-child cleanup exceeded 10 seconds.")
        .clean());
    if let Err(panic) = result {
        std::panic::resume_unwind(panic);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ownerless_native_child_recovers_tool_evidence_before_parent_loss_terminalization() {
    recover_after_parent_retirement(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ownerless_native_child_cancellation_outranks_parent_loss_without_replaying_effects() {
    recover_after_parent_retirement(true).await;
}
