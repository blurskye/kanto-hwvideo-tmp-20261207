//! The measurements: every input kind on the fixture, the same inputs under load with
//! no waits between them, sound, and real sites. Each answer is the first decoded
//! picture in this viewer that shows the input, so queues anywhere on the way count.
use crate::{
    app::{AppLink, AppTrace},
    cpu,
    fixture::Fixture,
    report::{client_text, percentile, Budget, Codec, Latency, Load, Report, Stages},
    viewer::{now_us, Marker, Picture, Viewer, HEIGHT, WIDTH},
};
use anyhow::{bail, Context as _, Result};
use kanto_contracts::browser::{BrowserCommand, BrowserInputEvent, WHEEL_LINE_PIXELS};
use kanto_live::{
    input::{self, WheelDelta},
    stats::Stats,
};
use serde_json::Value;
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::atomic::Ordering,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// One mouse wheel notch, as the apps send it.
const NOTCH: f64 = 3.0 * WHEEL_LINE_PIXELS;
/// How long a single input may take before it counts as never shown.
const ANSWER: Duration = Duration::from_secs(2);
/// The desktop app keeps about this much sound buffered before a person hears it
/// (frontends/native/desktop/src/chat/browser.rs, the sound player).
const APP_SOUND_BUFFER_MS: f64 = 60.0;
const SOUND_RATE: f64 = 48_000.0;
/// 20 ms of 48 kHz sound: the chunk the daemon regroups the engine's sound into for
/// viewers (backend/runtime/src/execution/browser/screen.rs, SOUND_CHUNK).
const SOUND_CHUNK_FRAMES: usize = 960;
/// Less loud sound than this (0.5 s) is too little to say how it flows.
const SOUND_FLOW_CHUNKS: usize = 25;
/// The longest a viewer may wait between two chunks while sound plays.
const SOUND_GAP_MS: f64 = 100.0;
/// A typed letter changes at least this wide a strip of a real page; a caret less.
const LETTER_WIDTH: u32 = 12;
/// The pointer path the move runs follow, one point per input, so the marker says which
/// input the page last handled.
const PATH_LEFT: u32 = 240;
const PATH_TOP: u32 = 160;
const PATH_COLUMNS: u32 = 800;
const PATH_ROW: u32 = 12;
/// More changed page cells than this is a picture a person sees differ.
const VISIBLE_CELLS: u32 = 8;
/// The fixture's video plays in the page's left gutter, this wide.
const VIDEO_WIDTH: u32 = 200;
/// What the typing check types into the fixture's field.
const TYPED: &str = "é ñ ж 日本 ü";
/// The keys a person types TYPED with, as (code, key): é on a French keyboard, ñ on a
/// Spanish one, ж on a Russian one and ü on a German one. None is 日本, which an input
/// method commits as text.
const TYPED_KEYS: [Option<(&str, &str)>; 9] = [
    Some(("Digit2", "é")),
    Some(("Space", " ")),
    Some(("Semicolon", "ñ")),
    Some(("Space", " ")),
    Some(("Semicolon", "ж")),
    Some(("Space", " ")),
    None,
    Some(("Space", " ")),
    Some(("BracketLeft", "ü")),
];
/// YouTube's cookie dialog, on the page or on its consent site; the first button found
/// is refusing where there is one.
const YOUTUBE_CONSENT: &str = "ytd-consent-bump-v2-lightbox button[aria-label^='Reject'], form[action*='consent'] button[aria-label^='Reject'], ytd-consent-bump-v2-lightbox button[aria-label^='Accept'], form[action*='consent'] button";

pub struct Options {
    pub out: PathBuf,
    pub trace: Option<PathBuf>,
    pub sync_video: bool,
    pub sites: bool,
    /// Timing the desktop app or the web viewer: where it runs and what it traces.
    pub app: Option<AppLink>,
    /// Which client this run times: one of report::CLIENTS.
    pub client: String,
    /// The process trees whose CPU use the loads report.
    pub cpu: Vec<cpu::Root>,
    /// Only the typing check (--only typing).
    pub typing_only: bool,
}

#[derive(Clone, Copy, Default)]
struct Rect {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

impl Rect {
    fn center(&self) -> (f64, f64) {
        (self.x + self.width / 2.0, self.y + self.height / 2.0)
    }

    fn point(&self) -> (u32, u32) {
        let (x, y) = self.center();
        (x as u32, y as u32)
    }
}

#[derive(Clone, Default)]
struct Layout {
    origin: f64,
    width: f64,
    hover: Rect,
    press: Rect,
    field: Rect,
    tone: Rect,
    para: Rect,
}

/// When the fixture page saw one input event and painted after it, on this machine's clock.
struct PageRecord {
    kind: String,
    value: Vec<i64>,
    event: u64,
    painted: Option<u64>,
}

/// Which page record belongs to an input.
#[derive(Clone)]
enum Record {
    /// The record of this kind with exactly this value.
    Exact(&'static str, Vec<i64>),
    /// The first record of this kind the engine saw after the input reached it.
    After(&'static str),
    None,
}

#[derive(Clone, Copy, Default)]
struct Trace {
    received: Option<u64>,
    dequeued: Option<u64>,
    injected: Option<u64>,
}

struct Shown {
    stamp: u64,
    picture: Picture,
    record: Record,
}

pub struct Suite<'a> {
    viewer: &'a Viewer,
    fixture: &'a Fixture,
    options: &'a Options,
    pub report: Report,
    layout: Option<Layout>,
    size: (f64, f64),
    /// This machine's wall clock minus its monotonic clock, in microseconds.
    wall_offset: i64,
    visits: u32,
    /// What the engine took a frame to be on the fixture, in ms, and how far after the
    /// engine saw a wheel notch its first moved picture was captured.
    frame_ms: Option<f64>,
    wheel_engine: Vec<f64>,
    /// How far a wheel notch and a touchpad pixel move the fixture, as measured on it.
    fixture_scroll: Option<(f64, f64)>,
    /// When the measurement before the current one ended.
    mark: u64,
    /// Where the app shows the page, as its display was last told.
    app_area: Option<[i64; 6]>,
    watch: cpu::Watch,
    /// What the watched processes used and what this viewer's pipeline did while the
    /// last paced input went, for the load that reports it.
    cpu: Option<cpu::Usage>,
    stream: Option<(Stats, Stats)>,
}

fn wall_offset() -> i64 {
    let mut best = (u64::MAX, 0i64);
    for _ in 0..9 {
        let before = now_us();
        let wall = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_micros() as i64;
        let after = now_us();
        if after - before < best.0 {
            best = (after - before, wall - ((before + after) / 2) as i64);
        }
    }
    best.1
}

fn ms(from: u64, to: u64) -> f64 {
    (to as f64 - from as f64) / 1000.0
}

fn red(colour: [u8; 3]) -> bool {
    colour[0] > 160 && colour[1] < 100 && colour[2] < 100
}

fn green(colour: [u8; 3]) -> bool {
    colour[1] > 130 && colour[0] < 100 && colour[2] < 100
}

fn blue(colour: [u8; 3]) -> bool {
    colour[2] > 160 && colour[0] < 100 && colour[1] < 120
}

fn grey(colour: [u8; 3]) -> bool {
    colour.iter().all(|c| (100..=160).contains(c))
}

/// The page moved between `before` and `picture`, by the engine's own scroll position.
/// Without one, nothing counts as moved: a changing picture is not proof of a scroll.
fn moved(before: &Picture, picture: &Picture) -> bool {
    matches!((before.y, picture.y), (Some(a), Some(b)) if (a - b).abs() > 0.5)
}

struct LoadLabel {
    name: String,
    note: String,
    budget: Budget,
}

fn input_index(observed: u32, initial: u32) -> Option<usize> {
    observed
        .checked_sub(initial)?
        .checked_sub(1)
        .map(|index| index as usize)
}

fn path_point(index: usize) -> (u32, u32) {
    let index = index as u32;
    let (row, column) = (index / PATH_COLUMNS, index % PATH_COLUMNS);
    let x = if row.is_multiple_of(2) {
        PATH_LEFT + column
    } else {
        PATH_LEFT + PATH_COLUMNS - 1 - column
    };
    (x, PATH_TOP + row * PATH_ROW)
}

fn path_index(marker: Marker) -> Option<usize> {
    if marker.y < PATH_TOP || !(marker.y - PATH_TOP).is_multiple_of(PATH_ROW) {
        return None;
    }
    let row = (marker.y - PATH_TOP) / PATH_ROW;
    let column = if row.is_multiple_of(2) {
        marker.x.checked_sub(PATH_LEFT)?
    } else {
        (PATH_LEFT + PATH_COLUMNS - 1).checked_sub(marker.x)?
    };
    (column < PATH_COLUMNS).then_some((row * PATH_COLUMNS + column) as usize)
}

/// For each input, the first picture that shows it or a later one, given which input
/// each picture shows last.
fn answers(
    stamps: &[u64],
    pictures: &[Picture],
    progress: impl Fn(&Picture) -> Option<usize>,
) -> Vec<Option<Picture>> {
    let mut out = vec![None; stamps.len()];
    let mut next = 0;
    for picture in pictures {
        let Some(shown) = progress(picture) else {
            continue;
        };
        while next < stamps.len() && next <= shown {
            if stamps[next] != 0 {
                // A picture from before an input was sent never answers it; a later one
                // showing it or more does.
                if picture.received < stamps[next] {
                    break;
                }
                out[next] = Some(picture.clone());
            }
            next += 1;
        }
    }
    out
}

fn letter(index: usize) -> char {
    (b'a' + (index % 26) as u8) as char
}

fn key(character: char, down: bool) -> BrowserInputEvent {
    BrowserInputEvent::Key {
        code: format!("Key{}", character.to_ascii_uppercase()),
        key: character.to_string(),
        down,
    }
}

fn named(code: &str, down: bool) -> BrowserInputEvent {
    BrowserInputEvent::Key {
        code: code.into(),
        key: code.into(),
        down,
    }
}

/// The events the apps send for TYPED_KEYS: each key down and up through their shared
/// key or text rule, and the input method's commit as text.
fn typed_events() -> Vec<BrowserInputEvent> {
    let mut events = Vec::new();
    for typed in TYPED_KEYS {
        match typed {
            Some((code, key)) => {
                for down in [true, false] {
                    events.extend(input::typed_key(code, key, down, input::Held::default()));
                }
            }
            None => events.extend(input::text_events("日本").into_iter().flatten()),
        }
    }
    events
}

impl<'a> Suite<'a> {
    pub fn new(
        viewer: &'a Viewer,
        fixture: &'a Fixture,
        options: &'a Options,
        label: String,
    ) -> Self {
        Self {
            viewer,
            fixture,
            options,
            report: Report {
                label,
                client: options.client.clone(),
                app: viewer.is_app(),
                ..Report::default()
            },
            layout: None,
            size: (f64::from(WIDTH), f64::from(HEIGHT)),
            wall_offset: wall_offset(),
            visits: 0,
            frame_ms: None,
            wheel_engine: Vec::new(),
            fixture_scroll: None,
            mark: now_us(),
            app_area: None,
            watch: cpu::Watch::new(options.cpu.clone()),
            cpu: None,
            stream: None,
        }
    }

    pub async fn run(&mut self) {
        let parts: [(&str, u8); 5] = [
            ("fixture", 0),
            ("fixture under load", 1),
            ("long page", 2),
            ("sound", 3),
            ("real sites", 4),
        ];
        let app = self.viewer.is_app();
        let parts = if self.options.typing_only {
            Vec::new()
        } else {
            parts.to_vec()
        };
        for (name, part) in parts {
            // Sound and real sites do not go through the app's input or pictures.
            if app && part >= 3 {
                continue;
            }
            // Boxed: each part is a deep async state machine of its own.
            let result = match part {
                0 => Box::pin(self.single_inputs()).await,
                1 => Box::pin(self.loads()).await,
                2 => Box::pin(self.long_page()).await,
                3 => Box::pin(self.sound()).await,
                _ => Box::pin(self.sites()).await,
            };
            if let Err(error) = result {
                self.report
                    .check(name, false, format!("stopped: {error:#}"));
            }
            if self.viewer.ended() {
                self.report
                    .check("browser", false, "the session stream ended");
                break;
            }
        }
        if !self.viewer.ended() {
            Box::pin(self.typing()).await;
        }
        self.explain_refresh();
        self.record_codecs();
        if let Err(error) = self.viewer.write_pictures(
            &self.options.out.join("pictures.jsonl"),
            self.app_trace().as_ref(),
        ) {
            self.report
                .notes
                .push(format!("pictures.jsonl could not be written: {error:#}"));
        }
        if let Some(link) = &self.options.app {
            let client = client_text(&self.options.client);
            self.report.notes.push(format!(
                "timed through {client}: input went into its display as a person's does; sound and real sites were not part of this run"
            ));
            if !AppTrace::read(&link.trace, self.wall_offset).drew_any() {
                self.report.notes.push(format!(
                    "{client} wrote no draw times, so times run to this tool's own decode of the same pictures, which it cannot show any sooner"
                ));
            }
            if let Some([x, y, width, height, window_width, window_height]) = self.app_area {
                self.report.notes.push(format!(
                    "the app showed the page at {x},{y}, {width}x{height}, in a {window_width}x{window_height} window"
                ));
            }
        }
    }

    // ---------------------------------------------------------------- input helpers

    fn fraction(&self, x: f64, y: f64) -> (f64, f64) {
        (
            (x / (self.size.0 - 1.0)).clamp(0.0, 1.0),
            (y / (self.size.1 - 1.0)).clamp(0.0, 1.0),
        )
    }

    fn move_to(&self, (x, y): (f64, f64)) -> BrowserInputEvent {
        let (x, y) = self.fraction(x, y);
        BrowserInputEvent::Move { x, y }
    }

    fn button(&self, (x, y): (f64, f64), down: bool) -> BrowserInputEvent {
        let (x, y) = self.fraction(x, y);
        BrowserInputEvent::Button {
            x,
            y,
            button: 0,
            down,
        }
    }

    /// A wheel notch or a touchpad pan of dy page pixels. Into a client's display it is
    /// a device's wheel or touchpad, which the client maps itself; from this viewer it is
    /// what the apps' shared rules send for the same: a notch as a DOM wheel's pixels,
    /// a touchpad as a pan.
    fn wheel(&self, (x, y): (f64, f64), dy: f64, notch: bool) -> BrowserInputEvent {
        let at = self.fraction(x, y);
        if self.viewer.is_app() {
            let (x, y) = at;
            return BrowserInputEvent::Wheel {
                x,
                y,
                dx: 0.0,
                dy,
                notch,
            };
        }
        if notch {
            input::wheel(at, WheelDelta::Pixels { x: 0.0, y: dy })
        } else {
            input::pan(at, 0.0, dy)
        }
    }

    async fn click(&self, at: (f64, f64)) -> u64 {
        self.viewer.send(self.move_to(at));
        let stamp = self.viewer.send(self.button(at, true));
        self.viewer.send(self.button(at, false));
        self.quiet().await;
        stamp
    }

    async fn press(&self, code: &str) {
        self.viewer.send(named(code, true));
        self.viewer.send(named(code, false));
        self.quiet().await;
    }

    async fn quiet(&self) {
        self.viewer
            .settle(Duration::from_millis(200), Duration::from_secs(3))
            .await;
    }

    async fn sleep(&self, millis: u64) {
        tokio::time::sleep(Duration::from_millis(millis)).await;
    }

    async fn current(&self) -> Result<Picture> {
        for _ in 0..500 {
            if let Some(picture) = self.viewer.latest() {
                return Ok(picture);
            }
            self.sleep(10).await;
        }
        bail!("no picture arrived")
    }

    fn marker(&self) -> Marker {
        self.viewer
            .latest()
            .and_then(|picture| picture.marker)
            .unwrap_or_default()
    }

    /// Sends `events` paced as `Viewer::pace` does, noting what the watched processes
    /// used and what this viewer's pipeline did while they went, for the load that
    /// reports them.
    fn paced(&mut self, events: &[(u64, BrowserInputEvent)]) -> Vec<u64> {
        let (from, stream) = (self.watch.snapshot(), self.viewer.stats());
        let stamps = self.viewer.pace(events);
        let to = self.watch.snapshot();
        self.cpu = Some(self.watch.usage(&from, &to));
        self.stream = Some((stream, self.viewer.stats()));
        stamps
    }

    /// Which decoder showed the pictures and which encoder made them, as each side said.
    fn record_codecs(&mut self) {
        let codec = |name: &str, hardware: bool| Codec {
            name: name.to_owned(),
            hardware: Some(hardware),
            detail: String::new(),
        };
        let tool = self
            .viewer
            .decoder()
            .map(|kind| codec(kind.name, kind.hardware));
        self.report.encoder = self
            .viewer
            .encoder()
            .map(|encoder| codec(&encoder.name, encoder.hardware));
        match self.app_trace() {
            Some(app) => {
                let mut decoders = app.decoders;
                self.report.decoder = decoders.pop();
                self.report.earlier_decoders = decoders;
            }
            None => self.report.decoder = tool.clone(),
        }
        self.report.tool_decoder = tool;
        let stats = self.viewer.stats();
        if stats.fallbacks > 0 {
            self.report.notes.push(format!(
                "this tool's decoder fell back {} time(s) while running",
                stats.fallbacks
            ));
        }
        self.report.stream = Some(stats);
    }

    // ---------------------------------------------------------------- pages and stamps

    async fn open_fixture(&mut self, path: &str) -> Result<()> {
        self.fixture.clear();
        self.visits += 1;
        let joint = if path.contains('?') { '&' } else { '?' };
        let url = format!("{}{path}{joint}visit={}", self.fixture.origin, self.visits);
        // A playing video is not a change on the page.
        self.viewer.ignore_left(if path.contains("video=1") {
            VIDEO_WIDTH
        } else {
            0
        });
        if let Err(error) = self.viewer.navigate(&url).await {
            self.viewer
                .save_latest(&self.options.out.join("fixture-unloaded.png"));
            return Err(error);
        }
        let page = path.split('?').next().unwrap_or(path);
        if page == "/" || page == "/cancel" {
            let mut layout = None;
            for _ in 0..200 {
                layout = self
                    .fixture
                    .reports()
                    .into_iter()
                    .find(|report| report["t"] == "layout");
                if layout.is_some() {
                    break;
                }
                self.sleep(50).await;
            }
            let layout = layout.context("the fixture page never reported its layout")?;
            let rect = |name: &str| {
                let value = &layout["rects"][name];
                let at = |index: usize| value[index].as_f64().unwrap_or_default();
                Rect {
                    x: at(0),
                    y: at(1),
                    width: at(2),
                    height: at(3),
                }
            };
            let width = layout["vw"].as_f64().unwrap_or(f64::from(WIDTH));
            let height = layout["vh"].as_f64().unwrap_or(f64::from(HEIGHT));
            self.size = (width, height);
            self.layout = Some(Layout {
                origin: layout["origin"].as_f64().unwrap_or_default(),
                width,
                hover: rect("hover"),
                press: rect("press"),
                field: rect("field"),
                tone: rect("tone"),
                para: rect("para"),
            });
            let found = self
                .viewer
                .wait_for(0, Duration::from_secs(5), |picture| {
                    picture.marker.is_some()
                })
                .await;
            if found.is_none() {
                self.viewer
                    .save_latest(&self.options.out.join("fixture-unread.png"));
                bail!("the fixture's marker could not be read from the decoded pictures");
            }
        }
        self.place_app_page().await?;
        self.quiet().await;
        Ok(())
    }

    /// Tells the app's display where the app shows the page, as the app's trace says.
    async fn place_app_page(&mut self) -> Result<()> {
        let Some(link) = self.options.app.clone() else {
            return Ok(());
        };
        let mut area = None;
        for _ in 0..50 {
            area = AppTrace::read(&link.trace, self.wall_offset).area;
            if area.is_some() {
                break;
            }
            self.sleep(100).await;
        }
        let area = area
            .or(link.area)
            .context("the app never said where it shows the page")?;
        if self.app_area != Some(area) {
            if !self.viewer.set_app_area(area) {
                bail!("the app's display did not take where the page is");
            }
            self.app_area = Some(area);
        }
        Ok(())
    }

    /// The app's trace, while the checks time the app.
    fn app_trace(&self) -> Option<AppTrace> {
        self.options
            .app
            .as_ref()
            .map(|link| AppTrace::read(&link.trace, self.wall_offset))
    }

    /// When a person saw `picture`: when the app drew it, or, timing this viewer or an
    /// app that writes no draw times, when this viewer decoded it.
    fn seen(app: Option<&AppTrace>, picture: &Picture) -> Option<u64> {
        match app.filter(|app| app.drew_any()) {
            Some(app) => Some(app.drawn(picture.timing?.captured)?.drawn),
            None => Some(picture.decoded),
        }
    }

    fn layout(&self) -> Result<Layout> {
        self.layout.clone().context("the fixture is not open")
    }

    /// The page's records so far, on this machine's clock. Waits for the page's next post.
    async fn page_records(&self) -> Vec<PageRecord> {
        self.sleep(450).await;
        let Some(origin) = self.layout.as_ref().map(|layout| layout.origin) else {
            return Vec::new();
        };
        let to_local = |page_ms: f64| -> u64 {
            (((origin + page_ms) * 1000.0) as i64 - self.wall_offset).max(0) as u64
        };
        let mut records = Vec::new();
        for report in self.fixture.reports() {
            if report["t"] != "recs" {
                continue;
            }
            for record in report["recs"].as_array().into_iter().flatten() {
                let Some(handled) = record["h"].as_f64() else {
                    continue;
                };
                // The event's own time when the engine gave a sane one, else when the
                // page ran its handler.
                let event = record["ev"]
                    .as_f64()
                    .filter(|event| (0.0..=1000.0).contains(&(handled - event)))
                    .unwrap_or(handled);
                records.push(PageRecord {
                    kind: record["k"].as_str().unwrap_or_default().into(),
                    value: record["v"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_i64)
                        .collect(),
                    event: to_local(event),
                    painted: record["raf"].as_f64().map(to_local),
                });
            }
        }
        records
    }

    fn traces(&self) -> HashMap<u64, Trace> {
        let mut traces: HashMap<u64, Trace> = HashMap::new();
        let Some(text) = self
            .options
            .trace
            .as_ref()
            .and_then(|path| std::fs::read_to_string(path).ok())
        else {
            return traces;
        };
        for line in text.lines() {
            let Ok(entry) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            let (Some(stamp), Some(at)) = (entry["trace"].as_u64(), entry["at"].as_u64()) else {
                continue;
            };
            let trace = traces.entry(stamp).or_default();
            match entry["stage"].as_str() {
                Some("received") => trace.received = Some(at),
                Some("dequeued") => trace.dequeued = Some(at),
                Some("injected") => trace.injected = Some(at),
                _ => {}
            }
        }
        traces
    }

    fn stages(
        &self,
        shown: &Shown,
        records: &[PageRecord],
        traces: &HashMap<u64, Trace>,
        app: Option<&AppTrace>,
    ) -> Stages {
        // Timing the app, the runtime knows an input by the stamp the app gave it.
        let app_sent = app
            .zip(self.viewer.kind_of(shown.stamp))
            .and_then(|(app, kind)| app.sent_after(kind, shown.stamp));
        let (sent, key) = if self.viewer.is_app() {
            (app_sent.map(|(at, _)| at), app_sent.map(|(_, stamp)| stamp))
        } else {
            (Some(shown.stamp), Some(shown.stamp))
        };
        let trace = key
            .and_then(|key| traces.get(&key))
            .copied()
            .unwrap_or_default();
        let after = trace.injected.unwrap_or(shown.stamp);
        let record = match &shown.record {
            // The same value comes back (hover moves between two points): the record
            // nearest this input is the one it made.
            Record::Exact(kind, value) => records
                .iter()
                .filter(|record| record.kind == *kind && record.value == *value)
                .min_by_key(|record| record.event.abs_diff(after)),
            Record::After(kind) => records
                .iter()
                .filter(|record| record.kind == *kind && record.event + 1000 >= after)
                .min_by_key(|record| record.event),
            Record::None => None,
        };
        let picture = &shown.picture;
        let timing = picture.timing;
        let captured = timing.map(|timing| timing.captured);
        let encoded = timing.map(|timing| timing.encoded).filter(|at| *at != 0);
        let relayed = timing.map(|timing| timing.relayed);
        let event = record.map(|record| record.event);
        let painted = record.and_then(|record| record.painted);
        let span = |from: Option<u64>, to: Option<u64>| Some(ms(from?, to?));
        let drawn = app
            .filter(|app| app.drew_any())
            .zip(captured)
            .and_then(|(app, captured)| app.drawn(captured));
        let (received, decoded) = drawn.map_or((picture.received, picture.decoded), |drawn| {
            (drawn.received, drawn.decoded)
        });
        [
            span(Some(shown.stamp), app_sent.map(|(at, _)| at)),
            span(sent, trace.received),
            span(trace.received, trace.dequeued),
            span(trace.dequeued, trace.injected),
            span(trace.injected, event),
            span(event, painted),
            span(painted, captured),
            span(captured, encoded),
            span(encoded, relayed),
            span(relayed, Some(received)),
            span(Some(received), Some(decoded)),
            drawn.map(|drawn| ms(drawn.decoded, drawn.drawn)),
            span(trace.injected, captured),
        ]
    }

    async fn latency(
        &mut self,
        name: &str,
        budget: Budget,
        sent: usize,
        shown: Vec<Shown>,
        mut note: String,
    ) {
        if shown.len() < sent {
            let why = self.unshown(name);
            note = if note.is_empty() {
                why
            } else {
                format!("{note}; {why}")
            };
        }
        let records = self.page_records().await;
        let traces = self.traces();
        let app = self.app_trace();
        let app = app.as_ref();
        let stages = shown
            .iter()
            .map(|shown| self.stages(shown, &records, &traces, app))
            .collect();
        self.report.latencies.push(Latency {
            name: name.into(),
            budget,
            samples: shown
                .iter()
                .filter_map(|shown| Some(ms(shown.stamp, Self::seen(app, &shown.picture)?)))
                .collect(),
            sent,
            stages,
            note,
        });
        self.mark = now_us();
    }

    /// What the viewer saw while inputs went unshown, with the last picture saved.
    fn unshown(&self, name: &str) -> String {
        let pictures = self.viewer.pictures_since(self.mark);
        let last = pictures.last();
        let slug: String = name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() {
                    c.to_ascii_lowercase()
                } else {
                    '-'
                }
            })
            .collect();
        let file = format!("unshown-{slug}.png");
        self.viewer.save_latest(&self.options.out.join(&file));
        format!(
            "{} pictures arrived meanwhile; the last one's marker {}, probes {:?}, url {}; saved {file}",
            pictures.len(),
            last.and_then(|p| p.marker)
                .map_or("unreadable".into(), |m| format!("{m:?}")),
            last.map(|p| p.probes.clone()).unwrap_or_default(),
            self.viewer.active_url()
        )
    }

    async fn trial(
        &self,
        event: BrowserInputEvent,
        record: Record,
        answer: impl Fn(&Picture) -> bool,
    ) -> Option<Shown> {
        let stamp = self.viewer.send(event);
        if stamp == 0 {
            return None;
        }
        let picture = self.viewer.wait_for(stamp, ANSWER, answer).await?;
        Some(Shown {
            stamp,
            picture,
            record,
        })
    }

    // ---------------------------------------------------------------- single inputs

    async fn single_inputs(&mut self) -> Result<()> {
        self.open_fixture("/").await?;
        self.viewer
            .save_latest(&self.options.out.join("fixture.png"));
        self.read_refresh().await;
        let layout = self.layout()?;

        // Key: the field's length in the marker changes in the same paint as the letter.
        self.click(layout.field.center()).await;
        let mut shown = Vec::new();
        let sent = 20;
        for index in 0..sent {
            let before = self.marker().keys;
            let character = letter(index);
            let found = self
                .trial(
                    key(character, true),
                    Record::Exact("key", vec![i64::from(before) + 1]),
                    |p| p.marker.is_some_and(|m| m.keys > before),
                )
                .await;
            self.viewer.send(key(character, false));
            shown.extend(found);
            self.quiet().await;
        }
        self.latency(
            "fixture key -> letter",
            Budget::Pointer,
            sent,
            shown,
            String::new(),
        )
        .await;

        // Click: the button turns red while pressed (:active).
        let press = layout.press.center();
        self.viewer.watch_points(&[layout.press.point()]);
        self.viewer.send(self.move_to(press));
        self.quiet().await;
        let mut shown = Vec::new();
        for _ in 0..sent {
            let downs = self.marker().downs;
            let found = self
                .trial(
                    self.button(press, true),
                    Record::Exact("down", vec![i64::from(downs) + 1]),
                    |p| p.probes.first().is_some_and(|c| red(*c)),
                )
                .await;
            let up = self.viewer.send(self.button(press, false));
            self.viewer
                .wait_for(up, ANSWER, |p| p.probes.first().is_some_and(|c| grey(*c)))
                .await;
            shown.extend(found);
            self.quiet().await;
        }
        self.latency(
            "fixture click -> :active",
            Budget::Pointer,
            sent,
            shown,
            String::new(),
        )
        .await;

        // Hover: the box turns green under the pointer.
        let hover = layout.hover.center();
        let outside = (layout.hover.x - 30.0, hover.1);
        self.viewer.watch_points(&[layout.hover.point()]);
        let mut shown = Vec::new();
        for _ in 0..sent {
            let away = self.viewer.send(self.move_to(outside));
            self.viewer
                .wait_for(away, ANSWER, |p| p.probes.first().is_some_and(|c| blue(*c)))
                .await;
            self.quiet().await;
            let found = self
                .trial(
                    self.move_to(hover),
                    Record::Exact("move", vec![hover.0.round() as i64, hover.1.round() as i64]),
                    |p| p.probes.first().is_some_and(|c| green(*c)),
                )
                .await;
            shown.extend(found);
        }
        self.viewer.watch_points(&[]);
        self.latency(
            "fixture move -> :hover",
            Budget::Pointer,
            sent,
            shown,
            String::new(),
        )
        .await;

        self.drag_select(&layout).await?;
        self.scrollbar_drag(&layout).await?;

        // Wheel and touchpad on a fresh page, from the top.
        self.open_fixture("/").await?;
        self.fixture_scroll = Some(self.scroll_singles("fixture", true).await?);
        self.overscroll().await?;
        self.page_takes_wheel().await
    }

    /// Non-ASCII typing: TYPED through live input, as the apps send a French, Spanish,
    /// Russian and German keyboard and an input method's commit, then through the agent's
    /// type action over the daemon. The fixture's field must hold exactly TYPED each time.
    async fn typing(&mut self) {
        let live = self.type_into_field(false).await;
        let agent = self.type_into_field(true).await;
        let typed = |result: &Result<String>| matches!(result, Ok(value) if value == TYPED);
        let said = |result: &Result<String>| match result {
            Ok(value) => format!("{value:?}"),
            Err(error) => format!("stopped: {error:#}"),
        };
        let passed = typed(&live) && typed(&agent);
        let name = format!("typing {TYPED:?} ({})", self.options.client);
        let detail = format!(
            "live input left {} in the field, the agent's type action {}",
            said(&live),
            said(&agent)
        );
        self.report.check(name, passed, detail);
    }

    /// Opens the fixture for typing, clicks its field and types TYPED into it, live or by
    /// the agent's type action. The field's value after.
    async fn type_into_field(&mut self, agent: bool) -> Result<String> {
        self.open_fixture("/?typing=1").await?;
        let layout = self.layout()?;
        self.click(layout.field.center()).await;
        if agent {
            self.viewer.agent_type(TYPED).await?;
        } else {
            for event in typed_events() {
                if self.viewer.send(event) == 0 {
                    bail!("an input did not go");
                }
                self.sleep(20).await;
            }
        }
        for _ in 0..100 {
            if self.field_value().as_deref() == Some(TYPED) {
                // Still so once anything still on its way has reached the page.
                self.sleep(500).await;
                break;
            }
            self.sleep(50).await;
        }
        self.field_value()
            .context("the field never changed after typing")
    }

    /// The fixture field's value in its last report.
    fn field_value(&self) -> Option<String> {
        self.fixture
            .reports()
            .into_iter()
            .filter(|report| report["t"] == "field")
            .max_by_key(|report| report["n"].as_u64().unwrap_or_default())
            .and_then(|report| report["v"].as_str().map(str::to_owned))
    }

    /// Wheel notches on a page that takes the wheel itself: it cancels each wheel event
    /// and scrolls 40 px in its listener, so every notch waits on the page's own script.
    async fn page_takes_wheel(&mut self) -> Result<()> {
        const STEP: f64 = 40.0;
        self.open_fixture("/cancel").await?;
        let at = (self.size.0 / 2.0, self.size.1 * 0.6);
        self.viewer.send(self.move_to(at));
        self.quiet().await;
        let start = self.current().await?;
        let trials = 15;
        let mut shown = Vec::new();
        for _ in 0..trials {
            let before = self.current().await?;
            let wheels = before.marker.map_or(0, |m| m.wheel);
            let found = self
                .trial(
                    self.wheel(at, NOTCH, true),
                    Record::Exact("wheel", vec![i64::from(wheels) + 1]),
                    |p| moved(&before, p),
                )
                .await;
            shown.extend(found);
            self.quiet().await;
        }
        let end = self.current().await?;
        let got = match (start.marker, end.marker) {
            (Some(a), Some(b)) => Some(b.wheel.saturating_sub(a.wheel)),
            _ => None,
        };
        let moved_px = start.y.zip(end.y).map(|(a, b)| b - a);
        self.latency(
            "fixture page takes the wheel: notch -> first moved picture",
            Budget::Scroll,
            trials,
            shown,
            format!("the page cancels each wheel event and scrolls {STEP:.0} px itself"),
        )
        .await;
        let wanted = trials as f64 * STEP;
        self.report.check(
            "a page that takes the wheel gets every notch",
            got == Some(trials as u32)
                && moved_px.is_some_and(|px| (px - wanted).abs() <= 1.0),
            format!(
                "{trials} notches: the page got {} wheel events and moved {} (wanted {wanted:.0} px)",
                got.map_or("an unreadable number of".into(), |n| n.to_string()),
                moved_px.map_or("an unknown distance".into(), |px| format!("{px:.0} px")),
            ),
        );
        Ok(())
    }

    /// Wheel notches and short touchpad pans, each to the first picture that moved.
    /// Returns how far a notch moved the page and how many pixels a pan pixel moved it.
    async fn scroll_singles(&mut self, site: &str, fixture: bool) -> Result<(f64, f64)> {
        let at = (self.size.0 / 2.0, self.size.1 * 0.6);
        self.viewer.send(self.move_to(at));
        self.quiet().await;
        let trials = if fixture { 15 } else { 10 };
        let mut shown = Vec::new();
        let mut distances = Vec::new();
        for _ in 0..trials {
            let before = self.current().await?;
            let wheels = before.marker.map_or(0, |m| m.wheel);
            let record = if fixture {
                Record::Exact("wheel", vec![i64::from(wheels) + 1])
            } else {
                Record::None
            };
            let found = self
                .trial(self.wheel(at, NOTCH, true), record, |p| moved(&before, p))
                .await;
            shown.extend(found);
            self.quiet().await;
            if let (Some(from), Some(to)) = (before.y, self.viewer.latest().and_then(|p| p.y)) {
                distances.push(to - from);
            }
        }
        if fixture {
            // The engine-side wheel start, for the refresh explanation.
            let records = self.page_records().await;
            self.wheel_engine = shown
                .iter()
                .filter_map(|shown| {
                    let Record::Exact(_, value) = &shown.record else {
                        return None;
                    };
                    let record = records
                        .iter()
                        .find(|record| record.kind == "wheel" && record.value == *value)?;
                    Some(ms(record.event, shown.picture.timing?.captured))
                })
                .filter(|ms| (0.0..1000.0).contains(ms))
                .collect();
        }
        let notch = percentile(&distances, 0.5)
            .filter(|d| *d > 1.0)
            .unwrap_or(NOTCH);
        let missing_scroll =
            shown.is_empty() && self.viewer.latest().is_some_and(|p| p.y.is_none());
        self.latency(
            &format!("{site} wheel notch -> first moved picture"),
            Budget::Scroll,
            trials,
            shown,
            if missing_scroll {
                "the engine sent no scroll position with its pictures".into()
            } else {
                format!("a notch moved the page {notch:.0} px")
            },
        )
        .await;

        let mut shown = Vec::new();
        let mut ratios = Vec::new();
        const PAN: f64 = 10.0;
        const PAN_EVENTS: u64 = 4;
        for _ in 0..trials {
            let before = self.current().await?;
            let wheels = before.marker.map_or(0, |m| m.wheel);
            let events: Vec<_> = (0..PAN_EVENTS)
                .map(|index| (index * 8_333, self.wheel(at, PAN, false)))
                .collect();
            let stamps = self.viewer.pace(&events);
            let first = stamps[0];
            let picture = if first == 0 {
                None
            } else {
                self.viewer
                    .wait_for(first, ANSWER, |p| moved(&before, p))
                    .await
            };
            // Before the pan counts as ended, so no fling has started yet.
            let last = *stamps.last().unwrap_or(&0);
            let wait = (last + 100_000).saturating_sub(now_us());
            tokio::time::sleep(Duration::from_micros(wait)).await;
            if let (Some(from), Some(to)) = (before.y, self.viewer.latest().and_then(|p| p.y)) {
                ratios.push((to - from) / (PAN * PAN_EVENTS as f64));
            }
            shown.extend(picture.map(|picture| Shown {
                stamp: first,
                picture,
                record: if fixture {
                    Record::Exact("wheel", vec![i64::from(wheels) + 1])
                } else {
                    Record::None
                },
            }));
            // Let the fling after the pan end run out.
            self.sleep(250).await;
            self.viewer
                .settle(Duration::from_millis(300), Duration::from_secs(4))
                .await;
        }
        let ratio = percentile(&ratios, 0.5)
            .filter(|ratio| *ratio > 0.05)
            .unwrap_or(1.0)
            .clamp(0.25, 4.0);
        self.latency(
            &format!("{site} touchpad pan -> first moved picture"),
            Budget::Scroll,
            trials,
            shown,
            format!("a pan pixel moved the page {ratio:.2} px before the pan ended"),
        )
        .await;
        Ok((notch, ratio))
    }

    async fn drag_select(&mut self, layout: &Layout) -> Result<()> {
        let start = (layout.para.x + 4.0, layout.para.y + 14.0);
        self.viewer.send(self.move_to(start));
        self.quiet().await;
        self.viewer.send(self.button(start, true));
        self.sleep(60).await;
        let steps = 10;
        let mut shown = Vec::new();
        for step in 1..=steps {
            let before = self.marker().selection;
            let to = (start.0 + 40.0 * f64::from(step), start.1);
            let found = self
                .trial(self.move_to(to), Record::After("sel"), |p| {
                    p.marker.is_some_and(|m| m.selection > before)
                })
                .await;
            shown.extend(found);
            self.sleep(30).await;
        }
        let end = (start.0 + 40.0 * f64::from(steps), start.1);
        self.viewer.send(self.button(end, false));
        self.quiet().await;
        let selected = self.marker().selection;
        self.report.check(
            "drag to select text",
            selected > 0,
            format!("{selected} characters selected after the drag"),
        );
        self.latency(
            "fixture drag-select step -> selection grows",
            Budget::None,
            steps as usize,
            shown,
            String::new(),
        )
        .await;
        // Clear the selection.
        self.click((layout.para.x + 300.0, layout.para.y + 400.0))
            .await;
        Ok(())
    }

    async fn scrollbar_drag(&mut self, layout: &Layout) -> Result<()> {
        self.open_fixture("/").await?;
        let thumb = (layout.width - 6.0, 10.0);
        self.viewer.send(self.move_to(thumb));
        self.sleep(500).await;
        self.quiet().await;
        let start = self.current().await?;
        self.viewer.send(self.button(thumb, true));
        self.sleep(40).await;
        let steps = 8;
        let mut shown = Vec::new();
        for step in 1..=steps {
            let before = self.current().await?;
            let to = (thumb.0, thumb.1 + 12.0 * f64::from(step));
            let found = self
                .trial(self.move_to(to), Record::None, |p| moved(&before, p))
                .await;
            shown.extend(found);
            self.sleep(40).await;
        }
        self.viewer
            .send(self.button((thumb.0, thumb.1 + 12.0 * f64::from(steps)), false));
        self.quiet().await;
        let end = self.current().await?;
        let travelled = match (start.y, end.y) {
            (Some(from), Some(to)) => to - from,
            _ => 0.0,
        };
        self.report.check(
            "drag the scrollbar",
            travelled > 100.0 && shown.len() >= steps as usize - 2,
            format!(
                "the page moved {travelled:.0} px; {} of {steps} drag steps showed",
                shown.len()
            ),
        );
        self.latency(
            "fixture scrollbar drag step -> page moved",
            Budget::None,
            steps as usize,
            shown,
            String::new(),
        )
        .await;
        Ok(())
    }

    /// At the page end, more wheel and touchpad input must leave the picture still: no
    /// jump, no stretch, no bounce back.
    async fn overscroll(&mut self) -> Result<()> {
        self.open_fixture("/").await?;
        let at = (self.size.0 / 2.0, self.size.1 * 0.6);
        self.click((self.size.0 / 2.0, self.size.1 * 0.8)).await;
        self.press("End").await;
        self.viewer
            .settle(Duration::from_millis(400), Duration::from_secs(5))
            .await;
        let end = self.current().await?;
        let (Some(end_y), Some(max_y)) = (end.y, end.max_y) else {
            self.report.check(
                "scroll past the page end",
                false,
                "the engine sent no scroll position",
            );
            return Ok(());
        };
        if (end_y - max_y).abs() > 1.0 {
            self.report.check(
                "scroll past the page end",
                false,
                format!("End stopped at {end_y:.0} px, not the end {max_y:.0} px"),
            );
            return Ok(());
        }
        self.viewer.send(self.move_to(at));
        self.quiet().await;
        self.viewer.set_baseline();
        let start = now_us();
        let mut events: Vec<(u64, BrowserInputEvent)> = (0..10)
            .map(|index| (index * 50_000, self.wheel(at, NOTCH, true)))
            .collect();
        events.extend((0..30).map(|index| (600_000 + index * 8_333, self.wheel(at, 12.0, false))));
        self.viewer.pace(&events);
        self.sleep(600).await;
        self.viewer
            .settle(Duration::from_millis(400), Duration::from_secs(5))
            .await;
        let pictures = self.viewer.pictures_since(start);
        let jumped = pictures
            .iter()
            .filter(|p| p.y.is_some_and(|y| (y - end_y).abs() > 1.0))
            .count();
        let worst = pictures
            .iter()
            .filter_map(|p| p.y.map(|y| (y - end_y).abs()))
            .fold(0.0, f64::max);
        let changed = pictures
            .iter()
            .filter(|p| p.changed_cells > VISIBLE_CELLS)
            .count();
        let most = pictures.iter().map(|p| p.changed_cells).max().unwrap_or(0);
        let last = self.current().await?;
        self.viewer.clear_baseline();
        let back =
            last.y.is_some_and(|y| (y - end_y).abs() <= 1.0) && last.changed_cells <= VISIBLE_CELLS;
        if changed > 0 {
            self.viewer
                .save_latest(&self.options.out.join("overscroll-last.png"));
        }
        self.report.check(
            "scroll past the page end",
            jumped == 0 && changed == 0 && back,
            format!(
                "{} pictures: {jumped} left the end (worst {worst:.0} px), {changed} showed the page differently (at most {most} of its 4 px cells), final picture {}",
                pictures.len(),
                if back { "same as before" } else { "different" }
            ),
        );
        Ok(())
    }

    // ---------------------------------------------------------------- under load

    async fn loads(&mut self) -> Result<()> {
        for (hz, label) in [(125u64, "moves 125 Hz, 10 s"), (500, "moves 500 Hz, 10 s")] {
            self.open_fixture("/").await?;
            self.move_load(hz, label).await?;
        }
        self.open_fixture("/").await?;
        // What a notch moves the fixture, measured; without a measurement, two notches'
        // worth of lines, which is what the engine scrolled on every page so far.
        let notch = self.fixture_scroll.map_or(2.0 * NOTCH, |(notch, _)| notch);
        self.wheel_load("fixture", notch, true).await?;
        self.open_fixture("/").await?;
        let ratio = self.pan_ratio().await?;
        self.open_fixture("/").await?;
        self.pan_load("fixture", ratio, true).await?;
        self.open_fixture("/").await?;
        self.typing_load().await?;
        self.open_fixture("/").await?;
        self.mash_load(false).await?;
        self.open_fixture("/?video=1").await?;
        self.mash_load(true).await
    }

    /// Continuous wheel and touchpad scrolling down a long article page, then the same
    /// while a video plays on it: where the stream works hardest, so pictures a second
    /// and CPU matter most here.
    async fn long_page(&mut self) -> Result<()> {
        // What a notch moved the fixture, measured; the apps send a notch as 120 px.
        let notch = self.fixture_scroll.map_or(NOTCH, |(notch, _)| notch);
        for (path, site) in [
            ("/long", "long page"),
            ("/long?video=1", "long page, video playing"),
        ] {
            self.open_fixture(path).await?;
            self.wheel_load(site, notch, false).await?;
            self.open_fixture(path).await?;
            let ratio = self.pan_ratio().await?;
            self.open_fixture(path).await?;
            self.pan_load(site, ratio, false).await?;
        }
        Ok(())
    }

    /// Keys mashed 30 a second for 10 s, each held 15 ms, as a person mashing does; with
    /// `video`, while a video plays on the page.
    async fn mash_load(&mut self, video: bool) -> Result<()> {
        let layout = self.layout()?;
        self.click(layout.field.center()).await;
        let keys = self.marker().keys;
        let mut events = Vec::new();
        for index in 0..300usize {
            let at = index as u64 * 33_333;
            events.push((at, key(letter(index), true)));
            events.push((at + 15_000, key(letter(index), false)));
        }
        let dropped = self.viewer.dropped.load(Ordering::Relaxed);
        let stamps: Vec<u64> = self.paced(&events).into_iter().step_by(2).collect();
        self.finish_load(
            LoadLabel {
                name: if video {
                    "fixture mash 30 keys/s, 10 s, video playing".into()
                } else {
                    "fixture mash 30 keys/s, 10 s".into()
                },
                note: String::new(),
                budget: Budget::Pointer,
            },
            stamps,
            dropped,
            move |p| p.marker.and_then(|m| input_index(m.keys, keys)),
            None,
            move |index| Record::Exact("key", vec![i64::from(keys) + index as i64 + 1]),
        )
        .await;
        Ok(())
    }

    /// How many page pixels one pan pixel moves, without recording latencies again.
    async fn pan_ratio(&mut self) -> Result<f64> {
        let at = (self.size.0 / 2.0, self.size.1 * 0.6);
        self.viewer.send(self.move_to(at));
        self.quiet().await;
        let before = self.current().await?;
        let events: Vec<_> = (0..4u64)
            .map(|index| (index * 8_333, self.wheel(at, 10.0, false)))
            .collect();
        let stamps = self.viewer.pace(&events);
        let wait = (stamps.last().copied().unwrap_or(0) + 100_000).saturating_sub(now_us());
        tokio::time::sleep(Duration::from_micros(wait)).await;
        Ok(match (before.y, self.viewer.latest().and_then(|p| p.y)) {
            (Some(from), Some(to)) if to > from => ((to - from) / 40.0).clamp(0.25, 4.0),
            _ => 1.0,
        })
    }

    async fn finish_load(
        &mut self,
        label: LoadLabel,
        stamps: Vec<u64>,
        dropped_before: u64,
        progress: impl Fn(&Picture) -> Option<usize>,
        reach: Option<(f64, f64)>,
        record: impl Fn(usize) -> Record,
    ) {
        let LoadLabel {
            name,
            mut note,
            budget,
        } = label;
        let scroll = reach.is_some();
        let (cpu, stream) = (self.cpu.take(), self.stream.take());
        // Let a smooth scroll or a fling finish before judging when pictures stopped.
        self.sleep(800).await;
        self.viewer
            .settle(Duration::from_millis(500), Duration::from_secs(6))
            .await;
        let sent = stamps.len();
        let first_sent = stamps.iter().copied().find(|s| *s != 0).unwrap_or(0);
        let last_sent = stamps.iter().copied().rev().find(|s| *s != 0).unwrap_or(0);
        // Scrolling inputs that would take the page past its end can never show; only
        // those before it count, and the stop lag is not measured.
        let mut stamps = stamps;
        if let Some((start_y, step)) = reach {
            let end = self
                .viewer
                .pictures_since(first_sent)
                .iter()
                .filter_map(|p| p.max_y)
                .fold(f64::NAN, f64::max);
            if end.is_finite() && step > 0.0 {
                let fits = (((end - start_y) / step).floor().max(0.0) as usize).min(sent);
                if fits < sent {
                    stamps.truncate(fits);
                    let part = format!(
                        "{} of {sent} inputs would pass the page end; the first {fits} count and the stop lag is not measured",
                        sent - fits
                    );
                    note = if note.is_empty() {
                        part
                    } else {
                        format!("{note}; {part}")
                    };
                }
            }
        }
        let reached_end = stamps.len() < sent;
        let first_stamp = stamps.iter().copied().find(|s| *s != 0).unwrap_or(0);
        let last_stamp = stamps.iter().copied().rev().find(|s| *s != 0).unwrap_or(0);
        let pictures = self.viewer.pictures_since(first_stamp);
        let shown = answers(&stamps, &pictures, progress);
        let app = self.app_trace();
        let app = app.as_ref();
        // A picture the app never drew was never seen.
        let shown: Vec<Option<Picture>> = shown
            .into_iter()
            .map(|picture| picture.filter(|picture| Self::seen(app, picture).is_some()))
            .collect();
        let mut all = Vec::new();
        let mut first = Vec::new();
        let mut last = Vec::new();
        for (stamp, picture) in stamps.iter().zip(&shown) {
            let Some(seen) = picture.as_ref().and_then(|p| Self::seen(app, p)) else {
                continue;
            };
            let latency = ms(*stamp, seen);
            all.push(latency);
            if stamp - first_stamp < 1_000_000 {
                first.push(latency);
            }
            if last_stamp - stamp < 1_000_000 {
                last.push(latency);
            }
        }
        let missed = stamps
            .iter()
            .zip(&shown)
            .filter(|(stamp, picture)| **stamp != 0 && picture.is_none())
            .count();
        // After the last input, the last picture that still changed.
        let window = self
            .viewer
            .pictures_since(last_sent.saturating_sub(300_000));
        let mut stop = 0.0;
        for pair in window.windows(2) {
            let changed = if scroll {
                pair[0].y != pair[1].y
            } else {
                pair[0].marker != pair[1].marker
            };
            if pair[1].received >= last_sent && changed {
                if let Some(seen) = Self::seen(app, &pair[1]) {
                    stop = ms(last_sent, seen);
                }
            }
        }
        let step = (stamps.len() / 60).max(1);
        let sampled: Vec<Shown> = stamps
            .iter()
            .zip(&shown)
            .enumerate()
            .step_by(step)
            .filter_map(|(index, (stamp, picture))| {
                Some(Shown {
                    stamp: *stamp,
                    picture: picture.clone()?,
                    record: record(index),
                })
            })
            .collect();
        // Pictures a second while the input went: drawn by the client, or decoded here
        // when the client says nothing; and what the stream carried meanwhile.
        let seconds = last_sent.saturating_sub(first_sent) as f64 / 1e6;
        let per_second = |count: u64| (seconds > 0.0).then_some(count as f64 / seconds);
        let decoded = self
            .viewer
            .pictures_since(first_sent)
            .iter()
            .filter(|picture| picture.received <= last_sent)
            .count();
        let pictures_per_second = match app.filter(|app| app.drew_any()) {
            Some(app) => per_second(app.drawn_between(first_sent, last_sent) as u64),
            None => per_second(decoded as u64),
        };
        let stream_per_second = stream
            .and_then(|(before, after)| per_second(after.received.saturating_sub(before.received)));
        let records = self.page_records().await;
        let traces = self.traces();
        let stages = sampled
            .iter()
            .map(|shown| self.stages(shown, &records, &traces, app))
            .collect();
        self.report.loads.push(Load {
            name,
            budget,
            sent,
            missed,
            dropped: self.viewer.dropped.load(Ordering::Relaxed) - dropped_before,
            all,
            first,
            last,
            stop_lag: (!reached_end).then_some(stop),
            stages,
            note,
            cpu,
            pictures_per_second,
            stream_per_second,
        });
        self.mark = now_us();
    }

    async fn move_load(&mut self, hz: u64, label: &str) -> Result<()> {
        let count = (hz * 10) as usize;
        let start = path_point(0);
        self.viewer
            .send(self.move_to((f64::from(start.0), f64::from(start.1) - 30.0)));
        self.quiet().await;
        let period = 1_000_000 / hz;
        let events: Vec<_> = (0..count)
            .map(|index| {
                let (x, y) = path_point(index);
                (
                    index as u64 * period,
                    self.move_to((f64::from(x), f64::from(y))),
                )
            })
            .collect();
        let dropped = self.viewer.dropped.load(Ordering::Relaxed);
        let stamps = self.paced(&events);
        self.finish_load(
            LoadLabel {
                name: format!("fixture {label}"),
                note: String::new(),
                budget: Budget::None,
            },
            stamps,
            dropped,
            |p| p.marker.and_then(path_index),
            None,
            |index| {
                let (x, y) = path_point(index);
                Record::Exact("move", vec![i64::from(x), i64::from(y)])
            },
        )
        .await;
        Ok(())
    }

    /// Notches every 50 ms for 5 s. A notch counts as shown once the page moved past
    /// where all earlier notches take it. On the fixture the page's own count is also kept.
    async fn wheel_load(&mut self, site: &str, notch: f64, fixture: bool) -> Result<()> {
        let at = (self.size.0 / 2.0, self.size.1 * 0.6);
        self.viewer.send(self.move_to(at));
        self.quiet().await;
        let before = self.current().await?;
        let (Some(start_y), wheels) = (before.y, before.marker.map_or(0, |m| m.wheel)) else {
            self.report.check(
                format!("{site} wheel under load"),
                false,
                "the engine sent no scroll position",
            );
            return Ok(());
        };
        let events: Vec<_> = (0..100u64)
            .map(|index| (index * 50_000, self.wheel(at, NOTCH, true)))
            .collect();
        let dropped = self.viewer.dropped.load(Ordering::Relaxed);
        let stamps = self.paced(&events);
        let pictures_from = stamps[0];
        self.finish_load(
            LoadLabel {
                name: format!("{site} wheel every 50 ms, 5 s (page moved)"),
                note: format!("a notch is {notch:.0} px; smooth scrolling keeps the picture behind the notches sent"),
                budget: Budget::None,
            },
            stamps.clone(),
            dropped,
            move |p| {
                let y = p.y?;
                let gone = y - start_y - 0.5;
                (gone > 0.0).then_some((gone / notch).floor() as usize)
            },
            Some((start_y, notch)),
            move |index| {
                if fixture {
                    Record::Exact("wheel", vec![i64::from(wheels) + index as i64 + 1])
                } else {
                    Record::None
                }
            },
        )
        .await;
        if fixture {
            // The same run by the page's own count: when the engine got each notch.
            let pictures = self.viewer.pictures_since(pictures_from);
            let shown = answers(&stamps, &pictures, |p| {
                p.marker.and_then(|m| input_index(m.wheel, wheels))
            });
            let first_stamp = stamps[0];
            let last_stamp = *stamps.last().unwrap_or(&0);
            let app = self.app_trace();
            let seen: Vec<Option<u64>> = shown
                .iter()
                .map(|picture| Self::seen(app.as_ref(), picture.as_ref()?))
                .collect();
            let mut load = Load {
                name: "fixture wheel every 50 ms, 5 s (page got it)".into(),
                budget: Budget::None,
                sent: stamps.len(),
                missed: seen.iter().filter(|seen| seen.is_none()).count(),
                dropped: 0,
                all: Vec::new(),
                first: Vec::new(),
                last: Vec::new(),
                stop_lag: None,
                stages: Vec::new(),
                note: String::new(),
                cpu: None,
                pictures_per_second: None,
                stream_per_second: None,
            };
            for (stamp, seen) in stamps.iter().zip(&seen) {
                let Some(seen) = seen else { continue };
                let latency = ms(*stamp, *seen);
                load.all.push(latency);
                if stamp - first_stamp < 1_000_000 {
                    load.first.push(latency);
                }
                if last_stamp - stamp < 1_000_000 {
                    load.last.push(latency);
                }
            }
            self.report.loads.push(load);
        }
        Ok(())
    }

    /// Touchpad pans at 120 Hz for 5 s, 6 px each. A pan counts as shown once the page
    /// moved past where the earlier pans take it.
    async fn pan_load(&mut self, site: &str, ratio: f64, fixture: bool) -> Result<()> {
        let at = (self.size.0 / 2.0, self.size.1 * 0.6);
        self.viewer.send(self.move_to(at));
        self.quiet().await;
        let before = self.current().await?;
        let Some(start_y) = before.y else {
            self.report.check(
                format!("{site} touchpad under load"),
                false,
                "the engine sent no scroll position",
            );
            return Ok(());
        };
        const STEP: f64 = 6.0;
        let events: Vec<_> = (0..600u64)
            .map(|index| (index * 8_333, self.wheel(at, STEP, false)))
            .collect();
        let dropped = self.viewer.dropped.load(Ordering::Relaxed);
        let stamps = self.paced(&events);
        let pixel = STEP * ratio;
        self.finish_load(
            LoadLabel {
                name: format!("{site} touchpad 120 Hz, 5 s"),
                note: "stop lag includes the fling the engine runs when the pan ends".into(),
                budget: Budget::None,
            },
            stamps,
            dropped,
            move |p| {
                let gone = p.y? - start_y - 0.5;
                (gone > 0.0).then_some((gone / pixel).floor() as usize)
            },
            Some((start_y, pixel)),
            move |_| {
                if fixture {
                    Record::After("wheel")
                } else {
                    Record::None
                }
            },
        )
        .await;
        Ok(())
    }

    async fn typing_load(&mut self) -> Result<()> {
        let layout = self.layout()?;
        self.click(layout.field.center()).await;
        let keys = self.marker().keys;
        // 15 characters a second for 5 s.
        let count = 75usize;
        let mut events = Vec::new();
        for index in 0..count {
            let at = index as u64 * 66_667;
            events.push((at, key(letter(index), true)));
            events.push((at + 15_000, key(letter(index), false)));
        }
        let dropped = self.viewer.dropped.load(Ordering::Relaxed);
        let stamps: Vec<u64> = self.paced(&events).into_iter().step_by(2).collect();
        self.finish_load(
            LoadLabel {
                name: "fixture typing 15 chars/s, 5 s".into(),
                note: String::new(),
                budget: Budget::None,
            },
            stamps,
            dropped,
            move |p| p.marker.and_then(|m| input_index(m.keys, keys)),
            None,
            move |index| Record::Exact("key", vec![i64::from(keys) + index as i64 + 1]),
        )
        .await;

        // A burst of 40 characters sent back to back.
        self.quiet().await;
        let keys = self.marker().keys;
        let mut events = Vec::new();
        for index in 0..40usize {
            events.push((0, key(letter(index), true)));
            events.push((0, key(letter(index), false)));
        }
        let stamps: Vec<u64> = self.viewer.pace(&events).into_iter().step_by(2).collect();
        self.sleep(1500).await;
        let pictures = self.viewer.pictures_since(stamps[0]);
        let shown = answers(&stamps, &pictures, |p| {
            p.marker.and_then(|m| input_index(m.keys, keys))
        });
        let app = self.app_trace();
        let all_shown = shown
            .last()
            .and_then(|p| p.as_ref())
            .and_then(|p| Self::seen(app.as_ref(), p))
            .map(|seen| ms(stamps[0], seen));
        let shown: Vec<Shown> = stamps
            .iter()
            .zip(shown)
            .enumerate()
            .filter_map(|(index, (stamp, picture))| {
                Some(Shown {
                    stamp: *stamp,
                    picture: picture?,
                    record: Record::Exact("key", vec![i64::from(keys) + index as i64 + 1]),
                })
            })
            .collect();
        self.latency(
            "fixture burst of 40 chars, each",
            Budget::None,
            40,
            shown,
            all_shown.map_or("the last letter never showed".into(), |at| {
                format!("all 40 letters showed {at:.0} ms after the first was sent")
            }),
        )
        .await;
        Ok(())
    }

    // ---------------------------------------------------------------- sound

    /// The first loud sample after `since`: when this viewer got it, and when a person
    /// would hear it with the app's buffer.
    fn first_sound(&self, since: u64, level: f64) -> Option<(f64, f64)> {
        self.viewer
            .sounds_since(since)
            .into_iter()
            .find(|(_, _, rms, onset)| *rms > level && onset.is_some())
            .map(|(received, frames, _, onset)| {
                let onset = onset.unwrap_or(0);
                let produced = received as f64 - (frames - onset) as f64 * 1_000_000.0 / SOUND_RATE;
                let heard = received as f64
                    + APP_SOUND_BUFFER_MS * 1000.0
                    + onset as f64 * 1_000_000.0 / SOUND_RATE;
                (produced, heard)
            })
    }

    async fn sound(&mut self) -> Result<()> {
        self.open_fixture("/").await?;
        let layout = self.layout()?;
        let tone = layout.tone.center();
        self.viewer.send(self.move_to(tone));
        self.quiet().await;
        let stamp = self.click_no_wait(tone);
        let mut found = None;
        for _ in 0..300 {
            found = self.first_sound(stamp, 300.0);
            if found.is_some() {
                break;
            }
            self.sleep(10).await;
        }
        // The fixture tone plays 2 s; wait it out to see how all of it came.
        self.sleep(2_300).await;
        let loudest = self
            .viewer
            .sounds_since(stamp)
            .into_iter()
            .map(|(_, _, rms, _)| rms)
            .fold(0.0, f64::max);
        self.report.check(
            "sound reaches the viewer",
            loudest > 1000.0,
            format!("loudest 20 ms of the fixture tone: RMS {loudest:.0} (silence is 0, the tone is about 11000 at full volume)"),
        );
        match found {
            Some((produced, heard)) => self.report.notes.push(format!(
                "fixture tone: click -> first sound in this viewer {:.0} ms; a person hears it about {:.0} ms after the click (the app keeps {APP_SOUND_BUFFER_MS:.0} ms buffered)",
                (produced - stamp as f64) / 1000.0,
                (heard - stamp as f64) / 1000.0
            )),
            None => self.report.notes.push("fixture tone: no sound within 3 s of the click".into()),
        }
        let chunks: Vec<(u64, usize, f64)> = self
            .viewer
            .sounds_since(stamp)
            .into_iter()
            .map(|(received, frames, rms, _)| (received, frames, rms))
            .collect();
        let (steady, detail) = sound_flow(&chunks, 1000.0);
        self.report.check(
            "the session's sound comes in steady 20 ms chunks",
            steady,
            detail,
        );
        if self.options.sync_video {
            self.sync().await
        } else {
            self.report.check(
                "sound and picture in sync",
                false,
                "not measured: no sync video was given",
            );
            Ok(())
        }
    }

    fn click_no_wait(&self, at: (f64, f64)) -> u64 {
        let stamp = self.viewer.send(self.button(at, true));
        self.viewer.send(self.button(at, false));
        stamp
    }

    /// The sync video flashes white and beeps at the same moment once a second. Each
    /// flash is paired with the nearest beep as a person would get them.
    async fn sync(&mut self) -> Result<()> {
        self.open_fixture("/sync").await?;
        self.viewer.watch_luma(Some((200, 120, 880, 480)));
        self.quiet().await;
        let start = self.click_no_wait((640.0, 360.0));
        self.sleep(11_500).await;
        self.viewer.watch_luma(None);
        let pictures = self.viewer.pictures_since(start);
        let flashes: Vec<f64> = pictures
            .windows(2)
            .filter(|pair| {
                pair[0].luma.is_some_and(|luma| luma < 60.0)
                    && pair[1].luma.is_some_and(|luma| luma > 160.0)
            })
            .map(|pair| pair[1].decoded as f64)
            .collect();
        let sounds = self.viewer.sounds_since(start);
        let beeps: Vec<f64> = sounds
            .windows(2)
            .filter(|pair| pair[0].2 < 300.0 && pair[1].3.is_some())
            .map(|pair| {
                let (received, _, _, onset) = pair[1];
                received as f64
                    + APP_SOUND_BUFFER_MS * 1000.0
                    + onset.unwrap_or(0) as f64 * 1_000_000.0 / SOUND_RATE
            })
            .collect();
        let offsets: Vec<f64> = flashes
            .iter()
            .filter_map(|flash| {
                beeps
                    .iter()
                    .map(|beep| (beep - flash) / 1000.0)
                    .filter(|offset| offset.abs() < 400.0)
                    .min_by(|a, b| a.abs().total_cmp(&b.abs()))
            })
            .collect();
        let median = percentile(&offsets, 0.5);
        let worst = offsets.iter().copied().map(f64::abs).fold(0.0, f64::max);
        self.report.check(
            "sound and picture in sync",
            offsets.len() >= 5 && median.is_some_and(|m| m.abs() <= crate::report::AV_OFFSET),
            format!(
                "{} flashes, {} beeps, {} paired; sound {} ms after the picture (median), worst {worst:.0} ms; includes the app's {APP_SOUND_BUFFER_MS:.0} ms sound buffer",
                flashes.len(),
                beeps.len(),
                offsets.len(),
                median.map_or("-".into(), |m| format!("{m:.0}"))
            ),
        );
        Ok(())
    }

    // ---------------------------------------------------------------- real sites

    async fn visit(&mut self, name: &str, url: &str) -> bool {
        self.layout = None;
        self.size = (f64::from(WIDTH), f64::from(HEIGHT));
        match self.viewer.navigate(url).await {
            Ok(()) => {
                self.viewer
                    .settle(Duration::from_millis(500), Duration::from_secs(6))
                    .await;
                let file = format!("site-{}.png", name.to_lowercase().replace(' ', "-"));
                self.viewer.save_latest(&self.options.out.join(file));
                true
            }
            Err(error) => {
                let file = format!("site-{}-failed.png", name.to_lowercase().replace(' ', "-"));
                self.viewer.save_latest(&self.options.out.join(file));
                self.report
                    .check(format!("{name} loads"), false, format!("{error:#}"));
                false
            }
        }
    }

    async fn sites(&mut self) -> Result<()> {
        if !self.options.sites {
            self.report.check(
                "real sites",
                false,
                "not run (--no-sites); fixture numbers alone don't count",
            );
            return Ok(());
        }
        if self
            .visit("Wikipedia", "https://en.wikipedia.org/wiki/World_War_II")
            .await
        {
            let (notch, ratio) = self.scroll_singles("Wikipedia", false).await?;
            self.wheel_load("Wikipedia", notch, false).await?;
            if self
                .visit("Wikipedia", "https://en.wikipedia.org/wiki/World_War_II")
                .await
            {
                self.pan_load("Wikipedia", ratio, false).await?;
            }
        }
        if self
            .visit(
                "Wikipedia search",
                "https://en.wikipedia.org/wiki/Special:Search",
            )
            .await
        {
            self.type_on_site().await?;
        }
        if self
            .visit("YouTube", "https://www.youtube.com/watch?v=aqz-KE-bpKQ")
            .await
        {
            self.youtube().await?;
        }
        if self.visit("CNN", "https://edition.cnn.com/").await {
            let (notch, ratio) = self.scroll_singles("CNN", false).await?;
            self.wheel_load("CNN", notch, false).await?;
            if self.visit("CNN", "https://edition.cnn.com/").await {
                self.pan_load("CNN", ratio, false).await?;
            }
        }
        Ok(())
    }

    /// Letters typed into Wikipedia's search box, each to the first picture where a strip
    /// wider than a caret changed.
    async fn type_on_site(&mut self) -> Result<()> {
        let mut focused = false;
        for selector in ["#searchText input", "input[name=search]", "#searchInput"] {
            if self
                .viewer
                .command(BrowserCommand::Click {
                    selector: selector.into(),
                })
                .await
                .is_ok()
            {
                focused = true;
                break;
            }
        }
        if !focused {
            self.report
                .check("Wikipedia search box", false, "no search box to click");
            return Ok(());
        }
        self.viewer
            .settle(Duration::from_millis(400), Duration::from_secs(3))
            .await;
        let sent = 10_usize;
        let mut shown = Vec::new();
        for index in 0..sent {
            let character = if index.is_multiple_of(2) { 'm' } else { 'w' };
            self.viewer.set_baseline();
            let found = self
                .trial(key(character, true), Record::None, |p| {
                    p.changed_width >= LETTER_WIDTH
                })
                .await;
            self.viewer.send(key(character, false));
            shown.extend(found);
            self.viewer
                .settle(Duration::from_millis(300), Duration::from_secs(2))
                .await;
        }
        self.viewer.clear_baseline();
        self.viewer
            .save_latest(&self.options.out.join("site-wikipedia-typed.png"));
        self.latency(
            "Wikipedia search box key -> letter",
            Budget::Pointer,
            sent,
            shown,
            String::new(),
        )
        .await;
        Ok(())
    }

    async fn youtube(&mut self) -> Result<()> {
        // Where YouTube asks about cookies first, the dialog covers the player.
        if self
            .viewer
            .command(BrowserCommand::Click {
                selector: YOUTUBE_CONSENT.into(),
            })
            .await
            .is_ok()
        {
            self.report
                .notes
                .push("YouTube asked about cookies first; the check answered it".into());
            self.sleep(4000).await;
        }
        self.sleep(4000).await;
        let player = (440.0, 300.0);
        self.viewer.send(self.move_to(player));
        let recent = now_us().saturating_sub(1_500_000);
        if self.first_sound(recent, 300.0).is_some() {
            // Already playing: pause, so the measured play starts from silence.
            self.viewer.send(key('k', true));
            self.viewer.send(key('k', false));
            self.sleep(2000).await;
        }
        let mut stamp = self.click_no_wait(player);
        let mut found = None;
        for attempt in 0..2 {
            for _ in 0..500 {
                found = self.first_sound(stamp, 300.0);
                if found.is_some() {
                    break;
                }
                self.sleep(10).await;
            }
            if found.is_some() || attempt == 1 {
                break;
            }
            stamp = self.viewer.send(key('k', true));
            self.viewer.send(key('k', false));
        }
        self.sleep(2000).await;
        self.viewer
            .save_latest(&self.options.out.join("site-youtube-playing.png"));
        let loudest = self
            .viewer
            .sounds_since(stamp)
            .into_iter()
            .map(|(_, _, rms, _)| rms)
            .fold(0.0, f64::max);
        self.report.check(
            "YouTube plays with sound",
            loudest > 300.0,
            format!("loudest 20 ms after play: RMS {loudest:.0}"),
        );
        if let Some((produced, heard)) = found {
            self.report.notes.push(format!(
                "YouTube: play -> first sound in this viewer {:.0} ms; heard about {:.0} ms",
                (produced - stamp as f64) / 1000.0,
                (heard - stamp as f64) / 1000.0
            ));
        }
        // Pause so the rest of the run is quiet, then scroll the page below the player.
        self.viewer.send(key('k', true));
        self.viewer.send(key('k', false));
        self.sleep(500).await;
        self.scroll_singles("YouTube", false).await?;
        Ok(())
    }

    // ---------------------------------------------------------------- refresh

    async fn read_refresh(&mut self) {
        for _ in 0..80 {
            if let Some(report) = self
                .fixture
                .reports()
                .into_iter()
                .find(|report| report["t"] == "refresh")
            {
                let ticks: Vec<f64> = report["ticks"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_f64)
                    .collect();
                let gaps: Vec<f64> = ticks.windows(2).map(|pair| pair[1] - pair[0]).collect();
                self.frame_ms = percentile(&gaps, 0.5);
                if let Some(timer) = report["timer"].as_f64() {
                    self.report
                        .notes
                        .push(format!("the page's clock ticks in {timer:.3} ms steps"));
                }
                return;
            }
            self.sleep(50).await;
        }
    }

    /// Whether the wheel's slow first picture is the engine's frame rate: its first moved
    /// capture, counted in the engine's frames after the engine saw the notch.
    fn explain_refresh(&mut self) {
        let Some(frame) = self.frame_ms else {
            self.report
                .notes
                .push("the fixture never reported its frame rate".into());
            return;
        };
        let start = percentile(&self.wheel_engine, 0.5);
        self.report.notes.push(format!(
            "the engine paints a frame every {frame:.1} ms ({:.0} Hz); a wheel notch's first moved picture was captured {} after the engine saw the notch{}",
            1000.0 / frame,
            start.map_or("-".into(), |ms| format!("{ms:.1} ms")),
            start.map_or(String::new(), |ms| format!(", {:.1} frames", ms / frame))
        ));
    }
}

/// Whether loud sound came the way the daemon sends the engine's own sink: from the first
/// loud chunk to the last, every chunk 20 ms, the chunks as much sound as the time they
/// took to come (none lost, none twice), and no long wait between two. Each chunk is when
/// this viewer got it (microseconds), its frames and its RMS.
fn sound_flow(chunks: &[(u64, usize, f64)], level: f64) -> (bool, String) {
    let first = chunks.iter().position(|chunk| chunk.2 > level);
    let last = chunks.iter().rposition(|chunk| chunk.2 > level);
    let (Some(first), Some(last)) = (first, last) else {
        return (false, "no loud sound came".into());
    };
    let loud = &chunks[first..=last];
    if loud.len() < SOUND_FLOW_CHUNKS {
        return (
            false,
            format!(
                "only {} chunks of loud sound came, too few to judge",
                loud.len()
            ),
        );
    }
    let odd = loud
        .iter()
        .filter(|chunk| chunk.1 != SOUND_CHUNK_FRAMES)
        .count();
    let millis = |from: u64, to: u64| to.saturating_sub(from) as f64 / 1000.0;
    let took = millis(loud[0].0, loud[loud.len() - 1].0);
    // The first chunk's sound was already there when it came.
    let sound: f64 = loud[1..]
        .iter()
        .map(|chunk| chunk.1 as f64 * 1000.0 / SOUND_RATE)
        .sum();
    let gap = loud
        .windows(2)
        .map(|pair| millis(pair[0].0, pair[1].0))
        .fold(0.0, f64::max);
    let paced = took > 0.0 && (0.8..=1.25).contains(&(sound / took));
    (
        odd == 0 && paced && gap <= SOUND_GAP_MS,
        format!(
            "{} chunks, {odd} not 20 ms; {:.2} s of sound came over {:.2} s; longest wait between two {gap:.0} ms (at most {SOUND_GAP_MS:.0})",
            loud.len(),
            sound / 1000.0,
            took / 1000.0
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_index_requires_progress_since_the_initial_counter() {
        assert_eq!(input_index(3, 4), None);
        assert_eq!(input_index(4, 4), None);
        assert_eq!(input_index(5, 4), Some(0));
        assert_eq!(input_index(7, 4), Some(2));
        assert_eq!(input_index(u32::MAX, u32::MAX), None);
    }

    #[test]
    fn typing_sends_other_layouts_letters_as_text_and_space_as_a_key() {
        let events = typed_events();
        let typed: String = events
            .iter()
            .filter_map(|event| match event {
                BrowserInputEvent::Text { text } => Some(text.as_str()),
                BrowserInputEvent::Key {
                    key, down: true, ..
                } => Some(key.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(typed, TYPED);
        let text = |text: &str| BrowserInputEvent::Text { text: text.into() };
        let space = |down| BrowserInputEvent::Key {
            code: "Space".into(),
            key: " ".into(),
            down,
        };
        assert_eq!(
            events,
            [
                text("é"),
                space(true),
                space(false),
                text("ñ"),
                space(true),
                space(false),
                text("ж"),
                space(true),
                space(false),
                text("日本"),
                space(true),
                space(false),
                text("ü"),
            ]
        );
    }

    /// `count` chunks of `frames`, one every `every_ms`, loud or quiet.
    fn sound_chunks(count: u64, every_ms: u64, frames: usize, rms: f64) -> Vec<(u64, usize, f64)> {
        (0..count)
            .map(|index| (1_000_000 + index * every_ms * 1000, frames, rms))
            .collect()
    }

    #[test]
    fn steady_twenty_millisecond_chunks_are_the_engines_sound() {
        let mut chunks = vec![(900_000, 960, 0.0)];
        chunks.extend(sound_chunks(100, 20, 960, 5000.0));
        chunks.push((3_100_000, 960, 0.0));
        let (steady, detail) = sound_flow(&chunks, 1000.0);
        assert!(steady, "{detail}");
        assert!(detail.starts_with("100 chunks, 0 not 20 ms; 1.98 s of sound came over 1.98 s"));
    }

    #[test]
    fn sound_that_stalls_drops_or_comes_in_other_sizes_is_not_steady() {
        let quiet = sound_flow(&sound_chunks(100, 20, 960, 10.0), 1000.0);
        assert_eq!(quiet, (false, "no loud sound came".into()));
        assert!(!sound_flow(&sound_chunks(10, 20, 960, 5000.0), 1000.0).0);
        // Half the chunks lost: 20 ms of sound every 40 ms.
        assert!(!sound_flow(&sound_chunks(50, 40, 960, 5000.0), 1000.0).0);
        // 10 ms pieces as the engine writes them, not regrouped.
        let (steady, detail) = sound_flow(&sound_chunks(200, 10, 480, 5000.0), 1000.0);
        assert!(!steady && detail.contains("200 not 20 ms"), "{detail}");
        // A 320 ms wait halfway through.
        let mut stalled = sound_chunks(50, 20, 960, 5000.0);
        stalled.extend(
            sound_chunks(50, 20, 960, 5000.0)
                .into_iter()
                .map(|(at, frames, rms)| (at + 1_300_000, frames, rms)),
        );
        let (steady, detail) = sound_flow(&stalled, 1000.0);
        assert!(
            !steady && detail.contains("longest wait between two 320 ms"),
            "{detail}"
        );
    }

    #[test]
    fn the_move_path_reads_back_from_the_marker() {
        for index in [0, 1, 799, 800, 801, 1599, 1600, 4999] {
            let (x, y) = path_point(index);
            let marker = Marker {
                x,
                y,
                ..Marker::default()
            };
            assert_eq!(path_index(marker), Some(index), "index {index}");
        }
        assert_eq!(
            path_index(Marker {
                x: 300,
                y: PATH_TOP + 5,
                ..Marker::default()
            }),
            None
        );
    }

    fn picture(received: u64, value: Option<usize>) -> Picture {
        Picture {
            received,
            decoded: received + 1000,
            timing: None,
            y: value.map(|v| v as f64),
            max_y: None,
            marker: None,
            content: 0,
            probes: Vec::new(),
            luma: None,
            changed_width: 0,
            changed_cells: 0,
            changed: true,
            skipped: 0,
        }
    }

    #[test]
    fn a_picture_answers_every_input_it_shows_and_no_later_one() {
        let stamps = [100, 200, 300, 400];
        let pictures = [
            picture(150, None),
            picture(250, Some(1)),
            picture(350, Some(1)),
            picture(450, Some(3)),
        ];
        let shown = answers(&stamps, &pictures, |p| p.y.map(|y| y as usize));
        let at: Vec<Option<u64>> = shown
            .iter()
            .map(|p| p.as_ref().map(|p| p.received))
            .collect();
        assert_eq!(at, [Some(250), Some(250), Some(450), Some(450)]);
    }

    #[test]
    fn a_picture_ahead_of_the_inputs_sent_leaves_the_rest_to_later_pictures() {
        // The page moved further than one input takes it before the second was sent.
        let stamps = [100, 200, 300];
        let pictures = [
            picture(150, Some(2)),
            picture(250, Some(2)),
            picture(350, Some(2)),
        ];
        let shown = answers(&stamps, &pictures, |p| p.y.map(|y| y as usize));
        let at: Vec<Option<u64>> = shown
            .iter()
            .map(|p| p.as_ref().map(|p| p.received))
            .collect();
        assert_eq!(at, [Some(150), Some(250), Some(350)]);
    }

    #[test]
    fn scrolling_needs_the_engine_scroll_position() {
        let still = picture(1, Some(10));
        assert!(!moved(&still, &picture(2, Some(10))));
        assert!(moved(&still, &picture(2, Some(12))));
        assert!(!moved(&picture(1, None), &picture(2, None)));
    }
}
