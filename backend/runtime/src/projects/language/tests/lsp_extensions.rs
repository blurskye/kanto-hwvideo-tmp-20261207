//! Backend effects use only the existing disposable fake, never installed servers.
use super::*;

async fn configure(f: &Fixture, options: &[&str]) {
    let mut config = f.fixture_config();
    config.args.truncate(1);
    config
        .args
        .extend(options.iter().map(|option| (*option).to_owned()));
    register_fixture(f, config).await;
}

async fn register_fixture(f: &Fixture, config: kanto_contracts::lsp::LspServerConfig) {
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            match lsp::register_server(&f.configuration_caller, config.clone()).await {
                Ok(_) => break,
                Err(error)
                    if error
                        .downcast_ref::<std::io::Error>()
                        .is_some_and(|error| error.kind() == std::io::ErrorKind::WouldBlock) =>
                {
                    tokio::time::sleep(Duration::from_millis(10)).await
                }
                Err(error) => panic!("fixture registration failed: {error:#}"),
            }
        }
    })
    .await
    .expect("fixture registry stayed locked");
}
async fn operation(
    f: &Fixture,
    document: &DocumentVersion,
    operation: LanguageOperation,
) -> Result<LanguageResult> {
    Ok(f.service
        .lsp(
            &f.caller().await,
            LanguageRequest {
                document: document.clone(),
                server_id: String::new(),
                request_id: uuid::Uuid::new_v4().to_string(),
                operation,
            },
        )
        .await?
        .result)
}
fn assert_diagnostic(result: LanguageResult, text: &str, end: u32) {
    let LanguageResult::Diagnostics { items, incomplete } = result else {
        panic!("exact diagnostics required: {result:?}")
    };
    assert!(!incomplete);
    if text == "EMPTY" {
        assert!(items.is_empty());
        return;
    }
    assert_eq!(
        items,
        vec![LanguageDiagnostic {
            range: ByteRange { start: 0, end },
            severity: Some(2),
            message: text.into(),
            source: Some("fixture".into()),
            code: Some("42".into())
        }]
    );
}
async fn change(f: &Fixture, version: DocumentVersion, length: u32, text: &str) -> DocumentVersion {
    let next_revision = version.revision + 1;
    f.service
        .change(
            &f.caller().await,
            ChangeDocument {
                document: version,
                next_revision,
                edits: vec![TextEdit {
                    range: ByteRange {
                        start: 0,
                        end: length,
                    },
                    text: text.into(),
                }],
            },
        )
        .await
        .unwrap()
}
fn assert_disk(f: &Fixture) {
    assert_eq!(
        std::fs::read_to_string(f.root.join("project/main.rs")).unwrap(),
        "disk content\n"
    );
    assert_eq!(
        std::fs::read_to_string(f.root.join("project/two.rs")).unwrap(),
        "second disk\n"
    );
}

#[tokio::test]
async fn cached_cross_file_rename_refuses_unsynchronized_target_positions() {
    let f = Fixture::new().await;
    f.install_fake();
    configure(&f, &["--rename", "--cross-file"]).await;
    let version = f.open("main.rs", "disk content\n", "rust").await.document;
    let rename = || LanguageOperation::Rename {
        offset: 0,
        new_name: "new".into(),
    };
    let error = operation(&f, &version, rename()).await.unwrap_err();
    assert!(format!("{error:#}").contains("source revision is not synchronized"));
    assert_disk(&f);
    // The cached server has not been told about this newer disk text. Its old
    // ranges may still fit, but must not become an applicable edit proposal.
    std::fs::write(f.root.join("project/two.rs"), "newer user edit\n").unwrap();
    let error = operation(&f, &version, rename()).await.unwrap_err();
    assert!(
        format!("{error:#}").contains("source revision is not synchronized"),
        "{error:#}"
    );
    assert_eq!(
        std::fs::read_to_string(f.root.join("project/main.rs")).unwrap(),
        "disk content\n"
    );
    assert_eq!(
        std::fs::read_to_string(f.root.join("project/two.rs")).unwrap(),
        "newer user edit\n"
    );
    f.finish().await;
}

#[tokio::test]
async fn default_selection_ambiguity_explicit_mismatch_and_react_wire_ids() {
    let f = Fixture::new().await;
    f.install_fake();
    let mut config = f.fixture_config();
    config.language_id = "typescript".into();
    config.file_extensions = vec!["js".into(), "jsx".into(), "ts".into(), "tsx".into()];
    register_fixture(&f, config.clone()).await;
    let mut second = config;
    second.id = "second".into();
    register_fixture(&f, second).await;
    let jsx = f.open("view.jsx", "é🙂", "javascriptreact").await.document;
    assert!(
        matches!(operation(&f, &jsx, LanguageOperation::Hover { offset: 6 }).await.unwrap(), LanguageResult::Unavailable { reason } if reason.contains("Multiple compatible"))
    );
    assert!(fixture_server::process_receipts(&f.root.join("project")).is_empty());
    let rust = f.open("main.rs", "x", "rust").await.document;
    let caller = f.caller().await;
    let request = |document, id: &str| LanguageRequest {
        document,
        server_id: id.into(),
        request_id: uuid::Uuid::new_v4().to_string(),
        operation: LanguageOperation::Hover { offset: 0 },
    };
    assert!(
        matches!(f.service.lsp(&caller, request(rust, "fixture")).await.unwrap().result, LanguageResult::Unavailable { reason } if reason.contains("incompatible"))
    );
    for (document, wire) in [
        (jsx, "javascriptreact"),
        (
            f.open("view.tsx", "x", "typescriptreact").await.document,
            "typescriptreact",
        ),
    ] {
        let LanguageResult::Hover { contents, .. } = f
            .service
            .lsp(&caller, request(document, "fixture"))
            .await
            .unwrap()
            .result
        else {
            panic!("explicit compatible registration required")
        };
        let result: Value = serde_json::from_str(&contents[0]).unwrap();
        assert_eq!(result["language"], wire);
    }
    assert_disk(&f);
    f.finish().await;
}

#[tokio::test]
async fn five_trusted_families_share_the_same_backend_protocol_not_client_execution() {
    let f = Fixture::new().await;
    f.install_fake();
    configure(&f, &["--definitions", "--pull", "--configuration"]).await;
    let base = f.fixture_config();
    let families = [
        ("fixture", "rust", vec!["rs"]),
        ("typescript", "typescript", vec!["ts", "tsx", "js", "jsx"]),
        ("pyright", "python", vec!["py", "pyi"]),
        ("gopls", "go", vec!["go"]),
        ("clangd", "cpp", vec!["c", "cpp", "h"]),
    ];
    for (id, language, extensions) in families {
        let mut config = base.clone();
        config.id = id.into();
        config.language_id = language.into();
        config.file_extensions = extensions.into_iter().map(String::from).collect();
        register_fixture(&f, config).await;
    }
    for (language, path) in [
        ("rust", "main.rs"),
        ("typescript", "a.ts"),
        ("javascript", "a.js"),
        ("python", "a.py"),
        ("go", "a.go"),
        ("c", "a.c"),
        ("cpp", "a.cpp"),
    ] {
        let version = f.open(path, "é🙂", language).await.document;
        assert_eq!(
            operation(&f, &version, LanguageOperation::Definitions { offset: 6 })
                .await
                .unwrap(),
            LanguageResult::Definitions(vec![DefinitionLocation {
                document: version.clone(),
                path: path.into(),
                range: ByteRange { start: 0, end: 6 }
            }])
        );
        assert_diagnostic(
            operation(&f, &version, LanguageOperation::Diagnostics)
                .await
                .unwrap(),
            "é🙂",
            6,
        );
        f.service.close(&f.caller().await, version).await.unwrap();
    }
    assert_disk(&f);
    f.finish().await;
}

#[tokio::test]
async fn completion_defaults_and_literal_source_are_decoded_by_backend_not_client() {
    let f = Fixture::new().await;
    f.install_fake();
    configure(&f, &["--completion"]).await;
    let version = f.open("main.rs", "é🙂", "rust").await.document;
    let LanguageResult::Completion { items, incomplete } =
        operation(&f, &version, LanguageOperation::Completion { offset: 6 })
            .await
            .unwrap()
    else {
        panic!("backend completion response required")
    };
    assert!(!incomplete);
    assert_eq!(items.len(), 4);
    assert_eq!(items[0].label, "off_caret");
    assert!(items[0].edit.is_none() && items[0].insert_text.is_none());
    assert!(items[0].detail.as_ref().unwrap().contains("Unavailable:"));
    assert_eq!(items[1].insert_text.as_deref(), Some("label_default"));
    assert_eq!(items[2].insert_text.as_deref(), Some("${name}"));
    assert_eq!(items[3].label, "snippet_preview_only");
    assert!(items[3].edit.is_none() && items[3].insert_text.is_none());
    assert!(items[3].detail.as_ref().unwrap().contains("Unavailable:"));
    assert_disk(&f);
    f.finish().await;
}

#[tokio::test]
async fn push_empty_report_is_real_success_not_capability_absence() {
    let f = Fixture::new().await;
    f.install_fake();
    configure(&f, &["--push"]).await;
    let version = f.open("main.rs", "EMPTY", "rust").await.document;
    assert_diagnostic(
        operation(&f, &version, LanguageOperation::Diagnostics)
            .await
            .unwrap(),
        "EMPTY",
        0,
    );
    assert_disk(&f);
    f.finish().await;
}

#[tokio::test]
async fn definitions_pull_diagnostics_and_configuration_use_exact_unsaved_unicode() {
    for encoding in ["--encoding=utf-8", "--encoding=utf-16", "--encoding=utf-32"] {
        let f = Fixture::new().await;
        f.install_fake();
        configure(
            &f,
            &[
                "--definitions",
                "--pull",
                "--configuration",
                "--link",
                encoding,
            ],
        )
        .await;
        let mut version = f.open("main.rs", "é🙂", "rust").await.document;
        let definition = operation(&f, &version, LanguageOperation::Definitions { offset: 6 })
            .await
            .unwrap();
        assert_eq!(
            definition,
            LanguageResult::Definitions(vec![DefinitionLocation {
                document: version.clone(),
                path: "main.rs".into(),
                range: ByteRange { start: 0, end: 6 }
            }])
        );
        assert_diagnostic(
            operation(&f, &version, LanguageOperation::Diagnostics)
                .await
                .unwrap(),
            "é🙂",
            6,
        );
        let stale = version.clone();
        version = change(&f, version, 6, "字").await;
        assert!(operation(&f, &stale, LanguageOperation::Diagnostics)
            .await
            .is_err());
        assert_diagnostic(
            operation(&f, &version, LanguageOperation::Diagnostics)
                .await
                .unwrap(),
            "字",
            3,
        );
        version = change(&f, version, 3, "EMPTY").await;
        assert_diagnostic(
            operation(&f, &version, LanguageOperation::Diagnostics)
                .await
                .unwrap(),
            "EMPTY",
            0,
        );
        assert_eq!(
            operation(&f, &version, LanguageOperation::Definitions { offset: 0 })
                .await
                .unwrap(),
            LanguageResult::Definitions(vec![])
        );
        assert_disk(&f);
        f.finish().await;
    }
}

#[tokio::test]
async fn push_queue_preserves_normal_responses_and_clears_on_change_close_and_restart() {
    let f = Fixture::new().await;
    f.install_fake();
    configure(&f, &["--push"]).await;
    let mut version = f.open("main.rs", "é🙂", "rust").await.document;
    // publishDiagnostics and foreign/stale notifications arrive before hover.
    // The normal matching response cannot disappear into notification draining.
    assert!(matches!(
        operation(&f, &version, LanguageOperation::Hover { offset: 6 })
            .await
            .unwrap(),
        LanguageResult::Hover { .. }
    ));
    assert_diagnostic(
        operation(&f, &version, LanguageOperation::Diagnostics)
            .await
            .unwrap(),
        "é🙂",
        6,
    );
    version = change(&f, version, 6, "字").await;
    assert_diagnostic(
        operation(&f, &version, LanguageOperation::Diagnostics)
            .await
            .unwrap(),
        "字",
        3,
    );
    // Same registered ID but different configuration is a new session, not the
    // cached old process with its old versioned report.
    configure(&f, &["--push", "--unversioned"]).await;
    assert!(
        matches!(operation(&f, &version, LanguageOperation::Diagnostics).await.unwrap(), LanguageResult::Unavailable { reason } if reason.contains("unversioned"))
    );
    f.service
        .close(&f.caller().await, version.clone())
        .await
        .unwrap();
    assert!(operation(&f, &version, LanguageOperation::Diagnostics)
        .await
        .is_err());
    let reopened = f.open("main.rs", "new", "rust").await.document;
    assert_ne!(version.document_id, reopened.document_id);
    assert!(matches!(
        operation(&f, &reopened, LanguageOperation::Diagnostics)
            .await
            .unwrap(),
        LanguageResult::Unavailable { .. }
    ));
    assert_disk(&f);
    f.finish().await;
}

#[tokio::test]
async fn stale_or_unversioned_push_after_edits_is_never_current_or_empty_success() {
    let f = Fixture::new().await;
    f.install_fake();
    configure(&f, &["--push", "--stale-after-edit"]).await;
    let version = f.open("main.rs", "é🙂", "rust").await.document;
    assert_diagnostic(
        operation(&f, &version, LanguageOperation::Diagnostics)
            .await
            .unwrap(),
        "é🙂",
        6,
    );
    let version = change(&f, version, 6, "new").await;
    assert!(
        matches!(operation(&f, &version, LanguageOperation::Diagnostics).await.unwrap(), LanguageResult::Unavailable { reason } if reason.contains("unversioned"))
    );
    assert_disk(&f);
    f.finish().await;
}

#[tokio::test]
async fn detected_server_keeps_toolchain_path_without_inheriting_credentials() {
    const MARKER: &str = "KANTO_LSP_TOOLCHAIN_TEST";
    let Some(marker) = std::env::var_os(MARKER) else {
        let dir =
            std::env::temp_dir().join(format!("kanto-lsp-toolchain-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let path = std::env::var_os("PATH").unwrap();
        let python = std::env::split_paths(&path)
            .map(|p| p.join("python3"))
            .find(|p| p.is_file())
            .unwrap()
            .canonicalize()
            .unwrap();
        std::os::unix::fs::symlink(python, dir.join("fixture-python")).unwrap();
        let script = format!("#!/usr/bin/env fixture-python\nimport os\nassert 'KANTO_FIXTURE_CREDENTIAL' not in os.environ\n{}", include_str!("../fake_server.py"));
        std::fs::write(dir.join("gopls"), script).unwrap();
        std::fs::set_permissions(dir.join("gopls"), std::fs::Permissions::from_mode(0o755))
            .unwrap();
        let path =
            std::env::join_paths(std::iter::once(dir.clone()).chain(std::env::split_paths(&path)))
                .unwrap();
        let status = tokio::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                concat!(
                    module_path!(),
                    "::detected_server_keeps_toolchain_path_without_inheriting_credentials"
                )
                .split_once("::")
                .unwrap()
                .1,
                "--nocapture",
            ])
            .env(MARKER, dir.join("completed"))
            .env("PATH", path)
            .env("KANTO_FIXTURE_CREDENTIAL", "fixture-secret")
            .status()
            .await
            .unwrap();
        let completed = dir.join("completed").is_file();
        std::fs::remove_dir_all(dir).unwrap();
        assert!(
            status.success() && completed,
            "toolchain child test did not complete"
        );
        return;
    };
    let f = Fixture::new().await;
    f.install_fake();
    let detected = lsp::known_servers()
        .into_iter()
        .find(|server| server.command == "gopls")
        .unwrap()
        .path
        .unwrap();
    let mut server = f.fixture_config();
    server.command = detected;
    server.args.clear();
    assert!(server.env.is_empty());
    register_fixture(&f, server).await;
    configure(&f, &[]).await;
    let document = f.open("main.rs", "é🙂", "rust").await.document;
    assert!(matches!(
        operation(&f, &document, LanguageOperation::Hover { offset: 0 })
            .await
            .unwrap(),
        LanguageResult::Hover { .. }
    ));
    f.finish().await;
    std::fs::write(marker, "").unwrap();
}

#[tokio::test]
async fn malformed_and_unchanged_diagnostics_reject_and_retire_the_session() {
    for options in [
        vec!["--pull", "--bad-diagnostic"],
        vec!["--push", "--bad-diagnostic"],
        vec!["--pull", "--unchanged"],
    ] {
        let f = Fixture::new().await;
        f.install_fake();
        configure(&f, &options).await;
        let version = f.open("main.rs", "é🙂", "rust").await.document;
        assert!(operation(&f, &version, LanguageOperation::Diagnostics)
            .await
            .is_err());
        assert!(f
            .service
            .document(&f.caller().await, &version)
            .await
            .unwrap()
            .state
            .lock()
            .await
            .server
            .is_none());
        f.service.maintenance().await.unwrap();
        assert_eq!(f.service.servers.available_permits(), 8);
        assert_disk(&f);
        f.finish().await;
    }
}

#[tokio::test]
async fn foreign_definitions_are_unavailable_even_when_target_is_retained() {
    let f = Fixture::new().await;
    f.install_fake();
    configure(&f, &["--definitions", "--foreign-definition"]).await;
    let source = f.open("main.rs", "é🙂", "rust").await.document;
    let target = f.open("two.rs", "different unsaved", "rust").await.document;
    assert!(
        matches!(operation(&f, &source, LanguageOperation::Definitions { offset: 0 }).await.unwrap(), LanguageResult::Unavailable { reason } if reason.contains("cross-document"))
    );
    assert_eq!(
        f.service
            .document(&f.caller().await, &target)
            .await
            .unwrap()
            .state
            .lock()
            .await
            .syntax
            .text,
        "different unsaved"
    );
    assert_disk(&f);
    f.finish().await;
}

#[tokio::test]
async fn capability_absence_and_resolution_failures_do_not_invent_empty_results() {
    let f = Fixture::new().await;
    let version = f.open("main.rs", "x", "rust").await.document;
    assert!(
        matches!(operation(&f, &version, LanguageOperation::Definitions { offset: 0 }).await.unwrap(), LanguageResult::Unavailable { reason } if reason.contains("No compatible"))
    );
    assert_eq!(f.service.servers.available_permits(), 8);
    f.install_fake();
    assert!(
        matches!(operation(&f, &version, LanguageOperation::Definitions { offset: 0 }).await.unwrap(), LanguageResult::Unavailable { reason } if reason.contains("definitionProvider"))
    );
    // No pull capability and no push publication: a bounded wait answers not ready, never [].
    // The server is healthy, so it stays cached; asking again does not restart it.
    let report = operation(&f, &version, LanguageOperation::Diagnostics)
        .await
        .unwrap();
    assert!(matches!(
        report,
        LanguageResult::Pending { reason } if reason.contains("not published diagnostics")
    ));
    assert_eq!(f.service.servers.available_permits(), 7);
    assert_disk(&f);
    f.finish().await;
}

#[tokio::test]
async fn definitions_and_diagnostics_keep_runtime_epoch_chat_root_and_caller_authority() {
    let f = Fixture::new().await;
    f.install_fake();
    configure(&f, &["--pull", "--definitions"]).await;
    let version = f.open("main.rs", "x", "rust").await.document;
    for operation_kind in [
        LanguageOperation::Definitions { offset: 0 },
        LanguageOperation::Diagnostics,
    ] {
        for axis in 0..4 {
            let mut wrong = version.clone();
            match axis {
                0 => wrong.scope.runtime_id = "foreign".into(),
                1 => wrong.scope.client_epoch = "foreign".into(),
                2 => wrong.scope.chat_id = Some(99),
                _ => wrong.scope.project_directory_id = "foreign".into(),
            }
            assert!(operation(&f, &wrong, operation_kind.clone()).await.is_err());
        }
    }
    assert!(fixture_server::process_receipts(&f.root.join("project")).is_empty());
    let caller = f.caller().await;
    f.identity.revoke_session(&f.token).await.unwrap();
    assert!(f
        .service
        .lsp(
            &caller,
            LanguageRequest {
                document: version,
                server_id: String::new(),
                request_id: "revoked".into(),
                operation: LanguageOperation::Diagnostics
            }
        )
        .await
        .is_err());
    assert!(fixture_server::process_receipts(&f.root.join("project")).is_empty());
    assert_disk(&f);
    f.finish().await;
}
