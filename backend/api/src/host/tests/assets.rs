//! Match Dioxus 0.7.7's debug directory services and release individual-file services.
use super::*;
use crate::test_directory::TestDirectory;
use tower_http::services::{ServeDir, ServeFile};

struct Assets(TestDirectory);
impl Assets {
    fn new() -> Self {
        let root = TestDirectory::new("kanto-assets");
        std::fs::create_dir_all(root.join("assets")).unwrap();
        std::fs::create_dir_all(root.join("wasm")).unwrap();
        for (path, _, bytes) in FILES {
            std::fs::write(root.join(path.trim_start_matches('/')), bytes).unwrap();
        }
        std::fs::write(root.join("private"), PRIVATE).unwrap();
        Self(root)
    }

    fn routes(&self, directories: bool) -> Router {
        if directories {
            Router::new()
                .nest_service("/assets", ServeDir::new(self.0.join("assets")))
                .nest_service("/wasm", ServeDir::new(self.0.join("wasm")))
        } else {
            FILES.iter().fold(Router::new(), |router, (path, _, _)| {
                router.nest_service(
                    path,
                    ServeFile::new(self.0.join(path.trim_start_matches('/'))),
                )
            })
        }
    }
}
const PRIVATE: &str = "private asset fixture";

const FILES: &[(&str, &str, &[u8])] = &[
    (
        "/wasm/kanto-web.js",
        "javascript",
        b"export default function init() {}",
    ),
    (
        "/wasm/kanto-web_bg.wasm",
        "application/wasm",
        b"\0asm\x01\0\0\0",
    ),
    (
        "/assets/appearance-dxh-fixture.js",
        "javascript",
        b"/* static fixture, not HTML */",
    ),
    ("/assets/style.css", "text/css", b"body { color: white; }"),
];

#[tokio::test]
async fn static_services_do_not_enter_auth_or_ssr_fallback() {
    let fixture = Assets::new();
    for directories in [true, false] {
        let (_root, store, app) = app_with_assets(fixture.routes(directories)).await;
        let session = store
            .identity()
            .issue_session("owner", crate::auth::http::now().unwrap())
            .await
            .unwrap();
        for token in [None, Some(session.token.as_str())] {
            for &(path, mime, bytes) in FILES {
                for method in ["GET", "HEAD"] {
                    let response = app
                        .clone()
                        .oneshot(request(path, method, token, ""))
                        .await
                        .unwrap();
                    assert_eq!(
                        response.status(),
                        StatusCode::OK,
                        "{path}; directories={directories}"
                    );
                    assert!(response.headers()["content-type"]
                        .to_str()
                        .unwrap()
                        .contains(mime));
                    assert_eq!(response.headers()["x-content-type-options"], "nosniff");
                    let body = to_bytes(response.into_body(), 4096).await.unwrap();
                    assert_eq!(body.as_ref(), if method == "GET" { bytes } else { b"" });
                }
            }
            for path in [
                "/assets/missing.js",
                "/wasm/missing.wasm",
                "/assets/%2e%2e/private",
                "/wasm/%2e%2e/private",
            ] {
                let response = app
                    .clone()
                    .oneshot(request(path, "GET", token, ""))
                    .await
                    .unwrap();
                assert_eq!(response.status(), StatusCode::NOT_FOUND, "{path}");
                assert!(!response.headers().contains_key("location"));
                let body = to_bytes(response.into_body(), 4096).await.unwrap();
                let body = String::from_utf8_lossy(&body);
                assert!(!body.contains("private SSR"));
                assert!(!body.contains(PRIVATE));
            }
        }
        store
            .identity()
            .revoke_session(&session.token)
            .await
            .unwrap();
        assert_eq!(
            app.clone()
                .oneshot(request(
                    "/wasm/kanto-web.js",
                    "GET",
                    Some(&session.token),
                    ""
                ))
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );
        assert!(app
            .clone()
            .oneshot(request("/", "GET", Some(&session.token), ""))
            .await
            .unwrap()
            .status()
            .is_redirection());
        for (header, value, expected) in [
            ("host", "attacker.test", StatusCode::MISDIRECTED_REQUEST),
            ("origin", "https://attacker.test", StatusCode::FORBIDDEN),
            ("sec-fetch-site", "cross-site", StatusCode::FORBIDDEN),
        ] {
            let mut req = request("/wasm/kanto-web.js", "GET", None, "");
            req.headers_mut().insert(header, value.parse().unwrap());
            assert_eq!(app.clone().oneshot(req).await.unwrap().status(), expected);
        }
        assert_eq!(
            app.clone()
                .oneshot(request("/wasm/kanto-web.js", "POST", None, ""))
                .await
                .unwrap()
                .status(),
            StatusCode::METHOD_NOT_ALLOWED
        );
    }
}
