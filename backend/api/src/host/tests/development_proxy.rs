//! Reproduce dx 0.7.7 proxy headers through registered ingress, not an auth bypass.
use super::*;

#[tokio::test]
async fn development_proxy_keeps_public_origin_and_private_host_distinct() {
    let (_root, store, _) = app().await;
    let backend = "127.0.0.1:38081".parse().unwrap();
    let frontend = "127.0.0.1:41013".parse().unwrap();
    let proxy_root = crate::test_directory::TestDirectory::new("kanto-http-proxy");
    let data = proxy_root.to_path_buf();
    let resources = RuntimeResources::from_store(store.clone(), &data).unwrap();
    let make_router = |security| {
        let mut front = headless_frontend();
        front.assets = Router::new().route(
            "/wasm/kanto-web.js",
            get(|| async {
                (
                    [("content-type", "text/javascript")],
                    "export default function init() {}",
                )
            }),
        );
        router(front, resources.clone(), security)
    };
    let proxied =
        |path: &str, method: &str, origin: Option<&str>, cookie: Option<&str>, body: &str| {
            let mut req = Request::builder()
                .uri(path)
                .method(method)
                .header("host", "127.0.0.1:38081")
                .header("x-proxied-by-dioxus", "true")
                .header("sec-fetch-site", "same-origin")
                .header("content-type", "application/json");
            if let Some(origin) = origin {
                req = req.header("origin", origin);
            }
            if let Some(cookie) = cookie {
                req = req.header("cookie", cookie);
            }
            req.body(Body::from(body.to_owned())).unwrap()
        };
    let public = "http://127.0.0.1:41013";
    // Original policy gives the user's exact failure; merely spoofing DX's
    // header must never activate development policy on an ordinary server.
    let ordinary =
        make_router(HttpState::new(&store, data.clone(), "http://127.0.0.1:38081").unwrap());
    assert_eq!(
        ordinary
            .oneshot(proxied("/wasm/kanto-web.js", "GET", Some(public), None, ""))
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );

    let (security, origin) = http_security(&store, &data, backend, None, Some(frontend)).unwrap();
    assert_eq!(origin, public);
    let app = make_router(security);
    let response = app
        .clone()
        .oneshot(proxied("/wasm/kanto-web.js", "GET", Some(public), None, ""))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["content-type"], "text/javascript");
    assert_eq!(response.headers()["x-content-type-options"], "nosniff");
    assert_eq!(
        to_bytes(response.into_body(), 1024).await.unwrap().as_ref(),
        b"export default function init() {}"
    );
    assert_eq!(
        app.clone()
            .oneshot(proxied(
                "/api/provider/accounts/list",
                "POST",
                Some(public),
                None,
                "{}"
            ))
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    for hostile in [
        "https://attacker.test",
        "http://127.0.0.1:38081",
        "http://127.0.0.1:41014",
        "null",
    ] {
        assert_eq!(
            app.clone()
                .oneshot(proxied(
                    "/wasm/kanto-web.js",
                    "GET",
                    Some(hostile),
                    None,
                    ""
                ))
                .await
                .unwrap()
                .status(),
            StatusCode::FORBIDDEN,
            "{hostile}"
        );
    }
    for (header, value, status) in [
        ("host", "attacker.test", StatusCode::MISDIRECTED_REQUEST),
        ("host", "127.0.0.1:38082", StatusCode::MISDIRECTED_REQUEST),
        ("sec-fetch-site", "cross-site", StatusCode::FORBIDDEN),
    ] {
        let mut req = proxied("/wasm/kanto-web.js", "GET", Some(public), None, "");
        req.headers_mut().insert(header, value.parse().unwrap());
        assert_eq!(app.clone().oneshot(req).await.unwrap().status(), status);
    }
    let response = app
        .clone()
        .oneshot(proxied(
            "/api/auth/login",
            "POST",
            Some(public),
            None,
            r#"{"username":"owner","password":"long test password"}"#,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let cookie = response.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    let response = app
        .clone()
        .oneshot(proxied(
            "/api/auth/status",
            "POST",
            Some(public),
            Some(&cookie),
            "{}",
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let status: serde_json::Value =
        serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap()).unwrap();
    assert_eq!(status["authenticated"], true);
    assert_eq!(
        app.clone()
            .oneshot(proxied(
                "/api/auth/logout",
                "POST",
                None,
                Some(&cookie),
                "{}"
            ))
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        app.clone()
            .oneshot(proxied(
                "/api/auth/logout",
                "POST",
                Some(public),
                Some(&cookie),
                "{}"
            ))
            .await
            .unwrap()
            .status(),
        StatusCode::PRECONDITION_REQUIRED
    );
    let binding: kanto_contracts::identity::SessionBinding =
        serde_json::from_value(status["binding"].clone()).unwrap();
    let mut logout = proxied(
        "/api/auth/logout",
        "POST",
        Some(public),
        Some(&cookie),
        "{}",
    );
    for (name, value) in [
        ("x-kanto-runtime", &binding.runtime_id),
        ("x-kanto-principal", &binding.principal_id),
        ("x-kanto-session", &binding.session_id),
    ] {
        logout.headers_mut().insert(name, value.parse().unwrap());
    }
    assert_eq!(
        app.clone().oneshot(logout).await.unwrap().status(),
        StatusCode::OK
    );

    let (_, explicit) = http_security(
        &store,
        &data,
        backend,
        Some("https://configured.test".into()),
        Some(frontend),
    )
    .unwrap();
    assert_eq!(explicit, "https://configured.test");
    let (security, origin) = http_security(
        &store,
        &data,
        backend,
        None,
        Some("0.0.0.0:41013".parse().unwrap()),
    )
    .unwrap();
    assert_eq!(origin, "http://127.0.0.1:38081");
    assert_eq!(
        make_router(security)
            .oneshot(proxied("/wasm/kanto-web.js", "GET", Some(public), None, ""))
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
}
