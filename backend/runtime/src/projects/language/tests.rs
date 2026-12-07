use super::*;
use serde_json::{json, Value};
use std::os::unix::fs::{symlink, PermissionsExt};
#[cfg(target_os = "linux")]
mod agent_tests;
#[cfg(target_os = "linux")]
mod cleanup_tests;
#[cfg(target_os = "linux")]
mod lsp_extensions;
mod regressions;
#[cfg(target_os = "linux")]
mod request_custody_tests;

struct Fixture {
    root: PathBuf,
    service: LanguageService,
    principal: Principal,
    identity: IdentityService,
    token: String,
    resources: crate::resources::RuntimeResources,
    configuration_caller: crate::identity::caller::AuthenticatedCaller,
    scope: LanguageScope,
}
impl Fixture {
    async fn new() -> Self {
        Self::new_runtime("fixture-runtime").await
    }
    async fn new_runtime(runtime_id: &str) -> Self {
        let root = std::env::temp_dir().join(format!("kanto-language-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
        let project = root.join("project");
        std::fs::create_dir(&project).unwrap();
        std::fs::write(project.join("main.rs"), "disk content\n").unwrap();
        std::fs::write(project.join("two.rs"), "second disk\n").unwrap();
        let store = crate::storage::installed::DurableStore::connect_at("sqlite::memory:", &root)
            .await
            .unwrap();
        let database = store.database.clone();
        let identity = store.identity().clone();
        identity
            .create_initial_admin("owner", "owner", "unused fixture PHC", 1)
            .await
            .unwrap();
        let session = identity
            .issue_session("owner", auth_now().unwrap())
            .await
            .unwrap();
        let principal = identity
            .authenticate(&session.token, auth_now().unwrap())
            .await
            .unwrap()
            .unwrap();
        let projects = Projects::new(database.clone());
        projects.migrate().await.unwrap();
        let selected = projects
            .register(&principal, project.to_str().unwrap())
            .await
            .unwrap();
        let scope = LanguageScope {
            runtime_id: runtime_id.into(),
            project_directory_id: selected.id,
            client_epoch: "epoch-a".into(),
            chat_id: None,
        };
        let resources = crate::resources::RuntimeResources::from_store(store, &root).unwrap();
        let configuration_caller = crate::identity::caller::AuthenticatedCaller::from_session(
            resources.clone(),
            session.token.clone(),
        )
        .await
        .unwrap();
        let service = LanguageService::new(
            runtime_id.into(),
            database,
            root.clone(),
            resources.handles.lifecycle.clone(),
        );
        Self {
            root,
            service,
            principal,
            identity,
            token: session.token,
            resources,
            configuration_caller,
            scope,
        }
    }
    async fn open(&self, path: &str, text: &str, language: &str) -> DocumentOpened {
        self.service
            .open(
                &self.caller().await,
                OpenDocument {
                    scope: self.scope.clone(),
                    path: path.into(),
                    language: language.into(),
                    revision: 1,
                    content: text.into(),
                },
            )
            .await
            .unwrap()
    }
    #[cfg(target_os = "linux")]
    fn fixture_config(&self) -> kanto_contracts::lsp::LspServerConfig {
        lsp::read_registry(&self.root)
            .unwrap()
            .into_iter()
            .find(|server| server.id == "fixture")
            .unwrap()
    }
    fn install_fake(&self) {
        fixture_server::register(&self.root, &[]);
    }
    async fn caller(&self) -> LiveLanguageCaller {
        LiveLanguageCaller::authenticate(
            self.service.runtime_id.clone(),
            self.service.database.clone(),
            self.token.clone(),
        )
        .await
        .unwrap()
    }
    #[cfg(target_os = "linux")]
    async fn agent_project(&self, chat_id: i64) -> RunLanguageProject {
        let id = self.scope.project_directory_id.clone();
        let directory = Projects::new(self.service.database.clone())
            .open_frozen(self.principal.user_id(), &id)
            .await
            .unwrap();
        let request = serde_json::from_value(json!({
            "prompt": "Inspect a file",
            "chat_id": chat_id,
            "workspace_id": id,
            "execution_principal": self.principal.user_id(),
        }))
        .unwrap();
        RunLanguageProject {
            request: Arc::new(request),
            id,
            directory: Arc::new(directory),
        }
    }

    #[cfg(target_os = "linux")]
    async fn agent_caller(&self, chat_id: i64) -> LiveLanguageCaller {
        LiveLanguageCaller::for_run(
            self.service.runtime_id().into(),
            self.identity.clone(),
            self.principal.user_id(),
            Some(kanto_contracts::runs::access::AccessScope::FullAccess),
            Arc::new(|| Box::pin(async { Ok(()) })),
            self.agent_project(chat_id).await,
        )
        .await
        .unwrap()
    }
    async fn finish(self) {
        self.service.shutdown().await.unwrap();
        std::fs::remove_dir_all(self.root).unwrap();
    }
    #[cfg(target_os = "linux")]
    async fn cached_fake(&self, version: &DocumentVersion) -> (Arc<Document>, Vec<i32>) {
        let reply = self
            .service
            .lsp(
                &self.caller().await,
                LanguageRequest {
                    document: version.clone(),
                    server_id: "fixture".into(),
                    request_id: uuid::Uuid::new_v4().to_string(),
                    operation: LanguageOperation::Hover { offset: 0 },
                },
            )
            .await
            .unwrap();
        let LanguageResult::Hover { contents, .. } = reply.result else {
            panic!("physical fake hover required")
        };
        let value: Value = serde_json::from_str(&contents[0]).unwrap();
        let pid = value["pid"].as_i64().unwrap();
        let pids = serde_json::from_str(
            &std::fs::read_to_string(self.root.join(format!("project/processes-{pid}.json")))
                .unwrap(),
        )
        .unwrap();
        (
            self.service
                .document(&self.caller().await, version)
                .await
                .unwrap(),
            pids,
        )
    }
}
#[tokio::test]
async fn saved_language_disable_and_operation_gates_do_not_spawn_or_replace_exact_text() {
    let f = Fixture::new().await;
    fixture_server::register(&f.root, &["--pull"]);
    let mut config = crate::configuration::service::load(&f.service.database, &f.principal)
        .await
        .unwrap();
    config.preferences.editor.language_servers =
        vec![kanto_contracts::configuration::LanguageServerChoice {
            language: "rust".into(),
            server_id: Some("fixture".into()),
            formatting: true,
            diagnostics: true,
        }];
    let mut config =
        crate::configuration::service::save_verified(&f.resources, &f.configuration_caller, config)
            .await
            .unwrap();
    let text = "literal\r\n日本👩‍💻\n";
    let version = f.open("main.rs", text, "rust").await.document;
    let caller = f.caller().await;
    let request = |operation| LanguageRequest {
        document: version.clone(),
        server_id: "fixture".into(),
        request_id: uuid::Uuid::new_v4().to_string(),
        operation,
    };
    let formatting = LanguageOperation::Formatting {
        tab_size: 4,
        insert_spaces: true,
    };
    let reply = f
        .service
        .lsp(&caller, request(formatting.clone()))
        .await
        .unwrap();
    assert!(matches!(reply.result, LanguageResult::EditProposal(_)));
    let reply = f
        .service
        .lsp(&caller, request(LanguageOperation::Diagnostics))
        .await
        .unwrap();
    assert!(matches!(reply.result, LanguageResult::Diagnostics { .. }));
    let document = f
        .service
        .document(&f.caller().await, &version)
        .await
        .unwrap();
    let processes = || {
        std::fs::read_dir(f.root.join("project"))
            .unwrap()
            .filter(|entry| {
                entry
                    .as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with("processes-")
            })
            .count()
    };
    let started = processes();
    assert_eq!(started, 1);
    let saved = &mut config.preferences.editor.language_servers[0];
    saved.formatting = false;
    saved.diagnostics = false;
    let mut config =
        crate::configuration::service::save_verified(&f.resources, &f.configuration_caller, config)
            .await
            .unwrap();
    for (operation, expected) in [
        (formatting, "Formatting is disabled"),
        (LanguageOperation::Diagnostics, "Diagnostics are disabled"),
    ] {
        let reply = f.service.lsp(&caller, request(operation)).await.unwrap();
        assert!(
            matches!(reply.result, LanguageResult::Unavailable { reason } if reason.starts_with(expected))
        );
        assert!(document.state.lock().await.server.is_some());
        assert_eq!(
            processes(),
            started,
            "operation gates must not spawn a replacement"
        );
    }
    config.preferences.editor.language_servers[0].server_id = None;
    crate::configuration::service::save_verified(&f.resources, &f.configuration_caller, config)
        .await
        .unwrap();
    let reply = f
        .service
        .lsp(&caller, request(LanguageOperation::Hover { offset: 0 }))
        .await
        .unwrap();
    assert!(
        matches!(reply.result, LanguageResult::Unavailable { reason } if reason.contains("explicitly disabled"))
    );
    assert!(document.state.lock().await.server.is_none());
    assert_eq!(processes(), started);
    assert_eq!(document.state.lock().await.syntax.text, text);
    f.finish().await;
}
#[tokio::test]
async fn live_paired_language_caller_rechecks_its_exact_device() {
    let f = Fixture::new().await;
    let machines =
        crate::machines::MachineService::new(f.service.database.clone(), f.identity.clone());
    machines.migrate().await.unwrap();
    let now = auth_now().unwrap();
    let endpoint = "a".repeat(64);
    let other_endpoint = "b".repeat(64);
    let own = "dev_AAAAAAAAAAAAAAAAAAAA";
    let other = "dev_BBBBBBBBBBBBBBBBBBBB";
    for (id, peer) in [(own, &endpoint), (other, &other_endpoint)] {
        let invitation = format!("invite_{id}");
        machines
            .create_pairing_invitation(
                &f.configuration_caller,
                &invitation,
                &crate::machines::secret_hash(&[1; 32]),
                now + 60,
                now,
            )
            .await
            .unwrap();
        machines
            .pair_device(&invitation, &[1; 32], peer, id, "Phone", &[3; 32], now)
            .await
            .unwrap();
    }
    assert!(machines
        .authenticate_device_authority(&other_endpoint, own, &[3; 32], now)
        .await
        .is_err());
    let proof = machines
        .authenticate_device_authority(&endpoint, own, &[3; 32], now)
        .await
        .unwrap();
    let caller = LiveLanguageCaller::from_device(f.scope.runtime_id.clone(), proof.clone())
        .await
        .unwrap();
    assert_eq!(caller.verify().await.unwrap(), f.principal);
    machines
        .revoke_device(&f.configuration_caller, other)
        .await
        .unwrap();
    assert_eq!(caller.verify().await.unwrap(), f.principal);
    machines
        .revoke_device(&f.configuration_caller, own)
        .await
        .unwrap();
    assert!(caller.verify().await.is_err());
    assert!(
        LiveLanguageCaller::from_device(f.scope.runtime_id.clone(), proof)
            .await
            .is_err()
    );
    f.finish().await;
}

#[tokio::test]
async fn unsaved_revision_scope_and_plain_text_fallback_never_save_files() {
    let f = Fixture::new().await;
    let caller = f.caller().await;
    let opened = f
        .open("main.rs", "fn main() {\n let x = \"é🙂\";\n}\n", "rust")
        .await;
    let request = SyntaxRequest {
        document: opened.document.clone(),
        range: ByteRange { start: 0, end: 34 },
    };
    let length = f
        .service
        .document(&f.caller().await, &opened.document)
        .await
        .unwrap()
        .state
        .lock()
        .await
        .syntax
        .text
        .len() as u32;
    let view = f
        .service
        .syntax(
            &f.caller().await,
            SyntaxRequest {
                range: ByteRange {
                    start: 0,
                    end: length,
                },
                ..request.clone()
            },
        )
        .await
        .unwrap();
    assert!(!view.highlights.is_empty());
    assert!(!view.folds.is_empty());
    assert_eq!(view.document.revision, 1);
    let next = f
        .service
        .change(
            &caller,
            ChangeDocument {
                document: opened.document.clone(),
                next_revision: 2,
                edits: vec![TextEdit {
                    range: ByteRange { start: 0, end: 0 },
                    text: "// prefix\n".into(),
                }],
            },
        )
        .await
        .unwrap();
    assert!(f.service.syntax(&f.caller().await, request).await.is_err());
    let mut wrong = next.clone();
    wrong.scope.client_epoch = "epoch-b".into();
    assert!(f.service.close(&caller, wrong).await.is_err());
    let mut wrong = next.clone();
    wrong.scope.runtime_id = "different-runtime".into();
    assert!(f.service.close(&caller, wrong).await.is_err());
    sqlx::query("insert into users(id,username,role,enabled,created_at,updated_at) values('other','other','admin',true,1,1)")
        .execute(f.service.database.sqlite_pool().unwrap())
        .await
        .unwrap();
    let other = f
        .identity
        .issue_session("other", auth_now().unwrap())
        .await
        .unwrap();
    let other = LiveLanguageCaller::from_session(
        f.scope.runtime_id.clone(),
        f.identity.clone(),
        other.token,
    )
    .await
    .unwrap();
    assert!(f.service.close(&other, next.clone()).await.is_err());
    for path in ["../escape", "/absolute", "./main.rs", "a/../main.rs"] {
        assert!(f
            .service
            .open(
                &f.caller().await,
                OpenDocument {
                    scope: f.scope.clone(),
                    path: path.into(),
                    language: "rust".into(),
                    revision: 1,
                    content: "".into()
                }
            )
            .await
            .is_err());
    }
    symlink(f.root.join("fake-secret"), f.root.join("project/link.rs")).unwrap();
    assert!(f
        .service
        .open(
            &f.caller().await,
            OpenDocument {
                scope: f.scope.clone(),
                path: "link.rs".into(),
                language: "rust".into(),
                revision: 1,
                content: "".into()
            }
        )
        .await
        .is_err());
    let plain = f.open("two.rs", "é🙂", "not-supported").await;
    assert_eq!(plain.syntax, SyntaxSupport::PlainText);
    assert_eq!(
        f.service
            .syntax(
                &f.caller().await,
                SyntaxRequest {
                    document: plain.document,
                    range: ByteRange { start: 0, end: 6 }
                }
            )
            .await
            .unwrap()
            .highlights,
        vec![]
    );
    assert_eq!(
        std::fs::read_to_string(f.root.join("project/main.rs")).unwrap(),
        "disk content\n"
    );
    f.service.close(&caller, next).await.unwrap();
    f.finish().await;
}
#[tokio::test]
async fn multi_file_validation_rejects_all_on_stale_unsafe_or_overlapping_edits() {
    let f = Fixture::new().await;
    let a = f.open("main.rs", "one", "rust").await.document;
    let b = f.open("two.rs", "two", "rust").await.document;
    let proposal = |document: DocumentVersion, path: &str| BufferEditProposal {
        document,
        path: path.into(),
        edits: vec![TextEdit {
            range: ByteRange { start: 0, end: 1 },
            text: "X".into(),
        }],
    };
    let good = ValidateEdits {
        scope: f.scope.clone(),
        proposals: vec![
            proposal(a.clone(), "main.rs"),
            proposal(b.clone(), "two.rs"),
        ],
    };
    assert_eq!(
        f.service
            .validate_edits(&f.caller().await, good.clone())
            .await
            .unwrap(),
        good.proposals
    );
    let mut bad = good.clone();
    bad.proposals[1].document.revision = 0;
    assert!(f
        .service
        .validate_edits(&f.caller().await, bad)
        .await
        .is_err());
    let mut bad = good.clone();
    bad.proposals[1].path = "../outside.rs".into();
    assert!(f
        .service
        .validate_edits(&f.caller().await, bad)
        .await
        .is_err());
    let mut bad = good;
    let duplicate = bad.proposals[0].edits[0].clone();
    bad.proposals[0].edits.push(duplicate);
    assert!(f
        .service
        .validate_edits(&f.caller().await, bad)
        .await
        .is_err());
    assert_eq!(
        f.service
            .document(&f.caller().await, &a)
            .await
            .unwrap()
            .state
            .lock()
            .await
            .syntax
            .text,
        "one"
    );
    assert_eq!(
        f.service
            .document(&f.caller().await, &b)
            .await
            .unwrap()
            .state
            .lock()
            .await
            .syntax
            .text,
        "two"
    );
    f.finish().await;
}
#[tokio::test]
async fn idle_eviction_and_resource_caps_preserve_user_disk_and_explicit_reopen() {
    let f = Fixture::new().await;
    let mut versions = vec![];
    for _ in 0..MAX_DOCUMENTS {
        versions.push(
            f.open("main.rs", "retained unsaved", "unknown")
                .await
                .document,
        );
    }
    assert!(f
        .service
        .open(
            &f.caller().await,
            OpenDocument {
                scope: f.scope.clone(),
                path: "main.rs".into(),
                language: "unknown".into(),
                revision: 1,
                content: "".into()
            }
        )
        .await
        .is_err());
    {
        let pool = f.service.documents.lock().unwrap();
        for doc in pool.values() {
            *doc.last_used.lock().unwrap() = Instant::now() - IDLE - Duration::from_secs(1);
        }
    }
    f.service.evict_idle().unwrap();
    assert!(f
        .service
        .document(&f.caller().await, &versions[0])
        .await
        .is_err());
    f.open("main.rs", "retained unsaved", "unknown").await;
    assert_eq!(
        std::fs::read_to_string(f.root.join("project/main.rs")).unwrap(),
        "disk content\n"
    );
    f.finish().await;
}
#[tokio::test]
async fn replaced_project_root_cannot_reuse_a_document() {
    let f = Fixture::new().await;
    let version = f.open("main.rs", "unsaved", "rust").await.document;
    std::fs::rename(f.root.join("project"), f.root.join("old-project")).unwrap();
    std::fs::create_dir(f.root.join("project")).unwrap();
    assert!(f
        .service
        .document(&f.caller().await, &version)
        .await
        .is_err());
    f.finish().await;
}
#[tokio::test]
#[cfg(target_os = "linux")]
async fn fake_lsp_reuses_process_syncs_unsaved_unicode_and_gates_capabilities() {
    let f = Fixture::new().await;
    f.install_fake();
    let caller = f.caller().await;
    let mut version = f.open("main.rs", "é🙂", "rust").await.document;
    let request = |document: DocumentVersion, operation| LanguageRequest {
        document,
        server_id: "fixture".into(),
        request_id: uuid::Uuid::new_v4().to_string(),
        operation,
    };
    let hover = f
        .service
        .lsp(
            &caller,
            request(version.clone(), LanguageOperation::Hover { offset: 6 }),
        )
        .await
        .unwrap();
    let LanguageResult::Hover { contents, .. } = hover.result else {
        panic!("real hover result required")
    };
    let first: Value = serde_json::from_str(&contents[0]).unwrap();
    assert_eq!(first["text"], "é🙂");
    assert_eq!(first["position"], json!({"line":0,"character":3}));
    assert_eq!(first["cwd"], f.root.join("project").to_str().unwrap());
    version = f
        .service
        .change(
            &caller,
            ChangeDocument {
                document: version,
                next_revision: 2,
                edits: vec![TextEdit {
                    range: ByteRange { start: 0, end: 6 },
                    text: "unsaved".into(),
                }],
            },
        )
        .await
        .unwrap();
    let hover = f
        .service
        .lsp(
            &caller,
            request(version.clone(), LanguageOperation::Hover { offset: 0 }),
        )
        .await
        .unwrap();
    let LanguageResult::Hover { contents, .. } = hover.result else {
        panic!("hover required")
    };
    let second: Value = serde_json::from_str(&contents[0]).unwrap();
    assert_eq!(first["pid"], second["pid"]);
    assert_eq!(second["text"], "unsaved");
    assert_eq!(second["version"], 2);
    assert!(matches!(
        f.service
            .lsp(
                &caller,
                request(version.clone(), LanguageOperation::Completion { offset: 0 })
            )
            .await
            .unwrap()
            .result,
        LanguageResult::Unavailable { .. }
    ));
    let format = f
        .service
        .lsp(
            &caller,
            request(
                version.clone(),
                LanguageOperation::Formatting {
                    tab_size: 4,
                    insert_spaces: true,
                },
            ),
        )
        .await
        .unwrap();
    assert!(matches!(format.result, LanguageResult::EditProposal(_)));
    assert_eq!(
        std::fs::read_to_string(f.root.join("project/main.rs")).unwrap(),
        "disk content\n"
    );
    f.identity.revoke_session(&f.token).await.unwrap();
    assert!(f
        .service
        .lsp(&caller, request(version, LanguageOperation::Symbols))
        .await
        .is_err());
    f.service.maintenance().await.unwrap();
    assert_eq!(f.service.servers.available_permits(), 8);
    f.finish().await;
}
#[tokio::test]
#[cfg(target_os = "linux")]
async fn cancel_stalled_child_cleans_owned_process_group() {
    let f = Fixture::new().await;
    f.install_fake();
    let caller = f.caller().await;
    let document = f.open("main.rs", "STALL", "rust").await.document;
    let request = LanguageRequest {
        document: document.clone(),
        server_id: "fixture".into(),
        request_id: "cancel-this".into(),
        operation: LanguageOperation::Hover { offset: 0 },
    };
    let running = f.service.lsp(&caller, request);
    let cancel = async {
        for _ in 0..100 {
            if f.root.join("project/stalled").exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(f.root.join("project/stalled").exists());
        f.service
            .cancel(
                &caller,
                CancelLanguageRequest {
                    document,
                    request_id: "cancel-this".into(),
                },
            )
            .await
            .unwrap();
    };
    let (result, _) = tokio::time::timeout(Duration::from_secs(4), async {
        tokio::join!(running, cancel)
    })
    .await
    .unwrap();
    assert!(matches!(result, Err(ref error) if error.is::<LanguageRequestCancelled>()));
    let pids = fixture_server::single_processes(&f.root.join("project"));
    fixture_server::join_stopped(&f.service).await;
    fixture_server::assert_stopped(&pids).await;
    f.finish().await;
}

#[tokio::test]
#[cfg(target_os = "linux")]
async fn a_project_without_chats_opens_changes_answers_and_closes() {
    // The fixture's scope names no chat, which is what the editor sends for a project opened without one.
    let f = Fixture::new().await;
    f.install_fake();
    let caller = f.caller().await;
    let opened = f.open("main.rs", "fn main() {}\n", "rust").await;
    assert_eq!(opened.document.scope.chat_id, None);
    let hover = f
        .service
        .lsp(
            &caller,
            LanguageRequest {
                document: opened.document.clone(),
                server_id: "fixture".into(),
                request_id: uuid::Uuid::new_v4().to_string(),
                operation: LanguageOperation::Hover { offset: 3 },
            },
        )
        .await
        .unwrap();
    assert!(matches!(hover.result, LanguageResult::Hover { .. }));
    let changed = f
        .service
        .change(
            &caller,
            ChangeDocument {
                document: opened.document,
                next_revision: 2,
                edits: vec![TextEdit {
                    range: ByteRange { start: 0, end: 0 },
                    text: "// draft\n".into(),
                }],
            },
        )
        .await
        .unwrap();
    assert_eq!(changed.revision, 2);
    f.service.close(&caller, changed).await.unwrap();
}

#[tokio::test]
async fn a_chat_id_of_zero_is_a_refusal_not_a_server_error() {
    let f = Fixture::new().await;
    let mut scope = f.scope.clone();
    scope.chat_id = Some(0);
    let error = f
        .service
        .open(
            &f.caller().await,
            OpenDocument {
                scope,
                path: "main.rs".into(),
                language: "rust".into(),
                revision: 1,
                content: "fn main() {}\n".into(),
            },
        )
        .await
        .err()
        .expect("a zero chat id is refused");
    let refusal = error
        .downcast_ref::<LanguageRefusal>()
        .expect("the refusal is typed");
    assert_eq!(
        (refusal.status, refusal.message),
        (400, "Invalid language chat context.")
    );
}
