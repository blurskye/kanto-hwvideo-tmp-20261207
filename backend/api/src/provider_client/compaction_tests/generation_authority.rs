//! Honest original refusal, NOT completion of the unchanged positive transport
//! obligation. No fixture guard/ledger/admission, replay or adapter substitution.
use super::*;
use kanto_contracts::providers::wire::CompactionPart;
use kanto_runtime::{
    configuration::network::{
        HttpDispatchEffect, HttpDispatchGuard, NetworkSettings, NetworkTarget,
    },
    identity::caller::AuthenticatedCaller,
    providers::adapter::AuthenticatedRequest,
    resources::RuntimeResources,
};
use std::time::Duration;

struct Original {
    resources: RuntimeResources,
    caller: AuthenticatedCaller,
    token: String,
    network: kanto_runtime::configuration::network::CapturedHttpClient,
    model: Model,
    request: ChatRequest,
    count: Arc<AtomicUsize>,
    server: tokio::task::JoinHandle<()>,
    root: std::path::PathBuf,
}
impl Original {
    async fn new() -> Self {
        let count = Arc::new(AtomicUsize::new(0));
        let seen = count.clone();
        let app = axum::Router::new().route("/shrink", axum::routing::post(move |axum::Json(body): axum::Json<Value>| {
            seen.fetch_add(1, Ordering::SeqCst);
            async move {
                assert_eq!(body["conversation"], "Task");
                axum::Json(json!({"packed":"Retained","private_state":{"type":"text","text":"inspectable fixture"}}))
            }
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/shrink", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let root = std::env::temp_dir().join(format!(
            "compaction-original-authority-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir(&root).unwrap();
        let store =
            kanto_runtime::storage::installed::DurableStore::connect_at("sqlite::memory:", &root)
                .await
                .unwrap();
        let hash = store
            .identity()
            .hash_password("owned compaction fixture")
            .await
            .unwrap();
        store
            .identity()
            .create_initial_admin("owner", "owner", &hash, 1)
            .await
            .unwrap();
        let session = store
            .identity()
            .issue_session(
                "owner",
                kanto_runtime::storage::unix_timestamp().unwrap() as i64,
            )
            .await
            .unwrap();
        let token = session.token.clone();
        let resources = RuntimeResources::from_store(store, &root).unwrap();
        let caller = AuthenticatedCaller::from_session(resources.clone(), session.token)
            .await
            .unwrap();
        assert!(caller.runtime_matches(&resources));
        caller.verify().await.unwrap();
        let settings = NetworkSettings::new(
            resources.store.database.clone(),
            resources.credentials.clone(),
        );
        settings
            .save(
                &caller,
                kanto_contracts::network_settings::SaveNetworkSettingsRequest {
                    expected_revision: 0,
                    configuration: kanto_contracts::network_settings::NetworkConfiguration {
                        default_egress: kanto_contracts::network_settings::EgressBinding::Direct,
                        proxies: vec![],
                        overrides: vec![],
                    },
                },
            )
            .await
            .unwrap();
        let network = settings
            .http_client("owner", None, &NetworkTarget::default(), 1)
            .await
            .unwrap();
        let model = Model {
            id: "fixture".into(),
            name: "Fixture".into(),
            endpoint,
            protocol: ModelProtocol::RadiusMessages,
            thinking_variants: vec![],
            supports_forced_tool_choice: false,
            operations: vec![
                kanto_contracts::providers::operations::ProviderOperation::Conversation,
            ],
            capabilities: Default::default(),
            metadata: json!({"native":true}),
        };
        let request = ChatRequest {
            operation_output_budget: None,
            cache_key: Some("fixture-scope".into()),
            realtime_call: None,
            realtime_text_only: false,
            provider_id: "fixture-native".into(),
            model_id: "fixture".into(),
            account_id: Some("fixture-account".into()),
            api_key: String::new(),
            messages: vec![ChatMessage::text(ChatRole::User, "Task")],
            thinking_variant: None,
            speed_variant: None,
            tools: vec![],
            tool_choice: Default::default(),
        };
        Self {
            resources,
            caller,
            token,
            network,
            model,
            request,
            count,
            server,
            root,
        }
    }
    fn prepared(&self) -> kanto_runtime::providers::inference::compaction::Prepared {
        let wire = adapter()
            .prepare_compaction(&self.model, &self.request)
            .unwrap()
            .unwrap();
        kanto_runtime::providers::inference::compaction::Prepared {
            adapter: adapter(),
            network: self.network.clone(),
            authenticated: AuthenticatedRequest {
                endpoint: wire.endpoint,
                body: wire.body,
                headers: vec![],
                updated_credential: None,
            },
            request: self.request.clone(),
            model: self.model.clone(),
            started: Instant::now(),
            dispatch_guard: Arc::new(self.caller.clone()),
        }
    }
    async fn finish(self) {
        assert_eq!(
            self.count.load(Ordering::SeqCst),
            0,
            "refusal never physically sends or retries generation"
        );
        self.server.abort();
        assert!(self.server.await.unwrap_err().is_cancelled());
        assert_eq!(self.resources.handles.lifecycle.outstanding(), 0);
        assert!(self
            .resources
            .shutdown_owned_work(Duration::from_secs(5))
            .await
            .clean());
        std::fs::remove_dir_all(self.root).unwrap();
    }
}

#[tokio::test]
async fn authenticated_bare_caller_cannot_send_original_native_generation_or_borrow_conversation_admission(
) {
    let original = Original::new().await;
    original.caller.authorize().await.unwrap(); // Genuine current login, not effect authority.
    let error = original
        .caller
        .authorize_effect(HttpDispatchEffect::Generation)
        .await
        .unwrap_err();
    assert!(error
        .to_string()
        .contains("cannot authorize typed provider dispatch"));
    let mut absent = original.model.clone();
    absent.metadata = json!({"native":false});
    assert!(adapter()
        .prepare_compaction(&absent, &original.request)
        .unwrap()
        .is_none());
    assert_eq!(original.count.load(Ordering::SeqCst), 0);
    // Direct admission's existing private-replay/cache restriction must NOT be
    // relaxed to mislabel this original native compaction as a conversation.
    let rejected = kanto_runtime::providers::inference::admission::accept(
        &original.resources,
        &original.caller,
        kanto_runtime::providers::inference::admission::IntentBounds::new(
            "original-native-compaction",
            60,
        )
        .unwrap(),
        &original.request,
    )
    .await;
    let error = match rejected {
        Ok(_) => panic!("direct conversation admission cannot accept this original private scope"),
        Err(error) => error,
    };
    assert!(error
        .to_string()
        .contains("cannot supply credentials or protected continuation"));
    let result = original.prepared().send().await;
    let error = match result {
        Ok(_) => panic!("bare login cannot authorize original native generation"),
        Err(error) => error,
    };
    assert!(error
        .to_string()
        .contains("cannot authorize typed provider dispatch"));
    original.finish().await;
}

#[tokio::test]
async fn fresh_login_does_not_replace_the_revoked_login_or_authorize_generation() {
    let original = Original::new().await;
    let identity = original.resources.store.identity();
    identity.revoke_session(&original.token).await.unwrap();
    let session = identity
        .issue_session(
            "owner",
            kanto_runtime::storage::unix_timestamp().unwrap() as i64,
        )
        .await
        .unwrap();
    let fresh = AuthenticatedCaller::from_session(original.resources.clone(), session.token)
        .await
        .unwrap();
    fresh.verify().await.unwrap();
    assert!(original.caller.verify().await.is_err());
    assert!(fresh
        .authorize_effect(HttpDispatchEffect::Generation)
        .await
        .is_err());
    original.finish().await;
}

#[test]
fn unrelated_decoder_preserves_unicode_checkpoint_and_original_opaque_scope_without_generation() {
    let model = Model {
        id: "fixture".into(),
        name: "Fixture".into(),
        endpoint: "http://127.0.0.1/shrink".into(),
        protocol: ModelProtocol::RadiusMessages,
        thinking_variants: vec![],
        supports_forced_tool_choice: false,
        operations: vec![kanto_contracts::providers::operations::ProviderOperation::Conversation],
        capabilities: Default::default(),
        metadata: json!({"native":true}),
    };
    let mut request = ChatRequest {
        operation_output_budget: None,
        cache_key: Some("fixture-scope".into()),
        realtime_call: None,
        realtime_text_only: false,
        provider_id: "fixture-native".into(),
        model_id: "fixture".into(),
        account_id: Some("fixture-account".into()),
        api_key: String::new(),
        messages: vec![ChatMessage::text(ChatRole::User, "Task")],
        thinking_variant: None,
        speed_variant: None,
        tools: vec![],
        tool_choice: Default::default(),
    };
    let exact = "日本\r\n👩‍💻 é ▎\rlone CR\nfinal newline\n";
    let decoded = adapter()
        .parse_compaction(
            &model,
            &request,
            &json!({"packed":exact,"private_state":{"vendor_blob":"fixture-private"}}),
        )
        .unwrap();
    assert_eq!(
        (
            decoded.input_tokens,
            decoded.output_tokens,
            decoded.cache_read_tokens,
            decoded.cache_write_tokens
        ),
        (Some(100), Some(12), Some(30), None)
    );
    let native = decoded.continuation[0].native.as_ref().unwrap();
    assert_eq!(native.scope, "fixture-scope");
    assert_eq!(native.items, vec![json!({"vendor_blob":"fixture-private"})]);
    match &native.checkpoint.as_ref().unwrap()[0] {
        CompactionPart::Text { role, text } => {
            assert_eq!(role, "user");
            assert_eq!(text.as_bytes(), exact.as_bytes());
        }
        _ => panic!("fixture decoder must retain its real text checkpoint"),
    }
    assert!(!serde_json::to_string(&native.checkpoint)
        .unwrap()
        .contains("fixture-private"));
    request.messages = decoded.continuation;
    validate_compaction_scope(&model, &request).unwrap();
    request.cache_key = Some("other-conversation".into());
    assert!(validate_compaction_scope(&model, &request)
        .unwrap_err()
        .is::<IncompatibleWindow>());
    assert!(adapter()
        .parse_compaction(&model, &request, &json!({"malformed":true}))
        .is_err());
}
