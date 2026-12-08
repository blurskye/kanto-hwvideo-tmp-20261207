//! Disposable authority/dispatch fixtures. Loopback catalog only; no live inference, shell or host data.
use super::*;
use crate::accepted_fixture;
use crate::storage::db::{
    queries::runs,
    test_support::{self, Fixture},
};
use kanto_contracts::conversations::sessions::ChatRuntimeSelection;
use kanto_contracts::runs::AgentChatIntent;
use serde_json::json;
#[cfg(unix)]
mod authority_faults;
#[cfg(unix)]
mod native_effect_fixture;
#[path = "../../tools/project/effect_tests/original_fixture.rs"]
mod original_fixture;

fn frozen(scope: AccessScope, project: Option<String>) -> AdmittedRunRequest {
    let intent: AgentChatIntent = serde_json::from_value(json!({
        "chat_id": 1, "prompt": "Inspect then edit only if allowed",
        "access_scope": scope, "workspace_id": project
    }))
    .unwrap();
    let mut request = AdmittedRunRequest::from_intent(intent);
    request.execution_principal = Some("owner".into());
    request.instructions = Some("frozen rules".into());
    request.configuration = Some(Box::new(
        kanto_contracts::configuration::Configuration::default(),
    ));
    request.catalog_revision = Some(1);
    request.preferred_provider_id = Some("fixture".into());
    request.preferred_model_id = Some("fixture".into());
    request.preferred_account_id = Some("fixture".into());
    request
}

fn call(name: &str, arguments: serde_json::Value) -> ToolCall {
    ToolCall {
        id: format!("test-{name}"),
        name: name.into(),
        arguments,
    }
}

async fn store(database: &Database, id: &str, request: &AdmittedRunRequest) {
    runs::submissions::fixture::insert_agent_run(
        database,
        id,
        1,
        &request.encode_snapshot().unwrap(),
    )
    .await
    .unwrap();
    crate::runs::lifecycle::mark_running(database, id)
        .await
        .unwrap();
}

#[test]
fn scope_is_frozen_and_legacy_missing_provenance_is_not_repaired() {
    for scope in [
        AccessScope::ReadOnly,
        AccessScope::WorkspaceWrite,
        AccessScope::FullAccess,
    ] {
        let request = frozen(scope, None);
        let encoded = request.encode_snapshot().unwrap();
        let restored = AdmittedRunRequest::decode_stored_snapshot(&encoded).unwrap();
        assert_eq!(captured(&restored).unwrap(), scope);
        assert_eq!(restored.encode_snapshot().unwrap(), encoded);
        assert!(crate::runs::service::incomplete_snapshot_reason(&restored).is_none());
        let mut legacy: serde_json::Value = serde_json::from_str(&encoded).unwrap();
        legacy.as_object_mut().unwrap().remove("access_scope");
        let legacy = AdmittedRunRequest::decode_stored_snapshot(&legacy.to_string()).unwrap();
        assert_eq!(legacy.access_scope(), None);
        assert_eq!(
            crate::runs::service::incomplete_snapshot_reason(&legacy),
            Some(UNKNOWN_SCOPE)
        );
        assert!(require_tool(&legacy, &call("glob", json!({"pattern":"*"}))).is_err());
    }
}

#[test]
fn read_only_does_not_map_to_plan_and_plan_cannot_mutate_todos_in_read_only() {
    let mut read = frozen(AccessScope::ReadOnly, None);
    assert_eq!(read.mode, AgentRunMode::Build);
    assert!(require_tool(&read, &call("file_read", json!({"path":"source.rs"}))).is_ok());
    assert!(require_tool(&read, &call("set_chat_project", json!({"project_id":1}))).is_err());
    assert!(require_tool(&read, &call("todo_write", json!({"todos":[]}))).is_err());
    read.mode = AgentRunMode::Plan;
    assert!(require_tool(
        &read,
        &call(
            "propose_plan",
            json!({"objective":"inspect","steps":[{"action":"read"}]})
        )
    )
    .is_err());
    assert!(require_tool(&read, &call("file_read", json!({"path":"source.rs"}))).is_ok());
    assert!(require_tool(&read, &call("subagent_start", json!({}))).is_err());
}

#[test]
fn children_cannot_expand_scope_principal_or_project() {
    use AccessScope::{AutoReview, FullAccess, ReadOnly, WorkspaceWrite};
    let scopes = [ReadOnly, WorkspaceWrite, AutoReview, FullAccess];
    for (parent_scope, allowed) in [
        (ReadOnly, [true, false, false, false]),
        (WorkspaceWrite, [true, true, false, false]),
        (AutoReview, [true, true, true, false]),
        (FullAccess, [true, true, true, true]),
    ] {
        let parent = frozen(parent_scope, Some("directory-a".into()));
        for (child_scope, expected) in scopes.into_iter().zip(allowed) {
            let mut child = frozen(child_scope, Some("directory-a".into()));
            assert_eq!(
                require_child(&parent, &child).is_ok(),
                expected,
                "parent {parent_scope:?}, child {child_scope:?}"
            );
            child.project_directory_id = Some("directory-b".into());
            assert!(require_child(&parent, &child).is_err());
            child.project_directory_id = parent.project_directory_id.clone();
            child.execution_principal = Some("other".into());
            assert!(require_child(&parent, &child).is_err());
        }
    }
    let mut legacy = frozen(AccessScope::WorkspaceWrite, None);
    legacy.access_scope = None;
    assert!(require_child(&legacy, &frozen(AccessScope::WorkspaceWrite, None)).is_err());
}

#[tokio::test]
async fn restricted_declarations_omit_uncertain_effects_without_disabling_inference() {
    let fixture = Fixture::sqlite().await;
    let original = original_fixture::Original::new(&fixture).await;
    let operation = original.resources.handles.provider_operations.clone();
    let credentials = original.resources.credentials.clone();
    for scope in [
        AccessScope::ReadOnly,
        AccessScope::WorkspaceWrite,
        AccessScope::FullAccess,
    ] {
        let id = format!("run-{}", scope.as_str());
        let mut request = original.running(scope, &id).await;
        let snapshot = runs::agent_run_execution(&fixture.database, &id)
            .await
            .unwrap()
            .unwrap()
            .1;
        {
            request
                .configuration
                .as_mut()
                .unwrap()
                .preferences
                .model_rules
                .all
                .codemode = Some(kanto_contracts::configuration::Codemode::Only);
            // Scripting works at every access level; each inner call is checked on its own.
            assert_eq!(
                crate::tools::codemode::scripting(&request),
                kanto_contracts::configuration::Codemode::Only
            );
        }
        // All scopes retain the ordinary inference eligibility gate; no inference is invoked.
        crate::runs::service::require_current_authority(&fixture.database, &id)
            .await
            .unwrap();
        if scope != AccessScope::FullAccess {
            let adapter = crate::providers::adapters::find_adapter("openai", "").unwrap();
            let denied = crate::tools::exported::execute_inner(
                &fixture.database,
                &credentials,
                &operation,
                adapter,
                &id,
                1,
                &call("unbound_inspection", json!({})),
            )
            .await
            .unwrap_err();
            assert_eq!(
                denied.to_string(),
                "This tool needs Auto-review or Full access. Choose another access level."
            );
        }
        // A known web call passes access checks in write scopes, then stops at
        // the missing binding without credentials or a network request.
        let adapter = crate::providers::adapters::find_adapter("openai", "").unwrap();
        let unbound = crate::tools::exported::execute_inner(
            &fixture.database,
            &credentials,
            &operation,
            adapter,
            &id,
            1,
            &call("openai__web_search", json!({})),
        )
        .await
        .unwrap_err();
        if scope == AccessScope::ReadOnly {
            assert_eq!(
                unbound.to_string(),
                "Read only can't use the internet. Choose another access level."
            );
        } else {
            assert!(unbound.to_string().contains("not authorized"), "{unbound}");
        }
        let tools = crate::tools::registry::declared_tools(
            &fixture.database,
            &credentials,
            &operation,
            &request,
        )
        .await
        .unwrap()
        .all();
        assert!(tools.iter().any(|t| t.name == "file_read"));
        // The captured default file layer can expose memory in a restricted
        // chat, but may only declare search when app writes are forbidden.
        let memory = tools
            .iter()
            .find(|t| t.name == "memory")
            .expect("captured memory folder");
        if !permits(scope, Effect::AppMutation) {
            assert_eq!(memory, &crate::memory::tools::memory_file_search_tool());
            require_tool(
                &request,
                &call("memory", json!({"operation":"search","query":"fixture"})),
            )
            .expect("read-only memory search remains available");
            for operation in ["save", "update", "forget"] {
                let denied =
                    require_tool(&request, &call("memory", json!({"operation":operation})))
                        .expect_err("read-only memory cannot mutate");
                assert_eq!(
                    denied.to_string(),
                    "Read only can't save changes. Choose another access level."
                );
            }
            assert!(!tools.iter().any(|t| t.name == "tell_memory"));
        }
        assert_eq!(
            tools.iter().any(|t| t.name == "create_project"),
            scope == AccessScope::FullAccess
        );
        assert_eq!(
            tools.iter().any(|t| t.name == "file_patch"),
            scope != AccessScope::ReadOnly
        );
        #[cfg(target_os = "linux")]
        {
            assert!(tools.iter().any(|t| t.name == "command_run"));
            assert_eq!(
                crate::execution::engine::for_request(&request, &fixture.root, None)
                    .unwrap()
                    .describe()
                    .kind,
                if matches!(scope, AccessScope::ReadOnly | AccessScope::WorkspaceWrite) {
                    "sandbox"
                } else {
                    "host"
                }
            );
        }
        assert_eq!(
            tools.iter().any(|t| t.name == "web_fetch"),
            scope != AccessScope::ReadOnly
        );
        #[cfg(target_os = "linux")]
        assert_eq!(
            tools.iter().any(|t| t.name == "browser"),
            scope != AccessScope::ReadOnly
        );
        if scope != AccessScope::FullAccess {
            for tool in &tools {
                // The search-only memory declaration was checked against call policy above.
                if tool.name == "memory" && !permits(scope, Effect::AppMutation) {
                    continue;
                }
                assert!(
                    permits(scope, tool_effect(&tool.name)),
                    "{scope:?} declares {}",
                    tool.name
                );
            }
        }
        request.mode = AgentRunMode::Plan;
        let tools = crate::tools::registry::declared_tools(
            &fixture.database,
            &credentials,
            &operation,
            &request,
        )
        .await
        .unwrap()
        .all();
        assert_eq!(
            tools.iter().any(|t| t.name == "propose_plan"),
            scope != AccessScope::ReadOnly
        );
        assert!(!tools.iter().any(|t| t.name == "command_run"));
        assert_eq!(
            runs::agent_run_execution(&fixture.database, &id)
                .await
                .unwrap()
                .unwrap()
                .1,
            snapshot
        );
        crate::runs::lifecycle::settle(
            &fixture.database,
            &id,
            crate::runs::lifecycle::TerminalStatus::Interrupted,
            Some("Declaration-only fixture finished; no inference or effect completion claimed."),
        )
        .await
        .unwrap();
    }
    assert_eq!(original.resources.handles.lifecycle.outstanding(), 0);
    assert!(original
        .resources
        .shutdown_owned_work(std::time::Duration::from_secs(5))
        .await
        .clean());
    std::fs::remove_dir_all(&fixture.root).unwrap();
}

#[tokio::test]
async fn saved_chat_choice_does_not_mutate_a_running_scope_and_missing_save_preserves_choice() {
    let fixture = Fixture::sqlite().await;
    let original = original_fixture::Original::new(&fixture).await;
    let request = original.running(AccessScope::ReadOnly, "frozen").await;
    let snapshot = request.encode_snapshot().unwrap();
    let mut selection = ChatRuntimeSelection {
        access_scope: None,
        model_selection: None,
        chat_id: 1,
        agent_id: "a".into(),
        provider_id: "p".into(),
        model_id: "m".into(),
        thinking_variant: kanto_contracts::providers::ThinkingVariant::Default,
        worktree: None,
    };
    crate::conversations::service::save_chat_runtime(&original.caller, &selection)
        .await
        .unwrap();
    let mut tx = fixture.database.transaction().await.unwrap();
    crate::storage::db::queries::runs::chat_admission::save_access_scope(
        &mut tx,
        1,
        AccessScope::FullAccess,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    selection.access_scope = Some(AccessScope::ReadOnly); // stale model-selection save
    selection.model_id = "another".into();
    crate::conversations::service::save_chat_runtime(&original.caller, &selection)
        .await
        .unwrap();
    assert_eq!(
        crate::conversations::service::load_chat_runtime(&fixture.database, 1)
            .await
            .unwrap()
            .unwrap()
            .access_scope,
        Some(AccessScope::FullAccess)
    );
    assert_eq!(
        runs::agent_run_execution(&fixture.database, "frozen")
            .await
            .unwrap()
            .unwrap()
            .1,
        snapshot
    );
    assert!(require_bound(&fixture.database, &request, "frozen", 1)
        .await
        .is_ok());
    let mut wider = request.clone();
    wider.access_scope = Some(AccessScope::FullAccess);
    assert!(require_bound(&fixture.database, &wider, "frozen", 1)
        .await
        .is_err());
    crate::runs::cancellation::request_cancellation(&fixture.database, "frozen")
        .await
        .unwrap();
    assert!(require_bound(&fixture.database, &request, "frozen", 1)
        .await
        .is_err());
    assert_eq!(
        runs::agent_run_execution(&fixture.database, "frozen")
            .await
            .unwrap()
            .unwrap()
            .1,
        snapshot
    );
    assert_eq!(original.resources.handles.lifecycle.outstanding(), 0);
    assert!(original
        .resources
        .shutdown_owned_work(std::time::Duration::from_secs(5))
        .await
        .clean());
    std::fs::remove_dir_all(&fixture.root).unwrap();
}

#[tokio::test]
#[cfg(unix)]
async fn real_scoped_file_dispatch_enforces_write_command_and_external_access() {
    use std::sync::Arc;
    let fixture = Fixture::sqlite().await;
    let database = &fixture.database;
    test_support::seed_user(database, "owner").await;
    let inside = fixture.root.join("project");
    let outside = fixture.root.join("outside");
    std::fs::create_dir(&inside).unwrap();
    std::fs::create_dir(&outside).unwrap();
    std::fs::write(inside.join("file.txt"), "original").unwrap();
    std::os::unix::fs::symlink(&outside, inside.join("escape")).unwrap();
    let projects = crate::projects::Projects::new(database.clone());
    projects.migrate().await.unwrap();
    let (resources, caller) = accepted_fixture::resources(&fixture).await;
    accepted_fixture::connect_file_account(&resources, &caller).await;
    accepted_fixture::consent(&resources, &caller, 3, 8, 60).await;
    let principal = caller.principal();
    let selection = crate::projects::selection::create(
        database,
        principal,
        "Scoped test project",
        inside.to_str().unwrap(),
    )
    .await
    .unwrap();
    let project_id = selection.record.unwrap().id;
    let directory = selection.directory.unwrap();
    let credential_store = &resources.credential_store;
    let credentials = &resources.credentials;
    let handles = &resources.handles;
    for scope in [AccessScope::ReadOnly, AccessScope::WorkspaceWrite] {
        let intent = serde_json::from_value(
            json!({"chat_id":1,"prompt":"Inspect then edit only if allowed",
            "access_scope":scope,"workspace_id":directory.id,"preferred_provider_id":"custom",
            "preferred_model_id":"fixture","preferred_account_id":"fixture"}),
        )
        .unwrap();
        let id = format!("file-{}", scope.as_str().replace('_', "-"));
        let request = accepted_fixture::queue(&resources, &caller, intent, &id).await;
        assert!(crate::runs::lifecycle::mark_running(database, &id)
            .await
            .unwrap());
        native_effect_fixture::scope(&resources, &caller, &request, &id, async {
            let execute = |call: ToolCall| {
                let request = &request;
                let id = &id;
                let credentials = &credentials;
                let handles = &handles;
                let credential_store = &credential_store;
                let root = &fixture.root;
                async move {
                    crate::tools::orchestrator::execute_in_store(
                        database,
                        root,
                        credential_store,
                        credentials,
                        handles,
                        request,
                        1,
                        id,
                        0,
                        &call,
                        &[],
                        crate::tools::web_fetch::public_only,
                    )
                    .await
                }
            };
            let read = execute(call("file_read", json!({"path":"file.txt"}))).await;
            assert!(read.ok, "{}", read.output);
            let write = execute(call(
                "file_patch",
                json!({"patch":"*** Begin Patch\n*** Add File: file.txt\n+scoped\n*** End Patch"}),
            ))
            .await;
            assert_eq!(
                write.ok,
                scope == AccessScope::WorkspaceWrite,
                "{}",
                write.output
            );
            let escape = execute(call(
                "file_patch",
                json!({"patch":"*** Begin Patch\n*** Add File: escape/denied\n+outside\n*** End Patch"}),
            ))
            .await;
            assert!(!escape.ok);
            // Both sandboxed levels validate cwd before starting a command.
            let command = execute(call(
                "command_run",
                json!({"command":"DO NOT EXECUTE", "cwd":"../outside"}),
            ))
            .await;
            assert!(!command.ok, "{}", command.output);
            assert!(!command.output.contains("Access"), "{}", command.output);
            // Missing arguments stop workspace-write fetches before any network request.
            let fetch = execute(call("web_fetch", json!({}))).await;
            assert!(!fetch.ok, "{}", fetch.output);
            if scope == AccessScope::ReadOnly {
                assert_eq!(fetch.output, "Read only can't use the internet. Choose another access level.");
            } else {
                assert!(fetch.output.contains("Invalid web_fetch arguments"), "{}", fetch.output);
            }
            let denied = execute(call("provider_search", json!({"command":"DO NOT EXECUTE"}))).await;
            assert!(!denied.ok, "provider_search: {}", denied.output);
            assert_eq!(denied.output, "This tool needs Auto-review or Full access. Choose another access level.");
            // exec passes the access gate at every level; its inner calls are checked
            // one by one. Bad arguments still stop it before anything runs.
            let script = crate::tools::codemode::execute(
                database,
                &fixture.root,
                credential_store,
                credentials,
                handles,
                &request,
                1,
                &id,
                0,
                &call("exec", json!({"command":"DO NOT EXECUTE"})),
                &std::sync::atomic::AtomicUsize::new(0),
                &[],
            )
            .await;
            assert!(!script.ok, "exec: {}", script.output);
            assert_eq!(script.output, "Missing required argument: code");
            // Memory writes are app state: only runs that may change app state reach it.
            if scope == AccessScope::ReadOnly {
                let denied = execute(call("memory", json!({"command":"DO NOT EXECUTE"}))).await;
                assert!(!denied.ok, "memory: {}", denied.output);
                assert_eq!(denied.output, "Read only can't save changes. Choose another access level.");
            }
            // Creating a project needs full access; nothing is registered or created.
            let denied = execute(call(
                "create_project",
                json!({"title":"Denied","directory":outside.to_str().unwrap()}),
            ))
            .await;
            assert!(!denied.ok, "create_project: {}", denied.output);
            assert!(
                denied.output.contains("needs full access"),
                "{}",
                denied.output
            );
            if scope == AccessScope::ReadOnly {
                use crate::storage::db::queries::{conversations, registry};
                let project = conversations::chat_project_id(database, 1).await.unwrap();
                let tasks = registry::list_sidebar(database, "tasks").await.unwrap();
                let result =
                    execute(call("set_chat_project", json!({"project_id":project_id}))).await;
                assert!(!result.ok);
                assert_eq!(
                    result.output,
                    "Read only can't save changes. Choose another access level."
                );
                let result = execute(call("create_task", json!({"title":"Denied task"}))).await;
                assert!(!result.ok);
                assert!(
                    result.output.contains("needs full access"),
                    "{}",
                    result.output
                );
                assert_eq!(
                    conversations::chat_project_id(database, 1).await.unwrap(),
                    project
                );
                assert_eq!(
                    registry::list_sidebar(database, "tasks").await.unwrap(),
                    tasks
                );
                assert_eq!(
                    std::fs::read_to_string(inside.join("file.txt")).unwrap(),
                    "original"
                );
            }
            Ok::<_, anyhow::Error>(())
        })
        .await
        .unwrap();
        if scope == AccessScope::ReadOnly {
            crate::runs::lifecycle::settle(
                database,
                &id,
                crate::runs::lifecycle::TerminalStatus::Interrupted,
                Some("Disposable file dispatch finished; no model completion claimed."),
            )
            .await
            .unwrap();

            let intent = serde_json::from_value(json!({
                "chat_id":1,"prompt":"Plan the change","access_scope":scope,"mode":"plan",
                "preferred_provider_id":"custom","preferred_model_id":"fixture",
                "preferred_account_id":"fixture"
            }))
            .unwrap();
            let plan_id = "read-only-plan";
            let plan = accepted_fixture::queue(&resources, &caller, intent, plan_id).await;
            assert_eq!(plan.mode, AgentRunMode::Plan);
            assert!(crate::runs::lifecycle::mark_running(database, plan_id)
                .await
                .unwrap());
            let todos = crate::storage::db::queries::todos::load_todos(database, 1)
                .await
                .unwrap();
            let denied = crate::tools::orchestrator::execute_in_store(
                database,
                &fixture.root,
                credential_store,
                credentials,
                handles,
                &plan,
                1,
                plan_id,
                0,
                &call(
                    "propose_plan",
                    json!({"objective":"Inspect","steps":[{"action":"Read the source"}]}),
                ),
                &[],
                crate::tools::web_fetch::public_only,
            )
            .await;
            assert!(!denied.ok);
            assert_eq!(
                denied.output,
                "Read only can't save changes. Choose another access level."
            );
            assert_eq!(
                crate::storage::db::queries::todos::load_todos(database, 1)
                    .await
                    .unwrap(),
                todos
            );
            crate::runs::lifecycle::settle(
                database,
                plan_id,
                crate::runs::lifecycle::TerminalStatus::Interrupted,
                Some("Disposable plan dispatch finished."),
            )
            .await
            .unwrap();
        }
    }
    assert!(!outside.join("denied").exists());
    let other = projects
        .register(&principal, outside.to_str().unwrap())
        .await
        .unwrap();
    let opened = Arc::new(projects.open_frozen("owner", &other.id).await.unwrap());
    let workspace_run_id = format!(
        "file-{}",
        AccessScope::WorkspaceWrite.as_str().replace('_', "-")
    );
    let (_, request, _, _, _) = crate::runs::service::load_execution(database, &workspace_run_id)
        .await
        .unwrap()
        .unwrap();
    crate::projects::lease::scope(Some((other.id, opened)), async {
        assert!(require_bound(database, &request, &workspace_run_id, 1)
            .await
            .is_err());
        Ok::<_, anyhow::Error>(())
    })
    .await
    .unwrap();
    let intent = serde_json::from_value(
        json!({"chat_id":1,"prompt":"Inspect then edit only if allowed",
        "access_scope":"full_access","workspace_id":directory.id,"preferred_provider_id":"custom",
        "preferred_model_id":"fixture","preferred_account_id":"fixture"}),
    )
    .unwrap();
    crate::runs::lifecycle::settle(
        database,
        &workspace_run_id,
        crate::runs::lifecycle::TerminalStatus::Interrupted,
        Some("Disposable file scope probe finished."),
    )
    .await
    .unwrap();
    let full = accepted_fixture::queue(&resources, &caller, intent, "full-revoked").await;
    let created = fixture.root.join("created");
    std::fs::create_dir(&created).unwrap();
    assert!(
        crate::runs::lifecycle::mark_running(database, "full-revoked")
            .await
            .unwrap()
    );
    let creation = crate::tools::orchestrator::execute_in_store(
        database,
        &fixture.root,
        &credential_store,
        &credentials,
        &handles,
        &full,
        1,
        "full-revoked",
        0,
        &call(
            "create_project",
            json!({"title":"Created","directory":created.to_str().unwrap()}),
        ),
        &[],
        crate::tools::web_fetch::public_only,
    )
    .await;
    assert!(creation.ok, "{}", creation.output);
    assert!(
        creation.output.contains("Created project Created"),
        "{}",
        creation.output
    );
    let listed = crate::projects::selection::list(database, principal)
        .await
        .unwrap();
    let canonical = std::fs::canonicalize(&created).unwrap();
    assert!(listed
        .iter()
        .any(|p| p.title == "Created" && p.location.as_deref() == canonical.to_str()));
    // A missing folder is refused plainly and nothing is created.
    let missing = crate::tools::orchestrator::execute_in_store(
        database,
        &fixture.root,
        &credential_store,
        &credentials,
        &handles,
        &full,
        1,
        "full-revoked",
        0,
        &call(
            "create_project",
            json!({"title":"Missing","directory":fixture.root.join("missing").to_str().unwrap()}),
        ),
        &[],
        crate::tools::web_fetch::public_only,
    )
    .await;
    assert!(
        !missing.ok && missing.output.contains("doesn't exist"),
        "{}",
        missing.output
    );
    test_support::execute(database, "update users set enabled=false where id='owner'")
        .await
        .unwrap();
    assert!(require_bound(database, &full, "full-revoked", 1)
        .await
        .is_err());
    assert!(
        !crate::tools::orchestrator::execute_in_store(
            database,
            &fixture.root,
            &credential_store,
            &credentials,
            &handles,
            &full,
            1,
            "full-revoked",
            0,
            &call("set_chat_project", json!({"project_id":1})),
            &[],
            crate::tools::web_fetch::public_only
        )
        .await
        .ok
    );
}

#[tokio::test]
async fn dedicated_preference_write_preserves_runtime_fields_and_requires_current_ownership() {
    let fixture = Fixture::canonical().await;
    let database = &fixture.database;
    crate::storage::db::migrations::canonical::migrate(database)
        .await
        .unwrap();
    test_support::execute(database, "insert into users(id,username,role,enabled,created_at,updated_at) values('owner','owner','admin',true,0,0),('other','other','admin',true,0,0)").await.unwrap();
    test_support::seed_chat(database, 1).await;
    let (resources, caller) = accepted_fixture::resources(&fixture).await;
    let session = resources
        .store
        .identity()
        .issue_session("owner", crate::storage::unix_timestamp().unwrap() as i64)
        .await
        .unwrap();
    let revoked = crate::identity::caller::AuthenticatedCaller::from_session(
        resources.clone(),
        session.token.clone(),
    )
    .await
    .unwrap();
    // No fictitious model/empty second preference store is created.
    assert!(
        save_chat_access(&resources, &caller, 1, AccessScope::ReadOnly)
            .await
            .is_err()
    );
    assert!(
        crate::conversations::service::load_chat_runtime(database, 1)
            .await
            .unwrap()
            .is_none()
    );
    let mut configuration = crate::configuration::service::current(database)
        .await
        .unwrap();
    configuration.default_runtime = Some(
        kanto_contracts::conversations::sessions::DefaultRuntimeSelection {
            agent_id: "authoritative-agent".into(),
            provider_id: "openai".into(),
            model_id: "authoritative-model".into(),
            thinking_variant: kanto_contracts::providers::ThinkingVariant::High,
            model_selection: None,
        },
    );
    crate::configuration::service::save_verified(&resources, &caller, configuration)
        .await
        .unwrap();
    save_chat_access(&resources, &caller, 1, AccessScope::ReadOnly)
        .await
        .unwrap();
    let mut selection = crate::conversations::service::load_chat_runtime(database, 1)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(selection.agent_id, "authoritative-agent");
    assert_eq!(selection.model_id, "authoritative-model");
    assert_eq!(selection.access_scope, Some(AccessScope::ReadOnly));
    selection.model_id = "newer-model-selection".into();
    crate::conversations::service::save_chat_runtime(&caller, &selection)
        .await
        .unwrap();
    save_chat_access(&resources, &caller, 1, AccessScope::FullAccess)
        .await
        .unwrap();
    // A later generic save with stale Some(ReadOnly) still preserves the scope.
    crate::conversations::service::save_chat_runtime(&caller, &selection)
        .await
        .unwrap();
    let stored = crate::conversations::service::load_chat_runtime(database, 1)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.model_id, "newer-model-selection");
    assert_eq!(stored.agent_id, "authoritative-agent");
    assert_eq!(
        stored.thinking_variant,
        kanto_contracts::providers::ThinkingVariant::High
    );
    assert_eq!(stored.access_scope, Some(AccessScope::FullAccess));
    resources
        .store
        .identity()
        .revoke_session(&session.token)
        .await
        .unwrap();
    assert!(
        save_chat_access(&resources, &revoked, 1, AccessScope::WorkspaceWrite)
            .await
            .is_err()
    );

    test_support::execute(database, "update users set enabled=false where id='owner'")
        .await
        .unwrap();
    assert!(
        save_chat_access(&resources, &caller, 1, AccessScope::WorkspaceWrite)
            .await
            .is_err()
    );
    store(database, "task-owner", &frozen(AccessScope::ReadOnly, None)).await;
    test_support::seed_task(database, 99, "owned task").await;
    test_support::attach_task_execution(database, 99, "owned", "task-owner", 1).await;
    let other = crate::identity::caller::test_support::caller(&resources, "other")
        .await
        .unwrap();
    assert!(
        save_chat_access(&resources, &other, 1, AccessScope::WorkspaceWrite)
            .await
            .is_err()
    );
    assert_eq!(
        crate::conversations::service::load_chat_runtime(database, 1)
            .await
            .unwrap()
            .unwrap(),
        stored
    );
}
