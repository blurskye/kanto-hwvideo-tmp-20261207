//! Native-worker acceptance against an owned loopback provider and real tools.
use dioxus::server::axum::{
    self,
    extract::State,
    routing::{get, post},
    Json, Router,
};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

mod capability_peer;
mod effect_authority;
mod owned_shutdown;
mod reasoning_preservation;
mod receipt_faults;
mod saved_budget;
mod tasks;

#[test]
fn native_child_reads_writes_and_verifies() {
    isolated();
}

fn isolated() {
    if std::env::var_os("KANTO_CHILD_LOOP_FIXTURE").is_some() {
        let root = std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            // An uncertain upstream operation continues holding its original
            // account capacity. Independent fault scenarios therefore own
            // separate disposable installations, not refunds or larger limits.
            let phases = [
                Phase::Complete,
                Phase::Cancelled,
                Phase::Eof,
                Phase::EofTool,
                Phase::Finish(0),
                Phase::Finish(1),
                Phase::Finish(2),
                Phase::Finish(3),
                Phase::Race(0),
                Phase::Race(1),
                Phase::Race(2),
                Phase::Race(3),
                Phase::Race(4),
                Phase::Race(5),
                Phase::Race(6),
                Phase::Race(7),
                Phase::Tasks(tasks::Scenario::Settled),
                Phase::Tasks(tasks::Scenario::Deadline),
                Phase::Tasks(tasks::Scenario::Steering),
                Phase::Receipt(receipt_faults::Scenario::Normal),
                Phase::Receipt(receipt_faults::Scenario::Fault(0)),
                Phase::Receipt(receipt_faults::Scenario::Fault(1)),
                Phase::Receipt(receipt_faults::Scenario::Fault(2)),
                Phase::Receipt(receipt_faults::Scenario::Fault(3)),
                Phase::Receipt(receipt_faults::Scenario::Announce),
            ];
            let mut races = Vec::new();
            for (index, phase) in phases.into_iter().enumerate() {
                use std::os::unix::fs::DirBuilderExt;
                let case = root.join(format!("scenario-{index}"));
                std::fs::DirBuilder::new()
                    .mode(0o700)
                    .create(&case)
                    .unwrap();
                eprintln!("running native child fixture scenario {index}");
                races.extend(check(&case, phase).await);
            }
            assert!(
                races.iter().any(|case: &Value| case["admitted"] == true),
                "Exercise admission winning: {races:?}"
            );
            assert!(
                races.iter().any(|case| case["admitted"] == false),
                "Exercise cancellation winning"
            );
            std::fs::write(
                root.join("admission-races.json"),
                serde_json::to_vec_pretty(&races).unwrap(),
            )
            .unwrap();
        });
        println!("native child fixture completed");
        return;
    }
    use std::os::unix::fs::DirBuilderExt;
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            if !std::thread::panicking() || std::env::var_os("KANTO_KEEP_CHILD_FIXTURE").is_none() {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
    }
    let root =
        std::env::temp_dir().join(format!("kanto-child-loop-{:032x}", rand::random::<u128>()));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&root)
        .unwrap();
    let _cleanup = Cleanup(root.clone());
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    command.env_clear();
    for key in [
        "PATH",
        "LD_LIBRARY_PATH",
        "SSL_CERT_FILE",
        "NIX_SSL_CERT_FILE",
        "LANG",
    ] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    for key in [
        "HOME",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "XDG_CACHE_HOME",
        "KANTO_DATA_DIR",
    ] {
        command.env(key, &root);
    }
    let output = command
        .args([
            "--exact",
            "agent_runtime::delegation_tests::native_child_reads_writes_and_verifies",
            "--include-ignored",
            "--nocapture",
        ])
        .env("KANTO_CHILD_LOOP_FIXTURE", "1")
        // The unoptimized fixture polls deeply nested run admission, delegation
        // and recovery futures. Keep the larger stack limited to this process.
        .env("RUST_MIN_STACK", (8 * 1024 * 1024).to_string())
        .env("NO_PROXY", "localhost,127.0.0.1,::1")
        .current_dir(&root)
        .output()
        .unwrap();

    assert!(
        output.status.success()
            && String::from_utf8_lossy(&output.stdout).contains("native child fixture completed"),
        "native-child acceptance failed: {}\n{}\n{}",
        root.display(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

type Calls = Arc<Mutex<Vec<Value>>>;

// Exact reasoning text delivered by the receipt-fault fixtures. The leading
// and trailing bytes are load-bearing: recovery must not trim, normalize or
// otherwise alter the received provider text.
pub(super) const CHILD_REASONING_NORMAL: &str = "  receipt-fault normal reasoning\n";
pub(super) const CHILD_REASONING_PROMOTED: &str = "promotion receipt-fault reasoning  ";
pub(super) const CHILD_REASONING_WHITESPACE: &str = " \n\t  ";
// Two exact chunks for the runtime-selected announce-fault regression: the
// first is received and popped before the fault, the second is still queued
// when the attempt fails.
pub(super) const CHILD_ANNOUNCE_FIRST: &str = "announce-first \u{00e9}\u{4e16}";
pub(super) const CHILD_ANNOUNCE_SECOND: &str = "\nannounce-second\u{1f600}\t";

fn steering_gate() -> &'static tokio::sync::Notify {
    static GATE: std::sync::OnceLock<tokio::sync::Notify> = std::sync::OnceLock::new();
    GATE.get_or_init(tokio::sync::Notify::new)
}
async fn infer(
    State(calls): State<Calls>,
    Json(body): Json<Value>,
) -> impl axum::response::IntoResponse {
    if is_title_request(&body) {
        return ([("content-type", "text/event-stream")], title_stream());
    }
    assert_eq!(body["model"], "child-fixture");
    assert_eq!(body["stream"], true);
    calls.lock().unwrap().push(body.clone());
    if body.to_string().contains("WAIT_FOR_CANCELLATION") {
        tokio::time::sleep(std::time::Duration::from_secs(30)).await;
    }
    let results: Vec<_> = body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|message| message["role"] == "tool")
        .collect();
    let users = body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "user")
        .map(|m| m["content"].to_string())
        .collect::<String>();
    let outer = users.contains("RECURSIVE_OUTER");
    let inner = users.contains("RECURSIVE_INNER");
    let delegate = |task: &str| {
        let definition = body["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["function"]["name"] == "subagent_start")
            .unwrap();
        let agent = definition["function"]["parameters"]["properties"]["agent_id"]["enum"][0]
            .as_str()
            .unwrap();
        tool(
            "delegate",
            "subagent_start",
            json!({"agent_id":agent,"task":task}),
        )
    };
    // Root-goal context is also a user-role runtime injection. Match the actual
    // assignment, not a marker merely mentioned in inherited goal context.
    let background = body["messages"].as_array().unwrap().iter().any(|m| {
        m["role"] == "user"
            && m["content"]
                .as_str()
                .is_some_and(|s| s.starts_with("BACKGROUND_DELEGATE "))
    });
    let zero_workers = body["messages"].as_array().unwrap().iter().any(|m| {
        m["role"] == "user"
            && m["content"]
                .as_str()
                .is_some_and(|s| s.starts_with("BACKGROUND_ZERO "))
    });
    let steering = body["messages"].as_array().unwrap().iter().any(|m| {
        m["role"] == "user"
            && m["content"]
                .as_str()
                .is_some_and(|s| s.starts_with("STEERING_BOUNDARY "))
    });
    let eof = body["messages"].as_array().unwrap().iter().any(|m| {
        m["role"] == "user"
            && m["content"]
                .as_str()
                .is_some_and(|s| s.starts_with("STREAM_EOF_NO_ANSWER"))
    });
    let eof_tool = body["messages"].as_array().unwrap().iter().any(|m| {
        m["role"] == "user"
            && m["content"]
                .as_str()
                .is_some_and(|s| s.starts_with("STREAM_EOF_TOOL"))
    });
    let marker = |prefix: &str| {
        body["messages"].as_array().unwrap().iter().any(|m| {
            m["role"] == "user" && m["content"].as_str().is_some_and(|s| s.starts_with(prefix))
        })
    };
    let terminal_reason = if marker("STREAM_LENGTH_PARTIAL") {
        Some(("length", "partial length answer"))
    } else if marker("STREAM_OTHER_PARTIAL") {
        Some(("unrecognized_future_state", "partial unknown answer"))
    } else if marker("STREAM_FILTER_PARTIAL") {
        Some(("content_filter", "partial filtered answer"))
    } else if marker("STREAM_TOOLCALLS_EMPTY") {
        Some(("tool_calls", "partial tool expectation"))
    } else if marker("STREAM_STOP_ANSWER") {
        Some(("stop", "explicit stop answer"))
    } else {
        None
    };
    if let Some((finish, text)) = terminal_reason {
        // A real terminal frame with a reason that did not complete the turn:
        // only an explicit stop may settle the answer; length cutoffs, filters,
        // unknown future states and unfulfilled tool calls stay incomplete.
        let partial =
            json!({"choices":[{"index":0,"delta":{"content":text},"finish_reason":null}]});
        let completion = json!({"choices":[{"index":0,"delta":{},"finish_reason":finish}]});
        return (
            [("content-type", "text/event-stream")],
            format!("data: {partial}\n\ndata: {completion}\n\ndata: [DONE]\n\n"),
        );
    }
    if eof_tool {
        // A function call that arrives before the transport closes has not
        // been accepted by a finished upstream turn; it must not execute.
        let call = json!({"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"eof-tool","type":"function","function":{"name":"file_patch","arguments":"{\"patch\":\"*** Begin Patch\\n*** Add File: truncated-write.txt\\n+must never be written\\n*** End Patch\"}"}}]},"finish_reason":null}]});
        return (
            [("content-type", "text/event-stream")],
            format!("data: {call}\n\n"),
        );
    }
    if eof {
        // A truncated stream: one partial answer delta, then EOF with no
        // terminal marker. The runtime must not settle this attempt as completed.
        let partial = json!({"choices":[{"index":0,"delta":{"content":"partial answer without a terminal marker"},"finish_reason":null}]});
        return (
            [("content-type", "text/event-stream")],
            format!("data: {partial}\n\n"),
        );
    }
    // Receipt-fault child scenarios: the provider body is ordinary reasoning
    // plus (for two cases) a final answer; the fault is injected into the
    // durable transcript receipt write by the test, not into the transport.
    let child_reasoning = [
        (
            "CHILD_THINKING_NORMAL",
            CHILD_REASONING_NORMAL,
            Some("child normal answer"),
        ),
        ("CHILD_THINKING_PROMOTED", CHILD_REASONING_PROMOTED, None),
        (
            "CHILD_THINKING_WHITESPACE",
            CHILD_REASONING_WHITESPACE,
            Some("child whitespace answer"),
        ),
    ]
    .into_iter()
    .find(|(name, _, _)| marker(name));
    if let Some((_, thinking, answer)) = child_reasoning {
        let mut stream = format!(
            "data: {}\n\n",
            json!({"choices":[{"index":0,"delta":{"reasoning_content":thinking},"finish_reason":null}]})
        );
        if let Some(answer) = answer {
            stream.push_str(&format!(
                "data: {}\n\n",
                json!({"choices":[{"index":0,"delta":{"content":answer},"finish_reason":null}]})
            ));
        }
        stream.push_str(&format!(
            "data: {}\n\ndata: [DONE]\n\n",
            json!({"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]})
        ));
        return ([("content-type", "text/event-stream")], stream);
    }
    // A failed runtime announce must not strand a delta the capture already
    // recorded durably: both received chunks stay in the transcript even when
    // the failure happens between them.
    if marker("CHILD_ANNOUNCE_FAULT") {
        let first = json!({"choices":[{"index":0,"delta":{"reasoning_content":CHILD_ANNOUNCE_FIRST},"finish_reason":null}]});
        let second = json!({"choices":[{"index":0,"delta":{"reasoning_content":CHILD_ANNOUNCE_SECOND},"finish_reason":null}]});
        let answer = json!({"choices":[{"index":0,"delta":{"content":"announce fault answer"},"finish_reason":null}]});
        let finish = json!({"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]});
        return (
            [("content-type", "text/event-stream")],
            format!("data: {first}\n\ndata: {second}\n\ndata: {answer}\n\ndata: {finish}\n\ndata: [DONE]\n\n"),
        );
    }
    // Explicit fault/EOF bodies and the original cancellation hold above stay
    // authoritative; normal forced calls use this SAME terminal assembler.
    let (delta, finish) = if let Some(forced) = capability_peer::forced_call(&body) {
        forced
    } else if steering {
        let applied = body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["role"] == "user" && m["content"] == "STEERING_NEW_REQUIREMENT");
        if !applied {
            steering_gate().notified().await;
        }
        (
            json!({"content":if applied{"Steering applied and verified."}else{"Initial answer before steering."}}),
            "stop",
        )
    } else if zero_workers {
        match results.len() {
            0 => delegate("This worker must not be admitted."),
            1 => {
                assert!(results[0]["content"]
                    .as_str()
                    .unwrap()
                    .contains("parallel-worker limit"));
                (
                    json!({"content":"Worker capacity denial verified."}),
                    "stop",
                )
            }
            _ => panic!("unexpected capacity test turn"),
        }
    } else if background {
        match results.len() {
            0 => delegate("Read input.txt, write proof.txt and read back the result to verify it."),
            1 => {
                assert!(results[0]["content"]
                    .as_str()
                    .unwrap()
                    .contains("Child inspected"));
                (json!({"content":"Task delegation verified."}), "stop")
            }
            _ => panic!("unexpected task turn"),
        }
    } else if outer {
        match results.len() {
            0 => delegate("RECURSIVE_INNER read, write and verify the file, then test the existing depth limit."),
            1 => { assert!(results[0]["content"].as_str().unwrap().contains("Grandchild verified")); (json!({"content":"Recursive execution verified."}), "stop") },
            _ => panic!("unexpected outer turn"),
        }
    } else {
        match results.len() {
            0 => tool("read", "file_read", json!({"path":"input.txt"})),
            1 => {
                assert!(results[0]["content"]
                    .as_str()
                    .unwrap()
                    .contains("fixture marker"));
                tool(
                    "write",
                    "file_patch",
                    json!({"patch":"*** Begin Patch\n*** Add File: proof.txt\n+verified fixture marker\n*** End Patch"}),
                )
            }
            2 => tool("verify", "file_read", json!({"path":"proof.txt"})),
            3 => {
                assert!(
                    results[2]["content"]
                        .as_str()
                        .unwrap()
                        .contains("verified fixture marker"),
                    "{results:?}"
                );
                if inner {
                    let tools = body["tools"].as_array().expect("grandchild tool list");
                    assert!(
                        !tools
                            .iter()
                            .any(|tool| tool["function"]["name"] == "subagent_start"),
                        "a depth-two worker must not be offered another delegation"
                    );
                    (
                        json!({"content":"Grandchild verified the actual file and the depth limit."}),
                        "stop",
                    )
                } else {
                    (
                        json!({"content":"Child inspected, wrote and verified proof.txt."}),
                        "stop",
                    )
                }
            }
            _ => panic!("unexpected extra model turn"),
        }
    };
    let stream = format!(
        "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
        json!({"choices":[{"index":0,"delta":delta,"finish_reason":null}]}),
        json!({"choices":[{"index":0,"delta":{},"finish_reason":finish}]})
    );
    ([("content-type", "text/event-stream")], stream)
}
fn tool(id: &str, name: &str, arguments: Value) -> (Value, &'static str) {
    (
        json!({"tool_calls":[{"index":0,"id":id,"type":"function","function":{"name":name,"arguments":arguments.to_string()}}]}),
        "tool_calls",
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Complete,
    Cancelled,
    Eof,
    EofTool,
    Finish(usize),
    Race(usize),
    Tasks(tasks::Scenario),
    Receipt(receipt_faults::Scenario),
}

async fn check(root: &std::path::Path, phase: Phase) -> Vec<Value> {
    use crate::agent_runtime::AdmittedRunRequest;
    use kanto_contracts::{
        projects::ProjectTarget,
        providers::accounts::ConnectProviderAccountRequest,
        runs::{AgentEvent, RunLifecycleState},
    };
    use kanto_runtime::{
        projects::lease,
        runs::{coordinator, lifecycle, service},
        storage::db::queries::runs as repository,
    };
    let data_dir = root.join("data");
    std::fs::create_dir(&data_dir).unwrap();
    let project_path = root.join("project");
    std::fs::create_dir(&project_path).unwrap();
    std::fs::write(project_path.join("input.txt"), "fixture marker\n").unwrap();
    let calls: Calls = Default::default();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let router = Router::new()
        .route(
            "/models",
            get(|| async { Json(json!({"data":[capability_peer::descriptor()]})) }),
        )
        .route("/chat/completions", post(infer))
        .with_state(calls.clone());
    let provider = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    // Match canonical durability. Cancellation may retire a pooled connection;
    // an ephemeral in-memory database can then disappear with that connection.
    let store = kanto_runtime::storage::installed::DurableStore::connect_at(
        &format!("sqlite://{}", data_dir.join("fixture.sqlite3").display()),
        &data_dir,
    )
    .await
    .unwrap();
    let hash = store
        .identity()
        .hash_password("disposable fixture password")
        .await
        .unwrap();
    store
        .identity()
        .create_initial_admin("owner", "owner", &hash, 1)
        .await
        .unwrap();
    let now = kanto_runtime::storage::unix_timestamp().unwrap() as i64;
    let token = store.identity().issue_session("owner", now).await.unwrap();
    let principal = store
        .identity()
        .authenticate(&token.token, now)
        .await
        .unwrap()
        .unwrap();
    let selected = kanto_runtime::projects::selection::select(
        &store.database,
        &principal,
        ProjectTarget::Directory(project_path.to_string_lossy().into_owned()),
        None,
    )
    .await
    .unwrap();
    let grant = selected.directory.unwrap().id;
    let resources =
        kanto_runtime::resources::RuntimeResources::from_store(store.clone(), &data_dir).unwrap();
    let credentials = resources.credentials.clone();
    let caller = kanto_runtime::identity::caller::AuthenticatedCaller::from_session(
        resources.clone(),
        token.token.clone(),
    )
    .await
    .unwrap();
    kanto_runtime::providers::accounts::service::connect_account(&store.database, &credentials, "owner", &ConnectProviderAccountRequest { region: String::new(),
        method: String::new(),
        operation_id:"child-fixture-connect".into(), expected_revision:None,
        id:"fixture-account".into(), provider_id:"custom".into(), label:"Child fixture".into(),
        credential: json!({"api_key":"fixture-only", "models_url":format!("{origin}/models"), "inference_url":format!("{origin}/chat/completions"), "protocol":"openai_compatible"}).to_string(),
    }, &caller).await.unwrap();
    let context = resources
        .run_context()
        .with_authenticated_admission(caller.clone());
    let runtimes = coordinator::resolve_runtimes(
        &context,
        "owner",
        Some("custom"),
        Some("child-fixture"),
        Some("fixture-account"),
    )
    .await
    .unwrap();
    let model = runtimes[0]
        .models
        .iter()
        .find(|m| m.id == "child-fixture")
        .unwrap();
    capability_peer::assert_decoded(model);
    let catalog_revision = runtimes[0].catalog_revision;
    let mut configuration = kanto_runtime::configuration::service::current(&store.database)
        .await
        .unwrap();
    configuration.preferences.subagents_enabled = true;
    // These fixtures test direct tool calls; the default codemode is Only, so pin Off here.
    configuration.preferences.model_rules.all.codemode =
        Some(kanto_contracts::configuration::Codemode::Off);
    configuration.set_primary_agent_prompt_text("FROZEN_COMMON_WORKER_RULES".into());
    let agent = &mut configuration.agents[0];
    agent.is_subagent = true;
    agent.provider = "custom".into();
    agent.model = "child-fixture".into();
    agent.default_thinking_variant = "Default".into();
    agent.tail = None;
    agent.prompt = "FROZEN_SELECTED_WORKER_ROLE".into();
    let agent_id = agent.id.clone();
    let mut parent = agent.clone();
    parent.id = "parent-only-profile".into();
    parent.name = "Parent fixture".into();
    parent.is_main_agent = true;
    parent.is_subagent = false;
    parent.prompt = "PARENT_ONLY_ROLE".into();
    configuration.agents.push(parent);
    configuration.preferences.chat_budget =
        Some(kanto_contracts::configuration::OrdinaryChatBudget {
            model_attempts: 16,
            tool_calls: 16,
            elapsed_seconds: 120,
        });
    let configuration =
        kanto_runtime::configuration::service::save_verified(&resources, &caller, configuration)
            .await
            .unwrap();
    let chat = store
        .create_chat("Parent context stays separate")
        .await
        .unwrap();
    let bot = kanto_runtime::bots::create(
        &store.database,
        &principal,
        &kanto_contracts::bots::NewBot {
            name: "Parent bot".into(),
            instructions: "UNUSED_PARENT_BOT_STACK".into(),
            agent_id: "parent-only-profile".into(),
            provider: "custom".into(),
            model: "child-fixture".into(),
            projects: kanto_contracts::bots::BotProjects::chosen(vec![
                kanto_contracts::bots::ProjectGrant {
                    project_id: grant.clone(),
                },
            ]),
            // This test covers what a worker inherits, not the approval question.
            ask_first: vec![],
            tag: None,
            browser: false,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    kanto_runtime::bots::set_chat_bot(&store.database, &principal, chat, &bot.id)
        .await
        .unwrap();
    let intent = kanto_contracts::runs::AgentChatIntent {
        codemode: None,
        chat_id: chat,
        prompt: "PRIVATE_PARENT_TRANSCRIPT".into(),
        access_scope: kanto_contracts::runs::access::AccessScope::FullAccess,
        project_directory_id: Some(grant.clone()),
        bot_id: Some(bot.id.clone()),
        agent_id: Some("parent-only-profile".into()),
        preferred_provider_id: Some("custom".into()),
        preferred_model_id: Some("child-fixture".into()),
        preferred_account_id: Some("fixture-account".into()),
        model_selection: None,
        mode: kanto_contracts::runs::AgentRunMode::Build,
        thinking_variant: None,
        speed_variant: None,
        attachment_ids: Vec::new(),
        worktree: None,
    };
    kanto_runtime::configuration::queue_saved_chat_fixture(&context, intent, "parent-fixture")
        .await
        .unwrap();
    let (_, request, _, _, _) = service::load_execution_fixture(&store.database, "parent-fixture")
        .await
        .unwrap()
        .unwrap();
    let accepted = serde_json::to_value(&request).unwrap();
    assert!(accepted["instructions"]
        .as_str()
        .unwrap()
        .contains("PARENT_ONLY_ROLE"));
    let parent_instructions = accepted["instructions"].as_str().unwrap();
    assert!(parent_instructions.contains("You are Parent bot"));
    assert!(!parent_instructions.contains("UNUSED_PARENT_BOT_STACK"));
    lifecycle::mark_running(&store.database, "parent-fixture")
        .await
        .unwrap();
    // The fixture starts the parent directly; give it the same copy that
    // normal run startup provisions before delegating.
    let directory = kanto_runtime::bots::grants::start_directory(
        &store.database,
        &data_dir,
        "owner",
        &bot,
        &grant,
    )
    .await
    .unwrap();
    let copy = kanto_runtime::bots::grants::copy_path(&data_dir, &bot.id, &grant);
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(30),
        lease::scope(
            Some((grant, Arc::new(directory))),
            kanto_runtime::runs::children::delegate(
                &context,
                "parent-fixture",
                chat,
                0,
                kanto_runtime::runs::children::Delegate::Subagent(&agent_id),
                "Read input.txt, write proof.txt and read back the result to verify it.",
                false,
                false,
                None,
            ),
        ),
    )
    .await;
    let captured = calls.lock().unwrap().clone();
    std::fs::write(
        root.join("requests.json"),
        serde_json::to_vec_pretty(&captured).unwrap(),
    )
    .unwrap();
    std::fs::write(root.join("result.txt"), format!("{result:?}")).unwrap();
    assert!(
        !captured.is_empty(),
        "fixture did not reach the child provider: {result:?}"
    );
    for name in ["file_read", "file_patch"] {
        assert!(captured[0]["tools"].as_array().is_some_and(|tools| tools.iter().any(|tool| tool["function"]["name"] == name)),
            "H0: child did not receive {name}; current child cannot execute its assignment. Result: {result:?}");
    }
    let answer = result.expect("child deadline").expect("child execution");
    assert_eq!(
        answer.output,
        "Child inspected, wrote and verified proof.txt."
    );
    assert_eq!(
        captured.len(),
        4,
        "read, write, verification and final response must use the real loop"
    );
    assert_eq!(
        std::fs::read_to_string(copy.join("proof.txt")).unwrap(),
        "verified fixture marker\n"
    );
    assert!(!project_path.join("proof.txt").exists());
    let child_context = serde_json::to_string(&captured).unwrap();
    assert!(!child_context.contains("PRIVATE_PARENT_TRANSCRIPT"));
    assert!(child_context.contains("FROZEN_COMMON_WORKER_RULES"));
    assert!(child_context.contains("FROZEN_SELECTED_WORKER_ROLE"));
    assert!(
        !child_context.contains("PARENT_ONLY_ROLE"),
        "Worker inherited its parent's selected identity"
    );
    assert!(
        !child_context.contains("You are Parent bot"),
        "Worker inherited a private bot identity instead of its assignment"
    );
    let children = repository::descendant_agent_runs(&store.database, "parent-fixture")
        .await
        .unwrap();
    assert_eq!(children.len(), 1);
    let (_, child_request, _, _, _) =
        service::load_execution_fixture(&store.database, &children[0])
            .await
            .unwrap()
            .unwrap();
    assert_eq!(
        child_request.preferred_provider_id(),
        Some("custom"),
        "worker provider pin must be exact"
    );
    assert_eq!(
        child_request.preferred_model_id(),
        Some("child-fixture"),
        "worker model pin must be exact"
    );
    assert_eq!(
        child_request.preferred_account_id(),
        Some("fixture-account"),
        "worker account pin must be exact"
    );
    // The worker keeps the bot's permissions and hooks, not its instructions
    // (checked above: no parent bot identity in the worker's context).
    assert_eq!(
        child_request.bot_id(),
        Some(bot.id.as_str()),
        "worker keeps the parent bot's restrictions"
    );
    let child = service::inspect(&store.database, &children[0])
        .await
        .unwrap()
        .unwrap();
    assert_ne!(child.chat_id, chat);
    assert_eq!(child.status, RunLifecycleState::Completed);
    assert_eq!(
        repository::count_completed_turns(&store.database, child.chat_id)
            .await
            .unwrap(),
        4
    );
    assert_eq!(
        repository::count_completed_turns(&store.database, chat)
            .await
            .unwrap(),
        0,
        "Child cadence cannot advance the parent"
    );
    let history = kanto_runtime::storage::db::queries::conversations::load_chat(
        &store.database,
        child.chat_id,
    )
    .await
    .unwrap();
    assert_eq!(
        history
            .iter()
            .filter(|m| m.role == "tool" && m.tool_success == Some(true))
            .count(),
        3
    );
    assert_eq!(history.last().unwrap().content, answer.output);
    let parent =
        kanto_runtime::storage::db::queries::conversations::load_chat(&store.database, chat)
            .await
            .unwrap();
    assert_eq!(
        parent.len(),
        1,
        "Child execution must not write into parent replay"
    );
    assert_eq!(parent[0].content, "PRIVATE_PARENT_TRANSCRIPT");
    let tree = kanto_runtime::runs::workers::inspect(&store.database, "owner", chat)
        .await
        .unwrap();
    assert_eq!(tree.root_run_id.as_deref(), Some("parent-fixture"));
    assert_eq!(tree.root_chat_id, Some(chat));
    assert_eq!(tree.workers.len(), 2);
    assert_eq!(tree.workers[1].chat_id, child.chat_id);
    assert_eq!(tree.workers[1].status, RunLifecycleState::Completed);
    assert_eq!(tree.workers[1].model_id.as_deref(), Some("child-fixture"));
    let denied = kanto_runtime::runs::workers::inspect(&store.database, "another-owner", chat)
        .await
        .unwrap_err();
    assert!(matches!(
        super::worker_inspection_error(denied),
        super::ServerFnError::ServerError { code: 403, .. }
    ));
    assert_eq!(
        kanto_runtime::runs::workers::inspect(&store.database, "owner", child.chat_id)
            .await
            .unwrap(),
        tree
    );

    // Rejection must precede child/chat creation or any model call.
    let baseline_calls = calls.lock().unwrap().len();
    let baseline_chats = store.list_chats().await.unwrap().len();
    for (id, rejected) in [
        ("disabled", request.clone()),
        ("plan", request.clone()),
        ("missing-model", request.clone()),
    ] {
        let mut selected_configuration =
            kanto_runtime::configuration::service::load(&store.database, &principal)
                .await
                .unwrap();
        match id {
            "disabled" => selected_configuration.preferences.subagents_enabled = false,
            "missing-model" => {
                selected_configuration.preferences.subagents_enabled = true;
                selected_configuration.agents[0].model = "not-in-catalog".into();
            }
            _ => {
                selected_configuration.preferences.subagents_enabled = true;
                selected_configuration.agents[0].model = "child-fixture".into();
            }
        }
        kanto_runtime::configuration::service::save_verified(
            &resources,
            &caller,
            selected_configuration,
        )
        .await
        .unwrap();
        let rejected = if id == "plan" {
            crate::agent_runtime::rebind_admitted(&rejected, |map| {
                map["mode"] = json!("plan");
            })
        } else {
            rejected
        };
        let rejected_chat = store
            .create_chat(&format!("Independent {id} root"))
            .await
            .unwrap();
        saved_budget::queue(&context, id, rejected_chat, &rejected).await;
        lifecycle::mark_running(&store.database, id).await.unwrap();
        let before_child = store.list_chats().await.unwrap().len();
        assert!(kanto_runtime::runs::children::delegate(
            &context,
            id,
            rejected_chat,
            0,
            kanto_runtime::runs::children::Delegate::Subagent(&agent_id),
            "Rejected assignment",
            false,
            false,
            None,
        )
        .await
        .is_err());
        assert!(repository::descendant_agent_runs(&store.database, id)
            .await
            .unwrap()
            .is_empty());
        assert_eq!(
            store.list_chats().await.unwrap().len(),
            before_child,
            "rejection cannot create a child chat"
        );
    }
    // Three genuine independent parent conversations were accepted above;
    // none of their rejected children may create another chat or run.
    let baseline_chats = baseline_chats + 3;
    let mut restored_configuration = configuration.clone();
    restored_configuration.revision =
        kanto_runtime::configuration::service::current(&store.database)
            .await
            .unwrap()
            .revision;
    kanto_runtime::configuration::service::save_verified(
        &resources,
        &caller,
        restored_configuration,
    )
    .await
    .unwrap();
    assert_eq!(store.list_chats().await.unwrap().len(), baseline_chats);
    assert_eq!(calls.lock().unwrap().len(), baseline_calls);
    assert!(kanto_runtime::runs::children::delegate(
        &context,
        "parent-fixture",
        chat + 100,
        0,
        kanto_runtime::runs::children::Delegate::Subagent(&agent_id),
        "wrong chat",
        false,
        false,
        None,
    )
    .await
    .is_err());

    // Admission rollback must not leave an orphan conversation or parent event.
    let high_water =
        kanto_runtime::runs::events::events_after(&store.database, "parent-fixture", 0)
            .await
            .unwrap()
            .last()
            .map_or(0, |(sequence, _)| *sequence);
    let pool = store
        .database
        .sqlite_pool()
        .expect("fixture database uses SQLite");
    sqlx::query("create trigger reject_child before insert on agent_runs when NEW.parent_run_id is not null begin select raise(abort,'fixture admission failure'); end").execute(pool).await.unwrap();
    let error = kanto_runtime::runs::children::delegate(
        &context,
        "parent-fixture",
        chat,
        0,
        kanto_runtime::runs::children::Delegate::Subagent(&agent_id),
        "rollback",
        false,
        false,
        None,
    )
    .await
    .expect_err("the injected child insert must fail");
    assert!(format!("{error:#}").contains("fixture admission failure"));
    let delta =
        kanto_runtime::runs::events::events_after(&store.database, "parent-fixture", high_water)
            .await
            .unwrap();
    assert!(!delta.iter().any(|(_, event)| matches!(
        event,
        kanto_contracts::runs::AgentEvent::ChildRunStarted { .. }
    )));
    assert_eq!(store.list_chats().await.unwrap().len(), baseline_chats);
    assert_eq!(
        repository::descendant_agent_runs(&store.database, "parent-fixture")
            .await
            .unwrap()
            .len(),
        1
    );
    let pool = store
        .database
        .sqlite_pool()
        .expect("fixture database uses SQLite");
    sqlx::query("drop trigger reject_child")
        .execute(pool)
        .await
        .unwrap();

    if phase == Phase::Cancelled {
        let waiting = kanto_runtime::runs::children::delegate(
            &context,
            "parent-fixture",
            chat,
            0,
            kanto_runtime::runs::children::Delegate::Subagent(&agent_id),
            "WAIT_FOR_CANCELLATION",
            false,
            false,
            None,
        );
        let stop = async {
            tokio::time::timeout(std::time::Duration::from_secs(10), async {
                while calls.lock().unwrap().len() == baseline_calls {
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            kanto_runtime::runs::cancellation::request_cancellation(
                &store.database,
                "parent-fixture",
            )
            .await
            .unwrap();
        };
        let (cancelled, ()) = tokio::time::timeout(std::time::Duration::from_secs(15), async {
            tokio::join!(waiting, stop)
        })
        .await
        .unwrap();
        assert!(cancelled
            .unwrap_err()
            .downcast_ref::<kanto_runtime::runs::cancellation::RunCancelled>()
            .is_some());
        let children = repository::descendant_agent_runs(&store.database, "parent-fixture")
            .await
            .unwrap();
        assert_eq!(children.len(), 2);
        let mut statuses = Vec::new();
        for id in &children {
            statuses.push(
                lifecycle::status(&store.database, id)
                    .await
                    .unwrap()
                    .unwrap()
                    .as_str(),
            );
        }
        statuses.sort();
        assert_eq!(statuses, ["cancelled", "completed"]);
        for id in &children {
            let state = lifecycle::status(&store.database, id)
                .await
                .unwrap()
                .unwrap();
            let inspection = service::inspect(&store.database, id)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(inspection.status, state);
            assert_eq!(
                inspection.phase,
                kanto_contracts::runs::RunPhase::Terminal,
                "settled child {id} must persist the terminal phase"
            );
            let events = kanto_runtime::runs::events::events_after(&store.database, id, 0)
                .await
                .unwrap();
            assert_eq!(
                events
                    .iter()
                    .filter(|(_, event)| matches!(event, AgentEvent::Done))
                    .count(),
                1,
                "child {id} must commit exactly one terminal framing"
            );
            match state {
                RunLifecycleState::Completed => {
                    assert!(events
                        .iter()
                        .any(|(_, event)| matches!(event, AgentEvent::RunCompleted)));
                    assert!(!events
                        .iter()
                        .any(|(_, event)| matches!(event, AgentEvent::RunCancelled { .. })));
                }
                RunLifecycleState::Cancelled => {
                    assert!(events
                        .iter()
                        .any(|(_, event)| matches!(event, AgentEvent::RunCancelled { .. })));
                    assert!(!events
                        .iter()
                        .any(|(_, event)| matches!(event, AgentEvent::RunCompleted)));
                }
                other => panic!("unexpected child lifecycle {other:?}"),
            }
        }
        assert_eq!(
            calls.lock().unwrap().len(),
            baseline_calls + 1,
            "Cancellation cannot replay inference"
        );
        assert!(kanto_runtime::runs::children::delegate(
            &context,
            "parent-fixture",
            chat,
            0,
            kanto_runtime::runs::children::Delegate::Subagent(&agent_id),
            "late child",
            false,
            false,
            None,
        )
        .await
        .is_err());
        assert_eq!(
            repository::descendant_agent_runs(&store.database, "parent-fixture")
                .await
                .unwrap()
                .len(),
            2
        );
    }
    if phase == Phase::Complete {
        let chat = store.create_chat("Recursive parent").await.unwrap();
        saved_budget::queue(&context, "recursive-parent", chat, &request).await;
        lifecycle::mark_running(&store.database, "recursive-parent")
            .await
            .unwrap();
        let before_recursive = calls.lock().unwrap().len();
        let answer = tokio::time::timeout(
            std::time::Duration::from_secs(30),
            kanto_runtime::runs::children::delegate(
                &context,
                "recursive-parent",
                chat,
                0,
                kanto_runtime::runs::children::Delegate::Subagent(&agent_id),
                "RECURSIVE_OUTER delegate verification to an independent grandchild.",
                false,
                false,
                None,
            ),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(answer.output.contains("Recursive execution verified"));
        let recursive = repository::descendant_agent_runs(&store.database, "recursive-parent")
            .await
            .unwrap();
        assert_eq!(
            recursive.len(),
            2,
            "Only the two admitted delegation levels must create chats/runs"
        );
        for id in &recursive {
            assert_eq!(
                lifecycle::status(&store.database, id).await.unwrap(),
                Some(kanto_contracts::runs::RunLifecycleState::Completed)
            );
        }
        let all = calls.lock().unwrap().clone();
        assert_eq!(
            all.len() - before_recursive,
            6,
            "two parent turns and four grandchild turns"
        );
        assert!(all
            .iter()
            .all(|body| !body.to_string().contains("PRIVATE_PARENT_TRANSCRIPT")));
        assert!(
            all[before_recursive + 1..]
                .iter()
                .filter(|body| body["messages"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|m| m["role"] == "user"
                        && m["content"].to_string().contains("RECURSIVE_INNER")))
                .all(|body| !body.to_string().contains("RECURSIVE_OUTER")),
            "Grandchildren must not borrow worker history"
        );
        std::fs::write(
            root.join("all-provider-requests.json"),
            serde_json::to_vec_pretty(&all).unwrap(),
        )
        .unwrap();
    }
    if phase == Phase::Eof {
        // A provider stream that ends without an answer or finish_reason is EOF,
        // not completion: the child fails and commits no successful framing.
        let chat = store.create_chat("EOF parent").await.unwrap();
        saved_budget::queue(&context, "eof-parent", chat, &request).await;
        lifecycle::mark_running(&store.database, "eof-parent")
            .await
            .unwrap();
        let before_eof = calls.lock().unwrap().len();
        let eof = tokio::time::timeout(
            std::time::Duration::from_secs(30),
            kanto_runtime::runs::children::delegate(
                &context,
                "eof-parent",
                chat,
                0,
                kanto_runtime::runs::children::Delegate::Subagent(&agent_id),
                "STREAM_EOF_NO_ANSWER end inference early",
                false,
                false,
                None,
            ),
        )
        .await
        .unwrap();
        assert!(
            eof.is_err(),
            "stream EOF must not complete a child: {eof:?}"
        );
        assert_eq!(
            calls.lock().unwrap().len(),
            before_eof + 1,
            "EOF must consume exactly one provider attempt"
        );
        let eof_children = repository::descendant_agent_runs(&store.database, "eof-parent")
            .await
            .unwrap();
        assert_eq!(eof_children.len(), 1);
        let eof_run = &eof_children[0];
        assert_eq!(
            lifecycle::status(&store.database, eof_run).await.unwrap(),
            Some(RunLifecycleState::Failed),
            "stream EOF must settle failed, not completed"
        );
        let eof_events = kanto_runtime::runs::events::events_after(&store.database, eof_run, 0)
            .await
            .unwrap();
        assert!(eof_events.iter().any(|(_, event)| matches!(event, AgentEvent::RunFailed { message, .. } if message.contains("terminal marker"))), "EOF must record the honest failure");
        assert!(!eof_events
            .iter()
            .any(|(_, event)| matches!(event, AgentEvent::RunCompleted)));
        assert!(eof_events.iter().any(|(_, event)| matches!(event, AgentEvent::AssistantDelta { text } if text.contains("partial answer"))), "the partial delta is retained as an incomplete observation");
        assert!(
            !eof_events
                .iter()
                .any(|(_, event)| matches!(event, AgentEvent::AssistantMessageCompleted)),
            "a truncated stream must not mark an assistant message complete"
        );
        assert_eq!(
            eof_events
                .iter()
                .filter(|(_, event)| matches!(event, AgentEvent::Done))
                .count(),
            1
        );
        let eof_chat = service::inspect(&store.database, eof_run)
            .await
            .unwrap()
            .unwrap()
            .chat_id;
        let eof_history = kanto_runtime::storage::db::queries::conversations::load_chat(
            &store.database,
            eof_chat,
        )
        .await
        .unwrap();
        assert!(
            eof_history
                .iter()
                .all(|message| message.role != "assistant"),
            "EOF must not persist a final assistant answer"
        );
    }
    if phase == Phase::EofTool {
        // A tool call announced before EOF is not an accepted turn: even though the
        // provider streamed it, the child fails and no tool may execute.
        let chat = store.create_chat("EOF tool parent").await.unwrap();
        saved_budget::queue(&context, "eof-tool-parent", chat, &request).await;
        lifecycle::mark_running(&store.database, "eof-tool-parent")
            .await
            .unwrap();
        let before_eof_tool = calls.lock().unwrap().len();
        let eof_tool = tokio::time::timeout(
            std::time::Duration::from_secs(30),
            kanto_runtime::runs::children::delegate(
                &context,
                "eof-tool-parent",
                chat,
                0,
                kanto_runtime::runs::children::Delegate::Subagent(&agent_id),
                "STREAM_EOF_TOOL call a tool then truncate",
                false,
                false,
                None,
            ),
        )
        .await
        .unwrap();
        assert!(
            eof_tool.is_err(),
            "stream EOF after a tool call must not complete a child: {eof_tool:?}"
        );
        assert_eq!(
            calls.lock().unwrap().len(),
            before_eof_tool + 1,
            "EOF must consume exactly one provider attempt"
        );
        let eof_tool_children =
            repository::descendant_agent_runs(&store.database, "eof-tool-parent")
                .await
                .unwrap();
        assert_eq!(eof_tool_children.len(), 1);
        let eof_tool_run = &eof_tool_children[0];
        assert_eq!(
            lifecycle::status(&store.database, eof_tool_run)
                .await
                .unwrap(),
            Some(RunLifecycleState::Failed),
            "stream EOF after a tool call must settle failed, not completed"
        );
        let eof_tool_events =
            kanto_runtime::runs::events::events_after(&store.database, eof_tool_run, 0)
                .await
                .unwrap();
        assert!(eof_tool_events.iter().any(|(_, event)| matches!(event, AgentEvent::RunFailed { message, .. } if message.contains("terminal marker"))), "EOF after a tool call must record the honest failure");
        assert!(!eof_tool_events
            .iter()
            .any(|(_, event)| matches!(event, AgentEvent::RunCompleted)));
        assert!(
            !eof_tool_events
                .iter()
                .any(|(_, event)| matches!(event, AgentEvent::AssistantMessageCompleted)),
            "a truncated tool turn must not mark an assistant message complete"
        );
        assert!(
        !eof_tool_events
            .iter()
            .any(|(_, event)| matches!(event, AgentEvent::ToolResult { outcome, .. } if *outcome != Some(kanto_contracts::runs::ToolOutcome::Unknown))),
        "a truncated turn must not execute tools; its announced call closes as Unknown"
    );
        let eof_tool_chat = service::inspect(&store.database, eof_tool_run)
            .await
            .unwrap()
            .unwrap()
            .chat_id;
        let eof_tool_history = kanto_runtime::storage::db::queries::conversations::load_chat(
            &store.database,
            eof_tool_chat,
        )
        .await
        .unwrap();
        // Close the announced call without claiming execution or success.
        let tool_results: Vec<_> = eof_tool_history
            .iter()
            .filter(|message| message.role == "tool")
            .collect();
        assert_eq!(tool_results.len(), 1);
        let interrupted = tool_results[0];
        assert_eq!(interrupted.tool_name.as_deref(), Some("file_patch"));
        assert_eq!(interrupted.tool_success, None);
        assert!(interrupted.content.starts_with("Interrupted:"));
        assert!(interrupted.content.contains("terminal marker"));
        assert!(
            eof_tool_history
                .iter()
                .all(|message| message.tool_success != Some(true)),
            "no tool result may claim success for a truncated turn"
        );
        assert!(
            !copy.join("truncated-write.txt").exists()
                && !project_path.join("truncated-write.txt").exists(),
            "the truncated tool call must not have written a file"
        );
    }
    // A real terminal frame whose reason did not complete the turn must not
    // become a successful answer: length cutoffs, content filters, unknown
    // future states and announced tool calls that never arrived stay failed
    // and incomplete, while the partial delta remains visible.
    for (case_index, (case, user_message, expected)) in [
        (
            "length",
            "STREAM_LENGTH_PARTIAL truncate at the token limit",
            "length limit",
        ),
        (
            "content_filter",
            "STREAM_FILTER_PARTIAL refuse with a filter",
            "content filter",
        ),
        (
            "unknown_state",
            "STREAM_OTHER_PARTIAL future state",
            "unknown finish state",
        ),
        (
            "tool_calls_without_calls",
            "STREAM_TOOLCALLS_EMPTY announce tools only",
            "delivered none",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        if phase != Phase::Finish(case_index) {
            continue;
        }
        let parent = format!("reason-{}", case.replace('_', "-"));
        let chat = store.create_chat(&parent).await.unwrap();
        saved_budget::queue(&context, &parent, chat, &request).await;
        lifecycle::mark_running(&store.database, &parent)
            .await
            .unwrap();
        let before = calls.lock().unwrap().len();
        let outcome = tokio::time::timeout(
            std::time::Duration::from_secs(30),
            kanto_runtime::runs::children::delegate(
                &context,
                &parent,
                chat,
                0,
                kanto_runtime::runs::children::Delegate::Subagent(&agent_id),
                user_message,
                false,
                false,
                None,
            ),
        )
        .await
        .unwrap();
        assert!(
            outcome.is_err(),
            "{case}: a non-completing finish reason must not succeed: {outcome:?}"
        );
        assert_eq!(
            calls.lock().unwrap().len(),
            before + 1,
            "{case}: exactly one provider attempt"
        );
        let children = repository::descendant_agent_runs(&store.database, &parent)
            .await
            .unwrap();
        assert_eq!(children.len(), 1, "{case}: one child run");
        let run = &children[0];
        assert_eq!(
            lifecycle::status(&store.database, run).await.unwrap(),
            Some(RunLifecycleState::Failed),
            "{case}: must settle Failed"
        );
        let events = kanto_runtime::runs::events::events_after(&store.database, run, 0)
            .await
            .unwrap();
        assert!(events.iter().any(|(_, event)| matches!(event, AgentEvent::RunFailed { message, .. } if message.contains(expected))), "{case}: honest failure {expected:?} recorded");
        assert!(
            !events
                .iter()
                .any(|(_, event)| matches!(event, AgentEvent::RunCompleted)),
            "{case}: no RunCompleted"
        );
        assert!(
            !events
                .iter()
                .any(|(_, event)| matches!(event, AgentEvent::ToolResult { .. })),
            "{case}: no tool effect"
        );
        assert!(events.iter().any(|(_, event)| matches!(event, AgentEvent::AssistantDelta { text } if text.contains("partial"))), "{case}: the partial delta stays visible as an incomplete observation");
    }
    if phase == Phase::Complete {
        // The explicit known completion still succeeds unchanged.
        let chat = store.create_chat("Explicit stop parent").await.unwrap();
        saved_budget::queue(&context, "reason-stop-parent", chat, &request).await;
        lifecycle::mark_running(&store.database, "reason-stop-parent")
            .await
            .unwrap();
        let stop = tokio::time::timeout(
            std::time::Duration::from_secs(30),
            kanto_runtime::runs::children::delegate(
                &context,
                "reason-stop-parent",
                chat,
                0,
                kanto_runtime::runs::children::Delegate::Subagent(&agent_id),
                "STREAM_STOP_ANSWER explicit completion",
                false,
                false,
                None,
            ),
        )
        .await
        .unwrap();
        assert!(
            stop.is_ok(),
            "an explicit stop must still complete: {stop:?}"
        );
        assert_eq!(stop.unwrap().output, "explicit stop answer");
    }
    // Competing admission/cancellation transactions must serialize in either
    // order: reject admission, or include the admitted child in cancellation.
    let mut races = Vec::new();
    // The late delays cover an admission that takes tens of milliseconds, which
    // declaring the tool set (including the media models) now includes.
    for (index, delay) in [0, 0, 1, 2, 5, 10, 60, 200].into_iter().enumerate() {
        if phase != Phase::Race(index) {
            continue;
        }
        let parent = format!("race-{index}");
        let chat = store.create_chat(&parent).await.unwrap();
        saved_budget::queue(&context, &parent, chat, &request).await;
        lifecycle::mark_running(&store.database, &parent)
            .await
            .unwrap();
        let admission = kanto_runtime::runs::children::delegate(
            &context,
            &parent,
            chat,
            0,
            kanto_runtime::runs::children::Delegate::Subagent(&agent_id),
            "WAIT_FOR_CANCELLATION admission race",
            false,
            false,
            None,
        );
        let cancellation = async {
            if delay > 0 {
                tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
            }
            kanto_runtime::runs::cancellation::request_cancellation(&store.database, &parent)
                .await
                .unwrap();
        };
        let (outcome, ()) = tokio::time::timeout(std::time::Duration::from_secs(10), async {
            tokio::join!(admission, cancellation)
        })
        .await
        .unwrap();
        let failure = format!("{outcome:?}");
        assert!(outcome.is_err());
        let descendants = repository::descendant_agent_runs(&store.database, &parent)
            .await
            .unwrap();
        assert!(descendants.len() <= 1);
        for id in &descendants {
            assert_eq!(
                lifecycle::status(&store.database, id).await.unwrap(),
                Some(kanto_contracts::runs::RunLifecycleState::Cancelled),
                "No child may escape root cancellation"
            );
        }
        races.push(json!({"delay_ms":delay,"admitted":!descendants.is_empty(),"settled":true,"failure":failure}));
        std::fs::write(
            root.join("admission-races.json"),
            serde_json::to_vec_pretty(&races).unwrap(),
        )
        .unwrap();
    }
    // The unchanged two winning-order obligations are asserted across these
    // actual isolated race installations by the owned child runner above.
    if let Phase::Tasks(scenario) = phase {
        tasks::check(
            &resources, &context, &caller, &principal, &request, &calls, scenario,
        )
        .await;
        // Task revocation fixtures exercised an owner epoch change. A new fixture
        // session on the same runtime is explicit; the earlier caller stays stale.
        assert!(
            caller.verify().await.is_err(),
            "task owner ABA never revives the original session capture"
        );
        let session = store
            .identity()
            .issue_session(
                "owner",
                kanto_runtime::storage::unix_timestamp().unwrap() as i64,
            )
            .await
            .unwrap();
        let current_caller = kanto_runtime::identity::caller::AuthenticatedCaller::from_session(
            resources.clone(),
            session.token,
        )
        .await
        .unwrap();
        assert!(current_caller.runtime_matches(&resources));
        current_caller.verify().await.unwrap();
    }
    if let Phase::Receipt(scenario) = phase {
        // Independent write-fault intentions cannot borrow a timed-out task's
        // held account capacity, nor clear uncertain pressure between faults.
        receipt_faults::check(
            &store.database,
            &context,
            &calls,
            &request,
            &agent_id,
            scenario,
        )
        .await;
    }
    std::fs::write(
        root.join("all-provider-requests.json"),
        serde_json::to_vec_pretty(&*calls.lock().unwrap()).unwrap(),
    )
    .unwrap();
    assert!(resources
        .shutdown_owned_work(std::time::Duration::from_secs(5))
        .await
        .clean());
    provider.abort();
    let _ = provider.await;
    if phase == Phase::Complete {
        store.database.sqlite_pool().unwrap().close().await;
        // The caller is already authenticated. The closed pool must fail inside the
        // route's chat authorization, before worker inspection reads the root.
        let (mut parts, ()) = axum::http::Request::new(()).into_parts();
        parts.extensions.insert(resources.clone());
        parts.extensions.insert(principal.clone());
        let unavailable = dioxus::fullstack::FullstackContext::new(parts)
            .scope(super::inspect_workers(chat))
            .await
            .unwrap_err();
        let super::ServerFnError::ServerError { code, .. } = unavailable else {
            panic!("worker storage failure must have an HTTP status");
        };
        assert_eq!(code, 503);
    }
    races
}

// The app's own chat-title request. The scripted providers here answer it with
// plain text and do not count it as one of their scripted turns.
fn is_title_request(body: &Value) -> bool {
    body["messages"]
        .as_array()
        .and_then(|messages| messages.iter().rev().find(|m| m["role"] == "user"))
        .and_then(|m| m["content"].as_str())
        .is_some_and(|content| content.starts_with("Write a title"))
}

// A plain-text answer to the title request.
fn title_stream() -> String {
    let answer =
        json!({"choices":[{"index":0,"delta":{"content":"Fixture chat."},"finish_reason":null}]});
    let finish = json!({"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]});
    format!("data: {answer}\n\ndata: {finish}\n\ndata: [DONE]\n\n")
}
