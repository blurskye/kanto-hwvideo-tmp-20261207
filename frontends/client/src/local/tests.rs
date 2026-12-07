//! Protocol checks over a real private Unix socket; not a backend lifecycle fixture.
use super::*;
use dioxus::server::axum::{http::HeaderMap, routing::post, Json, Router};
use std::{
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
};

struct TestDirectory(PathBuf);
impl TestDirectory {
    fn new() -> Self {
        Self::in_dir(Path::new("/tmp"))
    }

    fn in_dir(parent: &Path) -> Self {
        let path = parent.join(format!("ka-{:032x}", rand::random::<u128>()));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .unwrap();
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}
impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn definitive_identity_rejections_allow_correction_but_transport_failures_are_uncertain() {
    for code in [400, 401, 403, 409, 422, 429] {
        let error =
            require_identity_success(reqwest::StatusCode::from_u16(code).unwrap()).unwrap_err();
        assert_eq!(
            error.downcast_ref::<AuthenticationRejected>().unwrap().0,
            code
        );
    }
    for code in [408, 500, 503] {
        let error =
            require_identity_success(reqwest::StatusCode::from_u16(code).unwrap()).unwrap_err();
        assert!(error.downcast_ref::<AuthenticationRejected>().is_none());
    }
    assert!(require_identity_success(reqwest::StatusCode::OK).is_ok());
}

#[test]
fn malformed_or_foreign_session_is_unusable() {
    let bytes = br#"{"installation_id":"here","user_id":"owner","token":"saved-token"}"#;
    assert!(decode_saved_session(b"{broken", "here").is_none());
    assert!(decode_saved_session(bytes, "elsewhere").is_none());
    assert!(decode_saved_session(bytes, "here").is_some());
}

#[test]
fn oversized_private_saved_session_is_unusable() {
    let path = std::env::temp_dir().join(format!(
        "kanto-local-session-{:032x}",
        rand::random::<u128>()
    ));
    let directory = Arc::new(Directory::open(&path).unwrap());
    let file = directory.file("native-session.json", true).unwrap();
    file.set_len((files::MAX_FILE + 1) as u64).unwrap();
    let daemon = LocalDaemon {
        ready: DaemonReady {
            api_version: API_VERSION,
            installation_id: "fixture-installation".into(),
            instance_id: "fixture-instance".into(),
            origin: format!("http://localhost:{DEFAULT_PORT}"),
            setup_required: false,
        },
        directory,
        client: reqwest::Client::new(),
    };
    let oversized = daemon.saved_session();
    file.set_permissions(std::fs::Permissions::from_mode(0o644))
        .unwrap();
    let not_private = daemon.saved_session();
    std::fs::remove_dir_all(path).unwrap();

    assert!(matches!(oversized, Ok(None)));
    assert!(not_private.is_err());
}

#[test]
fn configured_port_is_explicit_and_invalid_values_never_fall_back() {
    const CHILD: &str = "KANTO_LOCAL_PORT_EXPECTED";
    if let Ok(expected) = std::env::var(CHILD) {
        let installation = LocalInstallation::default_installation();
        if expected == "error" {
            assert!(installation.is_err());
            assert!(!default_data_dir().unwrap().exists());
        } else {
            assert_eq!(installation.unwrap().origin(), expected);
        }
        return;
    }
    let root = TestDirectory::new();
    for (index, (configured, expected)) in [
        (None, "http://localhost:8192"),
        (Some("18192"), "http://localhost:18192"),
        (Some("0"), "error"),
        (Some("65536"), "error"),
        (Some("invalid"), "error"),
        (Some(""), "error"),
    ]
    .into_iter()
    .enumerate()
    {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "local::tests::configured_port_is_explicit_and_invalid_values_never_fall_back",
                "--nocapture",
            ])
            .env(CHILD, expected)
            .env("KANTO_DATA_DIR", root.path().join(index.to_string()))
            .env_remove("KANTO_DAEMON_PORT");
        if let Some(port) = configured {
            command.env("KANTO_DAEMON_PORT", port);
        }
        let result = command.output().unwrap();
        assert!(
            result.status.success(),
            "configured port {configured:?}: {}{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
    }
}
#[tokio::test]
async fn incompatible_private_daemon_is_rejected_before_session_disclosure() {
    use axum::{extract::Request, http::header, response::IntoResponse};
    use kanto_contracts::identity::SessionBinding;

    for mismatch in [
        Some("old_version"),
        Some("future_version"),
        Some("installation"),
        Some("port"),
        Some("winner_exits"),
        None,
    ] {
        let winner_exits = mismatch == Some("winner_exits");
        let path = TestDirectory::new();
        let installation = LocalInstallation::open(path.path(), DEFAULT_PORT).unwrap();
        let directory = &installation.directory;
        let lock = directory.file("daemon.lock", true).unwrap();
        lock.try_lock().unwrap();
        let mut lock = Some(lock);
        let winner_lock = Arc::new(Mutex::new(if winner_exits { lock.take() } else { None }));
        let id = directory.identity().unwrap();
        directory
            .write(
                "native-session.json",
                &serde_json::to_vec(&SavedSession {
                    installation_id: id.clone(),
                    user_id: "fixture".into(),
                    token: "never-disclose-this-fixture-token".into(),
                })
                .unwrap(),
            )
            .unwrap();
        let socket = tokio::net::UnixListener::bind(directory.socket_path()).unwrap();
        std::fs::set_permissions(
            directory.socket_path(),
            std::fs::Permissions::from_mode(0o600),
        )
        .unwrap();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let readiness = calls.clone();
        let sign_in = calls.clone();
        let unexpected = calls.clone();
        let binding = SessionBinding {
            runtime_id: id.clone(),
            principal_id: "fixture".into(),
            session_id: "ab".repeat(32),
        };
        let ready = DaemonReady {
            api_version: match mismatch {
                Some("old_version") => 1,
                Some("future_version") => API_VERSION + 1,
                _ => API_VERSION,
            },
            installation_id: if mismatch == Some("installation") {
                "other-installation".into()
            } else {
                id
            },
            instance_id: "fixture-instance".into(),
            origin: if mismatch == Some("port") {
                format!("http://localhost:{}", DEFAULT_PORT + 1)
            } else {
                installation.origin()
            },
            setup_required: true,
        };
        let app = Router::new()
            .route(
                "/api/daemon/ready",
                post(move |headers: HeaderMap| {
                    readiness.lock().unwrap().push((
                        "/api/daemon/ready".to_owned(),
                        headers.contains_key(header::AUTHORIZATION),
                    ));
                    let ready = ready.clone();
                    let exited = winner_lock.lock().unwrap().take().is_some();
                    async move {
                        if exited {
                            axum::http::StatusCode::SERVICE_UNAVAILABLE.into_response()
                        } else {
                            Json(ready).into_response()
                        }
                    }
                }),
            )
            .route(
                "/api/daemon/local-session",
                post(move |headers: HeaderMap| {
                    sign_in.lock().unwrap().push((
                        "/api/daemon/local-session".to_owned(),
                        headers.contains_key(header::AUTHORIZATION),
                    ));
                    let binding = binding.clone();
                    async {
                        (
                            [(header::SET_COOKIE, "kanto_session=fixture-token")],
                            Json(binding),
                        )
                            .into_response()
                    }
                }),
            )
            .fallback(move |request: Request| {
                unexpected.lock().unwrap().push((
                    request.uri().path().to_owned(),
                    request.headers().contains_key(header::AUTHORIZATION),
                ));
                async { axum::http::StatusCode::NOT_FOUND }
            });
        let server = tokio::spawn(async move {
            axum::serve(socket, app).await.unwrap();
        });
        let mut expected = vec![("/api/daemon/ready".to_owned(), false)];
        if winner_exits {
            let authority = directory.file("daemon.lock", false).unwrap();
            assert!(daemon_locked(&authority).unwrap());
            let deadline = Instant::now() + Duration::from_secs(3);
            assert!(installation
                .wait_for_locked_daemon(&authority, deadline)
                .await
                .unwrap()
                .is_none());
        } else {
            let attached = installation.connect().await;
            if mismatch.is_none() {
                let daemon = attached.unwrap();
                assert!(!daemon.ready.setup_required);
                expected.push(("/api/daemon/local-session".to_owned(), false));

                let saved = path.path().join("native-session.json");
                std::fs::write(&saved, vec![0; files::MAX_FILE + 1]).unwrap();
                assert!(daemon.saved_connection().await.unwrap().is_none());

                std::fs::set_permissions(saved, std::fs::Permissions::from_mode(0o644)).unwrap();
                assert!(daemon.saved_connection().await.is_err());
            } else {
                assert!(attached.is_err(), "{mismatch:?}");
            }
        }
        assert_eq!(*calls.lock().unwrap(), expected, "{mismatch:?}");
        server.abort();
        let _ = server.await;
    }
}

#[tokio::test]
async fn access_protocol_exact_attach_and_post_attach_downgrade_fail_closed() {
    use crate::connection::{ClientError, RunSubmissionConnection};
    use crate::tasks::TaskConnection;
    use axum::response::IntoResponse;
    use kanto_contracts::{daemon::admission, runs::AgentChatIntent, tasks::SubmitTask};
    use serde_json::json;
    let path = TestDirectory::new();
    let installation = LocalInstallation::open(path.path(), DEFAULT_PORT).unwrap();
    let directory = &installation.directory;
    let id = directory.identity().unwrap();
    directory
        .write(
            "native-session.json",
            &serde_json::to_vec(&SavedSession {
                installation_id: id.clone(),
                user_id: "fixture".into(),
                token: "fixture-token".into(),
            })
            .unwrap(),
        )
        .unwrap();
    let socket = tokio::net::UnixListener::bind(directory.socket_path()).unwrap();
    std::fs::set_permissions(
        directory.socket_path(),
        std::fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    let old = Arc::new(AtomicBool::new(false));
    let ready_old = old.clone();
    let ready = DaemonReady {
        api_version: API_VERSION,
        installation_id: id.clone(),
        instance_id: "fixture-instance".into(),
        origin: installation.origin(),
        setup_required: false,
    };
    let calls = Arc::new(Mutex::new(Vec::<String>::new()));
    let legacy_runs = calls.clone();
    let legacy_tasks = calls.clone();
    let new_runs = calls.clone();
    let new_tasks = calls.clone();
    let run_old = old.clone();
    let task_old = old.clone();
    let router = Router::new()
        .route("/api/daemon/ready", post(move || {
            let mut ready = ready.clone();
            if ready_old.load(Ordering::SeqCst) { ready.api_version = 1; }
            async { Json(ready) }
        }))
        .route("/api/auth/status", post(move |headers: HeaderMap| {
            assert_eq!(headers["authorization"], "Bearer fixture-token");
            let id = id.clone();
            async move { Json(json!({"setup_required":false,"authenticated":true,"runtime_id":id,"principal_id":"fixture","username":"Fixture","binding":{"runtime_id":id,"principal_id":"fixture","session_id":"ab".repeat(32)}})) }
        }))
        .route("/api/agent/run/start", post(move || {
            legacy_runs.lock().unwrap().push("/api/agent/run/start".into());
            async { Json(json!({"run_id":"legacy-run","chat_id":7,"title":"Broader execution"})) }
        }))
        .route("/api/tasks/submit", post(move || {
            legacy_tasks.lock().unwrap().push("/api/tasks/submit".into());
            async { Json(json!({"task_id":1,"run_id":"legacy-task","chat_id":8})) }
        }))
        .route(admission::START_RUN, post(move || {
            new_runs.lock().unwrap().push(admission::START_RUN.into());
            let old = run_old.load(Ordering::SeqCst);
            async move {
                if old { axum::http::StatusCode::NOT_FOUND.into_response() }
                else { Json(json!({"run_id":"v2-run","chat_id":7,"title":"Captured"})).into_response() }
            }
        }))
        .route(admission::SUBMIT_TASK, post(move || {
            new_tasks.lock().unwrap().push(admission::SUBMIT_TASK.into());
            let old = task_old.load(Ordering::SeqCst);
            async move {
                if old { axum::http::StatusCode::NOT_FOUND.into_response() }
                else { Json(json!({"task_id":1,"run_id":"v2-task","chat_id":8})).into_response() }
            }
        }));
    let server = tokio::spawn(async move {
        axum::serve(socket, router).await.unwrap();
    });
    let daemon = installation.connect().await.unwrap();
    assert_eq!(daemon.ready.api_version, API_VERSION);
    let (_, connection) = daemon.connection().await.unwrap();
    let input: AgentChatIntent = serde_json::from_value(
        json!({"chat_id":7,"prompt":"inspect","access_scope":"read_only","mode":"build"}),
    )
    .unwrap();
    let task: SubmitTask = serde_json::from_value(json!({"operation_id":"captured-operation","request":input,"acceptance_criteria":["Exact captured evidence"],"limits":{"model_attempts":1,"tool_calls":0,"parallel_workers":0,"elapsed_seconds":60}})).unwrap();
    // Current version is accepted, but the captured connection does not assume
    // a readiness probe remains true when the daemon is later downgraded.
    old.store(true, Ordering::SeqCst);
    assert!(installation.connect().await.is_err());
    assert_eq!(
        connection.start_run(input).await,
        Err(ClientError::Incompatible)
    );
    assert_eq!(
        connection.submit_task(task).await,
        Err(ClientError::Incompatible)
    );
    assert_eq!(
        *calls.lock().unwrap(),
        vec![admission::START_RUN, admission::SUBMIT_TASK],
        "ZERO legacy executions, exactly one request for each admission"
    );
    server.abort();
    let _ = server.await;
}

#[tokio::test]
async fn failed_start_names_the_last_useful_log_line_and_the_log() {
    let path = TestDirectory::new();
    // The fixture child exits without binding a port; test post-spawn diagnostics.
    let installation = LocalInstallation::open(path.path(), 1).unwrap();
    let authority = installation.directory.file("daemon.lock", true).unwrap();
    // The short socket directory may be on a noexec mount; honor TMPDIR for the script.
    let executable_directory = TestDirectory::in_dir(&std::env::temp_dir().canonicalize().unwrap());
    let executable = executable_directory.path().join("refusing-daemon");
    std::fs::write(
        &executable,
        "#!/bin/sh\necho '      ▀▀▄ █▄█' >&2\necho 'Error: fixture refused to start' >&2\nexit 1\n",
    )
    .unwrap();
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
    let error = installation
        .spawn_daemon(
            &executable,
            Instant::now() + Duration::from_secs(5),
            &authority,
        )
        .await
        .err()
        .expect("a daemon that exits 1 must not count as started");
    let log = path.path().join("daemon.log");
    assert_eq!(
        error.to_string(),
        format!(
            "Kanto daemon failed to start: Error: fixture refused to start\n{}",
            log.display()
        )
    );
}
