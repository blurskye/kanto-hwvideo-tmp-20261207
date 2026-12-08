//! `kanto-browser-latency launch`: opens and closes the browser through the daemon the
//! way the apps do, many times and under trouble, and says whether every launch worked, how
//! long each took and what was left behind. Writes report.json and report.txt into --out
//! and exits 0 when everything held, 1 when something failed and 2 when it could not run.
//!
//! The scenarios, each of which must work every time:
//! - sequential: open, first picture, close, --cycles times (50);
//! - parallel: four profiles at once, and a fifth is told the browser is busy;
//! - same_profile: one profile opened twice at once gives one session;
//! - kill_engine and kill_cage (Linux only): kill -9 the engine or its compositor, the
//!   session ends, nothing of it is left, and the browser opens again;
//! - while_streaming: a second browser starts while the first streams, which keeps on;
//! - daemon_kill (with --restartable): kill -9 the daemon with two browsers open; once the
//!   harness has started it again nothing of the old browsers is left and one opens again.
//!
//! Then the page check: this tool's live viewer (the apps' own client code, decoding through
//! kanto-live) types, clicks and scrolls on the local fixture, clicks the sound page's audio
//! element and Web Audio tone and listens for each at its pitch on the live stream, scrolls
//! one public page, and the encoder comes from the daemon's "live video encodes on" line.
//!
//! Each launch step's time comes from the daemon's "browser started" lines; a failed launch
//! is named by its warning on `kanto_runtime::browser::launch` when it logged one. Open files,
//! threads and processes come from the system (n/a where it would not say).
//!
//! To restart the daemon, this tool prints "@kanto-browser-latency restart-daemon PID" and
//! reads the new daemon's pid from stdin (0: it could not be started).
use crate::clock::now_us;
use crate::daemon_log::{DaemonLog, Line};
use crate::fixture::Fixture;
use crate::pitch;
use crate::procs::{self, Counts, Process};
use crate::report::percentile;
use crate::viewer::{Picture, Viewer, HEIGHT, WIDTH};
use anyhow::{bail, Context as _, Result};
use kanto_client::{
    browser_live,
    browser_sessions::{BrowserEvents as _, BrowserSessionConnection as _},
    local::LocalInstallation,
    native::NativeConnection,
};
use kanto_contracts::browser::*;
use kanto_live::{
    input::{self, WheelDelta},
    native::{Pipeline, MAX_BACKLOG},
    Output,
};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::io::Write as _;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The runtime gives a start three minutes; a little more here, so its own answer comes first.
const OPEN_LIMIT: Duration = Duration::from_secs(210);
/// A first picture drawn in software on a loaded machine can be slow.
const PICTURE_LIMIT: Duration = Duration::from_secs(60);
const CLOSE_LIMIT: Duration = Duration::from_secs(60);
const ENDED_LIMIT: Duration = Duration::from_secs(30);
const COMMAND_LIMIT: Duration = Duration::from_secs(30);
/// How long processes, folders and counts may take to settle after a browser ends.
const SETTLE_LIMIT: Duration = Duration::from_secs(30);
const RESTART_LIMIT: Duration = Duration::from_secs(180);
/// How long the page may take to show it took an input.
const ANSWER: Duration = Duration::from_secs(10);
/// The steps the runtime's "browser started" line times, in the order they run.
const START_STEPS: [&str; 8] = [
    "helper_ms",
    "profile_ms",
    "engine_ms",
    "bidi_ms",
    "ready_ms",
    "fit_ms",
    "input_ms",
    "total_ms",
];
/// The runtime runs at most four browsers; the fifth profile checks it says so.
const PROFILES: usize = 5;
/// The public page the page check scrolls.
const PUBLIC_URL: &str = "https://en.wikipedia.org/wiki/Firefox";
/// Where the fixture's text field is, in page pixels (fixture.html: 580, 12, 420 x 60).
const FIELD: (f64, f64) = (790.0, 42.0);
/// The sound page's halves, each a point in page pixels and its tone's pitch in Hz: the
/// left plays an audio element, the right a Web Audio oscillator.
const ELEMENT_TONE: ((f64, f64), f64) = ((320.0, 400.0), 440.0);
const WEB_AUDIO_TONE: ((f64, f64), f64) = ((960.0, 400.0), 1_000.0);
/// How long a tone may take from the click to the viewer.
const SOUND_LIMIT: Duration = Duration::from_secs(10);

pub struct Options {
    pub out: PathBuf,
    pub label: String,
    pub daemon_pid: u32,
    pub daemon_log: Option<PathBuf>,
    pub data_dir: Option<PathBuf>,
    pub cycles: usize,
    pub rounds: usize,
    pub public_url: Option<String>,
    pub restartable: bool,
    pub picture_p95_ms: f64,
}

pub const USAGE: &str = "kanto-browser-latency launch --out DIR --daemon-pid PID \
    [--daemon-log FILE] [--data-dir DIR] [--label TEXT] [--cycles N] [--rounds N] \
    [--public-url URL|none] [--restartable] [--picture-p95-ms MS]";

impl Options {
    pub fn parse(mut given: impl Iterator<Item = String>) -> Result<Self> {
        let mut options = Self {
            out: PathBuf::new(),
            label: "local".into(),
            daemon_pid: 0,
            daemon_log: None,
            data_dir: std::env::var_os("KANTO_DATA_DIR").map(PathBuf::from),
            cycles: 50,
            rounds: 3,
            public_url: Some(PUBLIC_URL.into()),
            restartable: false,
            picture_p95_ms: 15_000.0,
        };
        while let Some(arg) = given.next() {
            let mut value = || given.next().with_context(|| format!("{arg} needs a value"));
            match arg.as_str() {
                "--out" => options.out = value()?.into(),
                "--label" => options.label = value()?,
                "--daemon-pid" => options.daemon_pid = value()?.parse().context("--daemon-pid")?,
                "--daemon-log" => options.daemon_log = Some(value()?.into()),
                "--data-dir" => options.data_dir = Some(value()?.into()),
                "--cycles" => options.cycles = value()?.parse().context("--cycles")?,
                "--rounds" => options.rounds = value()?.parse().context("--rounds")?,
                "--public-url" => {
                    let url = value()?;
                    options.public_url = (url != "none" && !url.is_empty()).then_some(url);
                }
                "--restartable" => options.restartable = true,
                "--picture-p95-ms" => {
                    options.picture_p95_ms = value()?.parse().context("--picture-p95-ms")?
                }
                _ => bail!("unknown argument {arg}\nusage: {USAGE}"),
            }
        }
        if options.out.as_os_str().is_empty() || options.daemon_pid == 0 {
            bail!("--out and --daemon-pid are required\nusage: {USAGE}");
        }
        if options.cycles == 0 || options.rounds == 0 {
            bail!("--cycles and --rounds must be at least 1");
        }
        Ok(options)
    }
}

/// True when every scenario worked every time and nothing was left behind.
pub async fn run(options: Options) -> Result<bool> {
    std::fs::create_dir_all(&options.out)?;
    let connection = connect().await?;
    let profiles = profiles(&connection).await?;
    let fixture = Fixture::start(None, None).await?;
    let log = DaemonLog::new(options.daemon_log.clone());
    let mut run = Run {
        start_mark: log.mark(),
        dirs_before: procs::browser_dirs(options.data_dir.as_deref()),
        daemon: options.daemon_pid,
        options,
        connection,
        log,
        profiles,
        scenarios: Vec::new(),
        leaks: Leaks::default(),
        input: Input::default(),
        audio: Audio::default(),
        stream_encoder: None,
    };
    run.sequential().await;
    run.parallel().await;
    run.same_profile().await;
    run.kill_part("kill_engine", false).await;
    run.kill_part("kill_cage", true).await;
    run.while_streaming().await;
    // Counted before the daemon is killed: its new self starts from nothing.
    run.leaks.after = run.counts_after().await;
    run.daemon_kill().await;
    run.page_check(&fixture).await;
    run.left_behind().await;
    let report = run.report();
    std::fs::write(
        run.options.out.join("report.json"),
        serde_json::to_vec_pretty(&report)?,
    )?;
    let text = text(&report);
    std::fs::write(run.options.out.join("report.txt"), &text)?;
    println!("{text}");
    Ok(report["passed"].as_bool() == Some(true))
}

async fn connect() -> Result<NativeConnection> {
    let daemon = LocalInstallation::default_installation()?
        .connect()
        .await
        .context("The local daemon is not running.")?;
    let (_, http) = daemon.connection().await?;
    Ok(NativeConnection::from(http))
}

/// The ids of the profiles "Launch 1" to "Launch 5", made when missing.
async fn profiles(connection: &NativeConnection) -> Result<Vec<String>> {
    let names: Vec<String> = (1..=PROFILES).map(|n| format!("Launch {n}")).collect();
    let mut saved = match connection.browser_profiles().await {
        Ok(Ok(saved)) => saved,
        Ok(Err(error)) => bail!("The browser profiles could not be read: {error:?}"),
        Err(error) => bail!("The browser profile request failed: {error:?}"),
    };
    for name in &names {
        if saved.profiles.iter().any(|profile| &profile.name == name) {
            continue;
        }
        let change = ChangeBrowserProfiles {
            expected_revision: saved.revision,
            change: BrowserProfileChange::Create { name: name.clone() },
        };
        saved = match connection.change_browser_profiles(change).await {
            Ok(Ok(saved)) => saved,
            Ok(Err(error)) => bail!("The profile {name} could not be made: {error:?}"),
            Err(error) => bail!("The profile request failed: {error:?}"),
        };
    }
    names
        .iter()
        .map(|name| {
            saved
                .profiles
                .iter()
                .find(|profile| &profile.name == name)
                .map(|profile| profile.id.clone())
                .with_context(|| format!("The profile {name} was not made."))
        })
        .collect()
}

// ------------------------------------------------------------------ one launch

/// Why one launch did not work: the step it stopped at, a short cause and what was said.
#[derive(Debug)]
struct Missed {
    step: &'static str,
    cause: String,
    detail: String,
}

impl Missed {
    fn new(step: &'static str, cause: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            step,
            cause: cause.into(),
            detail: detail.into(),
        }
    }
}

enum Refusal {
    Browser(BrowserError),
    Transport(String),
    Timeout(Duration),
}

fn refused(step: &'static str, refusal: Refusal) -> Missed {
    match refusal {
        Refusal::Browser(error) => {
            let (cause, detail) = match &error {
                BrowserError::Busy => ("busy", String::new()),
                BrowserError::Unavailable { detail } => ("unavailable", detail.clone()),
                BrowserError::Failed { detail } => ("failed", detail.clone()),
                BrowserError::UnknownOutcome { detail } => ("unknown_outcome", detail.clone()),
                BrowserError::NotRunning => ("not_running", String::new()),
                other => ("refused", format!("{other:?}")),
            };
            Missed::new(step, cause, detail)
        }
        Refusal::Transport(detail) => Missed::new(step, "request_failed", detail),
        Refusal::Timeout(limit) => Missed::new(
            step,
            "timeout",
            format!("no answer in {} s", limit.as_secs()),
        ),
    }
}

async fn call(
    connection: &NativeConnection,
    profile: &str,
    action: BrowserSessionAction,
    limit: Duration,
) -> Result<BrowserSessionView, Refusal> {
    let request = connection.browser_session(BrowserSessionRequest {
        profile: profile.into(),
        action,
    });
    match tokio::time::timeout(limit, request).await {
        Ok(Ok(Ok(view))) => Ok(view),
        Ok(Ok(Err(error))) => Err(Refusal::Browser(error)),
        Ok(Err(error)) => Err(Refusal::Transport(format!("{error:?}"))),
        Err(_) => Err(Refusal::Timeout(limit)),
    }
}

fn ms_since(started: u64) -> f64 {
    now_us().saturating_sub(started) as f64 / 1000.0
}

/// What one watcher has seen.
#[derive(Default)]
struct Seen {
    pictures: u64,
    /// When the first and the latest picture were decoded, this machine's clock.
    first: Option<u64>,
    last: Option<u64>,
    ended: bool,
    detail: Option<String>,
}

/// A light watcher of one session: its stream decoded through the apps' own live
/// pipeline, counting pictures. Dropping it stops reading and ends the decoder.
struct Watch {
    pipeline: Arc<Pipeline>,
    seen: Arc<Mutex<Seen>>,
    reader: tokio::task::JoinHandle<()>,
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.reader.abort();
    }
}

fn drain(pipeline: &Pipeline, seen: &Mutex<Seen>) {
    while let Some(frame) = pipeline.take() {
        {
            let mut seen = seen.lock().expect("watch");
            seen.pictures += 1;
            seen.first.get_or_insert(frame.decoded);
            seen.last = Some(frame.decoded);
        }
        pipeline.recycle(frame.picture);
    }
}

impl Watch {
    /// Watches `profile` as a viewer does when the browser panel opens: the stream, then
    /// the page fitted to the panel.
    async fn start(connection: &NativeConnection, profile: &str) -> Result<Self, Missed> {
        let mut events = connection
            .browser_session_stream(profile.to_owned())
            .await
            .map_err(|error| Missed::new("stream", "request_failed", format!("{error:?}")))?;
        let runtime = tokio::runtime::Handle::current();
        let (key_connection, key_profile) = (connection.clone(), profile.to_owned());
        let want_key = move || {
            let _ = runtime.spawn(browser_live::request_key_picture(
                key_connection.clone(),
                key_profile.clone(),
            ));
        };
        let pipeline = Arc::new(
            Pipeline::start(Output::Bgra, now_us, || {}, want_key).ok_or_else(|| {
                Missed::new("decoder", "no_decoder", "the live decoder did not start")
            })?,
        );
        let seen = Arc::new(Mutex::new(Seen::default()));
        let (feed, noted) = (pipeline.clone(), seen.clone());
        let reader = tokio::spawn(async move {
            while let Ok(Some(event)) = events.next().await {
                match &event {
                    BrowserStreamEvent::Status { view, .. } => {
                        if view.phase == BrowserPhase::Ended {
                            let mut noted = noted.lock().expect("watch");
                            noted.ended = true;
                            noted.detail = view.detail.clone();
                        }
                        continue;
                    }
                    BrowserStreamEvent::Ended { detail } => {
                        let mut noted = noted.lock().expect("watch");
                        noted.ended = true;
                        noted.detail = Some(detail.clone());
                        continue;
                    }
                    BrowserStreamEvent::Video { .. } | BrowserStreamEvent::Gap { .. } => {}
                    _ => continue,
                }
                // As the apps do: hold back while the decoder is this far behind.
                while feed.backlog() >= MAX_BACKLOG {
                    drain(&feed, &noted);
                    tokio::time::sleep(Duration::from_millis(1)).await;
                }
                feed.push(event);
                drain(&feed, &noted);
            }
            noted.lock().expect("watch").ended = true;
        });
        let resize = BrowserSessionAction::Resize {
            width: WIDTH,
            height: HEIGHT,
            device_scale_factor: 1.0,
        };
        // A panel that cannot fit the page still shows it; the pictures decide.
        let _ = call(connection, profile, resize, COMMAND_LIMIT).await;
        Ok(Self {
            pipeline,
            seen,
            reader,
        })
    }

    /// A picture decoded at or after `after`, waiting at most `limit`.
    async fn picture_after(&self, after: u64, limit: Duration) -> Option<u64> {
        let deadline = Instant::now() + limit;
        loop {
            drain(&self.pipeline, &self.seen);
            {
                let seen = self.seen.lock().expect("watch");
                if let Some(first) = seen.first.filter(|first| *first >= after) {
                    return Some(first);
                }
                if let Some(last) = seen.last.filter(|last| *last >= after) {
                    return Some(last);
                }
            }
            if Instant::now() > deadline {
                return None;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    /// True once the session ended or its stream closed, waiting at most `limit`.
    async fn ended(&self, limit: Duration) -> bool {
        wait(limit, || {
            self.seen.lock().expect("watch").ended.then_some(())
        })
        .await
        .is_some()
    }

    /// What the stream showed, for a missing picture.
    fn why(&self) -> String {
        let seen = self.seen.lock().expect("watch");
        match (&seen.detail, seen.ended) {
            (Some(detail), _) => format!("; the session ended: {detail}"),
            (None, true) => "; the stream closed".into(),
            (None, false) => format!("; {} pictures before", seen.pictures),
        }
    }
}

async fn wait<T>(limit: Duration, mut ready: impl FnMut() -> Option<T>) -> Option<T> {
    let deadline = Instant::now() + limit;
    loop {
        if let Some(value) = ready() {
            return Some(value);
        }
        if Instant::now() > deadline {
            return None;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// One open browser being watched.
struct Opened {
    profile: String,
    watch: Watch,
    open_ms: f64,
    picture_ms: f64,
}

#[derive(Clone, Copy, Debug)]
struct Times {
    open_ms: f64,
    picture_ms: f64,
    close_ms: f64,
}

/// Opens `profile` and waits for its first decoded picture. A browser that opened stays
/// open when its picture never came; the caller closes it.
async fn open_watched(connection: NativeConnection, profile: String) -> Result<Opened, Missed> {
    let started = now_us();
    let view = call(
        &connection,
        &profile,
        BrowserSessionAction::Open,
        OPEN_LIMIT,
    )
    .await
    .map_err(|refusal| refused("open", refusal))?;
    let open_ms = ms_since(started);
    if view.phase != BrowserPhase::Running {
        return Err(Missed::new(
            "open",
            "ended",
            view.detail.unwrap_or_default(),
        ));
    }
    let watch = Watch::start(&connection, &profile).await?;
    let Some(first) = watch.picture_after(started, PICTURE_LIMIT).await else {
        let why = watch.why();
        return Err(Missed::new(
            "first_picture",
            "no_picture",
            format!("no picture in {} s{why}", PICTURE_LIMIT.as_secs()),
        ));
    };
    Ok(Opened {
        profile,
        watch,
        open_ms,
        picture_ms: first.saturating_sub(started) as f64 / 1000.0,
    })
}

/// Closes the browser and waits for its stream to say it ended. The close time is the
/// close request's.
async fn close_watched(connection: &NativeConnection, opened: Opened) -> Result<f64, Missed> {
    let started = now_us();
    call(
        connection,
        &opened.profile,
        BrowserSessionAction::Close,
        CLOSE_LIMIT,
    )
    .await
    .map_err(|refusal| refused("close", refusal))?;
    let close_ms = ms_since(started);
    if !opened.watch.ended(ENDED_LIMIT).await {
        return Err(Missed::new(
            "close",
            "still_streaming",
            "the session stream did not end",
        ));
    }
    Ok(close_ms)
}

async fn open_and_close(connection: &NativeConnection, profile: &str) -> Result<Times, Missed> {
    let opened = open_watched(connection.clone(), profile.to_owned()).await?;
    let (open_ms, picture_ms) = (opened.open_ms, opened.picture_ms);
    let close_ms = close_watched(connection, opened).await?;
    Ok(Times {
        open_ms,
        picture_ms,
        close_ms,
    })
}

// ------------------------------------------------------------------ scenarios

#[derive(Clone, Debug)]
struct Failure {
    cycle: usize,
    step: String,
    cause: String,
    detail: String,
}

struct Scenario {
    name: &'static str,
    /// Why it does not apply here.
    na: Option<&'static str>,
    attempted: usize,
    succeeded: usize,
    open: Vec<f64>,
    picture: Vec<f64>,
    close: Vec<f64>,
    failures: Vec<Failure>,
    /// The runtime's warnings for failed launch steps, including those it retried.
    warnings: Vec<Line>,
}

impl Scenario {
    fn new(name: &'static str) -> Self {
        Self {
            name,
            na: None,
            attempted: 0,
            succeeded: 0,
            open: Vec::new(),
            picture: Vec::new(),
            close: Vec::new(),
            failures: Vec::new(),
            warnings: Vec::new(),
        }
    }

    fn passed(&mut self, times: Times) {
        self.succeeded += 1;
        self.open.push(times.open_ms);
        self.picture.push(times.picture_ms);
        self.close.push(times.close_ms);
    }

    fn ok(&self) -> bool {
        self.na.is_some() || self.succeeded == self.attempted
    }

    fn json(&self) -> Value {
        json!({
            "name": self.name,
            "na": self.na,
            "attempted": self.attempted,
            "succeeded": self.succeeded,
            "open_ms": spread(&self.open),
            "first_picture_ms": spread(&self.picture),
            "close_ms": spread(&self.close),
            "failures": self.failures.iter().map(|failure| json!({
                "cycle": failure.cycle,
                "step": failure.step,
                "cause": failure.cause,
                "detail": failure.detail,
            })).collect::<Vec<_>>(),
            "launch_warnings": self.warnings.len(),
            "warnings": self.warnings.iter().take(10).map(|line| json!({
                "step": line.field("step"),
                "attempt": line.field("attempt"),
                "cause": line.field("cause"),
                "detail": line.detail(),
            })).collect::<Vec<_>>(),
        })
    }
}

fn round1(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

/// p50, p95 and the slowest, in milliseconds; null without samples.
fn spread(values: &[f64]) -> Value {
    json!({
        "p50": percentile(values, 0.5).map(round1),
        "p95": percentile(values, 0.95).map(round1),
        "max": values.iter().copied().reduce(f64::max).map(round1),
    })
}

#[derive(Default)]
struct Leaks {
    before: Option<Counts>,
    after: Option<Counts>,
    /// The daemon's counts every ten sequential cycles.
    samples: Vec<(usize, Counts)>,
    procs_left: Vec<Process>,
    dirs_left: Vec<PathBuf>,
}

impl Leaks {
    fn ok(&self) -> bool {
        let counts = match (self.before, self.after) {
            (Some(before), Some(after)) => {
                after.files <= before.files + procs::FILE_SLACK
                    && after.threads <= before.threads + procs::THREAD_SLACK
            }
            // The system would not say: nothing to hold against it.
            _ => true,
        };
        counts && self.procs_left.is_empty() && self.dirs_left.is_empty()
    }
}

#[derive(Default)]
struct Input {
    checked: bool,
    click_ok: bool,
    keys_ok: bool,
    wheel_ok: bool,
    /// The fixture scrolled when the wheel went, as the engine reported.
    fixture_scrolled: bool,
    public: Option<Public>,
    notes: Vec<String>,
}

#[derive(Default)]
struct Public {
    url: String,
    loaded: bool,
    wheel_ok: bool,
    keys_ok: bool,
}

/// The sound check: whether each of the sound page's tones reached the viewer.
#[derive(Default)]
struct Audio {
    checked: bool,
    element: Tone,
    web_audio: Tone,
    notes: Vec<String>,
}

impl Audio {
    fn ok(&self) -> bool {
        self.checked && self.element.heard() && self.web_audio.heard()
    }
}

/// What the viewer heard of one tone: how long after the click it came, and the largest
/// share at its pitch and the loudest level, which tell a wrong pitch from silence.
#[derive(Clone, Copy, Default)]
struct Tone {
    after_ms: Option<f64>,
    share: f64,
    rms: f64,
}

impl Tone {
    fn heard(&self) -> bool {
        self.after_ms.is_some()
    }

    fn json(&self, pitch: f64) -> Value {
        json!({
            "pitch_hz": pitch,
            "heard": self.heard(),
            "after_ms": self.after_ms.map(round1),
            "share": (self.share * 100.0).round() / 100.0,
            "rms": self.rms.round(),
        })
    }
}

struct Run {
    options: Options,
    connection: NativeConnection,
    daemon: u32,
    log: DaemonLog,
    start_mark: u64,
    profiles: Vec<String>,
    dirs_before: BTreeSet<PathBuf>,
    scenarios: Vec<Scenario>,
    leaks: Leaks,
    input: Input,
    audio: Audio,
    stream_encoder: Option<BrowserVideoEncoder>,
}

impl Run {
    /// A failure, named by the runtime's own launch warning when one came since `mark`.
    fn failure(&self, cycle: usize, missed: Missed, mark: u64) -> Failure {
        let launch = matches!(missed.step, "open" | "first_picture");
        let warning = launch
            .then(|| {
                self.log
                    .since(mark)
                    .into_iter()
                    .rev()
                    .find(Line::is_launch_failure)
            })
            .flatten();
        match warning {
            Some(line) => Failure {
                cycle,
                step: line.field("step").unwrap_or(missed.step).to_owned(),
                cause: line.field("cause").unwrap_or(&missed.cause).to_owned(),
                detail: line.detail(),
            },
            None => Failure {
                cycle,
                step: missed.step.to_owned(),
                cause: missed.cause,
                detail: missed.detail,
            },
        }
    }

    fn fail(&self, scenario: &mut Scenario, cycle: usize, missed: Missed, mark: u64) {
        let failure = self.failure(cycle, missed, mark);
        println!(
            "{} {cycle}: failed at {} ({}) {}",
            scenario.name, failure.step, failure.cause, failure.detail
        );
        scenario.failures.push(failure);
    }

    fn note_warnings(&self, scenario: &mut Scenario, mark: u64) {
        scenario.warnings.extend(
            self.log
                .since(mark)
                .into_iter()
                .filter(Line::is_launch_failure),
        );
    }

    /// Closes `profile` whatever state it is in, so the next try starts clean.
    async fn recover(&self, profile: &str) {
        let _ = call(
            &self.connection,
            profile,
            BrowserSessionAction::Close,
            CLOSE_LIMIT,
        )
        .await;
    }

    /// The daemon's counts once they stopped changing, at most [`SETTLE_LIMIT`].
    async fn settled_counts(&self) -> Option<Counts> {
        let deadline = Instant::now() + SETTLE_LIMIT;
        let mut last = procs::counts(self.daemon)?;
        loop {
            tokio::time::sleep(Duration::from_secs(2)).await;
            let now = procs::counts(self.daemon)?;
            if now == last || Instant::now() > deadline {
                return Some(now);
            }
            last = now;
        }
    }

    /// The daemon's counts back near where they started, or the last ones after
    /// [`SETTLE_LIMIT`]: idle pool threads take a while to go.
    async fn counts_after(&self) -> Option<Counts> {
        let before = self.leaks.before?;
        let deadline = Instant::now() + SETTLE_LIMIT;
        loop {
            let now = procs::counts(self.daemon)?;
            let settled = now.files <= before.files + procs::FILE_SLACK
                && now.threads <= before.threads + procs::THREAD_SLACK;
            if settled || Instant::now() > deadline {
                return Some(now);
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    }

    async fn sequential(&mut self) {
        let mut scenario = Scenario::new("sequential");
        let profile = self.profiles[0].clone();
        for cycle in 0..self.options.cycles {
            let mark = self.log.mark();
            scenario.attempted += 1;
            match open_and_close(&self.connection, &profile).await {
                Ok(times) => scenario.passed(times),
                Err(missed) => {
                    self.fail(&mut scenario, cycle, missed, mark);
                    self.recover(&profile).await;
                }
            }
            self.note_warnings(&mut scenario, mark);
            let sample = (cycle + 1).is_multiple_of(10);
            if cycle == 0 {
                // After the first browser, so what a daemon makes once does not count.
                self.leaks.before = self.settled_counts().await;
            } else if sample {
                if let Some(counts) = procs::counts(self.daemon) {
                    self.leaks.samples.push((cycle + 1, counts));
                }
            }
            if sample || cycle + 1 == self.options.cycles {
                println!(
                    "sequential {}/{}: {} worked",
                    cycle + 1,
                    self.options.cycles,
                    scenario.succeeded
                );
            }
        }
        self.scenarios.push(scenario);
    }

    async fn parallel(&mut self) {
        let mut scenario = Scenario::new("parallel");
        let profiles = self.profiles.clone();
        for round in 0..self.options.rounds {
            let mark = self.log.mark();
            let connection = &self.connection;
            let (a, b, c, d) = tokio::join!(
                open_watched(connection.clone(), profiles[0].clone()),
                open_watched(connection.clone(), profiles[1].clone()),
                open_watched(connection.clone(), profiles[2].clone()),
                open_watched(connection.clone(), profiles[3].clone()),
            );
            let mut opened = Vec::new();
            for (profile, launch) in profiles.iter().zip([a, b, c, d]) {
                scenario.attempted += 1;
                match launch {
                    Ok(open) => opened.push(open),
                    Err(missed) => {
                        self.fail(&mut scenario, round, missed, mark);
                        self.recover(profile).await;
                    }
                }
            }
            // A fifth browser while four run is refused as busy.
            scenario.attempted += 1;
            let fifth = &profiles[4];
            match call(
                &self.connection,
                fifth,
                BrowserSessionAction::Open,
                OPEN_LIMIT,
            )
            .await
            {
                Err(Refusal::Browser(BrowserError::Busy)) if opened.len() == 4 => {
                    scenario.succeeded += 1
                }
                Err(Refusal::Browser(BrowserError::Busy)) => {
                    let missed = Missed::new(
                        "busy",
                        "busy_early",
                        format!("busy with {} browsers running", opened.len()),
                    );
                    self.fail(&mut scenario, round, missed, mark);
                }
                Ok(_) => {
                    let missed = Missed::new(
                        "busy",
                        "opened",
                        format!("a fifth browser opened with {} running", opened.len()),
                    );
                    self.fail(&mut scenario, round, missed, mark);
                    self.recover(fifth).await;
                }
                Err(refusal) => {
                    let missed = refused("busy", refusal);
                    self.fail(&mut scenario, round, missed, mark);
                    self.recover(fifth).await;
                }
            }
            for open in opened {
                let (profile, open_ms, picture_ms) =
                    (open.profile.clone(), open.open_ms, open.picture_ms);
                match close_watched(&self.connection, open).await {
                    Ok(close_ms) => scenario.passed(Times {
                        open_ms,
                        picture_ms,
                        close_ms,
                    }),
                    Err(missed) => {
                        self.fail(&mut scenario, round, missed, mark);
                        self.recover(&profile).await;
                    }
                }
            }
            self.note_warnings(&mut scenario, mark);
        }
        println!(
            "parallel: {}/{} worked",
            scenario.succeeded, scenario.attempted
        );
        self.scenarios.push(scenario);
    }

    async fn same_profile(&mut self) {
        let mut scenario = Scenario::new("same_profile");
        let profile = self.profiles[0].clone();
        for round in 0..self.options.rounds {
            let mark = self.log.mark();
            scenario.attempted += 1;
            let started = now_us();
            let open = || {
                call(
                    &self.connection,
                    &profile,
                    BrowserSessionAction::Open,
                    OPEN_LIMIT,
                )
            };
            let (first, second) = tokio::join!(open(), open());
            let outcome = match (first, second) {
                (Ok(first), Ok(second))
                    if first.session == second.session && first.session != 0 =>
                {
                    let open_ms = ms_since(started);
                    self.watch_and_close(&profile, started, open_ms).await
                }
                (Ok(first), Ok(second)) => Err(Missed::new(
                    "same_session",
                    "two_sessions",
                    format!("sessions {} and {}", first.session, second.session),
                )),
                (Err(refusal), _) | (_, Err(refusal)) => Err(refused("open", refusal)),
            };
            match outcome {
                Ok(times) => scenario.passed(times),
                Err(missed) => {
                    self.fail(&mut scenario, round, missed, mark);
                    self.recover(&profile).await;
                }
            }
            self.note_warnings(&mut scenario, mark);
        }
        println!(
            "same_profile: {}/{} worked",
            scenario.succeeded, scenario.attempted
        );
        self.scenarios.push(scenario);
    }

    /// The first picture of a browser opened at `started`, then its close.
    async fn watch_and_close(
        &self,
        profile: &str,
        started: u64,
        open_ms: f64,
    ) -> Result<Times, Missed> {
        let watch = Watch::start(&self.connection, profile).await?;
        let Some(first) = watch.picture_after(started, PICTURE_LIMIT).await else {
            return Err(Missed::new("first_picture", "no_picture", watch.why()));
        };
        let opened = Opened {
            profile: profile.to_owned(),
            watch,
            open_ms,
            picture_ms: first.saturating_sub(started) as f64 / 1000.0,
        };
        let close_ms = close_watched(&self.connection, opened).await?;
        Ok(Times {
            open_ms,
            picture_ms: first.saturating_sub(started) as f64 / 1000.0,
            close_ms,
        })
    }

    /// Kills the engine (or, with `cage`, its compositor) of an open browser: the session
    /// ends, nothing of it is left, and the browser opens again.
    async fn kill_part(&mut self, name: &'static str, cage: bool) {
        let mut scenario = Scenario::new(name);
        if cage && !cfg!(target_os = "linux") {
            scenario.na = Some("only Linux browsers draw in their own compositor");
            self.scenarios.push(scenario);
            return;
        }
        let profile = self.profiles[0].clone();
        for round in 0..self.options.rounds {
            let mark = self.log.mark();
            scenario.attempted += 1;
            match self.kill_once(&profile, cage).await {
                Ok(times) => scenario.passed(times),
                Err(missed) => {
                    self.fail(&mut scenario, round, missed, mark);
                    self.recover(&profile).await;
                }
            }
            self.note_warnings(&mut scenario, mark);
        }
        println!(
            "{name}: {}/{} worked",
            scenario.succeeded, scenario.attempted
        );
        self.scenarios.push(scenario);
    }

    async fn kill_once(&self, profile: &str, cage: bool) -> Result<Times, Missed> {
        let opened = open_watched(self.connection.clone(), profile.to_owned()).await?;
        let tree = procs::descendants(&procs::table(), self.daemon);
        let what = if cage { "compositor" } else { "engine" };
        let Some(target) = tree
            .iter()
            .find(|process| {
                if cage {
                    process.is_cage()
                } else {
                    process.is_engine()
                }
            })
            .cloned()
        else {
            let programs: Vec<&str> = tree
                .iter()
                .map(|process| process.program.as_str())
                .collect();
            return Err(Missed::new(
                "find",
                "not_found",
                format!("no {what} below the daemon: {}", programs.join(", ")),
            ));
        };
        procs::kill(target.pid)
            .map_err(|error| Missed::new("kill", "kill_failed", error.to_string()))?;
        if !opened.watch.ended(ENDED_LIMIT).await {
            return Err(Missed::new(
                "noticed",
                "still_running",
                format!("the session went on after its {what} was killed"),
            ));
        }
        drop(opened);
        let parts: Vec<Process> = tree.into_iter().filter(Process::is_browser_part).collect();
        let left = gone(&parts).await;
        if !left.is_empty() {
            return Err(Missed::new("orphans", "still_running", names(&left)));
        }
        open_and_close(&self.connection, profile).await
    }

    async fn while_streaming(&mut self) {
        let mut scenario = Scenario::new("while_streaming");
        let (first_profile, second_profile) = (self.profiles[0].clone(), self.profiles[1].clone());
        for round in 0..self.options.rounds {
            let mark = self.log.mark();
            scenario.attempted += 1;
            let first = match open_watched(self.connection.clone(), first_profile.clone()).await {
                Ok(first) => first,
                Err(missed) => {
                    self.fail(&mut scenario, round, missed, mark);
                    self.recover(&first_profile).await;
                    continue;
                }
            };
            let outcome = self.second_while(&first, &second_profile).await;
            match outcome {
                Ok(times) => match close_watched(&self.connection, first).await {
                    Ok(_) => scenario.passed(times),
                    Err(missed) => {
                        self.fail(&mut scenario, round, missed, mark);
                        self.recover(&first_profile).await;
                    }
                },
                Err(missed) => {
                    self.fail(&mut scenario, round, missed, mark);
                    drop(first);
                    self.recover(&second_profile).await;
                    self.recover(&first_profile).await;
                }
            }
            self.note_warnings(&mut scenario, mark);
        }
        println!(
            "while_streaming: {}/{} worked",
            scenario.succeeded, scenario.attempted
        );
        self.scenarios.push(scenario);
    }

    /// Opens a second browser while `first` streams; the first still gives a picture
    /// when asked for one after.
    async fn second_while(&self, first: &Opened, profile: &str) -> Result<Times, Missed> {
        let second = open_watched(self.connection.clone(), profile.to_owned()).await?;
        let since = now_us();
        let _ =
            browser_live::request_key_picture(self.connection.clone(), first.profile.clone()).await;
        if first
            .watch
            .picture_after(since, PICTURE_LIMIT)
            .await
            .is_none()
        {
            return Err(Missed::new(
                "streaming",
                "no_picture",
                format!("the first browser stopped streaming{}", first.watch.why()),
            ));
        }
        let (open_ms, picture_ms) = (second.open_ms, second.picture_ms);
        let close_ms = close_watched(&self.connection, second).await?;
        Ok(Times {
            open_ms,
            picture_ms,
            close_ms,
        })
    }

    async fn daemon_kill(&mut self) {
        let mut scenario = Scenario::new("daemon_kill");
        if !self.options.restartable {
            scenario.na = Some("needs a harness that restarts the daemon (--restartable)");
            self.scenarios.push(scenario);
            return;
        }
        let mark = self.log.mark();
        scenario.attempted += 1;
        match self.daemon_kill_once().await {
            Ok(times) => scenario.passed(times),
            Err(missed) => self.fail(&mut scenario, 0, missed, mark),
        }
        self.note_warnings(&mut scenario, mark);
        println!(
            "daemon_kill: {}/{} worked",
            scenario.succeeded, scenario.attempted
        );
        self.scenarios.push(scenario);
    }

    async fn daemon_kill_once(&mut self) -> Result<Times, Missed> {
        let (first, second) = (self.profiles[0].clone(), self.profiles[1].clone());
        let (a, b) = tokio::join!(
            open_watched(self.connection.clone(), first.clone()),
            open_watched(self.connection.clone(), second.clone()),
        );
        let (a, b) = match (a, b) {
            (Ok(a), Ok(b)) => (a, b),
            (Err(missed), _) | (_, Err(missed)) => {
                self.recover(&first).await;
                self.recover(&second).await;
                return Err(missed);
            }
        };
        let tree = procs::descendants(&procs::table(), self.daemon);
        let old = self.daemon;
        procs::kill(old).map_err(|error| Missed::new("kill", "kill_failed", error.to_string()))?;
        drop((a, b));
        self.restart(old)
            .await
            .map_err(|error| Missed::new("restart", "restart_failed", format!("{error:#}")))?;
        // Nothing of the old browsers outlives their daemon.
        let left = gone(&tree).await;
        if !left.is_empty() {
            self.leaks.procs_left.extend(left.iter().cloned());
            return Err(Missed::new("orphans", "still_running", names(&left)));
        }
        let dirs = self.dirs_settled().await;
        if !dirs.is_empty() {
            let shown: Vec<String> = dirs.iter().map(|dir| dir.display().to_string()).collect();
            return Err(Missed::new("dirs", "left_behind", shown.join(", ")));
        }
        open_and_close(&self.connection, &first).await
    }

    /// Asks the harness for a new daemon and connects to it.
    async fn restart(&mut self, old: u32) -> Result<()> {
        println!("@kanto-browser-latency restart-daemon {old}");
        std::io::stdout().flush()?;
        let answer = tokio::task::spawn_blocking(|| {
            let mut line = String::new();
            std::io::stdin().read_line(&mut line).map(|_| line)
        });
        let line = tokio::time::timeout(RESTART_LIMIT, answer)
            .await
            .context("The harness did not start the daemon again in time.")???;
        let pid: u32 = line
            .trim()
            .parse()
            .with_context(|| format!("The harness answered {line:?}, not a pid."))?;
        if pid == 0 {
            bail!("The harness could not start the daemon again.");
        }
        self.daemon = pid;
        let deadline = Instant::now() + RESTART_LIMIT;
        loop {
            match connect().await {
                Ok(connection) => {
                    self.connection = connection;
                    return Ok(());
                }
                Err(error) if Instant::now() > deadline => return Err(error),
                Err(_) => tokio::time::sleep(Duration::from_secs(1)).await,
            }
        }
    }

    /// The browser folders that were not there at the start, once they stopped going.
    async fn dirs_settled(&self) -> Vec<PathBuf> {
        let left = || -> Vec<PathBuf> {
            procs::browser_dirs(self.options.data_dir.as_deref())
                .difference(&self.dirs_before)
                .cloned()
                .collect()
        };
        wait(SETTLE_LIMIT, || {
            let now = left();
            now.is_empty().then_some(())
        })
        .await;
        left()
    }

    /// Nothing of a browser stays once every one is closed.
    async fn left_behind(&mut self) {
        let daemon = self.daemon;
        let parts = || -> Vec<Process> {
            procs::descendants(&procs::table(), daemon)
                .into_iter()
                .filter(Process::is_browser_part)
                .collect()
        };
        wait(SETTLE_LIMIT, || parts().is_empty().then_some(())).await;
        self.leaks.procs_left.extend(parts());
        self.leaks.dirs_left = self.dirs_settled().await;
    }

    // -------------------------------------------------------------- the page check

    /// Types, clicks and scrolls on the fixture through the live channel, plays the sound
    /// page's two tones, scrolls one public page, and checks each page took it.
    async fn page_check(&mut self, fixture: &Fixture) {
        let profile = self.profiles[0].clone();
        let viewer = match Viewer::open(self.connection.clone(), profile.clone(), None).await {
            Ok(viewer) => viewer,
            Err(error) => {
                self.input
                    .notes
                    .push(format!("The viewer did not open: {error:#}"));
                self.recover(&profile).await;
                return;
            }
        };
        self.input.checked = true;
        if let Err(error) = self.fixture_check(&viewer, fixture).await {
            self.input.notes.push(format!("{error:#}"));
        }
        if let Err(error) = self.sound_check(&viewer, fixture).await {
            self.audio.notes.push(format!("{error:#}"));
        }
        if let Some(url) = self.options.public_url.clone() {
            let mut public = Public {
                url,
                ..Public::default()
            };
            if let Err(error) = self.public_check(&viewer, &mut public).await {
                self.input.notes.push(format!("{error:#}"));
            }
            self.input.public = Some(public);
        }
        self.stream_encoder = viewer.encoder();
        self.recover(&profile).await;
        println!(
            "page check: click {}, keys {}, wheel {}; sound: element {}, Web Audio {}",
            yes(self.input.click_ok),
            yes(self.input.keys_ok),
            yes(self.input.wheel_ok),
            yes(self.audio.element.heard()),
            yes(self.audio.web_audio.heard())
        );
    }

    async fn fixture_check(&mut self, viewer: &Viewer, fixture: &Fixture) -> Result<()> {
        viewer.navigate(&format!("{}/", fixture.origin)).await?;
        viewer
            .settle(Duration::from_millis(300), Duration::from_secs(5))
            .await;
        // Click into the text field.
        let field = at(FIELD);
        let downs = marker(viewer).downs;
        let since = now_us();
        viewer.send(input::moved(field));
        viewer.send(input::button(field, 0, true));
        viewer.send(input::button(field, 0, false));
        self.input.click_ok = viewer
            .wait_for(since, ANSWER, |p| p.marker.is_some_and(|m| m.downs > downs))
            .await
            .is_some();
        // Type five letters into it.
        let keys = marker(viewer).keys;
        let since = now_us();
        for (code, key) in [
            ("KeyK", "k"),
            ("KeyA", "a"),
            ("KeyN", "n"),
            ("KeyT", "t"),
            ("KeyO", "o"),
        ] {
            tap(viewer, code, key);
        }
        self.input.keys_ok = viewer
            .wait_for(since, ANSWER, |p| {
                p.marker.is_some_and(|m| m.keys >= keys + 5)
            })
            .await
            .is_some();
        // Wheel notches and a touchpad pan over the page.
        let middle = at((640.0, 500.0));
        let before = viewer.latest();
        let wheels = before
            .as_ref()
            .and_then(|p| p.marker)
            .map_or(0, |m| m.wheel);
        let since = now_us();
        viewer.send(input::moved(middle));
        for _ in 0..3 {
            viewer.send(input::wheel(middle, WheelDelta::Lines { x: 0.0, y: 3.0 }));
        }
        for _ in 0..5 {
            viewer.send(input::pan(middle, 0.0, 40.0));
            tokio::time::sleep(Duration::from_millis(16)).await;
        }
        self.input.wheel_ok = viewer
            .wait_for(since, ANSWER, |p| {
                p.marker.is_some_and(|m| m.wheel > wheels)
            })
            .await
            .is_some();
        self.input.fixture_scrolled = match &before {
            Some(before) => viewer
                .wait_for(since, ANSWER, |p| scrolled(before, p))
                .await
                .is_some(),
            None => false,
        };
        viewer.save_latest(&self.options.out.join("fixture.png"));
        Ok(())
    }

    /// Clicks the sound page's audio element, then its Web Audio tone, and listens for each
    /// on the live stream.
    async fn sound_check(&mut self, viewer: &Viewer, fixture: &Fixture) -> Result<()> {
        viewer
            .navigate(&format!("{}/sound", fixture.origin))
            .await?;
        viewer
            .settle(Duration::from_millis(300), Duration::from_secs(5))
            .await;
        self.audio.checked = true;
        self.audio.element = listen(viewer, ELEMENT_TONE).await;
        self.audio.web_audio = listen(viewer, WEB_AUDIO_TONE).await;
        // The page says when it could not play a tone, such as a blocked autoplay.
        for report in fixture.reports() {
            if report["t"] == "sound" && report["played"].as_bool() == Some(false) {
                self.audio.notes.push(format!(
                    "The page could not play its {}: {}",
                    report["source"].as_str().unwrap_or("sound"),
                    report["error"].as_str().unwrap_or("no reason given")
                ));
            }
        }
        Ok(())
    }

    async fn public_check(&mut self, viewer: &Viewer, public: &mut Public) -> Result<()> {
        viewer.navigate(&public.url).await?;
        public.loaded = true;
        viewer
            .settle(Duration::from_millis(500), Duration::from_secs(10))
            .await;
        let middle = at((640.0, 450.0));
        let before = viewer
            .latest()
            .context("The public page showed no picture.")?;
        let since = now_us();
        viewer.send(input::moved(middle));
        for _ in 0..6 {
            viewer.send(input::pan(middle, 0.0, 60.0));
            tokio::time::sleep(Duration::from_millis(16)).await;
        }
        public.wheel_ok = viewer
            .wait_for(since, ANSWER, |p| scrolled(&before, p))
            .await
            .is_some();
        viewer
            .settle(Duration::from_millis(500), Duration::from_secs(10))
            .await;
        let before = viewer
            .latest()
            .context("The public page showed no picture.")?;
        let since = now_us();
        tap(viewer, "PageDown", "PageDown");
        public.keys_ok = viewer
            .wait_for(since, ANSWER, |p| scrolled(&before, p))
            .await
            .is_some();
        viewer.save_latest(&self.options.out.join("public.png"));
        Ok(())
    }

    // -------------------------------------------------------------- the report

    fn report(&self) -> Value {
        let lines = self.log.since(self.start_mark);
        let started: Vec<&Line> = lines.iter().filter(|line| line.is_started()).collect();
        let renderer = started
            .iter()
            .rev()
            .find_map(|line| line.field("renderer"))
            .map(str::to_owned);
        let steps: serde_json::Map<String, Value> = START_STEPS
            .iter()
            .map(|name| {
                let values: Vec<f64> = started
                    .iter()
                    .filter_map(|line| line.field(name)?.parse().ok())
                    .collect();
                (name.to_string(), spread(&values))
            })
            .collect();
        let ends: Vec<Value> = lines
            .iter()
            .filter_map(|line| {
                let reason = line.ended()?;
                Some(json!({"reason": reason, "uptime_s": line.field("uptime_s")}))
            })
            .take(20)
            .collect();
        let encoder = lines
            .iter()
            .rev()
            .find_map(Line::encoder)
            .map(|(name, hardware)| json!({"name": name, "hardware": hardware, "from": "daemon log"}))
            .or_else(|| {
                self.stream_encoder.as_ref().map(|encoder| {
                    json!({"name": encoder.name, "hardware": encoder.hardware, "from": "stream"})
                })
            });
        let counted: Vec<&Scenario> = self
            .scenarios
            .iter()
            .filter(|scenario| scenario.na.is_none())
            .collect();
        let attempted: usize = counted.iter().map(|scenario| scenario.attempted).sum();
        let succeeded: usize = counted.iter().map(|scenario| scenario.succeeded).sum();
        let opens: Vec<f64> = counted
            .iter()
            .flat_map(|scenario| scenario.open.iter().copied())
            .collect();
        let pictures: Vec<f64> = counted
            .iter()
            .flat_map(|scenario| scenario.picture.iter().copied())
            .collect();
        let picture_p95 = percentile(&pictures, 0.95);
        let budget_ok = picture_p95.is_some_and(|p95| p95 <= self.options.picture_p95_ms);
        let input = &self.input;
        let public_ok = input
            .public
            .as_ref()
            .is_none_or(|public| public.loaded && public.wheel_ok && public.keys_ok);
        let input_ok =
            input.checked && input.click_ok && input.keys_ok && input.wheel_ok && public_ok;
        let audio = &self.audio;
        let audio_ok = audio.ok();
        let mut failures: Vec<String> = Vec::new();
        for scenario in &counted {
            if !scenario.ok() {
                failures.push(format!(
                    "{}: {} of {} worked",
                    scenario.name, scenario.succeeded, scenario.attempted
                ));
            }
        }
        if !self.leaks.ok() {
            failures.push("something was left behind (see leaks)".into());
        }
        if !input_ok {
            failures.push("the page did not take every input (see input)".into());
        }
        if !audio_ok {
            failures.push("the page's sound did not reach the viewer (see audio)".into());
        }
        if !budget_ok {
            failures.push(format!(
                "first picture p95 {} ms is over {} ms",
                picture_p95.map_or("-".into(), |p95| format!("{p95:.0}")),
                self.options.picture_p95_ms
            ));
        }
        let leaks = &self.leaks;
        json!({
            "os": std::env::consts::OS,
            "label": self.options.label,
            "renderer": renderer,
            "encoder": encoder,
            "scenarios": self.scenarios.iter().map(Scenario::json).collect::<Vec<_>>(),
            "leaks": {
                "fds_before": leaks.before.map(|counts| counts.files),
                "fds_after": leaks.after.map(|counts| counts.files),
                "threads_before": leaks.before.map(|counts| counts.threads),
                "threads_after": leaks.after.map(|counts| counts.threads),
                "procs_left": leaks.procs_left.len(),
                "dirs_left": leaks.dirs_left.len(),
                "fds_are": if cfg!(windows) { "handles" } else { "open files" },
                "na": (leaks.before.is_none()).then_some("the system did not give the daemon's counts"),
                "samples": leaks.samples.iter().map(|(cycle, counts)| json!({
                    "cycle": cycle, "fds": counts.files, "threads": counts.threads,
                })).collect::<Vec<_>>(),
                "procs": leaks.procs_left.iter().map(|p| format!("{} ({})", p.program, p.pid)).collect::<Vec<_>>(),
                "dirs": leaks.dirs_left.iter().map(|dir| dir.display().to_string()).collect::<Vec<_>>(),
            },
            "input": {
                "keys_ok": input.keys_ok,
                "wheel_ok": input.wheel_ok,
                "click_ok": input.click_ok,
                "checked": input.checked,
                "fixture_scrolled": input.fixture_scrolled,
                "public": input.public.as_ref().map(|public| json!({
                    "url": public.url,
                    "loaded": public.loaded,
                    "wheel_ok": public.wheel_ok,
                    "keys_ok": public.keys_ok,
                })),
                "notes": input.notes,
            },
            "audio": {
                "checked": audio.checked,
                "element": audio.element.json(ELEMENT_TONE.1),
                "web_audio": audio.web_audio.json(WEB_AUDIO_TONE.1),
                "notes": audio.notes,
            },
            "launch_steps": steps,
            "session_ends": ends,
            "summary": {
                "launches_attempted": attempted,
                "launches_succeeded": succeeded,
                "open_p50_ms": percentile(&opens, 0.5).map(round1),
                "open_p95_ms": percentile(&opens, 0.95).map(round1),
                "first_picture_p50_ms": percentile(&pictures, 0.5).map(round1),
                "first_picture_p95_ms": picture_p95.map(round1),
                "first_picture_p95_budget_ms": self.options.picture_p95_ms,
                "input_ok": input_ok,
                "audio_ok": audio_ok,
                "hardware_encode": encoder.as_ref().and_then(|e| e["hardware"].as_bool()),
            },
            "failures": failures,
            "passed": failures.is_empty(),
        })
    }
}

/// A point in page pixels as the fractions the live channel carries.
fn at((x, y): (f64, f64)) -> (f64, f64) {
    (
        (x / f64::from(WIDTH - 1)).clamp(0.0, 1.0),
        (y / f64::from(HEIGHT - 1)).clamp(0.0, 1.0),
    )
}

fn marker(viewer: &Viewer) -> crate::viewer::Marker {
    viewer
        .latest()
        .and_then(|picture| picture.marker)
        .unwrap_or_default()
}

fn tap(viewer: &Viewer, code: &str, key: &str) {
    for down in [true, false] {
        if let Some(event) = input::key(code, key, down, false) {
            viewer.send(event);
        }
    }
}

/// Clicks a tone's point and waits up to [`SOUND_LIMIT`] for the viewer to hear it at its
/// pitch.
async fn listen(viewer: &Viewer, (point, hz): ((f64, f64), f64)) -> Tone {
    let point = at(point);
    let since = now_us();
    viewer.send(input::moved(point));
    viewer.send(input::button(point, 0, true));
    viewer.send(input::button(point, 0, false));
    let started = Instant::now();
    loop {
        let heard = pitch::find(&viewer.samples_since(since), hz);
        if heard.at.is_some() || started.elapsed() >= SOUND_LIMIT {
            return Tone {
                after_ms: heard.at.map(|at| at.saturating_sub(since) as f64 / 1000.0),
                share: heard.share,
                rms: heard.rms,
            };
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// The page moved: the engine reports another scroll position, or the content changed.
fn scrolled(before: &Picture, picture: &Picture) -> bool {
    match (before.y, picture.y) {
        (Some(from), Some(to)) => (to - from).abs() >= 1.0,
        _ => picture.content != before.content,
    }
}

/// Which of `processes` still run after [`SETTLE_LIMIT`] at most.
async fn gone(processes: &[Process]) -> Vec<Process> {
    wait(SETTLE_LIMIT, || {
        procs::still_running(&procs::table(), processes)
            .is_empty()
            .then_some(())
    })
    .await;
    procs::still_running(&procs::table(), processes)
}

fn names(processes: &[Process]) -> String {
    processes
        .iter()
        .map(|process| format!("{} ({})", process.program, process.pid))
        .collect::<Vec<_>>()
        .join(", ")
}

fn yes(ok: bool) -> &'static str {
    if ok {
        "yes"
    } else {
        "no"
    }
}

/// The report in plain lines: per scenario, then what was left, input and the encoder.
pub fn text(report: &Value) -> String {
    let mut lines = vec![format!(
        "Browser launch check on {} ({}): {}",
        report["os"].as_str().unwrap_or("?"),
        report["label"].as_str().unwrap_or(""),
        if report["passed"].as_bool() == Some(true) {
            "passed"
        } else {
            "FAILED"
        }
    )];
    let number = |value: &Value| value.as_f64().map_or("-".into(), |n| format!("{n:.0}"));
    for scenario in report["scenarios"].as_array().into_iter().flatten() {
        let name = scenario["name"].as_str().unwrap_or("?");
        if let Some(na) = scenario["na"].as_str() {
            lines.push(format!("  {name}: n/a ({na})"));
            continue;
        }
        lines.push(format!(
            "  {name}: {}/{} worked; open p50 {} p95 {} ms; first picture p50 {} p95 {} ms; close p95 {} ms",
            scenario["succeeded"],
            scenario["attempted"],
            number(&scenario["open_ms"]["p50"]),
            number(&scenario["open_ms"]["p95"]),
            number(&scenario["first_picture_ms"]["p50"]),
            number(&scenario["first_picture_ms"]["p95"]),
            number(&scenario["close_ms"]["p95"]),
        ));
        for failure in scenario["failures"]
            .as_array()
            .into_iter()
            .flatten()
            .take(5)
        {
            lines.push(format!(
                "    #{} {} ({}): {}",
                failure["cycle"],
                failure["step"].as_str().unwrap_or(""),
                failure["cause"].as_str().unwrap_or(""),
                failure["detail"]
                    .as_str()
                    .unwrap_or("")
                    .lines()
                    .last()
                    .unwrap_or("")
            ));
        }
    }
    let leaks = &report["leaks"];
    lines.push(format!(
        "  left behind: {} processes, {} folders; daemon {} {} -> {}, threads {} -> {}",
        leaks["procs_left"],
        leaks["dirs_left"],
        leaks["fds_are"].as_str().unwrap_or("files"),
        number(&leaks["fds_before"]),
        number(&leaks["fds_after"]),
        number(&leaks["threads_before"]),
        number(&leaks["threads_after"]),
    ));
    let input = &report["input"];
    let flag = |value: &Value| {
        if value.as_bool() == Some(true) {
            "yes"
        } else {
            "no"
        }
    };
    lines.push(format!(
        "  input: click {}, keys {}, wheel {}{}",
        flag(&input["click_ok"]),
        flag(&input["keys_ok"]),
        flag(&input["wheel_ok"]),
        match input["public"].as_object() {
            Some(public) => format!(
                "; {} wheel {}, keys {}",
                public["url"].as_str().unwrap_or(""),
                flag(&public["wheel_ok"]),
                flag(&public["keys_ok"])
            ),
            None => String::new(),
        }
    ));
    let audio = &report["audio"];
    let tone = |name: &str, value: &Value| match value["after_ms"].as_f64() {
        Some(ms) => format!(
            "{name} {} Hz yes after {ms:.0} ms",
            number(&value["pitch_hz"])
        ),
        None => format!(
            "{name} {} Hz no (share {}, level {})",
            number(&value["pitch_hz"]),
            value["share"]
                .as_f64()
                .map_or("-".into(), |share| format!("{share:.2}")),
            number(&value["rms"])
        ),
    };
    lines.push(format!(
        "  sound: {}, {}",
        tone("element", &audio["element"]),
        tone("Web Audio", &audio["web_audio"])
    ));
    let summary = &report["summary"];
    lines.push(format!(
        "  launches {}/{}; open p50 {} p95 {} ms; encoder {} ({}); renderer {}",
        summary["launches_succeeded"],
        summary["launches_attempted"],
        number(&summary["open_p50_ms"]),
        number(&summary["open_p95_ms"]),
        report["encoder"]["name"].as_str().unwrap_or("unknown"),
        match report["encoder"]["hardware"].as_bool() {
            Some(true) => "hardware",
            Some(false) => "software",
            None => "-",
        },
        report["renderer"].as_str().unwrap_or("unknown"),
    ));
    for failure in report["failures"].as_array().into_iter().flatten() {
        lines.push(format!("  FAILED: {}", failure.as_str().unwrap_or("")));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spreads_use_the_nearest_rank_and_round() {
        let values: Vec<f64> = (1..=20).map(|n| f64::from(n) + 0.04).collect();
        let spread = spread(&values);
        assert_eq!(spread["p50"], json!(10.0));
        assert_eq!(spread["p95"], json!(19.0));
        assert_eq!(spread["max"], json!(20.0));
        let empty = super::spread(&[]);
        assert!(empty["p50"].is_null() && empty["max"].is_null());
    }

    #[test]
    fn a_scenario_passes_only_when_every_try_worked() {
        let mut scenario = Scenario::new("x");
        scenario.attempted = 2;
        scenario.passed(Times {
            open_ms: 1.0,
            picture_ms: 2.0,
            close_ms: 3.0,
        });
        assert!(!scenario.ok());
        scenario.passed(Times {
            open_ms: 1.0,
            picture_ms: 2.0,
            close_ms: 3.0,
        });
        assert!(scenario.ok());
        let mut na = Scenario::new("y");
        na.na = Some("not here");
        assert!(na.ok());
    }

    #[test]
    fn leaks_allow_a_little_slack_and_nothing_left() {
        let mut leaks = Leaks {
            before: Some(Counts {
                files: 40,
                threads: 30,
            }),
            after: Some(Counts {
                files: 40 + procs::FILE_SLACK,
                threads: 30 + procs::THREAD_SLACK,
            }),
            ..Leaks::default()
        };
        assert!(leaks.ok());
        leaks.after = Some(Counts {
            files: 41 + procs::FILE_SLACK,
            threads: 30,
        });
        assert!(!leaks.ok());
        leaks.after = leaks.before;
        leaks.dirs_left.push("/tmp/kanto-browser-x".into());
        assert!(!leaks.ok());
    }

    #[test]
    fn refusals_name_their_cause() {
        let missed = refused("open", Refusal::Browser(BrowserError::Busy));
        assert_eq!((missed.step, missed.cause.as_str()), ("open", "busy"));
        let missed = refused(
            "open",
            Refusal::Browser(BrowserError::Unavailable {
                detail: "engine missing".into(),
            }),
        );
        assert_eq!(missed.cause, "unavailable");
        assert_eq!(missed.detail, "engine missing");
        let missed = refused("close", Refusal::Timeout(Duration::from_secs(60)));
        assert_eq!(missed.cause, "timeout");
    }

    #[test]
    fn options_need_out_and_the_daemon_pid() {
        fn parse(args: &[&str]) -> Result<Options> {
            Options::parse(args.iter().map(|arg| arg.to_string()))
        }
        assert!(parse(&["--out", "x"]).is_err());
        let options = parse(&["--out", "x", "--daemon-pid", "42", "--public-url", "none"]).unwrap();
        assert_eq!(options.daemon_pid, 42);
        assert_eq!(options.cycles, 50);
        assert!(options.public_url.is_none());
        assert!(parse(&["--out", "x", "--daemon-pid", "42", "--cycles", "0"]).is_err());
    }

    #[test]
    fn page_points_become_fractions() {
        assert_eq!(at((0.0, 0.0)), (0.0, 0.0));
        assert_eq!(
            at((f64::from(WIDTH - 1), f64::from(HEIGHT - 1))),
            (1.0, 1.0)
        );
        assert_eq!(at((5000.0, -3.0)), (1.0, 0.0));
    }

    #[test]
    fn sound_works_only_when_both_tones_were_heard() {
        let heard = Tone {
            after_ms: Some(312.44),
            share: 0.987,
            rms: 11_312.6,
        };
        let mut audio = Audio {
            element: heard,
            ..Audio::default()
        };
        assert!(!audio.ok(), "not checked");
        audio.checked = true;
        assert!(!audio.ok(), "the Web Audio tone was not heard");
        audio.web_audio = heard;
        assert!(audio.ok());
        assert_eq!(
            heard.json(ELEMENT_TONE.1),
            json!({"pitch_hz": 440.0, "heard": true, "after_ms": 312.4, "share": 0.99, "rms": 11313.0})
        );
        assert_eq!(
            Tone::default().json(WEB_AUDIO_TONE.1)["heard"],
            json!(false)
        );
    }

    #[test]
    fn the_text_report_names_each_scenario() {
        let mut scenario = Scenario::new("sequential");
        scenario.attempted = 1;
        scenario.failures.push(Failure {
            cycle: 0,
            step: "engine".into(),
            cause: "engine_exited".into(),
            detail: "first\nlast line".into(),
        });
        let report = json!({
            "os": "linux", "label": "t", "passed": false,
            "scenarios": [scenario.json()],
            "leaks": {"procs_left": 0, "dirs_left": 0},
            "input": {}, "summary": {}, "encoder": null,
            "audio": {
                "element": {"pitch_hz": 440.0, "after_ms": 312.4},
                "web_audio": {"pitch_hz": 1000.0, "share": 0.12, "rms": 0.0},
            },
            "failures": ["sequential: 0 of 1 worked"],
        });
        let text = text(&report);
        assert!(text.contains("FAILED"));
        assert!(text.contains(
            "sound: element 440 Hz yes after 312 ms, Web Audio 1000 Hz no (share 0.12, level 0)"
        ));
        assert!(text.contains("sequential: 0/1 worked"));
        assert!(text.contains("#0 engine (engine_exited): last line"));
    }
}
