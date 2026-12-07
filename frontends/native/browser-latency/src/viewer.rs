//! A live browser viewer made of the apps' own client code: the session stream, the input
//! data channel and the shared live pipeline (kanto-live), which decodes on the system's
//! video hardware first, as every native app does. It notes when each picture arrived and
//! was decoded, reads the fixture's marker out of the decoded pixels, and sends input
//! stamped with this machine's monotonic clock, which the daemon and the engine share.
use crate::app::{self, AppLink, AppTrace, Injector};
use anyhow::{bail, Context as _, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use kanto_client::{
    browser_live,
    browser_sessions::{BrowserEvents as _, BrowserSessionConnection as _},
    native::NativeConnection,
};
use kanto_contracts::browser::*;
use kanto_live::{
    input::{self, us_key},
    native::{InputChannel, LiveFrame, Pipeline, MAX_BACKLOG},
    stats::Stats,
    DecoderKind, Output, Picture as Decoded,
};
use std::{
    collections::{HashMap, VecDeque},
    io::Write as _,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex, OnceLock,
    },
    time::Duration,
};

pub const WIDTH: u32 = 1280;
pub const HEIGHT: u32 = 800;
/// The fixture's marker: 12-pixel cells, a sync row and six 14-bit fields.
const CELL: u32 = 12;
const SYNC_ROW: u16 = 0xACE2;
const MARKER_ROWS: u32 = 7;
/// Content rows start below the fixture's fixed controls.
const CONTENT_TOP: u32 = 100;
/// The content signature's cells.
const GRID: u32 = 4;
/// The strip at the right edge the content signature leaves out.
const SCROLLBAR: u32 = 24;

pub use crate::clock::now_us;

/// What the fixture page last handled, as its marker shows it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Marker {
    pub x: u32,
    pub y: u32,
    pub wheel: u32,
    pub keys: u32,
    pub selection: u32,
    pub downs: u32,
}

#[derive(Clone, Debug)]
pub struct Picture {
    /// When the stream event arrived and when it was decoded, this machine's clock.
    pub received: u64,
    pub decoded: u64,
    pub timing: Option<BrowserVideoTiming>,
    /// Where the page was scrolled and how far it goes, as the engine reported.
    pub y: Option<f64>,
    pub max_y: Option<f64>,
    pub marker: Option<Marker>,
    /// A signature of the page below the fixture's controls.
    pub content: u64,
    /// The colours at the points the current check watches.
    pub probes: Vec<[u8; 3]>,
    /// The mean brightness of the region the current check watches.
    pub luma: Option<f64>,
    /// How wide the change against the baseline is, in pixels; 0 when none is set.
    pub changed_width: u32,
    /// How many cells of the page differ from the baseline, leaving out the fixture's
    /// marker and the overlay scrollbar strip; 0 when none is set.
    pub changed_cells: u32,
    /// Anything a viewer would see changed since the picture before.
    pub changed: bool,
    /// Pictures decoded since the one before that were never shown.
    pub skipped: u32,
}

impl Picture {
    pub fn latency_from(&self, stamp: u64) -> f64 {
        self.decoded.saturating_sub(stamp) as f64 / 1000.0
    }
}

/// What the reader samples in each picture for the current check, in page pixels.
#[derive(Default)]
struct Probes {
    points: Vec<(u32, u32)>,
    luma: Option<(u32, u32, u32, u32)>,
    baseline: Option<Vec<u8>>,
    /// Columns at the left edge the content signature leaves out: the fixture's video.
    left: u32,
}

pub struct Sound {
    pub received: u64,
    pub frames: usize,
    pub rms: f64,
    /// The first frame louder than the onset level.
    pub onset: Option<usize>,
}

#[derive(Default)]
struct Shared {
    pictures: Vec<Picture>,
    sounds: Vec<Sound>,
    /// The last [`SAMPLE_CHUNKS`] chunks of sound as received, for the pitch checks.
    samples: VecDeque<(u64, Vec<i16>)>,
    view: Option<BrowserSessionView>,
    viewer: Option<u64>,
    probes: Probes,
    grid: Vec<u8>,
    last: Option<(u32, u32, Vec<u8>)>,
    ended: bool,
    /// The engine's encoder, as the stream's latest configuration named it.
    encoder: Option<BrowserVideoEncoder>,
}

pub struct Viewer {
    connection: NativeConnection,
    profile: String,
    shared: Arc<Mutex<Shared>>,
    pipeline: Arc<Pipeline>,
    /// This viewer's live channel and input lease; None while the desktop app holds the
    /// input and this viewer only watches.
    live: Option<(InputChannel, BrowserInputLease)>,
    /// The desktop app's pointer and keyboard, when the checks time the app.
    app: Option<Mutex<Injector>>,
    /// What kind each input sent into the app was, by its stamp.
    kinds: Mutex<HashMap<u64, &'static str>>,
    last_stamp: AtomicU64,
    pub dropped: AtomicU64,
}

const ONSET_LEVEL: i32 = 3000;
/// Ten seconds of the stream's 20 ms sound chunks.
const SAMPLE_CHUNKS: usize = 500;

impl Viewer {
    /// Opens the browser, watches it, takes the input and opens the live channel, as the
    /// apps do when a person opens the browser panel. With `app`, the desktop app takes
    /// the input and this viewer only watches, to read what the page shows: it watches the
    /// browser the app's panel opens, a person's default profile, whatever `profile` says.
    pub async fn open(
        connection: NativeConnection,
        profile: String,
        app: Option<&AppLink>,
    ) -> Result<Self> {
        let profile = match app {
            Some(_) => {
                session(&connection, "", BrowserSessionAction::Open)
                    .await?
                    .profile
            }
            None => {
                session(&connection, &profile, BrowserSessionAction::Open).await?;
                profile
            }
        };
        let open = |action| {
            let connection = connection.clone();
            let profile = profile.clone();
            async move { session(&connection, &profile, action).await }
        };
        let mut events = connection
            .browser_session_stream(profile.clone())
            .await
            .map_err(|error| anyhow::anyhow!("The session stream did not open: {error:?}"))?;
        let shared = Arc::new(Mutex::new(Shared::default()));
        // The live channel once it is open: the decoder asks it for key pictures first.
        let live_channel = Arc::new(OnceLock::new());
        let pipeline = start_pipeline(&connection, &profile, &shared, live_channel.clone())?;
        let (reader, feed) = (shared.clone(), pipeline.clone());
        tokio::spawn(async move {
            loop {
                match events.next().await {
                    Ok(Some(event)) => {
                        // As the apps do: stop reading while the decoder is this far
                        // behind, so the runtime sees this viewer lag and sends it a gap
                        // and a key picture.
                        while feed.backlog() >= MAX_BACKLOG {
                            tokio::time::sleep(Duration::from_millis(1)).await;
                        }
                        receive(&reader, &feed, event);
                    }
                    _ => break,
                }
            }
            reader.lock().expect("viewer").ended = true;
        });
        let (session_id, viewer) = wait(Duration::from_secs(60), || {
            let shared = shared.lock().expect("viewer");
            let view = shared.view.as_ref()?;
            (view.phase == BrowserPhase::Running).then_some((view.session, shared.viewer?))
        })
        .await
        .context("The browser did not start for this viewer.")?;
        if let Some(link) = app {
            // The app takes the input itself, as it does for a person. With the agent in
            // full control it would ask first, so the agent gets read-only access here.
            let grant = shared
                .lock()
                .expect("viewer")
                .view
                .as_ref()
                .map(|view| view.agent_grant);
            if grant == Some(BrowserGrant::Full) {
                match connection
                    .set_browser_grant(profile.clone(), BrowserGrant::ReadOnly)
                    .await
                {
                    Ok(Ok(_)) => {}
                    Ok(Err(error)) => {
                        bail!("The browser refused read-only agent access: {error:?}")
                    }
                    Err(error) => bail!("The grant request failed: {error:?}"),
                }
            }
            let this = Self {
                connection,
                profile,
                shared,
                pipeline,
                live: None,
                app: Some(Mutex::new(Injector::start(link)?)),
                kinds: Mutex::new(HashMap::new()),
                last_stamp: AtomicU64::new(0),
                dropped: AtomicU64::new(0),
            };
            // Leader, then n: a chat, whose side panel holds the browser.
            this.leader("KeyN", "n").await;
            return Ok(this);
        }
        let taken = open(BrowserSessionAction::Control {
            control: BrowserControl::Take,
        })
        .await?;
        let lease = taken
            .input_lease
            .filter(|_| taken.holds_input)
            .context("The browser did not hand this viewer its input.")?;
        let (channel, work) =
            browser_live::open(connection.clone(), profile.clone(), session_id, viewer);
        tokio::spawn(work);
        let _ = live_channel.set(channel.clone());
        wait(Duration::from_secs(20), || channel.is_open().then_some(()))
            .await
            .context("The live input channel did not open.")?;
        let this = Self {
            connection,
            profile,
            shared,
            pipeline,
            live: Some((channel, lease)),
            app: None,
            kinds: Mutex::new(HashMap::new()),
            last_stamp: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
        };
        this.command(BrowserCommand::Resize {
            width: WIDTH,
            height: HEIGHT,
            device_scale_factor: 1.0,
        })
        .await?;
        this.command(BrowserCommand::Focus { focused: true })
            .await?;
        Ok(this)
    }

    /// One command over HTTP, the way the apps send navigation and agent-style clicks.
    pub async fn command(&self, command: BrowserCommand) -> Result<BrowserSessionView> {
        let Some((_, lease)) = &self.live else {
            bail!("the desktop app holds the input; this viewer only watches");
        };
        session(
            &self.connection,
            &self.profile,
            BrowserSessionAction::Input {
                lease: *lease,
                command,
            },
        )
        .await
    }

    /// The agent's type action over the daemon: the command the agent's browser tool sends,
    /// typed by the engine itself. While the desktop app holds the input, this viewer takes
    /// it for the one command and gives it back to the agent after.
    pub async fn agent_type(&self, text: &str) -> Result<()> {
        let command = BrowserCommand::Type { text: text.into() };
        if self.live.is_some() {
            return self.command(command).await.map(drop);
        }
        let taken = session(
            &self.connection,
            &self.profile,
            BrowserSessionAction::Control {
                control: BrowserControl::Take,
            },
        )
        .await?;
        let lease = taken
            .input_lease
            .filter(|_| taken.holds_input)
            .context("The browser did not hand this viewer its input.")?;
        let typed = session(
            &self.connection,
            &self.profile,
            BrowserSessionAction::Input { lease, command },
        )
        .await;
        let released = session(
            &self.connection,
            &self.profile,
            BrowserSessionAction::Control {
                control: BrowserControl::Release { lease },
            },
        )
        .await;
        typed?;
        released.map(drop)
    }

    /// True when the checks time the desktop app.
    pub fn is_app(&self) -> bool {
        self.app.is_some()
    }

    /// The kind of the input sent into the app with `stamp`.
    pub fn kind_of(&self, stamp: u64) -> Option<&'static str> {
        self.kinds.lock().expect("kinds").get(&stamp).copied()
    }

    /// Where the app shows the page, for its pointer.
    pub fn set_app_area(&self, area: [i64; 6]) -> bool {
        self.app
            .as_ref()
            .is_some_and(|app| app.lock().expect("injector").area(area))
    }

    /// Leader (Ctrl+Space), then `code`: one of the app's single-key commands.
    async fn leader(&self, code: &str, key: &str) {
        self.key(("ControlLeft", "Control"), true, false);
        self.key(("Space", " "), true, true);
        self.key(("Space", " "), false, true);
        self.key(("ControlLeft", "Control"), false, false);
        tokio::time::sleep(Duration::from_millis(250)).await;
        self.tap(code, key, false);
        tokio::time::sleep(Duration::from_millis(500)).await;
    }

    fn tap(&self, code: &str, key: &str, shift: bool) {
        if shift {
            self.key(("ShiftLeft", "Shift"), true, false);
        }
        self.key((code, key), true, false);
        self.key((code, key), false, false);
        if shift {
            self.key(("ShiftLeft", "Shift"), false, false);
        }
    }

    /// One physical key, as the apps' shared key rules put it; one they would not send
    /// counts as dropped.
    fn key(&self, (code, key): (&str, &str), down: bool, shortcut: bool) {
        match input::key(code, key, down, shortcut) {
            Some(event) => {
                self.send(event);
            }
            None => {
                self.dropped.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    /// Types `url` into the app's address bar and opens it, as a person does.
    async fn type_address(&self, url: &str) -> Result<()> {
        self.leader("KeyA", "a").await;
        for character in url.chars() {
            let (code, shift) = us_key(character)
                .with_context(|| format!("{character:?} has no key on a US keyboard"))?;
            self.tap(&code, &character.to_string(), shift);
            tokio::time::sleep(Duration::from_millis(4)).await;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        self.tap("Enter", "Enter", false);
        Ok(())
    }

    /// Opens `url` and waits until the active tab has loaded it and a picture arrived.
    pub async fn navigate(&self, url: &str) -> Result<()> {
        if self.app.is_some() {
            // Typed keys can land before the app's panel is ready for them: type again.
            for _ in 0..2 {
                if self
                    .navigate_once(url, Duration::from_secs(20))
                    .await
                    .is_ok()
                {
                    return Ok(());
                }
            }
        }
        self.navigate_once(url, Duration::from_secs(45)).await
    }

    async fn navigate_once(&self, url: &str, limit: Duration) -> Result<()> {
        let started = now_us();
        if self.app.is_some() {
            self.type_address(url).await?;
        } else {
            self.command(BrowserCommand::Navigate {
                url: url.into(),
                target: None,
            })
            .await?;
        }
        let app = self.app.is_some();
        tokio::time::sleep(Duration::from_millis(300)).await;
        wait(limit, || {
            let shared = self.shared.lock().expect("viewer");
            let tab = shared
                .view
                .as_ref()?
                .tabs
                .iter()
                .find(|tab| tab.active)?
                .clone();
            let shown = shared.pictures.last().is_some_and(|p| p.received > started);
            // The app opens what was typed; this viewer's own command needs no check.
            let opened = !app || tab.url == url;
            (!tab.loading && shown && opened).then_some(())
        })
        .await
        .with_context(|| format!("{url} did not finish loading."))
    }

    pub fn active_url(&self) -> String {
        let shared = self.shared.lock().expect("viewer");
        shared
            .view
            .as_ref()
            .and_then(|view| view.tabs.iter().find(|tab| tab.active))
            .map(|tab| tab.url.clone())
            .unwrap_or_default()
    }

    /// Sends one event on the live channel, stamped with when it went. A full channel
    /// waits rather than drops; an event still not taken after two seconds counts as dropped.
    pub fn send(&self, event: BrowserInputEvent) -> u64 {
        if let Some(app) = &self.app {
            // Stamped before it goes, so the app's display and the app count in full.
            let mut stamp = now_us();
            let previous = self.last_stamp.load(Ordering::Relaxed);
            if stamp <= previous {
                stamp = previous + 1;
            }
            self.last_stamp.store(stamp, Ordering::Relaxed);
            if !app.lock().expect("injector").event(&event) {
                self.dropped.fetch_add(1, Ordering::Relaxed);
                return 0;
            }
            self.kinds
                .lock()
                .expect("kinds")
                .insert(stamp, app::kind(&event));
            return stamp;
        }
        let Some((channel, lease)) = &self.live else {
            return 0;
        };
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        loop {
            let mut stamp = now_us();
            let previous = self.last_stamp.load(Ordering::Relaxed);
            if stamp <= previous {
                stamp = previous + 1;
            }
            let input = BrowserInput {
                lease: *lease,
                event: event.clone(),
                trace: Some(stamp),
            };
            if channel.send(&input) {
                self.last_stamp.store(stamp, Ordering::Relaxed);
                return stamp;
            }
            if std::time::Instant::now() > deadline {
                self.dropped.fetch_add(1, Ordering::Relaxed);
                return 0;
            }
            std::thread::sleep(Duration::from_micros(200));
        }
    }

    /// Sends `events` at their offsets from now, in microseconds, without waiting for
    /// any answer. Returns each event's stamp.
    pub fn pace(&self, events: &[(u64, BrowserInputEvent)]) -> Vec<u64> {
        tokio::task::block_in_place(|| {
            let start = now_us();
            events
                .iter()
                .map(|(offset, event)| {
                    let due = start + offset;
                    loop {
                        let now = now_us();
                        if now >= due {
                            break;
                        }
                        if due - now > 1500 {
                            std::thread::sleep(Duration::from_micros(due - now - 1000));
                        } else {
                            std::hint::spin_loop();
                        }
                    }
                    self.send(event.clone())
                })
                .collect()
        })
    }

    pub fn watch_points(&self, points: &[(u32, u32)]) {
        self.shared.lock().expect("viewer").probes.points = points.to_vec();
    }

    pub fn watch_luma(&self, region: Option<(u32, u32, u32, u32)>) {
        self.shared.lock().expect("viewer").probes.luma = region;
    }

    /// Leaves `columns` at the page's left edge out of what counts as a change.
    pub fn ignore_left(&self, columns: u32) {
        self.shared.lock().expect("viewer").probes.left = columns;
    }

    /// Later pictures say how wide their change against the latest picture is.
    pub fn set_baseline(&self) {
        let mut shared = self.shared.lock().expect("viewer");
        shared.probes.baseline = Some(shared.grid.clone());
    }

    pub fn clear_baseline(&self) {
        self.shared.lock().expect("viewer").probes.baseline = None;
    }

    pub fn pictures_since(&self, since: u64) -> Vec<Picture> {
        let shared = self.shared.lock().expect("viewer");
        let first = shared.pictures.partition_point(|p| p.received < since);
        shared.pictures[first..].to_vec()
    }

    pub fn latest(&self) -> Option<Picture> {
        self.shared.lock().expect("viewer").pictures.last().cloned()
    }

    pub fn sounds_since(&self, since: u64) -> Vec<(u64, usize, f64, Option<usize>)> {
        let shared = self.shared.lock().expect("viewer");
        shared
            .sounds
            .iter()
            .filter(|sound| sound.received >= since)
            .map(|sound| (sound.received, sound.frames, sound.rms, sound.onset))
            .collect()
    }

    /// The sound received since `since`: when each chunk came and its 48 kHz interleaved
    /// stereo samples, from the last ten seconds.
    pub fn samples_since(&self, since: u64) -> Vec<(u64, Vec<i16>)> {
        let shared = self.shared.lock().expect("viewer");
        shared
            .samples
            .iter()
            .filter(|(received, _)| *received >= since)
            .cloned()
            .collect()
    }

    pub fn ended(&self) -> bool {
        self.shared.lock().expect("viewer").ended
    }

    /// The first picture that arrived after `since` and satisfies `answer`.
    pub async fn wait_for(
        &self,
        since: u64,
        timeout: Duration,
        answer: impl Fn(&Picture) -> bool,
    ) -> Option<Picture> {
        let deadline = now_us() + timeout.as_micros() as u64;
        let mut from = 0;
        loop {
            {
                let shared = self.shared.lock().expect("viewer");
                if from == 0 {
                    from = shared.pictures.partition_point(|p| p.received < since);
                }
                if let Some(found) = shared.pictures[from.min(shared.pictures.len())..]
                    .iter()
                    .find(|p| answer(p))
                {
                    return Some(found.clone());
                }
                from = shared.pictures.len().max(from);
            }
            if now_us() > deadline {
                return None;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }

    /// Waits until nothing a viewer sees has changed for `quiet`, at most `limit`.
    pub async fn settle(&self, quiet: Duration, limit: Duration) -> bool {
        let start = now_us();
        let deadline = start + limit.as_micros() as u64;
        loop {
            let last_change = {
                let shared = self.shared.lock().expect("viewer");
                shared
                    .pictures
                    .iter()
                    .rev()
                    .find(|p| p.changed)
                    .map_or(0, |p| p.decoded)
            };
            let now = now_us();
            if now.saturating_sub(last_change.max(start)) >= quiet.as_micros() as u64 {
                return true;
            }
            if now > deadline {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    /// The decoder this viewer's pipeline runs now, hardware or software.
    pub fn decoder(&self) -> Option<DecoderKind> {
        self.pipeline.decoder()
    }

    /// This viewer's pipeline so far.
    pub fn stats(&self) -> Stats {
        self.pipeline.stats()
    }

    /// The engine's encoder, as the stream's latest configuration named it.
    pub fn encoder(&self) -> Option<BrowserVideoEncoder> {
        self.shared.lock().expect("viewer").encoder.clone()
    }

    /// Every picture this viewer read, one JSON line each: the runtime's stamps, this
    /// viewer's, and when the client drew the same capture.
    pub fn write_pictures(&self, path: &std::path::Path, app: Option<&AppTrace>) -> Result<()> {
        let shared = self.shared.lock().expect("viewer");
        let mut out = std::io::BufWriter::new(std::fs::File::create(path)?);
        for picture in &shared.pictures {
            let timing = picture.timing;
            let captured = timing.map(|timing| timing.captured);
            let drawn = app
                .zip(captured)
                .and_then(|(app, captured)| app.drawn(captured).filter(|d| d.captured == captured));
            let line = serde_json::json!({
                "captured": captured,
                "encoded": timing.map(|timing| timing.encoded),
                "relayed": timing.map(|timing| timing.relayed),
                "received": picture.received,
                "decoded": picture.decoded,
                "skipped": picture.skipped,
                "y": picture.y,
                "client": drawn.map(|drawn| serde_json::json!({
                    "received": drawn.received,
                    "decoded": drawn.decoded,
                    "taken": drawn.taken,
                    "drawn": drawn.drawn,
                })),
            });
            writeln!(out, "{line}")?;
        }
        out.flush()?;
        Ok(())
    }

    /// Saves the latest picture as a PNG.
    pub fn save_latest(&self, path: &std::path::Path) {
        let last = self.shared.lock().expect("viewer").last.clone();
        if let Some((width, height, mut pixels)) = last {
            for pixel in pixels.chunks_exact_mut(4) {
                pixel.swap(0, 2);
            }
            if let Some(image) = image::RgbaImage::from_raw(width, height, pixels) {
                let _ = image.save(path);
            }
        }
    }
}

/// The apps' own live pipeline, decoding into BGRA on its own thread, newest picture
/// wins. A thread here reads each picture as it lands. A decoder that needs a key picture
/// asks the live channel for one, or the daemon over HTTP while there is no channel (the
/// app holds the input, or the channel is still opening).
fn start_pipeline(
    connection: &NativeConnection,
    profile: &str,
    shared: &Arc<Mutex<Shared>>,
    live_channel: Arc<OnceLock<InputChannel>>,
) -> Result<Arc<Pipeline>> {
    let (ready, landed) = std::sync::mpsc::channel::<()>();
    let runtime = tokio::runtime::Handle::current();
    let (connection, profile) = (connection.clone(), profile.to_owned());
    let want_key = move || {
        if live_channel.get().is_some_and(InputChannel::want_key) {
            return;
        }
        let _ = runtime.spawn(browser_live::request_key_picture(
            connection.clone(),
            profile.clone(),
        ));
    };
    let ready = move || {
        let _ = ready.send(());
    };
    let pipeline = Arc::new(
        Pipeline::start(Output::Bgra, now_us, ready, want_key)
            .context("The live decoder did not start.")?,
    );
    let (reader, taker) = (shared.clone(), pipeline.clone());
    std::thread::Builder::new()
        .name("latency-pictures".into())
        .spawn(move || {
            while landed.recv().is_ok() {
                while let Some(frame) = taker.take() {
                    show(&reader, &taker, frame);
                }
            }
        })?;
    Ok(pipeline)
}

async fn session(
    connection: &NativeConnection,
    profile: &str,
    action: BrowserSessionAction,
) -> Result<BrowserSessionView> {
    match connection
        .browser_session(BrowserSessionRequest {
            profile: profile.into(),
            action,
        })
        .await
    {
        Ok(Ok(view)) => Ok(view),
        Ok(Err(error)) => bail!("The browser refused: {error:?}"),
        Err(error) => bail!("The browser request failed: {error:?}"),
    }
}

async fn wait<T>(limit: Duration, mut ready: impl FnMut() -> Option<T>) -> Option<T> {
    let deadline = std::time::Instant::now() + limit;
    loop {
        if let Some(value) = ready() {
            return Some(value);
        }
        if std::time::Instant::now() > deadline {
            return None;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

fn receive(shared: &Mutex<Shared>, pipeline: &Pipeline, event: BrowserStreamEvent) {
    let received = now_us();
    match event {
        BrowserStreamEvent::Status { view, viewer } => {
            let mut shared = shared.lock().expect("viewer");
            if viewer.is_some() {
                shared.viewer = viewer;
            }
            shared.view = Some(view);
        }
        BrowserStreamEvent::Video { .. } | BrowserStreamEvent::Gap { .. } => {
            if let BrowserStreamEvent::Video {
                part: BrowserVideoPart::Config,
                encoder: Some(encoder),
                ..
            } = &event
            {
                shared.lock().expect("viewer").encoder = Some(encoder.clone());
            }
            pipeline.push(event);
        }
        BrowserStreamEvent::Sound { data } => {
            let Ok(bytes) = STANDARD.decode(data) else {
                return;
            };
            let samples: Vec<i16> = bytes
                .chunks_exact(2)
                .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
                .collect();
            let frames = samples.len() / 2;
            let energy: f64 = samples.iter().map(|s| f64::from(*s).powi(2)).sum();
            let rms = (energy / samples.len().max(1) as f64).sqrt();
            let onset = samples.chunks_exact(2).position(|frame| {
                i32::from(frame[0]).abs().max(i32::from(frame[1]).abs()) > ONSET_LEVEL
            });
            let mut shared = shared.lock().expect("viewer");
            shared.sounds.push(Sound {
                received,
                frames,
                rms,
                onset,
            });
            if shared.samples.len() == SAMPLE_CHUNKS {
                shared.samples.pop_front();
            }
            shared.samples.push_back((received, samples));
        }
        BrowserStreamEvent::Ended { .. } => shared.lock().expect("viewer").ended = true,
        _ => {}
    }
}

/// Reads one picture the pipeline decoded: the marker, the probes and the content
/// signature. The picture before it goes back to the pipeline for reuse.
fn show(shared: &Mutex<Shared>, pipeline: &Pipeline, frame: LiveFrame) {
    let LiveFrame {
        picture,
        scroll,
        timing,
        received,
        decoded,
        skipped,
        ..
    } = frame;
    let (width, height, pixels) = match picture {
        Decoded::Bgra {
            width,
            height,
            pixels,
        } => (width, height, pixels),
        // A BGRA pipeline hands out nothing else; there is nothing to read in it.
        other => {
            pipeline.recycle(other);
            return;
        }
    };
    let above = scroll.map_or(0, |scroll| scroll.above);
    let below = scroll.map_or(0, |scroll| scroll.below);
    let page = scroll.and_then(|scroll| scroll.page);
    let mut shared = shared.lock().expect("viewer");
    let view = PageView {
        width,
        height,
        above,
        below,
        pixels: &pixels,
    };
    let grid = view.grid();
    let (changed_width, changed_cells) =
        shared.probes.baseline.as_ref().map_or((0, 0), |baseline| {
            (
                changed_width(baseline, &grid, width),
                changed_cells(baseline, &grid, width),
            )
        });
    let mut found = Picture {
        received,
        decoded,
        timing,
        y: page.map(|page| page.y),
        max_y: page.map(|page| page.max_y),
        marker: view.marker(),
        content: view.content(shared.probes.left),
        probes: shared
            .probes
            .points
            .iter()
            .map(|&(x, y)| view.colour(x, y))
            .collect(),
        luma: shared.probes.luma.map(|region| view.luma(region)),
        changed_width,
        changed_cells,
        changed: true,
        skipped,
    };
    if let Some(previous) = shared.pictures.last() {
        found.changed = previous.content != found.content
            || previous.marker != found.marker
            || previous.y != found.y
            || previous.probes != found.probes;
    }
    shared.grid = grid;
    if let Some((width, height, pixels)) = shared.last.replace((width, height, pixels)) {
        pipeline.recycle(Decoded::Bgra {
            width,
            height,
            pixels,
        });
    }
    shared.pictures.push(found);
}

/// A decoded picture, read in page pixels: `above` rows of it sit over the page.
struct PageView<'a> {
    width: u32,
    height: u32,
    above: u32,
    below: u32,
    pixels: &'a [u8],
}

impl PageView<'_> {
    /// BGR at a page pixel, averaged over a small square.
    fn colour(&self, x: u32, y: u32) -> [u8; 3] {
        let mut sum = [0u32; 3];
        let mut count = 0;
        for dy in 0..4 {
            for dx in 0..4 {
                let (px, py) = (x + dx, y + self.above + dy);
                if px >= self.width || py >= self.height {
                    continue;
                }
                let at = ((py * self.width + px) * 4) as usize;
                for channel in 0..3 {
                    sum[channel] += u32::from(self.pixels[at + channel]);
                }
                count += 1;
            }
        }
        let count = count.max(1);
        // Stored BGRA: report red, green, blue.
        [
            (sum[2] / count) as u8,
            (sum[1] / count) as u8,
            (sum[0] / count) as u8,
        ]
    }

    fn bright(&self, x: u32, y: u32) -> bool {
        let [r, g, b] = self.colour(x, y);
        (u32::from(r) * 3 + u32::from(g) * 6 + u32::from(b)) / 10 > 128
    }

    fn marker(&self) -> Option<Marker> {
        let word = |row: u32| -> u16 {
            (0..16).fold(0u16, |word, cell| {
                let lit = self.bright(cell * CELL + CELL / 2 - 2, row * CELL + CELL / 2 - 2);
                (word << 1) | u16::from(lit)
            })
        };
        if word(0) != SYNC_ROW {
            return None;
        }
        let mut fields = [0u32; 6];
        for (index, field) in fields.iter_mut().enumerate() {
            let raw = word(index as u32 + 1);
            let value = raw >> 2;
            if value.count_ones() & 3 != u32::from(raw & 3) {
                return None;
            }
            *field = u32::from(value);
        }
        Some(Marker {
            x: fields[0],
            y: fields[1],
            wheel: fields[2],
            keys: fields[3],
            selection: fields[4],
            downs: fields[5],
        })
    }

    fn luma(&self, (x, y, width, height): (u32, u32, u32, u32)) -> f64 {
        let mut total = 0.0;
        let mut count = 0.0;
        for py in (y..y + height).step_by(8) {
            for px in (x..x + width).step_by(8) {
                let [r, g, b] = self.colour(px, py);
                total += f64::from(r) * 0.3 + f64::from(g) * 0.6 + f64::from(b) * 0.1;
                count += 1.0;
            }
        }
        total / f64::max(count, 1.0)
    }

    /// Coarse brightness of every GRID x GRID cell of the page.
    fn grid(&self) -> Vec<u8> {
        let (columns, rows) = (
            self.width / GRID,
            self.height.saturating_sub(self.above) / GRID,
        );
        let mut grid = Vec::with_capacity((columns * rows) as usize);
        for row in 0..rows {
            for column in 0..columns {
                let (px, py) = (column * GRID + 1, row * GRID + 1 + self.above);
                if py >= self.height {
                    grid.push(0);
                    continue;
                }
                let at = ((py * self.width + px) * 4) as usize;
                let [b, g, r] = [self.pixels[at], self.pixels[at + 1], self.pixels[at + 2]];
                grid.push(((u32::from(r) * 3 + u32::from(g) * 6 + u32::from(b)) / 10) as u8);
            }
        }
        grid
    }

    /// A hash of the page below the fixture's controls, coarse enough to ignore encoder noise.
    fn content(&self, left: u32) -> u64 {
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        let bottom = self.height.saturating_sub(self.below);
        for py in (self.above + CONTENT_TOP..bottom).step_by(8) {
            // Not the right edge: overlay scrollbars show there whenever a scroll is tried.
            for px in (left..self.width.saturating_sub(SCROLLBAR)).step_by(8) {
                let at = ((py * self.width + px) * 4) as usize;
                for channel in 0..3 {
                    hash ^= u64::from(self.pixels[at + channel] >> 4);
                    hash = hash.wrapping_mul(0x100_0000_01b3);
                }
            }
        }
        hash
    }
}

/// A grid cell changed: more than encoder noise.
const CELL_CHANGE: u8 = 40;

/// How many cells differ from `baseline`, outside the marker (which counts the page's
/// input) and the right edge (where an overlay scrollbar shows whenever a scroll is tried).
fn changed_cells(baseline: &[u8], grid: &[u8], width: u32) -> u32 {
    let columns = (width / GRID).max(1) as usize;
    let marker = (
        (CELL * 16 / GRID) as usize,
        (CELL * MARKER_ROWS / GRID) as usize,
    );
    let right = (width.saturating_sub(SCROLLBAR) / GRID) as usize;
    baseline
        .iter()
        .zip(grid)
        .enumerate()
        .filter(|(index, (before, after))| {
            let (row, column) = (index / columns, index % columns);
            let in_marker = column <= marker.0 && row <= marker.1;
            before.abs_diff(**after) > CELL_CHANGE && !in_marker && column < right
        })
        .count() as u32
}

/// How wide the cells that differ from `baseline` spread, in pixels. A blinking caret
/// changes one column of cells; a typed letter changes several.
fn changed_width(baseline: &[u8], grid: &[u8], width: u32) -> u32 {
    let columns = (width / GRID).max(1) as usize;
    let (mut left, mut right) = (usize::MAX, 0);
    for (index, (before, after)) in baseline.iter().zip(grid).enumerate() {
        if before.abs_diff(*after) > CELL_CHANGE {
            let column = index % columns;
            left = left.min(column);
            right = right.max(column);
        }
    }
    if left == usize::MAX {
        0
    } else {
        ((right - left + 1) as u32) * GRID
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture_with_marker(fields: [u32; 6], above: u32) -> (Vec<u8>, u32, u32) {
        let (width, height) = (WIDTH, HEIGHT + above);
        let mut pixels = vec![255u8; (width * height * 4) as usize];
        let mut paint = |row: u32, word: u16| {
            for cell in 0..16 {
                let lit = (word >> (15 - cell)) & 1 == 1;
                for y in row * CELL..(row + 1) * CELL {
                    for x in cell * CELL..(cell + 1) * CELL {
                        let at = (((y + above) * width + x) * 4) as usize;
                        let value = if lit { 255 } else { 0 };
                        pixels[at..at + 3].fill(value);
                    }
                }
            }
        };
        paint(0, SYNC_ROW);
        for (index, value) in fields.iter().enumerate() {
            let value = (*value & 0x3fff) as u16;
            paint(
                index as u32 + 1,
                (value << 2) | (value.count_ones() & 3) as u16,
            );
        }
        (pixels, width, height)
    }

    #[test]
    fn the_marker_reads_back_its_fields_below_the_rows_above_the_page() {
        let (pixels, width, height) = picture_with_marker([640, 400, 17, 9, 120, 3], 24);
        let view = PageView {
            width,
            height,
            above: 24,
            below: 0,
            pixels: &pixels,
        };
        assert_eq!(
            view.marker(),
            Some(Marker {
                x: 640,
                y: 400,
                wheel: 17,
                keys: 9,
                selection: 120,
                downs: 3
            })
        );
        let shifted = PageView { above: 0, ..view };
        assert_eq!(shifted.marker(), None);
    }

    #[test]
    fn a_marker_with_a_wrong_check_is_not_read() {
        let (mut pixels, width, height) = picture_with_marker([1, 2, 3, 4, 5, 6], 0);
        // Flip one value cell of the first field.
        for y in CELL..2 * CELL {
            for x in 0..CELL {
                let at = ((y * width + x) * 4) as usize;
                pixels[at..at + 3].fill(255);
            }
        }
        let view = PageView {
            width,
            height,
            above: 0,
            below: 0,
            pixels: &pixels,
        };
        assert_eq!(view.marker(), None);
    }

    #[test]
    fn a_caret_is_narrow_and_a_letter_is_wide() {
        let width = 64;
        let baseline = vec![200u8; 16 * 4];
        let mut caret = baseline.clone();
        caret[3] = 0;
        caret[16 + 3] = 0;
        assert_eq!(changed_width(&baseline, &caret, width), 4);
        let mut letter = baseline.clone();
        for cell in [5, 6, 7, 21, 22] {
            letter[cell] = 0;
        }
        assert_eq!(changed_width(&baseline, &letter, width), 12);
        assert_eq!(changed_width(&baseline, &baseline, width), 0);
    }

    #[test]
    fn the_marker_and_the_scrollbar_strip_are_not_page_changes() {
        let columns = (WIDTH / GRID) as usize;
        let baseline = vec![200u8; columns * 40];
        let mut changed = baseline.clone();
        // A marker cell, a scrollbar cell and some encoder noise.
        changed[columns + 2] = 0;
        changed[columns * 2 + columns - 1] = 0;
        changed[columns * 30 + 100] = 190;
        assert_eq!(changed_cells(&baseline, &changed, WIDTH), 0);
        // The page itself.
        changed[columns * 30 + 100] = 0;
        changed[columns * 2 + 100] = 0;
        assert_eq!(changed_cells(&baseline, &changed, WIDTH), 2);
    }
}
