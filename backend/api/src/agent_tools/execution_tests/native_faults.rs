//! An admitted project binding cannot bypass the frozen native capture.
//! Positive effects below reuse the same writer, resources, lease and hooks.
use super::*;

#[cfg(target_os = "linux")]
#[tokio::test]
async fn missing_native_scope_refuses_but_original_installed_scope_publishes_exact_bytes() {
    use kanto_contracts::projects::ProjectTarget;
    let fixture = crate::test_directory::TestDirectory::new("native-tool-scope");
    let root = fixture.canonicalize().unwrap();
    let project = root.join("project");
    std::fs::create_dir(&project).unwrap();
    let data_dir = root.join("data");
    std::fs::create_dir(&data_dir).unwrap();
    let resources =
        kanto_runtime::policy::access::native_effect_fixture::in_memory_resources(&data_dir)
            .await
            .unwrap();
    let store = &resources.store;
    let hash = store
        .identity()
        .hash_password("original native scope fixture")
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
    let caller = kanto_runtime::identity::caller::AuthenticatedCaller::from_session(
        resources.clone(),
        session.token,
    )
    .await
    .unwrap();
    let _metadata = saved_budget::consent(&resources, &caller).await;
    let selected = kanto_runtime::projects::selection::select(
        &store.database,
        caller.principal(),
        ProjectTarget::Directory(project.to_str().unwrap().into()),
        None,
    )
    .await
    .unwrap();
    let grant = &selected.directory.as_ref().unwrap().id;
    let (request, directory) = saved_budget::admit_bot_for_project(
        &resources,
        &caller,
        "native-scope",
        "write exact bytes",
        grant,
    )
    .await;
    let copy = kanto_runtime::bots::grants::copy_path(&data_dir, request.bot_id().unwrap(), grant);
    let chat = request.chat_id();
    let select = ToolCall {
        id: "select".into(),
        name: "set_chat_project".into(),
        arguments: json!({"project_id":selected.record.unwrap().id}),
    };
    let exact = "日本\n👩‍💻 é ▎\nfinal newline\n";
    let lines: String = exact.lines().map(|line| format!("+{line}\n")).collect();
    let write = ToolCall {
        id: "write".into(),
        name: "file_patch".into(),
        arguments: json!({"patch": format!("*** Begin Patch\n*** Add File: file.txt\n{lines}*** End Patch")}),
    };
    // This deliberately demonstrates the old insufficient lease-only fixture.
    // No hooks are deleted/replaced and positive expectations remain positive.
    kanto_runtime::projects::lease::scope(
        Some((grant.clone(), std::sync::Arc::new(directory))),
        async {
            assert!(
                execute_in_store(&resources, &request, chat, "native-scope", 0, &select)
                    .await
                    .ok
            );
            let result =
                execute_in_store(&resources, &request, chat, "native-scope", 0, &write).await;
            assert!(!result.ok);
            assert!(
                result.output.contains("frozen native event scope"),
                "{}",
                result.output
            );
            assert!(!copy.join("file.txt").exists());
            Ok::<(), std::convert::Infallible>(())
        },
    )
    .await
    .unwrap();
    let accepted =
        kanto_runtime::runs::service::load_execution_fixture(&store.database, "native-scope")
            .await
            .unwrap()
            .unwrap()
            .1;
    assert_eq!(
        accepted.project_directory_id(),
        selected.directory.as_ref().map(|grant| grant.id.as_str())
    );
    let snapshot = serde_json::to_vec(&accepted).unwrap();
    kanto_runtime::policy::access::native_effect_fixture::scope(
        &resources,
        &caller,
        &accepted,
        "native-scope",
        async {
            let result =
                execute_in_store(&resources, &accepted, chat, "native-scope", 0, &write).await;
            assert!(result.ok, "{}", result.output);
            assert_eq!(
                std::fs::read(copy.join("file.txt")).unwrap(),
                exact.as_bytes()
            );
            kanto_runtime::runs::cancellation::request_cancellation(
                &store.database,
                "native-scope",
            )
            .await
            .unwrap();
            let denied = ToolCall {
                id: "after-stop".into(),
                arguments: json!({"patch":"*** Begin Patch\n*** Add File: file.txt\n+must not publish\n*** End Patch"}),
                ..write.clone()
            };
            assert!(
                !execute_in_store(&resources, &accepted, chat, "native-scope", 0, &denied)
                    .await
                    .ok
            );
            assert_eq!(
                std::fs::read(copy.join("file.txt")).unwrap(),
                exact.as_bytes()
            );
            Ok(())
        },
    )
    .await
    .unwrap();
    assert!(!project.join("file.txt").exists());
    let after =
        kanto_runtime::runs::service::load_execution_fixture(&store.database, "native-scope")
            .await
            .unwrap()
            .unwrap()
            .1;
    assert_eq!(serde_json::to_vec(&after).unwrap(), snapshot);
    assert_eq!(resources.handles.lifecycle.outstanding(), 0);
    assert!(resources
        .shutdown_owned_work(std::time::Duration::from_secs(5))
        .await
        .clean());
}
