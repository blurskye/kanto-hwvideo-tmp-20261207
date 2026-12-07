//! Starting the engine for one browser session, and closing it again.
//!
//! A start that fails says why with a cause from a closed list the embedding
//! host matches on, a message in words, and a detail (the exit status and the
//! end of the engine's stderr, the lock holder, the link found). Each wait is
//! its step's budget or the time left before the caller's deadline, whichever
//! is shorter.

use super::engine::{self, EngineProcess, SpawnedEngine, StderrTail};
use super::profile::*;
use super::*;

use std::process::ExitStatus;
use std::time::Instant;

/// The engine's first answer. A cold start on slow hardware is the slow part.
pub(crate) const STATUS_BUDGET: Duration = Duration::from_secs(60);
pub(crate) const SESSION_NEW_BUDGET: Duration = Duration::from_secs(30);
/// Each call made before the browser counts as started.
pub(crate) const STARTUP_CALL_BUDGET: Duration = Duration::from_secs(15);
/// The longest a whole close takes; what is still running then is killed.
pub(crate) const CLOSE_BUDGET: Duration = Duration::from_secs(10);
const CLOSE_CALL: Duration = Duration::from_secs(3);
const CLOSE_WAIT: Duration = Duration::from_secs(6);
/// How long a broken BiDi pipe waits for the engine's exit to show.
const EXIT_GRACE: Duration = Duration::from_millis(500);
/// The longest detail a failure carries.
pub(crate) const DETAIL_LIMIT: usize = 2048;

/// Why a browser did not start (contract C1). The spelling never changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LaunchCause {
    EngineMissing,
    ProfilePathSymlink,
    ProfileMode,
    ProfileOwner,
    ProfileInUse,
    EngineSpawn,
    EngineExited,
    EngineProfileLocked,
    BidiTimeout,
    BidiError,
    EmbedReadyTimeout,
    AlreadyStarted,
    BadRequest,
    Other,
}

impl LaunchCause {
    pub(crate) const ALL: [Self; 14] = [
        Self::EngineMissing,
        Self::ProfilePathSymlink,
        Self::ProfileMode,
        Self::ProfileOwner,
        Self::ProfileInUse,
        Self::EngineSpawn,
        Self::EngineExited,
        Self::EngineProfileLocked,
        Self::BidiTimeout,
        Self::BidiError,
        Self::EmbedReadyTimeout,
        Self::AlreadyStarted,
        Self::BadRequest,
        Self::Other,
    ];

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::EngineMissing => "engine_missing",
            Self::ProfilePathSymlink => "profile_path_symlink",
            Self::ProfileMode => "profile_mode",
            Self::ProfileOwner => "profile_owner",
            Self::ProfileInUse => "profile_in_use",
            Self::EngineSpawn => "engine_spawn",
            Self::EngineExited => "engine_exited",
            Self::EngineProfileLocked => "engine_profile_locked",
            Self::BidiTimeout => "bidi_timeout",
            Self::BidiError => "bidi_error",
            Self::EmbedReadyTimeout => "embed_ready_timeout",
            Self::AlreadyStarted => "already_started",
            Self::BadRequest => "bad_request",
            Self::Other => "other",
        }
    }

    /// The cause with this contract name.
    pub(crate) fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|cause| cause.as_str() == name)
    }
}

/// A failed start: its cause, what happened in words, and the detail behind it
/// (empty when there is none).
#[derive(Debug)]
pub(crate) struct LaunchError {
    pub(crate) cause: LaunchCause,
    pub(crate) message: String,
    pub(crate) detail: String,
}

impl LaunchError {
    pub(crate) fn new(cause: LaunchCause, message: impl Into<String>) -> Self {
        Self {
            cause,
            message: message.into(),
            detail: String::new(),
        }
    }

    pub(crate) fn other(message: impl Into<String>) -> Self {
        Self::new(LaunchCause::Other, message)
    }

    pub(crate) fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = detail.into();
        self
    }
}

impl std::fmt::Display for LaunchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.detail.is_empty() {
            f.write_str(&self.message)
        } else {
            write!(f, "{}: {}", self.message, self.detail)
        }
    }
}

impl From<LaunchError> for String {
    fn from(error: LaunchError) -> Self {
        error.to_string()
    }
}

impl From<String> for LaunchError {
    fn from(message: String) -> Self {
        Self::other(message)
    }
}

/// How long the launch's own parts of a start took (contract C1 steps).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct LaunchSteps {
    /// Checking, creating and locking the profile.
    pub(crate) profile_ms: u64,
    /// From starting the engine until its BiDi server first answered.
    pub(crate) engine_ms: u64,
}

/// The wait for one step: its budget, or the time left before the deadline
/// when that is shorter (zero once the deadline has passed).
pub(crate) fn budget(step: Duration, deadline: Option<Instant>, now: Instant) -> Duration {
    deadline.map_or(step, |deadline| {
        step.min(deadline.saturating_duration_since(now))
    })
}

pub(crate) fn elapsed_ms(since: Instant) -> u64 {
    u64::try_from(since.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// "status=<exit status> stderr=<the end of stderr>", at most DETAIL_LIMIT
/// bytes. The front of stderr goes first; the last lines say why.
pub(super) fn exit_detail(status: &str, stderr: &str) -> String {
    let head = format!("status={status} stderr=");
    let stderr = stderr.trim();
    let room = DETAIL_LIMIT.saturating_sub(head.len());
    let start = stderr.ceil_char_boundary(stderr.len().saturating_sub(room));
    format!("{head}{}", &stderr[start..])
}

fn engine_exited(status: ExitStatus, stderr: &str) -> LaunchError {
    LaunchError::new(
        LaunchCause::EngineExited,
        format!("browser exited during startup with {status}"),
    )
    .with_detail(exit_detail(&status.to_string(), stderr))
}

fn bidi_timeout(method: &str, waited: Duration) -> LaunchError {
    LaunchError::new(
        LaunchCause::BidiTimeout,
        format!(
            "BiDi {method} did not answer within {} ms",
            waited.as_millis()
        ),
    )
    .with_detail(format!("method={method} waited_ms={}", waited.as_millis()))
}

/// The Weston compositor that gives a virtual-display browser its screen.
/// Linux only.
#[cfg(target_os = "linux")]
pub(super) struct RenderCapsule {
    child: Child,
    log: PathBuf,
    runtime: PathBuf,
    socket: String,
}

#[cfg(target_os = "linux")]
impl RenderCapsule {
    async fn start(
        network: &crate::net::Network,
        cgroup_fd: Option<i32>,
        width: u32,
        height: u32,
    ) -> Result<Self, String> {
        use std::os::unix::fs::FileTypeExt;
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let runtime =
            std::env::temp_dir().join(format!("agentfox-wayland-{}-{nonce}", std::process::id()));
        crate::sys::create_private_dir(&runtime, false)
            .map_err(|error| format!("create capsule runtime: {error}"))?;
        let log = runtime.join("weston.log");
        let socket = "agentfox-wayland".to_string();
        let weston = std::env::var_os("AGENTFOX_WESTON")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("weston"));
        let mut command = match network.command(Path::new("/bin/sh")) {
            Ok(command) => command,
            Err(error) => {
                let _ = fs::remove_dir_all(&runtime);
                return Err(error);
            }
        };
        command
            .args([
                "-c",
                "cleanup() { kill -TERM \"$child\" 2>/dev/null; wait \"$child\" 2>/dev/null; rm -rf -- \"$XDG_RUNTIME_DIR\"; exit 0; }; trap cleanup HUP INT TERM; \"$@\" & child=$!; wait \"$child\"; exit $?",
                "agentfox-capsule",
            ])
            .arg(&weston)
            .args([
                "--backend=headless",
                "--renderer=gl",
                &format!("--socket={socket}"),
                &format!("--width={width}"),
                &format!("--height={height}"),
                "--idle-time=0",
                "--no-config",
                &format!("--log={}", log.display()),
            ])
            .env("XDG_RUNTIME_DIR", &runtime)
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let broker_pid = unsafe { libc::getpid() };
        unsafe {
            command.pre_exec(move || {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) == -1 {
                    return Err(io::Error::last_os_error());
                }
                if libc::getppid() != broker_pid {
                    return Err(io::Error::from(io::ErrorKind::BrokenPipe));
                }
                if let Some(fd) = cgroup_fd {
                    let moved = libc::write(fd, b"0\n".as_ptr().cast(), 2);
                    if moved != 2 {
                        return Err(if moved == -1 {
                            io::Error::last_os_error()
                        } else {
                            io::Error::from(io::ErrorKind::WriteZero)
                        });
                    }
                }
                Ok(())
            });
        }
        let child = match engine::spawn_steady(command).await {
            Ok(child) => child,
            Err(error) => {
                let _ = fs::remove_dir_all(&runtime);
                return Err(format!(
                    "launch Weston GL capsule {}: {error}",
                    weston.display()
                ));
            }
        };
        let mut capsule = Self {
            child,
            log,
            runtime,
            socket,
        };
        let deadline = tokio::time::Instant::now() + CAPSULE_START_TIMEOUT;
        loop {
            if let Some(status) = capsule
                .child
                .try_wait()
                .map_err(|error| format!("check Weston capsule: {error}"))?
            {
                let diagnostics = capsule.log_text();
                let _ = capsule.stop().await;
                return Err(format!(
                    "Weston GL capsule exited with {status}: {diagnostics}"
                ));
            }
            let socket_ready = fs::symlink_metadata(capsule.runtime.join(&capsule.socket))
                .map(|metadata| metadata.file_type().is_socket())
                .unwrap_or(false);
            let diagnostics = capsule.log_text();
            if socket_ready && diagnostics.contains("Using GL renderer") {
                if let Err(error) = capsule.validate_gpu(&diagnostics) {
                    let _ = capsule.stop().await;
                    return Err(error);
                }
                return Ok(capsule);
            }
            if tokio::time::Instant::now() >= deadline {
                let _ = capsule.stop().await;
                return Err("Weston GL capsule did not become ready within 5 seconds".into());
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    fn log_text(&self) -> String {
        let bytes = fs::read(&self.log).unwrap_or_default();
        String::from_utf8_lossy(&bytes[..bytes.len().min(64 * 1024)]).into_owned()
    }

    fn validate_gpu(&self, diagnostics: &str) -> Result<(), String> {
        let lower = diagnostics.to_ascii_lowercase();
        for software in ["llvmpipe", "softpipe", "swrast", "using pixman renderer"] {
            if lower.contains(software) {
                return Err(format!(
                    "Weston capsule selected a software renderer ({software})"
                ));
            }
        }
        if !diagnostics.contains("Using rendering device: /dev/dri/render")
            || !diagnostics.contains("Using GL renderer")
        {
            return Err("Weston capsule did not prove a DRM render node and GL renderer".into());
        }
        Ok(())
    }

    pub(super) fn diagnostics(&self) -> Value {
        let log = self.log_text();
        let field = |prefix: &str| {
            log.lines().find_map(|line| {
                let content = line
                    .split_once("] ")
                    .map(|(_, content)| content)
                    .unwrap_or(line)
                    .trim();
                content
                    .strip_prefix(prefix)
                    .map(|value| value.trim().to_string())
            })
        };
        json!({
            "eglVendor": field("EGL vendor:"),
            "glRenderer": field("GL renderer:"),
            "glVendor": field("GL vendor:"),
            "glVersion": field("GL version:"),
            "hardware": self.validate_gpu(&log).is_ok(),
            "renderDevice": field("Using rendering device:"),
            "usingGL": log.contains("Using GL renderer"),
        })
    }

    pub(super) fn pid(&self) -> Option<u32> {
        self.child.id()
    }

    /// The runtime folder and socket name a Wayland client connects with.
    fn wayland(&self) -> (&Path, &str) {
        (&self.runtime, &self.socket)
    }

    async fn stop(mut self) -> Result<(), String> {
        if let Some(pid) = self.child.id() {
            unsafe {
                libc::kill(pid as libc::pid_t, libc::SIGTERM);
            }
        }
        let status = match tokio::time::timeout(Duration::from_secs(3), self.child.wait()).await {
            Ok(result) => result.map_err(|error| format!("wait for Weston capsule: {error}")),
            Err(_) => match self.child.kill().await {
                Ok(()) => self
                    .child
                    .wait()
                    .await
                    .map_err(|error| format!("wait for killed Weston capsule: {error}")),
                Err(error) => Err(format!("kill Weston capsule: {error}")),
            },
        };
        let _ = fs::remove_dir_all(&self.runtime);
        status.map(|_| ())
    }
}

#[cfg(target_os = "linux")]
impl Drop for RenderCapsule {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
        let _ = fs::remove_dir_all(&self.runtime);
    }
}
/// Elsewhere there is no virtual display; a launch asking for one is refused.
#[cfg(not(target_os = "linux"))]
pub(super) enum RenderCapsule {}

#[cfg(not(target_os = "linux"))]
impl RenderCapsule {
    pub(super) fn diagnostics(&self) -> Value {
        match *self {}
    }

    pub(super) fn pid(&self) -> Option<u32> {
        match *self {}
    }

    fn wayland(&self) -> (&Path, &str) {
        match *self {}
    }

    async fn stop(self) -> Result<(), String> {
        match self {}
    }
}

pub(super) struct LaunchedBidi {
    pub(super) child: EngineProcess,
    pub(super) pipe: BidiConnection,
    pub(super) _temp: BrowserTempDir,
    pub(super) _profile: BrowserProfile,
    pub(super) capsule: Option<RenderCapsule>,
    pub(super) cgroup: Option<CgroupScope>,
    network: crate::net::Network,
    pub(super) gpu_diagnostics: Value,
    pub(super) render_mode: RenderMode,
    pub(super) transport: EngineTransport,
    pub(super) websocket_endpoint: Option<String>,
    pub(super) window_calibration: StdMutex<Value>,
    stderr: StderrTail,
    stderr_task: Option<tokio::task::JoinHandle<()>>,
    /// The time the profile took, before the engine started.
    profile_ms: u64,
    /// When the engine's start began (network, display, process).
    engine_started: Instant,
}

impl LaunchedBidi {
    pub(super) async fn close(mut self) -> Result<(), String> {
        if tokio::time::timeout(CLOSE_CALL, self.pipe.call("browser.close", json!({})))
            .await
            .is_err()
        {
            eprintln!("agentfox: browser.close timed out");
        }
        let status = match tokio::time::timeout(CLOSE_WAIT, self.child.wait()).await {
            Ok(result) => result.map_err(|error| format!("wait for browser: {error}")),
            Err(_) => {
                eprintln!("agentfox: waiting for browser exit timed out; killing browser");
                match self.child.kill().await {
                    Ok(()) => self
                        .child
                        .wait()
                        .await
                        .map_err(|error| format!("wait for killed browser: {error}")),
                    Err(error) => Err(format!("kill browser: {error}")),
                }
            }
        };
        let capsule_result = match self.capsule.take() {
            Some(capsule) => capsule.stop().await,
            None => Ok(()),
        };
        self.network.stop().await;
        let cgroup_result = match self.cgroup.take() {
            Some(cgroup) => cgroup.cleanup(Duration::from_secs(5)).await,
            None => Ok(()),
        };
        let stderr = self.drained_stderr().await;
        let status = status?;
        if !status.success() {
            return Err(format!("browser exited with {status}: {stderr}"));
        }
        capsule_result?;
        cgroup_result
    }

    /// What the engine wrote to stderr, once the reader has seen the pipe
    /// close (waiting at most a second for that).
    async fn drained_stderr(&mut self) -> String {
        if let Some(mut task) = self.stderr_task.take() {
            if tokio::time::timeout(Duration::from_secs(1), &mut task)
                .await
                .is_err()
            {
                task.abort();
            }
        }
        self.stderr.text()
    }

    /// Why the engine is gone, when it exits within the wait.
    async fn exited(&mut self, wait: Duration) -> Option<LaunchError> {
        let status = match tokio::time::timeout(wait, self.child.wait()).await {
            Ok(Ok(status)) => status,
            _ => return None,
        };
        let stderr = self.drained_stderr().await;
        Some(engine_exited(status, &stderr))
    }
}

/// Reads the engine's stderr into the tail until it closes, and hands on the
/// WebSocket endpoint the engine names there.
async fn read_stderr(stderr: PipeReader, tail: StderrTail, endpoint: oneshot::Sender<String>) {
    let mut endpoint = Some(endpoint);
    let mut reader = tokio::io::BufReader::new(stderr);
    let mut line = Vec::new();
    loop {
        line.clear();
        match reader.read_until(b'\n', &mut line).await {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let text = String::from_utf8_lossy(&line);
        let text = text.trim_end_matches(['\n', '\r']);
        if let Some(found) = text.strip_prefix("WebDriver BiDi listening on ") {
            if let Some(sender) = endpoint.take() {
                let _ = sender.send(found.trim().to_string());
            }
        }
        tail.push_line(text);
    }
}

pub(super) fn configure_gpu_libraries(command: &mut Command) -> Result<(), String> {
    let Some(configured) = std::env::var_os("AGENTFOX_GL_LIBRARY_PATH") else {
        return Ok(());
    };
    let paths: Vec<PathBuf> = std::env::split_paths(&configured).collect();
    if paths.is_empty() || paths.iter().any(|path| !path.is_dir()) {
        return Err("AGENTFOX_GL_LIBRARY_PATH must contain existing directories".into());
    }
    let mut value = configured;
    if let Some(existing) = std::env::var_os("LD_LIBRARY_PATH").filter(|value| !value.is_empty()) {
        value.push(":");
        value.push(existing);
    }
    command.env("LD_LIBRARY_PATH", value);
    Ok(())
}

pub(super) fn glxtest_field(output: &str, name: &str) -> Option<String> {
    let mut lines = output.lines();
    while let Some(line) = lines.next() {
        if line == name {
            return lines.next().map(str::to_string);
        }
    }
    None
}

#[cfg(target_os = "linux")]
pub(super) async fn firefox_gpu_probe(
    network: &crate::net::Network,
    browser: &Path,
    capsule: Option<&RenderCapsule>,
    cgroup_fd: Option<i32>,
) -> Result<Value, String> {
    let executable = browser
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("glxtest");
    if !executable.is_file() {
        return Err(format!(
            "Firefox GPU probe is missing: {}",
            executable.display()
        ));
    }
    let (read, write) =
        StdUnixStream::pair().map_err(|error| format!("create GPU probe pipe: {error}"))?;
    let write_exec = engine::exec_fd(write.as_raw_fd())?;
    let write_fd = write_exec.as_raw_fd();
    let mut command = network.command(&executable)?;
    command
        .args(["-f", "3", "-w"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    if let Some(capsule) = capsule {
        let (runtime, socket) = capsule.wayland();
        command
            .env("XDG_RUNTIME_DIR", runtime)
            .env("WAYLAND_DISPLAY", socket)
            .env_remove("DISPLAY");
    }
    configure_gpu_libraries(&mut command)?;
    let broker_pid = unsafe { libc::getpid() };
    unsafe {
        command.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) == -1 {
                return Err(io::Error::last_os_error());
            }
            if libc::getppid() != broker_pid {
                return Err(io::Error::from(io::ErrorKind::BrokenPipe));
            }
            if let Some(fd) = cgroup_fd {
                let moved = libc::write(fd, b"0\n".as_ptr().cast(), 2);
                if moved != 2 {
                    return Err(if moved == -1 {
                        io::Error::last_os_error()
                    } else {
                        io::Error::from(io::ErrorKind::WriteZero)
                    });
                }
            }
            if libc::dup2(write_fd, 3) == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = engine::spawn_steady(command)
        .await
        .map_err(|error| format!("launch Firefox GPU probe: {error}"))?;
    drop(write);
    drop(write_exec);
    read.set_nonblocking(true)
        .map_err(|error| format!("configure GPU probe pipe: {error}"))?;
    let read =
        UnixStream::from_std(read).map_err(|error| format!("open GPU probe pipe: {error}"))?;
    let mut read = read.take(64 * 1024);
    let result = tokio::time::timeout(Duration::from_secs(5), async {
        let mut output = String::new();
        let (read_result, status) = tokio::join!(read.read_to_string(&mut output), child.wait());
        read_result.map_err(|error| format!("read Firefox GPU probe: {error}"))?;
        let status = status.map_err(|error| format!("wait for Firefox GPU probe: {error}"))?;
        if !status.success() || output.lines().any(|line| line == "ERROR") {
            return Err(format!(
                "Firefox glxtest failed; AGENTFOX_GL_LIBRARY_PATH must provide native libEGL, libGL, and libpci (status {status})"
            ));
        }
        let renderer = glxtest_field(&output, "RENDERER")
            .ok_or_else(|| "Firefox glxtest returned no renderer".to_string())?;
        let lower = renderer.to_ascii_lowercase();
        if ["llvmpipe", "softpipe", "swrast", "software rasterizer"]
            .iter()
            .any(|software| lower.contains(software))
        {
            return Err(format!("Firefox glxtest selected software rendering: {renderer}"));
        }
        let render_device = glxtest_field(&output, "DRM_RENDERDEVICE")
            .ok_or_else(|| "Firefox glxtest returned no DRM render device".to_string())?;
        Ok(json!({
            "accelerated": true,
            "driDriver": glxtest_field(&output, "DRI_DRIVER"),
            "renderer": renderer,
            "renderDevice": render_device,
            "testType": glxtest_field(&output, "TEST_TYPE"),
            "vendor": glxtest_field(&output, "VENDOR"),
            "version": glxtest_field(&output, "VERSION"),
        }))
    })
    .await;
    match result {
        Ok(result) => result,
        Err(_) => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            Err("Firefox GPU probe timed out after 5 seconds".into())
        }
    }
}

#[cfg(not(target_os = "linux"))]
pub(super) async fn firefox_gpu_probe(
    _network: &crate::net::Network,
    _browser: &Path,
    _capsule: Option<&RenderCapsule>,
    _cgroup_fd: Option<i32>,
) -> Result<Value, String> {
    Err("The GPU check runs on Linux only.".into())
}

pub(super) async fn cleanup_launch(
    capsule: Option<RenderCapsule>,
    cgroup: Option<CgroupScope>,
    network: &mut crate::net::Network,
) {
    if let Some(capsule) = capsule {
        let _ = capsule.stop().await;
    }
    network.stop().await;
    if let Some(cgroup) = cgroup {
        let _ = cgroup.cleanup(Duration::from_secs(2)).await;
    }
}
pub(super) async fn launch(
    browser: &Path,
    profile_path: Option<&Path>,
    render_mode: RenderMode,
    transport: EngineTransport,
    geometry: Option<(u32, u32)>,
    web_push: bool,
    net_config: &crate::net::Config,
) -> Result<LaunchedBidi, LaunchError> {
    let started = Instant::now();
    if net_config.protected() && transport != EngineTransport::Pipe {
        return Err(LaunchError::new(
            LaunchCause::BadRequest,
            "proxy and VPN sessions require the inherited BiDi pipe",
        ));
    }
    if !cfg!(target_os = "linux") && net_config.protected() {
        return Err(LaunchError::new(
            LaunchCause::BadRequest,
            "Proxy and VPN sessions are not available on this system.",
        ));
    }
    if !cfg!(target_os = "linux") && render_mode == RenderMode::Capsule {
        return Err(LaunchError::new(
            LaunchCause::BadRequest,
            "The virtual display runs on Linux only.",
        ));
    }
    let limits = BrowserLimits::from_env()?;
    let profile = browser_profile(profile_path)?;
    let browser_temp = BrowserTempDir::create(&profile.path)?;
    let profile_ms = elapsed_ms(started);
    let engine_started = Instant::now();
    let mut network = crate::net::Network::start(net_config, &profile.path).await?;
    let mut command = match network.command(browser) {
        Ok(command) => command,
        Err(error) => {
            network.stop().await;
            return Err(error.into());
        }
    };
    net_config.set_timezone(&mut command);
    // Non-secret, explicitly supported engine opt-in (all other AGENTFOX_* are stripped).
    if std::env::var("AGENTFOX_DEBUG_ACCESS")
        .is_ok_and(|value| matches!(value.to_ascii_lowercase().as_str(), "1" | "true" | "on"))
    {
        command.env("AGENTFOX_DEBUG_ACCESS", "1");
    }
    // An embedding host's live-view socket (engine patch 0023): only a path the
    // engine's parent process connects out to. Without it no stream exists.
    if let Some(socket) = std::env::var_os("AGENTFOX_VIDEO_SOCKET") {
        command.env("AGENTFOX_VIDEO_SOCKET", socket);
    }
    // On Windows and macOS the embedding host shows the engine's own window
    // in its panel; the engine keeps that window off the taskbar, the Dock and
    // the person's screen.
    if let Some(embedded) = std::env::var_os("AGENTFOX_EMBEDDED_WINDOW") {
        command.env("AGENTFOX_EMBEDDED_WINDOW", embedded);
    }
    // The embedding host takes the engine's sound on the picture socket (engine
    // patch 0029); the engine then opens no sound device of the machine.
    if let Some(sink) = std::env::var_os("AGENTFOX_AUDIO_SINK") {
        command.env("AGENTFOX_AUDIO_SINK", sink);
    }
    let mut cgroup = match limits.as_ref() {
        Some(limits) => match CgroupScope::create(&profile.path, limits) {
            Ok(cgroup) => Some(cgroup),
            Err(error) => {
                network.stop().await;
                return Err(error.into());
            }
        },
        None => None,
    };
    #[cfg(target_os = "linux")]
    let cgroup_fd = cgroup.as_ref().map(CgroupScope::attach_fd);
    #[cfg(not(target_os = "linux"))]
    let cgroup_fd: Option<i32> = None;
    let mut capsule: Option<RenderCapsule> = None;
    #[cfg(target_os = "linux")]
    if render_mode == RenderMode::Capsule {
        match RenderCapsule::start(
            &network,
            cgroup_fd,
            CAPSULE_OUTPUT_WIDTH,
            CAPSULE_OUTPUT_HEIGHT,
        )
        .await
        {
            Ok(started) => capsule = Some(started),
            Err(error) => {
                cleanup_launch(None, cgroup.take(), &mut network).await;
                return Err(error.into());
            }
        }
    }
    let gpu_diagnostics = if geometry.is_some() {
        match firefox_gpu_probe(&network, browser, capsule.as_ref(), cgroup_fd).await {
            Ok(diagnostics) => diagnostics,
            Err(error) => {
                cleanup_launch(capsule.take(), cgroup.take(), &mut network).await;
                return Err(error.into());
            }
        }
    } else {
        Value::Null
    };

    command
        .env(
            "TMPDIR",
            browser_temp.0.as_ref().expect("browser temp directory"),
        )
        .arg("--no-remote");
    if render_mode == RenderMode::NativeHeadless {
        command.arg("--headless");
    }
    // Keep the compositor's output separate from Firefox's normal window.
    // Rely on Gecko/Wayland for actual screen and work-area metrics.
    let window_size = geometry.or((render_mode == RenderMode::Capsule)
        .then_some((CAPSULE_WINDOW_WIDTH, CAPSULE_WINDOW_HEIGHT)));
    if let Some((width, height)) = window_size {
        command.args([
            "--width",
            &width.to_string(),
            "--height",
            &height.to_string(),
        ]);
    }
    command.arg("--profile").arg(&profile.path);
    match transport {
        EngineTransport::Pipe => {
            command.arg("--webdriver-bidi-pipe");
        }
        EngineTransport::WebSocket { port } => {
            command.args(["--remote-debugging-port", &port.to_string()]);
        }
    }
    if web_push {
        command.env("AGENTFOX_WEB_PUSH", "1");
    } else {
        command.env_remove("AGENTFOX_WEB_PUSH");
    }
    command.arg("about:blank");
    if let Some(capsule) = capsule.as_ref() {
        let (runtime, socket) = capsule.wayland();
        command
            .env("XDG_RUNTIME_DIR", runtime)
            .env("WAYLAND_DISPLAY", socket)
            .env("MOZ_ENABLE_WAYLAND", "1")
            .env_remove("DISPLAY");
    } else if cfg!(target_os = "linux") && render_mode == RenderMode::Headed {
        if std::env::var_os("WAYLAND_DISPLAY").is_none() && std::env::var_os("DISPLAY").is_none() {
            cleanup_launch(capsule.take(), cgroup.take(), &mut network).await;
            return Err(LaunchError::new(
                LaunchCause::BadRequest,
                "headed render mode requires WAYLAND_DISPLAY or DISPLAY",
            ));
        }
        command.env("MOZ_ENABLE_WAYLAND", "1");
    }
    if let Err(error) = configure_gpu_libraries(&mut command) {
        cleanup_launch(capsule.take(), cgroup.take(), &mut network).await;
        return Err(error.into());
    }
    let spawned =
        match engine::spawn(command, transport == EngineTransport::Pipe, cgroup_fd).await {
            Ok(spawned) => spawned,
            Err(error) => {
                cleanup_launch(capsule.take(), cgroup.take(), &mut network).await;
                let cause = if error.kind() == io::ErrorKind::NotFound {
                    LaunchCause::EngineMissing
                } else {
                    LaunchCause::EngineSpawn
                };
                return Err(
                    LaunchError::new(cause, format!("launch AgentFox Engine: {error}"))
                        .with_detail(format!("program={} error={error}", browser.display())),
                );
            }
        };
    let SpawnedEngine {
        process: mut child,
        stderr,
        pipe: pipe_streams,
    } = spawned;
    if let Some(pid) = child.id() {
        let capsule_runtime = capsule.as_ref().and_then(|capsule| {
            capsule
                .pid()
                .map(|pid| (pid, capsule.wayland().0.to_path_buf()))
        });
        if let Err(error) = network.watch_browser(pid, capsule_runtime) {
            let _ = child.kill().await;
            cleanup_launch(capsule.take(), cgroup.take(), &mut network).await;
            return Err(error.into());
        }
    }
    let tail = StderrTail::default();
    let (endpoint_sender, endpoint_receiver) = oneshot::channel();
    let stderr_task = tokio::spawn(read_stderr(stderr, tail.clone(), endpoint_sender));
    let websocket_endpoint = match transport {
        EngineTransport::Pipe => None,
        EngineTransport::WebSocket { port } => {
            let endpoint =
                match tokio::time::timeout(Duration::from_secs(5), endpoint_receiver).await {
                    Ok(Ok(endpoint)) => endpoint,
                    Ok(Err(_)) => {
                        // stderr closed without naming the endpoint: the engine is quitting.
                        let exited = tokio::time::timeout(EXIT_GRACE, child.wait()).await;
                        let _ = child.kill().await;
                        let _ = tokio::time::timeout(Duration::from_secs(1), stderr_task).await;
                        cleanup_launch(capsule.take(), cgroup.take(), &mut network).await;
                        let stderr = tail.text();
                        return Err(match exited {
                            Ok(Ok(status)) => engine_exited(status, &stderr),
                            _ => LaunchError::new(
                                LaunchCause::BidiError,
                                "Firefox did not report a BiDi WebSocket endpoint",
                            )
                            .with_detail(exit_detail("running", &stderr)),
                        });
                    }
                    Err(_) => {
                        let _ = child.kill().await;
                        stderr_task.abort();
                        cleanup_launch(capsule.take(), cgroup.take(), &mut network).await;
                        return Err(LaunchError::new(
                            LaunchCause::BidiTimeout,
                            "timed out waiting for Firefox BiDi WebSocket endpoint",
                        ));
                    }
                };
            let expected = format!("ws://127.0.0.1:{port}");
            if !endpoint.starts_with("ws://127.0.0.1:") || (port != 0 && endpoint != expected) {
                let _ = child.kill().await;
                stderr_task.abort();
                cleanup_launch(capsule.take(), cgroup.take(), &mut network).await;
                return Err(LaunchError::new(
                    LaunchCause::BidiError,
                    format!("Firefox reported an unexpected BiDi WebSocket endpoint: {endpoint}"),
                ));
            }
            Some(format!("{}/session", endpoint.trim_end_matches('/')))
        }
    };
    let pipe = match (&websocket_endpoint, pipe_streams) {
        (Some(endpoint), None) => BidiConnection::connect_websocket(endpoint).await,
        (None, Some((events, commands))) => Ok(BidiConnection::from_pipe(events, commands)),
        _ => Err("engine transport setup was inconsistent".to_string()),
    };
    let pipe = match pipe {
        Ok(pipe) => pipe,
        Err(error) => {
            let _ = child.kill().await;
            stderr_task.abort();
            cleanup_launch(capsule.take(), cgroup.take(), &mut network).await;
            return Err(LaunchError::new(LaunchCause::BidiError, error));
        }
    };
    Ok(LaunchedBidi {
        child,
        pipe,
        _temp: browser_temp,
        _profile: profile,
        capsule,
        cgroup,
        network,
        gpu_diagnostics,
        render_mode,
        transport,
        websocket_endpoint,
        window_calibration: StdMutex::new(Value::Null),
        stderr: tail,
        stderr_task: Some(stderr_task),
        profile_ms,
        engine_started,
    })
}

pub(super) fn tcp_listener_count(browser_pid: u32) -> usize {
    let mut processes = HashSet::from([browser_pid]);
    let mut pending = vec![browser_pid];
    while let Some(pid) = pending.pop() {
        let children =
            fs::read_to_string(format!("/proc/{pid}/task/{pid}/children")).unwrap_or_default();
        for child in children
            .split_whitespace()
            .filter_map(|value| value.parse::<u32>().ok())
        {
            if processes.insert(child) {
                pending.push(child);
            }
        }
    }

    let listeners: HashSet<u64> = ["/proc/net/tcp", "/proc/net/tcp6"]
        .into_iter()
        .filter_map(|path| fs::read_to_string(path).ok())
        .flat_map(|content| {
            content
                .lines()
                .skip(1)
                .filter_map(|line| {
                    let fields: Vec<&str> = line.split_whitespace().collect();
                    (fields.get(3) == Some(&"0A"))
                        .then(|| fields.get(9)?.parse::<u64>().ok())
                        .flatten()
                })
                .collect::<Vec<_>>()
        })
        .collect();
    processes
        .into_iter()
        .filter_map(|pid| fs::read_dir(format!("/proc/{pid}/fd")).ok())
        .flat_map(|entries| entries.filter_map(Result::ok))
        .filter_map(|entry| fs::read_link(entry.path()).ok())
        .filter_map(|target| {
            target
                .to_str()?
                .strip_prefix("socket:[")?
                .strip_suffix(']')?
                .parse::<u64>()
                .ok()
        })
        .filter(|inode| listeners.contains(inode))
        .collect::<HashSet<_>>()
        .len()
}

pub(super) fn object_fields(value: &Value) -> Value {
    let Some(entries) = value
        .get("result")
        .and_then(|value| value.get("value"))
        .and_then(Value::as_array)
    else {
        return Value::Null;
    };
    let mut object = serde_json::Map::new();
    for entry in entries {
        if let (Some(key), Some(value)) = (
            entry.get(0).and_then(Value::as_str),
            entry.get(1).and_then(|value| value.get("value")),
        ) {
            object.insert(key.to_string(), value.clone());
        }
    }
    Value::Object(object)
}

pub(super) fn parse_window_geometry(raw: &str) -> Result<(u32, u32, i64, i64), String> {
    let values: Vec<_> = raw.split(['x', '+']).collect();
    if values.len() != 4 {
        return Err("AGENTFOX_WINDOW must use WIDTHxHEIGHT+X+Y".into());
    }
    let width = values[0]
        .parse::<u32>()
        .map_err(|_| "AGENTFOX_WINDOW width must be an integer".to_string())?;
    let height = values[1]
        .parse::<u32>()
        .map_err(|_| "AGENTFOX_WINDOW height must be an integer".to_string())?;
    let x = values[2]
        .parse::<i64>()
        .map_err(|_| "AGENTFOX_WINDOW x must be an integer".to_string())?;
    let y = values[3]
        .parse::<i64>()
        .map_err(|_| "AGENTFOX_WINDOW y must be an integer".to_string())?;
    if !(320..=7680).contains(&width) || !(240..=4320).contains(&height) {
        return Err("AGENTFOX_WINDOW dimensions are outside the supported range".into());
    }
    Ok((width, height, x, y))
}

pub(super) fn capsule_window_geometry() -> Result<Option<(u32, u32, i64, i64)>, String> {
    let Some(raw) = std::env::var_os("AGENTFOX_WINDOW") else {
        return Ok(None);
    };
    let raw = raw
        .into_string()
        .map_err(|_| "AGENTFOX_WINDOW must be valid UTF-8".to_string())?;
    parse_window_geometry(&raw).map(Some)
}

pub(super) async fn calibrate_capsule_window(launched: &LaunchedBidi) -> Result<(), String> {
    if launched.render_mode != RenderMode::Capsule {
        return Ok(());
    }
    let Some((width, height, x, y)) = capsule_window_geometry()? else {
        return Ok(());
    };
    let windows = launched
        .pipe
        .call("browser.getClientWindows", json!({}))
        .await?;
    let windows = windows
        .get("clientWindows")
        .and_then(Value::as_array)
        .ok_or_else(|| "browser.getClientWindows returned no clientWindows".to_string())?;
    let window = windows
        .iter()
        .find(|window| window.get("active").and_then(Value::as_bool) == Some(true))
        .or_else(|| windows.first())
        .and_then(|window| window.get("clientWindow"))
        .and_then(Value::as_str)
        .ok_or_else(|| "browser.getClientWindows returned no client window".to_string())?;
    let actual = launched
        .pipe
        .call(
            "browser.setClientWindowState",
            json!({
                "clientWindow": window,
                "state": "normal",
                "width": width,
                "height": height,
                "x": x,
                "y": y,
            }),
        )
        .await?;
    let matched = actual.get("width").and_then(Value::as_u64) == Some(u64::from(width))
        && actual.get("height").and_then(Value::as_u64) == Some(u64::from(height))
        && actual.get("x").and_then(Value::as_i64) == Some(x)
        && actual.get("y").and_then(Value::as_i64) == Some(y);
    *launched
        .window_calibration
        .lock()
        .map_err(|_| "window calibration lock poisoned".to_string())? = json!({
        "requested": {"width": width, "height": height, "x": x, "y": y},
        "actual": actual,
        "matched": matched,
        "standardBiDi": "browser.setClientWindowState",
    });
    if !matched {
        return Err(format!(
            "capsule compositor did not apply AGENTFOX_WINDOW {width}x{height}: {actual}"
        ));
    }
    Ok(())
}

/// Waits for the engine's BiDi server, opens the session and finds the first
/// tab: the first tab's context and the time the engine took to answer.
pub(super) async fn open_session(
    launched: &LaunchedBidi,
    deadline: Option<Instant>,
) -> Result<(String, LaunchSteps), LaunchError> {
    let status = startup_call(
        launched,
        "session.status",
        json!({}),
        STATUS_BUDGET,
        deadline,
    )
    .await?;
    let steps = LaunchSteps {
        profile_ms: launched.profile_ms,
        engine_ms: elapsed_ms(launched.engine_started),
    };
    if status.get("ready").and_then(Value::as_bool) != Some(true) {
        return Err(LaunchError::new(
            LaunchCause::BidiError,
            format!("BiDi is not ready: {status}"),
        ));
    }
    startup_call(
        launched,
        "session.new",
        json!({"capabilities": {"alwaysMatch": {
            "unhandledPromptBehavior": {
                "default": "ignore",
                "beforeUnload": "accept"
            }
        }}}),
        SESSION_NEW_BUDGET,
        deadline,
    )
    .await?;
    calibrate_capsule_window(launched)
        .await
        .map_err(|error| LaunchError::new(LaunchCause::BidiError, error))?;
    let tree = startup_call(
        launched,
        "browsingContext.getTree",
        json!({}),
        STARTUP_CALL_BUDGET,
        deadline,
    )
    .await?;
    let context = tree
        .get("contexts")
        .and_then(Value::as_array)
        .and_then(|contexts| contexts.first())
        .and_then(|context| context.get("context"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| {
            LaunchError::new(
                LaunchCause::BidiError,
                format!("BiDi returned no browsing context: {tree}"),
            )
        })?;
    Ok((context, steps))
}

/// One BiDi call while the browser starts, given the step's budget or the time
/// left, whichever is shorter.
async fn startup_call(
    launched: &LaunchedBidi,
    method: &str,
    params: Value,
    step: Duration,
    deadline: Option<Instant>,
) -> Result<Value, LaunchError> {
    let wait = budget(step, deadline, Instant::now());
    match tokio::time::timeout(wait, launched.pipe.call(method, params)).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(error)) if error == command_timeout_error(method) => Err(bidi_timeout(method, wait)),
        Ok(Err(error)) => Err(LaunchError::new(LaunchCause::BidiError, error)),
        Err(_) => Err(bidi_timeout(method, wait)),
    }
}

/// The one-shot commands (render, inspect, raw) open their session with no deadline.
pub(super) async fn initialize_session(launched: &LaunchedBidi) -> Result<String, String> {
    open_session(launched, None)
        .await
        .map(|(context, _)| context)
        .map_err(String::from)
}

pub(super) async fn finish(
    launched: LaunchedBidi,
    result: Result<Value, String>,
) -> Result<Value, String> {
    let close_result = launched.close().await;
    match (result, close_result) {
        (Ok(value), Ok(())) => Ok(value),
        (Err(error), _) => Err(error),
        (Ok(_), Err(error)) => Err(error),
    }
}

pub(crate) struct PersistentBidi {
    launched: StdMutex<Option<LaunchedBidi>>,
    initial_context: String,
    steps: LaunchSteps,
}

impl PersistentBidi {
    #[cfg(all(test, target_os = "linux"))]
    pub(crate) fn for_test(pipe: BidiConnection, initial_context: &str) -> Self {
        let child = tokio::process::Command::new("sleep")
            .arg("3600")
            .kill_on_drop(true)
            .spawn()
            .expect("spawn test browser process");
        Self {
            launched: StdMutex::new(Some(LaunchedBidi {
                child: EngineProcess::from_child(child),
                pipe,
                _temp: BrowserTempDir(None),
                _profile: BrowserProfile {
                    path: PathBuf::new(),
                    lock: None,
                    ephemeral: false,
                },
                capsule: None,
                cgroup: None,
                network: crate::net::Network::default(),
                gpu_diagnostics: json!({}),
                render_mode: RenderMode::NativeHeadless,
                transport: EngineTransport::Pipe,
                websocket_endpoint: None,
                window_calibration: StdMutex::new(json!({})),
                stderr: StderrTail::default(),
                stderr_task: None,
                profile_ms: 0,
                engine_started: Instant::now(),
            })),
            initial_context: initial_context.into(),
            steps: LaunchSteps::default(),
        }
    }

    /// Starts a browser on 'profile' and opens its BiDi session, all before
    /// 'deadline' when one is given.
    pub(crate) async fn open(
        browser: &Path,
        profile: &Path,
        render_mode: RenderMode,
        transport: EngineTransport,
        web_push: bool,
        network: &crate::net::Config,
        deadline: Option<Instant>,
    ) -> Result<Self, LaunchError> {
        let mut launched = launch(
            browser,
            Some(profile),
            render_mode,
            transport,
            None,
            web_push,
            network,
        )
        .await?;
        let error = match open_session(&launched, deadline).await {
            Ok((initial_context, steps)) => {
                return Ok(Self {
                    launched: StdMutex::new(Some(launched)),
                    initial_context,
                    steps,
                })
            }
            Err(error) => error,
        };
        // An engine that died during startup explains itself: its exit status
        // and stderr say more than "BiDi connection closed". A broken pipe gets
        // a moment for the exit to show.
        let grace = if error.cause == LaunchCause::BidiError {
            EXIT_GRACE
        } else {
            Duration::ZERO
        };
        let mut error = launched.exited(grace).await.unwrap_or(error);
        if let Err(exit) = launched.close().await {
            if error.cause != LaunchCause::EngineExited {
                error.message = format!("{}; {exit}", error.message);
            }
        }
        Err(error)
    }

    /// How long the profile and the engine took when this browser started.
    pub(crate) fn steps(&self) -> LaunchSteps {
        self.steps
    }

    pub(crate) fn is_pipe(&self) -> bool {
        self.with_launched(|launch| launch.transport == EngineTransport::Pipe)
            .unwrap_or(false)
    }

    pub(crate) fn initial_context(&self) -> &str {
        &self.initial_context
    }

    // Process ownership must not depend on the browser state's async lock:
    // an in-flight command can hold that lock while Gecko is unresponsive.
    fn with_launched<T>(&self, f: impl FnOnce(&LaunchedBidi) -> T) -> Option<T> {
        self.launched
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .as_ref()
            .map(f)
    }

    #[cfg(all(test, target_os = "linux"))]
    pub(crate) fn test_child_id(&self) -> Option<u32> {
        self.with_launched(|launched| launched.child.id()).flatten()
    }

    pub(crate) fn control_connection(&self) -> Result<BidiConnection, String> {
        self.with_launched(|launched| launched.pipe.clone())
            .ok_or_else(|| "native BiDi session is closed".to_string())
    }

    pub(crate) fn disable(&self, error: impl Into<String>) {
        if let Ok(pipe) = self.control_connection() {
            pipe.disable(error);
        }
    }

    pub(crate) async fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        self.control_connection()?.call(method, params).await
    }

    pub(crate) async fn call_until_event(
        &self,
        method: &str,
        params: Value,
        event_methods: &[&str],
    ) -> Result<(Value, bool), String> {
        self.control_connection()?
            .call_until_event(method, params, event_methods)
            .await
    }

    pub(crate) async fn call_with_cleanup(
        &self,
        method: &str,
        params: Value,
        cleanup_method: &str,
        cleanup_params: Value,
    ) -> Result<Value, String> {
        self.control_connection()?
            .call_with_cleanup(method, params, cleanup_method, cleanup_params)
            .await
    }

    pub(crate) async fn call_with_cleanup_until_event(
        &self,
        method: &str,
        params: Value,
        cleanup_method: &str,
        cleanup_params: Value,
        event_methods: &[&str],
    ) -> Result<bool, String> {
        self.control_connection()?
            .call_with_cleanup_until_event(
                method,
                params,
                cleanup_method,
                cleanup_params,
                event_methods,
            )
            .await
    }

    pub(crate) async fn next_event_methods(
        &self,
        timeout: Duration,
        methods: &[&str],
    ) -> Result<Option<Value>, String> {
        self.control_connection()?
            .next_event_methods(timeout, methods)
            .await
    }

    pub(crate) fn update_journal_contexts(&self, contexts: &HashMap<String, String>) {
        if let Ok(pipe) = self.control_connection() {
            pipe.update_journal_contexts(contexts);
        }
    }

    pub(crate) fn start_network_journal(&self, top: &str, max_events: usize) {
        if let Ok(pipe) = self.control_connection() {
            pipe.start_journal(JournalKind::Network, top, max_events);
        }
    }

    pub(crate) fn stop_network_journal(&self, top: &str) {
        if let Ok(pipe) = self.control_connection() {
            pipe.stop_journal(JournalKind::Network, top);
        }
    }

    pub(crate) fn clear_network_journal(&self, top: &str) {
        if let Ok(pipe) = self.control_connection() {
            pipe.clear_journal(JournalKind::Network, top);
        }
    }

    pub(crate) fn network_journal_snapshot(&self, top: &str) -> (bool, u64, usize, Vec<Value>) {
        self.control_connection()
            .map(|pipe| pipe.journal_snapshot(JournalKind::Network, top))
            .unwrap_or((false, 0, 0, Vec::new()))
    }

    pub(crate) fn network_journal_method_stats(&self, top: &str, method: &str) -> (u64, usize) {
        self.control_connection()
            .map(|pipe| pipe.journal_method_stats(JournalKind::Network, top, method))
            .unwrap_or_default()
    }

    pub(crate) fn start_console_journal(&self, top: &str, max_events: usize) {
        if let Ok(pipe) = self.control_connection() {
            pipe.start_journal(JournalKind::Console, top, max_events);
        }
    }

    pub(crate) fn stop_console_journal(&self, top: &str) {
        if let Ok(pipe) = self.control_connection() {
            pipe.stop_journal(JournalKind::Console, top);
        }
    }

    pub(crate) fn clear_console_journal(&self, top: &str) {
        if let Ok(pipe) = self.control_connection() {
            pipe.clear_journal(JournalKind::Console, top);
        }
    }

    pub(crate) fn console_journal_snapshot(&self, top: &str) -> (bool, u64, usize, Vec<Value>) {
        self.control_connection()
            .map(|pipe| pipe.journal_snapshot(JournalKind::Console, top))
            .unwrap_or((false, 0, 0, Vec::new()))
    }

    pub(crate) fn start_download_journal(&self, top: &str, max_events: usize) {
        if let Ok(pipe) = self.control_connection() {
            pipe.start_journal(JournalKind::Download, top, max_events);
        }
    }

    pub(crate) fn stop_download_journal(&self, top: &str) {
        if let Ok(pipe) = self.control_connection() {
            pipe.stop_journal(JournalKind::Download, top);
        }
    }

    pub(crate) fn clear_download_journal(&self, top: &str) {
        if let Ok(pipe) = self.control_connection() {
            pipe.clear_journal(JournalKind::Download, top);
        }
    }

    pub(crate) fn download_journal_snapshot(&self, top: &str) -> (bool, u64, usize, Vec<Value>) {
        self.control_connection()
            .map(|pipe| pipe.journal_snapshot(JournalKind::Download, top))
            .unwrap_or((false, 0, 0, Vec::new()))
    }

    pub(crate) fn record_network_check(&self, result: Value) {
        self.with_launched(|launched| launched.network.record(result));
    }

    pub(crate) fn diagnostics(&self) -> Value {
        self.with_launched(|launched| {
        let browser_pid = launched.child.id();
        let capsule_pid = launched.capsule.as_ref().and_then(RenderCapsule::pid);
        let mut resources = launched
            .cgroup
            .as_ref()
            .map(|cgroup| {
                cgroup
                    .snapshot(browser_pid)
                    .unwrap_or_else(|error| json!({"limited": true, "error": error}))
            })
            .unwrap_or_else(|| json!({"limited": false}));
        if let Some(pid) = capsule_pid {
            let member = resources
                .get("processes")
                .and_then(Value::as_array)
                .is_some_and(|processes| processes.contains(&Value::from(pid)));
            resources["capsuleMember"] = Value::Bool(member);
        }
        json!({
            "browserPid": browser_pid,
            "capsulePid": capsule_pid,
            "bidiEndpoint": launched.websocket_endpoint.as_deref(),
            "capsuleTcpListeners": capsule_pid.map(tcp_listener_count).unwrap_or_default(),
            "engineTransport": launched.transport.as_str(),
            "pipe": launched.transport == EngineTransport::Pipe,
            "network": launched.network.diagnostics(),
            "renderMode": launched.render_mode.as_str(),
            "resources": resources,
            "tcpListeners": browser_pid.map(tcp_listener_count).unwrap_or_default(),
            "windowCalibration": launched.window_calibration.lock().map(|value| value.clone()).unwrap_or_else(|_| json!({"error": "lock poisoned"})),
        })
        }).unwrap_or_else(|| json!({"closed": true}))
    }

    pub(crate) async fn close(&self) -> Result<(), String> {
        let launched = self
            .launched
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .take();
        match launched {
            Some(launched) => launched.close().await,
            None => Ok(()),
        }
    }
}
#[cfg(test)]
mod cause_tests {
    use super::*;

    #[test]
    fn causes_are_spelled_as_the_contract_lists_them() {
        assert_eq!(
            LaunchCause::ALL.map(LaunchCause::as_str),
            [
                "engine_missing",
                "profile_path_symlink",
                "profile_mode",
                "profile_owner",
                "profile_in_use",
                "engine_spawn",
                "engine_exited",
                "engine_profile_locked",
                "bidi_timeout",
                "bidi_error",
                "embed_ready_timeout",
                "already_started",
                "bad_request",
                "other",
            ]
        );
    }

    #[test]
    fn a_launch_error_reads_as_its_message_and_detail() {
        let error = LaunchError::new(LaunchCause::ProfileInUse, "profile in use: /p")
            .with_detail("holder_pid=7 holder_alive=true");
        assert_eq!(
            String::from(error),
            "profile in use: /p: holder_pid=7 holder_alive=true"
        );
        let error = LaunchError::from("plain".to_string());
        assert_eq!(error.cause, LaunchCause::Other);
        assert_eq!(String::from(error), "plain");
    }

    #[test]
    fn each_wait_is_its_budget_or_the_time_left() {
        let now = Instant::now();
        let step = Duration::from_secs(15);
        assert_eq!(budget(step, None, now), step);
        assert_eq!(budget(step, Some(now + Duration::from_secs(60)), now), step);
        assert_eq!(
            budget(step, Some(now + Duration::from_secs(4)), now),
            Duration::from_secs(4)
        );
        assert_eq!(
            budget(step, Some(now), now + Duration::from_secs(1)),
            Duration::ZERO
        );
    }

    #[test]
    fn an_exit_detail_keeps_the_status_and_the_end_of_stderr() {
        assert_eq!(
            exit_detail("exit status: 1", "  first\nlast\n"),
            "status=exit status: 1 stderr=first\nlast"
        );
        let long = format!("{}é{}", "a".repeat(3000), "the reason");
        let detail = exit_detail("signal: 9 (SIGKILL)", &long);
        assert!(detail.len() <= DETAIL_LIMIT);
        assert!(detail.starts_with("status=signal: 9 (SIGKILL) stderr="));
        assert!(detail.ends_with("the reason"));
    }
}
