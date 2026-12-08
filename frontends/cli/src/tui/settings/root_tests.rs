//! Mounted feature fixtures: synthetic public descriptors and disposable loopback.
//! No provider, installed daemon, database, production clipboard or host PTY.
use crate::tui::*;
use kanto_client::connection::ResourceContext;
use kanto_contracts::providers::ThinkingVariant;
use std::{
    io::{Read, Write},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
};

fn session() -> Session {
    Session::new(
        HttpConnection::new("http://127.0.0.1:1", "disposable-fixture")
            .unwrap()
            .into(),
        ResourceContext {
            runtime_id: "1234567890abcdef1234567890abcdef".into(),
            principal_id: "principal".into(),
            project_directory_id: Some("project".into()),
        },
    )
}

fn app() -> TuiApp {
    TuiApp::new(TuiState {
        connection: session(),
        runtime: None,
        no_color: false,
        access: None,
        codemode: kanto_contracts::configuration::Codemode::Only,
    })
}
pub(in crate::tui) struct Loopback {
    pub(in crate::tui) origin: String,
    pub(in crate::tui) requests: Arc<Mutex<Vec<(String, serde_json::Value)>>>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl Drop for Loopback {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let result = thread.join();
            // Report fixture failures, but do not panic again while unwinding.
            if !std::thread::panicking() {
                result.unwrap();
            }
        }
    }
}
impl Loopback {
    pub(in crate::tui) fn new(
        script: impl Fn(&str, &serde_json::Value) -> (u16, Vec<u8>) + Send + 'static,
    ) -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let recorded = requests.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let thread = std::thread::spawn(move || {
            while !stopped.load(Ordering::SeqCst) {
                let (mut stream, _) = match listener.accept() {
                    Ok(value) => value,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(std::time::Duration::from_millis(2));
                        continue;
                    }
                    Err(error) => panic!("{error}"),
                };
                stream
                    .set_read_timeout(Some(std::time::Duration::from_secs(3)))
                    .unwrap();
                let mut bytes = Vec::new();
                let mut chunk = [0; 4096];
                let end = loop {
                    let count = stream.read(&mut chunk).unwrap();
                    if count == 0 && bytes.is_empty() {
                        break None; // A pooled connection can close without sending a request.
                    }
                    assert!(count > 0);
                    bytes.extend_from_slice(&chunk[..count]);
                    if let Some(index) = bytes.windows(4).position(|part| part == b"\r\n\r\n") {
                        break Some(index + 4);
                    }
                };
                let Some(end) = end else { continue };
                let headers = String::from_utf8_lossy(&bytes[..end]);
                let route = headers
                    .lines()
                    .next()
                    .unwrap()
                    .split_whitespace()
                    .nth(1)
                    .unwrap()
                    .to_owned();
                let length: usize = headers
                    .lines()
                    .find_map(|line| {
                        line.split_once(':')
                            .filter(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                            .map(|(_, value)| value.trim().parse().unwrap())
                    })
                    .unwrap();
                while bytes.len() < end + length {
                    let count = stream.read(&mut chunk).unwrap();
                    assert!(count > 0);
                    bytes.extend_from_slice(&chunk[..count]);
                }
                let request: serde_json::Value =
                    serde_json::from_slice(&bytes[end..end + length]).unwrap();
                recorded
                    .lock()
                    .unwrap()
                    .push((route.clone(), request.clone()));
                let (status, body) = script(&route, &request);
                if status == 0 {
                    continue;
                } // write accepted by fixture, response deliberately lost
                let content_type = if route == kanto_contracts::daemon::observation::RUN_EVENTS {
                    "application/stream+json"
                } else {
                    "application/json"
                };
                let headers = format!("HTTP/1.1 {status} fixture\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                // A replaced inspection may drop its response stream after
                // the fixture recorded the request. Other socket errors still fail.
                if let Err(error) = stream
                    .write_all(headers.as_bytes())
                    .and_then(|()| stream.write_all(&body))
                {
                    assert!(
                        matches!(
                            error.kind(),
                            std::io::ErrorKind::BrokenPipe | std::io::ErrorKind::ConnectionReset
                        ),
                        "{error}"
                    );
                }
            }
        });
        Self {
            origin,
            requests,
            stop,
            thread: Some(thread),
        }
    }
    pub(in crate::tui) fn app(&self, runtime: &tokio::runtime::Runtime) -> TuiApp {
        TuiApp::new(TuiState {
            connection: Session::new(
                HttpConnection::new(&self.origin, "fixture-only")
                    .unwrap()
                    .into(),
                ResourceContext {
                    runtime_id: "1234567890abcdef1234567890abcdef".into(),
                    principal_id: "principal".into(),
                    project_directory_id: Some("project".into()),
                },
            ),
            runtime: Some(runtime.handle().clone()),
            no_color: false,
            access: None,
            codemode: kanto_contracts::configuration::Codemode::Only,
        })
    }
}
#[track_caller]
pub(in crate::tui) fn pump(app: &mut TuiApp, done: impl Fn(&TuiApp) -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
    while !done(app) {
        app.drain_runtime_events().unwrap();
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}
#[test]
fn model_and_account_changes_clear_dependent_choices() {
    let mut app = app();
    app.selected_mut().context.thinking = Some(ThinkingVariant::XHigh);
    let pin = ModelPin {
        provider_id: "provider".into(),
        model_id: "model".into(),
        account_id: "account".into(),
        catalog_revision: 1,
        protocol: kanto_contracts::providers::catalog::ModelProtocol::OpenAiCompatible,
    };
    app.selected_mut().select_model(
        pin.provider_id.clone(),
        pin.model_id.clone(),
        Some(pin.clone()),
    );
    assert_eq!(
        app.selected().context.thinking,
        Some(ThinkingVariant::Default)
    );
    app.handle_command("/model other-provider/other-model")
        .unwrap();
    assert_eq!(
        app.selected().context.provider.as_deref(),
        Some("other-provider")
    );
    assert_eq!(app.selected().context.model.as_deref(), Some("other-model"));
    assert_eq!(app.selected().context.account, None);
    assert_eq!(
        app.selected().context.thinking,
        Some(ThinkingVariant::Default)
    );
    assert!(app.picker_context(false).model.is_none());
    app.selected_mut()
        .select_model(pin.provider_id.clone(), pin.model_id.clone(), Some(pin));
    app.handle_command("/account replacement").unwrap();
    assert_eq!(
        app.selected().context.account.as_deref(),
        Some("replacement")
    );
    assert!(app.picker_context(false).model.is_none());
}
