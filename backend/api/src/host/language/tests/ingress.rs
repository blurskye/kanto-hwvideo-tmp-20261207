//! Actual registered HTTP and paired ApplicationRpc dispatch, disposable roots.
//! No provider, registered LSP process or Iroh network endpoint is started.
use super::*;
use kanto_client::{
    connection::ClientError, http::HttpConnection, projects::language::LanguageConnection,
};

struct HttpFixture {
    resources: RuntimeResources,
    language: Option<LanguageRuntime>,
    connection: HttpConnection,
    token: String,
    request: OpenDocument,
    serving: tokio::task::JoinHandle<()>,
    _root: TestDirectory,
}
impl Drop for HttpFixture {
    fn drop(&mut self) {
        self.serving.abort();
    }
}
async fn http_fixture(installed: bool) -> HttpFixture {
    let (root, resources, _, _, grant) = fixture().await;
    let now = kanto_runtime::storage::unix_timestamp().unwrap() as i64;
    let token = resources
        .store
        .identity()
        .issue_session("owner", now)
        .await
        .unwrap()
        .token;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let security = HttpState::new(&resources.store, resources.data_dir.clone(), &origin).unwrap();
    let request = OpenDocument {
        scope: LanguageScope {
            runtime_id: security.runtime_id.clone(),
            project_directory_id: grant,
            client_epoch: "http-fixture-epoch".into(),
            chat_id: None,
        },
        path: "a.rs".into(),
        language: "rust".into(),
        revision: 3,
        content: "fn unsaved() {}\n".into(),
    };
    let language = installed.then(|| LanguageRuntime::new(&resources, &security).unwrap());
    let app = crate::host::router(
        crate::host::headless_frontend(),
        resources.clone(),
        security,
    );
    let app = if let Some(language) = &language {
        language.attach(app)
    } else {
        app
    };
    let serving = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let connection = HttpConnection::new(&origin, &token).unwrap();
    HttpFixture {
        resources,
        language,
        connection,
        token,
        request,
        serving,
        _root: root,
    }
}

#[tokio::test]
async fn evicted_document_returns_gone_over_registered_change_and_syntax_routes() {
    let fixture = http_fixture(true).await;
    let opened = fixture
        .connection
        .open_language_document(fixture.request.clone())
        .await
        .unwrap();
    let language = fixture.language.as_ref().unwrap();
    let owner = language.0.owner.clone();
    // Only maintenance sees the advanced clock. Route lookups must not be
    // able to evict the document themselves and hide a maintenance failure.
    tokio::task::spawn_blocking(move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .start_paused(true)
            .build()
            .unwrap()
            .block_on(async {
                tokio::time::advance(Duration::from_secs(601)).await;
                owner.maintenance().await.unwrap();
            });
    })
    .await
    .unwrap();
    assert_eq!(
        fixture
            .connection
            .change_language_document(ChangeDocument {
                document: opened.document.clone(),
                next_revision: 4,
                edits: vec![],
            })
            .await,
        Err(ClientError::Rejected(410))
    );
    assert_eq!(
        fixture
            .connection
            .project_syntax(SyntaxRequest {
                document: opened.document,
                range: ByteRange { start: 0, end: 3 },
            })
            .await,
        Err(ClientError::Rejected(410))
    );
    let reopened = fixture
        .connection
        .open_language_document(OpenDocument {
            content: "fn retained_unsaved() {}\n".into(),
            revision: 4,
            ..fixture.request.clone()
        })
        .await
        .unwrap();
    assert_eq!(reopened.document.revision, 4);
    language.shutdown(Duration::from_secs(2)).await.unwrap();
}

#[tokio::test]
async fn registered_close_removes_document_from_the_language_owner() {
    let fixture = http_fixture(true).await;
    let opened = fixture
        .connection
        .open_language_document(fixture.request.clone())
        .await
        .unwrap();
    fixture
        .connection
        .close_language_document(opened.document.clone())
        .await
        .unwrap();
    assert_eq!(
        fixture
            .connection
            .project_syntax(SyntaxRequest {
                document: opened.document,
                range: ByteRange { start: 0, end: 3 },
            })
            .await,
        Err(ClientError::Rejected(410))
    );
    fixture
        .language
        .as_ref()
        .unwrap()
        .shutdown(Duration::from_secs(2))
        .await
        .unwrap();
}

#[tokio::test]
async fn registered_http_language_routes_share_owner_and_reject_revoked_session() {
    let fixture = http_fixture(true).await;
    let opened = fixture
        .connection
        .open_language_document(fixture.request.clone())
        .await
        .unwrap();
    assert_eq!(opened.syntax, SyntaxSupport::TreeSitter);
    let other = fixture.connection.clone();
    let changed = other
        .change_language_document(ChangeDocument {
            document: opened.document,
            next_revision: 4,
            edits: vec![TextEdit {
                range: ByteRange { start: 3, end: 10 },
                text: "retained".into(),
            }],
        })
        .await
        .unwrap();
    let syntax = fixture
        .connection
        .project_syntax(SyntaxRequest {
            document: changed.clone(),
            range: ByteRange { start: 0, end: 16 },
        })
        .await
        .unwrap();
    assert_eq!(syntax.document, changed);
    assert_eq!(syntax.support, SyntaxSupport::TreeSitter);
    assert!(!syntax.highlights.is_empty());
    let operation = LanguageRequest {
        document: changed.clone(),
        request_id: "http-unavailable".into(),
        server_id: "not-configured".into(),
        operation: LanguageOperation::Diagnostics,
    };
    let reply = other
        .project_language_operation(operation.clone())
        .await
        .unwrap();
    assert!(matches!(reply.result, LanguageResult::Unavailable { .. }));
    fixture
        .resources
        .store
        .identity()
        .revoke_session(&fixture.token)
        .await
        .unwrap();
    assert_eq!(
        other.project_language_operation(operation).await,
        Err(ClientError::Unauthorized)
    );
    assert_eq!(
        fixture
            .connection
            .project_syntax(SyntaxRequest {
                document: changed,
                range: ByteRange { start: 0, end: 1 },
            })
            .await,
        Err(ClientError::Unauthorized)
    );
    assert_eq!(
        std::fs::read_to_string(fixture.resources.data_dir.join("project/a.rs")).unwrap(),
        "fn saved() {}\n"
    );
    fixture
        .language
        .as_ref()
        .unwrap()
        .shutdown(Duration::from_secs(2))
        .await
        .unwrap();
}

#[tokio::test]
async fn registered_http_language_routes_without_owner_fail_closed() {
    let fixture = http_fixture(false).await;
    assert_eq!(
        fixture
            .connection
            .open_language_document(fixture.request.clone())
            .await,
        Err(ClientError::Rejected(500))
    );
    assert_eq!(
        std::fs::read_to_string(fixture.resources.data_dir.join("project/a.rs")).unwrap(),
        "fn saved() {}\n"
    );
}

#[cfg(feature = "iroh")]
mod paired {
    use super::*;
    use crate::{application_rpc::ApplicationRpc, machines::MachineIngress};
    use futures_util::StreamExt;
    use kanto_iroh_transport::{
        application::{ApplicationRequest, ApplicationService},
        ControlRequest, EndpointId, SecretKey, PROTOCOL_VERSION,
    };
    use serde_json::{json, Value};

    async fn dispatch(
        rpc: &ApplicationRpc,
        peer: EndpointId,
        auth: &ControlRequest,
        path: &str,
        request: Value,
    ) -> (u16, Vec<u8>) {
        let mut response = rpc
            .handle(
                peer,
                ApplicationRequest {
                    auth: auth.clone(),
                    method: "POST".into(),
                    path: path.into(),
                    content_type: "application/json".into(),
                    body: serde_json::to_vec(&json!({"request": request})).unwrap(),
                },
            )
            .await;
        let mut body = Vec::new();
        while let Some(chunk) = response.body.next().await {
            body.extend(chunk.unwrap());
            assert!(body.len() <= 64 * 1024);
        }
        (response.head.status, body)
    }

    #[tokio::test]
    async fn paired_application_rpc_uses_installed_owner_and_revalidates_device() {
        let (_root, resources, security, caller, grant) = fixture().await;
        let principal = caller.principal();
        let owner = LanguageRuntime::new(&resources, &security).unwrap();
        let base = crate::host::router(
            crate::host::headless_frontend(),
            resources.clone(),
            security.clone(),
        );
        let ingress = MachineIngress {
            service: resources.store.machines().clone(),
            endpoint: Arc::new(std::sync::OnceLock::new()),
        };
        // Neither RPC adapter binds an endpoint. Both clone the actual router;
        // one deliberately omits installation injection to prove fail-closed.
        let missing =
            ApplicationRpc::new(base.clone(), ingress.clone(), security.origin()).unwrap();
        let rpc = ApplicationRpc::new(owner.attach(base), ingress, security.origin()).unwrap();
        let peer = SecretKey::from_bytes(&[5; 32]).public();
        let now = kanto_runtime::storage::unix_timestamp().unwrap() as i64;
        let pairing_caller =
            kanto_runtime::identity::caller::test_support::caller(&resources, "owner")
                .await
                .unwrap();
        let device_id = "dev_AAAAAAAAAAAAAAAAAAAA";
        resources
            .store
            .machines()
            .create_pairing_invitation(
                &pairing_caller,
                "invite_AAAAAAAAAAAAAAAAAAAA",
                &kanto_runtime::machines::secret_hash(&[1; 32]),
                now + 60,
                now,
            )
            .await
            .unwrap();
        resources
            .store
            .machines()
            .pair_device(
                "invite_AAAAAAAAAAAAAAAAAAAA",
                &[1; 32],
                &peer.to_string(),
                device_id,
                "Fixture phone",
                &[3; 32],
                now,
            )
            .await
            .unwrap();
        let auth = ControlRequest {
            protocol_version: PROTOCOL_VERSION,
            device_id: device_id.into(),
            device_secret: [3; 32],
        };
        let open = OpenDocument {
            scope: LanguageScope {
                runtime_id: security.runtime_id.clone(),
                project_directory_id: grant,
                client_epoch: "rpc-fixture-epoch".into(),
                chat_id: None,
            },
            path: "a.rs".into(),
            language: "rust".into(),
            revision: 3,
            content: "fn unsaved() {}\n".into(),
        };
        assert_eq!(rpc.authorized(peer, &auth).await, Ok(()));
        assert_eq!(
            dispatch(
                &missing,
                peer,
                &auth,
                "/api/projects/language/open",
                json!(open)
            )
            .await
            .0,
            500
        );
        let (status, body) = dispatch(
            &rpc,
            peer,
            &auth,
            "/api/projects/language/open",
            json!(open),
        )
        .await;
        assert_eq!(status, 200);
        let opened: DocumentOpened = serde_json::from_slice(&body).unwrap();
        let syntax = SyntaxRequest {
            document: opened.document.clone(),
            range: ByteRange { start: 0, end: 15 },
        };
        let (status, body) = dispatch(
            &rpc.clone(),
            peer,
            &auth,
            "/api/projects/language/syntax",
            json!(syntax),
        )
        .await;
        assert_eq!(status, 200);
        let view: SyntaxView = serde_json::from_slice(&body).unwrap();
        assert_eq!(view.document, opened.document);
        assert!(!view.highlights.is_empty());
        let operation = LanguageRequest {
            document: opened.document,
            server_id: "not-configured".into(),
            request_id: "rpc-unavailable".into(),
            operation: LanguageOperation::Diagnostics,
        };
        let (status, body) = dispatch(
            &rpc,
            peer,
            &auth,
            "/api/projects/language/lsp",
            json!(operation),
        )
        .await;
        assert_eq!(status, 200, "paired proof must supply LiveLanguageCaller");
        let reply: LanguageReply = serde_json::from_slice(&body).unwrap();
        assert!(matches!(reply.result, LanguageResult::Unavailable { .. }));
        resources
            .store
            .machines()
            .revoke_device(&pairing_caller, device_id)
            .await
            .unwrap();
        assert_eq!(rpc.authorized(peer, &auth).await, Err(401));
        assert_eq!(
            dispatch(
                &rpc,
                peer,
                &auth,
                "/api/projects/language/syntax",
                json!(syntax)
            )
            .await
            .0,
            401
        );
        assert_eq!(
            dispatch(
                &rpc,
                peer,
                &auth,
                "/api/projects/language/lsp",
                json!(operation)
            )
            .await
            .0,
            401
        );
        assert_eq!(
            std::fs::read_to_string(resources.data_dir.join("project/a.rs")).unwrap(),
            "fn saved() {}\n"
        );
        owner.shutdown(Duration::from_secs(2)).await.unwrap();
    }
}

#[tokio::test]
async fn a_server_registered_over_http_is_listed_as_trusted_for_the_editor() {
    use kanto_contracts::lsp::LspServerConfig;
    let fixture = http_fixture(false).await;
    // This test binary is an absolute, existing executable, so it can stand in for a server.
    let command = std::env::current_exe().unwrap().display().to_string();
    let server = LspServerConfig {
        id: "fixture-analyzer".into(),
        language_id: "rust".into(),
        command: command.clone(),
        args: Vec::new(),
        env: std::collections::BTreeMap::new(),
        file_extensions: vec!["rs".into()],
    };
    fixture
        .connection
        .register_language_server(server)
        .await
        .unwrap();
    let listed = fixture.connection.trusted_language_servers().await.unwrap();
    assert!(listed.iter().any(|view| {
        view.id == "fixture-analyzer" && view.language_id == "rust" && view.command == command
    }));
}
