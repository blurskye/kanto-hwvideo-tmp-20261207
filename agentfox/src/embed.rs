//! `agentfox embed`: the browser behind an embedding host's browser panel.
//!
//! On Linux the host (Kanto) starts `cage -- agentfox embed` inside a private
//! headless compositor; on Windows and macOS it starts `agentfox embed` itself
//! with AGENTFOX_EMBEDDED_WINDOW=1 and the engine's own window sits in its
//! panel. Either way it speaks JSON lines on stdio: first a hello line
//! `{hello: {version, pid}}` from here, then requests `{id, op, ...}`, replies
//! `{id, ok, result}` or `{id, ok: false, error, cause, detail}`, and
//! unsolicited events `{event, ...}`.
//! One headed AgentFox session runs in that compositor. The engine itself
//! streams the window picture to the host over `AGENTFOX_VIDEO_SOCKET`
//! (engine patch 0023), so this helper reports tab state and runs the agent's
//! page commands. A person's live input does not come through here: the host
//! drives the compositor's own pointer and keyboard. Nothing here adds
//! page-visible state: agent input goes through WebDriver BiDi, and page reads
//! run in AgentFox's internal sandbox.

use std::collections::{BTreeSet, HashMap};
use std::io::{BufRead as _, Write as _};
#[cfg(unix)]
use std::os::fd::FromRawFd as _;
use std::path::{Component, Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde_json::{json, Value};
use tokio::sync::{broadcast, mpsc, watch, Notify, OnceCell};

use crate::bidi::{
    budget, elapsed_ms, internal_target, BidiConnection, LaunchCause, LaunchError, CLOSE_BUDGET,
    DETAIL_LIMIT, STARTUP_CALL_BUDGET,
};
use crate::browser::{BrowserSessionRegistry, LOCAL_SESSION_OWNER};
use crate::errors::DaemonError;

/// The protocol's version, in the hello line.
const PROTOCOL_VERSION: u32 = 1;
const SESSION: &str = "kanto";
const MAX_TABS: usize = 8;
const MAX_URL: usize = 2048;
const TITLE_LIMIT: usize = 512;
const ICON_LIMIT: usize = 48 * 1024;
const SELECTION_BYTES: usize = 4096;
const SNAPSHOT_LIMIT: usize = 32 * 1024;
const MAX_FRAME_DATA: usize = 2 * 1024 * 1024;
const MAX_SCREENSHOT_BYTES: usize = 16 * 1024 * 1024;
const MAX_CHOSEN_FILES: usize = 16;
const ERROR_LIMIT: usize = 400;
const QUEUE: usize = 128;
/// Rows of page, in CSS pixels, painted past the viewport's top and bottom so a viewer
/// can move its picture ahead of the engine while a wheel scroll is under way.
const OVERSCAN: u32 = 96;
/// The most rows past each edge the overscan op takes, in CSS pixels.
const MAX_OVERSCAN: u32 = 512;
const MIN_VIEWPORT: (u32, u32) = (320, 240);
const MAX_VIEWPORT: (u32, u32) = (2560, 1600);
const DEFAULT_VIEWPORT: (u32, u32) = (1280, 800);
const ACTION_TIMEOUT_MS: u64 = 10_000;
const CALL_TIMEOUT: Duration = Duration::from_secs(5);
const NAVIGATION_TIMEOUT: Duration = Duration::from_secs(30);
const READY_TIMEOUT: Duration = Duration::from_secs(3);
/// Two more display frames after the page fills the window, so the next
/// streamed picture is the resized one.
const READY_SETTLE: Duration = Duration::from_millis(34);
const STATE_DELAY: Duration = Duration::from_millis(16);
const PICTURE_QUALITY: f64 = 0.6;
const PICTURE_INTERVAL: Duration = Duration::from_millis(100);
const PICTURE_INTERVAL_LIVE: Duration = Duration::from_secs(1);
/// How far past the host's deadline the open may run to report its own timeout.
const DEADLINE_GRACE: Duration = Duration::from_millis(500);
/// Tries at sizing the browser window on Windows and macOS.
const FIT_PASSES: usize = 5;
/// For the window manager to apply a size and the page to lay out again.
const FIT_SETTLE: Duration = Duration::from_millis(100);
/// The largest window the fit asks for, in CSS pixels.
const MAX_WINDOW: u32 = 16_384;
const EVENTS: &[&str] = &[
    "agentfox:view.changed",
    "browsingContext.contextCreated",
    "browsingContext.contextDestroyed",
    "browsingContext.navigationStarted",
    "browsingContext.load",
    "browsingContext.downloadWillBegin",
    "browsingContext.downloadEnd",
    "input.fileDialogOpened",
];

type Res<T> = Result<T, String>;

pub fn run() -> ExitCode {
    let mut protocol = match protocol_stdout() {
        Ok(file) => file,
        Err(error) => {
            eprintln!("agentfox embed: protocol output: {error}");
            return ExitCode::FAILURE;
        }
    };
    // The host waits for this line before it sends anything.
    if let Err(error) = protocol
        .write_all(hello().as_bytes())
        .and_then(|()| protocol.flush())
    {
        eprintln!("agentfox embed: protocol output: {error}");
        return ExitCode::FAILURE;
    }
    let (lines, mut outgoing) = mpsc::channel::<String>(QUEUE);
    let writer = std::thread::spawn(move || {
        let mut protocol = std::io::BufWriter::new(protocol);
        while let Some(line) = outgoing.blocking_recv() {
            if protocol
                .write_all(line.as_bytes())
                .and_then(|()| protocol.flush())
                .is_err()
            {
                break;
            }
        }
    });
    let (requests, inbox) = mpsc::channel::<String>(QUEUE);
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            if requests.blocking_send(line).is_err() {
                break;
            }
        }
    });
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("agentfox embed: runtime: {error}");
            return ExitCode::FAILURE;
        }
    };
    let output = Output {
        lines,
        dropped: Arc::new(AtomicU64::new(0)),
    };
    let failure = runtime.block_on(serve(output, inbox));
    runtime.shutdown_timeout(Duration::from_secs(2));
    let _ = writer.join();
    match failure {
        None => ExitCode::SUCCESS,
        Some(error) => {
            eprintln!("agentfox embed: {error}");
            ExitCode::FAILURE
        }
    }
}

fn hello() -> String {
    line(&json!({"hello": {"version": PROTOCOL_VERSION, "pid": std::process::id()}}))
}

/// Keep fd 1 for the protocol only; anything else printing to stdout goes to stderr.
#[cfg(unix)]
fn protocol_stdout() -> std::io::Result<std::fs::File> {
    let fd = unsafe { libc::fcntl(1, libc::F_DUPFD_CLOEXEC, 3) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    if unsafe { libc::dup2(2, 1) } < 0 {
        let error = std::io::Error::last_os_error();
        unsafe { libc::close(fd) };
        return Err(error);
    }
    Ok(unsafe { std::fs::File::from_raw_fd(fd) })
}

/// Keep a copy of the stdout handle for the protocol only; the process's
/// standard output becomes its standard error, so other prints go there.
#[cfg(windows)]
fn protocol_stdout() -> std::io::Result<std::fs::File> {
    use std::os::windows::io::AsHandle as _;
    use windows_sys::Win32::System::Console::{
        GetStdHandle, SetStdHandle, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE,
    };
    let protocol = std::io::stdout().as_handle().try_clone_to_owned()?;
    if unsafe { SetStdHandle(STD_OUTPUT_HANDLE, GetStdHandle(STD_ERROR_HANDLE)) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(std::fs::File::from(protocol))
}

#[derive(Clone)]
struct Output {
    lines: mpsc::Sender<String>,
    dropped: Arc<AtomicU64>,
}

impl Output {
    /// Replies and state are never dropped.
    async fn send(&self, value: Value) {
        let _ = self.lines.send(line(&value)).await;
    }

    /// Pictures never wait: a full queue drops them, and the next delivered
    /// picture says how many were lost.
    fn picture(&self, mut value: Value) {
        let dropped = self.dropped.swap(0, Ordering::AcqRel);
        if dropped > 0 {
            value["dropped"] = json!(dropped);
        }
        if self.lines.try_send(line(&value)).is_err() {
            self.dropped.fetch_add(dropped + 1, Ordering::AcqRel);
        }
    }
}

fn line(value: &Value) -> String {
    let mut text = serde_json::to_string(value).unwrap_or_else(|_| "{}".into());
    text.push('\n');
    text
}

async fn serve(output: Output, mut inbox: mpsc::Receiver<String>) -> Option<String> {
    let embed = Arc::new(Embed::new(output.clone()));
    let (commands, command_queue) = mpsc::channel::<Value>(QUEUE);
    let worker = tokio::spawn(answer(embed.clone(), command_queue));
    let mut closing = None;
    let failure = loop {
        tokio::select! {
            line = inbox.recv() => {
                let Some(line) = line else { break None };
                let Ok(request @ Value::Object(_)) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                if request.get("op").and_then(Value::as_str) == Some("close") {
                    closing = Some(request);
                    break None;
                }
                if commands.try_send(request).is_err() {
                    break Some("The browser could not keep up with requests.".to_string());
                }
            }
            () = embed.gone.notified() => {
                break Some("The browser closed.".to_string());
            }
        }
    };
    worker.abort();
    embed.close().await;
    if let Some(request) = closing {
        output
            .send(json!({"id": request.get("id"), "ok": true, "result": {}}))
            .await;
    }
    failure
}

async fn answer(embed: Arc<Embed>, mut queue: mpsc::Receiver<Value>) {
    while let Some(request) = queue.recv().await {
        let result = embed.dispatch(&request).await;
        let Some(id) = request.get("id") else {
            if let Err(failure) = &result {
                eprintln!("agentfox embed: {}", bounded(&failure.error));
            }
            continue;
        };
        let reply = match &result {
            Ok(result) => json!({"id": id, "ok": true, "result": result}),
            Err(failure) => failure.reply(id),
        };
        embed.output.send(reply).await;
    }
}

fn bounded(message: &str) -> String {
    let message = if message.is_empty() {
        "The browser failed."
    } else {
        message
    };
    prefix(message, ERROR_LIMIT)
}

fn prefix(text: &str, limit: usize) -> String {
    text[..text.floor_char_boundary(limit)].to_string()
}

/// The last DETAIL_LIMIT bytes: a stderr tail says why at its end.
fn bounded_detail(detail: &str) -> &str {
    &detail[detail.ceil_char_boundary(detail.len().saturating_sub(DETAIL_LIMIT))..]
}

/// A failed request: the short text the host may show, the cause it matches on
/// (contract C1) and the detail behind it.
#[derive(Debug)]
struct Failure {
    cause: LaunchCause,
    error: String,
    detail: String,
}

impl Failure {
    fn new(cause: LaunchCause, error: impl Into<String>) -> Self {
        Self {
            cause,
            error: error.into(),
            detail: String::new(),
        }
    }

    fn bad_request(error: impl Into<String>) -> Self {
        Self::new(LaunchCause::BadRequest, error)
    }

    fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = detail.into();
        self
    }

    /// The registry carries a launch's cause and detail in the error's details.
    fn from_daemon(error: &DaemonError) -> Self {
        let details = error.details.as_ref();
        let cause = details
            .and_then(|details| details["cause"].as_str())
            .and_then(LaunchCause::named)
            .unwrap_or(LaunchCause::Other);
        let detail = details
            .and_then(|details| details["detail"].as_str())
            .unwrap_or("");
        Self::new(cause, error.message.clone()).with_detail(detail)
    }

    fn reply(&self, id: &Value) -> Value {
        json!({
            "id": id,
            "ok": false,
            "error": bounded(&self.error),
            "cause": self.cause.as_str(),
            "detail": bounded_detail(&self.detail),
        })
    }
}

impl From<String> for Failure {
    fn from(error: String) -> Self {
        Self::new(LaunchCause::Other, error)
    }
}

impl From<LaunchError> for Failure {
    fn from(error: LaunchError) -> Self {
        Self::new(error.cause, error.message).with_detail(error.detail)
    }
}

/// The launch step (contract C4) a failed open stopped at, by its cause.
fn step_for(cause: LaunchCause) -> &'static str {
    match cause {
        LaunchCause::ProfilePathSymlink
        | LaunchCause::ProfileMode
        | LaunchCause::ProfileOwner
        | LaunchCause::ProfileInUse
        | LaunchCause::EngineProfileLocked => "profile",
        LaunchCause::EngineMissing | LaunchCause::EngineSpawn | LaunchCause::EngineExited => {
            "engine"
        }
        LaunchCause::BidiTimeout | LaunchCause::BidiError => "bidi",
        LaunchCause::EmbedReadyTimeout => "embed_ready",
        LaunchCause::AlreadyStarted | LaunchCause::BadRequest | LaunchCause::Other => "helper",
    }
}

/// When this start must be done: now plus the time left the host sends.
fn start_deadline(request: &Value, now: Instant) -> Result<Option<Instant>, Failure> {
    match request.get("deadline_ms") {
        None | Some(Value::Null) => Ok(None),
        Some(value) => {
            let left = value.as_u64().ok_or_else(|| {
                Failure::bad_request("The deadline must be a whole number of milliseconds.")
            })?;
            Ok(now.checked_add(Duration::from_millis(left)))
        }
    }
}

/// One call that readies the browser, given its budget or the time left.
async fn ready_call(
    conn: &BidiConnection,
    method: &str,
    params: Value,
    deadline: Option<Instant>,
) -> Result<Value, Failure> {
    let wait = budget(STARTUP_CALL_BUDGET, deadline, Instant::now());
    match tokio::time::timeout(wait, conn.call(method, params)).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(error)) => Err(Failure::new(
            LaunchCause::BidiError,
            "The browser did not get ready.",
        )
        .with_detail(format!("method={method} error={error}"))),
        Err(_) => Err(Failure::new(
            LaunchCause::EmbedReadyTimeout,
            "The browser did not get ready in time.",
        )
        .with_detail(format!("method={method} waited_ms={}", wait.as_millis()))),
    }
}

/// Closes every browser the registry runs, in at most CLOSE_BUDGET; what still
/// runs then is killed as the registry's handles drop.
async fn close_registry(registry: &BrowserSessionRegistry) {
    let started = Instant::now();
    match tokio::time::timeout(CLOSE_BUDGET, registry.close_all()).await {
        Ok(Ok(_)) => {}
        Ok(Err(error)) => eprintln!("agentfox embed: close: {error}"),
        Err(_) => eprintln!(
            "agentfox embed: browser close forced after {} ms",
            elapsed_ms(started)
        ),
    }
}

struct Browser {
    registry: Arc<BrowserSessionRegistry>,
    conn: BidiConnection,
    screenshots: PathBuf,
    /// Where the hosts this embedder set apart from the ad blocking level are listed, so
    /// a site forgotten while the browser was closed is cleared on the next start.
    adblock_sites: PathBuf,
}

#[derive(Default)]
struct View {
    viewport: (u32, u32),
    scale: u32,
    /// The window's real device scale where the engine has its own window
    /// (Windows, macOS); the host's scale applies on Linux.
    dpr: Option<f64>,
    ids: HashMap<String, u32>,
    next_tab: u32,
    openers: HashMap<String, u32>,
    /// The selected tab of the front window at the last state read.
    active: Option<String>,
    chooser: Option<Chooser>,
    /// Running downloads by BiDi navigation id.
    downloads: HashMap<String, Download>,
    media_active: bool,
}

impl View {
    fn id_for(&mut self, context: &str) -> u32 {
        if let Some(id) = self.ids.get(context) {
            return *id;
        }
        self.next_tab += 1;
        self.ids.insert(context.to_string(), self.next_tab);
        self.next_tab
    }

    fn context_for(&self, id: u32) -> Option<String> {
        self.ids
            .iter()
            .find_map(|(context, value)| (*value == id).then(|| context.clone()))
    }
}

struct Chooser {
    key: String,
    context: String,
    element: Option<Value>,
    multiple: bool,
}

struct Download {
    key: String,
    url: String,
}

struct Embed {
    output: Output,
    /// The engine shows its own window in the host's panel (Windows, macOS).
    embedded_window: bool,
    browser: OnceCell<Browser>,
    view: StdMutex<View>,
    /// Whether fallback pictures are wanted.
    pictures: watch::Sender<bool>,
    dirty: Notify,
    gone: Notify,
    tasks: StdMutex<Vec<tokio::task::JoinHandle<()>>>,
}

impl Embed {
    fn new(output: Output) -> Self {
        Self {
            output,
            embedded_window: std::env::var_os("AGENTFOX_EMBEDDED_WINDOW")
                .is_some_and(|value| value == "1"),
            browser: OnceCell::new(),
            view: StdMutex::new(View {
                viewport: DEFAULT_VIEWPORT,
                scale: 1,
                ..View::default()
            }),
            pictures: watch::channel(false).0,
            dirty: Notify::new(),
            gone: Notify::new(),
            tasks: StdMutex::new(Vec::new()),
        }
    }

    fn view(&self) -> std::sync::MutexGuard<'_, View> {
        self.view
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    fn browser(&self) -> Res<&Browser> {
        self.browser
            .get()
            .ok_or_else(|| "The browser has not started.".to_string())
    }

    async fn dispatch(self: &Arc<Self>, request: &Value) -> Result<Value, Failure> {
        let op = request.get("op").and_then(Value::as_str).unwrap_or("");
        if op == "start" {
            return self.start(request).await;
        }
        self.browser()?;
        let result = match op {
            "live" => self.live(request).await,
            "navigate" => self.navigate(request).await,
            "traverse_history" => self.traverse_history(request).await,
            "read_selection" => self.read_selection(request).await,
            "tabs" => self.state().await,
            // The compositor gives the window focus; inside it, the page takes the keys.
            "focus" => {
                if request["focused"] == true {
                    if let Ok(context) = self.active() {
                        self.focus_page(&context).await;
                    }
                }
                self.state().await
            }
            "snapshot" => self.snapshot().await,
            "screenshot" => self.screenshot(request).await,
            "click" => {
                let selector = text(request, "selector")?;
                self.agent(
                    "click",
                    json!({"selector": selector, "timeout_ms": ACTION_TIMEOUT_MS}),
                )
                .await?;
                self.state().await
            }
            "fill" => {
                let selector = text(request, "selector")?;
                let value = text(request, "text")?;
                self.agent("fill", json!({"selector": selector, "text": value}))
                    .await?;
                self.state().await
            }
            "type" => {
                let value = text(request, "text")?;
                self.agent("keyboard", json!({"action": "type", "text": value}))
                    .await?;
                self.state().await
            }
            "press" => self.press(request).await,
            "click_at" => self.click_at(request).await,
            "wheel" => self.wheel(request).await,
            "select_tab" => self.select_tab(request).await,
            "mute_tab" => self.mute_tab(request).await,
            "new_tab" => self.new_tab(request).await,
            "close_tab" => self.close_tab(request).await,
            "adblock" => self.adblock(request).await,
            "overscan" => self.overscan(request).await,
            "adblock_settings" => self.adblock_settings(request).await,
            "resize" => self.resize(request).await,
            "download_cancel" => self.cancel_download(request).await,
            "choose_files" => self.choose_files(request).await,
            _ => return Err(Failure::bad_request("Unknown browser operation.")),
        };
        result.map_err(Failure::from)
    }

    async fn start(self: &Arc<Self>, request: &Value) -> Result<Value, Failure> {
        let started = Instant::now();
        if self.browser.initialized() {
            return Err(Failure::new(
                LaunchCause::AlreadyStarted,
                "The browser has already started.",
            ));
        }
        let deadline = start_deadline(request, started)?;
        let profile_root = absolute(request, "profile_root").map_err(Failure::bad_request)?;
        let profile_dir = absolute(request, "profile_dir").map_err(Failure::bad_request)?;
        let walk = Instant::now();
        let profile = crate::bidi::profile_below_root(&profile_root, &profile_dir)
            .map_err(|error| launch_failed(started, error.into()))?;
        let walk_ms = elapsed_ms(walk);
        let downloads = absolute(request, "downloads_dir").map_err(Failure::bad_request)?;
        let screenshots = absolute(request, "screenshots_dir").map_err(Failure::bad_request)?;
        let engine = std::env::var_os("AGENTFOX_ENGINE_BROWSER").map(PathBuf::from);
        if !engine.as_deref().is_some_and(Path::is_file) {
            let program = engine.map_or_else(
                || "AGENTFOX_ENGINE_BROWSER is not set".to_string(),
                |path| path.display().to_string(),
            );
            let missing = Failure::new(
                LaunchCause::EngineMissing,
                "The AgentFox browser is not installed.",
            )
            .with_detail(format!("program={program}"));
            return Err(launch_failed(started, missing));
        }
        // The registry checks its folders strictly, so it gets their real
        // spelling: a home under a linked folder is still the person's own.
        let parent = screenshots
            .parent()
            .ok_or_else(|| Failure::bad_request("The screenshot directory has no parent."))?;
        let root = crate::sys::real_path(parent)
            .unwrap_or_else(|_| parent.to_path_buf())
            .join("agentfox");
        let adblock = match request
            .get("adblock")
            .and_then(Value::as_str)
            .unwrap_or("off")
        {
            level @ ("off" | "standard" | "aggressive") => level,
            _ => return Err(Failure::bad_request("Unknown ad blocking level.")),
        };
        let mut registry = BrowserSessionRegistry::from_env(root)?;
        if request.get("adblock_dir").is_some() {
            registry = registry.with_adblock_cache(
                absolute(request, "adblock_dir").map_err(Failure::bad_request)?,
            );
        }
        if let Some(lists) = request
            .get("adblock_lists")
            .filter(|lists| !lists.is_null())
        {
            registry = registry
                .with_adblock_lists(filter_sources(lists).map_err(Failure::bad_request)?)
                .map_err(|_| Failure::bad_request("The filter lists are not valid."))?;
        }
        if let Some(deadline) = deadline {
            registry = registry.with_launch_deadline(deadline);
        }
        let registry = Arc::new(registry);
        let launch = json!({
            "action": "open",
            "launch_options": {"user_data_dir": profile, "headless": false, "adblock": adblock},
        });
        let invocation = crate::capabilities::prepare_native_invocation("session", &launch)
            .map_err(Failure::bad_request)?;
        let opening = Instant::now();
        let open =
            registry.execute_admitted_for(LOCAL_SESSION_OWNER, SESSION, "session", invocation);
        // Every wait inside the open is cut to the deadline already; this only
        // catches a part that has none.
        let opened = match deadline {
            Some(deadline) => {
                let wait = deadline.saturating_duration_since(Instant::now()) + DEADLINE_GRACE;
                match tokio::time::timeout(wait, open).await {
                    Ok(opened) => opened.map_err(|error| Failure::from_daemon(&error)),
                    Err(_) => Err(Failure::new(
                        LaunchCause::BidiTimeout,
                        "The browser did not start in time.",
                    )
                    .with_detail(format!("waited_ms={}", elapsed_ms(opening)))),
                }
            }
            None => open.await.map_err(|error| Failure::from_daemon(&error)),
        };
        if let Err(failure) = opened {
            close_registry(&registry).await;
            return Err(launch_failed(started, failure));
        }
        let open_ms = elapsed_ms(opening);
        let (conn, launch) = match tokio::try_join!(
            registry.connection_for(LOCAL_SESSION_OWNER, SESSION),
            registry.launch_steps(LOCAL_SESSION_OWNER, SESSION),
        ) {
            Ok(found) => found,
            Err(error) => {
                close_registry(&registry).await;
                return Err(launch_failed(started, Failure::from_daemon(&error)));
            }
        };
        let readying = Instant::now();
        let receiver = conn.subscribe_events();
        let ready = async {
            ready_call(
                &conn,
                "session.subscribe",
                json!({"events": EVENTS}),
                deadline,
            )
            .await?;
            ready_call(&conn, "agentfox:view.watch", json!({}), deadline).await?;
            // An engine without overscan still serves pictures; viewers then just
            // don't move theirs ahead. A host compositing layers gets the page past
            // the screen in the tiles, sized by Gecko's own displayport.
            if !crate::net::layers_requested() {
                let margin = json!({"margin": OVERSCAN});
                if let Err(failure) =
                    ready_call(&conn, "agentfox:view.overscan", margin, deadline).await
                {
                    eprintln!(
                        "agentfox embed: overscan: {} {}",
                        failure.error, failure.detail
                    );
                }
            }
            ready_call(
                &conn,
                "browser.setDownloadBehavior",
                json!({"downloadBehavior": {"type": "allowed", "destinationFolder": downloads}}),
                deadline,
            )
            .await?;
            Ok::<_, Failure>(())
        };
        if let Err(failure) = ready.await {
            close_registry(&registry).await;
            return Err(launch_failed(started, failure));
        }
        let steps = json!({
            "profile_ms": walk_ms.saturating_add(launch.profile_ms),
            "engine_ms": launch.engine_ms,
            "bidi_ms": open_ms.saturating_sub(launch.profile_ms.saturating_add(launch.engine_ms)),
            "ready_ms": elapsed_ms(readying),
        });
        eprintln!(
            "agentfox embed: browser started profile_ms={} engine_ms={} bidi_ms={} ready_ms={}",
            steps["profile_ms"], steps["engine_ms"], steps["bidi_ms"], steps["ready_ms"],
        );
        let browser = Browser {
            registry,
            conn,
            screenshots,
            adblock_sites: profile.join("kanto-adblock-sites.json"),
        };
        if self.browser.set(browser).is_err() {
            return Err(Failure::new(
                LaunchCause::AlreadyStarted,
                "The browser has already started.",
            ));
        }
        // The owner's rules and sites. A rule the engine refuses never stops the browser.
        if let Err(error) = self.adblock_rules_and_sites(request).await {
            eprintln!("agentfox embed: ad blocking: {error}");
        }
        {
            let mut tasks = self
                .tasks
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            tasks.push(tokio::spawn(self.clone().events(receiver)));
            tasks.push(tokio::spawn(self.clone().announce()));
            tasks.push(tokio::spawn(self.clone().fallback_pictures()));
        }
        let mut state = self.state().await?;
        state["steps"] = steps;
        Ok(state)
    }

    async fn close(&self) {
        let tasks: Vec<_> = self
            .tasks
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .drain(..)
            .collect();
        for task in tasks {
            task.abort();
        }
        if let Some(browser) = self.browser.get() {
            close_registry(&browser.registry).await;
        }
    }

    /// Runs one AgentFox command on the tab the person sees.
    async fn agent(&self, command: &str, payload: Value) -> Res<Value> {
        let browser = self.browser()?;
        let active = self.view().active.clone();
        if let Some(context) = active {
            self.command(browser, "tab-switch", json!({"target": context}))
                .await?;
        }
        self.command(browser, command, payload).await
    }

    async fn command(&self, browser: &Browser, command: &str, payload: Value) -> Res<Value> {
        let invocation = crate::capabilities::prepare_native_invocation(command, &payload)?;
        browser
            .registry
            .execute_admitted_for(LOCAL_SESSION_OWNER, SESSION, command, invocation)
            .await
            .map_err(|error| error.to_string())
    }

    async fn raw_state(&self) -> Res<Value> {
        call(&self.browser()?.conn, "agentfox:view.state", json!({})).await
    }

    async fn state(&self) -> Res<Value> {
        let raw = self.raw_state().await?;
        Ok(self.state_from(&raw))
    }

    fn state_from(&self, raw: &Value) -> Value {
        let mut view = self.view();
        let mut tabs = Vec::new();
        let mut active = None;
        for tab in raw["tabs"].as_array().into_iter().flatten() {
            let Some(context) = tab["context"].as_str() else {
                continue;
            };
            if tabs.len() >= MAX_TABS {
                break;
            }
            let id = view.id_for(context);
            let selected = tab["selected"] == true && active.is_none();
            let icon = tab["icon"]
                .as_str()
                .filter(|icon| icon.starts_with("data:image/") && icon.len() <= ICON_LIMIT);
            let mut entry = json!({
                "id": id,
                "url": prefix(tab["url"].as_str().unwrap_or(""), MAX_URL),
                "title": prefix(tab["title"].as_str().unwrap_or(""), TITLE_LIMIT),
                "active": selected,
                "opener": view.openers.get(context),
                "icon": icon,
                "loading": tab["busy"] == true,
                "audible": tab["audible"] == true,
                "muted": tab["muted"] == true,
            });
            if selected {
                active = Some(context.to_string());
                for (from, to) in [
                    ("canGoBack", "can_go_back"),
                    ("canGoForward", "can_go_forward"),
                ] {
                    if let Some(value) = tab[from].as_bool() {
                        entry[to] = json!(value);
                    }
                }
            }
            tabs.push(entry);
        }
        view.active = active;
        if self.embedded_window {
            view.dpr = page_scale(&raw["page"]);
        }
        let (url, title) = tabs
            .iter()
            .find(|tab| tab["active"] == true)
            .map(|tab| (tab["url"].clone(), tab["title"].clone()))
            .unwrap_or_else(|| (json!("about:blank"), json!("")));
        json!({
            "url": url,
            "title": title,
            "tabs": tabs,
            "viewport_width": view.viewport.0,
            "viewport_height": view.viewport.1,
            // Where the page sits in the streamed window picture, in device pixels.
            "page": raw["page"],
        })
    }

    fn active(&self) -> Res<String> {
        self.view()
            .active
            .clone()
            .ok_or_else(|| "No tab is open.".to_string())
    }

    fn active_id(&self) -> Option<u32> {
        let view = self.view();
        let context = view.active.as_ref()?;
        view.ids.get(context).copied()
    }

    /// The tab named by `request.tab`, which must be the one on screen.
    fn on_screen(&self, request: &Value) -> Res<String> {
        let context = self.active()?;
        match request.get("tab") {
            None | Some(Value::Null) => Ok(context),
            Some(tab) if tab.as_u64().map(|tab| tab as u32) == self.active_id() => Ok(context),
            Some(_) => Err("That tab is no longer open on screen.".into()),
        }
    }

    fn tab_context(&self, request: &Value) -> Res<String> {
        let id = request
            .get("tab")
            .and_then(Value::as_u64)
            .and_then(|id| u32::try_from(id).ok())
            .ok_or("That tab is not open.")?;
        self.view()
            .context_for(id)
            .ok_or_else(|| "That tab is not open.".to_string())
    }

    async fn events(self: Arc<Self>, mut receiver: broadcast::Receiver<Value>) {
        loop {
            match receiver.recv().await {
                Ok(packet) => self.on_event(&packet).await,
                Err(broadcast::error::RecvError::Lagged(_)) => self.dirty.notify_one(),
                Err(broadcast::error::RecvError::Closed) => {
                    self.gone.notify_one();
                    return;
                }
            }
        }
    }

    async fn on_event(self: &Arc<Self>, packet: &Value) {
        let params = &packet["params"];
        let context = params["context"].as_str().unwrap_or("");
        match packet["method"].as_str().unwrap_or("") {
            "agentfox:view.changed" | "browsingContext.load" => self.dirty.notify_one(),
            "browsingContext.navigationStarted" => {
                self.revoke_chooser(Some(context)).await;
                self.dirty.notify_one();
            }
            "browsingContext.contextCreated" if params["parent"].is_null() => {
                let excess = {
                    let mut view = self.view();
                    if view.ids.len() >= MAX_TABS && !view.ids.contains_key(context) {
                        true
                    } else {
                        view.id_for(context);
                        if let Some(opener) = params["originalOpener"]
                            .as_str()
                            .and_then(|opener| view.ids.get(opener).copied())
                        {
                            view.openers.insert(context.to_string(), opener);
                        }
                        false
                    }
                };
                if excess {
                    if let Ok(browser) = self.browser() {
                        let _ = call(
                            &browser.conn,
                            "browsingContext.close",
                            json!({"context": context}),
                        )
                        .await;
                    }
                }
                self.dirty.notify_one();
            }
            "browsingContext.contextDestroyed" if params["parent"].is_null() => {
                {
                    let mut view = self.view();
                    view.ids.remove(context);
                    view.openers.remove(context);
                }
                self.revoke_chooser(Some(context)).await;
                self.dirty.notify_one();
            }
            "input.fileDialogOpened" => self.offer_chooser(params).await,
            "browsingContext.downloadWillBegin" => {
                let key = crate::page::uuid4();
                let name = prefix(
                    params["suggestedFilename"].as_str().unwrap_or("download"),
                    TITLE_LIMIT,
                );
                let download = Download {
                    key: key.clone(),
                    url: params["url"].as_str().unwrap_or("").to_string(),
                };
                self.view().downloads.insert(download_id(params), download);
                self.output
                    .send(json!({"event": "download_started", "key": key, "name": name}))
                    .await;
            }
            "browsingContext.downloadEnd" => {
                let download = self.view().downloads.remove(&download_id(params));
                let Some(download) = download else {
                    return;
                };
                let basename = params["filepath"]
                    .as_str()
                    .and_then(|path| Path::new(path).file_name())
                    .and_then(|name| name.to_str());
                let event = match (params["status"].as_str(), basename) {
                    (Some("complete"), Some(name)) => json!({
                        "event": "download_finished", "key": download.key, "basename": name,
                    }),
                    (Some("complete"), None) => json!({
                        "event": "download_finished", "key": download.key,
                        "failure": "The download has no file.",
                    }),
                    _ => json!({
                        "event": "download_finished", "key": download.key, "failure": "canceled",
                    }),
                };
                self.output.send(event).await;
            }
            _ => {}
        }
    }

    /// Sends ordered state after a burst of tab changes settles.
    async fn announce(self: Arc<Self>) {
        loop {
            self.dirty.notified().await;
            tokio::time::sleep(STATE_DELAY).await;
            if let Ok(mut state) = self.state().await {
                state["event"] = json!("state");
                self.output.send(state).await;
            }
        }
    }

    /// Still pictures for viewers that can't show the live stream, and for the
    /// moment before the live stream shows the resized page.
    async fn fallback_pictures(self: Arc<Self>) {
        let mut demand = self.pictures.subscribe();
        loop {
            let wanted = *demand.borrow_and_update();
            if !wanted {
                if demand.changed().await.is_err() {
                    return;
                }
                continue;
            }
            let _ = self.picture().await;
            let live = self.view().media_active;
            tokio::time::sleep(if live {
                PICTURE_INTERVAL_LIVE
            } else {
                PICTURE_INTERVAL
            })
            .await;
        }
    }

    async fn picture(&self) -> Res<()> {
        let browser = self.browser()?;
        let context = self.active()?;
        let (viewport, scale, dpr, live) = {
            let view = self.view();
            (
                view.viewport,
                view.scale.max(1),
                view.dpr,
                view.media_active,
            )
        };
        let reply = timed(
            Duration::from_secs(2),
            browser.conn.call(
                "browsingContext.captureScreenshot",
                json!({
                    "context": context,
                    "origin": "viewport",
                    "format": {"type": "image/jpeg", "quality": PICTURE_QUALITY},
                }),
            ),
        )
        .await?;
        let data = reply["data"].as_str().ok_or("no picture")?;
        if data.len() > MAX_FRAME_DATA {
            return Err("picture too large".into());
        }
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(data)
            .map_err(|error| error.to_string())?;
        let (width, height) = jpeg_dimensions(&bytes).ok_or("not a JPEG")?;
        // Label the picture with its own CSS size, never a requested future one.
        // An engine window on Windows and macOS has the display's own scale.
        let (width, height) = match dpr {
            Some(_) => css_size((u64::from(width), u64::from(height)), dpr).unwrap_or((0, 0)),
            None => ((width + scale / 2) / scale, (height + scale / 2) / scale),
        };
        let still_current = {
            let view = self.view();
            view.active.as_deref() == Some(context.as_str())
                && view.viewport == viewport
                && view.scale.max(1) == scale
        };
        if !still_current
            || width == 0
            || height == 0
            || width > MAX_VIEWPORT.0
            || height > MAX_VIEWPORT.1
        {
            return Ok(());
        }
        let Some(tab) = self.active_id() else {
            return Ok(());
        };
        self.output.picture(json!({
            "event": "frame",
            "tab": tab,
            "width": width,
            "height": height,
            "fallback": !live,
            "data": data,
        }));
        Ok(())
    }

    async fn live(&self, request: &Value) -> Res<Value> {
        let active = request["active"] == true;
        let pictures = request["pictures"] == true;
        self.view().media_active = active;
        // Keep refreshing the still picture while the window catches up.
        self.pictures.send_replace(pictures || active);
        let ready = active
            && tokio::time::timeout(READY_TIMEOUT, self.wait_ready())
                .await
                .unwrap_or(false);
        if ready {
            self.pictures.send_replace(pictures);
        }
        let mut state = self.state().await?;
        state["ready"] = json!(ready);
        Ok(state)
    }

    /// True once the selected page fills its area at the size the host set.
    async fn wait_ready(&self) -> bool {
        loop {
            if let Ok(raw) = self.raw_state().await {
                let (viewport, scale) = {
                    let view = self.view();
                    (view.viewport, view.scale)
                };
                let page = &raw["page"];
                let ready = if self.embedded_window {
                    page_css(page).is_some_and(|size| fits(size, viewport, page_scale(page)))
                } else {
                    page["width"].as_u64() == Some(u64::from(viewport.0 * scale))
                        && page["height"].as_u64() == Some(u64::from(viewport.1 * scale))
                };
                if ready {
                    self.state_from(&raw);
                    tokio::time::sleep(READY_SETTLE).await;
                    return true;
                }
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    }

    async fn resize(&self, request: &Value) -> Res<Value> {
        let width = request["width"].as_u64().unwrap_or(0);
        let height = request["height"].as_u64().unwrap_or(0);
        let scale = request["scale"].as_u64().unwrap_or(0);
        if !(u64::from(MIN_VIEWPORT.0)..=u64::from(MAX_VIEWPORT.0)).contains(&width)
            || !(u64::from(MIN_VIEWPORT.1)..=u64::from(MAX_VIEWPORT.1)).contains(&height)
        {
            return Err("That browser size is not supported.".into());
        }
        if !(1..=4).contains(&scale) {
            return Err("Invalid browser scale.".into());
        }
        {
            let mut view = self.view();
            view.viewport = (width as u32, height as u32);
            view.scale = scale as u32;
        }
        if self.embedded_window {
            self.fit_window().await?;
        }
        self.state().await
    }

    /// On Windows and macOS the engine draws in its own window, so the host's
    /// size is the window's: its outer size, set through BiDi in CSS pixels,
    /// grows or shrinks by what the page area still lacks or has over.
    async fn fit_window(&self) -> Res<()> {
        let conn = &self.browser()?.conn;
        let mut pass = 0;
        loop {
            let viewport = self.view().viewport;
            let raw = self.raw_state().await?;
            let page = page_css(&raw["page"]).ok_or("The browser has no page area.")?;
            let windows = call(conn, "browser.getClientWindows", json!({})).await?;
            let (window, outer) = front_window(&windows).ok_or("The browser has no window.")?;
            let Some((width, height)) =
                window_fit(outer, page, viewport).filter(|_| pass < FIT_PASSES)
            else {
                if fits(page, viewport, page_scale(&raw["page"])) {
                    return Ok(());
                }
                return Err(format!(
                    "The browser window could not be sized: its page area is {}x{}, not {}x{}.",
                    page.0, page.1, viewport.0, viewport.1
                ));
            };
            call(
                conn,
                "browser.setClientWindowState",
                json!({"clientWindow": window, "state": "normal", "width": width, "height": height}),
            )
            .await?;
            tokio::time::sleep(FIT_SETTLE).await;
            pass += 1;
        }
    }

    async fn navigate(&self, request: &Value) -> Res<Value> {
        let url = text(request, "url")?;
        let context = match request.get("tab") {
            Some(Value::Null) | None => self.active()?,
            Some(_) => self.tab_context(request)?,
        };
        let wait = if request["wait"] == "commit" {
            "none"
        } else {
            "interactive"
        };
        timed(
            NAVIGATION_TIMEOUT,
            self.browser()?.conn.call(
                "browsingContext.navigate",
                json!({"context": context, "url": url, "wait": wait}),
            ),
        )
        .await?;
        if self.active().ok().as_deref() == Some(context.as_str()) {
            self.focus_page(&context).await;
        }
        self.state().await
    }

    /// Keys go to the page, never to the window's own address bar: the person types
    /// addresses into Kanto's. A blank first tab and a navigation by script leave that
    /// bar focused; selecting the tab again moves focus into its page (engine patch
    /// 0019). Best effort: the page still gets focus from the person's next click.
    async fn focus_page(&self, context: &str) {
        if let Ok(browser) = self.browser() {
            let _ = call(
                &browser.conn,
                "browsingContext.activate",
                json!({"context": context}),
            )
            .await;
        }
    }

    async fn traverse_history(&self, request: &Value) -> Res<Value> {
        let context = self.on_screen(request)?;
        let delta = if request["forward"] == true { 1 } else { -1 };
        let raw = self.raw_state().await?;
        let tab = raw["tabs"]
            .as_array()
            .and_then(|tabs| tabs.iter().find(|tab| tab["context"] == context.as_str()));
        let possible = tab.is_some_and(|tab| {
            tab[if delta > 0 {
                "canGoForward"
            } else {
                "canGoBack"
            }] != false
        });
        if possible {
            call(
                &self.browser()?.conn,
                "browsingContext.traverseHistory",
                json!({"context": context, "delta": delta}),
            )
            .await?;
        }
        self.state().await
    }

    async fn read_selection(&self, request: &Value) -> Res<Value> {
        let context = self.on_screen(request)?;
        // Only the document's highlighted text, not a form field value.
        // Refuse an oversize selection instead of returning a truncated quote.
        let reply = call(
            &self.browser()?.conn,
            "script.callFunction",
            json!({
                "functionDeclaration": "limit => { const text = getSelection()?.toString() ?? ''; return text.length <= limit ? text.toWellFormed() : null; }",
                "arguments": [{"type": "number", "value": SELECTION_BYTES}],
                "awaitPromise": false,
                "target": internal_target(&context),
            }),
        )
        .await?;
        if reply["type"] == "exception" {
            return Err("The page could not read its selection.".into());
        }
        match reply["result"]["value"].as_str() {
            Some(text) if text.len() <= SELECTION_BYTES => Ok(json!({"selection": text})),
            _ => Ok(json!({"selection_too_large": true})),
        }
    }

    async fn snapshot(&self) -> Res<Value> {
        let snapshot = self.agent("snapshot", json!({"compact": true})).await?;
        let mut text = crate::formatting::format_snapshot(&snapshot);
        if text.len() > SNAPSHOT_LIMIT {
            let notice = "\n[truncated]";
            text.truncate(text.floor_char_boundary(SNAPSHOT_LIMIT - notice.len()));
            text.push_str(notice);
        }
        let mut state = self.state().await?;
        state["text"] = json!(text);
        Ok(state)
    }

    async fn screenshot(&self, request: &Value) -> Res<Value> {
        let browser = self.browser()?;
        let path = PathBuf::from(text(request, "path")?);
        if !path.is_absolute()
            || path
                .components()
                .any(|part| matches!(part, Component::ParentDir))
            || path.parent() != Some(browser.screenshots.as_path())
        {
            return Err("Screenshots are saved only in the run's screenshot directory.".into());
        }
        let context = self.active()?;
        let reply = timed(
            NAVIGATION_TIMEOUT,
            browser.conn.call(
                "browsingContext.captureScreenshot",
                json!({"context": context, "origin": "viewport", "format": {"type": "image/png"}}),
            ),
        )
        .await?;
        let data = reply["data"]
            .as_str()
            .ok_or("The browser returned no picture.")?;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(data)
            .map_err(|_| "The browser returned an invalid picture.".to_string())?;
        if bytes.len() > MAX_SCREENSHOT_BYTES {
            return Err("The screenshot is too large.".into());
        }
        let mut file = crate::sys::open_no_follow(
            std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true),
            &path,
        )
        .map_err(|error| format!("Could not save the screenshot: {error}"))?;
        file.write_all(&bytes)
            .map_err(|error| format!("Could not save the screenshot: {error}"))?;
        let mut state = self.state().await?;
        state["bytes"] = json!(bytes.len());
        Ok(state)
    }

    async fn press(&self, request: &Value) -> Res<Value> {
        let key = text(request, "key")?;
        if !self.window_key(&self.active()?, &key).await? {
            self.agent("press", json!({"key": key})).await?;
        }
        self.state().await
    }

    async fn click_at(&self, request: &Value) -> Res<Value> {
        self.on_screen(request)?;
        let x = number(request, "x")?.round() as i64;
        let y = number(request, "y")?.round() as i64;
        self.agent("mouse", json!({"action": "move", "x": x, "y": y}))
            .await?;
        let browser = self.browser()?;
        for action in ["down", "up"] {
            self.command(
                browser,
                "mouse",
                json!({"action": action, "button": "left"}),
            )
            .await?;
        }
        self.state().await
    }

    async fn wheel(&self, request: &Value) -> Res<Value> {
        self.on_screen(request)?;
        let dx = number(request, "dx")?.round() as i64;
        let dy = number(request, "dy")?.round() as i64;
        self.agent("mouse", json!({"action": "wheel", "dx": dx, "dy": dy}))
            .await?;
        self.state().await
    }

    async fn select_tab(&self, request: &Value) -> Res<Value> {
        let context = self.tab_context(request)?;
        call(
            &self.browser()?.conn,
            "browsingContext.activate",
            json!({"context": context}),
        )
        .await?;
        self.state().await
    }

    async fn mute_tab(&self, request: &Value) -> Res<Value> {
        let context = self.tab_context(request)?;
        let muted = request["muted"] == true;
        call(
            &self.browser()?.conn,
            "agentfox:view.mute",
            json!({"context": context, "muted": muted}),
        )
        .await?;
        self.state().await
    }

    /// Rows drawn past the page's top and bottom edges, in CSS pixels. Measurements turn
    /// them off to see what they cost.
    async fn overscan(&self, request: &Value) -> Res<Value> {
        let margin = request["margin"]
            .as_u64()
            .filter(|margin| *margin <= u64::from(MAX_OVERSCAN))
            .ok_or("Overscan is 0 to 512 CSS pixels.")?;
        call(
            &self.browser()?.conn,
            "agentfox:view.overscan",
            json!({"margin": margin}),
        )
        .await?;
        Ok(json!({"margin": margin}))
    }

    /// Ad blocking on one tab (the active one by default): read it, or with a level
    /// change it for that tab or for every page of its site.
    async fn adblock(&self, request: &Value) -> Res<Value> {
        let browser = self.browser()?;
        let context = match request.get("tab").filter(|tab| !tab.is_null()) {
            Some(_) => self.tab_context(request)?,
            None => self.active()?,
        };
        let mut shield = json!({"op": "status"});
        if let Some(level) = request.get("level").filter(|level| !level.is_null()) {
            let level = level
                .as_str()
                .filter(|level| matches!(*level, "off" | "standard" | "aggressive" | "inherit"))
                .ok_or("Unknown ad blocking level.")?;
            let scope = match request
                .get("scope")
                .and_then(Value::as_str)
                .unwrap_or("tab")
            {
                "tab" => "context",
                "site" => "site",
                _ => return Err("Ad blocking is set for a tab or a site.".into()),
            };
            shield = json!({"op": "set", "level": level, "scope": scope});
        }
        let status = self
            .command(
                browser,
                "network",
                json!({"action": "adblock", "context": context, "shield": shield}),
            )
            .await?;
        let mut state = self.state().await?;
        state["text"] = json!(shields_text(&status));
        let count = |key: &str| status[key].as_u64().unwrap_or(0);
        state["shields"] = json!({
            "site": status["site"],
            "level": status["level"],
            "blocked": count("ads") + count("trackers"),
        });
        Ok(state)
    }

    /// Applies the embedder's ad blocking settings to the running browser: the level
    /// for every site, the filter lists, the owner's rules and the sites set apart.
    async fn adblock_settings(&self, request: &Value) -> Res<Value> {
        let browser = self.browser()?;
        if let Some(lists) = request
            .get("adblock_lists")
            .filter(|lists| !lists.is_null())
        {
            // Lists download and compile in the background, so the page never waits.
            let lists = filter_sources(lists)?;
            let registry = browser.registry.clone();
            let conn = browser.conn.clone();
            tokio::spawn(async move {
                match registry.choose_adblock_lists(&conn, lists).await {
                    Ok(missing) if !missing.is_empty() => {
                        eprintln!(
                            "agentfox embed: filter lists not downloaded: {}",
                            missing.join(", ")
                        );
                    }
                    Ok(_) => {}
                    Err(error) => eprintln!("agentfox embed: filter lists: {error}"),
                }
            });
        }
        if let Some(level) = request.get("adblock").filter(|level| !level.is_null()) {
            let level = level
                .as_str()
                .filter(|level| matches!(*level, "off" | "standard" | "aggressive"))
                .ok_or("Unknown ad blocking level.")?;
            call(
                &browser.conn,
                "agentfox:adblock.setPolicy",
                json!({"scope": "session", "level": level}),
            )
            .await?;
        }
        let rules_rejected = self.adblock_rules_and_sites(request).await.is_err();
        Ok(json!({"rules_rejected": rules_rejected}))
    }

    /// Replaces the owner's rules and sets each listed site, clearing the ones set
    /// before that are no longer listed. A refused rule set is reported after the
    /// sites are applied.
    async fn adblock_rules_and_sites(&self, request: &Value) -> Res<()> {
        let browser = self.browser()?;
        let conn = &browser.conn;
        if let Some(sites) = request
            .get("adblock_sites")
            .filter(|sites| !sites.is_null())
        {
            let sites = sites
                .as_object()
                .ok_or("The ad blocking sites are not valid.")?;
            let mut wanted = BTreeSet::new();
            for (site, level) in sites {
                let level = level
                    .as_str()
                    .filter(|level| matches!(*level, "off" | "standard" | "aggressive"))
                    .ok_or("Unknown ad blocking level.")?;
                // The engine keys sites by exact host; a site covers its www. host too.
                for host in [site.clone(), format!("www.{site}")] {
                    if call(
                        conn,
                        "agentfox:adblock.setPolicy",
                        json!({"scope": "site", "site": host, "level": level}),
                    )
                    .await
                    .is_ok()
                    {
                        wanted.insert(host);
                    }
                }
            }
            let before: BTreeSet<String> = std::fs::read(&browser.adblock_sites)
                .ok()
                .and_then(|bytes| serde_json::from_slice(&bytes).ok())
                .unwrap_or_default();
            for host in before.difference(&wanted) {
                let _ = call(
                    conn,
                    "agentfox:adblock.setPolicy",
                    json!({"scope": "site", "site": host, "level": null}),
                )
                .await;
            }
            let bytes = serde_json::to_vec(&wanted).map_err(|error| error.to_string())?;
            if let Err(error) = std::fs::write(&browser.adblock_sites, bytes) {
                eprintln!("agentfox embed: ad blocking sites: {error}");
            }
        }
        if let Some(rules) = request
            .get("adblock_rules")
            .filter(|rules| !rules.is_null())
        {
            if !rules.is_array() {
                return Err("The ad blocking rules are not valid.".into());
            }
            call(
                conn,
                "agentfox:adblock.addCustomRules",
                json!({"rules": rules, "replace": true}),
            )
            .await?;
        }
        Ok(())
    }

    async fn new_tab(&self, request: &Value) -> Res<Value> {
        let conn = &self.browser()?.conn;
        let open = self.raw_state().await?["tabs"]
            .as_array()
            .map_or(0, Vec::len);
        if open >= MAX_TABS {
            return Err("This browser already has the maximum number of tabs.".into());
        }
        let created = call(
            conn,
            "browsingContext.create",
            json!({"type": "tab", "background": false}),
        )
        .await?;
        let context = created["context"]
            .as_str()
            .ok_or("The browser opened no tab.")?
            .to_string();
        let id = self.view().id_for(&context);
        let url = request["url"].as_str().unwrap_or("about:blank");
        if !url.is_empty() && url != "about:blank" {
            timed(
                NAVIGATION_TIMEOUT,
                conn.call(
                    "browsingContext.navigate",
                    json!({"context": context, "url": url, "wait": "interactive"}),
                ),
            )
            .await?;
        }
        self.focus_page(&context).await;
        let mut state = self.state().await?;
        state["created_tab"] = json!(id);
        Ok(state)
    }

    async fn close_tab(&self, request: &Value) -> Res<Value> {
        let id = request
            .get("tab")
            .and_then(Value::as_u64)
            .and_then(|id| u32::try_from(id).ok())
            .unwrap_or(0);
        let context = {
            let view = self.view();
            // IDs are never reused; a closed tab is simply gone.
            if id == 0 || id > view.next_tab {
                return Err("That tab is not open.".into());
            }
            view.context_for(id)
        };
        let Some(context) = context else {
            return self.state().await;
        };
        let conn = &self.browser()?.conn;
        let open = self.raw_state().await?["tabs"]
            .as_array()
            .map_or(0, Vec::len);
        if open <= 1 {
            // Closing the last tab would close the window and the browser.
            call(
                conn,
                "browsingContext.create",
                json!({"type": "tab", "background": false}),
            )
            .await?;
        }
        let _ = call(conn, "input.releaseActions", json!({"context": context})).await;
        call(conn, "browsingContext.close", json!({"context": context})).await?;
        self.state().await
    }

    async fn cancel_download(&self, request: &Value) -> Res<Value> {
        let key = text(request, "key")?;
        let url = self
            .view()
            .downloads
            .values()
            .find(|download| download.key == key)
            .map(|download| download.url.clone())
            .ok_or("That download is no longer running.")?;
        let conn = &self.browser()?.conn;
        let list = call(
            conn,
            "agentfox:browser.downloads",
            json!({"includeSensitive": true}),
        )
        .await?;
        let id = list["downloads"]
            .as_array()
            .into_iter()
            .flatten()
            .rev()
            .find(|download| download["source"] == url.as_str() && download["stopped"] != true)
            .and_then(|download| download["id"].as_str())
            .ok_or("That download is no longer running.")?
            .to_string();
        call(
            conn,
            "agentfox:browser.downloadCancel",
            json!({"download": id, "removePartialData": true}),
        )
        .await?;
        Ok(json!({}))
    }

    async fn offer_chooser(&self, params: &Value) {
        let Some(context) = params["context"].as_str() else {
            return;
        };
        let tab = self.view().ids.get(context).copied();
        let Some(tab) = tab else {
            return;
        };
        // Publish the old close and the new open without another chooser between.
        self.revoke_chooser(None).await;
        let key = crate::page::uuid4();
        let multiple = params["multiple"] == true;
        let chooser = Chooser {
            key: key.clone(),
            context: context.to_string(),
            element: params
                .get("element")
                .filter(|value| !value.is_null())
                .cloned(),
            multiple,
        };
        self.view().chooser = Some(chooser);
        self.output
            .send(json!({"event": "file_chooser", "key": key, "tab": tab, "multiple": multiple}))
            .await;
    }

    async fn revoke_chooser(&self, context: Option<&str>) {
        let revoked = {
            let mut view = self.view();
            let matches = view
                .chooser
                .as_ref()
                .is_some_and(|chooser| context.is_none_or(|context| chooser.context == context));
            if matches {
                view.chooser.take()
            } else {
                None
            }
        };
        if let Some(chooser) = revoked {
            self.output
                .send(json!({"event": "file_chooser_closed", "key": chooser.key}))
                .await;
        }
    }

    async fn choose_files(&self, request: &Value) -> Res<Value> {
        let key = request["key"].as_str().unwrap_or("");
        let (context, element, multiple) = {
            let view = self.view();
            let chooser = view
                .chooser
                .as_ref()
                .filter(|chooser| chooser.key == key)
                .ok_or("That file chooser is no longer open.")?;
            (
                chooser.context.clone(),
                chooser.element.clone(),
                chooser.multiple,
            )
        };
        let paths = request["paths"]
            .as_array()
            .ok_or("Choose at least one file.")?;
        if paths.is_empty() || paths.len() > MAX_CHOSEN_FILES {
            return Err("Choose between one and sixteen files.".into());
        }
        if !multiple && paths.len() != 1 {
            return Err("This file chooser takes one file.".into());
        }
        let root = absolute(request, "root")?;
        let mut files = Vec::with_capacity(paths.len());
        for path in paths {
            let staged = path
                .as_str()
                .map(PathBuf::from)
                .ok_or("Only staged files can be chosen.")?;
            // Only the host's staging layout (root/<n>/<name>) reaches the page.
            let plain = staged.is_absolute()
                && staged
                    .components()
                    .all(|part| matches!(part, Component::RootDir | Component::Normal(_)));
            let staged_here = staged.parent().and_then(Path::parent) == Some(root.as_path());
            let regular = std::fs::symlink_metadata(&staged).is_ok_and(|meta| meta.is_file());
            if !plain || !staged_here || !regular {
                return Err("Only staged files can be chosen.".into());
            }
            files.push(staged);
        }
        let element = element.ok_or("That file chooser is no longer open.")?;
        call(
            &self.browser()?.conn,
            "input.setFiles",
            json!({"context": context, "element": element, "files": files}),
        )
        .await?;
        self.revoke_chooser(None).await;
        self.state().await
    }

    /// Back, forward or reload without waiting for the page, as a browser
    /// window's own shortcuts do. False when `combo` is not one of them.
    async fn window_key(&self, context: &str, combo: &str) -> Res<bool> {
        let (method, params) = match combo {
            "Alt+ArrowLeft" => (
                "browsingContext.traverseHistory",
                json!({"context": context, "delta": -1}),
            ),
            "Alt+ArrowRight" => (
                "browsingContext.traverseHistory",
                json!({"context": context, "delta": 1}),
            ),
            "F5" => (
                "browsingContext.reload",
                json!({"context": context, "wait": "none"}),
            ),
            // The toolbar's Stop while a page loads, as a browser's Esc in its window.
            "BrowserStop" => (
                "script.callFunction",
                json!({
                    "functionDeclaration": "() => { stop(); }",
                    "awaitPromise": false,
                    "target": internal_target(context),
                }),
            ),
            _ => return Ok(false),
        };
        let conn = self.browser()?.conn.clone();
        if let Err(error) = call(&conn, method, params).await {
            // An empty history is not a failure of the shortcut.
            if !error.contains("no such history entry") {
                return Err(error);
            }
        }
        Ok(true)
    }
}

fn jpeg_dimensions(data: &[u8]) -> Option<(u32, u32)> {
    if data.get(..2)? != [0xFF, 0xD8] {
        return None;
    }
    let mut offset = 2;
    while offset + 4 <= data.len() {
        if data[offset] != 0xFF {
            return None;
        }
        let marker = data[offset + 1];
        let size = usize::from(u16::from_be_bytes([data[offset + 2], data[offset + 3]]));
        if matches!(marker, 0xC0..=0xC2) && size >= 8 && offset + 9 <= data.len() {
            let height = u32::from(u16::from_be_bytes([data[offset + 5], data[offset + 6]]));
            let width = u32::from(u16::from_be_bytes([data[offset + 7], data[offset + 8]]));
            return (width > 0 && height > 0).then_some((width, height));
        }
        offset += 2 + size;
    }
    None
}

fn download_id(params: &Value) -> String {
    params["navigation"]
        .as_str()
        .or_else(|| params["url"].as_str())
        .unwrap_or("")
        .to_string()
}

async fn call(conn: &BidiConnection, method: &str, params: Value) -> Res<Value> {
    timed(CALL_TIMEOUT, conn.call(method, params)).await
}

async fn timed(
    limit: Duration,
    call: impl std::future::Future<Output = Result<Value, String>>,
) -> Res<Value> {
    tokio::time::timeout(limit, call)
        .await
        .map_err(|_| "The browser did not answer in time.".to_string())?
}

fn text(request: &Value, key: &str) -> Res<String> {
    request[key]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| format!("The request needs a {key}."))
}

fn number(request: &Value, key: &str) -> Res<f64> {
    request[key]
        .as_f64()
        .filter(|value| value.is_finite())
        .ok_or_else(|| format!("The request needs a numeric {key}."))
}

/// Ad blocking on a tab in plain words: the level in force, where it comes from and
/// what it stopped there.
fn shields_text(status: &Value) -> String {
    let level = status["level"].as_str().unwrap_or("off");
    let from = if !status["contextLevel"].is_null() {
        "set for this tab"
    } else if !status["siteLevel"].is_null() {
        "set for this site"
    } else {
        "the default"
    };
    let site = status["site"]
        .as_str()
        .map(|site| format!(" ({site})"))
        .unwrap_or_default();
    let count = |key: &str| status[key].as_u64().unwrap_or(0);
    let mut text = format!(
        "Ad blocking on this tab{site}: {level}, {from}. Blocked here: {} ads, {} trackers, {} hidden elements.",
        count("ads"),
        count("trackers"),
        count("cosmeticHides"),
    );
    if level != "off" && status["lists"] != "ready" {
        text.push_str(" The filter lists are not loaded yet.");
    }
    text
}

/// The filter lists an embedder chose, bounded before the engine sees them.
fn filter_sources(lists: &Value) -> Res<Vec<crate::browser::FilterSource>> {
    let lists: Vec<crate::browser::FilterSource> =
        serde_json::from_value(lists.clone()).map_err(|_| "The filter lists are not valid.")?;
    if lists.len() > crate::browser::MAX_FILTER_SOURCES {
        return Err("Too many filter lists.".into());
    }
    Ok(lists)
}

/// Logs where a start stopped (contract C4) and hands the failure on.
fn launch_failed(started: Instant, failure: Failure) -> Failure {
    eprintln!(
        "agentfox embed: launch failed step={} cause={} elapsed_ms={}: {}",
        step_for(failure.cause),
        failure.cause.as_str(),
        elapsed_ms(started),
        failure.error,
    );
    failure
}

/// The device scale the engine reports with its page area.
fn page_scale(page: &Value) -> Option<f64> {
    page["scale"]
        .as_f64()
        .filter(|scale| scale.is_finite() && *scale > 0.0)
}

/// The page area's size in CSS pixels; the engine reports device pixels.
fn page_css(page: &Value) -> Option<(u32, u32)> {
    css_size(
        (page["width"].as_u64()?, page["height"].as_u64()?),
        page_scale(page),
    )
}

/// A device-pixel size in CSS pixels at this scale (1 when unknown).
fn css_size(device: (u64, u64), scale: Option<f64>) -> Option<(u32, u32)> {
    let scale = scale.unwrap_or(1.0);
    let css = |pixels: u64| {
        let value = (pixels as f64 / scale).round();
        (1.0..=f64::from(u32::MAX))
            .contains(&value)
            .then_some(value as u32)
    };
    Some((css(device.0)?, css(device.1)?))
}

/// Whether the page area is the host's size. On a whole-number scale it must
/// be exact; on a fractional one a window cannot always land on a whole CSS
/// pixel, so one pixel off either way still counts.
fn fits(page: (u32, u32), viewport: (u32, u32), scale: Option<f64>) -> bool {
    let slack = u32::from(scale.is_some_and(|scale| scale.fract() != 0.0));
    page.0.abs_diff(viewport.0) <= slack && page.1.abs_diff(viewport.1) <= slack
}

/// The outer window size that gives the page area the viewport's size, or
/// None when it already has it or the window cannot change.
fn window_fit(outer: (u32, u32), page: (u32, u32), viewport: (u32, u32)) -> Option<(u32, u32)> {
    if page == viewport {
        return None;
    }
    let axis = |outer: u32, page: u32, wanted: u32| {
        let target = i64::from(outer) + i64::from(wanted) - i64::from(page);
        target.clamp(1, i64::from(MAX_WINDOW)) as u32
    };
    let target = (
        axis(outer.0, page.0, viewport.0),
        axis(outer.1, page.1, viewport.1),
    );
    (target != outer).then_some(target)
}

/// The id and outer CSS size of the window in front, from browser.getClientWindows.
fn front_window(reply: &Value) -> Option<(String, (u32, u32))> {
    let windows = reply["clientWindows"].as_array()?;
    let window = windows
        .iter()
        .find(|window| window["active"] == true)
        .or_else(|| windows.first())?;
    let size = |key: &str| {
        window[key]
            .as_u64()
            .and_then(|value| u32::try_from(value).ok())
    };
    Some((
        window["clientWindow"].as_str()?.to_string(),
        (size("width")?, size("height")?),
    ))
}

fn absolute(request: &Value, key: &str) -> Res<PathBuf> {
    let path = PathBuf::from(text(request, key)?);
    if !path.is_absolute() {
        return Err(format!("The {key} must be an absolute path."));
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jpeg_dimensions_reads_the_frame_header() {
        let jpeg = [
            0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x04, 0x00, 0x00, 0xFF, 0xC0, 0x00, 0x11, 0x08, 0x01,
            0xE0, 0x02, 0x80, 0x03,
        ];
        assert_eq!(jpeg_dimensions(&jpeg), Some((640, 480)));
        assert_eq!(jpeg_dimensions(b"not a jpeg"), None);
    }

    #[test]
    fn shields_text_names_the_level_its_source_and_what_it_stopped() {
        let status = json!({
            "level": "standard", "site": "example.com", "contextLevel": null,
            "siteLevel": "standard", "lists": "ready", "ads": 3, "trackers": 5, "cosmeticHides": 2,
        });
        assert_eq!(
            shields_text(&status),
            "Ad blocking on this tab (example.com): standard, set for this site. Blocked here: 3 ads, 5 trackers, 2 hidden elements."
        );
        let loading =
            json!({"level": "aggressive", "contextLevel": "aggressive", "lists": "pending"});
        assert_eq!(
            shields_text(&loading),
            "Ad blocking on this tab: aggressive, set for this tab. Blocked here: 0 ads, 0 trackers, 0 hidden elements. The filter lists are not loaded yet."
        );
    }

    #[test]
    fn view_ids_are_never_reused() {
        let mut view = View::default();
        assert_eq!(view.id_for("a"), 1);
        assert_eq!(view.id_for("b"), 2);
        view.ids.remove("a");
        assert_eq!(view.id_for("a"), 3);
        assert_eq!(view.context_for(2).as_deref(), Some("b"));
    }

    #[test]
    fn the_hello_line_names_the_version_and_this_process() {
        let line = hello();
        assert!(line.ends_with('\n') && line.matches('\n').count() == 1);
        let value: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(
            value,
            json!({"hello": {"version": 1, "pid": std::process::id()}})
        );
    }

    #[test]
    fn a_failure_reply_carries_its_cause_and_the_end_of_its_detail() {
        let tail = format!("{}why it stopped", "x".repeat(3 * DETAIL_LIMIT));
        let failure = Failure::new(LaunchCause::EngineExited, "The browser exited.")
            .with_detail(tail.clone());
        let reply = failure.reply(&json!(7));
        assert_eq!(reply["id"], 7);
        assert_eq!(reply["ok"], false);
        assert_eq!(reply["error"], "The browser exited.");
        assert_eq!(reply["cause"], "engine_exited");
        let detail = reply["detail"].as_str().unwrap();
        assert_eq!(detail.len(), DETAIL_LIMIT);
        assert!(detail.ends_with("why it stopped"));
        assert_eq!(
            bounded_detail("é".repeat(DETAIL_LIMIT).as_str()).len(),
            DETAIL_LIMIT
        );
        let plain = Failure::from("Unknown tab.".to_string()).reply(&json!(1));
        assert_eq!(plain["cause"], "other");
        assert_eq!(plain["detail"], "");
    }

    #[test]
    fn a_registry_error_keeps_the_launch_cause() {
        let locked = crate::errors::conflict("The browser profile is in use.").with_details(
            json!({"cause": "profile_in_use", "detail": "holder_pid=42 holder_alive=true"}),
        );
        let failure = Failure::from_daemon(&locked);
        assert_eq!(failure.cause, LaunchCause::ProfileInUse);
        assert_eq!(failure.error, "The browser profile is in use.");
        assert_eq!(failure.detail, "holder_pid=42 holder_alive=true");
        let plain = Failure::from_daemon(&crate::errors::internal("broken"));
        assert_eq!(
            (plain.cause, plain.detail.as_str()),
            (LaunchCause::Other, "")
        );
        let unknown = crate::errors::internal("odd")
            .with_details(json!({"cause": "not_a_cause", "detail": 5}));
        assert_eq!(Failure::from_daemon(&unknown).cause, LaunchCause::Other);
        for cause in LaunchCause::ALL {
            assert_eq!(LaunchCause::named(cause.as_str()), Some(cause));
        }
    }

    #[test]
    fn each_cause_names_the_step_it_stopped_at() {
        assert_eq!(step_for(LaunchCause::ProfilePathSymlink), "profile");
        assert_eq!(step_for(LaunchCause::EngineProfileLocked), "profile");
        assert_eq!(step_for(LaunchCause::EngineMissing), "engine");
        assert_eq!(step_for(LaunchCause::EngineExited), "engine");
        assert_eq!(step_for(LaunchCause::BidiTimeout), "bidi");
        assert_eq!(step_for(LaunchCause::EmbedReadyTimeout), "embed_ready");
        assert_eq!(step_for(LaunchCause::BadRequest), "helper");
    }

    #[test]
    fn the_deadline_is_the_time_left_from_now() {
        let now = Instant::now();
        assert_eq!(start_deadline(&json!({}), now).unwrap(), None);
        assert_eq!(
            start_deadline(&json!({"deadline_ms": null}), now).unwrap(),
            None
        );
        assert_eq!(
            start_deadline(&json!({"deadline_ms": 1500}), now).unwrap(),
            Some(now + Duration::from_millis(1500))
        );
        for bad in [json!(-1), json!(1.5), json!("90")] {
            let failure = start_deadline(&json!({"deadline_ms": bad}), now).unwrap_err();
            assert_eq!(failure.cause, LaunchCause::BadRequest);
        }
    }

    #[test]
    fn device_pixels_turn_into_css_pixels_at_the_window_scale() {
        assert_eq!(css_size((1600, 1200), Some(2.0)), Some((800, 600)));
        assert_eq!(css_size((1000, 751), Some(1.25)), Some((800, 601)));
        assert_eq!(css_size((800, 600), None), Some((800, 600)));
        assert_eq!(css_size((0, 600), Some(1.0)), None);
        let page = json!({"width": 2560, "height": 1440, "scale": 2.0});
        assert_eq!(page_css(&page), Some((1280, 720)));
        assert_eq!(page_scale(&json!({"scale": 0.0})), None);
        assert_eq!(page_css(&json!({"width": 10})), None);
    }

    #[test]
    fn the_window_grows_by_what_the_page_area_lacks() {
        // A 1024x768 window whose page area is 1000x680 needs 24x88 of chrome.
        assert_eq!(
            window_fit((1024, 768), (1000, 680), (1280, 720)),
            Some((1304, 808))
        );
        assert_eq!(
            window_fit((1304, 808), (1280, 720), (800, 600)),
            Some((824, 688))
        );
        // A pixel off is still corrected; only a fractional scale may keep it.
        assert_eq!(
            window_fit((1304, 808), (1281, 719), (1280, 720)),
            Some((1303, 809))
        );
        assert_eq!(window_fit((100, 100), (100, 100), (100, 100)), None);
        assert!(fits((1280, 720), (1280, 720), Some(2.0)));
        assert!(!fits((1281, 720), (1280, 720), Some(1.0)));
        assert!(!fits((1281, 720), (1280, 720), None));
        assert!(fits((1281, 719), (1280, 720), Some(1.25)));
        assert!(!fits((1282, 720), (1280, 720), Some(1.5)));
        assert_eq!(window_fit((10, 10), (500, 500), (100, 100)), Some((1, 1)));
        assert_eq!(window_fit((1, 1), (500, 500), (100, 100)), None);
        assert_eq!(
            window_fit((16_000, 100), (100, 100), (2000, 100)),
            Some((MAX_WINDOW, 100))
        );
    }

    #[test]
    fn the_front_window_is_the_active_one() {
        let reply = json!({"clientWindows": [
            {"clientWindow": "a", "active": false, "width": 800, "height": 600},
            {"clientWindow": "b", "active": true, "width": 1024, "height": 768},
        ]});
        assert_eq!(front_window(&reply), Some(("b".to_string(), (1024, 768))));
        let none_active = json!({"clientWindows": [
            {"clientWindow": "a", "width": 800, "height": 600},
        ]});
        assert_eq!(
            front_window(&none_active),
            Some(("a".to_string(), (800, 600)))
        );
        assert_eq!(front_window(&json!({"clientWindows": []})), None);
        assert_eq!(front_window(&json!({})), None);
    }
}
