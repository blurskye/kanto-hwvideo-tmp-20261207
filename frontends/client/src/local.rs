//! Local daemon attach/start and protected native HTTP. No backend/store dependency.
//! The private socket (a Unix socket, or a named pipe on Windows) is a second
//! ingress to the SAME router, not a local-admin bypass.
use kanto_platform::installation as files;
#[cfg(all(test, unix, feature = "local-client"))]
mod tests;

use crate::http::valid_session_token;
use anyhow::{ensure, Context, Result};
pub(crate) use files::Directory;
use kanto_contracts::daemon::{
    DaemonPrincipal, DaemonReady, API_VERSION, DEFAULT_PORT, SHUTDOWN_WRITER_TIMEOUT,
};
use serde::{Deserialize, Serialize};
use std::{
    fs::TryLockError,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};

pub use kanto_platform::paths::default_data_dir;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(3);
const SHUTDOWN_PATH: &str = "/api/daemon/shutdown";

/// Installed companion lookup, never PATH/CWD or a development build scan.
pub fn daemon_executable() -> Result<std::path::PathBuf> {
    let path = if let Some(path) = std::env::var_os("KANTO_DAEMON_EXE") {
        std::path::PathBuf::from(path)
    } else {
        std::env::current_exe()?
            .parent()
            .context("Executable has no installation directory.")?
            .join(format!("kanto-daemon{}", std::env::consts::EXE_SUFFIX))
    };
    ensure!(
        path.is_absolute() && path.is_file(),
        "Install kanto-daemon beside this frontend, or set KANTO_DAEMON_EXE to an absolute production executable path."
    );
    Ok(path)
}

/// A daemon that could not start. Displayed, it is the reason on one line, then
/// the full path of the log to read.
#[derive(Debug)]
pub struct DaemonStartFailure {
    reason: String,
    log: PathBuf,
}

impl DaemonStartFailure {
    fn new(reason: String, log: PathBuf) -> Self {
        Self { reason, log }
    }
}

impl std::fmt::Display for DaemonStartFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Kanto daemon failed to start: {}\n{}",
            self.reason,
            self.log.display()
        )
    }
}

impl std::error::Error for DaemonStartFailure {}

fn daemon_locked(file: &std::fs::File) -> Result<bool> {
    match file.try_lock() {
        Ok(()) => {
            file.unlock()?;
            Ok(false)
        }
        Err(TryLockError::WouldBlock) => Ok(true),
        Err(error) => Err(error.into()),
    }
}

/// The last line written to the log since `offset` that has a letter or a digit,
/// so the block-character banner never counts as a reason.
fn last_useful_line(log: &std::fs::File, offset: u64) -> Option<String> {
    const TAIL: u64 = 64 * 1024;
    let length = log.metadata().ok()?.len();
    let start = offset.max(length.saturating_sub(TAIL));
    let mut bytes = vec![0; length.checked_sub(start)? as usize];
    // Read at an explicit offset so diagnostics don't move the child's write cursor.
    read_exact_at(log, &mut bytes, start).ok()?;
    String::from_utf8_lossy(&bytes)
        .lines()
        .map(str::trim)
        .rev()
        .find(|line| line.bytes().any(|byte| byte.is_ascii_alphanumeric()))
        .map(|line| line.chars().take(300).collect())
}

#[cfg(unix)]
fn read_exact_at(file: &std::fs::File, bytes: &mut [u8], offset: u64) -> std::io::Result<()> {
    std::os::unix::fs::FileExt::read_exact_at(file, bytes, offset)
}

/// Windows offset reads move the handle's cursor. Put it back at the end, in
/// case this handle is the one the child shares.
#[cfg(windows)]
fn read_exact_at(
    file: &std::fs::File,
    mut bytes: &mut [u8],
    mut offset: u64,
) -> std::io::Result<()> {
    use std::{io::Seek, os::windows::fs::FileExt};
    let mut file_cursor = file;
    let result = loop {
        if bytes.is_empty() {
            break Ok(());
        }
        match file.seek_read(bytes, offset) {
            Ok(0) => break Err(std::io::ErrorKind::UnexpectedEof.into()),
            Ok(read) => {
                bytes = &mut std::mem::take(&mut bytes)[read..];
                offset += read as u64;
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) => break Err(error),
        }
    };
    file_cursor.seek(std::io::SeekFrom::End(0))?;
    result
}

pub async fn ensure_default_running() -> Result<LocalDaemon> {
    let installation = LocalInstallation::default_installation()?;
    if let Ok(daemon) = installation.connect().await {
        return Ok(daemon);
    }
    let executable = daemon_executable()
        .map_err(|error| DaemonStartFailure::new(format!("{error:#}"), installation.log_path()))?;
    installation.ensure_running(&executable).await
}
#[derive(Clone)]
pub struct LocalInstallation {
    directory: Arc<Directory>,
    port: u16,
}
#[derive(Clone)]
pub struct LocalDaemon {
    pub ready: DaemonReady,
    directory: Arc<Directory>,
    client: reqwest::Client,
}
// Deliberately no Debug: even native diagnostic formatting cannot expose tokens.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedSession {
    installation_id: String,
    user_id: String,
    token: String,
}
fn decode_saved_session(bytes: &[u8], installation_id: &str) -> Option<SavedSession> {
    let saved: SavedSession = serde_json::from_slice(bytes).ok()?;
    (saved.installation_id == installation_id
        && !saved.user_id.is_empty()
        && valid_session_token(&saved.token))
    .then_some(saved)
}

impl LocalInstallation {
    pub fn open(path: &Path, port: u16) -> Result<Self> {
        ensure!(
            port != 0,
            "Managed daemon port must be explicit and nonzero."
        );
        files::check_socket_path(path)?;
        let directory = Arc::new(Directory::open(path)?);
        Ok(Self { directory, port })
    }
    pub fn default_installation() -> Result<Self> {
        let port = match std::env::var("KANTO_DAEMON_PORT") {
            Ok(value) => value
                .parse::<u16>()
                .context("KANTO_DAEMON_PORT must be a nonzero port number.")?,
            Err(std::env::VarError::NotPresent) => DEFAULT_PORT,
            Err(error) => return Err(error.into()),
        };
        ensure!(port != 0, "KANTO_DAEMON_PORT must be nonzero.");
        Self::open(&default_data_dir()?, port)
    }
    pub fn origin(&self) -> String {
        url::Url::parse(&format!("http://localhost:{}", self.port))
            .expect("fixed localhost URL and numeric port")
            .origin()
            .ascii_serialization()
    }
    fn private_client(&self) -> Result<reqwest::Client> {
        #[cfg(unix)]
        let builder = {
            self.directory.check_socket()?;
            reqwest::Client::builder().unix_socket(self.directory.socket_path())
        };
        #[cfg(windows)]
        let builder = reqwest::Client::builder().windows_named_pipe(self.directory.pipe_name()?);
        Ok(builder
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            // No read timeout: a quiet run must not look offline (see `Deadline`).
            .connect_timeout(Duration::from_secs(1))
            .build()?)
    }
    /// Request a first-owner pairing ticket without signing in or creating an owner.
    pub async fn bootstrap_ticket(&self) -> Result<String> {
        local_json(
            &self.private_client()?,
            &self.origin(),
            "/api/daemon/bootstrap-ticket",
            serde_json::json!({}),
            None,
        )
        .await
    }
    async fn attach(&self) -> Result<LocalDaemon> {
        let client = self.private_client()?;
        let ready: DaemonReady = local_json(
            &client,
            &self.origin(),
            "/api/daemon/ready",
            serde_json::json!({}),
            None,
        )
        .await?;
        let id = self
            .directory
            .read("installation-id")?
            .context("Installation identity is missing.")?;
        ensure!(
            ready.api_version == API_VERSION
                && ready.origin == self.origin()
                && ready.installation_id.as_bytes() == id,
            "Daemon identity, port or API version does not match this installation."
        );
        let mut daemon = LocalDaemon {
            ready,
            directory: self.directory.clone(),
            client,
        };
        if daemon.ready.setup_required {
            // First run on this computer: its owner is this OS user, created here
            // without a password, so no frontend shows a setup or sign-in screen.
            daemon.local_sign_in().await?;
            daemon.ready.setup_required = false;
        }
        Ok(daemon)
    }
    pub async fn connect(&self) -> Result<LocalDaemon> {
        self.attach().await
    }
    /// Starts this computer's daemon if it is not running. A failed start is a
    /// `DaemonStartFailure`: one reason line, then the log to read.
    pub async fn ensure_running(&self, executable: &Path) -> Result<LocalDaemon> {
        self.start_daemon(executable).await.map_err(|error| {
            match error.downcast::<DaemonStartFailure>() {
                Ok(failure) => failure.into(),
                Err(error) => DaemonStartFailure::new(format!("{error:#}"), self.log_path()).into(),
            }
        })
    }
    fn log_path(&self) -> PathBuf {
        self.directory.path.join("daemon.log")
    }
    /// The failure names the last useful line this start wrote to the log, or
    /// the fallback reason when the child wrote nothing useful.
    fn startup_failure(&self, log: &std::fs::File, offset: u64, fallback: String) -> anyhow::Error {
        // A handle of its own, so reading never moves the child's write position.
        #[cfg(windows)]
        let reopened = self.directory.file("daemon.log", false).ok();
        #[cfg(windows)]
        let log = reopened.as_ref().unwrap_or(log);
        let reason = last_useful_line(log, offset).unwrap_or(fallback);
        DaemonStartFailure::new(reason, self.log_path()).into()
    }

    async fn wait_for_locked_daemon(
        &self,
        authority: &std::fs::File,
        deadline: Instant,
    ) -> Result<Option<LocalDaemon>> {
        loop {
            if let Ok(Ok(daemon)) =
                tokio::time::timeout_at(tokio::time::Instant::from_std(deadline), self.attach())
                    .await
            {
                return Ok(Some(daemon));
            }
            if !daemon_locked(authority)? {
                return Ok(None);
            }
            ensure!(
                Instant::now() < deadline,
                "The locked daemon did not become compatible/ready; inspect daemon.log."
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
    async fn start_daemon(&self, executable: &Path) -> Result<LocalDaemon> {
        ensure!(
            executable.is_absolute() && executable.is_file(),
            "An absolute installed daemon executable is required."
        );
        let deadline = Instant::now() + Duration::from_secs(30);
        let starter = self.directory.file("startup.lock", true)?;
        loop {
            match starter.try_lock() {
                Ok(()) => break,
                Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
                    tokio::time::sleep(Duration::from_millis(50)).await
                }
                Err(e) => return Err(anyhow::anyhow!("Could not acquire the startup lock: {e}")),
            }
        }
        let authority = self.directory.file("daemon.lock", true)?;
        if daemon_locked(&authority)? {
            // Do not spawn a competing worker just because readiness is slow.
            if let Some(daemon) = self.wait_for_locked_daemon(&authority, deadline).await? {
                return Ok(daemon);
            }
            ensure!(
                Instant::now() < deadline,
                "The locked daemon did not become compatible/ready; inspect daemon.log."
            );
        }
        // Never send a credential or readiness request to a foreign TCP listener.
        // Check before spawn; the child performs the authoritative bind.
        if let Err(error) = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, self.port))
        {
            if daemon_locked(&authority)? {
                if let Some(daemon) = self.wait_for_locked_daemon(&authority, deadline).await? {
                    return Ok(daemon);
                }
            }
            return Err(error).context(
                "Port is occupied. No process was stopped and no alternate port was selected.",
            );
        }
        self.spawn_daemon(executable, deadline, &authority).await
    }

    async fn spawn_daemon(
        &self,
        executable: &Path,
        deadline: Instant,
        authority: &std::fs::File,
    ) -> Result<LocalDaemon> {
        let log = self.directory.log()?;
        let offset = log.metadata()?.len();
        let mut command = Command::new(executable);
        command
            .arg("--managed-daemon")
            .env("KANTO_DATA_DIR", &self.directory.path)
            .env("KANTO_DAEMON_PORT", self.port.to_string())
            .current_dir(&self.directory.path)
            .stdin(Stdio::null())
            .stdout(log.try_clone()?)
            .stderr(log.try_clone()?);
        // Session independence without an unsafe pre_exec callback or shell daemonization.
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        // Its own process group, so the caller's Ctrl+C does not stop it, and no console window.
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
        }
        let mut child = command
            .spawn()
            .context("Could not spawn the installed daemon.")?;
        loop {
            if let Some(status) = child.try_wait()? {
                // Another starter's child can win the daemon lock after its caller was
                // cancelled. Prefer attaching to that daemon over reporting our child's exit.
                if daemon_locked(authority)? {
                    if let Some(daemon) = self.wait_for_locked_daemon(authority, deadline).await? {
                        return Ok(daemon);
                    }
                }
                return Err(self.startup_failure(
                    &log,
                    offset,
                    format!("Daemon exited during startup ({status})."),
                ));
            }
            if let Ok(Ok(daemon)) =
                tokio::time::timeout_at(tokio::time::Instant::from_std(deadline), self.attach())
                    .await
            {
                // Reap this child eventually; dropping a caller never kills the daemon.
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
                return Ok(daemon);
            }
            if Instant::now() >= deadline {
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
                return Err(self.startup_failure(
                    &log,
                    offset,
                    "Daemon readiness timed out; no work was submitted.".into(),
                ));
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
}
async fn local_json<T: serde::de::DeserializeOwned>(
    client: &reqwest::Client,
    origin: &str,
    path: &'static str,
    body: serde_json::Value,
    token: Option<&str>,
) -> Result<T> {
    let shutdown = path == SHUTDOWN_PATH;
    let timeout = if shutdown {
        // Leave time outside the writer wait for authentication and the busy response.
        SHUTDOWN_WRITER_TIMEOUT + REQUEST_TIMEOUT
    } else {
        REQUEST_TIMEOUT
    };
    let mut request = client
        .post(format!("{origin}{path}"))
        .timeout(timeout)
        .header("origin", origin)
        .json(&body);
    if let Some(token) = token {
        let mut value = reqwest::header::HeaderValue::from_str(&format!("Bearer {token}"))?;
        value.set_sensitive(true);
        request = request.header("authorization", value);
    }
    let mut response = request
        .send()
        .await
        .context("Protected daemon request failed.")?;
    if shutdown && response.status() == reqwest::StatusCode::SERVICE_UNAVAILABLE {
        anyhow::bail!("Daemon is busy. Try shutting it down again.");
    }
    ensure!(
        response.status().is_success(),
        "Daemon rejected the request (HTTP {}).",
        response.status().as_u16()
    );
    ensure!(
        response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.split(';').next() == Some("application/json")),
        "Daemon response type is invalid."
    );
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        ensure!(
            bytes.len() + chunk.len() <= files::MAX_FILE,
            "Daemon response exceeds its bound."
        );
        bytes.extend(chunk);
    }
    Ok(serde_json::from_slice(&bytes)?)
}
/// The daemon definitively refused an identity request; correcting it is safe.
#[derive(Debug)]
pub struct AuthenticationRejected(pub u16);
impl std::fmt::Display for AuthenticationRejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Sign-in rejected (HTTP {}). Check your credentials or setup code.",
            self.0
        )
    }
}
impl std::error::Error for AuthenticationRejected {}

fn require_identity_success(status: reqwest::StatusCode) -> Result<()> {
    if status.is_client_error() && status != reqwest::StatusCode::REQUEST_TIMEOUT {
        return Err(AuthenticationRejected(status.as_u16()).into());
    }
    ensure!(
        status.is_success(),
        "Couldn't confirm sign-in (HTTP {}).",
        status.as_u16()
    );
    Ok(())
}

impl LocalDaemon {
    /// The runtime this daemon is. Language scopes name it, so each editor can say which runtime
    /// its documents belong to.
    pub fn runtime_id(&self) -> &str {
        &self.ready.installation_id
    }
    /// This computer's owner session: the saved one while the daemon still accepts
    /// it, otherwise a new one minted over the private socket. No password is needed.
    pub async fn connection(&self) -> Result<(DaemonPrincipal, crate::http::HttpConnection)> {
        match self.saved_connection().await? {
            Some(connection) => Ok(connection),
            None => self.local_sign_in().await,
        }
    }
    /// Unusable or rejected saved sessions return `None`, so the caller signs in again.
    pub async fn saved_connection(
        &self,
    ) -> Result<Option<(DaemonPrincipal, crate::http::HttpConnection)>> {
        let Some(saved) = self.saved_session()? else {
            return Ok(None);
        };
        let status: kanto_contracts::identity::AuthStatus = local_json(
            &self.client,
            &self.ready.origin,
            "/api/auth/status",
            serde_json::json!({}),
            Some(&saved.token),
        )
        .await?;
        let Some(binding) = status.binding else {
            return Ok(None);
        };
        ensure!(
            binding.runtime_id == self.ready.installation_id,
            "Daemon identity, port or API version does not match this installation."
        );
        if !binding.is_valid() || binding.principal_id != saved.user_id {
            return Ok(None);
        }
        let principal = DaemonPrincipal {
            user_id: binding.principal_id.clone(),
        };
        let connection = crate::http::HttpConnection::with_local_client(
            &self.ready.origin,
            &saved.token,
            self.client.clone(),
            binding,
        )?;
        Ok(Some((principal, connection)))
    }
    fn saved_session(&self) -> Result<Option<SavedSession>> {
        match self.directory.read("native-session.json") {
            Ok(Some(bytes)) => Ok(decode_saved_session(&bytes, self.runtime_id())),
            Ok(None) => Ok(None),
            Err(error) if error.is::<files::FileTooLarge>() => Ok(None),
            Err(error) => Err(error),
        }
    }
    /// Mints this computer's owner session over the private socket and saves it.
    async fn local_sign_in(&self) -> Result<(DaemonPrincipal, crate::http::HttpConnection)> {
        let response = self
            .client
            .post(format!("{}/api/daemon/local-session", self.ready.origin))
            .timeout(Duration::from_secs(15))
            .header("origin", &self.ready.origin)
            .json(&serde_json::json!({}))
            .send()
            .await
            .context("Local sign-in request failed.")?;
        ensure!(
            response.status().is_success(),
            "Local sign-in failed (HTTP {}). Inspect daemon.log.",
            response.status().as_u16()
        );
        self.save_session(response).await
    }
    /// A one-time browser sign-in link for this computer's owner, minted over the
    /// private socket. The browser exchanges it once for an ordinary session cookie.
    pub async fn web_link(&self) -> Result<String> {
        let (_principal, _connection) = self.connection().await?;
        let saved = self.saved_session()?.context("Sign-in state is missing.")?;
        let link: kanto_contracts::daemon::WebSignIn = local_json(
            &self.client,
            &self.ready.origin,
            "/api/daemon/web-link",
            serde_json::json!({}),
            Some(&saved.token),
        )
        .await?;
        Ok(link.url)
    }
    pub async fn login(&self, username: &str, password: &str) -> Result<DaemonPrincipal> {
        self.authenticate(username, password)
            .await
            .map(|(principal, _)| principal)
    }
    pub async fn authenticate(
        &self,
        username: &str,
        password: &str,
    ) -> Result<(DaemonPrincipal, crate::http::HttpConnection)> {
        // Same login service and password/rate-limit policy as the browser. No
        // local automatic admin grant and no credential sent over loopback TCP.
        let response = self
            .client
            .post(format!("{}/api/auth/login", self.ready.origin))
            .header("x-kanto-runtime", &self.ready.installation_id)
            .timeout(Duration::from_secs(15))
            .header("origin", &self.ready.origin)
            .json(&serde_json::json!({"username":username,"password":password}))
            .send()
            .await?;
        require_identity_success(response.status())?;
        self.save_session(response).await
    }
    /// Owner creation invokes the ordinary single-use proof service. The returned
    /// cookie becomes a protected native session, never graphical view state.
    pub async fn initialize(
        &self,
        request: kanto_contracts::identity::InitializeRuntimeRequest,
    ) -> Result<(DaemonPrincipal, crate::http::HttpConnection)> {
        let response = self
            .client
            .post(format!("{}/api/provider/setup/complete", self.ready.origin))
            .header("x-kanto-runtime", &self.ready.installation_id)
            .timeout(Duration::from_secs(15))
            .header("origin", &self.ready.origin)
            .json(&serde_json::json!({"request": request}))
            .send()
            .await?;
        require_identity_success(response.status())?;
        self.save_session(response).await
    }
    pub async fn setup_required(&self) -> Result<bool> {
        let status: kanto_contracts::identity::AuthStatus = local_json(
            &self.client,
            &self.ready.origin,
            "/api/auth/status",
            serde_json::json!({}),
            None,
        )
        .await?;
        Ok(status.setup_required)
    }
    async fn save_session(
        &self,
        mut response: reqwest::Response,
    ) -> Result<(DaemonPrincipal, crate::http::HttpConnection)> {
        let token = response
            .headers()
            .get("set-cookie")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split(';').next())
            .and_then(|v| v.strip_prefix("kanto_session="))
            .context("Login did not return a session.")?
            .to_owned();
        ensure!(valid_session_token(&token), "Login session is invalid.");
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            ensure!(
                chunk.len() <= files::MAX_FILE.saturating_sub(bytes.len()),
                "Login response exceeds its bound."
            );
            bytes.extend_from_slice(&chunk);
        }
        let binding: kanto_contracts::identity::SessionBinding = serde_json::from_slice(&bytes)?;
        ensure!(
            binding.is_valid() && binding.runtime_id == self.ready.installation_id,
            "Login authority does not match this installation."
        );
        let principal = DaemonPrincipal {
            user_id: binding.principal_id.clone(),
        };
        self.directory.write(
            "native-session.json",
            &serde_json::to_vec(&SavedSession {
                installation_id: self.ready.installation_id.clone(),
                user_id: principal.user_id.clone(),
                token: token.clone(),
            })?,
        )?;
        let connection = crate::http::HttpConnection::with_local_client(
            &self.ready.origin,
            &token,
            self.client.clone(),
            binding,
        )?;
        Ok((principal, connection))
    }
    pub async fn shutdown(&self) -> Result<()> {
        let (_principal, _connection) = self.connection().await?;
        let saved = self.saved_session()?.context("Sign-in state is missing.")?;
        local_json(
            &self.client,
            &self.ready.origin,
            SHUTDOWN_PATH,
            serde_json::json!({}),
            Some(&saved.token),
        )
        .await
    }
}
