use super::*;
use std::{future::Future, task::Poll};

async fn poll_until<F: Future>(future: std::pin::Pin<&mut F>, ready: impl Fn() -> bool) {
    let mut future = future;
    tokio::time::timeout(
        Duration::from_secs(2),
        std::future::poll_fn(|cx| {
            assert!(future.as_mut().poll(cx).is_pending());
            if ready() {
                Poll::Ready(())
            } else {
                cx.waker().wake_by_ref();
                Poll::Pending
            }
        }),
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn close_rejects_changes_and_lsp_registered_after_its_cancellation_sweep() {
    let f = Fixture::new().await;
    f.install_fake();
    let version = f.open("main.rs", "unsaved", "rust").await.document;
    let document = f
        .service
        .document(&f.caller().await, &version)
        .await
        .unwrap();
    let lock = document.state.lock().await;
    let caller = f.caller().await;
    let sweep_key = (version.document_id.clone(), "sweep".into());
    let (cancel, swept) = watch::channel(false);
    f.service
        .pending
        .lock()
        .unwrap()
        .insert(sweep_key.clone(), (version.revision, cancel));
    let mut close = Box::pin(f.service.close(&caller, version.clone()));
    poll_until(close.as_mut(), || *swept.borrow()).await;
    f.service.pending.lock().unwrap().remove(&sweep_key);

    // Once change looks up and touches the document, its next await is the
    // state lock, already held here with close queued ahead of it.
    let before_change = Instant::now() - Duration::from_secs(1);
    *document.last_used.lock().unwrap() = before_change;
    let mut change = Box::pin(f.service.change(
        &caller,
        ChangeDocument {
            document: version.clone(),
            next_revision: 2,
            edits: vec![TextEdit {
                range: ByteRange { start: 0, end: 0 },
                text: "prefix".into(),
            }],
        },
    ));
    poll_until(change.as_mut(), || {
        *document.last_used.lock().unwrap() != before_change
    })
    .await;
    let mut lsp = Box::pin(f.service.lsp(
        &caller,
        LanguageRequest {
            document: version,
            server_id: "fixture".into(),
            request_id: "late".into(),
            operation: LanguageOperation::Hover { offset: 0 },
        },
    ));
    poll_until(lsp.as_mut(), || {
        !f.service.pending.lock().unwrap().is_empty()
    })
    .await;
    drop(lock);
    close.await.unwrap();
    for error in [change.await.unwrap_err(), lsp.await.unwrap_err()] {
        assert_eq!(error.downcast_ref::<LanguageRefusal>().unwrap().status, 410);
    }
    assert_eq!(document.state.lock().await.syntax.text, "unsaved");
    assert!(fixture_server::process_receipts(&f.root.join("project")).is_empty());
    assert_eq!(f.service.servers.available_permits(), 8);
    f.finish().await;
}

#[tokio::test]
async fn simultaneous_proposals_check_final_size_not_intermediate_size() {
    let f = Fixture::new().await;
    let text = "x".repeat(syntax::MAX_CONTENT);
    let version = f.open("main.rs", &text, "unknown").await.document;
    let end = text.len() as u32;
    let mut request = ValidateEdits {
        scope: f.scope.clone(),
        proposals: vec![BufferEditProposal {
            document: version.clone(),
            path: "main.rs".into(),
            edits: vec![
                TextEdit {
                    range: ByteRange { start: 0, end: 0 },
                    text: "a".into(),
                },
                TextEdit {
                    range: ByteRange {
                        start: end - 1,
                        end,
                    },
                    text: String::new(),
                },
            ],
        }],
    };
    f.service
        .validate_edits(&f.caller().await, request.clone())
        .await
        .unwrap();
    request.proposals[0].edits.pop();
    assert!(f
        .service
        .validate_edits(&f.caller().await, request.clone())
        .await
        .is_err());
    let duplicate = request.proposals[0].edits[0].clone();
    request.proposals[0].edits.push(duplicate);
    assert!(f
        .service
        .validate_edits(&f.caller().await, request)
        .await
        .is_err());
    assert_eq!(
        f.service
            .document(&f.caller().await, &version)
            .await
            .unwrap()
            .state
            .lock()
            .await
            .syntax
            .text,
        text
    );
    f.finish().await;
}

#[tokio::test]
#[cfg(target_os = "linux")]
async fn maintenance_stops_disabled_and_changed_registrations_with_active_buffers() {
    for disabled in [true, false] {
        let f = Fixture::new().await;
        f.install_fake();
        let version = f.open("main.rs", "active unsaved", "rust").await.document;
        let (_, pids) = f.cached_fake(&version).await;
        if disabled {
            let mut config = crate::configuration::service::load(&f.service.database, &f.principal)
                .await
                .unwrap();
            config.preferences.editor.language_servers =
                vec![kanto_contracts::configuration::LanguageServerChoice {
                    language: "rust".into(),
                    server_id: None,
                    formatting: false,
                    diagnostics: false,
                }];
            crate::configuration::service::save_verified(
                &f.resources,
                &f.configuration_caller,
                config,
            )
            .await
            .unwrap();
        } else {
            let mut config = f.fixture_config();
            config.args.push("--changed".into());
            lsp::register_server(&f.configuration_caller, config)
                .await
                .unwrap();
        }
        f.service
            .syntax(
                &f.caller().await,
                SyntaxRequest {
                    document: version.clone(),
                    range: ByteRange { start: 0, end: 14 },
                },
            )
            .await
            .unwrap();
        f.service.maintenance().await.unwrap();
        fixture_server::assert_stopped(&pids).await;
        assert_eq!(f.service.servers.available_permits(), 8);
        assert_eq!(
            f.service
                .document(&f.caller().await, &version)
                .await
                .unwrap()
                .state
                .lock()
                .await
                .syntax
                .text,
            "active unsaved"
        );
        f.finish().await;
    }
}

#[tokio::test]
#[cfg(target_os = "linux")]
async fn queued_agent_preparation_does_not_block_other_files_and_obeys_its_deadline() {
    let f = Fixture::new().await;
    f.install_fake();
    let caller = f.agent_caller(7).await;
    let other_caller = f.agent_caller(8).await;
    let mut scope = f.scope.clone();
    scope.chat_id = Some(7);
    scope.client_epoch = "agent".into();
    f.service
        .on_disk(
            &caller,
            &f.scope.project_directory_id,
            7,
            "main.rs",
            |_| Ok(LanguageOperation::Hover { offset: 0 }),
            Duration::from_secs(2),
            &|_: &str| true,
        )
        .await
        .unwrap();
    let document = f
        .service
        .documents
        .lock()
        .unwrap()
        .values()
        .find(|document| document.owner == DocumentOwner::Agent && document.scope == scope)
        .unwrap()
        .clone();
    let lock = document.state.lock().await;
    let mut queued = Box::pin(f.service.on_disk(
        &caller,
        &f.scope.project_directory_id,
        7,
        "main.rs",
        |_| Ok(LanguageOperation::Hover { offset: 0 }),
        Duration::from_millis(100),
        &|_: &str| true,
    ));
    poll_until(queued.as_mut(), || Arc::strong_count(&document) > 2).await;
    let (_, result) = f
        .service
        .on_disk(
            &other_caller,
            &f.scope.project_directory_id,
            8,
            "two.rs",
            |_| Ok(LanguageOperation::Hover { offset: 0 }),
            Duration::from_secs(2),
            &|_: &str| true,
        )
        .await
        .unwrap();
    assert!(matches!(result, LanguageResult::Hover { .. }));
    assert!(queued.await.unwrap_err().to_string().contains("deadline"));
    drop(lock);
    f.finish().await;
}
