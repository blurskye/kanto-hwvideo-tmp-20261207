use super::*;
use kanto_contracts::providers::{
    catalog::ModelProtocol,
    metadata::Model,
    wire::{ChatMessage, ChatRole},
};
use kanto_runtime::providers::{
    adapter::{validate_compaction_scope, ProviderAdapter},
    adapters::find_adapter,
    protocols::IncompatibleWindow,
};
use serde_json::{json, Value};
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};
use std::time::Instant;

mod generation_authority;

fn adapter() -> &'static dyn ProviderAdapter {
    find_adapter("fixture-native", "").unwrap()
}

// The unrelated registered test adapter uses actual account discovery and
// original task admission, physical custody, compaction preparation and shared
// reservation/Generation owners. Bare-login refusal regressions remain separate;
// neither a Conversation receipt nor a fixture always-Ok guard can send this.
#[cfg(unix)]
#[tokio::test]
async fn generic_native_transport_dispatches_an_unrelated_adapter_and_never_retries() {
    enum Stop {
        None,
        Revoke,
        Shutdown,
    }
    for (status, raw, ok, stop) in [
        (
            200,
            json!({"packed":"Retained","private_state":{"type":"text","text":"inspectable fixture"}}),
            true,
            Stop::None,
        ),
        (
            500,
            json!({"secret":"must not appear in errors"}),
            false,
            Stop::None,
        ),
        (200, json!({"malformed":true}), false, Stop::None),
        (200, json!({"packed":"Retained"}), false, Stop::Revoke),
        (200, json!({"packed":"Retained"}), false, Stop::Shutdown),
    ] {
        let count = Arc::new(AtomicUsize::new(0));
        let seen = count.clone();
        let router = axum::Router::new().route("/models", axum::routing::get(|| async {
            axum::Json(json!({"data":[{"id":"fixture","name":"Fixture","native":true,
                "limit":{"context":100000,"output":1000},"modalities":{"input":["text"],"output":["text"]},
                "tool_call":true,"reasoning":false}]}))
        })).route(
            "/messages",
            axum::routing::post(move |axum::Json(body): axum::Json<Value>| {
                seen.fetch_add(1, Ordering::SeqCst);
                let raw = raw.clone();
                async move {
                    assert_eq!(body, json!({"conversation": "Task"}));
                    (
                        axum::http::StatusCode::from_u16(status).unwrap(),
                        axum::Json(raw),
                    )
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let endpoint = format!("{origin}/messages");
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let root = std::env::temp_dir().join(format!("compaction-egress-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let store =
            kanto_runtime::storage::installed::DurableStore::connect_at("sqlite::memory:", &root)
                .await
                .unwrap();
        store.migrate().await.unwrap();
        let database = store.database.clone();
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
        let now = kanto_runtime::storage::unix_timestamp().unwrap() as i64;
        let session = store.identity().issue_session("owner", now).await.unwrap();
        let resources =
            kanto_runtime::resources::RuntimeResources::from_store(store.clone(), &root).unwrap();
        let caller = kanto_runtime::identity::caller::AuthenticatedCaller::from_session(
            resources.clone(),
            session.token.clone(),
        )
        .await
        .unwrap();
        let _admission = resources.handles.lifecycle.try_admit().unwrap();
        let settings = kanto_runtime::configuration::network::NetworkSettings::new(
            database.clone(),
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
        kanto_runtime::providers::accounts::service::connect_account(&database, &resources.credentials, "owner",
            &kanto_contracts::providers::accounts::ConnectProviderAccountRequest { region: String::new(),
        method: String::new(),
                operation_id: "compaction-original-connect".into(), expected_revision: None,
                id: "fixture-account".into(), provider_id: "fixture-native".into(), label: "Owned native compaction fixture".into(),
                credential: json!({"api_key":"disposable-compaction-credential","models_url":format!("{origin}/models"),
                    "inference_url":endpoint,"protocol":"pi_messages"}).to_string(),
            }, &caller).await.unwrap();
        let mut model = Model {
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
            metadata: json!({"native":false}),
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
        assert!(adapter()
            .prepare_compaction(&model, &request)
            .unwrap()
            .is_none());
        assert_eq!(
            count.load(Ordering::SeqCst),
            0,
            "Absent capability must not send a native request"
        );
        model.metadata = json!({"native":true});
        let prepared = {
            let credential_lock = store.provider_operations.lock().await;
            let preparing = kanto_runtime::runs::compaction::native_fixture::prepare(
                &resources,
                &caller,
                request.clone(),
            );
            tokio::pin!(preparing);
            if let Ok(early) =
                tokio::time::timeout(std::time::Duration::from_millis(100), &mut preparing).await
            {
                panic!(
                    "credential contention must wait, not fail compaction: {:?}",
                    early.err().map(|error| format!("{error:#}"))
                );
            }
            drop(credential_lock);
            preparing.await.unwrap()
        };
        assert_eq!(prepared.model().id, model.id);
        assert_eq!(prepared.model().endpoint, model.endpoint);
        assert_eq!(
            prepared.model().protocol,
            model.protocol,
            "retain this unrelated wire, not a vendor substitute"
        );
        let expected_calls = match stop {
            Stop::None => 1,
            Stop::Revoke => {
                store
                    .identity()
                    .revoke_session(&session.token)
                    .await
                    .unwrap();
                0
            }
            Stop::Shutdown => {
                resources.handles.lifecycle.request_stop();
                0
            }
        };
        let result = prepared.send().await;
        assert_eq!(result.is_ok(), ok);
        assert_eq!(count.load(Ordering::SeqCst), expected_calls);
        if let Ok((continuation, metrics)) = result {
            let native = continuation[0].native.as_ref().unwrap();
            assert_eq!(
                native.items,
                vec![json!({"type":"text","text":"inspectable fixture"})]
            );
            assert!(!serde_json::to_string(&native.checkpoint)
                .unwrap()
                .contains("fixture-private"));
            assert_eq!(native.scope, "fixture-scope");
            assert_eq!(native.model_id, model.id);
            assert_eq!(native.endpoint, model.endpoint);
            assert_eq!(native.protocol, model.protocol);
            assert_eq!(metrics.cache_read_tokens, Some(30));
            assert_eq!(metrics.cache_write_tokens, None);
            assert_eq!(metrics.ttft_ms, None);
            assert_eq!(metrics.generation_ms, None);
            let mut resumed = request;
            resumed.messages = continuation;
            validate_compaction_scope(&model, &resumed).unwrap();
            resumed.cache_key = Some("other-conversation".into());
            assert!(validate_compaction_scope(&model, &resumed)
                .unwrap_err()
                .is::<IncompatibleWindow>());
        } else {
            assert!(!result
                .unwrap_err()
                .to_string()
                .contains("must not appear in errors"));
        }
        server.abort();
        let _ = server.await;
        drop(settings);
        drop(_admission); // The actual outer authenticated request has retired.
        drop(caller);
        let shutdown = resources
            .shutdown_owned_work(std::time::Duration::from_secs(5))
            .await;
        assert!(
            shutdown.clean(),
            "original probe owners must join: {shutdown:?}"
        );
        std::fs::remove_dir_all(root).unwrap();
    }
}
