//! Real tool dispatch without a Dioxus/Axum request context; no live inference.
use kanto_contracts::providers::wire::ToolCall;
use serde_json::{json, Value};

/// Fixture-only snapshot fault injection (enabled by runtime test-support), not
/// a public execution intent or a source of accepted backend authority.
fn rebind(
    request: &crate::agent_runtime::AdmittedRunRequest,
    key: &str,
    value: Value,
) -> crate::agent_runtime::AdmittedRunRequest {
    let mut map = serde_json::to_value(request).unwrap();
    map[key] = value;
    serde_json::from_value(map).unwrap()
}

mod native_faults;
pub(super) mod saved_budget;

#[tokio::test]
#[cfg(unix)]
async fn admitted_project_binding_and_new_file_previews_keep_written_content() {
    use kanto_contracts::projects::ProjectTarget;
    let fixture = crate::test_directory::TestDirectory::new("kanto-auto");
    let root = fixture.canonicalize().unwrap();
    for name in ["a", "b"] {
        std::fs::create_dir(root.join(name)).unwrap();
    }
    let data_dir = root.join("data");
    std::fs::create_dir(&data_dir).unwrap();
    let resources =
        kanto_runtime::policy::access::native_effect_fixture::in_memory_resources(&data_dir)
            .await
            .unwrap();
    let store = &resources.store;
    let hash = store
        .identity()
        .hash_password("disposable tool fixture password")
        .await
        .unwrap();
    store
        .identity()
        .create_initial_admin("owner", "owner", &hash, 1)
        .await
        .unwrap();
    let now = kanto_runtime::storage::unix_timestamp().unwrap() as i64;
    let session = store.identity().issue_session("owner", now).await.unwrap();
    let owner = store
        .identity()
        .authenticate(&session.token, now)
        .await
        .unwrap()
        .unwrap();
    let caller = kanto_runtime::identity::caller::AuthenticatedCaller::from_session(
        resources.clone(),
        session.token.clone(),
    )
    .await
    .unwrap();
    let _metadata = saved_budget::consent(&resources, &caller).await;
    let a = kanto_runtime::projects::selection::select(
        &store.database,
        &owner,
        ProjectTarget::Directory(root.join("a").to_str().unwrap().into()),
        None,
    )
    .await
    .unwrap();
    let b = kanto_runtime::projects::selection::select(
        &store.database,
        &owner,
        ProjectTarget::Directory(root.join("b").to_str().unwrap().into()),
        None,
    )
    .await
    .unwrap();
    let a_id = a.record.as_ref().unwrap().id;
    let b_id = b.record.as_ref().unwrap().id;
    let outside_text = "This file belongs to project b.\n";
    std::fs::write(root.join("b/pages.txt"), outside_text).unwrap();
    let (b_request, _) = saved_budget::admit_bot_for_project(
        &resources,
        &caller,
        "read-b",
        "read a file",
        &b.directory.as_ref().unwrap().id,
    )
    .await;
    kanto_runtime::policy::access::native_effect_fixture::scope(
        &resources,
        &caller,
        &b_request,
        "read-b",
        async {
            let read = ToolCall {
                id: "read-b-pages".into(),
                name: "file_read".into(),
                arguments: json!({"path":"pages.txt","offset":1}),
            };
            let result = execute_in_store(
                &resources,
                &b_request,
                b_request.chat_id(),
                "read-b",
                0,
                &read,
            )
            .await;
            assert!(result.ok, "{}", result.output);
            assert!(result.output.ends_with(outside_text), "{}", result.output);
            Ok(())
        },
    )
    .await
    .unwrap();
    let grant = &a.directory.as_ref().unwrap().id;
    let (request, _) =
        saved_budget::admit_bot_for_project(&resources, &caller, "auto", "write a file", grant)
            .await;
    let copy = kanto_runtime::bots::grants::copy_path(&data_dir, request.bot_id().unwrap(), grant);
    let chat = request.chat_id();
    let select = ToolCall {
        id: "select".into(),
        name: "set_chat_project".into(),
        arguments: json!({"project_id":a_id}),
    };
    let write = ToolCall {
        id: "write".into(),
        name: "file_patch".into(),
        arguments: json!({"patch":"*** Begin Patch\n*** Add File: nested/surprise.txt\n+A real preview\n*** End Patch"}),
    };
    kanto_runtime::policy::access::native_effect_fixture::scope(&resources, &caller, &request, "auto", async {
        assert_eq!(request.project_directory_id(), a.directory.as_ref().map(|d| d.id.as_str()));
        let result = execute_in_store(&resources,&request,chat,"auto",0,&select).await;
        assert!(result.ok,"{}",result.output);
        assert!(execute_in_store(&resources,&request,chat,"auto",0,&select).await.ok,"Same selection is idempotent");
        let preview = presentation(&write).await;
        assert!(preview.before.is_none(), "Presentation cannot read ahead of authorization");
        let written = execute_in_store(&resources,&request,chat,"auto",0,&write).await;
        assert!(written.ok, "{}", written.output);
        assert_eq!(std::fs::read_to_string(copy.join("nested/surprise.txt")).unwrap(),"A real preview\n");
        assert!(!root.join("a/nested/surprise.txt").exists());
        assert!(!root.join("b/nested/surprise.txt").exists());
        let empty = ToolCall { arguments:json!({"patch":"*** Begin Patch\n*** Add File: empty.txt\n*** End Patch"}),..write.clone() };
        assert!(execute_in_store(&resources,&request,chat,"auto",0,&empty).await.ok);
        assert_eq!(std::fs::read(copy.join("empty.txt")).unwrap().len(),0);
        let listing = ToolCall { id:"list".into(),name:"list_projects".into(),arguments:json!({}) };
        assert!(execute_in_store(&resources,&request,chat,"auto",0,&listing).await.output.contains("[current]"));
        // A plan too large to record as todos is still presented, and the list is left alone.
        let big_plan = ToolCall { id:"plan".into(),name:"propose_plan".into(),arguments:json!({"objective":"o".repeat(7000),"steps":[{"action":"one step"}]}) };
        let planned = execute_in_store(&resources,&request,chat,"auto",0,&big_plan).await;
        assert!(planned.ok, "{}", planned.output);
        assert!(planned.output.contains("todo list is unchanged"), "{}", planned.output);
        let switch = ToolCall { arguments:json!({"project_id":b_id}),..select.clone() };
        assert!(!execute_in_store(&resources,&request,chat,"auto",0,&switch).await.ok);
        std::os::unix::fs::symlink(root.join("b"),copy.join("escape")).unwrap();
        let escape = ToolCall { arguments:json!({"patch":"*** Begin Patch\n*** Add File: escape/blocked\n+blocked\n*** End Patch"}),..write.clone() };
        assert!(!execute_in_store(&resources,&request,chat,"auto",0,&escape).await.ok);
        assert!(!root.join("b/blocked").exists());
        let edit = ToolCall { id:"edit".into(), name:"file_patch".into(), arguments:json!({"patch":"*** Begin Patch\n*** Update File: nested/surprise.txt\n-A real preview\n+A checked edit\n*** End Patch"}) };
        let edited = execute_in_store(&resources,&request,chat,"auto",0,&edit).await;
        assert!(edited.ok, "{}", edited.output);
        let mut shown = presentation(&edit).await;
        complete_presentation(&mut shown, &edited);
        let Some(kanto_contracts::tools::project::ProjectToolDetails::FileEdits { files, .. }) = shown.project_details else { panic!("Missing applied diff") };
        assert_eq!(files[0].before, "A real preview\n");
        assert_eq!(files[0].after, "A checked edit\n");
        assert!(edited.output.starts_with("Updated nested/surprise.txt:"), "{}", edited.output);
        let repeated = execute_in_store(&resources,&request,chat,"auto",0,&edit).await;
        assert!(!repeated.ok && repeated.output.contains("Nothing was changed"));
        // The model can retrieve a middle page beyond both former truncation
        // limits, without shell execution or changing its frozen project.
        std::fs::write(copy.join("pages.txt"), format!("{}middle café  \r\ntail\n", "padding\n".repeat(40000))).unwrap();
        let read = ToolCall { id:"page".into(), name:"file_read".into(), arguments:json!({"path":"pages.txt","offset":40001,"limit":1}) };
        let page = execute_in_store(&resources,&request,chat,"auto",0,&read).await;
        assert!(page.ok, "{}", page.output);
        assert!(page.output.ends_with("middle café  \r\n"));
        assert!(page.output.contains("offset=40002"));
        std::fs::write(copy.join(" spaced.txt "), "exact path").unwrap();
        let spaced = ToolCall { arguments:json!({"path":" spaced.txt "}), ..read.clone() };
        assert_eq!(presentation(&spaced).await.target.as_deref(), Some(" spaced.txt "));
        assert!(execute_in_store(&resources,&request,chat,"auto",0,&spaced).await.output.ends_with("exact path"));
        for arguments in [json!({"path":"pages.txt","offset":0}), json!({"path":"pages.txt","offset":1.5}), json!({"path":"escape/pages.txt","offset":1})] {
            let invalid = ToolCall { arguments, ..read.clone() };
            assert!(!execute_in_store(&resources,&request,chat,"auto",0,&invalid).await.ok);
        }
        // A frozen handle does not survive revocation as fresh tool authority.
        kanto_runtime::storage::db::queries::projects::fixture_set_workspace_owner(&store.database, grant, "revoked").await.unwrap();
        for call in [edit, write.clone(), read, ToolCall { id:"read".into(),name:"file_read".into(),arguments:json!({"path":"nested/surprise.txt"}) }, ToolCall { id:"command".into(),name:"command_run".into(),arguments:json!({"command":"touch denied"}) }] {
            assert!(!execute_in_store(&resources,&request,chat,"auto",0,&call).await.ok);
        }
        assert!(presentation(&write).await.before.is_none());
        assert!(!copy.join("denied").exists());
        kanto_runtime::storage::db::queries::projects::fixture_set_workspace_owner(&store.database, grant, "owner").await.unwrap();
        Ok(())
    }).await.unwrap();
    let (_, saved, _, _, _) =
        kanto_runtime::storage::db::queries::runs::agent_run_execution(&store.database, "auto")
            .await
            .unwrap()
            .unwrap();
    let saved: crate::agent_runtime::AdmittedRunRequest = serde_json::from_str(&saved).unwrap();
    assert_eq!(
        saved.project_directory_id(),
        a.directory.as_ref().map(|d| d.id.clone()).as_deref()
    );
    assert_eq!(
        kanto_runtime::projects::selection::for_chat(&store.database, "owner", chat)
            .await
            .unwrap(),
        a
    );
    assert_eq!(
        kanto_runtime::projects::Projects::new(store.database.clone())
            .selected(&owner)
            .await
            .unwrap(),
        b.directory.map(|d| d.id),
        "The admitted project is chat-local, not a process/user-global selection"
    );
    // An explicit chat move after admission cannot give an unbound run
    // project authority that it never captured.
    let raced = saved_budget::admit_bot(&resources, &caller, "race", "write a file").await;
    let chat2 = raced.chat_id();
    kanto_runtime::conversations::service::set_chat_project_id(&store.database, chat2, Some(b_id))
        .await
        .unwrap();
    kanto_runtime::policy::access::native_effect_fixture::scope(
        &resources,
        &caller,
        &raced,
        "race",
        async {
            let denied = execute_in_store(&resources, &raced, chat2, "race", 0, &select).await;
            assert!(!denied.ok, "{}", denied.output);
            assert!(
                denied
                    .output
                    .contains("Select this project before starting a new run"),
                "{}",
                denied.output
            );
            assert!(crate::project_tools::selected_id().unwrap().is_none());
            Ok(())
        },
    )
    .await
    .unwrap();
    let (_, saved, _, _, _) =
        kanto_runtime::storage::db::queries::runs::agent_run_execution(&store.database, "race")
            .await
            .unwrap()
            .unwrap();
    assert!(
        serde_json::from_str::<crate::agent_runtime::AdmittedRunRequest>(&saved)
            .unwrap()
            .project_directory_id()
            .is_none()
    );
    assert_eq!(
        kanto_runtime::projects::selection::for_chat(&store.database, "owner", chat2)
            .await
            .unwrap()
            .record
            .unwrap()
            .id,
        b_id,
        "The refused selection must leave the explicit chat move intact"
    );
    assert_eq!(resources.handles.lifecycle.outstanding(), 0);
    assert!(resources
        .shutdown_owned_work(std::time::Duration::from_secs(5))
        .await
        .clean());
}

use super::*;
use kanto_runtime::storage::installed::DurableStore;

#[tokio::test]
async fn background_tools_use_frozen_identity_and_keep_project_visibility() {
    let data_dir =
        std::env::temp_dir().join(format!("kanto-background-tools-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&data_dir).unwrap();
    let store = DurableStore::connect_at("sqlite::memory:", &data_dir)
        .await
        .unwrap();
    let resources =
        crate::resources::RuntimeResources::from_store(store.clone(), &data_dir).unwrap();
    let hash = store
        .identity()
        .hash_password("disposable background fixture password")
        .await
        .unwrap();
    store
        .identity()
        .create_initial_admin("owner-a", "a", &hash, 1)
        .await
        .unwrap();
    kanto_runtime::storage::db::queries::identity::fixture_tool_visibility_subjects(
        &store.database,
    )
    .await
    .unwrap();
    let now = kanto_runtime::storage::unix_timestamp().unwrap() as i64;
    let session = store
        .identity()
        .issue_session("owner-a", now)
        .await
        .unwrap();
    let _owner = store
        .identity()
        .authenticate(&session.token, now)
        .await
        .unwrap()
        .unwrap();
    let caller = kanto_runtime::identity::caller::AuthenticatedCaller::from_session(
        resources.clone(),
        session.token.clone(),
    )
    .await
    .unwrap();
    let _metadata = saved_budget::consent(&resources, &caller).await;
    let chat = store.create_chat("Before").await.unwrap();
    let mut tx = store.database.transaction().await.unwrap();
    let _a = kanto_runtime::storage::db::queries::projects::create_owned_project(
        &mut tx,
        "A private",
        "/private/a",
        "owner-a",
    )
    .await
    .unwrap();
    let b = kanto_runtime::storage::db::queries::projects::create_owned_project(
        &mut tx,
        "B private",
        "/private/b",
        "owner-b",
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let request =
        saved_budget::admit(&resources, &caller, chat, "fixture-run", "inspect projects").await;
    let listing = ToolCall {
        id: "list".into(),
        name: "list_projects".into(),
        arguments: json!({"execution_principal":"owner-b"}),
    };
    let owned = resources.clone();
    let intent = request.clone();
    let call = listing.clone();
    let result = tokio::spawn(async move {
        execute_in_store(&owned, &intent, chat, "fixture-run", 0, &call).await
    })
    .await
    .unwrap();
    assert!(result.ok, "{}", result.output);
    assert!(result.output.contains("A private") && result.output.contains("/private/a"));
    assert!(!result.output.contains("B private") && !result.output.contains("/private/b"));
    let forbidden = ToolCall {
        id: "assign".into(),
        name: "set_chat_project".into(),
        arguments: json!({"project_id":b}),
    };
    assert!(
        !execute_in_store(&resources, &request, chat, "fixture-run", 0, &forbidden)
            .await
            .ok
    );
    let project =
        kanto_runtime::storage::db::queries::conversations::chat_project_id(&store.database, chat)
            .await
            .unwrap();
    assert_eq!(project, None);
    for principal in [None, Some("missing"), Some("reader")] {
        let denied = rebind(&request, "execution_principal", json!(principal));
        assert!(
            !execute_in_store(&resources, &denied, chat, "fixture-run", 0, &listing)
                .await
                .ok
        );
    }
    let wrong_chat = rebind(&request, "chat_id", json!(chat + 1));
    assert!(
        !execute_in_store(&resources, &wrong_chat, chat, "fixture-run", 0, &forbidden)
            .await
            .ok
    );
    kanto_runtime::storage::db::queries::identity::fixture_set_enabled(
        &store.database,
        "owner-a",
        false,
    )
    .await
    .unwrap();
    assert!(
        !execute_in_store(&resources, &request, chat, "fixture-run", 0, &listing)
            .await
            .ok
    );
    assert!(
        !execute_in_store(&resources, &request, chat, "fixture-run", 0, &forbidden)
            .await
            .ok
    );
    assert_eq!(resources.handles.lifecycle.outstanding(), 0);
    assert!(resources
        .shutdown_owned_work(std::time::Duration::from_secs(5))
        .await
        .clean());
    std::fs::remove_dir_all(data_dir).unwrap();
}
