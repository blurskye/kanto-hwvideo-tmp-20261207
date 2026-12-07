//! Disposable canonical storage + real loopback WebSocket + native run owner.
//! No paid inference, success guard callback or alternate tool loop.
use super::*;
use crate::accepted_fixture;
use crate::{
    providers::{
        accounts::{observation::Observation, ProviderAccount},
        inference::session::Pool,
    },
    storage::db::test_support::Fixture,
};
use futures_util::{SinkExt, StreamExt};
use kanto_contracts::providers::{
    catalog::{CapabilityStatus, ModelProtocol},
    usage::ProviderUsage,
};
use serde_json::{json, Value};
use tokio_tungstenite::tungstenite::Message;

// Existing media-loop fixtures require an accepted start; refusal behavior is
// exercised directly through the typed domain entry points below.
async fn start(
    resources: &RuntimeResources,
    caller: AuthenticatedCaller,
    intent: StartCall,
) -> anyhow::Result<CallView> {
    match super::start(resources, caller, intent).await? {
        CallStart::Accepted(view) => Ok(view),
        CallStart::Refused { message, .. } => anyhow::bail!(message),
    }
}
async fn view(
    resources: &RuntimeResources,
    caller: &AuthenticatedCaller,
    id: &str,
) -> anyhow::Result<CallView> {
    match super::view(resources, caller, id).await? {
        CallStart::Accepted(view) => Ok(view),
        CallStart::Refused { message, .. } => anyhow::bail!(message),
    }
}

struct Harness {
    fixture: Fixture,
    resources: RuntimeResources,
    caller: AuthenticatedCaller,
    intent: StartCall,
    frames: Arc<std::sync::Mutex<Vec<Value>>>,
    server: tokio::task::JoinHandle<()>,
    connections: Arc<std::sync::atomic::AtomicUsize>,
    worker_ready: Arc<tokio::sync::Notify>,
    worker_gate: Arc<tokio::sync::Notify>,
}
impl Harness {
    async fn open(cancel: bool, ask: bool) -> Self {
        Self::open_mode(cancel, ask, false).await
    }
    async fn open_mode(cancel: bool, ask: bool, worker: bool) -> Self {
        let fixture = Fixture::sqlite().await;
        let store = crate::storage::installed::DurableStore::from_test_database(
            fixture.database.clone(),
            fixture.root.clone(),
        );
        store
            .identity()
            .create_initial_admin("owner", "owner", "fixture", 1)
            .await
            .unwrap();
        let resources = RuntimeResources::from_store(store, &fixture.root).unwrap();
        let caller = crate::identity::caller::test_support::caller(&resources, "owner")
            .await
            .unwrap();
        let now = crate::providers::usage_reporting::now();
        crate::configuration::network::NetworkSettings::new(
            fixture.database.clone(),
            resources.credentials.clone(),
        )
        .save(
            &caller,
            kanto_contracts::network_settings::SaveNetworkSettingsRequest {
                expected_revision: 0,
                configuration: kanto_contracts::network_settings::NetworkConfiguration {
                    default_egress: kanto_contracts::network_settings::EgressBinding::Direct,
                    ..Default::default()
                },
            },
        )
        .await
        .unwrap();
        let account = ProviderAccount {
            region: String::new(),
            method: String::new(),
            id: "exact-realtime".into(),
            provider_id: "openai".into(),
            label: "Exact realtime fixture".into(),
            enabled: true,
            credential_present: true,
        };
        crate::credentials::service::upsert_account(
            &fixture.database,
            &resources.credentials,
            &account,
            Some("fixture-secret"),
            now,
        )
        .await
        .unwrap();
        crate::storage::db::queries::providers::claim_account_scope(
            &fixture.database,
            "owner",
            &account.id,
        )
        .await
        .unwrap();
        let mut model = crate::providers::discovery::parse_openai_catalog(
            &json!({"data":[{"id":"gpt-realtime"}]}),
            "https://api.openai.com/v1/responses",
            ModelProtocol::OpenAiResponses,
        )
        .unwrap()
        .remove(0);
        model.operations = vec![
            crate::providers::ProviderOperation::Conversation,
            crate::providers::ProviderOperation::Realtime,
        ];
        model.supports_forced_tool_choice = true;
        // These aggregate text rates cannot price a mixed audio/text response.
        model.metadata["cost"] = json!({"input":4.0,"output":16.0});
        model.capabilities.context_window = CapabilityStatus::available(32768);
        model.capabilities.max_input_tokens = CapabilityStatus::available(28672);
        model.capabilities.max_output_tokens = CapabilityStatus::available(4096);
        model.capabilities.input_modalities =
            CapabilityStatus::available(vec!["text".into(), "audio".into()]);
        model.capabilities.output_modalities =
            CapabilityStatus::available(vec!["text".into(), "audio".into()]);
        let observation = Observation {
            model_revision: 0,
            models: vec![model],
            usage: ProviderUsage {
                subscription_quota: kanto_contracts::providers::quota::Status::Unavailable,
                payg: kanto_contracts::providers::payg::Status::Unavailable,
            },
            cached_at: now,
            account_label: None,
        };
        crate::storage::db::queries::providers::publish_account_observation(
            &fixture.database,
            "owner",
            &account.id,
            &serde_json::to_string(&observation).unwrap(),
            0,
            true,
        )
        .await
        .unwrap();
        accepted_fixture::consent(&resources, &caller, 8, 8, 120).await;
        let mut configuration =
            crate::configuration::service::load(&fixture.database, caller.principal())
                .await
                .unwrap();
        // These fixtures drive direct tool calls; the default codemode is Only.
        configuration.preferences.model_rules.all.codemode =
            Some(kanto_contracts::configuration::Codemode::Off);
        if worker {
            configuration.preferences.subagents_enabled = true;
            configuration
                .agents
                .push(kanto_contracts::configuration::StoredAgent {
                    tools: None,
                    id: "voice-worker".into(),
                    name: "Voice worker".into(),
                    is_main_agent: false,
                    is_subagent: true,
                    description: "Native realtime worker".into(),
                    icon: String::new(),
                    provider: String::new(),
                    model: String::new(),
                    default_thinking_variant: "Default".into(),
                    prompt: String::new(),
                    tail: None,
                    model_selection: None,
                });
        }
        crate::configuration::service::save_verified(&resources, &caller, configuration)
            .await
            .unwrap();
        let folder = fixture.root.join("voice-project");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("voice.txt"), "native realtime tool result").unwrap();
        let directory = crate::projects::Projects::new(fixture.database.clone())
            .register(caller.principal(), folder.to_str().unwrap())
            .await
            .unwrap();
        if worker {
            // Workers inherit an actual selected project or scratch workspace,
            // not a prepared directory grant without project membership.
            crate::projects::selection::select(
                &fixture.database,
                caller.principal(),
                kanto_contracts::projects::ProjectTarget::Registered(directory.id.clone()),
                Some(1),
            )
            .await
            .unwrap();
        }
        let before =
            crate::configuration::media_settings::load(&fixture.database, caller.principal())
                .await
                .unwrap();
        let mut settings = before.settings;
        settings.privacy.allow_microphone = true;
        settings.privacy.allow_provider_upload = true;
        settings.selections.realtime = Some(ModelSelection::Direct {
            provider_id: "openai".into(),
            account_id: account.id,
            model_id: "gpt-realtime".into(),
            protocol: ModelProtocol::OpenAiResponses,
        });
        crate::configuration::media_settings::save(
            &caller,
            kanto_contracts::media_settings::SaveMediaSettings {
                expected_revision: before.revision,
                settings,
            },
        )
        .await
        .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        resources.handles.provider_sessions.1.test_endpoint(format!(
            "ws://{}/v1/realtime",
            listener.local_addr().unwrap()
        ));
        let frames = Arc::new(std::sync::Mutex::new(Vec::new()));
        let received = frames.clone();
        let connections = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let accepted = connections.clone();
        let worker_ready = Arc::new(tokio::sync::Notify::new());
        let ready = worker_ready.clone();
        let worker_gate = Arc::new(tokio::sync::Notify::new());
        let gate = worker_gate.clone();
        let server = tokio::spawn(async move {
            let mut response_index = 0;
            loop {
                let (socket, _) = listener.accept().await.unwrap();
                accepted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let mut socket=tokio_tungstenite::accept_hdr_async(socket,|request:&tokio_tungstenite::tungstenite::handshake::server::Request,response:tokio_tungstenite::tungstenite::handshake::server::Response|{
                    assert_eq!(request.uri().query(),Some("model=gpt-realtime"));
                    assert_eq!(request.headers()["authorization"],"Bearer fixture-secret");Ok(response)
                }).await.unwrap();
                while let Some(Ok(Message::Text(text))) = socket.next().await {
                    let value: Value = serde_json::from_str(&text).unwrap();
                    received.lock().unwrap().push(value.clone());
                    match value["type"].as_str().unwrap() {
                        "session.update"=>socket.send(Message::Text(json!({"type":"session.updated","session":{"model":"gpt-realtime"}}).to_string().into())).await.unwrap(),
                        "response.create"=>{
                            assert_eq!(value["response"]["conversation"],"none");
                            assert!(!value["response"]["tools"].as_array().unwrap().is_empty());
                            response_index+=1;
                            let id=format!("resp_{response_index}");
                            let is_worker=value["response"]["input"].as_array().unwrap().iter().any(|item|item["content"].as_array().is_some_and(|parts|parts.iter().any(|part|part["text"].as_str()==Some("VOICE-WORKER-ONLY"))));
                            if is_worker {
                                assert_eq!(value["response"]["output_modalities"],json!(["text"]));
                                assert!(!value["response"]["input"].to_string().contains("input_audio"));
                                ready.notify_one();gate.notified().await;
                                socket.send(Message::Text(json!({"type":"response.created","response":{"id":id}}).to_string().into())).await.unwrap();
                                socket.send(Message::Text(json!({"type":"response.output_text.delta","response_id":id,"delta":"VOICE-WORKER-REPORT"}).to_string().into())).await.unwrap();
                                socket.send(Message::Text(json!({"type":"response.done","response":{"id":id,"status":"completed","output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":"VOICE-WORKER-REPORT"}]}],"usage":{"input_tokens":100,"output_tokens":20}}}).to_string().into())).await.unwrap();
                                continue;
                            }
                            socket.send(Message::Text(json!({"type":"response.created","response":{"id":id}}).to_string().into())).await.unwrap();
                            // This event must never dispatch a tool by itself.
                            socket.send(Message::Text(json!({"type":"response.function_call_arguments.done","response_id":id,"call_id":"uncommitted","name":"file_read","arguments":"{\"path\":\"never.txt\"}"}).to_string().into())).await.unwrap();
                            if cancel && response_index==1{continue;}
                            let output=if response_index==1 {
                                let mut output=vec![json!({"type":"function_call","status":"completed","call_id":"read_voice","name":"file_read","arguments":"{\"path\":\"voice.txt\"}"})];
                                if worker {output.push(json!({"type":"function_call","status":"completed","call_id":"background_voice_worker","name":"subagent_start","arguments":json!({"agent_id":"voice-worker","task":"VOICE-WORKER-ONLY","background":true}).to_string()}));}
                                if ask {output.push(json!({"type":"function_call","status":"completed","call_id":"ask_after_end","name":"ask_user","arguments":json!({"questions":[{"question":"Continue after hang-up?","options":[{"label":"Continue"},{"label":"Pause"}]}]}).to_string()}));}
                                json!(output)
                            }else{
                                if !cancel {assert!(value["response"]["input"].as_array().unwrap().iter().any(|item|item["type"]=="function_call_output" && item["call_id"]=="read_voice" && item["output"].as_str().unwrap_or("").contains("native realtime tool result")));}
                                socket.send(Message::Text(json!({"type":"response.output_audio_transcript.delta","response_id":id,"delta":"Read the file."}).to_string().into())).await.unwrap();json!([{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Read the file."}]}])
                            };
                            socket.send(Message::Text(json!({"type":"response.done","response":{"id":id,"status":"completed","output":output,"usage":{"input_tokens":100,"output_tokens":20}}}).to_string().into())).await.unwrap();
                        },
                        "response.cancel"=>{
                            socket.send(Message::Text(json!({"type":"response.done","response":{"id":value["response_id"],"status":"cancelled","output":[{"type":"function_call","status":"completed","call_id":"cancelled_tool","name":"file_read","arguments":"{\"path\":\"never.txt\"}"}],"usage":{"input_tokens":50,"output_tokens":5}}}).to_string().into())).await.unwrap();
                        },_=>{},
                    }
                }
            }
        });
        Self {
            fixture,
            resources,
            caller,
            intent: StartCall {
                operation_id: uuid::Uuid::new_v4().to_string(),
                chat_id: 1,
                agent_id: None,
                access_scope: kanto_contracts::runs::access::AccessScope::WorkspaceWrite,
                project_directory_id: Some(directory.id),
                transcribe: false,
            },
            frames,
            server,
            connections,
            worker_ready,
            worker_gate,
        }
    }
    async fn microphone(&self, enabled: bool) {
        let current = crate::configuration::media_settings::load(
            &self.fixture.database,
            self.caller.principal(),
        )
        .await
        .unwrap();
        let mut settings = current.settings;
        settings.privacy.allow_microphone = enabled;
        crate::configuration::media_settings::save(
            &self.caller,
            kanto_contracts::media_settings::SaveMediaSettings {
                expected_revision: current.revision,
                settings,
            },
        )
        .await
        .unwrap();
    }
    fn upload(&self, call: &str) -> VoiceTurnUpload {
        VoiceTurnUpload {
            call_id: call.into(),
            turn: 1,
            pcm16_b64: STANDARD.encode(vec![0; 4800]),
        }
    }
    async fn queued_voice(&self, call: &CallView, run: &str) -> VoiceTurnReceipt {
        let session = self
            .resources
            .handles
            .provider_sessions
            .1
            .get(&call.id, "owner")
            .unwrap();
        let pcm: Arc<[u8]> = Arc::from(vec![0u8; 4800]);
        self.resources
            .handles
            .provider_sessions
            .1
            .add_pcm(&session, 1, pcm.clone())
            .unwrap();
        let hash = data_encoding::HEXLOWER.encode(&Sha256::digest(&pcm));
        let context = self
            .resources
            .run_context()
            .with_authenticated_admission(self.caller.clone());
        let selection = ModelSelection::Direct {
            provider_id: call.provider_id.clone(),
            account_id: call.account_id.clone(),
            model_id: call.model.clone(),
            protocol: ModelProtocol::OpenAiResponses,
        };
        let mut prepared = admission::prepare_agent_chat(
            &self.fixture.database,
            &self.resources.data_dir,
            &self.resources.credential_store,
            &self.resources.credentials,
            &self.resources.handles,
            self.caller.principal(),
            make_intent(
                &self.intent,
                selection,
                "Voice message (0.1 s) · not transcribed".into(),
            ),
            AdmissionScope::Conversation,
        )
        .await
        .unwrap();
        prepared.request.voice_call = Some(call.id.clone());
        prepared.request.voice_input = Some(VoiceInput {
            turn: 1,
            duration_ms: 100,
            sha256: hash,
        });
        let admitted = admission::persist_queued_chat_fixture(
            &context,
            self.caller.principal(),
            prepared,
            run,
        )
        .await
        .unwrap();
        VoiceTurnReceipt {
            turn: 1,
            run_id: admitted.run_id,
            steering: false,
        }
    }
    async fn question(&self, run: &str) -> kanto_contracts::runs::questions::PendingQuestion {
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if let Some(question) = crate::storage::db::queries::runs::questions::for_call(
                    &self.fixture.database,
                    run,
                    "ask_after_end",
                )
                .await
                .unwrap()
                {
                    break question;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .unwrap()
    }
    async fn answer(&self, question: kanto_contracts::runs::questions::PendingQuestion) {
        crate::runs::questions::answer(
            &self.resources,
            &self.caller,
            kanto_contracts::runs::questions::AnswerQuestion {
                question_id: question.id,
                answers: vec![vec!["Continue".into()]],
            },
        )
        .await
        .unwrap();
    }
    fn connects(&self) -> usize {
        self.connections.load(std::sync::atomic::Ordering::SeqCst)
    }
    async fn terminal(&self, run: &str) {
        tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                if crate::runs::lifecycle::status(&self.fixture.database, run)
                    .await
                    .unwrap()
                    .is_some_and(crate::runs::lifecycle::is_terminal)
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .unwrap();
    }
    async fn shutdown(self) {
        let report = self
            .resources
            .handles
            .lifecycle
            .shutdown(Duration::from_secs(3))
            .await;
        assert!(report.clean(), "{report:?}");
        self.server.abort();
        let _ = self.server.await;
    }
}
#[tokio::test]
async fn withdrawn_upload_consent_refuses_new_turns_and_unsent_audio_after_hangup() {
    let h = Harness::open(false, false).await;
    let call = start(&h.resources, h.caller.clone(), h.intent.clone())
        .await
        .unwrap();
    let queued = h.queued_voice(&call, "voice-consent-withdrawn").await;
    let mut settings = crate::configuration::media_settings::load(
        &h.resources.store.database,
        h.caller.principal(),
    )
    .await
    .unwrap();
    settings.settings.privacy.allow_provider_upload = false;
    crate::configuration::media_settings::save(
        &h.caller,
        kanto_contracts::media_settings::SaveMediaSettings {
            expected_revision: settings.revision,
            settings: settings.settings,
        },
    )
    .await
    .unwrap();
    let mut upload = h.upload(&call.id);
    upload.turn += 1;
    let error = turn(&h.resources, h.caller.clone(), upload)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("provider audio upload"));
    let count: i64 = sqlx::query_scalar("select count(*) from conversation_voice_turns")
        .fetch_one(h.resources.store.database.sqlite_pool().unwrap())
        .await
        .unwrap();
    assert_eq!(count, 1);

    end(&h.resources, &h.caller, &call.id).await.unwrap();
    let context = h
        .resources
        .run_context()
        .with_authenticated_admission(h.caller.clone());
    crate::tasks::dispatch::tick(&context, 0, 0, &mut 0, &mut 0)
        .await
        .unwrap();
    h.terminal(&queued.run_id).await;
    let states: Vec<String> =
        sqlx::query_scalar("select state from provider_route_reservations where run_id=$1")
            .bind(&queued.run_id)
            .fetch_all(h.resources.store.database.sqlite_pool().unwrap())
            .await
            .unwrap();
    assert_eq!(states, ["not_sent"]);
    assert!(!h
        .frames
        .lock()
        .unwrap()
        .iter()
        .any(|frame| frame["type"] == "response.create"));
    drop(context);
    h.shutdown().await;
}

#[tokio::test]
async fn native_tool_loop_and_turn_receipt_are_not_replayed() {
    let h = Harness::open(false, false).await;
    let call = start(&h.resources, h.caller.clone(), h.intent.clone())
        .await
        .unwrap();
    let receipt = turn(&h.resources, h.caller.clone(), h.upload(&call.id))
        .await
        .unwrap();
    let repeated = turn(&h.resources, h.caller.clone(), h.upload(&call.id))
        .await
        .unwrap();
    assert_eq!(receipt, repeated);
    h.terminal(&receipt.run_id).await;
    let rows = crate::storage::db::queries::conversations::load_chat(&h.fixture.database, 1)
        .await
        .unwrap();
    assert!(rows.iter().any(|row| row.role == "tool"
        && row.tool_name.as_deref() == Some("file_read")
        && row.content.contains("native realtime tool result")));
    assert!(!rows.iter().any(|row| row.content.contains("never.txt")));
    assert_eq!(
        h.frames
            .lock()
            .unwrap()
            .iter()
            .filter(|v| v["type"] == "response.create")
            .count(),
        2
    );
    let usage = crate::runs::usage::load_chat_context_usage(&h.fixture.database, 1)
        .await
        .unwrap()
        .unwrap();
    assert_eq!((usage.input_tokens, usage.output_tokens), (100, 20));
    assert_eq!((usage.input_cost, usage.output_cost), (None, None));
    let count: i64 = sqlx::query_scalar("select count(*) from conversation_voice_turns")
        .fetch_one(h.fixture.database.sqlite_pool().expect("sqlite fixture"))
        .await
        .unwrap();
    assert_eq!(count, 1);
    let mut altered = h.upload(&call.id);
    altered.pcm16_b64 = STANDARD.encode(vec![1; 4800]);
    assert!(turn(&h.resources, h.caller.clone(), altered).await.is_err());
    h.shutdown().await;
}

#[tokio::test]
async fn revoked_project_after_generation_claim_sends_no_response_frame() {
    let h = Harness::open(false, false).await;
    let call = start(&h.resources, h.caller.clone(), h.intent.clone())
        .await
        .unwrap();
    let session = h
        .resources
        .handles
        .provider_sessions
        .1
        .get(&call.id, "owner")
        .unwrap();
    let gate = Arc::new(realtime::session::SendGate::default());
    *session.before_generation_send.lock().unwrap() = Some(gate.clone());
    let receipt = turn(&h.resources, h.caller.clone(), h.upload(&call.id))
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), gate.ready.notified())
        .await
        .unwrap();
    crate::storage::db::queries::identity::fixture_tool_visibility_subjects(&h.fixture.database)
        .await
        .unwrap();
    crate::storage::db::queries::settings_fixtures::transfer_project(
        &h.fixture.database,
        h.intent.project_directory_id.as_deref().unwrap(),
        "owner-b",
    )
    .await;
    gate.release.notify_one();
    h.terminal(&receipt.run_id).await;
    assert!(!h
        .frames
        .lock()
        .unwrap()
        .iter()
        .any(|v| v["type"] == "response.create"));
    h.shutdown().await;
}
#[tokio::test]
async fn interruption_discards_completed_tools_in_cancelled_output() {
    let h = Harness::open(true, false).await;
    let call = start(&h.resources, h.caller.clone(), h.intent.clone())
        .await
        .unwrap();
    let receipt = turn(&h.resources, h.caller.clone(), h.upload(&call.id))
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if h.frames
                .lock()
                .unwrap()
                .iter()
                .any(|v| v["type"] == "response.create")
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
    // Turn 1 was admitted, so its press is closed. The press that interrupts it is turn 2.
    interrupt(&h.resources, &h.caller, &call.id, 2)
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if h.frames
                .lock()
                .unwrap()
                .iter()
                .any(|v| v["type"] == "response.cancel")
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
    release(&h.resources, &h.caller, &call.id, 2).await.unwrap();
    h.terminal(&receipt.run_id).await;
    assert!(h
        .frames
        .lock()
        .unwrap()
        .iter()
        .any(|v| v["type"] == "response.cancel"));
    let count: i64 = sqlx::query_scalar(
        "select count(*) from messages where role='tool' and tool_name='file_read'",
    )
    .fetch_one(h.fixture.database.sqlite_pool().expect("sqlite fixture"))
    .await
    .unwrap();
    assert_eq!(count, 0);
    h.shutdown().await;
}
#[tokio::test]
async fn typed_run_refusal_origin_fence_and_restart_end_without_audio_replay() {
    use crate::storage::db::queries::providers::usage_reporting::tests as usage;
    use kanto_contracts::providers::usage::reporting::Outcome;

    let h = Harness::open(false, false).await;
    let call = start(&h.resources, h.caller.clone(), h.intent.clone())
        .await
        .unwrap();
    let other = crate::identity::caller::test_support::caller(&h.resources, "owner")
        .await
        .unwrap();
    assert!(subscribe(&h.resources, &other, &call.id).await.is_err());
    crate::storage::db::queries::runs::submissions::fixture::insert_agent_run(
        &h.fixture.database,
        "typed-busy",
        1,
        "{}",
    )
    .await
    .unwrap();
    for number in 1..=20 {
        let mut upload = h.upload(&call.id);
        upload.turn = number;
        let error = turn(&h.resources, h.caller.clone(), upload)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("typed run"));
        release(&h.resources, &h.caller, &call.id, number)
            .await
            .unwrap();
        let session = sessions(&h.resources).get(&call.id, "owner").unwrap();
        assert!(session.turns.lock().unwrap().is_empty());
    }
    sqlx::query("update agent_runs set lifecycle_status='completed' where id='typed-busy'")
        .execute(h.fixture.database.sqlite_pool().unwrap())
        .await
        .unwrap();
    let mut upload = h.upload(&call.id);
    upload.turn = 21;
    let accepted = turn(&h.resources, h.caller.clone(), upload).await.unwrap();
    release(&h.resources, &h.caller, &call.id, 21)
        .await
        .unwrap();
    let session = sessions(&h.resources).get(&call.id, "owner").unwrap();
    assert!(session.turns.lock().unwrap().contains_key(&21));
    h.terminal(&accepted.run_id).await;
    assert_eq!(
        h.frames
            .lock()
            .unwrap()
            .iter()
            .filter(|v| v["type"] == "response.create")
            .count(),
        2
    );
    let database = &h.fixture.database;
    let pool = database.sqlite_pool().unwrap();
    sqlx::query("update conversation_voice_turns set transcription_state='dispatching' where call_id=$1 and turn=21")
        .bind(&call.id)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("insert into conversation_voice_turns(call_id,turn,sha256,duration_ms,run_id,steering,transcription_state)
        select call_id,22,sha256,duration_ms,run_id,steering,'dispatching'
        from conversation_voice_turns where call_id=$1 and turn=21")
        .bind(&call.id)
        .execute(pool)
        .await
        .unwrap();

    let corrupt = format!("voice-asr-{}-21", call.id);
    let valid = format!("voice-asr-{}-22", call.id);
    for id in [&corrupt, &valid] {
        let mut attempt = usage::attempt(id, id, &call.account_id);
        attempt.route.provider_id = call.provider_id.clone();
        attempt.operation = "transcription".into();
        assert!(usage::insert_attempt(database, "owner", &attempt)
            .await
            .unwrap());
    }
    sqlx::query("update provider_usage_attempts set revision=1 where attempt_id=$1")
        .bind(&corrupt)
        .execute(pool)
        .await
        .unwrap();

    recover(database).await.unwrap();
    let states: Vec<String> = sqlx::query_scalar(
        "select transcription_state from conversation_voice_turns
         where call_id=$1 and turn in (21,22) order by turn",
    )
    .bind(&call.id)
    .fetch_all(pool)
    .await
    .unwrap();
    assert_eq!(states, ["unknown", "unknown"]);
    let settled = usage::attempt_stored(database, "owner", &valid)
        .await
        .unwrap()
        .unwrap();
    assert_eq!((settled.revision, settled.outcome), (1, Outcome::Unknown));
    let untouched = usage::attempt_stored(database, "owner", &corrupt)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (untouched.revision, untouched.outcome),
        (0, Outcome::Pending)
    );

    let ended = view(&h.resources, &h.caller, &call.id).await.unwrap();
    assert_eq!(ended.end_reason, Some(CallEndReason::RuntimeRestarted));
    let fresh = Pool::default();
    assert!(fresh.1.get(&call.id, "owner").is_err());
    h.shutdown().await;
}

#[tokio::test]
async fn hangup_preserves_ask_user_and_continues_on_exact_text_only_realtime_socket() {
    for allow_upload in [true, false] {
        assert_hangup_continuation(allow_upload).await;
    }
}

async fn assert_hangup_continuation(allow_upload: bool) {
    let h = Harness::open(false, true).await;
    let call = start(&h.resources, h.caller.clone(), h.intent.clone())
        .await
        .unwrap();
    let receipt = turn(&h.resources, h.caller.clone(), h.upload(&call.id))
        .await
        .unwrap();
    let question = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(question) = crate::storage::db::queries::runs::questions::for_call(
                &h.fixture.database,
                &receipt.run_id,
                "ask_after_end",
            )
            .await
            .unwrap()
            {
                break question;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
    let ended = end(&h.resources, &h.caller, &call.id).await.unwrap();
    assert_eq!(ended.end_reason, Some(CallEndReason::HangUp));
    if !allow_upload {
        let mut settings = crate::configuration::media_settings::load(
            &h.resources.store.database,
            h.caller.principal(),
        )
        .await
        .unwrap();
        settings.settings.privacy.allow_provider_upload = false;
        crate::configuration::media_settings::save(
            &h.caller,
            kanto_contracts::media_settings::SaveMediaSettings {
                expected_revision: settings.revision,
                settings: settings.settings,
            },
        )
        .await
        .unwrap();
    }
    crate::runs::questions::answer(
        &h.resources,
        &h.caller,
        kanto_contracts::runs::questions::AnswerQuestion {
            question_id: question.id,
            answers: vec![vec!["Continue".into()]],
        },
    )
    .await
    .unwrap();
    h.terminal(&receipt.run_id).await;
    let frames = h.frames.lock().unwrap().clone();
    assert_eq!(
        frames
            .iter()
            .filter(|v| v["type"] == "session.update")
            .count(),
        2
    );
    let response = frames
        .iter()
        .filter(|v| v["type"] == "response.create")
        .last()
        .unwrap();
    assert_eq!(response["response"]["output_modalities"], json!(["text"]));
    assert!(response["response"]["input"]
        .as_array()
        .unwrap()
        .iter()
        .any(|item| item["type"] == "function_call_output" && item["call_id"] == "ask_after_end"));
    let input = response["response"]["input"].to_string();
    assert_eq!(input.contains("input_audio"), allow_upload);
    if !allow_upload {
        assert!(input.contains("audio expired after the call"));
    }
    assert!(response["response"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .any(|tool| tool["name"] == "file_read"));
    assert!(frames
        .iter()
        .filter(|v| v["type"] == "session.update")
        .last()
        .unwrap()["session"]["audio"]["input"]["transcription"]
        .is_null());
    h.shutdown().await;
}
#[tokio::test]
async fn stopping_native_run_drops_tools_and_does_not_start_another_generation() {
    let h = Harness::open(true, false).await;
    let call = start(&h.resources, h.caller.clone(), h.intent.clone())
        .await
        .unwrap();
    let receipt = turn(&h.resources, h.caller.clone(), h.upload(&call.id))
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if h.frames
                .lock()
                .unwrap()
                .iter()
                .any(|v| v["type"] == "response.create")
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
    crate::runs::cancellation::request_cancellation(&h.fixture.database, &receipt.run_id)
        .await
        .unwrap();
    h.terminal(&receipt.run_id).await;
    assert_eq!(
        h.frames
            .lock()
            .unwrap()
            .iter()
            .filter(|v| v["type"] == "response.create")
            .count(),
        1
    );
    let count: i64 = sqlx::query_scalar(
        "select count(*) from messages where role='tool' and tool_name='file_read'",
    )
    .fetch_one(h.fixture.database.sqlite_pool().expect("sqlite fixture"))
    .await
    .unwrap();
    assert_eq!(count, 0);
    h.shutdown().await;
}

#[tokio::test]
async fn release_after_aborted_capture_admits_no_turn_and_unholds_next_response() {
    let h = Harness::open(false, false).await;
    let call = start(&h.resources, h.caller.clone(), h.intent.clone())
        .await
        .unwrap();
    interrupt(&h.resources, &h.caller, &call.id, 1)
        .await
        .unwrap();
    release(&h.resources, &h.caller, &call.id, 1).await.unwrap();
    let count: i64 = sqlx::query_scalar("select count(*) from conversation_voice_turns")
        .fetch_one(h.fixture.database.sqlite_pool().expect("sqlite fixture"))
        .await
        .unwrap();
    assert_eq!(count, 0);
    assert!(!h
        .frames
        .lock()
        .unwrap()
        .iter()
        .any(|v| v["type"] == "response.create"));
    let receipt = turn(&h.resources, h.caller.clone(), h.upload(&call.id))
        .await
        .unwrap();
    h.terminal(&receipt.run_id).await;
    assert!(!h
        .frames
        .lock()
        .unwrap()
        .iter()
        .any(|v| v["type"] == "response.cancel"));
    assert_eq!(
        h.frames
            .lock()
            .unwrap()
            .iter()
            .filter(|v| v["type"] == "response.create")
            .count(),
        2
    );
    h.shutdown().await;
}

#[tokio::test]
async fn voice_release_commits_steering_before_cancelled_turn_closes() {
    let h = Harness::open(true, false).await;
    let call = start(&h.resources, h.caller.clone(), h.intent.clone())
        .await
        .unwrap();
    let first = turn(&h.resources, h.caller.clone(), h.upload(&call.id))
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if h.frames
                .lock()
                .unwrap()
                .iter()
                .any(|v| v["type"] == "response.create")
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
    // Turn 1 was admitted, so its press is closed. The press that interrupts it is turn 2.
    interrupt(&h.resources, &h.caller, &call.id, 2)
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if h.frames
                .lock()
                .unwrap()
                .iter()
                .any(|v| v["type"] == "response.cancel")
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
    let next = VoiceTurnUpload {
        call_id: call.id.clone(),
        turn: 2,
        pcm16_b64: STANDARD.encode(vec![1; 4800]),
    };
    let second = turn(&h.resources, h.caller.clone(), next).await.unwrap();
    assert!(second.steering);
    assert_eq!(second.run_id, first.run_id);
    h.terminal(&first.run_id).await;
    assert_eq!(
        crate::runs::lifecycle::status(&h.fixture.database, &first.run_id)
            .await
            .unwrap(),
        Some(kanto_contracts::runs::RunLifecycleState::Completed)
    );
    let applied: i64 = sqlx::query_scalar(
        "select count(*) from conversation_voice_turns t join worker_steering s on s.run_id=t.run_id and s.sequence=t.steering_sequence where t.call_id=$1 and t.run_id=$2 and t.turn=2 and t.steering=1 and t.message_id=s.applied_message_id",
    )
    .bind(&call.id)
    .bind(&first.run_id)
    .fetch_one(h.fixture.database.sqlite_pool().expect("sqlite fixture"))
    .await
    .unwrap();
    assert_eq!(applied, 1);
    let frames = h.frames.lock().unwrap().clone();
    assert_eq!(
        frames
            .iter()
            .filter(|v| v["type"] == "response.create")
            .count(),
        2
    );
    let last = frames
        .iter()
        .filter(|v| v["type"] == "response.create")
        .last()
        .unwrap();
    let audio_count = last["response"]["input"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|item| item["content"].as_array().into_iter().flatten())
        .filter(|part| part["type"] == "input_audio")
        .count();
    assert_eq!(audio_count, 2);
    let tools: i64 = sqlx::query_scalar(
        "select count(*) from messages where role='tool' and tool_name='file_read'",
    )
    .fetch_one(h.fixture.database.sqlite_pool().expect("sqlite fixture"))
    .await
    .unwrap();
    assert_eq!(tools, 0);
    h.shutdown().await;
}

#[tokio::test]
async fn lost_start_ack_reconciles_exact_intent_origin_and_never_reopens_after_restart() {
    let h = Harness::open(false, false).await;
    let call = start(&h.resources, h.caller.clone(), h.intent.clone())
        .await
        .unwrap();
    assert_eq!(call.id, h.intent.operation_id);
    let retry = start(&h.resources, h.caller.clone(), h.intent.clone())
        .await
        .unwrap();
    assert_eq!(retry, call);
    assert_eq!(
        view(&h.resources, &h.caller, &h.intent.operation_id)
            .await
            .unwrap(),
        call
    );
    let mut altered = h.intent.clone();
    altered.transcribe = true;
    assert!(start(&h.resources, h.caller.clone(), altered)
        .await
        .is_err());
    let other = crate::identity::caller::test_support::caller(&h.resources, "owner")
        .await
        .unwrap();
    assert!(start(&h.resources, other.clone(), h.intent.clone())
        .await
        .is_err());
    assert!(view(&h.resources, &other, &call.id).await.is_err());
    let db = &h.fixture.database;
    crate::storage::db::test_support::seed_user(db, "other").await;
    let malformed_chat = crate::storage::db::queries::conversations::create_chat(db, "Malformed")
        .await
        .unwrap();
    let pool = db.sqlite_pool().unwrap();
    sqlx::query("insert into conversation_calls(id,chat_id,principal_id,view_json,intent_json,intent_hash,origin_hash,state,ends_at) values('malformed',$1,'other','{','{}','intent','origin','active',100)")
        .bind(malformed_chat).execute(pool).await.unwrap();
    recover(db).await.unwrap();
    let malformed: (String, String) =
        sqlx::query_as("select state,view_json from conversation_calls where id='malformed'")
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(malformed, ("unknown".into(), "{".into()));
    let restored = start(&h.resources, h.caller.clone(), h.intent.clone())
        .await
        .unwrap();
    assert_eq!(restored.state, CallState::Ended);
    assert_eq!(restored.end_reason, Some(CallEndReason::RuntimeRestarted));
    assert_eq!(
        h.frames
            .lock()
            .unwrap()
            .iter()
            .filter(|v| v["type"] == "session.update")
            .count(),
        1
    );
    h.shutdown().await;
}

#[tokio::test]
async fn dispatcher_adopts_queued_voice_root_without_admitting_another_run() {
    let h = Harness::open(false, false).await;
    let call = start(&h.resources, h.caller.clone(), h.intent.clone())
        .await
        .unwrap();
    let queued = h.queued_voice(&call, "voice-lost-upload-ack").await;
    let unrelated: i64 =
        sqlx::query_scalar("insert into chats(title) values('Unrelated legacy') returning id")
            .fetch_one(h.fixture.database.sqlite_pool().expect("sqlite fixture"))
            .await
            .unwrap();
    crate::storage::db::queries::runs::submissions::fixture::insert_agent_run(
        &h.fixture.database,
        "unrelated-malformed-legacy",
        unrelated,
        "{",
    )
    .await
    .unwrap();
    let context = h
        .resources
        .run_context()
        .with_authenticated_admission(h.caller.clone());
    crate::tasks::dispatch::tick(&context, 0, 0, &mut 0, &mut 0)
        .await
        .unwrap();
    h.terminal(&queued.run_id).await;
    let frames = h.frames.lock().unwrap().clone();
    let first = frames
        .iter()
        .find(|event| event["type"] == "response.create")
        .unwrap();
    assert!(first["response"]["input"]
        .to_string()
        .contains("input_audio"));
    let state: String = sqlx::query_scalar(
        "select lifecycle_status from agent_runs where id='unrelated-malformed-legacy'",
    )
    .fetch_one(h.fixture.database.sqlite_pool().expect("sqlite fixture"))
    .await
    .unwrap();
    assert_eq!(state, "queued");
    let count: i64 =
        sqlx::query_scalar("select count(*) from agent_runs where id='voice-lost-upload-ack'")
            .fetch_one(h.fixture.database.sqlite_pool().expect("sqlite fixture"))
            .await
            .unwrap();
    assert_eq!(count, 1);
    drop(context);
    h.shutdown().await;
}
#[tokio::test]
async fn upload_receipt_retry_starts_same_committed_queued_voice_root() {
    let h = Harness::open(false, false).await;
    let call = start(&h.resources, h.caller.clone(), h.intent.clone())
        .await
        .unwrap();
    let queued = h.queued_voice(&call, "voice-retry-start").await;
    let retried = turn(&h.resources, h.caller.clone(), h.upload(&call.id))
        .await
        .unwrap();
    assert_eq!(retried, queued);
    h.terminal(&queued.run_id).await;
    let count: i64 =
        sqlx::query_scalar("select count(*) from conversation_voice_turns where call_id=$1")
            .bind(&call.id)
            .fetch_one(h.fixture.database.sqlite_pool().expect("sqlite fixture"))
            .await
            .unwrap();
    assert_eq!(count, 1);
    assert_eq!(
        h.frames
            .lock()
            .unwrap()
            .iter()
            .filter(|event| event["type"] == "response.create")
            .count(),
        2
    );
    h.shutdown().await;
}
#[tokio::test]
async fn restarted_queued_voice_fails_before_dial_and_releases_chat_for_new_call() {
    let mut h = Harness::open(false, false).await;
    let call = start(&h.resources, h.caller.clone(), h.intent.clone())
        .await
        .unwrap();
    let queued = h.queued_voice(&call, "voice-input-lost").await;
    end(&h.resources, &h.caller, &call.id).await.unwrap();
    let pool = Arc::new(Pool::default());
    // Keep the same fixture endpoint so a regression is observable as a TCP connect.
    let endpoint = h
        .resources
        .handles
        .provider_sessions
        .1
        .fixture_endpoint()
        .unwrap();
    pool.1.test_endpoint(endpoint);
    h.resources.handles.provider_sessions = pool;
    let connects = h.connects();
    let context = h
        .resources
        .run_context()
        .with_authenticated_admission(h.caller.clone());
    crate::tasks::dispatch::tick(&context, 0, 0, &mut 0, &mut 0)
        .await
        .unwrap();
    h.terminal(&queued.run_id).await;
    let (state, error): (String, Option<String>) =
        sqlx::query_as("select lifecycle_status,error from agent_runs where id=$1")
            .bind(&queued.run_id)
            .fetch_one(h.fixture.database.sqlite_pool().expect("sqlite fixture"))
            .await
            .unwrap();
    assert_eq!(state, "failed");
    let error = error.unwrap_or_default();
    assert!(
        error
            .to_lowercase()
            .contains("the recording was lost before the reply"),
        "{error}"
    );
    assert_eq!(h.connects(), connects);
    assert!(!h
        .frames
        .lock()
        .unwrap()
        .iter()
        .any(|event| event["type"] == "response.create"));
    drop(context);
    let mut next = h.intent.clone();
    next.operation_id = uuid::Uuid::new_v4().to_string();
    assert_eq!(
        start(&h.resources, h.caller.clone(), next)
            .await
            .unwrap()
            .state,
        CallState::Active
    );
    h.shutdown().await;
}
#[tokio::test]
async fn expired_media_ask_user_uses_frozen_route_and_honest_audio_note() {
    let h = Harness::open(false, true).await;
    let call = start(&h.resources, h.caller.clone(), h.intent.clone())
        .await
        .unwrap();
    let receipt = turn(&h.resources, h.caller.clone(), h.upload(&call.id))
        .await
        .unwrap();
    let question = h.question(&receipt.run_id).await;
    end(&h.resources, &h.caller, &call.id).await.unwrap();
    h.resources
        .handles
        .provider_sessions
        .1
        .expire_media(&call.id);
    let current =
        crate::configuration::media_settings::load(&h.fixture.database, h.caller.principal())
            .await
            .unwrap();
    let mut changed = current.settings;
    changed.selections.realtime = None;
    changed.realtime.voice = "cedar".into();
    crate::configuration::media_settings::save(
        &h.caller,
        kanto_contracts::media_settings::SaveMediaSettings {
            expected_revision: current.revision,
            settings: changed,
        },
    )
    .await
    .unwrap();
    h.answer(question).await;
    h.terminal(&receipt.run_id).await;
    let frames = h.frames.lock().unwrap().clone();
    let configuration = frames
        .iter()
        .filter(|event| event["type"] == "session.update")
        .last()
        .unwrap();
    assert_eq!(
        configuration["session"]["audio"]["output"]["voice"],
        "marin"
    );
    assert!(configuration["session"]["audio"]["input"]["transcription"].is_null());
    let response = frames
        .iter()
        .filter(|event| event["type"] == "response.create")
        .last()
        .unwrap();
    assert_eq!(response["response"]["output_modalities"], json!(["text"]));
    assert!(response["response"]["input"]
        .to_string()
        .contains("audio expired after the call"));
    assert!(!response["response"]["input"]
        .to_string()
        .contains("input_audio"));
    assert!(response["response"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .any(|tool| tool["name"] == "file_read"));
    assert_eq!(h.connects(), 2);
    h.shutdown().await;
}
#[tokio::test]
async fn revoked_project_after_media_expiry_never_dials_continuation() {
    let h = Harness::open(false, true).await;
    let call = start(&h.resources, h.caller.clone(), h.intent.clone())
        .await
        .unwrap();
    let receipt = turn(&h.resources, h.caller.clone(), h.upload(&call.id))
        .await
        .unwrap();
    let question = h.question(&receipt.run_id).await;
    end(&h.resources, &h.caller, &call.id).await.unwrap();
    h.resources
        .handles
        .provider_sessions
        .1
        .expire_media(&call.id);
    let gate = Arc::new(realtime::session::SendGate::default());
    h.resources
        .handles
        .provider_sessions
        .1
        .before_text_dial(gate.clone());
    h.answer(question).await;
    tokio::time::timeout(Duration::from_secs(10), gate.ready.notified())
        .await
        .unwrap();
    crate::storage::db::queries::identity::fixture_tool_visibility_subjects(&h.fixture.database)
        .await
        .unwrap();
    crate::storage::db::queries::settings_fixtures::transfer_project(
        &h.fixture.database,
        h.intent.project_directory_id.as_deref().unwrap(),
        "owner-b",
    )
    .await;
    gate.release.notify_one();
    h.terminal(&receipt.run_id).await;
    assert_eq!(h.connects(), 1);
    assert_eq!(
        h.frames
            .lock()
            .unwrap()
            .iter()
            .filter(|event| event["type"] == "response.create")
            .count(),
        1
    );
    h.shutdown().await;
}
#[tokio::test]
async fn inherited_realtime_worker_and_report_survive_media_expiry() {
    let h = Harness::open_mode(false, true, true).await;
    let call = start(&h.resources, h.caller.clone(), h.intent.clone())
        .await
        .unwrap();
    let receipt = turn(&h.resources, h.caller.clone(), h.upload(&call.id))
        .await
        .unwrap();
    let question = h.question(&receipt.run_id).await;
    // Delegation must already be accepted before media custody is removed.
    let child: String = sqlx::query_scalar("select id from agent_runs where parent_run_id=$1")
        .bind(&receipt.run_id)
        .fetch_one(h.fixture.database.sqlite_pool().expect("sqlite fixture"))
        .await
        .unwrap();
    let execution = crate::runs::service::load_execution(&h.fixture.database, &child)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(execution.1.voice_call.as_deref(), Some(call.id.as_str()));
    assert_eq!(
        execution.1.preferred_account_id.as_deref(),
        Some("exact-realtime")
    );
    end(&h.resources, &h.caller, &call.id).await.unwrap();
    h.resources
        .handles
        .provider_sessions
        .1
        .expire_media(&call.id);
    // A loaded builder can take well over 10s to start the worker; the wait only guards a hang.
    tokio::time::timeout(Duration::from_secs(60), h.worker_ready.notified())
        .await
        .unwrap();
    h.worker_gate.notify_one();
    h.terminal(&child).await;
    assert_eq!(
        crate::runs::lifecycle::status(&h.fixture.database, &child)
            .await
            .unwrap(),
        Some(kanto_contracts::runs::RunLifecycleState::Completed)
    );
    h.answer(question).await;
    h.terminal(&receipt.run_id).await;
    let frames = h.frames.lock().unwrap().clone();
    let response = frames
        .iter()
        .filter(|event| event["type"] == "response.create")
        .last()
        .unwrap();
    assert!(response["response"]["input"]
        .to_string()
        .contains("VOICE-WORKER-REPORT"));
    assert!(response["response"]["input"]
        .to_string()
        .contains("audio expired after the call"));
    assert_eq!(response["response"]["output_modalities"], json!(["text"]));
    assert_eq!(h.connects(), 3);
    h.shutdown().await;
}

#[tokio::test]
async fn new_voice_chat_start_reconciles_original_zero_intent_without_messages_or_generation() {
    let h = Harness::open(false, false).await;
    let draft = crate::conversations::drafts::save(
        &h.caller,
        kanto_contracts::conversations::drafts::SaveComposerDraft {
            chat_id: 0,
            expected_revision: 0,
            text: "Keep my unsent text".into(),
        },
    )
    .await
    .unwrap();
    let before: i64 = sqlx::query_scalar("select count(*) from chats")
        .fetch_one(h.fixture.database.sqlite_pool().expect("sqlite fixture"))
        .await
        .unwrap();
    let mut intent = h.intent.clone();
    intent.chat_id = 0;
    intent.project_directory_id = None;
    let call = start(&h.resources, h.caller.clone(), intent.clone())
        .await
        .unwrap();
    assert!(call.chat_id > 0);
    assert_ne!(call.chat_id, 1);
    let stored = h
        .resources
        .handles
        .provider_sessions
        .1
        .get(&call.id, "owner")
        .unwrap();
    assert_eq!(stored.intent.chat_id, call.chat_id);
    let scratch = crate::storage::db::queries::conversations::chat_tools::scratch_workspace(
        &h.fixture.database,
        call.chat_id,
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(
        stored.intent.project_directory_id.as_deref(),
        Some(scratch.as_str())
    );
    let prepared = admission::prepare_agent_chat(
        &h.fixture.database,
        &h.resources.data_dir,
        &h.resources.credential_store,
        &h.resources.credentials,
        &h.resources.handles,
        h.caller.principal(),
        make_intent(
            &stored.intent,
            ModelSelection::Direct {
                provider_id: call.provider_id.clone(),
                account_id: call.account_id.clone(),
                model_id: call.model.clone(),
                protocol: ModelProtocol::OpenAiResponses,
            },
            "Voice message".into(),
        ),
        AdmissionScope::Conversation,
    )
    .await
    .unwrap();
    assert_eq!(prepared.request.project_directory_id, Some(scratch));
    assert_eq!(prepared.project_record, None);

    let retry = start(&h.resources, h.caller.clone(), intent.clone())
        .await
        .unwrap();
    assert_eq!(retry, call);
    assert_eq!(
        view(&h.resources, &h.caller, &intent.operation_id)
            .await
            .unwrap(),
        call
    );
    let mut resolved = intent.clone();
    resolved.chat_id = call.chat_id;
    assert!(start(&h.resources, h.caller.clone(), resolved)
        .await
        .is_err());
    recover(&h.fixture.database).await.unwrap();
    let retry = start(&h.resources, h.caller.clone(), intent).await.unwrap();
    assert_eq!(retry.chat_id, call.chat_id);
    assert_eq!(retry.end_reason, Some(CallEndReason::RuntimeRestarted));
    let (chats,messages,runs):(i64,i64,i64)=sqlx::query_as("select (select count(*) from chats),(select count(*) from messages),(select count(*) from agent_runs)").fetch_one(h.fixture.database.sqlite_pool().expect("sqlite fixture")).await.unwrap();
    assert_eq!((chats, messages, runs), (before + 1, 0, 0));
    let original: String =
        sqlx::query_scalar("select intent_json from conversation_calls where id=$1")
            .bind(&call.id)
            .fetch_one(h.fixture.database.sqlite_pool().expect("sqlite fixture"))
            .await
            .unwrap();
    assert_eq!(
        serde_json::from_str::<StartCall>(&original)
            .unwrap()
            .chat_id,
        0
    );
    assert_eq!(
        crate::conversations::drafts::load(&h.fixture.database, h.caller.principal(), 0, &|| h
            .caller
            .verify())
        .await
        .unwrap(),
        draft
    );
    assert_eq!(h.connects(), 1);
    assert!(!h
        .frames
        .lock()
        .unwrap()
        .iter()
        .any(|frame| frame["type"] == "response.create"));
    h.shutdown().await;
}
#[tokio::test]
async fn conflicting_new_voice_chat_start_rolls_back_chat_materialization() {
    let h = Harness::open(false, false).await;
    let call = start(&h.resources, h.caller.clone(), h.intent.clone())
        .await
        .unwrap();
    let before: i64 = sqlx::query_scalar("select count(*) from chats")
        .fetch_one(h.fixture.database.sqlite_pool().expect("sqlite fixture"))
        .await
        .unwrap();
    let mut conflicting = h.intent.clone();
    conflicting.operation_id = uuid::Uuid::new_v4().to_string();
    conflicting.chat_id = 0;
    assert!(start(&h.resources, h.caller.clone(), conflicting)
        .await
        .unwrap_err()
        .to_string()
        .contains("A call is already active. End it before starting another."));
    let after: i64 = sqlx::query_scalar("select count(*) from chats")
        .fetch_one(h.fixture.database.sqlite_pool().expect("sqlite fixture"))
        .await
        .unwrap();
    assert_eq!(after, before);
    assert_eq!(view(&h.resources, &h.caller, &call.id).await.unwrap(), call);
    assert_eq!(h.connects(), 1);
    assert!(!h
        .frames
        .lock()
        .unwrap()
        .iter()
        .any(|frame| frame["type"] == "response.create"));
    h.shutdown().await;
}

#[tokio::test]
async fn repeated_empty_calls_bound_retention_and_retire_evicted_media_owners() {
    let h = Harness::open(false, false).await;
    let mut first = None;
    let rounds = realtime::session::MAX_ACTORS * 2;
    for index in 0..rounds {
        let mut intent = h.intent.clone();
        intent.operation_id = format!("empty-call-{index}");
        let call = start(&h.resources, h.caller.clone(), intent.clone())
            .await
            .unwrap();
        if index == 0 {
            let session = h
                .resources
                .handles
                .provider_sessions
                .1
                .get(&call.id, "owner")
                .unwrap();
            first = Some((intent, Arc::downgrade(&session)));
        }
        end(&h.resources, &h.caller, &call.id).await.unwrap();
        let (retained, actors) = h.resources.handles.provider_sessions.1.fixture_counts();
        assert!(retained <= realtime::session::MAX_RETAINED);
        assert!(actors <= realtime::session::MAX_ACTORS);
    }
    let (first, owner) = first.unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while owner.upgrade().is_some() {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
    assert!(h
        .resources
        .handles
        .provider_sessions
        .1
        .get(&first.operation_id, "owner")
        .is_err());
    let connects = h.connects();
    let retry = start(&h.resources, h.caller.clone(), first).await.unwrap();
    assert_eq!(retry.state, CallState::Ended);
    assert_eq!(retry.end_reason, Some(CallEndReason::HangUp));
    assert_eq!(h.connects(), connects);
    assert_eq!(connects, rounds);
    let binding = crate::storage::db::queries::conversations::calls::binding(
        &h.fixture.database,
        "owner",
        &retry.id,
    )
    .await
    .unwrap();
    assert_eq!(binding, retry);
    let (messages, turns): (i64, i64) = sqlx::query_as(
        "select (select count(*) from messages),(select count(*) from conversation_voice_turns)",
    )
    .fetch_one(h.fixture.database.sqlite_pool().expect("sqlite fixture"))
    .await
    .unwrap();
    assert_eq!((messages, turns), (0, 0));
    assert!(!h
        .frames
        .lock()
        .unwrap()
        .iter()
        .any(|event| event["type"] == "response.create"));
    h.shutdown().await;
}

#[tokio::test]
async fn missing_view_refuses_a_parked_start_before_chat_or_socket_materialization() {
    let h = Harness::open(false, false).await;
    let before: i64 = sqlx::query_scalar("select count(*) from chats")
        .fetch_one(h.fixture.database.sqlite_pool().expect("sqlite fixture"))
        .await
        .unwrap();
    let gate = Arc::new(realtime::session::SendGate::default());
    h.resources
        .handles
        .provider_sessions
        .1
        .before_call_start(gate.clone());
    let mut intent = h.intent.clone();
    intent.chat_id = 0;
    intent.project_directory_id = None;
    let resources = h.resources.clone();
    let caller = h.caller.clone();
    let submitted = intent.clone();
    let pending = tokio::spawn(async move { super::start(&resources, caller, submitted).await });
    tokio::time::timeout(Duration::from_secs(5), gate.ready.notified())
        .await
        .unwrap();
    let refusal = super::view(&h.resources, &h.caller, &intent.operation_id)
        .await
        .unwrap();
    assert_eq!(
        refusal,
        CallStart::Refused {
            call_id: intent.operation_id.clone(),
            message: REFUSAL_MESSAGE.into()
        }
    );
    gate.release.notify_one();
    assert_eq!(pending.await.unwrap().unwrap(), refusal);
    let mut different = intent.clone();
    different.transcribe = true;
    assert_eq!(
        super::start(&h.resources, h.caller.clone(), different)
            .await
            .unwrap(),
        refusal
    );
    let (chats,messages,accepted,refused):(i64,i64,i64,i64)=sqlx::query_as("select (select count(*) from chats),(select count(*) from messages),(select count(*) from conversation_calls),(select count(*) from conversation_call_refusals)").fetch_one(h.fixture.database.sqlite_pool().expect("sqlite fixture")).await.unwrap();
    assert_eq!((chats, messages, accepted, refused), (before, 0, 0, 1));
    let scratch: i64 = sqlx::query_scalar("select count(*) from scratch_folders")
        .fetch_one(h.fixture.database.sqlite_pool().unwrap())
        .await
        .unwrap();
    assert_eq!(
        scratch, 0,
        "refused preparation must release its scratch folder"
    );
    assert_eq!(
        std::fs::read_dir(h.fixture.root.join("scratch"))
            .unwrap()
            .count(),
        0
    );
    assert_eq!(h.connects(), 0);
    let hash: Option<String> =
        sqlx::query_scalar("select intent_hash from conversation_call_refusals where id=$1")
            .bind(&intent.operation_id)
            .fetch_one(h.fixture.database.sqlite_pool().expect("sqlite fixture"))
            .await
            .unwrap();
    assert!(hash.is_none());
    let other = crate::identity::caller::test_support::caller(&h.resources, "owner")
        .await
        .unwrap();
    assert!(super::view(&h.resources, &other, &intent.operation_id)
        .await
        .is_err());
    assert!(!h
        .frames
        .lock()
        .unwrap()
        .iter()
        .any(|event| event["type"] == "response.create"));
    h.shutdown().await;
}
#[tokio::test]
async fn preflight_refusal_is_durable_and_corrected_settings_require_a_fresh_nonce() {
    let h = Harness::open(false, false).await;
    h.microphone(false).await;
    let refusal = super::start(&h.resources, h.caller.clone(), h.intent.clone())
        .await
        .unwrap();
    assert_eq!(
        refusal,
        CallStart::Refused {
            call_id: h.intent.operation_id.clone(),
            message: "Enable microphone capture and provider audio upload in Media settings before calling. After correcting this, start a new call.".into()
        }
    );
    assert_eq!(h.connects(), 0);
    h.microphone(true).await;
    recover(&h.fixture.database).await.unwrap();
    assert_eq!(
        super::start(&h.resources, h.caller.clone(), h.intent.clone())
            .await
            .unwrap(),
        refusal
    );
    assert_eq!(
        super::view(&h.resources, &h.caller, &h.intent.operation_id)
            .await
            .unwrap(),
        refusal
    );
    assert!(end(&h.resources, &h.caller, &h.intent.operation_id)
        .await
        .is_err());
    assert!(release(&h.resources, &h.caller, &h.intent.operation_id, 1)
        .await
        .is_err());
    let hash: Option<String> =
        sqlx::query_scalar("select intent_hash from conversation_call_refusals where id=$1")
            .bind(&h.intent.operation_id)
            .fetch_one(h.fixture.database.sqlite_pool().expect("sqlite fixture"))
            .await
            .unwrap();
    assert!(hash.is_some());
    let mut next = h.intent.clone();
    next.operation_id = uuid::Uuid::new_v4().to_string();
    assert!(matches!(
        super::start(&h.resources, h.caller.clone(), next)
            .await
            .unwrap(),
        CallStart::Accepted(_)
    ));
    assert_eq!(h.connects(), 1);
    let count: i64 = sqlx::query_scalar("select count(*) from messages")
        .fetch_one(h.fixture.database.sqlite_pool().expect("sqlite fixture"))
        .await
        .unwrap();
    assert_eq!(count, 0);
    assert!(!h
        .frames
        .lock()
        .unwrap()
        .iter()
        .any(|event| event["type"] == "response.create"));
    h.shutdown().await;
}
#[tokio::test]
async fn missing_model_and_busy_call_refusals_explain_how_to_retry() {
    let h = Harness::open(false, false).await;
    let current =
        crate::configuration::media_settings::load(&h.fixture.database, h.caller.principal())
            .await
            .unwrap();
    let mut settings = current.settings.clone();
    settings.selections.realtime = None;
    crate::configuration::media_settings::save(
        &h.caller,
        kanto_contracts::media_settings::SaveMediaSettings {
            expected_revision: current.revision,
            settings,
        },
    )
    .await
    .unwrap();
    let refused = super::start(&h.resources, h.caller.clone(), h.intent.clone())
        .await
        .unwrap();
    let CallStart::Refused { message, .. } = &refused else {
        panic!("missing selection must be refused")
    };
    assert!(message.contains("Choose a realtime model in Media settings."));
    assert!(message.contains("start a new call"));
    assert_eq!(
        super::view(&h.resources, &h.caller, &h.intent.operation_id)
            .await
            .unwrap(),
        refused
    );
    crate::configuration::media_settings::save(
        &h.caller,
        kanto_contracts::media_settings::SaveMediaSettings {
            expected_revision: current.revision + 1,
            settings: current.settings,
        },
    )
    .await
    .unwrap();
    let mut accepted = h.intent.clone();
    accepted.operation_id = uuid::Uuid::new_v4().to_string();
    assert!(matches!(
        super::start(&h.resources, h.caller.clone(), accepted)
            .await
            .unwrap(),
        CallStart::Accepted(_)
    ));
    let mut busy = h.intent.clone();
    busy.operation_id = uuid::Uuid::new_v4().to_string();
    let CallStart::Refused { message, .. } = super::start(&h.resources, h.caller.clone(), busy)
        .await
        .unwrap()
    else {
        panic!("busy call must be refused")
    };
    assert!(message.contains("End it before starting another."));
    assert_eq!(h.connects(), 1);
    h.shutdown().await;
}

#[tokio::test]
async fn unsupported_transcription_selections_give_safe_actionable_refusals() {
    let h = Harness::open(false, false).await;
    for (selection, expected) in [
        (
            None,
            "Choose an explicit transcription model on this realtime account",
        ),
        (
            Some(ModelSelection::Direct {
                provider_id: "openai".into(),
                account_id: "exact-realtime".into(),
                model_id: "gpt-realtime".into(),
                protocol: ModelProtocol::OpenAiResponses,
            }),
            "This model can't transcribe calls. Choose another in Media & voice settings.",
        ),
    ] {
        let current =
            crate::configuration::media_settings::load(&h.fixture.database, h.caller.principal())
                .await
                .unwrap();
        let mut settings = current.settings;
        settings.selections.transcription = selection;
        crate::configuration::media_settings::save(
            &h.caller,
            kanto_contracts::media_settings::SaveMediaSettings {
                expected_revision: current.revision,
                settings,
            },
        )
        .await
        .unwrap();
        let mut intent = h.intent.clone();
        intent.operation_id = uuid::Uuid::new_v4().to_string();
        intent.transcribe = true;
        let refused = super::start(&h.resources, h.caller.clone(), intent.clone())
            .await
            .unwrap();
        let CallStart::Refused { message, .. } = &refused else {
            panic!("unsupported transcription must be refused")
        };
        assert!(message.contains(expected), "{message}");
        assert!(message.contains("start a new call"));
        assert!(!message.contains("fixture-secret"));
        assert_eq!(
            super::view(&h.resources, &h.caller, &intent.operation_id)
                .await
                .unwrap(),
            refused
        );
    }
    assert_eq!(h.connects(), 0);
    h.shutdown().await;
}

#[tokio::test]
async fn call_preflight_uses_the_checkpoint_not_the_archived_prefix() {
    let h = Harness::open(false, false).await;
    let settings =
        crate::configuration::media_settings::load(&h.fixture.database, h.caller.principal())
            .await
            .unwrap()
            .settings;
    let prepared = admission::prepare_agent_chat(
        &h.fixture.database,
        &h.resources.data_dir,
        &h.resources.credential_store,
        &h.resources.credentials,
        &h.resources.handles,
        h.caller.principal(),
        make_intent(
            &h.intent,
            settings.selections.realtime.unwrap(),
            "Voice call".into(),
        ),
        AdmissionScope::Conversation,
    )
    .await
    .unwrap();
    let messages = crate::runs::context::transcript(
        &h.fixture.database,
        &h.resources.data_dir,
        &h.resources.handles.blobs,
        &prepared.request,
        "Captured context".into(),
    )
    .await
    .unwrap()
    .0;
    sqlx::query("insert into messages(chat_id,role,content) values(1,'assistant',$1)")
        .bind("archived prefix 雪".repeat(12_000))
        .execute(h.fixture.database.sqlite_pool().unwrap())
        .await
        .unwrap();
    crate::runs::context::checkpoint(
        &h.fixture.database,
        &prepared.request,
        "Short summary",
        &messages,
        "",
        &[],
        u64::MAX,
    )
    .await
    .unwrap();
    let preview = crate::runs::context::preview(
        &h.fixture.database,
        &h.resources.data_dir,
        &h.resources.handles.blobs,
        &prepared.request,
    )
    .await
    .unwrap();
    assert!(preview.iter().any(|m| m.content.contains("Short summary")));
    assert!(preview
        .iter()
        .all(|m| !m.content.contains("archived prefix")));
    assert!(matches!(
        super::start(&h.resources, h.caller.clone(), h.intent.clone())
            .await
            .unwrap(),
        CallStart::Accepted(_)
    ));
    assert_eq!(h.connects(), 1);
    h.shutdown().await;
}

#[tokio::test]
async fn failed_duplicate_observes_committed_acceptance_without_refusing_or_retiring_its_owner() {
    let h = Harness::open(false, false).await;
    h.microphone(false).await;
    let gate = Arc::new(realtime::session::SendGate::default());
    h.resources
        .handles
        .provider_sessions
        .1
        .before_call_start(gate.clone());
    let resources = h.resources.clone();
    let caller = h.caller.clone();
    let intent = h.intent.clone();
    let delayed = tokio::spawn(async move { super::start(&resources, caller, intent).await });
    tokio::time::timeout(Duration::from_secs(5), gate.ready.notified())
        .await
        .unwrap();
    h.microphone(true).await;
    let accepted = super::start(&h.resources, h.caller.clone(), h.intent.clone())
        .await
        .unwrap();
    assert!(matches!(&accepted,CallStart::Accepted(view) if view.state==CallState::Active));
    gate.release.notify_one();
    assert_eq!(delayed.await.unwrap().unwrap(), accepted);
    assert_eq!(
        super::view(&h.resources, &h.caller, &h.intent.operation_id)
            .await
            .unwrap(),
        accepted
    );
    assert!(h
        .resources
        .handles
        .provider_sessions
        .1
        .get(&h.intent.operation_id, "owner")
        .unwrap()
        .is_live());
    assert_eq!(h.connects(), 1);
    let count: i64 = sqlx::query_scalar("select count(*) from conversation_call_refusals")
        .fetch_one(h.fixture.database.sqlite_pool().expect("sqlite fixture"))
        .await
        .unwrap();
    assert_eq!(count, 0);
    assert!(!h
        .frames
        .lock()
        .unwrap()
        .iter()
        .any(|event| event["type"] == "response.create"));
    h.shutdown().await;
}
#[tokio::test]
async fn an_unconfirmed_call_is_ended_by_its_owner_without_redialing() {
    let h = Harness::open(false, false).await;
    // Every dial is accepted and dropped at once, so the open fails and the start stays unconfirmed.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    h.resources
        .handles
        .provider_sessions
        .1
        .test_endpoint(format!(
            "ws://{}/v1/realtime",
            listener.local_addr().unwrap()
        ));
    let dials = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = dials.clone();
    let dropper = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            drop(stream);
        }
    });
    let unknown = start(&h.resources, h.caller.clone(), h.intent.clone())
        .await
        .unwrap();
    assert_eq!(
        (unknown.state, unknown.end_reason),
        (CallState::Unknown, Some(CallEndReason::TransportUnknown))
    );
    assert_eq!(dials.load(std::sync::atomic::Ordering::SeqCst), 1);
    let ended = super::end(&h.resources, &h.caller, &unknown.id)
        .await
        .unwrap();
    assert_eq!(
        (ended.state, ended.end_reason),
        (CallState::Ended, Some(CallEndReason::HangUp))
    );
    let read = view(&h.resources, &h.caller, &h.intent.operation_id)
        .await
        .unwrap();
    assert_eq!(
        (read.state, read.end_reason),
        (CallState::Ended, Some(CallEndReason::HangUp))
    );
    assert_eq!(
        dials.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "ending an unconfirmed call must not dial again"
    );
    dropper.abort();
    h.shutdown().await;
}
