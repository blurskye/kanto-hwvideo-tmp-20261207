use kanto_contracts::{
    configuration::Codemode, providers::wire::ToolCall, runs::AgentEvent, tools::ToolPresentation,
};
use kanto_runtime::tools::{codemode::execute, registry::builtin_tools};
use serde_json::{json, Value};
use std::{collections::HashMap, sync::atomic::AtomicUsize};

#[tokio::test]
async fn javascript_uses_normal_tools_and_records_inner_events() {
    use std::os::unix::fs::DirBuilderExt;
    let root = std::env::temp_dir().join(format!("js-tools-{}", uuid::Uuid::new_v4()));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&root)
        .unwrap();
    let root = std::fs::canonicalize(&root).unwrap();
    let store = kanto_runtime::storage::installed::DurableStore::connect("sqlite::memory:")
        .await
        .unwrap();
    let pool = store.database.sqlite_pool().unwrap();
    sqlx::query("insert into users(id,username,role,enabled,created_at,updated_at) values('owner','owner','admin',true,1,1)").execute(pool).await.unwrap();
    let now = kanto_runtime::storage::unix_timestamp().unwrap() as i64;
    let session = store.identity().issue_session("owner", now).await.unwrap();
    let owner = store
        .identity()
        .authenticate(&session.token, now)
        .await
        .unwrap()
        .unwrap();
    let project = kanto_runtime::projects::selection::select(
        &store.database,
        &owner,
        kanto_contracts::projects::ProjectTarget::Directory(root.to_str().unwrap().into()),
        None,
    )
    .await
    .unwrap();
    let data_dir = root.join("data");
    std::fs::create_dir_all(&data_dir).unwrap();
    let resources =
        crate::resources::RuntimeResources::from_store(store.clone(), &data_dir).unwrap();
    let caller = kanto_runtime::identity::caller::AuthenticatedCaller::from_session(
        resources.clone(),
        session.token,
    )
    .await
    .unwrap();
    let _metadata = super::execution_tests::saved_budget::consent(&resources, &caller).await;
    let mut configuration = kanto_runtime::configuration::service::load(&store.database, &owner)
        .await
        .unwrap();
    configuration.preferences.model_rules.all.codemode = Some(Codemode::Only);
    kanto_runtime::configuration::service::save_verified(&resources, &caller, configuration)
        .await
        .unwrap();
    let request = super::execution_tests::saved_budget::admit_bot_for_project(
        &resources,
        &caller,
        "js-test",
        "Write fixture files",
        project.directory.map(|directory| directory.id),
    )
    .await;
    let budget = AtomicUsize::new(0);
    let chat = request.chat_id();
    kanto_runtime::policy::access::native_effect_fixture::scope(&resources, &caller, &request, "js-test", async {
        let code = "await file.write({path:'a.txt',content:'hello\\n'}); let saved = await file.read('a.txt'); await todo.write({todos:[{content:'Read file',status:'completed'}]}); await todo.list()";
        let call = ToolCall { id:"first".into(), name:"exec".into(), arguments:json!({"code":code}) };
        let result = execute(&store.database, &data_dir, &resources.credential_store, &resources.credentials, &resources.handles, &request, chat, "js-test", 0, &call, &budget, builtin_tools()).await;
        assert!(result.ok, "{}", result.output);
        assert_eq!(std::fs::read_to_string(root.join("a.txt")).unwrap(), "hello\n");
        let audit: Value = serde_json::from_str(&result.output).unwrap();
        assert_eq!(audit["calls"].as_array().unwrap().len(), 4);
        assert!(audit["calls"].as_array().unwrap().iter().all(|c| c["event_recorded"] == true));
        // Each call keeps the script's own name for it.
        let methods: Vec<&str> = audit["calls"].as_array().unwrap().iter().map(|c| c["method"].as_str().unwrap()).collect();
        assert_eq!(methods, ["file.write", "file.read", "todo.write", "todo.list"]);
        let events = kanto_runtime::storage::db::queries::runs::agent_events_after(&store.database, "js-test", 0).await.unwrap();
        assert!(events.len() >= 8, "Each inner call has start and result events.");
        let mut starts = HashMap::new();
        let mut results = HashMap::new();
        for (_, event) in &events {
            match serde_json::from_str::<AgentEvent>(event).unwrap() {
                AgentEvent::ToolResult {
                    call_id,
                    name,
                    presentation_json,
                    ..
                } => {
                    let view: ToolPresentation =
                        serde_json::from_str(&presentation_json.unwrap()).unwrap();
                    assert!(call_id.starts_with("first:js:"), "{call_id}");
                    assert_eq!(view.parent_call_id.as_deref(), Some("first"));
                    assert!(results
                        .insert(call_id, (name, view.script_method.unwrap()))
                        .is_none());
                }
                AgentEvent::ToolStarted {
                    call_id,
                    name,
                    presentation_json,
                    ..
                } => {
                    let view: ToolPresentation =
                        serde_json::from_str(&presentation_json.unwrap()).unwrap();
                    let nested = ToolCall {
                        id: call_id.clone(),
                        name: name.clone(),
                        arguments: view.arguments.clone(),
                    };
                    let mut direct = kanto_runtime::tools::presentation::presentation(&nested).await;
                    direct.parent_call_id = Some(call.id.clone());
                    direct.script_method = view.script_method.clone();
                    assert!(view.script_method.as_deref().is_some_and(|name| name.contains('.')));
                    assert_eq!(view, direct);
                    assert!(starts
                        .insert(call_id, (name, view.script_method.unwrap()))
                        .is_none());
                }
                _ => {}
            }
        }
        assert_eq!(starts, results);
        for entry in audit["calls"].as_array().unwrap() {
            let id = entry["call_id"].as_str().unwrap();
            let (name, method) = starts.remove(id).expect("audit entry must have a unique start");
            assert_eq!(entry["name"].as_str(), Some(name.as_str()), "{id}");
            assert_eq!(entry["method"].as_str(), Some(method.as_str()), "{id}");
        }
        assert!(starts.is_empty(), "every start must appear in the audit");
        let second = ToolCall { id:"second".into(), arguments:json!({"code":"typeof saved"}), ..call.clone() };
        let result = execute(&store.database, &data_dir, &resources.credential_store, &resources.credentials, &resources.handles, &request, chat, "js-test", 0, &second, &budget, builtin_tools()).await;
        assert!(result.ok && result.output.contains("undefined"), "{}", result.output);
        let search = ToolCall { id:"search".into(), arguments:json!({"code":"await tools.search('grep')"}), ..call.clone() };
        let result = execute(&store.database, &data_dir, &resources.credential_store, &resources.credentials, &resources.handles, &request, chat, "js-test", 0, &search, &budget, builtin_tools()).await;
        assert!(result.ok && result.output.contains("file.grep"), "{}", result.output);
        let grep = ToolCall { id:"grep".into(), arguments:json!({"code":"await file.grep('hello')"}), ..call.clone() };
        let result = execute(&store.database, &data_dir, &resources.credential_store, &resources.credentials, &resources.handles, &request, chat, "js-test", 0, &grep, &budget, builtin_tools()).await;
        assert!(result.ok, "{}", result.output);
        let shell = ToolCall { id:"shell".into(), arguments:json!({"code":"let job = JSON.parse(await shell.execute({command:'printf done',background:true})); await shell.status({job_id:job.job_id,wait_seconds:5}); await shell.ls()"}), ..call.clone() };
        let result = execute(&store.database, &data_dir, &resources.credential_store, &resources.credentials, &resources.handles, &request, chat, "js-test", 0, &shell, &budget, builtin_tools()).await;
        if result.output.contains("Project command supervisor is unavailable") {
            eprintln!("Background command checks need user-systemd on the builder.");
        } else {
            assert!(result.ok && result.output.contains("printf done"), "{}", result.output);
        }
        let readonly = crate::agent_runtime::rebind_admitted(&request, |map| { map["access_scope"] = json!("read_only"); });
        let write = ToolCall { id:"denied".into(), arguments:json!({"code":"await file.write({path:'denied.txt',content:'no'})"}), ..call };
        let result = execute(&store.database, &data_dir, &resources.credential_store, &resources.credentials, &resources.handles, &readonly, chat, "js-test", 0, &write, &budget, builtin_tools()).await;
        assert!(!result.ok);
        assert!(!root.join("denied.txt").exists());
        Ok(())
    }).await.unwrap();
    std::fs::remove_dir_all(root).unwrap();
}
