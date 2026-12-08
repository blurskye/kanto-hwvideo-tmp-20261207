//! HTTP client and daemon lifecycle.

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::config::DaemonConfig;
use crate::errors::DaemonError;

#[derive(Debug)]
pub struct ClientError {
    pub status: u16,
    pub code: String,
    pub message: String,
    pub details: Option<Value>,
}

impl std::fmt::Display for ClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for ClientError {}

pub fn client_error(status: u16, message: impl Into<String>, code: &str) -> ClientError {
    ClientError {
        status,
        code: code.into(),
        message: message.into(),
        details: None,
    }
}

pub struct DaemonClient {
    pub config: DaemonConfig,
    pub base_url: String,
    http: reqwest::blocking::Client,
}

impl DaemonClient {
    pub fn new(config: DaemonConfig) -> Self {
        Self::with_timeout(config, Duration::from_secs(60))
    }

    pub(crate) fn with_timeout(config: DaemonConfig, timeout: Duration) -> Self {
        let base_url = format!("http://{}:{}", config.host, config.port);
        let http = reqwest::blocking::Client::builder()
            .timeout(timeout)
            .build()
            .unwrap_or_default();
        Self {
            config,
            base_url,
            http,
        }
    }

    pub fn health(&self) -> bool {
        match self.health_info() {
            Some(info) => self.compatible(&info),
            None => false,
        }
    }

    pub fn health_info(&self) -> Option<Value> {
        self.request("GET", "/health", None, false, Some(Duration::from_secs(2)))
            .ok()
    }

    fn build_matches(&self, info: &Value) -> bool {
        let expected = std::env::var("AGENTFOX_BUILD_ID").ok();
        match expected {
            None => true,
            Some(expected) => {
                info.get("build_id").and_then(|v| v.as_str()) == Some(expected.as_str())
            }
        }
    }

    fn backend_matches(&self, info: &Value) -> bool {
        let expected =
            std::env::var("AGENTFOX_BACKEND").unwrap_or_else(|_| "native-bidi-v2".into());
        let running = info
            .get("backend")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        running == expected
    }

    fn compatible(&self, info: &Value) -> bool {
        self.build_matches(info) && self.backend_matches(info)
    }

    pub fn ensure_running(&self) -> Result<(), ClientError> {
        #[cfg(test)]
        if self.config.build_id == "help-parser-test" {
            return Err(client_error(
                503,
                "help parser test transport",
                "daemon_unavailable",
            ));
        }
        let info = self.health_info();
        match info {
            Some(info) if self.compatible(&info) => return Ok(()),
            Some(info) => {
                self.stop_incompatible_daemon(&info)?;
                self.start_daemon()?;
            }
            None => self.start_daemon()?,
        }
        let deadline = Instant::now() + Duration::from_secs(15);
        while Instant::now() < deadline {
            if self.health() {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let log_hint = if self.config.log_file().is_file() {
            format!(" See {}", self.config.log_file().display())
        } else {
            String::new()
        };
        Err(client_error(
            503,
            format!("AgentFox daemon did not become healthy.{log_hint}"),
            "daemon_unavailable",
        ))
    }

    fn stop_incompatible_daemon(&self, info: &Value) -> Result<(), ClientError> {
        let expected =
            std::env::var("AGENTFOX_BUILD_ID").unwrap_or_else(|_| "current build".into());
        let running = info
            .get("build_id")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown build");
        let expected_backend =
            std::env::var("AGENTFOX_BACKEND").unwrap_or_else(|_| "native-bidi-v2".into());
        let running_backend = info
            .get("backend")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        let mismatch = if running_backend != expected_backend {
            format!(
                "AgentFox daemon backend mismatch ({running_backend:?} != {expected_backend:?})"
            )
        } else {
            format!("AgentFox daemon build mismatch ({running:?} != {expected:?})")
        };
        let pid = read_pid(&self.config);
        let Some(pid) = pid else {
            return Err(client_error(
                409,
                format!("{mismatch} but no daemon PID is available"),
                "daemon_build_mismatch",
            ));
        };
        let command =
            std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_else(|_| b"AgentFox".to_vec());
        let command_str = String::from_utf8_lossy(&command);
        let is_ours = command_str.contains("agentfox");
        if !is_ours {
            return Err(client_error(
                409,
                format!("Refusing to replace PID {pid}: it is not an AgentFox daemon"),
                "daemon_build_mismatch",
            ));
        }
        unsafe {
            libc::kill(pid as i32, libc::SIGTERM);
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            let alive = unsafe { libc::kill(pid as i32, 0) == 0 };
            if !alive {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        if unsafe { libc::kill(pid as i32, 0) == 0 } {
            unsafe {
                libc::kill(pid as i32, libc::SIGKILL);
            }
        }
        let _ = std::fs::remove_file(self.config.pid_file());
        Ok(())
    }

    pub fn start_daemon(&self) -> Result<(), ClientError> {
        crate::browser::prepare_private_directory(&self.config.state_dir)
            .map_err(|message| client_error(500, message, "daemon_start_failed"))?;
        let exe = std::env::current_exe().unwrap_or_else(|_| Path::new("agentfox").to_path_buf());
        let mut command = std::process::Command::new(exe);
        command
            .arg("daemon")
            .env_remove("AGENTFOX_PROXY_PASSWORD")
            .env_remove("AGENTFOX_PROXY_USERNAME")
            .stdin(std::process::Stdio::null())
            .env("AGENTFOX_HOST", &self.config.host)
            .env("AGENTFOX_PORT", self.config.port.to_string())
            .env("AGENTFOX_STATE_DIR", &self.config.state_dir)
            .env(
                "AGENTFOX_TIMEOUT",
                self.config.request_timeout_seconds.to_string(),
            )
            .env(
                "AGENTFOX_ALLOW_UNSAFE_NETWORK",
                if self.config.allow_unsafe_network {
                    "1"
                } else {
                    "0"
                },
            );
        if let Some(token) = &self.config.api_token {
            command.env("AGENTFOX_TOKEN", token);
        }
        if let Some(idle) = self.config.idle_timeout_seconds {
            command.env("AGENTFOX_IDLE_TIMEOUT", idle.to_string());
        }
        // Detach: new session, output to the log file.
        use std::os::unix::process::CommandExt;
        let log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.config.log_file())
            .map_err(|error| {
                client_error(
                    500,
                    format!("open AgentFox daemon log: {error}"),
                    "daemon_start_failed",
                )
            })?;
        let stdout = log.try_clone().map_err(|error| {
            client_error(
                500,
                format!("clone AgentFox daemon log: {error}"),
                "daemon_start_failed",
            )
        })?;
        command.stdout(std::process::Stdio::from(stdout));
        command.stderr(std::process::Stdio::from(log));
        command.process_group(0);
        command.spawn().map(|_| ()).map_err(|error| {
            client_error(
                500,
                format!("start AgentFox daemon: {error}"),
                "daemon_start_failed",
            )
        })
    }

    pub fn request(
        &self,
        method: &str,
        path: &str,
        payload: Option<&Value>,
        auth: bool,
        timeout: Option<Duration>,
    ) -> Result<Value, ClientError> {
        #[cfg(test)]
        if self.config.build_id == "capture-timeout-test" {
            let payload = payload.expect("capture timeout payload");
            assert_eq!(
                payload
                    .get("payload")
                    .and_then(|value| value.get("operation_timeout_seconds"))
                    .and_then(Value::as_f64),
                Some(crate::capabilities::MAX_OPERATION_TIMEOUT_SECONDS)
            );
            assert_eq!(
                timeout,
                Some(Duration::from_secs_f64(
                    crate::capabilities::MAX_OPERATION_TIMEOUT_SECONDS + 5.0
                ))
            );
            return Ok(json!({"success":true}));
        }
        let client = if let Some(timeout) = timeout {
            reqwest::blocking::Client::builder()
                .timeout(timeout)
                .build()
                .unwrap_or_else(|_| self.http.clone())
        } else {
            self.http.clone()
        };
        let url = format!("{}{}", self.base_url, path);
        let mut request = client.request(
            reqwest::Method::from_bytes(method.as_bytes()).unwrap_or(reqwest::Method::GET),
            &url,
        );
        request = request.header("Accept", "application/json");
        if let Some(payload) = payload {
            request = request
                .header("Content-Type", "application/json")
                .body(serde_json::to_string(payload).unwrap_or_else(|_| "{}".into()));
        }
        if auth {
            if let Some(token) = &self.config.api_token {
                request = request.header("Authorization", format!("Bearer {token}"));
            }
        }
        let response = request
            .send()
            .map_err(|e| client_error(503, e.to_string(), "daemon_unavailable"))?;
        let status = response.status().as_u16();
        let mut body = Vec::new();
        response
            .take((MAX_RESPONSE_BYTES + 1) as u64)
            .read_to_end(&mut body)
            .map_err(|error| {
                client_error(
                    502,
                    format!("read AgentFox daemon response: {error}"),
                    "http_error",
                )
            })?;
        if body.len() > MAX_RESPONSE_BYTES {
            return Err(response_too_large());
        }
        parse_response(status, &body)
    }

    pub fn execute(
        &self,
        session: &str,
        command: &str,
        payload: &Value,
    ) -> Result<Value, ClientError> {
        self.ensure_running()?;
        self.request(
            "POST",
            "/command",
            Some(&json!({"session": session, "command": command, "payload": payload})),
            true,
            None,
        )
    }

    pub fn execute_with_timeout(
        &self,
        session: &str,
        command: &str,
        payload: &Value,
        timeout_seconds: f64,
    ) -> Result<Value, ClientError> {
        #[cfg(not(test))]
        self.ensure_running()?;
        #[cfg(test)]
        if self.config.build_id != "capture-timeout-test" {
            self.ensure_running()?;
        }
        self.request(
            "POST",
            "/command",
            Some(&json!({"session": session, "command": command, "payload": payload})),
            true,
            Some(Duration::from_secs_f64(timeout_seconds + 5.0)),
        )
    }

    pub fn follow_events_ndjson(
        &self,
        session: &str,
        kinds: &[String],
        origins: &[String],
        after: Option<u64>,
    ) -> Result<(), ClientError> {
        self.ensure_running()?;
        let mut query = url::form_urlencoded::Serializer::new(String::new());
        query.append_pair("session", session);
        for kind in kinds {
            query.append_pair("kind", kind);
        }
        for origin in origins {
            query.append_pair("origin", origin);
        }
        let query = query.finish();
        let client = reqwest::blocking::Client::builder()
            .build()
            .map_err(|error| client_error(500, error.to_string(), "http_error"))?;
        let mut request = client
            .get(format!("{}/v1/events?{query}", self.base_url))
            .header("Accept", "text/event-stream");
        if let Some(token) = &self.config.api_token {
            request = request.header("Authorization", format!("Bearer {token}"));
        }
        if let Some(after) = after {
            request = request.header("Last-Event-ID", after.to_string());
        }
        let response = request
            .send()
            .map_err(|error| client_error(503, error.to_string(), "daemon_unavailable"))?;
        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            let body = response.text().unwrap_or_default();
            let payload: Value = serde_json::from_str(&body).unwrap_or_else(|_| json!({}));
            let error = payload.get("error").cloned().unwrap_or_else(|| json!({}));
            return Err(client_error(
                status,
                error
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("event stream request failed"),
                error
                    .get("code")
                    .and_then(Value::as_str)
                    .unwrap_or("http_error"),
            ));
        }
        let mut reader = BufReader::new(response);
        let stdout = std::io::stdout();
        let mut output = stdout.lock();
        let mut line = String::new();
        let mut data = String::new();
        loop {
            line.clear();
            let read = reader
                .read_line(&mut line)
                .map_err(|error| client_error(503, error.to_string(), "event_stream_error"))?;
            if read == 0 {
                return Ok(());
            }
            if line.len() > 256 * 1024 || data.len().saturating_add(line.len()) > 256 * 1024 {
                return Err(client_error(
                    502,
                    "event stream record exceeded 256 KiB",
                    "event_stream_error",
                ));
            }
            let line = line.trim_end_matches(['\r', '\n']);
            if line.is_empty() {
                if !data.is_empty() {
                    let value: Value = serde_json::from_str(&data).map_err(|error| {
                        client_error(
                            502,
                            format!("invalid event JSON: {error}"),
                            "event_stream_error",
                        )
                    })?;
                    match writeln!(
                        output,
                        "{}",
                        serde_json::to_string(&value).unwrap_or_else(|_| "{}".into())
                    ) {
                        Ok(()) => output.flush().map_err(|error| {
                            client_error(500, error.to_string(), "event_output_error")
                        })?,
                        Err(error) if error.kind() == std::io::ErrorKind::BrokenPipe => {
                            return Ok(())
                        }
                        Err(error) => {
                            return Err(client_error(500, error.to_string(), "event_output_error"))
                        }
                    }
                    data.clear();
                }
                continue;
            }
            if let Some(value) = line.strip_prefix("data:") {
                if !data.is_empty() {
                    data.push('\n');
                }
                data.push_str(value.strip_prefix(' ').unwrap_or(value));
            }
        }
    }

    pub fn close_session(&self, session: &str) -> Result<Value, ClientError> {
        self.execute(session, "session", &json!({"action":"close"}))
    }

    pub fn close_all(&self) -> Result<Value, ClientError> {
        self.ensure_running()?;
        self.request("DELETE", "/sessions", None, true, None)
    }
}

pub(crate) const MAX_RESPONSE_BYTES: usize = 32 * 1024 * 1024;

fn response_too_large() -> ClientError {
    client_error(
        502,
        "AgentFox daemon response exceeds 32 MiB; narrow the request",
        "response_too_large",
    )
}

fn parse_response(status: u16, body: &[u8]) -> Result<Value, ClientError> {
    if (200..300).contains(&status) {
        if body.is_empty() {
            return Ok(json!({}));
        }
        return serde_json::from_slice(body).map_err(|e| {
            client_error(
                502,
                format!("invalid AgentFox daemon JSON: {e}"),
                "http_error",
            )
        });
    }
    let payload: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    let error = &payload["error"];
    Err(ClientError {
        status,
        message: error["message"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| {
                if body.is_empty() {
                    "HTTP error".into()
                } else {
                    String::from_utf8_lossy(&body[..body.len().min(4096)]).into_owned()
                }
            }),
        code: error["code"].as_str().unwrap_or("http_error").into(),
        details: error.get("details").cloned(),
    })
}

/// Request futures can be dropped on MCP cancellation. HTTP/1 then closes the
/// in-flight exchange, dropping the daemon handler and its browser future.
pub(crate) struct AsyncDaemonClient {
    config: DaemonConfig,
    http: reqwest::Client,
    base_url: String,
}

impl AsyncDaemonClient {
    pub(crate) fn new(config: DaemonConfig) -> Result<Self, String> {
        let base_url = format!("http://{}:{}", config.host, config.port);
        let http = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(2))
            .build()
            .map_err(|error| format!("initialize AgentFox daemon client: {error}"))?;
        Ok(Self {
            config,
            http,
            base_url,
        })
    }

    pub(crate) async fn health_info(&self) -> Option<Value> {
        self.request(reqwest::Method::GET, "/health", None, 2.0, false)
            .await
            .ok()
    }

    pub(crate) async fn execute(
        &self,
        session: &str,
        command: &str,
        payload: &Value,
    ) -> Result<Value, ClientError> {
        let body = json!({"session":session,"command":command,"payload":payload});
        let timeout =
            crate::server::operation_timeout(Some(&body), self.config.request_timeout_seconds);
        self.request(
            reqwest::Method::POST,
            "/command",
            Some(&body),
            timeout + 5.0,
            true,
        )
        .await
    }

    pub(crate) async fn close_all(&self) -> Result<Value, ClientError> {
        self.request(
            reqwest::Method::DELETE,
            "/sessions",
            None,
            self.config.request_timeout_seconds + 5.0,
            true,
        )
        .await
    }

    async fn request(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<&Value>,
        timeout: f64,
        auth: bool,
    ) -> Result<Value, ClientError> {
        let mut request = self
            .http
            .request(method, format!("{}{path}", self.base_url))
            .timeout(Duration::from_secs_f64(
                timeout.min(crate::capabilities::MAX_OPERATION_TIMEOUT_SECONDS + 5.0),
            ))
            .header("Accept", "application/json");
        if auth {
            if let Some(token) = &self.config.api_token {
                request = request.bearer_auth(token);
            }
        }
        if let Some(body) = body {
            request = request
                .header("Content-Type", "application/json")
                .body(body.to_string());
        }
        let mut response = request
            .send()
            .await
            .map_err(|error| client_error(503, error.to_string(), "daemon_unavailable"))?;
        let status = response.status().as_u16();
        let mut body = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|error| client_error(502, error.to_string(), "http_error"))?
        {
            if body.len() + chunk.len() > MAX_RESPONSE_BYTES {
                return Err(response_too_large());
            }
            body.extend_from_slice(&chunk);
        }
        parse_response(status, &body)
    }
}

pub fn read_pid(config: &DaemonConfig) -> Option<i64> {
    std::fs::read_to_string(config.pid_file())
        .ok()
        .and_then(|text| text.trim().parse::<i64>().ok())
}

pub fn to_daemon_error(e: ClientError) -> DaemonError {
    let mut error = DaemonError::new(e.status, e.code.clone(), e.message.clone());
    error.details = e.details;
    error
}
