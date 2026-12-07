//! Regression for the spawned native root Err path: a failed tool cleanup must
//! leave the run nonterminal so recovery retries it, then close the call once.
use super::http_fixture::{request as http_request, tool as tool_stream};
use super::*;
use crate::conversations::StoredMessage;
use crate::runs::{admission::original_authority::tests as original, lifecycle, service};
use crate::storage::db::queries::{conversations, conversations::tool_receipt_fault, runs as repo};
use futures_util::FutureExt;
use kanto_contracts::providers::usage::reporting::{AttemptView, Granularity, UsageQuery};
use serde_json::{json, Value};
use std::cell::Cell;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::sync::{oneshot, watch, Notify};

const WAIT: Duration = Duration::from_secs(10);
// Fresh schema and password hashing compete with parallel builder fixtures.
// Keep the protocol waits short; give setup a separate budget.
const SETUP_WAIT: Duration = Duration::from_secs(60);
// The scenario includes account/project admission, two peer requests, and
// several serial owner retirements. Keep the shorter individual waits; the
// outer watchdog is only for hangs between those checkpoints.
const SCENARIO_WAIT: Duration = Duration::from_secs(90);
const CLEANUP_ROOT_RUN: &str = "cleanup-root-native-error";
const ACCOUNT: &str = "cleanup-script-account";
const READ_CALL: &str = "cleanup-read";
const WRITE_CALL: &str = "cleanup-write";
// file_read deliberately rejects NUL. Read a valid text page first; the real
// write then publishes all edge bytes, including NUL, without claiming a text
// page can read binary content.
const INPUT: &str = "input 雪 e\u{301}\r\n\r末尾▎\n";
const READ_OUTPUT: &str = "Read file, lines 1-2. EOF.\n1: input 雪 e\u{301}\r\n2: \r末尾▎\n";
const WRITTEN: &str = "  written 雪 e\u{301} 👩‍💻\n\t末尾▎\n";
const READ_THINKING: &str = "  read reasoning 雪 e\u{301}\r\n\r▎\0\n";
const WRITE_THINKING: &str = "  write reasoning 👩‍💻 e\u{301}\r\n\r雪▎\0\n";
const READ_TEXT: &str = "  inspecting 雪 e\u{301}\r\n\r▎\0\n";
const WRITE_TEXT: &str = "  publishing 👩‍💻 e\u{301}\r\n\r▎\0\n";

/// One disposable installation and its genuinely issued original caller.
/// No private authority, stored snapshot or physical RunOwner is fabricated.
pub(super) struct NativeFixture {
    pub(super) resources: crate::resources::RuntimeResources,
    pub(super) caller: crate::identity::caller::AuthenticatedCaller,
}

impl NativeFixture {
    pub(super) async fn at(root: &Path) -> Self {
        let store = crate::storage::installed::DurableStore::connect_at(
            &format!("sqlite://{}", root.join("fixture.sqlite3").display()),
            root,
        )
        .await
        .unwrap();
        let password = store
            .identity()
            .hash_password("disposable native cleanup password")
            .await
            .unwrap();
        store
            .identity()
            .create_initial_admin("owner", "Owner", &password, 1)
            .await
            .unwrap();
        let resources =
            crate::resources::RuntimeResources::from_store(store.clone(), root).unwrap();
        let session = store
            .identity()
            .issue_session("owner", crate::storage::unix_timestamp().unwrap() as i64)
            .await
            .unwrap();
        let caller = crate::identity::caller::AuthenticatedCaller::from_session(
            resources.clone(),
            session.token,
        )
        .await
        .unwrap();
        // These fixtures drive direct tool calls; the default codemode is Only. Pin Off
        // in its own save, so the budget change below is the only one compared.
        let mut pinned = crate::configuration::service::load(&store.database, caller.principal())
            .await
            .unwrap();
        pinned.preferences.model_rules.all.codemode =
            Some(kanto_contracts::configuration::Codemode::Off);
        crate::configuration::service::save_verified(&resources, &caller, pinned)
            .await
            .unwrap();
        // Match the existing original-authority fixture, not expanded model,
        // elapsed, stack or transport limits. The second tool is consented below.
        let before = crate::configuration::service::load(&store.database, caller.principal())
            .await
            .unwrap();
        let mut value = before.clone();
        value.preferences.chat_budget = Some(kanto_contracts::configuration::OrdinaryChatBudget {
            model_attempts: 2,
            tool_calls: 1,
            elapsed_seconds: 60,
        });
        let mut retained = crate::configuration::service::save_verified(&resources, &caller, value)
            .await
            .unwrap();
        retained.revision = before.revision;
        retained.preferences.chat_budget = before.preferences.chat_budget.clone();
        assert_eq!(
            retained, before,
            "Fixture limits must not alter unrelated settings or opt in to memory."
        );
        Self { resources, caller }
    }

    pub(super) fn context(&self) -> RunContext<'_> {
        self.resources
            .run_context()
            .with_authenticated_admission(self.caller.clone())
    }
}

impl Drop for NativeFixture {
    fn drop(&mut self) {
        self.resources.handles.lifecycle.request_stop();
    }
}

/// Never remove fixture data before peer/runtime join is confirmed. Unconfirmed
/// shutdown retains this disposable root for diagnosis instead of racing IO.
struct FixtureRoot {
    path: PathBuf,
    remove_on_drop: bool,
}
impl Drop for FixtureRoot {
    fn drop(&mut self) {
        if self.remove_on_drop {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
}

/// Only a loopback HTTP peer, never a replacement provider/loop/effect owner.
/// Drop releases a held response and stops intake. The test catches assertion
/// unwinds and explicitly joins the peer and runtime before resuming them.
struct ScriptedProvider {
    origin: String,
    calls: Arc<AtomicUsize>,
    write_request: Option<oneshot::Receiver<Value>>,
    release_write: Arc<Notify>,
    stop: watch::Sender<bool>,
    peer: Option<tokio::task::JoinHandle<anyhow::Result<()>>>,
}

impl ScriptedProvider {
    async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let calls = Arc::new(AtomicUsize::new(0));
        let counted = calls.clone();
        let release_write = Arc::new(Notify::new());
        let release = release_write.clone();
        let (arrived, write_request) = oneshot::channel();
        let (stop, mut stopped) = watch::channel(false);
        let peer = tokio::spawn(async move {
            let serve = async move {
                let mut arrived = Some(arrived);
                loop {
                    let (mut socket, _) = tokio::time::timeout(WAIT, listener.accept()).await??;
                    let (headers, request) =
                        tokio::time::timeout(WAIT, http_request(&mut socket)).await??;
                    let (kind, body) = if headers.starts_with("GET /models ") {
                        (
                            "application/json",
                            json!({"data":[{
                                "id":"original-model", "limit":{"context":100000,"output":1000},
                                "modalities":{"input":["text"],"output":["text"]},
                                "tool_call":true, "reasoning":false
                            }]})
                            .to_string(),
                        )
                    } else if is_title_body(&request) {
                        ("text/event-stream", title_stream())
                    } else {
                        anyhow::ensure!(
                            headers.starts_with("POST /chat/completions "),
                            "Unexpected fixture endpoint."
                        );
                        let request: Value = serde_json::from_slice(&request)?;
                        anyhow::ensure!(request["model"] == "original-model" && request["stream"] == true,
                            "The actual native provider request must retain its selected streamed model.");
                        let tools = request["tools"]
                            .as_array()
                            .ok_or_else(|| anyhow::anyhow!("Native declarations missing."))?;
                        for name in ["file_read", "file_patch"] {
                            anyhow::ensure!(
                                tools.iter().any(|tool| tool["function"]["name"] == name),
                                "Native builtin declaration missing."
                            );
                        }
                        let turn = counted.fetch_add(1, Ordering::SeqCst) + 1;
                        let body = match turn {
                            1 => tool_stream(
                                READ_CALL,
                                "file_read",
                                json!({"path":"input.txt"}),
                                READ_THINKING,
                                READ_TEXT,
                            ),
                            2 => {
                                arrived
                                    .take()
                                    .ok_or_else(|| {
                                        anyhow::anyhow!("Second request already observed.")
                                    })?
                                    .send(request)
                                    .map_err(|_| {
                                        anyhow::anyhow!(
                                            "Fixture observer left before the write request."
                                        )
                                    })?;
                                tokio::time::timeout(WAIT, release.notified()).await?;
                                tool_stream(
                                    WRITE_CALL,
                                    "file_patch",
                                    write_arguments(),
                                    WRITE_THINKING,
                                    WRITE_TEXT,
                                )
                            }
                            _ => anyhow::bail!(
                                "Recovery resent inference; no third scripted response exists."
                            ),
                        };
                        ("text/event-stream", body)
                    };
                    tokio::time::timeout(
                        WAIT,
                        super::http_fixture::response(&mut socket, "200 OK", kind, "", &body),
                    )
                    .await??;
                }
            };
            tokio::select! {
                biased;
                result = serve => result,
                _ = stopped.changed() => Ok(()),
            }
        });
        Self {
            origin,
            calls,
            write_request: Some(write_request),
            release_write,
            stop,
            peer: Some(peer),
        }
    }

    async fn close(&mut self) -> anyhow::Result<()> {
        self.release_write.notify_one();
        let _ = self.stop.send(true);
        if let Some(mut peer) = self.peer.take() {
            match tokio::time::timeout(WAIT, &mut peer).await {
                Ok(result) => result??,
                Err(error) => {
                    peer.abort();
                    match tokio::time::timeout(WAIT, peer).await? {
                        Ok(result) => result?,
                        Err(join) if join.is_cancelled() => {}
                        Err(join) => return Err(join.into()),
                    }
                    return Err(error.into());
                }
            }
        }
        Ok(())
    }
}

impl Drop for ScriptedProvider {
    fn drop(&mut self) {
        self.release_write.notify_one();
        let _ = self.stop.send(true);
        if let Some(peer) = &self.peer {
            peer.abort();
        }
    }
}

fn write_arguments() -> Value {
    let lines: String = WRITTEN.lines().map(|line| format!("+{line}\n")).collect();
    json!({"patch": format!("*** Begin Patch\n*** Add File: output.txt\n{lines}*** End Patch")})
}

async fn events(database: &Database, run: &str) -> Vec<AgentEvent> {
    crate::runs::events::events_after(database, run, 0)
        .await
        .unwrap()
        .into_iter()
        .map(|(_, event)| event)
        .collect()
}

fn terminal(event: &AgentEvent) -> bool {
    matches!(
        event,
        AgentEvent::RunCompleted
            | AgentEvent::RunFailed { .. }
            | AgentEvent::RunCancelled { .. }
            | AgentEvent::RunInterrupted { .. }
            | AgentEvent::Done
    )
}

async fn wait_retired(f: &NativeFixture, run: &str) {
    tokio::time::timeout(WAIT, async {
        loop {
            let registered = f.resources.handles.running_runs.lock().unwrap().contains(run);
            if !registered && f.resources.handles.lifecycle.outstanding() == 0
                && !run_has_external_owner(&f.resources.data_dir, run).unwrap()
                && !f.resources.data_dir.join("run-owners").join(format!("{run}.lock")).exists()
            { break; }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await.expect("The original execution, provider/effect tasks and physical run owner must retire before recovery.");
}

#[cfg(unix)]
fn file_identity(path: &Path) -> (u64, u64, u64, i64, i64) {
    use std::os::unix::fs::MetadataExt;
    let metadata = std::fs::metadata(path).unwrap();
    (
        metadata.dev(),
        metadata.ino(),
        metadata.len(),
        metadata.mtime(),
        metadata.mtime_nsec(),
    )
}

/// Reuse the canonical usage rows and storage-owned per-reservation read seam.
/// Both reservation identities/settlements survive, not just an aggregate count.
async fn reservations(database: &Database) -> Vec<(AttemptView, (i64, String))> {
    let query = UsageQuery {
        from: 0,
        until: i64::MAX,
        granularity: Granularity::Hour,
        utc_offset_minutes: 0,
        provider_id: Some("custom".into()),
        account_id: Some(ACCOUNT.into()),
        model_id: Some("original-model".into()),
        pool_id: None,
        alias_id: None,
        project_id: None,
        agent_id: None,
        operation: None,
        origin: None,
        outcome: None,
        search: String::new(),
        cursor: None,
        page_size: 10,
    };
    let (rows, truncated) = crate::storage::db::queries::providers::usage_reporting::report_rows(
        database, "owner", &query,
    )
    .await
    .unwrap();
    assert!(!truncated);
    let mut retained = Vec::new();
    for row in rows {
        let reservation =
            crate::storage::db::queries::providers::pools::tests::consumer_reservation_settlement(
                database,
                &row.attempt_id,
            )
            .await;
        retained.push((row, reservation));
    }
    retained
}

fn assert_received_evidence(log: &[AgentEvent], transcript: &[StoredMessage]) {
    assert_eq!(
        log.iter()
            .filter(|event| matches!(
                event,
                AgentEvent::RunStarted {
                    parent_run_id: None,
                    depth: 0
                }
            ))
            .count(),
        1
    );
    let selected = log
        .iter()
        .filter_map(|event| match event {
            AgentEvent::RuntimeSelected {
                provider_id,
                model_id,
            } => Some((provider_id.as_str(), model_id.as_str())),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(selected.len(), 2);
    assert!(selected
        .iter()
        .all(|selection| *selection == ("custom", "original-model")));
    for (call, name, arguments, presented) in [
        (
            READ_CALL,
            "file_read",
            json!({"path":"input.txt"}),
            json!({"path":"input.txt"}),
        ),
        (
            WRITE_CALL,
            "file_patch",
            write_arguments(),
            write_arguments(),
        ),
    ] {
        let deltas = log
            .iter()
            .filter_map(|event| match event {
                AgentEvent::ToolArgumentsDelta { call_id, delta } if call_id == call => {
                    Some(delta.as_str())
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            deltas.len(),
            1,
            "A secret-bearing run only publishes complete, redacted arguments."
        );
        assert_eq!(deltas.concat().as_bytes(), arguments.to_string().as_bytes());
        let starts = log
            .iter()
            .filter_map(|event| match event {
                AgentEvent::ToolStarted {
                    call_id,
                    name: started_name,
                    presentation_json: Some(presentation),
                    ..
                } if call_id == call && started_name == name => Some(presentation),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            starts.len(),
            1,
            "The actual dispatch must present its arguments exactly once."
        );
        let presentation: kanto_contracts::tools::ToolPresentation =
            serde_json::from_str(starts[0]).unwrap();
        assert_eq!(presentation.arguments, presented);
    }
    assert_eq!(log.iter().filter(|event| matches!(event,
        AgentEvent::ToolResult { call_id, name, output, ok: true, outcome: Some(kanto_contracts::runs::ToolOutcome::Success), .. }
            if call_id == READ_CALL && name == "file_read" && output == READ_OUTPUT)).count(), 1);
    assert_eq!(
        transcript
            .iter()
            .filter(|message| message.role == "thinking")
            .map(|message| message.content.as_str())
            .collect::<Vec<_>>(),
        vec![READ_THINKING, WRITE_THINKING]
    );
    for text in [READ_TEXT, WRITE_TEXT] {
        assert_eq!(
            transcript
                .iter()
                .filter(|message| message.role == "assistant"
                    && message.content.as_bytes() == text.as_bytes())
                .count(),
            1
        );
    }
    assert_eq!(
        transcript
            .iter()
            .filter(|message| message.role == "tool"
                && message.tool_name.as_deref() == Some("file_read")
                && message.tool_success == Some(true)
                && message.content.as_bytes() == READ_OUTPUT.as_bytes())
            .count(),
        1
    );
}

#[cfg(unix)]
async fn spawned_root_failure_scenario(
    f: &NativeFixture,
    provider: &mut ScriptedProvider,
    stage: &Cell<&'static str>,
) {
    let database = &f.resources.store.database;
    // Compose the scripted account BEFORE preparation; never rewrite an
    // accepted credential/catalog/model or shortcut the native provider path.
    crate::providers::accounts::service::connect_account(database, &f.resources.credentials, "owner",
        &kanto_contracts::providers::accounts::ConnectProviderAccountRequest { region: String::new(),
        method: String::new(),
            operation_id: "cleanup-connect".into(), expected_revision: None,
            id: ACCOUNT.into(), provider_id: "custom".into(), label: "Disposable native cleanup peer".into(),
            credential: json!({"api_key":"fixture-only", "models_url":format!("{}/models", provider.origin),
                "inference_url":format!("{}/chat/completions", provider.origin), "protocol":"openai_compatible"}).to_string(),
        }, &f.caller).await.unwrap();
    let before = crate::configuration::service::load(database, f.caller.principal())
        .await
        .unwrap();
    let mut consent = before.clone();
    // This scenario explicitly consents to two builtin effects before admission:
    // read once, write once. Keep the existing two model attempts/60s deadline.
    consent.preferences.chat_budget.as_mut().unwrap().tool_calls = 2;
    let configuration =
        crate::configuration::service::save_verified(&f.resources, &f.caller, consent)
            .await
            .unwrap();
    let mut unrelated = configuration.clone();
    unrelated.revision = before.revision;
    unrelated.preferences.chat_budget = before.preferences.chat_budget.clone();
    assert_eq!(
        unrelated, before,
        "Only the explicitly consented second tool slot may change."
    );
    let memory = crate::storage::db::queries::settings_context_memory::settings(database, "owner")
        .await
        .unwrap();
    assert!(
        !memory.settings.layers.agent,
        "The fixture must not opt in to memory."
    );

    let project = f.resources.data_dir.join("cleanup-project");
    std::fs::create_dir(&project).unwrap();
    let input = project.join("input.txt");
    let output = project.join("output.txt");
    std::fs::write(&input, INPUT.as_bytes()).unwrap();
    let input_identity = file_identity(&input);
    let selected = crate::projects::selection::select(
        database,
        f.caller.principal(),
        kanto_contracts::projects::ProjectTarget::Directory(project.to_str().unwrap().into()),
        None,
    )
    .await
    .unwrap();
    let mut intent = original::intent();
    intent.preferred_account_id = Some(ACCOUNT.into());
    intent.project_directory_id = Some(selected.directory.as_ref().unwrap().id.clone());
    intent.prompt = format!("Read input.txt once, then create output.txt once. I consent to these two project tool calls only. Exact output bytes:\n{WRITTEN}");
    let prompt = intent.prompt.clone();
    let context = f.context();
    let accepted = crate::configuration::chat_budget::queue_saved_chat_fixture(
        &context,
        intent,
        CLEANUP_ROOT_RUN,
    )
    .await
    .unwrap();
    let run = &accepted.run_id;
    assert!(accepted.chat_id > 0);
    service::require_current_authority(database, run)
        .await
        .unwrap();
    let admitted = repo::fixture::execution_facts(database, run).await;
    let frozen = AdmittedRunRequest::decode_stored_snapshot(&admitted.snapshot).unwrap();
    assert_eq!(frozen.preferred_account_id(), Some(ACCOUNT));
    assert_eq!(frozen.preferred_provider_id(), Some("custom"));
    assert_eq!(frozen.preferred_model_id(), Some("original-model"));
    assert_eq!(frozen.configuration.as_deref(), Some(&configuration));
    assert_eq!(frozen.memory_settings.as_ref(), Some(&memory));
    assert!(frozen.catalog_revision.is_some());
    assert!(frozen.thinking_variant.is_none() && frozen.speed_variant.is_none());
    assert_eq!(
        (
            admitted.model_used,
            admitted.tool_used,
            admitted.model_limit,
            admitted.tool_limit
        ),
        (0, 0, 2, 2)
    );
    assert_eq!(frozen.prompt.as_bytes(), prompt.as_bytes());
    assert_eq!(
        frozen.project_directory_id(),
        Some(selected.directory.as_ref().unwrap().id.as_str())
    );
    assert!(
        frozen.selected_pool.is_none(),
        "An exact direct pin is not a fallback pool."
    );
    assert!(!output.exists());

    // This is the production entrypoint that spawns and owns the root, not
    // direct run(), synthetic running state, helper cleanup or MCP issuance.
    stage.set("starting the original run");
    ensure_run_started(&context, run).await.unwrap();
    stage.set("waiting for the second provider request");
    let request = tokio::time::timeout(WAIT, provider.write_request.take().unwrap())
        .await
        .unwrap()
        .unwrap();
    let messages = request["messages"].as_array().unwrap();
    let read_reply = messages
        .iter()
        .filter(|message| message["role"] == "tool" && message["tool_call_id"] == READ_CALL)
        .collect::<Vec<_>>();
    assert_eq!(read_reply.len(), 1);
    assert_eq!(
        read_reply[0]["content"].as_str().unwrap().as_bytes(),
        READ_OUTPUT.as_bytes(),
        "The follow-up request must consume the real builtin read result."
    );
    assert_eq!(
        lifecycle::status(database, run).await.unwrap(),
        Some(RunLifecycleState::Running)
    );
    assert!(run_has_external_owner(&f.resources.data_dir, run).unwrap());
    assert!(f
        .resources
        .handles
        .running_runs
        .lock()
        .unwrap()
        .contains(run));
    assert!(!output.exists());
    stage.set("installing the tool receipt fault");
    tool_receipt_fault::install(database, accepted.chat_id)
        .await
        .unwrap();
    provider.release_write.notify_one();
    stage.set("waiting for the original failed execution to retire");
    wait_retired(f, run).await;

    stage.set("checking the retained tool evidence");
    // Physical writes and canonical start evidence survive a refused result.
    assert_eq!(std::fs::read(&output).unwrap(), WRITTEN.as_bytes());
    assert_eq!(std::fs::read(&input).unwrap(), INPUT.as_bytes());
    assert_eq!(file_identity(&input), input_identity);
    let output_identity = file_identity(&output);
    let log = events(database, run).await;
    let transcript = conversations::load_chat(database, accepted.chat_id)
        .await
        .unwrap();
    assert_received_evidence(&log, &transcript);
    assert!(
        !log.iter().any(
            |event| matches!(event, AgentEvent::ToolResult { call_id, .. } if call_id == WRITE_CALL)
        ),
        "The refused write receipt is not a fabricated canonical result."
    );
    assert!(!transcript.iter().any(
        |message| message.role == "tool" && message.tool_name.as_deref() == Some("file_patch")
    ));
    assert_eq!(provider.calls.load(Ordering::SeqCst), 2);
    let spent = repo::fixture::execution_facts(database, run).await;
    assert_eq!(spent.snapshot, admitted.snapshot);
    assert_eq!(
        (
            spent.model_used,
            spent.tool_used,
            spent.model_limit,
            spent.tool_limit,
            spent.deadline
        ),
        (
            2,
            2,
            admitted.model_limit,
            admitted.tool_limit,
            admitted.deadline
        )
    );
    let reserved = reservations(database).await;
    assert_eq!(reserved.len(), 2);
    assert!(reserved
        .iter()
        .all(
            |(attempt, (tokens, state))| attempt.run_id.as_deref() == Some(run.as_str())
                && attempt.route.account_id == ACCOUNT
                && attempt.route.requested_tier.is_none()
                && *tokens > 0
                && state == "completed"
        ));
    let reservation_counts =
        crate::storage::db::queries::providers::pools::tests::consumer_reservation_counts(database)
            .await;
    assert_eq!(reservation_counts, (2, 2));

    // Failed tool cleanup leaves the root nonterminal so recovery can retain
    // the pending evidence. Terminal writes themselves are not being refused.
    assert_eq!(lifecycle::status(database, run).await.unwrap(), Some(RunLifecycleState::Running),
        "A spawned native Err must leave failed cleanup retryable after physical retirement; canonical events: {log:?}");
    assert!(
        !log.iter().any(terminal),
        "No terminal/Done may hide the pending tool evidence."
    );
    assert_eq!(
        crate::runs::service::latest_active(database, accepted.chat_id)
            .await
            .unwrap()
            .unwrap()
            .run_id,
        *run
    );
    let pending_events = repo::agent_events_after(database, run, 0).await.unwrap();
    let pending_messages = transcript;

    // Legitimate recovery after ORIGINAL physical/task retirement must attempt
    // the same evidence write, fail honestly and leave the entire prefix intact.
    stage.set("retrying cleanup with the fault active");
    let error = ensure_run_started(&context, run).await.expect_err(
        "Active tool receipt fault must reject recovery, not manufacture terminal success.",
    );
    assert!(
        format!("{error:#}").contains(tool_receipt_fault::MESSAGE),
        "Unexpected recovery failure: {error:#}"
    );
    wait_retired(f, run).await;
    assert_eq!(repo::fixture::execution_facts(database, run).await, spent);
    assert_eq!(
        repo::agent_events_after(database, run, 0).await.unwrap(),
        pending_events
    );
    assert_eq!(
        conversations::load_chat(database, accepted.chat_id)
            .await
            .unwrap(),
        pending_messages
    );
    assert_eq!(reservations(database).await, reserved);
    assert_eq!(file_identity(&output), output_identity);
    assert_eq!(std::fs::read(&output).unwrap(), WRITTEN.as_bytes());

    // Clear ONLY the fault. Do not requeue, replace context, reauthenticate,
    // reserve/refund, cancel or claim a fresh fake execution owner in the test.
    stage.set("settling after clearing the fault");
    tool_receipt_fault::clear(database).await.unwrap();
    ensure_run_started(&context, run).await.unwrap();
    wait_retired(f, run).await;
    assert_eq!(
        lifecycle::status(database, run).await.unwrap(),
        Some(RunLifecycleState::Interrupted)
    );
    let settled_events = repo::agent_events_after(database, run, 0).await.unwrap();
    assert_eq!(
        &settled_events[..pending_events.len()],
        pending_events.as_slice()
    );
    let log = events(database, run).await;
    let interruptions = log
        .iter()
        .filter_map(|event| match event {
            AgentEvent::RunInterrupted { message } => Some(message.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(interruptions.len(), 1);
    assert_eq!(
        log.iter()
            .filter(|event| matches!(event, AgentEvent::Done))
            .count(),
        1
    );
    assert_eq!(log.iter().filter(|event| terminal(event)).count(), 2);
    let settled_messages = conversations::load_chat(database, accepted.chat_id)
        .await
        .unwrap();
    assert_eq!(
        &settled_messages[..pending_messages.len()],
        pending_messages.as_slice()
    );
    assert_received_evidence(&log, &settled_messages);
    let cleanup = settled_messages
        .iter()
        .filter(|message| {
            message.role == "tool" && message.tool_name.as_deref() == Some("file_patch")
        })
        .collect::<Vec<_>>();
    assert_eq!(
        cleanup.len(),
        1,
        "The interrupted write is closed exactly once."
    );
    assert_eq!(
        cleanup[0].tool_success, None,
        "An interrupted call's outcome is unknown, not failed."
    );
    assert_eq!(
        cleanup[0].content,
        format!("Interrupted: {}", interruptions[0])
    );
    let replay: kanto_contracts::providers::wire::ChatMessage =
        serde_json::from_str(cleanup[0].provider_payload_json.as_deref().unwrap()).unwrap();
    assert_eq!(replay.tool_call_id.as_deref(), Some(WRITE_CALL));
    assert_eq!(replay.content, cleanup[0].content);
    let presentation: kanto_contracts::tools::ToolPresentation =
        serde_json::from_str(cleanup[0].tool_presentation_json.as_deref().unwrap()).unwrap();
    assert_eq!(presentation.arguments, write_arguments());
    assert_eq!(log.iter().filter(|event| matches!(event,
        AgentEvent::ToolResult { call_id, ok: false, outcome: Some(kanto_contracts::runs::ToolOutcome::Unknown), .. }
            if call_id == WRITE_CALL)).count(), 1, "One canonical Unknown result closes the call for replay.");

    // Terminal recovery is idempotent: the closed call is not closed again and
    // its historical starts/arguments are never rewritten.
    stage.set("checking idempotent terminal recovery");
    ensure_run_started(&context, run).await.unwrap();
    wait_retired(f, run).await;
    assert_eq!(
        repo::agent_events_after(database, run, 0).await.unwrap(),
        settled_events
    );
    assert_eq!(
        conversations::load_chat(database, accepted.chat_id)
            .await
            .unwrap(),
        settled_messages
    );
    let mut after = repo::fixture::execution_facts(database, run).await;
    after.lifecycle = spent.lifecycle.clone(); // Compare everything except the legitimate terminal transition.
    assert_eq!(after, spent);
    assert_eq!(
        service::load_execution(database, run)
            .await
            .unwrap()
            .unwrap()
            .1,
        frozen
    );
    assert_eq!(reservations(database).await, reserved);
    assert_eq!(
        crate::storage::db::queries::providers::pools::tests::consumer_reservation_counts(database)
            .await,
        reservation_counts
    );
    assert_eq!(
        crate::configuration::service::load(database, f.caller.principal())
            .await
            .unwrap(),
        configuration
    );
    assert_eq!(
        crate::storage::db::queries::settings_context_memory::settings(database, "owner")
            .await
            .unwrap(),
        memory
    );
    assert_eq!(
        crate::projects::selection::for_chat(database, "owner", accepted.chat_id)
            .await
            .unwrap(),
        selected
    );
    assert_eq!(std::fs::read(&input).unwrap(), INPUT.as_bytes());
    assert_eq!(file_identity(&input), input_identity);
    assert_eq!(std::fs::read(&output).unwrap(), WRITTEN.as_bytes());
    assert_eq!(file_identity(&output), output_identity);
    assert_eq!(provider.calls.load(Ordering::SeqCst), 2);
}

#[cfg(unix)]
#[tokio::test]
async fn spawned_native_root_error_keeps_failed_tool_cleanup_retryable_until_original_owner_retires(
) {
    let mut root = FixtureRoot {
        path: std::env::temp_dir().join(format!("kanto-cleanup-root-{}", uuid::Uuid::new_v4())),
        remove_on_drop: true,
    };
    std::fs::create_dir(&root.path).unwrap();
    // Setup owns no background peers/tasks; bound it like the scenario waits.
    let f = tokio::time::timeout(SETUP_WAIT, Box::pin(NativeFixture::at(&root.path)))
        .await
        .unwrap();
    root.remove_on_drop = false;
    let mut provider = tokio::time::timeout(WAIT, ScriptedProvider::start())
        .await
        .unwrap();
    // Assertion failure must still release the held peer response and join
    // all original owners before fixture disposal.
    let stage = Cell::new("preparing and admitting the run");
    let result = AssertUnwindSafe(tokio::time::timeout(
        SCENARIO_WAIT,
        Box::pin(spawned_root_failure_scenario(&f, &mut provider, &stage)),
    ))
    .catch_unwind()
    .await;
    let calls = provider.calls.load(Ordering::SeqCst);
    let owned_work = f.resources.handles.lifecycle.outstanding();
    let registered = f
        .resources
        .handles
        .running_runs
        .lock()
        .unwrap()
        .contains(CLEANUP_ROOT_RUN);
    provider.release_write.notify_one();
    let peer = provider.close().await;
    let shutdown = tokio::time::timeout(
        WAIT,
        f.resources.shutdown_owned_work(Duration::from_secs(3)),
    )
    .await;
    root.remove_on_drop = peer.is_ok() && shutdown.as_ref().is_ok_and(|report| report.clean());
    drop(f);
    peer.expect("The owned scripted provider must join without hidden errors.");
    assert!(shutdown.expect("Original runtime shutdown/join exceeded its ten-second bound.").clean(),
        "Original execution, provider and physical effect owners must join cleanly, including after assertion failure.");
    match result {
        Err(panic) => std::panic::resume_unwind(panic),
        Ok(Ok(())) => {}
        Ok(Err(_)) => panic!(
            "Native cleanup exceeded {SCENARIO_WAIT:?} for {CLEANUP_ROOT_RUN} while {}; \
             provider calls={calls}, outstanding work={owned_work}, registered={registered}",
            stage.get(),
        ),
    }
}

/// The native loop settles a finished tool as ONE commit: transcript row,
/// provider replay and ToolResult event. With only the success event refused,
/// no result row may survive on its own, so recovery answers the call exactly
/// once, as Unknown, instead of leaving two answers for one tool call.
#[cfg(unix)]
async fn native_result_event_fault_scenario(f: &NativeFixture, provider: &mut ScriptedProvider) {
    let database = &f.resources.store.database;
    crate::providers::accounts::service::connect_account(database, &f.resources.credentials, "owner",
        &kanto_contracts::providers::accounts::ConnectProviderAccountRequest { region: String::new(),
        method: String::new(),
            operation_id: "event-fault-connect".into(), expected_revision: None,
            id: ACCOUNT.into(), provider_id: "custom".into(), label: "Disposable native event-fault peer".into(),
            credential: json!({"api_key":"fixture-only", "models_url":format!("{}/models", provider.origin),
                "inference_url":format!("{}/chat/completions", provider.origin), "protocol":"openai_compatible"}).to_string(),
        }, &f.caller).await.unwrap();
    let mut consent = crate::configuration::service::load(database, f.caller.principal())
        .await
        .unwrap();
    consent.preferences.chat_budget.as_mut().unwrap().tool_calls = 2;
    crate::configuration::service::save_verified(&f.resources, &f.caller, consent)
        .await
        .unwrap();
    let project = f.resources.data_dir.join("event-fault-project");
    std::fs::create_dir(&project).unwrap();
    std::fs::write(project.join("input.txt"), INPUT.as_bytes()).unwrap();
    let selected = crate::projects::selection::select(
        database,
        f.caller.principal(),
        kanto_contracts::projects::ProjectTarget::Directory(project.to_str().unwrap().into()),
        None,
    )
    .await
    .unwrap();
    let mut intent = original::intent();
    intent.preferred_account_id = Some(ACCOUNT.into());
    intent.project_directory_id = Some(selected.directory.as_ref().unwrap().id.clone());
    intent.prompt = "Read input.txt once. I consent to this project tool call only.".into();
    let context = f.context();
    let accepted = crate::configuration::chat_budget::queue_saved_chat_fixture(
        &context,
        intent,
        "event-fault-root",
    )
    .await
    .unwrap();
    let run = &accepted.run_id;
    // Refuse only the native success result event. Recovery's Unknown closure,
    // lifecycle events and every other write stay available.
    crate::storage::db::test_support::execute(
        database,
        "create trigger fixture_reject_native_result before insert on agent_run_events when json_extract(new.event_json,'$.type')='tool_result' and json_extract(new.event_json,'$.outcome')='success' begin select raise(abort,'fixture native result event fault'); end",
    )
    .await
    .unwrap();
    ensure_run_started(&context, run).await.unwrap();
    wait_retired(f, run).await;
    assert_eq!(
        provider.calls.load(Ordering::SeqCst),
        1,
        "the refused result ends the run before a second model turn"
    );
    assert_eq!(
        lifecycle::status(database, run).await.unwrap(),
        Some(RunLifecycleState::Failed)
    );
    let transcript = conversations::load_chat(database, accepted.chat_id)
        .await
        .unwrap();
    let results = transcript
        .iter()
        .filter(|message| {
            message.role == "tool" && message.tool_name.as_deref() == Some("file_read")
        })
        .collect::<Vec<_>>();
    assert_eq!(
        results.len(),
        1,
        "one tool call is answered once: {results:?}"
    );
    assert!(
        results[0].content.starts_with("Interrupted:"),
        "only recovery's closure may remain, never the refused result: {}",
        results[0].content
    );
    assert_eq!(
        results[0].tool_success, None,
        "an interrupted call's outcome is unknown, not failed"
    );
    let log = events(database, run).await;
    assert_eq!(log.iter().filter(|event| matches!(event,
        AgentEvent::ToolResult { call_id, outcome: Some(kanto_contracts::runs::ToolOutcome::Unknown), .. }
            if call_id == READ_CALL)).count(), 1, "One canonical Unknown result closes the call.");
    assert!(!log.iter().any(|event| matches!(
        event,
        AgentEvent::ToolResult {
            outcome: Some(kanto_contracts::runs::ToolOutcome::Success),
            ..
        }
    )));
}

#[cfg(unix)]
#[tokio::test]
async fn a_refused_native_result_event_leaves_no_result_row_for_recovery_to_double() {
    let mut root = FixtureRoot {
        path: std::env::temp_dir().join(format!("kanto-event-fault-{}", uuid::Uuid::new_v4())),
        remove_on_drop: true,
    };
    std::fs::create_dir(&root.path).unwrap();
    let f = tokio::time::timeout(SETUP_WAIT, NativeFixture::at(&root.path))
        .await
        .unwrap();
    root.remove_on_drop = false;
    let mut provider = tokio::time::timeout(WAIT, ScriptedProvider::start())
        .await
        .unwrap();
    let result = AssertUnwindSafe(tokio::time::timeout(
        WAIT,
        native_result_event_fault_scenario(&f, &mut provider),
    ))
    .catch_unwind()
    .await;
    provider.release_write.notify_one();
    let peer = provider.close().await;
    let shutdown = tokio::time::timeout(
        WAIT,
        f.resources.shutdown_owned_work(Duration::from_secs(3)),
    )
    .await;
    root.remove_on_drop = peer.is_ok() && shutdown.as_ref().is_ok_and(|report| report.clean());
    drop(f);
    peer.expect("The owned scripted provider must join without hidden errors.");
    assert!(
        shutdown
            .expect("Original runtime shutdown/join exceeded its ten-second bound.")
            .clean(),
        "Original execution, provider and physical effect owners must join cleanly."
    );
    match result {
        Err(panic) => std::panic::resume_unwind(panic),
        Ok(result) => result.expect("Native event-fault scenario exceeded its ten-second bound."),
    }
}

/// The app's own chat-title request, which is plain text and not a scripted turn.
fn is_title_body(body: &[u8]) -> bool {
    serde_json::from_slice::<Value>(body).is_ok_and(|request| {
        request["messages"]
            .as_array()
            .and_then(|messages| messages.iter().rev().find(|m| m["role"] == "user"))
            .and_then(|m| m["content"].as_str())
            .is_some_and(|content| content.starts_with("Write a title"))
    })
}

/// A plain-text answer to the title request.
fn title_stream() -> String {
    let answer =
        json!({"choices":[{"index":0,"delta":{"content":"Fixture chat."},"finish_reason":null}]});
    let finish = json!({"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]});
    format!("data: {answer}\n\ndata: {finish}\n\ndata: [DONE]\n\n")
}
