//! Real registered HTTP ingress, isolated SQL, no live provider requests.
use super::*;
use axum::{
    body::{to_bytes, Body},
    http::{Request, StatusCode},
    Extension,
};
use kanto_runtime::identity::Principal;
use kanto_runtime::storage::installed::DurableStore;
use tower::ServiceExt;

#[cfg(target_os = "linux")]
mod access_protocol;
mod assets;
mod bot_chat_create;
#[cfg(target_os = "linux")]
mod browser_data;
mod browser_device_profile;
mod client_ingress;
mod configuration;
mod daily_provider_costs;
#[cfg(all(feature = "iroh", target_os = "linux"))]
mod desktops;
mod development_proxy;
#[cfg(feature = "iroh")]
mod device_profile;
#[cfg(target_os = "linux")]
mod harness_mcp;
mod mcp_settings;
mod skills;
mod transcript;

async fn app() -> (crate::test_directory::TestDirectory, DurableStore, Router) {
    app_with_assets(Router::new().route("/assets/public.css", get(|| async { "body{}" }))).await
}

async fn app_with_assets(
    assets: Router,
) -> (crate::test_directory::TestDirectory, DurableStore, Router) {
    let store = DurableStore::connect("sqlite::memory:").await.unwrap();
    let hash = store
        .identity()
        .hash_password("long test password")
        .await
        .unwrap();
    store
        .identity()
        .create_initial_admin("owner", "owner", &hash, 1)
        .await
        .unwrap();
    let root = crate::test_directory::TestDirectory::new("kanto-http");
    let resources = RuntimeResources::from_store(store.clone(), &root).unwrap();
    let state = HttpState::new(&store, root.to_path_buf(), "https://kanto.test").unwrap();
    let mut frontend = headless_frontend();
    frontend.assets = assets;
    frontend.application = frontend
        .application
        .route(
            "/api/test/principal",
            get(|Extension(principal): Extension<Principal>| async move {
                principal.user_id().to_owned()
            }),
        )
        .fallback(|| async { "private SSR document" });
    (root, store.clone(), router(frontend, resources, state))
}

fn request(path: &str, method: &str, token: Option<&str>, body: &str) -> Request<Body> {
    let mut request = Request::builder()
        .uri(path)
        .method(method)
        .header("host", "kanto.test")
        .header("content-type", "application/json");
    if let Some(token) = token {
        request = request.header("authorization", format!("Bearer {token}"));
    }
    request.body(Body::from(body.to_owned())).unwrap()
}

#[tokio::test]
async fn schedule_writes_and_setup_status_receive_caller_proof() {
    use crate::auth::http::VerifiedDevice;
    use serde_json::json;

    let (_root, store, app) = app().await;
    let now = crate::auth::http::now().unwrap();
    let token = store
        .identity()
        .issue_session("owner", now)
        .await
        .unwrap()
        .token;
    let principal = store
        .identity()
        .authenticate(&token, now)
        .await
        .unwrap()
        .unwrap();
    let resources = RuntimeResources::from_store(store.clone(), &_root).unwrap();
    let caller = kanto_runtime::identity::caller::AuthenticatedCaller::from_session(
        resources,
        token.clone(),
    )
    .await
    .unwrap();
    let endpoint = "a".repeat(64);
    let invite = "invite_SCHEDULEAAAAAAAAA";
    let device = "dev_SCHEDULEAAAAAAAAAAAA";
    let machines = store.machines();
    machines
        .create_pairing_invitation(
            &caller,
            invite,
            &kanto_runtime::machines::secret_hash(&[1; 32]),
            now + 60,
            now,
        )
        .await
        .unwrap();
    machines
        .pair_device(
            invite,
            &[1; 32],
            &endpoint,
            device,
            "Schedule fixture",
            &[2; 32],
            now,
        )
        .await
        .unwrap();
    let authority = machines
        .authenticate_device_authority(&endpoint, device, &[2; 32], now)
        .await
        .unwrap();

    let pool = store.database.sqlite_pool().unwrap();
    sqlx::raw_sql("update machine_configuration set payload=json_set(payload,'$.agents[0].is_main_agent',json('true')) where id=1;
        insert into provider_accounts(id,provider_id,label,enabled,created_at,updated_at) values('fixture-account','openai','Fixture',1,0,0);")
        .execute(pool).await.unwrap();
    let account = kanto_runtime::storage::db::queries::providers::account_by_id(
        &store.database,
        "fixture-account",
    )
    .await
    .unwrap()
    .unwrap();
    kanto_runtime::storage::db::queries::providers::upsert_account(
        &store.database,
        &account,
        Some("schedule-fixture-token"),
        0,
    )
    .await
    .unwrap();
    sqlx::query("insert into provider_account_scopes(account_id,principal_id,valid,observation) values('fixture-account','owner',1,$1)")
        .bind(json!({"models":[{"id":"fixture","name":"Fixture","endpoint":"https://provider.invalid/v1/responses","protocol":"OpenAiResponses","thinking_variants":[],"supports_forced_tool_choice":false,"operations":["conversation"]}],"usage":{"subscription_quota":{"status":"unavailable"},"payg":{"status":"unavailable"}},"cached_at":0}).to_string())
        .execute(pool).await.unwrap();
    for paired in [false, true] {
        let id = uuid::Uuid::new_v4().to_string();
        let target = |revision| json!({"id": id, "expected_revision": revision});
        // The stored route is selectable; no dispatcher or live provider is started.
        let definition = json!({
            "name": "Ingress fixture", "prompt": "Check schedule ingress",
            "selection": {
                "kind": "direct", "provider_id": "openai",
                "account_id": "fixture-account", "model_id": "fixture"
            },
            "access_scope": "read_only",
            "timing": {"kind": "once", "at": now + 3600, "timezone": "UTC"},
            "overlap": "skip_while_active",
            "missed": {"kind": "skip"},
            "limits": {"model_attempts": 1, "tool_calls": 0, "parallel_workers": 0, "elapsed_seconds": 60},
            "paused": true
        });
        let mut occurrence = None;
        for (path, mut body, field, expected) in [
            (
                "/api/setup/status",
                json!({}),
                "machine_paired",
                json!(paired),
            ),
            (
                "/api/settings/schedules/save",
                json!({"request": {"id": id, "expected_revision": 0, "definition": definition}}),
                "revision",
                json!(1),
            ),
            (
                "/api/settings/schedules/pause",
                json!({"request": {"target": target(1), "paused": true}}),
                "revision",
                json!(2),
            ),
            (
                "/api/settings/schedules/run-now",
                json!({"request": {"target": target(2), "operation_id": id}}),
                "state",
                json!("pending_confirmation"),
            ),
            (
                "/api/settings/schedules/decide",
                json!({"request": {"target": target(2), "decision": "skip"}}),
                "state",
                json!("skipped"),
            ),
            (
                "/api/settings/schedules/retire",
                json!({"request": target(2)}),
                "retired",
                json!(true),
            ),
        ] {
            if path.ends_with("/decide") {
                body["request"]["occurrence_id"] = json!(occurrence.as_ref().unwrap());
            }
            let mut req = request(
                path,
                "POST",
                (!paired).then_some(token.as_str()),
                &body.to_string(),
            );
            if paired {
                req.extensions_mut()
                    .insert(VerifiedDevice::from_device(authority.clone()));
            }
            let response = app.clone().oneshot(req).await.unwrap();
            let status = response.status();
            let bytes = to_bytes(response.into_body(), 16 * 1024).await.unwrap();
            assert_eq!(
                status,
                StatusCode::OK,
                "{path} (paired={paired}): {}",
                String::from_utf8_lossy(&bytes)
            );
            let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            if path.ends_with("/run-now") {
                occurrence = Some(body["id"].as_str().unwrap().to_owned());
            }
            assert_eq!(body.get(field), Some(&expected), "{path} (paired={paired})");
        }
    }
}

#[tokio::test]
async fn password_write_rechecks_the_session_after_reading_a_delayed_body() {
    for first in [false, true] {
        let (_root, store, app) = app().await;
        if first {
            sqlx::query("delete from password_credentials")
                .execute(store.database.sqlite_pool().unwrap())
                .await
                .unwrap();
        }
        let now = crate::auth::http::now().unwrap();
        let token = store
            .identity()
            .issue_session("owner", now)
            .await
            .unwrap()
            .token;
        let other = store.identity().issue_session("owner", now).await.unwrap();
        let (reading, started) = tokio::sync::oneshot::channel();
        let (send, receive) = tokio::sync::oneshot::channel::<String>();
        let body = Body::from_stream(futures_util::stream::once(async move {
            let _ = reading.send(());
            Ok::<_, std::io::Error>(receive.await.unwrap())
        }));
        let mut req = request("/api/auth/password", "POST", Some(&token), "");
        *req.body_mut() = body;
        let pending = tokio::spawn(app.oneshot(req));
        started.await.unwrap();
        store.identity().revoke_session(&token).await.unwrap();
        send.send(serde_json::json!({"password":"revoked chosen password","current_password":"long test password"}).to_string()).unwrap();
        assert!(!pending.await.unwrap().unwrap().status().is_success());
        assert!(store
            .identity()
            .authenticate(&other.token, now)
            .await
            .unwrap()
            .is_some());
        assert_eq!(
            store.identity().has_password("owner").await.unwrap(),
            !first
        );
        assert!(store
            .identity()
            .login("owner", "revoked chosen password", now)
            .await
            .is_err());
        if !first {
            assert!(store
                .identity()
                .login("owner", "long test password", now)
                .await
                .is_ok());
        }
    }
}

#[tokio::test]
async fn configured_owner_does_not_authenticate_any_http_route() {
    let (_root, store, app) = app().await;
    let token = store
        .identity()
        .issue_session("owner", crate::auth::http::now().unwrap())
        .await
        .unwrap()
        .token;
    let chat = store.create_chat("Authentication fixture").await.unwrap();
    let goal = format!(r#"{{"chat_id":{chat}}}"#);
    let context = format!(r#"{{"request":{{"chat_id":{chat},"offset":0}}}}"#);
    for (path, method, body) in [
        ("/v1/models", "GET", ""),
        ("/v1beta/models", "GET", ""),
        (
            "/api/provider/accounts/list",
            "POST",
            r#"{"provider_id":"custom"}"#,
        ),
        ("/api/conversations/goal", "POST", &goal),
        ("/api/agent/context/inspect", "POST", &context),
        ("/api/settings/context/memory/load", "POST", "{}"),
        ("/api/settings/context/memory/knowledge-count", "POST", "{}"),
        ("/api/setup/complete", "POST", r#"{"outcome":"skipped"}"#),
        ("/api/test/principal", "GET", ""),
    ] {
        let response = app
            .clone()
            .oneshot(request(path, method, None, body))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{path}");
        let live = app
            .clone()
            .oneshot(request(path, method, Some(&token), body))
            .await
            .unwrap();
        assert_eq!(live.status(), StatusCode::OK, "{path}");
    }
    // An obsolete route must stay absent even with a valid session.
    let removed = app
        .clone()
        .oneshot(request("/api/memory/settings", "POST", Some(&token), "{}"))
        .await
        .unwrap();
    assert_eq!(removed.status(), StatusCode::NOT_FOUND);
    for path in ["/", "/anything"] {
        let response = app
            .clone()
            .oneshot(request(path, "GET", None, ""))
            .await
            .unwrap();
        assert!(
            response.status().is_redirection(),
            "{path} must not bypass SSR auth by omitting Accept"
        );
        assert_eq!(response.headers()["location"], "/enter");
    }
    for path in ["/assets/not-registered", "/wasm/not-registered.js"] {
        assert_eq!(
            app.clone()
                .oneshot(request(path, "GET", None, ""))
                .await
                .unwrap()
                .status(),
            StatusCode::NOT_FOUND
        );
    }
    let response = app
        .oneshot(request("/assets/public.css", "GET", None, ""))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
}

#[tokio::test]
async fn provider_accounts_oauth_start_round_trips_a_bound_attempt() {
    use kanto_client::{
        connection::ClientError,
        in_process::{InProcessBody, InProcessConnection},
        providers::ProviderAccountsConnection,
        service::check_response_body,
    };
    use kanto_contracts::{
        events::{AppEvent, ChangeDomain},
        providers::accounts::{OAuthFlow, OAuthStartIntent, OAuthTarget},
    };
    use kanto_runtime::storage::{db::queries::providers, installed::ProviderAccount};

    let (_root, store, app) = app().await;
    let now = crate::auth::http::now().unwrap();
    let token = store
        .identity()
        .issue_session("owner", now)
        .await
        .unwrap()
        .token;
    providers::reserve_account(
        &store.database,
        "owner",
        &ProviderAccount {
            id: "original".into(),
            provider_id: "google".into(),
            method: "gemini_signin".into(),
            region: String::new(),
            label: "Fixture".into(),
            enabled: true,
            credential_present: false,
        },
        now,
    )
    .await
    .unwrap();

    let oauth_status = request(
        "/api/provider/oauth/status",
        "POST",
        None,
        r#"{"attempt_id":"retained"}"#,
    );
    assert_eq!(
        app.clone().oneshot(oauth_status).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );

    let client = InProcessConnection::from_dispatch(move |path, body, _| {
        let router = app.clone();
        let req = request(path, "POST", Some(&token), &body.to_string());
        Box::pin(async move {
            let res = router.oneshot(req).await.unwrap();
            let status = res.status().as_u16();
            let content_type = res
                .headers()
                .get("content-type")
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned);
            let bytes = to_bytes(res.into_body(), 256 * 1024).await.unwrap();
            let mut body = InProcessBody::from_bytes(bytes.to_vec());
            check_response_body(status, content_type.as_deref(), false, &mut body).await?;
            Ok(body)
        })
    });
    let mut events = store.database.signals().subscribe();
    let mut intent = OAuthStartIntent {
        provider_id: "google".into(),
        method: "gemini_signin".into(),
        attempt_id: "retained".into(),
        flow: OAuthFlow::Browser,
        target: Some(OAuthTarget {
            account_id: "original".into(),
            expected_revision: 1,
        }),
    };
    let rejected = client.start_provider_oauth(intent.clone()).await;
    assert!(matches!(
        rejected,
        Err(ClientError::Refused { status: 422, .. })
    ));
    assert!(events.try_recv().is_err());

    // The refusal didn't reserve the ID. Gemini's browser start opens only an
    // ephemeral loopback listener; it doesn't call the provider before approval.
    intent.target.as_mut().unwrap().expected_revision = 0;
    let ack = client.start_provider_oauth(intent).await.unwrap();
    assert_eq!(ack.id, "retained");
    assert_eq!(ack.account_id.as_deref(), Some("original"));
    assert_eq!(ack.status, "browser_authorization_required");
    assert_eq!(
        client
            .provider_oauth_status(ack.id.clone())
            .await
            .unwrap()
            .id,
        ack.id
    );
    let committed = events.try_recv().unwrap();
    assert_eq!(committed.principal, "owner");
    assert_eq!(
        committed.event,
        AppEvent::DataChanged {
            domain: ChangeDomain::Accounts
        }
    );
}

#[tokio::test]
async fn account_status_exposes_username_only_to_the_authenticated_session() {
    let (_root, store, app) = app().await;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let session = store.identity().issue_session("owner", now).await.unwrap();
    for token in [None, Some(session.token.as_str())] {
        let response = app
            .clone()
            .oneshot(request("/api/auth/status", "POST", token, "{}"))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let status: kanto_contracts::identity::AuthStatus =
            serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap()).unwrap();
        assert_eq!(status.authenticated, token.is_some());
        assert_eq!(status.username.as_deref(), token.map(|_| "owner"));
        assert_eq!(status.principal_id.as_deref(), token.map(|_| "owner"));
    }
}

// Registered infrastructure routes save local storage settings, reject
// crafted external database or object-storage selections, and keep recorded
// values untouched unless a real local save is requested.

// A revoked cookie with matching caller expectations must not keep private
// authority, while public status still reports the current truth.
#[tokio::test]
async fn revoked_cookie_expectations_report_public_status_and_reject_private_calls() {
    let (_root, store, app) = app().await;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let session = store.identity().issue_session("owner", now).await.unwrap();
    let response = app
        .clone()
        .oneshot(request(
            "/api/auth/status",
            "POST",
            Some(&session.token),
            "{}",
        ))
        .await
        .unwrap();
    let status: kanto_contracts::identity::AuthStatus =
        serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap()).unwrap();
    let binding = status
        .binding
        .expect("an authenticated status exposes the binding");
    store
        .identity()
        .revoke_session(&session.token)
        .await
        .unwrap();
    let public = app
        .clone()
        .oneshot(stale_cookie_request(
            "/api/auth/status",
            "POST",
            &session.token,
            &binding,
        ))
        .await
        .unwrap();
    assert_eq!(public.status(), StatusCode::OK);
    let status: kanto_contracts::identity::AuthStatus =
        serde_json::from_slice(&to_bytes(public.into_body(), 4096).await.unwrap()).unwrap();
    assert!(!status.authenticated);
    assert!(status.binding.is_none());
    let private = app
        .oneshot(stale_cookie_request(
            "/api/test/principal",
            "GET",
            &session.token,
            &binding,
        ))
        .await
        .unwrap();
    assert_eq!(private.status(), StatusCode::UNAUTHORIZED);
}

fn stale_cookie_request(
    path: &str,
    method: &str,
    token: &str,
    binding: &kanto_contracts::identity::SessionBinding,
) -> Request<Body> {
    let mut request = request(path, method, None, "{}");
    request
        .headers_mut()
        .insert("origin", "https://kanto.test".parse().unwrap());
    request
        .headers_mut()
        .insert("cookie", format!("kanto_session={token}").parse().unwrap());
    for (name, value) in [
        ("x-kanto-runtime", binding.runtime_id.as_str()),
        ("x-kanto-principal", binding.principal_id.as_str()),
        ("x-kanto-session", binding.session_id.as_str()),
    ] {
        request.headers_mut().insert(name, value.parse().unwrap());
    }
    request
}

#[tokio::test]
async fn login_cookie_csrf_logout_and_revocation_use_real_server_functions() {
    let (_root, store, app) = app().await;
    let response = app
        .clone()
        .oneshot(request(
            "/api/auth/login",
            "POST",
            None,
            r#"{"username":"owner","password":"long test password"}"#,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let cookie = response.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .to_owned();
    for flag in [
        "kanto_session=",
        "HttpOnly",
        "SameSite=Strict",
        "Secure",
        "Path=/",
    ] {
        assert!(cookie.contains(flag), "{flag}");
    }
    let binding: kanto_contracts::identity::SessionBinding =
        serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap()).unwrap();
    assert!(binding.is_valid());
    assert_eq!(binding.principal_id, "owner");
    let cookie_pair = cookie.split(';').next().unwrap();
    let token = cookie_pair.split_once('=').unwrap().1;
    let response = app
        .clone()
        .oneshot(request("/api/test/principal", "GET", Some(token), ""))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(to_bytes(response.into_body(), 1024).await.unwrap(), "owner");
    let mut missing_origin = request("/api/auth/logout", "POST", None, "{}");
    missing_origin
        .headers_mut()
        .insert("cookie", cookie_pair.parse().unwrap());
    assert_eq!(
        app.clone().oneshot(missing_origin).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
    let mut logout = request("/api/auth/logout", "POST", None, "{}");
    logout
        .headers_mut()
        .insert("cookie", cookie_pair.parse().unwrap());
    logout
        .headers_mut()
        .insert("origin", "https://kanto.test".parse().unwrap());
    for (name, value) in [
        ("x-kanto-runtime", &binding.runtime_id),
        ("x-kanto-principal", &binding.principal_id),
        ("x-kanto-session", &binding.session_id),
    ] {
        logout.headers_mut().insert(name, value.parse().unwrap());
    }
    let response = app.clone().oneshot(logout).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(response.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .contains("Max-Age=0"));
    assert!(store
        .identity()
        .authenticate(token, 1)
        .await
        .unwrap()
        .is_none());
    assert_eq!(
        app.oneshot(request("/api/test/principal", "GET", Some(token), ""))
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn wrong_origin_host_ambiguous_credentials_and_nonadmins_fail_closed() {
    let (_root, store, app) = app().await;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let session = store.identity().issue_session("owner", now).await.unwrap();
    for (header, value, expected) in [
        ("origin", "https://attacker.test", StatusCode::FORBIDDEN),
        ("origin", "null", StatusCode::FORBIDDEN),
        ("host", "attacker.test", StatusCode::MISDIRECTED_REQUEST),
        ("sec-fetch-site", "cross-site", StatusCode::FORBIDDEN),
        ("cookie", "kanto_session=other", StatusCode::UNAUTHORIZED),
    ] {
        let mut req = request("/api/test/principal", "GET", Some(&session.token), "");
        req.headers_mut().insert(header, value.parse().unwrap());
        assert_eq!(
            app.clone().oneshot(req).await.unwrap().status(),
            expected,
            "{header}"
        );
    }
    let pool = store.database.sqlite_pool().expect("sqlite fixture");
    sqlx::query("update users set role='member'")
        .execute(pool)
        .await
        .unwrap();
    for path in ["/api/test/principal", "/v1/models", "/"] {
        assert_eq!(
            app.clone()
                .oneshot(request(path, "GET", Some(&session.token), ""))
                .await
                .unwrap()
                .status(),
            StatusCode::FORBIDDEN
        );
    }
    sqlx::query("update users set enabled=false")
        .execute(pool)
        .await
        .unwrap();
    assert_eq!(
        app.oneshot(request(
            "/api/test/principal",
            "GET",
            Some(&session.token),
            ""
        ))
        .await
        .unwrap()
        .status(),
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn login_is_bounded_and_obsolete_setup_no_longer_exists() {
    let (_root, store, app) = app().await;
    let response = app
        .clone()
        .oneshot(request(
            "/api/auth/login",
            "POST",
            None,
            &"x".repeat(16 * 1024 + 1),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let token = store
        .identity()
        .issue_session("owner", now)
        .await
        .unwrap()
        .token;
    assert_eq!(
        app.clone()
            .oneshot(request(
                "/api/provider/setup/status",
                "POST",
                Some(&token),
                "{}"
            ))
            .await
            .unwrap()
            .status(),
        StatusCode::NOT_FOUND
    );
    let response = app
        .oneshot(request(
            "/api/auth/login",
            "POST",
            None,
            r#"{"username":"owner","password":"wrong"}"#,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[test]
fn public_deployment_requires_explicit_secure_origin() {
    for origin in [
        "http://0.0.0.0:4587",
        "http://kanto.test",
        "https://user:pass@kanto.test",
        "https://kanto.test/path",
        "https://kanto.test/?query",
    ] {
        assert!(
            crate::auth::http::HttpPolicy::new(origin).is_err(),
            "{origin}"
        );
    }
    let local = crate::auth::http::HttpPolicy::new("http://127.0.0.1:4587").unwrap();
    assert!(!local.cookie("token", 1).contains("Secure"));
    assert!(crate::auth::http::HttpPolicy::new("http://[::1]:4587").is_ok());
}

#[tokio::test]
async fn chat_read_mark_advances_and_counts_only_new_answers() {
    use kanto_contracts::{
        conversations::browse::ChatPage,
        events::{AppEvent, ChangeDomain},
    };
    let (_root, store, app) = app().await;
    let chat = store.create_chat("Chat").await.unwrap();
    let pool = store.database.sqlite_pool().unwrap();
    let append = |role: &'static str| async move {
        sqlx::query_scalar::<_, i64>(
            "insert into messages(chat_id,role,content) values($1,$2,'Message') returning id",
        )
        .bind(chat)
        .bind(role)
        .fetch_one(pool)
        .await
        .unwrap()
    };
    let earlier = append("user").await;
    let seen = append("assistant").await;
    let token = store
        .identity()
        .issue_session("owner", crate::auth::http::now().unwrap())
        .await
        .unwrap()
        .token;
    let mut changes = store.database.signals().subscribe();
    for through in [seen, earlier] {
        let res = app
            .clone()
            .oneshot(request(
                &format!("/api/chats/{chat}/read"),
                "PUT",
                Some(&token),
                &format!(r#"{{"through":{through}}}"#),
            ))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
    }
    let change = changes.try_recv().unwrap();
    assert_eq!(change.principal, "owner");
    assert_eq!(
        change.event,
        AppEvent::DataChanged {
            domain: ChangeDomain::Sidebar
        }
    );
    assert!(changes.try_recv().is_err());

    append("tool").await;
    append("user").await;
    let answer = append("assistant").await;
    let res = app
        .clone()
        .oneshot(request(
            "/api/conversations/page",
            "POST",
            Some(&token),
            r#"{"request":{"group":"All","query":"","after":null,"limit":10}}"#,
        ))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let page: ChatPage =
        serde_json::from_slice(&to_bytes(res.into_body(), 4096).await.unwrap()).unwrap();
    let summary = &page.chats[0];
    assert_eq!(summary.unread, 1);
    assert_eq!(summary.seen_through, Some(seen));
    assert_eq!(summary.last_message_id, Some(answer));
}

#[tokio::test]
async fn chat_steering_to_a_closed_run_returns_a_run_changed_conflict() {
    use kanto_contracts::conversations::steering::ChatSteerConflict;
    let (_root, store, app) = app().await;
    let chat = store.create_chat("Chat").await.unwrap();
    let token = store
        .identity()
        .issue_session("owner", crate::auth::http::now().unwrap())
        .await
        .unwrap()
        .token;
    let res = app
        .oneshot(request(
            &format!("/api/chats/{chat}/steer"),
            "POST",
            Some(&token),
            r#"{"run_id":"displayed-run","text":"Use the notes","attachments":[],"client_id":"send-now"}"#,
        ))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::CONFLICT);
    let body = to_bytes(res.into_body(), 1024).await.unwrap();
    assert_eq!(
        serde_json::from_slice::<ChatSteerConflict>(&body).unwrap(),
        ChatSteerConflict::RunChanged
    );
}
