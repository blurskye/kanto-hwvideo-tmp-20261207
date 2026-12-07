//! Shared disposable acceptance setup, not a second budget policy or executor.
//! Shared by the effect and lifecycle tests.
use crate::{
    identity::caller::AuthenticatedCaller,
    resources::RuntimeResources,
    runs::{context::AdmittedRunRequest, coordinator::RunContext},
    storage::db::test_support::Fixture,
};
use kanto_contracts::{configuration::OrdinaryChatBudget, runs::AgentChatIntent};

pub(super) fn context<'a>(
    resources: &'a RuntimeResources,
    caller: &AuthenticatedCaller,
) -> RunContext<'a> {
    resources
        .run_context()
        .with_authenticated_admission(caller.clone())
}

pub(super) async fn resources(fixture: &Fixture) -> (RuntimeResources, AuthenticatedCaller) {
    let store = crate::storage::installed::DurableStore::from_test_database(
        fixture.database.clone(),
        fixture.root.clone(),
    );
    let resources = RuntimeResources::from_store(store, &fixture.root).unwrap();
    let caller = crate::identity::caller::test_support::caller(&resources, "owner")
        .await
        .unwrap();
    (resources, caller)
}

pub(super) async fn consent(
    resources: &RuntimeResources,
    caller: &AuthenticatedCaller,
    model_attempts: u32,
    tool_calls: u32,
    elapsed_seconds: u32,
) {
    caller.verify().await.unwrap();
    let database = &resources.store.database;
    let before = crate::configuration::service::load(database, caller.principal())
        .await
        .unwrap();
    let mut draft = before.clone();
    draft.preferences.chat_budget = Some(OrdinaryChatBudget {
        model_attempts,
        tool_calls,
        elapsed_seconds,
    });
    let saved = crate::configuration::service::save_verified(resources, caller, draft)
        .await
        .unwrap();
    let mut retained = saved;
    retained.revision = before.revision;
    retained.preferences.chat_budget = before.preferences.chat_budget;
    assert_eq!(
        retained, before,
        "consent must preserve every unrelated preference/profile/pin/byte"
    );
}

pub(super) async fn queue(
    resources: &RuntimeResources,
    caller: &AuthenticatedCaller,
    intent: AgentChatIntent,
    run: &str,
) -> AdmittedRunRequest {
    let request = queue_with_saved_memory(resources, caller, intent, run).await;
    assert!(request
        .memory_settings
        .as_ref()
        .is_none_or(|memory| !memory.settings.layers.agent));
    request
}

/// [`queue`] for a test that saved a memory mode first, so the run captures it.
pub(super) async fn queue_with_saved_memory(
    resources: &RuntimeResources,
    caller: &AuthenticatedCaller,
    intent: AgentChatIntent,
    run: &str,
) -> AdmittedRunRequest {
    let admitted = crate::configuration::queue_saved_chat_fixture(
        &context(resources, caller),
        intent.clone(),
        run,
    )
    .await
    .unwrap();
    assert_eq!(admitted.run_id, run);
    let (_, request, _, root, depth) =
        crate::runs::service::load_execution(&resources.store.database, run)
            .await
            .unwrap()
            .unwrap();
    assert_eq!(root, run);
    assert_eq!(depth, 0);
    assert_eq!(request.prompt.as_bytes(), intent.prompt.as_bytes());
    assert_eq!(
        request.execution_principal(),
        Some(caller.principal().user_id())
    );
    assert_eq!(request.preferred_account_id, intent.preferred_account_id);
    request
}

/// Real one-shot loopback catalog discovery. No inference request is accepted.
pub(super) async fn connect_file_account(
    resources: &RuntimeResources,
    caller: &AuthenticatedCaller,
) {
    connect_file_account_as(resources, caller, "fixture", "file-account-connect").await;
}

/// [`connect_file_account`] for another account identity and retained operation.
pub(super) async fn connect_file_account_as(
    resources: &RuntimeResources,
    caller: &AuthenticatedCaller,
    account: &str,
    operation: &str,
) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let peer = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut bytes = Vec::new();
        let mut chunk = [0u8; 2048];
        loop {
            let n = socket.read(&mut chunk).await.unwrap();
            assert!(n > 0);
            bytes.extend_from_slice(&chunk[..n]);
            assert!(bytes.len() <= 8192);
            if bytes.windows(4).any(|part| part == b"\r\n\r\n") {
                break;
            }
        }
        assert!(std::str::from_utf8(&bytes)
            .unwrap()
            .starts_with("GET /models HTTP/1.1\r\n"));
        let body =
            serde_json::json!({"data":[{"id":"fixture", "limit":{"context":100000,"output":1000},
            "modalities":{"input":["text"],"output":["text"]},"tool_call":true,"reasoning":false}]})
            .to_string();
        socket.write_all(format!("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
        socket.shutdown().await.unwrap();
    });
    crate::providers::accounts::service::connect_account(
        &resources.store.database,
        &resources.credentials,
        caller.principal().user_id(),
        &kanto_contracts::providers::accounts::ConnectProviderAccountRequest {
            region: String::new(),
            method: String::new(),
            operation_id: operation.into(),
            expected_revision: None,
            id: account.into(),
            provider_id: "custom".into(),
            label: "Owned file fixture".into(),
            credential:
                serde_json::json!({"api_key":"fixture-only","models_url":format!("{origin}/models"),
                "inference_url":format!("{origin}/chat/completions"),"protocol":"openai_compatible"})
                .to_string(),
        },
        caller,
    )
    .await
    .unwrap();
    peer.await.unwrap();
}
