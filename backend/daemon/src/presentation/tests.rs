use super::*;
use axum::extract::{Request as AxumRequest, State};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use dioxus::server::axum::http::{request::Parts, StatusCode};
use kanto_api::{auth::http::SESSION_COOKIE, resources::RuntimeResources};
use kanto_client::connection::GoalConnection;
use kanto_client::identity::{CookieIdentityConnection, IdentityConnection};
use kanto_client::projects::language::LanguageConnection;
use kanto_client::projects::ProjectConnection;
use kanto_contracts::projects::language::*;
use kanto_runtime::storage::installed::DurableStore;
use std::sync::{Arc, Mutex};

fn timestamp() -> i64 {
    kanto_runtime::storage::unix_timestamp().unwrap() as i64
}

/// Render context captured from a request the real gate authenticated.
type CapturedRender = Arc<Mutex<Option<(Principal, InProcessRouter)>>>;

struct Fixture {
    store: DurableStore,
    token: String,
    state: HttpState,
    principal: Principal,
    router: InProcessRouter,
    language: Option<kanto_api::host::LanguageRuntime>,
    _root: TestRoot,
}

struct TestRoot(std::path::PathBuf);

impl Drop for TestRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn capture_render_context(
    State(captured): State<CapturedRender>,
    request: AxumRequest,
) -> Response {
    let (principal, router) = {
        let extensions = request.extensions();
        (
            extensions
                .get::<Principal>()
                .cloned()
                .expect("the gate inserts the verified principal"),
            extensions
                .get::<InProcessRouter>()
                .cloned()
                .expect("presentation attaches the dispatch router"),
        )
    };
    *captured.lock().unwrap() = Some((principal, router));
    StatusCode::OK.into_response()
}

/// Real store, real session and the real gate: the render principal below
/// is captured from an authenticated request, never constructed by a test.
async fn fixture() -> Fixture {
    fixture_with_language(true).await
}

async fn fixture_with_language(installed: bool) -> Fixture {
    use std::os::unix::fs::DirBuilderExt;
    let data_dir = std::env::temp_dir().join(format!(
        "kanto-presentation-{:032x}",
        rand::random::<u128>()
    ));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&data_dir)
        .unwrap();
    let root = TestRoot(data_dir.clone());
    let store = DurableStore::connect_at("sqlite::memory:", &data_dir)
        .await
        .unwrap();
    let hash = store
        .identity()
        .hash_password("fixture password")
        .await
        .unwrap();
    store
        .identity()
        .create_initial_admin("fixture-owner", "fixture-owner", &hash, timestamp())
        .await
        .unwrap();
    let token = store
        .identity()
        .issue_session("fixture-owner", timestamp())
        .await
        .unwrap()
        .token;
    let resources = RuntimeResources::from_store(store.clone(), &data_dir).unwrap();
    let state = HttpState::new(&store, data_dir, "https://kanto.test").unwrap();
    let captured: CapturedRender = Default::default();
    let services = Router::new()
        .route("/api/test/ssr-context", get(capture_render_context))
        .with_state(captured.clone());
    let language =
        installed.then(|| kanto_api::host::LanguageRuntime::new(&resources, &state).unwrap());
    let app = kanto_api::host::router_with(
        kanto_api::host::headless_frontend(),
        resources,
        state.clone(),
        services,
    );
    let app = if let Some(language) = &language {
        language.attach(app)
    } else {
        app
    };
    // Same ordering as managed/standalone roots: capture after injection.
    let app = attach(app);
    let response = app
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/api/test/ssr-context")
                .header("host", "kanto.test")
                .header("cookie", format!("{SESSION_COOKIE}={token}"))
                .header("x-kanto-runtime", state.runtime_id.clone())
                .header("x-kanto-principal", "fixture-owner")
                .header(
                    "x-kanto-session",
                    kanto_runtime::identity::session_binding(&token),
                )
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "the real gate authenticates the fixture session"
    );
    let (principal, router) = captured
        .lock()
        .unwrap()
        .take()
        .expect("the authenticated render context was captured");
    Fixture {
        store,
        token,
        state,
        principal,
        router,
        language,
        _root: root,
    }
}

async fn language_document(fixture: &Fixture) -> OpenDocument {
    let project = fixture.state.data_dir.join("project");
    std::fs::create_dir(&project).unwrap();
    std::fs::write(project.join("a.rs"), "fn saved() {}\n").unwrap();
    let selected = kanto_runtime::projects::selection::select(
        &fixture.store.database,
        &fixture.principal,
        kanto_contracts::projects::ProjectTarget::Directory(project.to_string_lossy().into_owned()),
        None,
    )
    .await
    .unwrap();
    OpenDocument {
        scope: LanguageScope {
            runtime_id: fixture.state.runtime_id.clone(),
            project_directory_id: selected.directory.unwrap().id,
            client_epoch: "ssr-fixture-epoch".into(),
            chat_id: None,
        },
        path: "a.rs".into(),
        language: "rust".into(),
        revision: 3,
        content: "fn unsaved() {}\n".into(),
    }
}

#[tokio::test]
async fn ssr_language_calls_share_installed_owner_and_recheck_revocation() {
    let fixture = fixture().await;
    let request = language_document(&fixture).await;
    FullstackContext::new(render_parts(&fixture, "kanto.test", true))
        .scope(async {
            let first = in_process_connection().unwrap();
            let opened = first.open_language_document(request).await.unwrap();
            assert_eq!(opened.syntax, SyntaxSupport::TreeSitter);
            // A distinct SSR connection must reach the same installed cache.
            let second = in_process_connection().unwrap();
            let changed = second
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
            let syntax = first
                .project_syntax(SyntaxRequest {
                    document: changed.clone(),
                    range: ByteRange { start: 0, end: 16 },
                })
                .await
                .unwrap();
            assert_eq!(syntax.document, changed);
            assert!(!syntax.highlights.is_empty());
            // Unsupported diagnostics exercises actual LiveLanguageCaller
            // extraction without finding/launching any registered server.
            let operation = LanguageRequest {
                document: changed.clone(),
                server_id: "not-configured".into(),
                request_id: "ssr-unavailable".into(),
                operation: LanguageOperation::Diagnostics,
            };
            let reply = first
                .project_language_operation(operation.clone())
                .await
                .unwrap();
            assert!(matches!(reply.result, LanguageResult::Unavailable { .. }));
            fixture
                .store
                .identity()
                .revoke_session(&fixture.token)
                .await
                .unwrap();
            assert_eq!(
                first
                    .project_syntax(SyntaxRequest {
                        document: changed,
                        range: ByteRange { start: 0, end: 1 },
                    })
                    .await,
                Err(ClientError::Unauthorized)
            );
            assert_eq!(
                second.project_language_operation(operation).await,
                Err(ClientError::Unauthorized)
            );
        })
        .await;
    assert_eq!(
        std::fs::read_to_string(fixture.state.data_dir.join("project/a.rs")).unwrap(),
        "fn saved() {}\n"
    );
    fixture
        .language
        .as_ref()
        .unwrap()
        .shutdown(std::time::Duration::from_secs(2))
        .await
        .unwrap();
}

#[tokio::test]
async fn ssr_language_calls_without_installed_owner_fail_closed() {
    let fixture = fixture_with_language(false).await;
    let request = language_document(&fixture).await;
    FullstackContext::new(render_parts(&fixture, "kanto.test", true))
        .scope(async {
            let connection = in_process_connection().unwrap();
            assert_eq!(
                connection.open_language_document(request).await,
                Err(ClientError::Rejected(500))
            );
        })
        .await;
    assert_eq!(
        std::fs::read_to_string(fixture.state.data_dir.join("project/a.rs")).unwrap(),
        "fn saved() {}\n"
    );
}

/// Render request parts as the gate leaves them for the SSR component:
/// request headers, the attached router, the request-scoped state and the
/// principal the real gate verified for the captured browser session.
fn render_parts(fixture: &Fixture, host: &str, authenticated: bool) -> Parts {
    let mut builder = Request::builder()
        .method("GET")
        .uri("/")
        .header("host", host);
    if authenticated {
        builder = builder.header("cookie", format!("{SESSION_COOKIE}={}", fixture.token));
    }
    let (mut parts, ()) = builder.body(()).unwrap().into_parts();
    parts.extensions.insert(fixture.router.clone());
    parts.extensions.insert(fixture.state.clone());
    if authenticated {
        parts.extensions.insert(fixture.principal.clone());
    }
    parts
}

fn sqlite_pool(fixture: &Fixture) -> &sqlx::SqlitePool {
    fixture
        .store
        .database
        .sqlite_pool()
        .expect("sqlite fixture")
}

#[tokio::test]
async fn authenticated_ssr_calls_preserve_principal_and_session_binding() {
    let fixture = fixture().await;
    let (status, projects) = FullstackContext::new(render_parts(&fixture, "kanto.test", true))
        .scope(async {
            let connection = in_process_connection().expect("in-process client");
            let status = connection.auth_status().await.unwrap();
            let projects = connection.projects().await.unwrap();
            (status, projects)
        })
        .await;
    assert!(status.authenticated);
    assert_eq!(status.principal_id.as_deref(), Some("fixture-owner"));
    assert!(
        status.binding.is_some(),
        "SSR keeps the browser session binding"
    );
    assert!(projects.is_empty());
}

#[tokio::test]
async fn revoked_browser_session_loses_private_calls_from_the_same_connection() {
    let fixture = fixture().await;
    FullstackContext::new(render_parts(&fixture, "kanto.test", true))
        .scope(async {
            let connection = in_process_connection().expect("in-process client");
            assert!(connection.projects().await.unwrap().is_empty());
            fixture
                .store
                .identity()
                .revoke_session(&fixture.token)
                .await
                .unwrap();
            assert_eq!(connection.projects().await, Err(ClientError::Unauthorized));
            let status = connection.auth_status().await.unwrap();
            assert!(!status.authenticated);
            assert!(status.binding.is_none());
        })
        .await;
}

#[tokio::test]
async fn expired_browser_session_loses_private_calls_from_the_same_connection() {
    let fixture = fixture().await;
    FullstackContext::new(render_parts(&fixture, "kanto.test", true))
        .scope(async {
            let connection = in_process_connection().expect("in-process client");
            assert!(connection.projects().await.unwrap().is_empty());
            sqlx::query("update auth_sessions set expires_at=0")
                .execute(sqlite_pool(&fixture))
                .await
                .unwrap();
            assert_eq!(connection.projects().await, Err(ClientError::Unauthorized));
        })
        .await;
}

#[tokio::test]
async fn ssr_private_calls_recheck_current_role_grants_each_dispatch() {
    let fixture = fixture().await;
    FullstackContext::new(render_parts(&fixture, "kanto.test", true))
        .scope(async {
            let connection = in_process_connection().expect("in-process client");
            assert!(connection.projects().await.is_ok());
            sqlx::query("update users set role='member' where id='fixture-owner'")
                .execute(sqlite_pool(&fixture))
                .await
                .unwrap();
            assert_eq!(connection.projects().await, Err(ClientError::Forbidden));
        })
        .await;
}

#[tokio::test]
async fn ssr_logout_revokes_private_access_and_public_status_is_anonymous() {
    let fixture = fixture().await;
    FullstackContext::new(render_parts(&fixture, "kanto.test", true))
        .scope(async {
            let connection = in_process_connection().expect("in-process client");
            connection.logout().await.unwrap();
            let before = fixture.store.list_chats().await.unwrap().len();
            assert_eq!(
                connection.create_goal("must not execute".into()).await,
                Err(ClientError::Unauthorized)
            );
            assert_eq!(fixture.store.list_chats().await.unwrap().len(), before);
            let status = connection.auth_status().await.unwrap();
            assert!(!status.authenticated, "logout is visible to public status");
            assert!(status.binding.is_none());
        })
        .await;
}

#[tokio::test]
async fn unauthenticated_ssr_still_reaches_public_setup_state() {
    let fixture = fixture().await;
    let status = FullstackContext::new(render_parts(&fixture, "kanto.test", false))
        .scope(async {
            let connection = in_process_connection().expect("in-process client");
            connection.auth_status().await.unwrap()
        })
        .await;
    assert!(!status.authenticated);
    assert!(!status.setup_required, "the fixture already has an owner");
    assert!(status.binding.is_none());
}

#[tokio::test]
async fn ssr_principal_without_a_browser_session_cannot_reach_private_calls() {
    let fixture = fixture().await;
    // The captured principal exists, but no cookie is forwarded; the real
    // gate must reject rather than trust the render-time extension.
    let (mut parts, ()) = Request::builder()
        .method("GET")
        .uri("/")
        .header("host", "kanto.test")
        .body(())
        .unwrap()
        .into_parts();
    parts.extensions.insert(fixture.router.clone());
    parts.extensions.insert(fixture.state.clone());
    parts.extensions.insert(fixture.principal.clone());
    FullstackContext::new(parts)
        .scope(async {
            let connection = in_process_connection().expect("in-process client");
            assert_eq!(connection.projects().await, Err(ClientError::Unauthorized));
            let status = connection.auth_status().await.unwrap();
            assert!(!status.authenticated);
            assert!(status.binding.is_none());
        })
        .await;
}

#[tokio::test]
async fn dispatches_cannot_spoof_a_cross_origin_host() {
    let fixture = fixture().await;
    let error = FullstackContext::new(render_parts(&fixture, "evil.example", true))
        .scope(async {
            let connection = in_process_connection().expect("in-process client");
            connection.auth_status().await.unwrap_err()
        })
        .await;
    assert_eq!(error, ClientError::Rejected(421));
}

#[tokio::test]
async fn login_commits_the_session_cookie_to_the_ssr_response() {
    let fixture = fixture().await;
    let context = FullstackContext::new(render_parts(&fixture, "kanto.test", false));
    let binding = context
        .clone()
        .scope(async {
            let connection = in_process_connection().expect("in-process client");
            connection
                .login("fixture-owner".into(), "fixture password".into())
                .await
                .unwrap()
        })
        .await;
    assert!(binding.is_valid());
    let headers = context.take_response_headers().expect("response headers");
    let set_cookie = headers.get(header::SET_COOKIE).unwrap().to_str().unwrap();
    let cookie = set_cookie.split(';').next().unwrap();
    let mut parts = render_parts(&fixture, "kanto.test", false);
    parts
        .headers
        .insert(header::COOKIE, HeaderValue::from_str(cookie).unwrap());
    let status = FullstackContext::new(parts)
        .scope(async {
            in_process_connection()
                .unwrap()
                .auth_status()
                .await
                .unwrap()
        })
        .await;
    assert!(status.authenticated);
    assert_eq!(status.binding, Some(binding));
}

#[tokio::test]
async fn configuration_ssr_bridge_reenters_registered_cookie_auth_and_cannot_reuse_revoked_render_session(
) {
    use kanto_client::{configuration::ConfigurationConnection, connection::ClientError};
    let f = fixture_with_language(false).await;
    dioxus::fullstack::FullstackContext::new(render_parts(&f, "kanto.test", true)).scope(async {
        let connection = crate::presentation::in_process_connection().unwrap();
        let initial = connection.load_configuration().await.unwrap();
        let mut proposed = initial.clone();
        proposed.set_primary_agent_prompt_text(" SSR retained 日本 e\u{301}\r\n\r\nlast\n".into());
        let saved = connection.save_configuration(proposed.clone()).await.unwrap();
        proposed.revision += 1; assert_eq!(saved, proposed);
        assert_eq!(saved.preferences.chat_budget, initial.preferences.chat_budget);
        assert_eq!(saved.agents, initial.agents);
        assert_eq!(saved.default_runtime, initial.default_runtime);
        assert_eq!(connection.save_configuration(initial).await, Err(ClientError::Conflict));
        assert_eq!(connection.load_configuration().await.unwrap(), saved);
        f.store.identity().revoke_session(&f.token).await.unwrap();
        let session = f.store.identity().issue_session(f.principal.user_id(), kanto_runtime::storage::unix_timestamp().unwrap() as i64).await.unwrap();
        let fresh = f.store.identity().authenticate(&session.token, timestamp()).await.unwrap().unwrap();
        assert_eq!(fresh, f.principal);
        let row = kanto_runtime::storage::db::queries::configuration::load(&f.store.database).await.unwrap();
        assert_eq!(connection.save_configuration(saved).await, Err(ClientError::Unauthorized),
            "the captured render connection forwards ONLY its original cookie, never a new same-principal session");
        assert_eq!(kanto_runtime::storage::db::queries::configuration::load(&f.store.database).await.unwrap(), row);
    }).await;
}
