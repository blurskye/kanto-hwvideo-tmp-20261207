//! A provider that rotates the account's credential during a refresh. The new
//! credential is attached to the account as soon as the provider returns it,
//! before further discovery or observation publication can fail. Loopback and a fixture adapter
//! only; no live URL.
use super::late_authorization_tests::{catalog_server, credential_edit, fixture};
use super::*;
use crate::providers::adapter::{HeaderPair, PreparedRequest, ProviderAdapter, ProviderFuture};
use crate::providers::adapters::custom::ADAPTER as CUSTOM;
use crate::providers::data::AdapterClient;
use crate::providers::protocols::ProviderStreamParser;
use crate::resources::RuntimeResources;
use kanto_contracts::providers::metadata::{Model, Provider};
use kanto_contracts::providers::wire::{ChatRequest, ChatResponse, ToolDefinition};
use serde_json::Value;
use std::{sync::Arc, time::Duration};

const ACCOUNT: &str = "owned";
const ROTATED: &str = "rotated-secret";

// A refresh that is waiting inside the provider call.
#[derive(Default)]
struct Pause {
    entered: tokio::sync::Notify,
    release: tokio::sync::Notify,
}

// What happens to the account while the provider call is in flight.
enum Meanwhile {
    Nothing,
    // The exchange succeeded, but subsequent provider discovery fails.
    DiscoveryFails,
    // The account is edited, which advances the revision the request was made against.
    TheAccountChanges,
    // The account is deleted by a writer that does not honor the account lock.
    TheAccountIsDeleted,
    // The call waits until the test lets it finish.
    Waits(Arc<Pause>),
    // Let the test reserve SQLite's writer before the token starts to save.
    WaitsForWriter {
        before_rotation: Arc<Pause>,
        saving: Arc<tokio::sync::Notify>,
    },
}

// The Custom Provider adapter, except that a refresh answers with a rotated
// credential.
struct RotatingRefresh {
    database: Database,
    meanwhile: Meanwhile,
    // The stored credential each refresh received, in call order.
    seen: std::sync::Mutex<Vec<String>>,
}

impl RotatingRefresh {
    fn new(database: &Database, meanwhile: Meanwhile) -> Self {
        Self {
            database: database.clone(),
            meanwhile,
            seen: Default::default(),
        }
    }
}

impl ProviderAdapter for RotatingRefresh {
    fn spec(&self) -> &'static Provider {
        CUSTOM.spec()
    }

    fn prepare_request(
        &self,
        model: &Model,
        request: &ChatRequest,
        stream: bool,
    ) -> anyhow::Result<PreparedRequest> {
        CUSTOM.prepare_request(model, request, stream)
    }

    fn auth_headers(&self, model: &Model, credential: &str) -> anyhow::Result<Vec<HeaderPair>> {
        CUSTOM.auth_headers(model, credential)
    }

    fn parse_response(
        &self,
        model: &Model,
        raw: &Value,
        tools: &[ToolDefinition],
    ) -> anyhow::Result<ChatResponse> {
        CUSTOM.parse_response(model, raw, tools)
    }

    fn stream_parser(
        &self,
        model: &Model,
        tools: Vec<ToolDefinition>,
    ) -> Box<dyn ProviderStreamParser> {
        CUSTOM.stream_parser(model, tools)
    }

    fn refresh_remote<'a>(
        &'a self,
        client: &'a AdapterClient,
        stored_credential: &'a str,
        _region: &'a str,
    ) -> ProviderFuture<'a, crate::providers::ProviderRemoteState> {
        Box::pin(async move {
            self.seen.lock().unwrap().push(stored_credential.to_owned());
            let saved = match &self.meanwhile {
                Meanwhile::WaitsForWriter {
                    before_rotation,
                    saving,
                } => {
                    before_rotation.entered.notify_one();
                    before_rotation.release.notified().await;
                    let mut write = std::pin::pin!(client.token_received(ROTATED.to_owned()));
                    assert!(futures_util::poll!(write.as_mut()).is_pending());
                    saving.notify_one();
                    write.await?
                }
                _ => client.token_received(ROTATED.to_owned()).await?,
            };
            assert_eq!(
                provider_queries::credential_blob(&self.database, ACCOUNT)
                    .await?
                    .as_deref(),
                Some(ROTATED),
                "the token commits before the follow-up step"
            );
            match &self.meanwhile {
                Meanwhile::Nothing | Meanwhile::WaitsForWriter { .. } => {}
                Meanwhile::DiscoveryFails => {
                    anyhow::bail!("Provider discovery failed after rotation.")
                }
                Meanwhile::TheAccountChanges => {
                    provider_queries::advance_account_epoch(&self.database, "owner", ACCOUNT)
                        .await?;
                }
                Meanwhile::TheAccountIsDeleted => {
                    provider_queries::delete_account(&self.database, "custom", ACCOUNT).await?;
                }
                Meanwhile::Waits(pause) => {
                    pause.entered.notify_one();
                    pause.release.notified().await;
                }
            }
            Ok(crate::providers::ProviderRemoteState {
                models: Vec::new(),
                subscription_quota: crate::providers::quota::Status::Unavailable,
                payg: crate::providers::payg::Status::Unavailable,
                account_label: None,
                updated_credential: (!saved).then(|| ROTATED.to_owned()),
                codex_usage: None,
            })
        })
    }
}

// Connect the account with its first secret; it is at revision 2 afterwards.
async fn connect(
    resources: &RuntimeResources,
    caller: &AuthenticatedCaller,
) -> tokio::task::JoinHandle<()> {
    let (url, server) = catalog_server(1).await;
    let request = credential_edit(&url, "connect", "first-secret", "label", None);
    let connected = connect_account(
        &resources.store.database,
        &resources.credentials,
        "owner",
        &request,
        caller,
    )
    .await
    .unwrap();
    assert_eq!(connected.revision, Some(2));
    server
}

async fn refresh(
    adapter: &dyn ProviderAdapter,
    resources: &RuntimeResources,
    caller: &AuthenticatedCaller,
    operation: &str,
    expected_revision: i64,
) -> anyhow::Result<kanto_contracts::providers::accounts::AccountRefreshView> {
    refresh_with(
        adapter,
        &resources.store.database,
        &resources.credentials,
        "owner",
        ACCOUNT,
        operation,
        &effect_id("observation-refresh", operation)?,
        expected_revision,
        caller,
    )
    .await
}

async fn stored(resources: &RuntimeResources) -> Option<String> {
    crate::credentials::service::credential(
        &resources.store.database,
        &resources.credentials,
        ACCOUNT,
    )
    .await
    .unwrap()
}

async fn receipt(resources: &RuntimeResources, operation: &str) -> String {
    account_operation_status(
        &resources.store.database,
        "owner",
        &format!("observation-refresh:{operation}"),
    )
    .await
    .unwrap()
    .status
}

async fn provider_keys(resources: &RuntimeResources) -> usize {
    sqlx::query_scalar::<_, i64>("select count(*) from provider_credentials")
        .fetch_one(resources.store.database.sqlite_pool().unwrap())
        .await
        .unwrap() as usize
}

async fn finish(resources: RuntimeResources, server: tokio::task::JoinHandle<()>) {
    server.abort();
    let _ = server.await;
    assert!(resources
        .handles
        .lifecycle
        .shutdown(Duration::from_secs(1))
        .await
        .clean());
}

#[tokio::test]
async fn a_rotation_is_stored_without_advancing_the_observation_revision() {
    let (_root, resources, caller, _) = fixture().await;
    let server = connect(&resources, &caller).await;
    let database = &resources.store.database;
    let before = provider_queries::credential_blob(database, ACCOUNT)
        .await
        .unwrap();
    let adapter = RotatingRefresh::new(database, Meanwhile::Nothing);
    let epoch = || async {
        sqlx::query_scalar::<_, i64>(
            "select epoch from connector_authority_epochs where kind='account_scope' and id=$1",
        )
        .bind(ACCOUNT)
        .fetch_one(database.sqlite_pool().unwrap())
        .await
        .unwrap()
    };
    let before_epoch = epoch().await;

    let refreshed = refresh(&adapter, &resources, &caller, "rotate", 2)
        .await
        .unwrap();
    assert_eq!(
        refreshed.revision, 3,
        "same-account rotation publishes once without revoking permissions"
    );
    assert_eq!(
        epoch().await,
        before_epoch,
        "token rotation must preserve sender grants"
    );
    assert_eq!(receipt(&resources, "rotate").await, "connected");
    assert_eq!(stored(&resources).await.as_deref(), Some(ROTATED));
    assert_ne!(
        provider_queries::credential_blob(database, ACCOUNT)
            .await
            .unwrap(),
        before
    );
    assert_eq!(provider_keys(&resources).await, 1);
    finish(resources, server).await;
}

#[tokio::test]
async fn shutdown_drains_a_queued_rotation_after_the_effect_grace() {
    let (_root, resources, caller, _) = fixture().await;
    let server = connect(&resources, &caller).await;
    let lifecycle = &resources.handles.lifecycle;
    let before_rotation = Arc::new(Pause::default());
    let saving = Arc::new(tokio::sync::Notify::new());
    let adapter = RotatingRefresh::new(
        &resources.store.database,
        Meanwhile::WaitsForWriter {
            before_rotation: before_rotation.clone(),
            saving: saving.clone(),
        },
    );
    let (running, running_caller) = (resources.clone(), caller.clone());
    let refreshing = lifecycle
        .spawn(OwnedWork::Effect, None, async move {
            refresh(&adapter, &running, &running_caller, "rotate-on-stop", 2).await
        })
        .unwrap();
    let ordinary = lifecycle
        .spawn(OwnedWork::Effect, None, std::future::pending::<()>())
        .unwrap();
    before_rotation.entered.notified().await;
    let writer = resources.store.database.write_transaction().await.unwrap();
    before_rotation.release.notify_one();
    saving.notified().await;

    let stopping = lifecycle.clone();
    let shutdown = tokio::spawn(async move { stopping.shutdown(Duration::ZERO).await });
    assert!(ordinary.await.unwrap_err().is_cancelled());
    assert!(
        refreshing.await.unwrap_err().is_cancelled(),
        "shutdown aborts the refresh without dropping the write"
    );
    assert!(
        !shutdown.is_finished(),
        "the rotation write is still waiting"
    );
    writer.commit().await.unwrap();

    let report = shutdown.await.unwrap();
    assert_eq!(
        report.effects_aborted, 2,
        "the refresh and ordinary effect were aborted"
    );
    assert_eq!(report.unjoined, 0);
    assert_eq!(stored(&resources).await.as_deref(), Some(ROTATED));
    finish(resources, server).await;
}

#[tokio::test]
async fn a_rotation_is_stored_even_when_a_later_check_fails() {
    let (_root, resources, caller, _) = fixture().await;
    let server = connect(&resources, &caller).await;
    let database = &resources.store.database;
    let original = stored(&resources).await.unwrap();
    // The provider rotates the credential, then the account changes under the
    // request: the check after the provider call refuses to publish.
    let adapter = RotatingRefresh::new(database, Meanwhile::TheAccountChanges);

    assert!(refresh(&adapter, &resources, &caller, "rotate-late", 2)
        .await
        .is_err());
    assert_eq!(
        receipt(&resources, "rotate-late").await,
        "outcome_unknown",
        "nothing was published"
    );
    assert_eq!(
        account_effects::revision(database, "owner", "custom", ACCOUNT)
            .await
            .unwrap(),
        Some(3),
        "only the change made meanwhile: no observation was published"
    );
    assert_eq!(
        stored(&resources).await.as_deref(),
        Some(ROTATED),
        "the provider retired the old credential, so the new one is the account's"
    );
    assert_eq!(provider_keys(&resources).await, 1);
    assert_eq!(*adapter.seen.lock().unwrap(), [original]);
    finish(resources, server).await;
}

#[tokio::test]
async fn discovery_failure_keeps_the_rotation_and_allows_a_new_operation_not_replay() {
    let (_root, resources, caller, _) = fixture().await;
    let server = connect(&resources, &caller).await;
    let database = &resources.store.database;
    let original = stored(&resources).await.unwrap();
    let before = provider_queries::publication_payload(database, "owner", ACCOUNT)
        .await
        .unwrap();
    let failing = RotatingRefresh::new(database, Meanwhile::DiscoveryFails);

    assert!(refresh(&failing, &resources, &caller, "discovery-fails", 2)
        .await
        .is_err());
    assert_eq!(stored(&resources).await.as_deref(), Some(ROTATED));
    let reopened = rusqlite::Connection::open(resources.credentials.path()).unwrap();
    let durable: String = reopened
        .query_row(
            "select protected_blob from provider_credentials where account_id=?1",
            [ACCOUNT],
            |row| row.get(0),
        )
        .unwrap();
    assert!(durable.starts_with(crate::credentials::vault::PREFIX));
    assert!(!durable.contains(ROTATED));
    assert_eq!(
        resources
            .store
            .database
            .vault()
            .unwrap()
            .unseal("provider", ACCOUNT, &durable)
            .unwrap(),
        ROTATED,
    );
    drop(reopened);
    assert_eq!(
        receipt(&resources, "discovery-fails").await,
        "outcome_unknown"
    );
    assert_eq!(
        provider_keys(&resources).await,
        1,
        "the saved token replaces only the retired secret"
    );
    assert_eq!(
        provider_queries::publication_payload(database, "owner", ACCOUNT)
            .await
            .unwrap(),
        before,
        "failed discovery publishes no observation or revision"
    );
    assert!(refresh(&failing, &resources, &caller, "discovery-fails", 2)
        .await
        .is_err());
    assert_eq!(*failing.seen.lock().unwrap(), [original]);

    let next = RotatingRefresh::new(database, Meanwhile::Nothing);
    assert_eq!(
        refresh(&next, &resources, &caller, "after-failure", 2)
            .await
            .unwrap()
            .revision,
        3
    );
    assert_eq!(*next.seen.lock().unwrap(), [ROTATED]);
    assert_eq!(receipt(&resources, "after-failure").await, "connected");
    assert_eq!(
        receipt(&resources, "discovery-fails").await,
        "failed",
        "the replacement settles the exact abandoned receipt"
    );
    assert_eq!(provider_keys(&resources).await, 1);
    finish(resources, server).await;
}

#[tokio::test]
async fn an_account_cannot_be_deleted_or_edited_while_its_refresh_is_in_flight() {
    let (_root, resources, caller, _) = fixture().await;
    let server = connect(&resources, &caller).await;
    let database = &resources.store.database;
    let pause = Arc::new(Pause::default());
    let adapter = Arc::new(RotatingRefresh::new(
        database,
        Meanwhile::Waits(pause.clone()),
    ));
    let (running, running_caller, running_adapter) =
        (resources.clone(), caller.clone(), adapter.clone());
    let refreshing = tokio::spawn(async move {
        refresh(
            &*running_adapter,
            &running,
            &running_caller,
            "rotate-in-flight",
            2,
        )
        .await
    });
    tokio::time::timeout(Duration::from_secs(5), pause.entered.notified())
        .await
        .unwrap();

    let deleted = delete_account(
        database,
        &resources.credentials,
        &caller,
        "custom",
        ACCOUNT,
        &resources.data_dir,
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(deleted.contains("in progress"), "{deleted}");
    let edit = kanto_contracts::providers::accounts::UpdateProviderAccountRequest {
        region: String::new(),
        method: String::new(),
        operation_id: "rename-in-flight".into(),
        expected_revision: 2,
        id: ACCOUNT.into(),
        provider_id: "custom".into(),
        label: "Renamed".into(),
        enabled: true,
    };
    let edited = update_account(database, "owner", &edit, &caller)
        .await
        .err()
        .expect("an edit is refused while the refresh runs")
        .to_string();
    assert!(edited.contains("in progress"), "{edited}");

    pause.release.notify_one();
    let refreshed = refreshing.await.unwrap().unwrap();
    assert_eq!(refreshed.revision, 3);
    assert_eq!(stored(&resources).await.as_deref(), Some(ROTATED));
    assert_eq!(
        provider_queries::account(database, "custom", ACCOUNT)
            .await
            .unwrap()
            .unwrap()
            .label,
        "label"
    );
    delete_account(
        database,
        &resources.credentials,
        &caller,
        "custom",
        ACCOUNT,
        &resources.data_dir,
    )
    .await
    .unwrap();
    assert_eq!(provider_keys(&resources).await, 0);
    finish(resources, server).await;
}
