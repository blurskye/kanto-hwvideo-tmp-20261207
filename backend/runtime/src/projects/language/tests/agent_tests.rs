//! The agent reads files from disk through the editor's language service.
use super::*;

async fn hover(f: &Fixture, caller: &LiveLanguageCaller, path: &str) -> Value {
    let (_, result) = f
        .service
        .on_disk(
            caller,
            &f.scope.project_directory_id,
            7,
            path,
            |_| Ok(LanguageOperation::Hover { offset: 0 }),
            Duration::from_secs(10),
            &|_: &str| true,
        )
        .await
        .unwrap();
    let LanguageResult::Hover { contents, .. } = result else {
        panic!("hover required: {result:?}")
    };
    serde_json::from_str(&contents[0]).unwrap()
}
fn agent_documents(f: &Fixture) -> usize {
    f.service
        .documents
        .lock()
        .unwrap()
        .values()
        .filter(|document| document.owner == DocumentOwner::Agent)
        .count()
}

#[tokio::test]
async fn cpp_only_registration_opens_agent_headers_as_cpp() {
    let f = Fixture::new().await;
    f.install_fake();
    let mut registry = lsp::read_registry(&f.root).unwrap();
    registry[0].language_id = "cpp".into();
    registry[0].file_extensions = vec!["h".into(), "hpp".into(), "cpp".into()];
    lsp::write_registry(&f.root, &registry).unwrap();
    std::fs::write(f.root.join("project/a.h"), "class Example {};\n").unwrap();
    let caller = f.agent_caller(7).await;
    let result = hover(&f, &caller, "a.h").await;
    assert_eq!(result["language"], "cpp");
    f.finish().await;
}

#[tokio::test]
async fn idle_servers_are_reclaimed_across_chats_without_losing_buffers() {
    let f = Fixture::new().await;
    f.install_fake();
    let caller = f.caller().await;
    for index in 0..9 {
        let path = format!("file-{index}.rs");
        let text = format!("unsaved buffer {index}");
        let mut scope = f.scope.clone();
        scope.chat_id = Some(index / 4 + 1);
        let opened = f
            .service
            .open(
                &f.caller().await,
                OpenDocument {
                    scope,
                    path,
                    language: "rust".into(),
                    revision: 1,
                    content: text.clone(),
                },
            )
            .await
            .unwrap();
        let reply = f
            .service
            .lsp(
                &caller,
                LanguageRequest {
                    document: opened.document,
                    server_id: "fixture".into(),
                    request_id: format!("hover-{index}"),
                    operation: LanguageOperation::Hover { offset: 0 },
                },
            )
            .await
            .unwrap();
        let LanguageResult::Hover { contents, .. } = reply.result else {
            panic!("hover")
        };
        let value: Value = serde_json::from_str(&contents[0]).unwrap();
        assert_eq!(value["text"].as_str(), Some(text.as_str()));
    }
    assert_eq!(f.service.documents.lock().unwrap().len(), 9);
    assert_eq!(f.service.servers.available_permits(), 0);
    f.finish().await;
}

#[tokio::test]
async fn a_bot_language_server_stays_in_the_bots_recorded_copy() {
    use kanto_contracts::bots::{BotProjects, EngineConfig, NewBot};

    let f = Fixture::new().await;
    f.install_fake();
    let source = f.root.join("project");
    let bot = crate::bots::create(
        &f.service.database,
        &f.principal,
        &NewBot {
            name: "Language fixture".into(),
            engine: EngineConfig::Host,
            projects: BotProjects {
                any_project: true,
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let copy = f.root.join("recorded-copy");
    std::fs::create_dir(&copy).unwrap();
    std::fs::write(copy.join("main.rs"), "copy text").unwrap();
    let (device, inode) = Directory::identity(copy.to_str().unwrap()).unwrap();
    let mut project = f.agent_project(7).await;
    crate::storage::db::queries::bots::save_copy(
        &f.service.database,
        f.principal.user_id(),
        &bot.id,
        &project.id,
        (copy.to_str().unwrap(), &device, &inode),
    )
    .await
    .unwrap();
    Arc::make_mut(&mut project.request).bot_id = Some(bot.id);
    let source_binding = project.clone();
    project.directory = Arc::new(Directory::at(&copy).unwrap());
    let caller_for = |project| {
        LiveLanguageCaller::for_run(
            f.service.runtime_id().into(),
            f.identity.clone(),
            f.principal.user_id(),
            Some(kanto_contracts::runs::access::AccessScope::FullAccess),
            Arc::new(|| Box::pin(async { Ok(()) })),
            project,
        )
    };
    let caller = caller_for(project).await.unwrap();
    let result = hover(&f, &caller, "main.rs").await;
    assert_eq!(result["text"], "copy text");
    assert_eq!(result["cwd"], copy.to_str().unwrap());
    assert_eq!(
        std::fs::read_to_string(source.join("main.rs")).unwrap(),
        "disk content\n"
    );

    let wrong = caller_for(source_binding).await.unwrap();
    let refused = f
        .service
        .on_disk(
            &wrong,
            &f.scope.project_directory_id,
            7,
            "main.rs",
            |_| Ok(LanguageOperation::Diagnostics),
            Duration::from_secs(10),
            &|_: &str| true,
        )
        .await;
    assert!(refused
        .unwrap_err()
        .to_string()
        .contains("physical run directory"));
    f.finish().await;
}

#[tokio::test]
async fn a_stopped_agent_cannot_start_language_work() {
    let f = Fixture::new().await;
    f.install_fake();
    let live = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let guard = live.clone();
    let caller = LiveLanguageCaller::for_run(
        f.service.runtime_id().into(),
        f.identity.clone(),
        f.principal.user_id(),
        Some(kanto_contracts::runs::access::AccessScope::FullAccess),
        Arc::new(move || {
            let guard = guard.clone();
            Box::pin(async move {
                anyhow::ensure!(
                    guard.load(std::sync::atomic::Ordering::Acquire),
                    "Run stopped"
                );
                Ok(())
            })
        }),
        f.agent_project(7).await,
    )
    .await
    .unwrap();
    std::fs::write(f.root.join("project/a.rs"), "fn main() {}\n").unwrap();
    live.store(false, std::sync::atomic::Ordering::Release);
    let result = f
        .service
        .on_disk(
            &caller,
            &f.scope.project_directory_id,
            7,
            "a.rs",
            |_| Ok(LanguageOperation::Hover { offset: 0 }),
            Duration::from_secs(10),
            &|_: &str| true,
        )
        .await;
    assert!(result.unwrap_err().to_string().contains("Run stopped"));
    assert_eq!(agent_documents(&f), 0);
    f.finish().await;
}

#[tokio::test]
async fn a_document_follows_the_file_and_each_chat_keeps_a_few() {
    let f = Fixture::new().await;
    f.install_fake();
    let caller = f.agent_caller(7).await;
    let mut editor_scope = f.scope.clone();
    editor_scope.chat_id = Some(7);
    editor_scope.client_epoch = "agent".into();
    let editor = f
        .service
        .open(
            &f.caller().await,
            OpenDocument {
                scope: editor_scope,
                path: "a.rs".into(),
                language: "rust".into(),
                revision: u64::MAX,
                content: "unsaved".into(),
            },
        )
        .await
        .unwrap()
        .document;

    let project = f.root.join("project");
    std::fs::write(project.join("a.rs"), "first").unwrap();
    let first = hover(&f, &caller, "a.rs").await;
    assert_eq!(
        (first["text"].as_str(), first["version"].as_u64()),
        (Some("first"), Some(1))
    );
    // The same open document is brought up to date, not opened again.
    std::fs::write(project.join("a.rs"), "second").unwrap();
    let second = hover(&f, &caller, "a.rs").await;
    assert_eq!(
        (second["text"].as_str(), second["version"].as_u64()),
        (Some("second"), Some(2))
    );
    assert_eq!(first["pid"], second["pid"]);
    assert_eq!(agent_documents(&f), 1);

    for name in ["b.rs", "c.rs", "d.rs", "e.rs"] {
        std::fs::write(project.join(name), name).unwrap();
        hover(&f, &caller, name).await;
    }
    assert_eq!(agent_documents(&f), 4);
    // Matching public scope and path must not let the agent change or evict the editor buffer.
    let retained = f
        .service
        .document(&f.caller().await, &editor)
        .await
        .unwrap();
    assert_eq!(retained.state.lock().await.syntax.text, "unsaved");

    let missing = f
        .service
        .on_disk(
            &caller,
            &f.scope.project_directory_id,
            7,
            "gone.rs",
            |_| Ok(LanguageOperation::Diagnostics),
            Duration::from_secs(10),
            &|_: &str| true,
        )
        .await;
    assert!(missing.is_err());
    f.finish().await;
}
