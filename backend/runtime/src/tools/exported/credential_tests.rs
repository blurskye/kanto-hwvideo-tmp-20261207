//! Exported-tool credential concurrency and rotation through the real runtime.
use crate::accepted_fixture;
use crate::storage::db::test_support::Fixture;
use kanto_contracts::providers::wire::ToolCall;
use kanto_contracts::runs::access::AccessScope;
use serde_json::json;
mod in_flight_export;
#[path = "../project/effect_tests/original_fixture.rs"]
mod original_fixture;
fn call(name: &str, arguments: serde_json::Value) -> ToolCall {
    ToolCall {
        id: "call".into(),
        name: name.into(),
        arguments,
    }
}

static DIFFERENT_ACCOUNTS: in_flight_export::InFlightExport =
    in_flight_export::InFlightExport::new();
static ROTATING: in_flight_export::InFlightExport =
    in_flight_export::InFlightExport::rotating("rotated-");

// Two accounts, each bound to one provider-exported tool, and a running
// full-access run that pinned both bindings at admission.
async fn exported_tools_fixture() -> (Fixture, original_fixture::Original) {
    let fixture = Fixture::sqlite().await;
    let original = original_fixture::Original::new(&fixture).await;
    accepted_fixture::connect_file_account_as(
        &original.resources,
        &original.caller,
        "other",
        "other-account-connect",
    )
    .await;
    for (tool, account) in [
        ("custom__probe_one", "fixture"),
        ("custom__probe_two", "other"),
    ] {
        crate::storage::db::queries::providers::upsert_tool_binding(
            &fixture.database,
            &crate::providers::accounts::ProviderToolBinding {
                tool_name: tool.into(),
                provider_id: "custom".into(),
                account_id: account.into(),
                enabled: true,
                authorization_policy: "account_enabled".into(),
            },
            1,
        )
        .await
        .unwrap();
    }
    original
        .running(AccessScope::FullAccess, "run-exported")
        .await;
    (fixture, original)
}

#[tokio::test]
async fn registry_offers_only_default_provider_web_tools_in_workspace_write() {
    use crate::providers::accounts::{ProviderAccount, ProviderToolBinding};
    use crate::storage::db::queries::providers;
    let fixture = Fixture::sqlite().await;
    let original = original_fixture::Original::new(&fixture).await;
    let database = &fixture.database;
    let resources = &original.resources;
    let account = ProviderAccount {
        region: String::new(),
        method: "coding_plan".into(),
        id: "web-fixture".into(),
        provider_id: "zai".into(),
        label: "Web fixture".into(),
        enabled: true,
        credential_present: true,
    };
    crate::credentials::service::upsert_account(
        database,
        &resources.credentials,
        &account,
        Some("fixture-only"),
        1,
    )
    .await
    .unwrap();
    providers::claim_account_scope(database, "owner", &account.id)
        .await
        .unwrap();
    let observation = crate::providers::accounts::observation::Observation {
        model_revision: 0,
        models: Vec::new(),
        usage: kanto_contracts::providers::usage::ProviderUsage {
            subscription_quota: kanto_contracts::providers::quota::Status::Unavailable,
            payg: kanto_contracts::providers::payg::Status::Unavailable,
        },
        cached_at: 1,
        account_label: None,
    };
    // Only discovery eligibility is needed; the cached definitions avoid remote calls.
    providers::publish_account_observation(
        database,
        "owner",
        &account.id,
        &serde_json::to_string(&observation).unwrap(),
        0,
        true,
    )
    .await
    .unwrap();
    let mut tools = crate::providers::adapters::find_adapter("google", "gemini_signin")
        .unwrap()
        .exported_tools();
    assert_eq!(tools.len(), 2);
    for tool in &mut tools {
        tool.definition.name = match tool.presentation {
            kanto_contracts::tools::ToolPresentationKind::Search => "zai__web_search",
            _ => "zai__web_reader",
        }
        .into();
    }
    let mut other = tools[0].clone();
    other.definition.name = "zai__inspect".into();
    tools.push(other);
    for tool in &tools {
        providers::upsert_tool_binding(
            database,
            &ProviderToolBinding {
                tool_name: tool.definition.name.clone(),
                provider_id: account.provider_id.clone(),
                account_id: account.id.clone(),
                enabled: true,
                authorization_policy: "account_enabled".into(),
            },
            1,
        )
        .await
        .unwrap();
    }
    let pins = super::capture_accounts(database, "owner").await.unwrap();
    let (revision, _) = crate::providers::accounts::observation::account_observation(
        database,
        "owner",
        "zai",
        &account.id,
    )
    .await
    .unwrap();
    let key = serde_json::to_string(&(
        super::catalog_namespace(),
        "owner",
        "zai",
        &account.id,
        revision,
    ))
    .unwrap();
    // Plan declaration skips exported discovery; the selected search backend
    // must resolve its exact pinned schema even with a cold catalog.
    let plan_run = "cold-plan-web";
    let plan = accepted_fixture::queue(
        resources,
        &original.caller,
        serde_json::from_value(json!({
            "chat_id":1, "prompt":"Search the web",
            "mode":kanto_contracts::runs::AgentRunMode::Plan,
            "access_scope":AccessScope::WorkspaceWrite,
            "preferred_provider_id":"custom", "preferred_model_id":"fixture",
            "preferred_account_id":"fixture"
        }))
        .unwrap(),
        plan_run,
    )
    .await;
    assert!(crate::runs::lifecycle::mark_running(database, plan_run)
        .await
        .unwrap());
    assert_eq!(plan.mode, kanto_contracts::runs::AgentRunMode::Plan);
    let declared = crate::tools::registry::declared_tools(
        database,
        &resources.credentials,
        &resources.handles.provider_operations,
        &plan,
    )
    .await
    .unwrap();
    assert!(declared.direct.iter().any(|tool| tool.name == "web_search"));

    let name = "zai__web_search";
    let pin = &plan.tool_accounts[name];
    assert!(super::cached_tool("owner", "zai", &account.id, revision, name).is_none());
    static DISCOVERY: in_flight_export::InFlightExport =
        in_flight_export::InFlightExport::zai_discovery();
    let discovered = super::search_tool(
        database,
        &resources.credentials,
        &resources.handles.provider_operations,
        &DISCOVERY,
        "owner",
        plan_run,
        1,
        name,
        pin,
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(discovered.definition.name, name);
    crate::runs::lifecycle::settle(
        database,
        plan_run,
        crate::runs::lifecycle::TerminalStatus::Interrupted,
        Some("Plan discovery fixture finished."),
    )
    .await
    .unwrap();

    super::DYNAMIC_CATALOGS
        .get_or_init(Default::default)
        .lock()
        .unwrap()
        .insert(key.clone(), (std::time::Instant::now(), tools));
    for scope in [
        AccessScope::ReadOnly,
        AccessScope::WorkspaceWrite,
        AccessScope::FullAccess,
    ] {
        let run = format!("web-{}", scope.as_str());
        let mut request = original.running(scope, &run).await;
        assert_eq!(request.tool_accounts, pins);
        for name in ["zai__web_search", "zai__web_reader", "zai__inspect"] {
            let guard = super::ExportedDispatch {
                database: database.clone(),
                run: run.clone(),
                chat: 1,
                tool: name.into(),
                pin: pins[name].clone(),
                authority: None,
            };
            let authorized =
                crate::configuration::network::HttpDispatchGuard::authorize(&guard).await;
            assert_eq!(
                authorized.is_ok(),
                scope == AccessScope::FullAccess
                    || (scope == AccessScope::WorkspaceWrite && name != "zai__inspect"),
                "{scope:?}: {name}: {authorized:?}"
            );
        }
        request.preferred_provider_id = Some("zai".into());
        let tools = crate::tools::registry::declared_tools(
            database,
            &resources.credentials,
            &resources.handles.provider_operations,
            &request,
        )
        .await
        .unwrap();
        assert!(!tools
            .direct
            .iter()
            .chain(&tools.deferred)
            .any(|tool| crate::tools::registry::is_provider_search(&tool.name)));
        for name in ["web_search", "zai__web_reader"] {
            assert_eq!(
                tools.direct.iter().any(|tool| tool.name == name),
                scope != AccessScope::ReadOnly,
                "{scope:?}: {name}"
            );
        }
        assert!(!tools.direct.iter().any(|tool| tool.name == "web_fetch"));
        assert_eq!(
            tools
                .deferred
                .iter()
                .any(|tool| tool.name == "zai__inspect"),
            scope == AccessScope::FullAccess
        );
        // A disallowed reader must leave the native fetch available.
        request.allowed_tools = Some(vec!["web_fetch".into(), "web_search".into()]);
        let tools = crate::tools::registry::declared_tools(
            database,
            &resources.credentials,
            &resources.handles.provider_operations,
            &request,
        )
        .await
        .unwrap()
        .all();
        assert_eq!(
            tools.iter().any(|tool| tool.name == "web_fetch"),
            scope != AccessScope::ReadOnly
        );
        crate::runs::lifecycle::settle(
            database,
            &run,
            crate::runs::lifecycle::TerminalStatus::Interrupted,
            Some("Declaration fixture finished."),
        )
        .await
        .unwrap();
    }
    super::DYNAMIC_CATALOGS
        .get()
        .unwrap()
        .lock()
        .unwrap()
        .remove(&key);
    finish_exported_tools_fixture(fixture, original).await;
}

// One exported tool call on its own task, so a test can watch it from outside.
fn spawn_exported(
    fixture: &Fixture,
    original: &original_fixture::Original,
    adapter: &'static dyn crate::providers::adapter::ProviderAdapter,
    tool: &'static str,
) -> tokio::task::JoinHandle<anyhow::Result<kanto_contracts::tools::ProjectToolResult>> {
    let database = fixture.database.clone();
    let credentials = original.resources.credentials.clone();
    let operation = original.resources.handles.provider_operations.clone();
    tokio::spawn(async move {
        crate::tools::exported::execute_inner(
            &database,
            &credentials,
            &operation,
            adapter,
            "run-exported",
            1,
            &call(tool, json!({})),
        )
        .await
    })
}

async fn finish_exported_tools_fixture(fixture: Fixture, original: original_fixture::Original) {
    assert_eq!(original.resources.handles.lifecycle.outstanding(), 0);
    assert!(original
        .resources
        .shutdown_owned_work(std::time::Duration::from_secs(5))
        .await
        .clean());
    drop(original);
    drop(fixture);
}

#[tokio::test]
async fn catalog_skips_unrelated_accounts_and_static_tools_do_not_take_refresh_locks() {
    use crate::providers::accounts::{observation::Observation, ProviderAccount};
    use crate::storage::db::queries::providers;

    let (fixture, original) = exported_tools_fixture().await;
    let database = &fixture.database;
    let credentials = &original.resources.credentials;
    let operation = &original.resources.handles.provider_operations;
    let account = ProviderAccount {
        id: "google-fixture".into(),
        provider_id: "google".into(),
        method: "gemini_signin".into(),
        region: String::new(),
        label: "Google fixture".into(),
        enabled: true,
        credential_present: true,
    };
    crate::credentials::service::upsert_account(
        database,
        credentials,
        &account,
        Some("fixture-only"),
        1,
    )
    .await
    .unwrap();
    providers::claim_account_scope(database, "owner", &account.id)
        .await
        .unwrap();
    let observation = Observation {
        model_revision: 0,
        models: Vec::new(),
        usage: kanto_contracts::providers::usage::ProviderUsage {
            subscription_quota: kanto_contracts::providers::quota::Status::Unavailable,
            payg: kanto_contracts::providers::payg::Status::Unavailable,
        },
        cached_at: 1,
        account_label: None,
    };
    providers::publish_account_observation(
        database,
        "owner",
        &account.id,
        &serde_json::to_string(&observation).unwrap(),
        0,
        true,
    )
    .await
    .unwrap();
    let pins = std::collections::BTreeMap::from([(
        "gemini__web_search".into(),
        (account.provider_id.clone(), account.id.clone(), 1),
    )]);
    let assert_search = |catalog: Vec<(
        &'static dyn crate::providers::adapter::ProviderAdapter,
        kanto_contracts::providers::metadata::ProviderExportedTool,
        Vec<(String, Option<i64>)>,
    )>| {
        let (adapter, _, accounts) = catalog
            .iter()
            .find(|(_, tool, _)| tool.definition.name == "gemini__web_search")
            .expect("the pinned account's search tool must be listed");
        assert_eq!(adapter.spec().id, "google");
        assert_eq!(accounts.len(), 1);
        assert_eq!(accounts[0].0, account.id);
    };
    let lock = credentials.lock_account("fixture").await;
    let catalog = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        super::catalog_accounts_for(database, credentials, operation, "owner", Some(&pins)),
    )
    .await
    .expect("unrelated accounts must not delay pinned tool setup")
    .unwrap();
    assert_search(catalog);
    drop(lock);

    let lock = credentials.lock_account(&account.id).await;
    let catalog = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        super::catalog_accounts(database, credentials, operation, "owner"),
    )
    .await
    .expect("static account enumeration must not acquire its refresh lock")
    .unwrap();
    assert_search(catalog);
    drop(lock);
    finish_exported_tools_fixture(fixture, original).await;
}

// Tool calls for different accounts are in flight at the same moment, and no
// call holds the runtime-wide credential boundary while it runs.
#[tokio::test]
async fn exported_tool_calls_for_different_accounts_run_concurrently() {
    let (fixture, original) = exported_tools_fixture().await;
    let adapter: &'static in_flight_export::InFlightExport = &DIFFERENT_ACCOUNTS;
    let mut one = spawn_exported(&fixture, &original, adapter, "custom__probe_one");
    let mut two = spawn_exported(&fixture, &original, adapter, "custom__probe_two");
    tokio::select! {
        permit = adapter.entered.acquire_many(2) => permit.unwrap().forget(),
        early = &mut one => panic!("a tool call ended before reaching its provider: {early:?}"),
        early = &mut two => panic!("a tool call ended before reaching its provider: {early:?}"),
        _ = tokio::time::sleep(std::time::Duration::from_secs(20)) => {
            panic!("tool calls for different accounts must be in flight together")
        }
    }
    assert!(
        original
            .resources
            .handles
            .provider_operations
            .try_lock()
            .is_ok(),
        "a tool call in flight must not hold the runtime-wide credential boundary"
    );
    tokio::time::timeout(
        std::time::Duration::from_secs(2),
        crate::tools::exported::definitions(
            &fixture.database,
            &original.resources.credentials,
            &original.resources.handles.provider_operations,
            "owner",
            &crate::tools::exported::capture_accounts(&fixture.database, "owner")
                .await
                .unwrap(),
        ),
    )
    .await
    .expect("preparing declared tools must not wait for unrelated in-flight tools")
    .unwrap();
    adapter.release.add_permits(2);
    assert_eq!(one.await.unwrap().unwrap().output, "done");
    assert_eq!(two.await.unwrap().unwrap().output, "done");
    finish_exported_tools_fixture(fixture, original).await;
}

// A second call must wait for the first and use its committed rotation.
#[tokio::test]
async fn a_second_exported_tool_call_for_the_same_account_waits_for_the_first() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    let (fixture, original) = exported_tools_fixture().await;
    let adapter = &ROTATING;
    let first = spawn_exported(&fixture, &original, adapter, "custom__probe_one");
    reaches_provider(adapter).await;

    let waiting = Arc::new(tokio::sync::Notify::new());
    let gate: crate::projects::effect::LiveAuthority = Arc::new({
        let waiting = waiting.clone();
        let checks = AtomicUsize::new(0);
        move || {
            // The first check runs before polling the existing refresh lock.
            // A second check means that poll waited rather than acquiring it.
            if checks.fetch_add(1, Ordering::Relaxed) == 1 {
                waiting.notify_one();
            }
            Box::pin(async { Ok(()) })
        }
    });
    let database = fixture.database.clone();
    let credentials = original.resources.credentials.clone();
    let operation = original.resources.handles.provider_operations.clone();
    let mut second = tokio::spawn(crate::tools::dispatch::scope_effect(gate, async move {
        super::execute_inner(
            &database,
            &credentials,
            &operation,
            adapter,
            "run-exported",
            1,
            &call("custom__probe_one", json!({})),
        )
        .await
    }));
    tokio::select! {
        _ = waiting.notified() => {},
        _ = adapter.entered.acquire() => panic!("the second call must wait for the first"),
        early = &mut second => panic!("the second call must wait, not end: {early:?}"),
        _ = tokio::time::sleep(Duration::from_secs(20)) => panic!("second call did not reach the lock"),
    }
    adapter.release.add_permits(1);
    assert_eq!(first.await.unwrap().unwrap().output, "done");
    reaches_provider(adapter).await;
    assert_eq!(adapter.seen.lock().unwrap()[1], "rotated-1");
    adapter.release.add_permits(1);
    assert_eq!(second.await.unwrap().unwrap().output, "done");

    let saved = || {
        crate::credentials::service::credential(
            &fixture.database,
            &original.resources.credentials,
            "fixture",
        )
    };
    assert_eq!(saved().await.unwrap().as_deref(), Some("rotated-2"));
    crate::storage::db::test_support::execute(
        &fixture.database,
        "create trigger reject_rotation before update on provider_credentials when new.account_id='fixture' begin select raise(abort,'fixture rotation rejection'); end",
    )
    .await
    .unwrap();
    let third = spawn_exported(&fixture, &original, adapter, "custom__probe_one");
    reaches_provider(adapter).await;
    assert_eq!(adapter.seen.lock().unwrap()[2], "rotated-2");
    adapter.release.add_permits(1);
    let error = third.await.unwrap().unwrap_err();
    assert!(error.is::<crate::credentials::service::RotationPersistenceFailure>());
    assert!(
        format!("{error:#}").contains("fixture rotation rejection"),
        "unexpected rotation failure: {error:#}"
    );
    assert_eq!(saved().await.unwrap().as_deref(), Some("rotated-2"));
    finish_exported_tools_fixture(fixture, original).await;
}

async fn reaches_provider(adapter: &in_flight_export::InFlightExport) {
    tokio::time::timeout(
        std::time::Duration::from_secs(20),
        adapter.entered.acquire(),
    )
    .await
    .expect("the call must reach its provider")
    .unwrap()
    .forget();
}
