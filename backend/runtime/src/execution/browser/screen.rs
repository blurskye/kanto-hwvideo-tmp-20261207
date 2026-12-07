//! The live picture and sound of a session's hidden display. The AgentFox engine
//! encodes its own composited window as low-delay H.264 and writes it to
//! `video.sock` in the display directory (engine patch 0023). Kanto starts and stops
//! that stream, crops it to the page and relays it; nothing here captures the
//! compositor. The engine's own sound sink sends raw 48 kHz stereo on the picture
//! socket too (engine patch 0029). On Windows and macOS the person's input goes to the
//! engine on that socket as well.
//!
//! With `KANTO_BROWSER_LAYERS=1` the engine sends its composited layers instead
//! (engine patch 0025): tiles, and per frame the surfaces and scroll frames. They
//! are relayed unchanged and viewers composite them; the H.264 path stays the
//! fallback.
use anyhow::{ensure, Context, Result};
use kanto_contracts::browser::{
    BrowserBox, BrowserPageScroll, BrowserVideoEncoder, BrowserVideoScroll, BrowserWheelRun,
    BrowserWheelVerdict, FrameCopies, MAX_ENCODER_NAME, MAX_VIDEO_DATA,
};
use serde::Deserialize;
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, MutexGuard,
    },
    time::{Duration, Instant},
};
#[cfg(unix)]
use tokio::net::UnixListener;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    sync::{mpsc, Notify},
    task::JoinHandle,
};

/// cage's only output.
const OUTPUT: &str = "HEADLESS-1";
/// How many times a second cage draws the browser.
const REFRESH_HZ: u32 = 60;
/// The engine's picture socket in the display directory.
const SOCKET: &str = "video.sock";
/// 20 ms of 48 kHz stereo s16le.
const SOUND_CHUNK: usize = 3840;
/// Kind, when the first frame plays and the frame count of an engine sound message.
const SOUND_HEADER: usize = 13;
/// The engine's sink sends 10 ms at a time; far more is not its sound.
const MAX_SOUND_FRAMES: usize = 4800;
/// How far an engine sound chunk may start from where the one before ended and
/// still count as following it.
const SOUND_SLACK_MICROS: u64 = 2_000;
/// The encoded transport budget, converted to raw H.264 bytes.
const MAX_PICTURE: usize = MAX_VIDEO_DATA / 4 * 3;
/// The engine queues at most 16 MiB; one message is never larger.
const MAX_MESSAGE: usize = 16 * 1024 * 1024;
/// Kind, key flag, width, height, capture and encode times.
const FRAME_HEADER: usize = 22;
/// From engine version 2 a picture's scroll block follows its header.
const SCROLL_VERSION: u8 = 2;
/// The greeting's flag for an encoder that runs on the video hardware.
const HARDWARE_ENCODER: u8 = 1;
/// The greeting's copy flag for pictures whose colours the CPU converts.
const COPIES_CONVERT: u8 = 1;
/// The name the layers stream greets with; it encodes no video.
const LAYERS_GREETING: &[u8] = b"layers";
/// Flags, nine f32 values and the i32 source rectangle.
const SCROLL_BLOCK: usize = 53;
/// The engine sends one mouse-wheel notch as three lines, as GTK does.
const LINES_PER_NOTCH: f64 = 3.0;
/// Boxes of one kind in a wheel answer.
const MAX_BOXES: usize = 16;
/// Crops whose pictures may still be on their way.
const MAX_CROPS: usize = 8;
const RESIZE_TIMEOUT: Duration = Duration::from_secs(5);
/// A refused display resize is tried once more after this.
const RESIZE_RETRY: Duration = Duration::from_millis(200);
/// How long the engine may take to send its first picture after a start.
const FIRST_PICTURE: Duration = Duration::from_secs(3);
/// The session's very first picture also waits for the engine's encoder to start.
const FIRST_PICTURE_AFTER_LAUNCH: Duration = Duration::from_secs(8);
/// Unix socket paths are short: 108 bytes on Linux, 104 on macOS, with the end byte.
#[cfg(target_os = "macos")]
const SOCKET_PATH_LIMIT: usize = 103;
#[cfg(not(target_os = "macos"))]
const SOCKET_PATH_LIMIT: usize = 107;
/// An engine input answer: kind, u32 seq and u64 dispatch time (contract C2).
const INPUT_ACK: usize = 13;
const FRAMES_PER_SECOND: u16 = 60;
const BITRATE: u32 = 12_000_000;
/// Window chrome larger than this is not chrome.
const MAX_INSET: u32 = 1024;
/// Pictures between two latency reports in the log.
const REPORT_EVERY: u64 = 600;
/// Layer messages (engine patch 0025): reset, surface, surface gone, tile gone, tile
/// and frame.
const LAYER_KINDS: &[u8] = b"WGDXTL";
/// Where a layer frame message keeps its capture time.
const LAYER_CAPTURED: usize = 9;

/// Whether this runtime streams pages as layers rather than H.264.
pub(crate) fn layers_wanted() -> bool {
    std::env::var("KANTO_BROWSER_LAYERS").is_ok_and(|value| value == "1")
}

pub(crate) enum Packet {
    /// The H.264 decoder configuration (avcC), and the encoder that made it when
    /// known.
    Config {
        data: Vec<u8>,
        encoder: Option<BrowserVideoEncoder>,
    },
    Picture {
        key: bool,
        hidden: bool,
        data: Vec<u8>,
        /// When the engine captured it, CLOCK_MONOTONIC microseconds; 0 when unknown.
        captured: u64,
        /// When the engine finished encoding it, on the same clock; 0 when unknown.
        encoded: u64,
        /// The rows around the page and where it was scrolled in this picture.
        scroll: Option<BrowserVideoScroll>,
    },
    /// What a new wheel at the pointer does.
    Wheel(BrowserWheelVerdict),
    /// One engine layer message, whole, for viewers to composite.
    Layer {
        hidden: bool,
        data: Vec<u8>,
    },
    Sound(Vec<u8>),
    Gap,
}

pub(crate) type Sink = Arc<dyn Fn(Packet) + Send + Sync>;

/// Where the selected page sits in the browser window's picture, in device
/// pixels, as AgentFox's `agentfox:view.state` reports it.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PageRect {
    pub(crate) x: i32,
    pub(crate) y: i32,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) window_width: u32,
    pub(crate) window_height: u32,
    pub(crate) scale: f64,
    /// Rows of page the window shows past the viewport's top and bottom (engine
    /// patch 0024), in device pixels.
    #[serde(default)]
    pub(crate) overscan_top: u32,
    #[serde(default)]
    pub(crate) overscan_bottom: u32,
}

impl PageRect {
    /// A rectangle inside a window no larger than the encoder takes.
    pub(crate) fn plausible(&self) -> bool {
        let inside = |offset: i32, side: u32, window: u32| {
            offset >= 0 && u64::from(offset as u32) + u64::from(side) <= u64::from(window)
        };
        (1.0..=4.0).contains(&self.scale)
            && (1..=8192).contains(&self.window_width)
            && (1..=8192).contains(&self.window_height)
            && inside(self.x, self.width, self.window_width)
            && inside(self.y, self.height, self.window_height)
            && u64::from(self.overscan_top) <= self.y as u64
            && u64::from(self.y as u32) + u64::from(self.height) + u64::from(self.overscan_bottom)
                <= u64::from(self.window_height)
    }

    /// Where the person's pointer input lands, in the same window pixels.
    pub(crate) fn input_area(&self) -> kanto_browser_input::Area {
        kanto_browser_input::Area {
            x: self.x,
            y: self.y,
            width: self.width,
            height: self.height,
            window_width: self.window_width,
            window_height: self.window_height,
        }
    }

    /// What the picture shows: the page and the rows of it past its edges.
    fn crop(&self) -> [i32; 4] {
        [
            self.x,
            self.y - self.overscan_top as i32,
            self.width as i32,
            (self.height + self.overscan_top + self.overscan_bottom) as i32,
        ]
    }
}

/// The engine connection, shared with the tasks that accept and read it.
#[derive(Default)]
struct Link {
    state: Mutex<LinkState>,
    first: Notify,
    lost: Notify,
}

#[derive(Default)]
struct LinkState {
    commands: Option<mpsc::UnboundedSender<Vec<u8>>>,
    connection: u64,
    /// What a new connection is told, so a restarted engine streams as asked.
    standing: Vec<u8>,
    sink: Option<Sink>,
    awaiting_first: bool,
    stats: Stats,
    /// The engine sends its decoder configuration only when it changes, so a viewer
    /// that joins later gets it again with each key picture.
    config: Option<Vec<u8>>,
    /// The engine's message version, from its greeting.
    version: u8,
    /// The engine's video encoder, from its greeting; none for the layers stream.
    encoder: Option<BrowserVideoEncoder>,
    /// Recent crops and the page each one was made for, newest last: the engine
    /// names the crop each picture shows.
    crops: VecDeque<([i32; 4], PageRect)>,
    /// Picture pixels per window pixel of the last picture.
    picture_scale: f64,
    /// Where the engine's input answers go (Windows and macOS).
    acks: Option<kanto_browser_input::Injector>,
    /// The engine's sound, regrouped for viewers.
    sound: SoundChunks,
}

impl Link {
    fn lock(&self) -> MutexGuard<'_, LinkState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl LinkState {
    fn send(&self, command: Vec<u8>) -> bool {
        self.commands
            .as_ref()
            .is_some_and(|commands| commands.send(command).is_ok())
    }

    fn remember(&mut self, crop: [i32; 4], page: PageRect) {
        self.crops.retain(|(known, _)| *known != crop);
        self.crops.push_back((crop, page));
        while self.crops.len() > MAX_CROPS {
            self.crops.pop_front();
        }
    }

    fn page_for(&self, source: [i32; 4]) -> Option<PageRect> {
        self.crops
            .iter()
            .rev()
            .find(|(crop, _)| *crop == source)
            .map(|(_, page)| *page)
    }
}

/// Capture-to-relay latency of the engine's pictures, for the log.
#[derive(Default)]
struct Stats {
    pictures: u64,
    since: Option<Instant>,
    relay_micros: u64,
    encode_micros: u64,
}

impl Stats {
    fn record(&mut self, captured: u64, encoded: u64) {
        let now = monotonic_micros();
        let since = *self.since.get_or_insert_with(Instant::now);
        self.pictures += 1;
        self.relay_micros += now.saturating_sub(captured);
        self.encode_micros += encoded.saturating_sub(captured);
        if self.pictures >= REPORT_EVERY {
            let seconds = since.elapsed().as_secs_f64().max(0.001);
            tracing::info!(
                pictures_per_second = self.pictures as f64 / seconds,
                capture_to_relay_ms = self.relay_micros as f64 / self.pictures as f64 / 1000.0,
                capture_to_encoded_ms = self.encode_micros as f64 / self.pictures as f64 / 1000.0,
                "browser picture stream"
            );
            *self = Self::default();
        }
    }
}

/// Microseconds of the clock the engine stamps its pictures and input with (contract
/// C8): CLOCK_MONOTONIC on Linux and macOS.
#[cfg(unix)]
pub(crate) fn monotonic_micros() -> u64 {
    let mut now = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // CLOCK_MONOTONIC is system-wide, so it matches the engine's timestamps.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut now) };
    now.tv_sec as u64 * 1_000_000 + now.tv_nsec as u64 / 1000
}

/// Microseconds of the performance counter, which the engine stamps with on Windows.
#[cfg(windows)]
pub(crate) fn monotonic_micros() -> u64 {
    use windows_sys::Win32::System::Performance::{
        QueryPerformanceCounter, QueryPerformanceFrequency,
    };
    let (mut count, mut frequency) = (0i64, 0i64);
    // SAFETY: each writes one i64 through a valid pointer; neither fails since Windows XP.
    unsafe {
        QueryPerformanceCounter(&mut count);
        QueryPerformanceFrequency(&mut frequency);
    }
    if frequency <= 0 {
        return 0;
    }
    (i128::from(count) * 1_000_000 / i128::from(frequency)) as u64
}

/// One session's display, picture stream and speaker. The stream runs only while
/// someone watches live; pictures stay hidden until the page is ready to be seen.
pub(crate) struct Screen {
    /// Where cage's Wayland socket is, for resizing the display.
    #[cfg(target_os = "linux")]
    display_dir: PathBuf,
    socket: PathBuf,
    link: Arc<Link>,
    accept: Accept,
    /// Whether the engine has sent a picture since the launch.
    pictured: bool,
    shown: Arc<AtomicBool>,
    /// The page size asked for, in device pixels, and its whole-number scale.
    size: Option<(u32, u32, u32)>,
    /// The display mode last set: the page plus the window's own chrome.
    mode: Option<(u32, u32, u32)>,
    /// The browser window's chrome around the page, in CSS pixels.
    inset: (u32, u32),
    crop: Option<[i32; 4]>,
    recording: bool,
    /// The engine sends layers rather than H.264 pictures.
    layers: bool,
}

impl Screen {
    /// Opens the picture socket the engine connects to. It must exist before the
    /// browser starts; `socket` names it for the browser's environment.
    /// `shown` is shared with the session, which hides pictures as soon as it
    /// learns the page is about to change.
    pub(crate) fn new(display_dir: &Path, shown: Arc<AtomicBool>) -> Result<Self> {
        let socket = display_dir.join(SOCKET);
        if socket.as_os_str().len() > SOCKET_PATH_LIMIT {
            return Err(SocketPathTooLong.into());
        }
        let _ = std::fs::remove_file(&socket);
        let link = Arc::new(Link::default());
        let accept = Accept::start(&socket, link.clone(), shown.clone())?;
        Ok(Self {
            #[cfg(target_os = "linux")]
            display_dir: display_dir.to_owned(),
            socket,
            link,
            accept,
            pictured: false,
            shown,
            size: None,
            mode: None,
            inset: (0, 0),
            crop: None,
            recording: false,
            layers: layers_wanted(),
        })
    }

    pub(crate) fn socket(&self) -> &Path {
        &self.socket
    }

    pub(crate) fn layers(&self) -> bool {
        self.layers
    }

    /// Sizes the display so the page is `width` x `height` device pixels at a
    /// whole-number `scale`, so pages lay out in whole CSS pixels. The window's own
    /// toolbars stay: hiding them would change what pages can measure.
    pub(crate) async fn set_size(&mut self, width: u32, height: u32, scale: u32) -> Result<()> {
        self.size = Some((width, height, scale));
        self.apply_mode().await
    }

    pub(crate) fn size(&self) -> Option<(u32, u32, u32)> {
        self.size
    }

    /// Follows where the page sits in the window: the picture is cropped to the
    /// page, and the display grows by the window's chrome so the page keeps the
    /// asked size. True when the display was resized.
    pub(crate) async fn fit(&mut self, page: Option<PageRect>) -> Result<bool> {
        let Some(page) = page.filter(PageRect::plausible) else {
            return Ok(false);
        };
        let crop = page.crop();
        self.link.lock().remember(crop, page);
        if self.crop != Some(crop) {
            self.crop = Some(crop);
            if self.recording {
                let mut state = self.link.lock();
                state.standing = self.start_commands();
                state.send(crop_command(crop));
            }
        }
        // The page's rows past its edges are part of the window's chrome.
        let chrome = |window: u32, side: u32| {
            (f64::from(window.saturating_sub(side)) / page.scale).round() as u32
        };
        let inset = (
            chrome(page.window_width, page.width),
            chrome(page.window_height, page.height),
        );
        if inset == self.inset || inset.0 > MAX_INSET || inset.1 > MAX_INSET {
            return Ok(false);
        }
        self.inset = inset;
        let before = self.mode;
        self.apply_mode().await?;
        Ok(self.mode != before)
    }

    async fn apply_mode(&mut self) -> Result<()> {
        let Some((width, height, scale)) = self.size else {
            return Ok(());
        };
        let mode = (
            width + self.inset.0 * scale,
            height + self.inset.1 * scale,
            scale,
        );
        if self.mode == Some(mode) {
            return Ok(());
        }
        // Windows and macOS have no display of their own: the helper sizes the
        // browser window to the page.
        #[cfg(target_os = "linux")]
        if let Err(first) = self.resize_display(mode).await {
            tracing::debug!("the browser display resize is tried again: {first:#}");
            tokio::time::sleep(RESIZE_RETRY).await;
            self.resize_display(mode).await?;
        }
        self.mode = Some(mode);
        Ok(())
    }

    /// Sets cage's output mode over its Wayland socket, the way wlr-randr does. Setting
    /// the same mode twice is harmless, so a failed try may be repeated. The wait for the
    /// compositor's answer ends at `RESIZE_TIMEOUT` on its own.
    #[cfg(target_os = "linux")]
    async fn resize_display(&self, (width, height, scale): (u32, u32, u32)) -> Result<()> {
        let display_dir = self.display_dir.clone();
        let resize = tokio::task::spawn_blocking(move || {
            let mode = kanto_browser_input::DisplayMode {
                width,
                height,
                scale,
                refresh_hz: REFRESH_HZ,
            };
            kanto_browser_input::resize_display(&display_dir, OUTPUT, mode, RESIZE_TIMEOUT)
        });
        match resize.await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(error)) => Err(ResizeFailed {
                message: if error.kind() == std::io::ErrorKind::TimedOut {
                    "The browser display did not resize in time."
                } else {
                    "The browser display could not be resized."
                },
                detail: error.to_string(),
            }
            .into()),
            Err(error) => {
                Err(anyhow::Error::new(error).context("The browser display could not be resized."))
            }
        }
    }

    pub(crate) fn recording(&self) -> bool {
        self.recording && self.link.lock().commands.is_some()
    }

    /// Returns when the engine's stream is lost while recording.
    pub(crate) async fn recorder_stopped(&mut self) {
        if !self.recording {
            return std::future::pending().await;
        }
        loop {
            let lost = self.link.lost.notified();
            tokio::pin!(lost);
            lost.as_mut().enable();
            if self.link.lock().commands.is_none() {
                return;
            }
            lost.await;
        }
    }

    /// Starts the engine's picture and sound stream, which begins with a key
    /// picture. Pictures stay hidden until `show`.
    pub(crate) async fn record(&mut self, sink: Sink) -> Result<()> {
        self.hide();
        let link = self.link.clone();
        let first = link.first.notified();
        tokio::pin!(first);
        first.as_mut().enable();
        {
            let mut state = link.lock();
            state.sink = Some(sink);
            state.awaiting_first = true;
            state.standing = self.start_commands();
            // Not yet connected: the engine is told on connect.
            let start = state.standing.clone();
            state.send(start);
        }
        self.recording = true;
        let wait = if self.pictured {
            FIRST_PICTURE
        } else {
            FIRST_PICTURE_AFTER_LAUNCH
        };
        if tokio::time::timeout(wait, first).await.is_err() {
            self.stop_picture();
            return Err(NoPicture.into());
        }
        self.pictured = true;
        Ok(())
    }

    /// Whether a picture has arrived since the launch.
    pub(crate) fn pictured(&self) -> bool {
        self.pictured
    }

    /// Where the person's input goes on Windows and macOS: `Injector::engine` encodes
    /// it, and each message is written to the engine on the picture socket.
    #[cfg(not(target_os = "linux"))]
    pub(crate) fn input(&self) -> std::sync::mpsc::Sender<Vec<u8>> {
        let (sender, inbox) = std::sync::mpsc::channel::<Vec<u8>>();
        let link = Arc::downgrade(&self.link);
        // Ends when the last input sender is dropped, or with the screen.
        let _ = std::thread::Builder::new()
            .name("browser-input-relay".into())
            .spawn(move || {
                for message in inbox {
                    let Some(link) = link.upgrade() else {
                        return;
                    };
                    link.lock().send(message);
                }
            });
        sender
    }

    /// The input the engine's answers are reported to.
    pub(crate) fn set_acks(&self, input: Option<kanto_browser_input::Injector>) {
        self.link.lock().acks = input;
    }

    /// Crop first, so the first picture is already the page. Turning layers on
    /// again makes the engine send all of them.
    fn start_commands(&self) -> Vec<u8> {
        let mut commands = self.crop.map(crop_command).unwrap_or_default();
        if self.layers {
            commands.extend([b'R', 1]);
        } else {
            commands.push(b'S');
            commands.extend(FRAMES_PER_SECOND.to_le_bytes());
            commands.extend(BITRATE.to_le_bytes());
        }
        commands
    }

    pub(crate) fn hide(&self) {
        self.shown.store(false, Ordering::SeqCst);
    }

    pub(crate) fn show(&self) {
        show(&self.link, &self.shown);
    }

    pub(crate) fn stop(&mut self) {
        self.hide();
        self.stop_picture();
    }

    fn stop_picture(&mut self) {
        self.recording = false;
        let mut state = self.link.lock();
        state.sink = None;
        state.sound.clear();
        state.awaiting_first = false;
        state.standing.clear();
        if self.layers {
            state.send(vec![b'R', 0]);
        }
        state.send(vec![b'P']);
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        self.stop_picture();
        // The input holds the link through its relay; let go of it.
        self.link.lock().acks = None;
        self.accept.stop(&self.socket);
        let _ = std::fs::remove_file(&self.socket);
    }
}

/// The picture socket's path is longer than the system allows.
#[derive(Debug)]
pub(crate) struct SocketPathTooLong;

impl std::fmt::Display for SocketPathTooLong {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("The browser picture socket path is too long.")
    }
}
impl std::error::Error for SocketPathTooLong {}

/// The engine sent no picture in time after recording started.
#[derive(Debug)]
pub(crate) struct NoPicture;

impl std::fmt::Display for NoPicture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("The browser sent no picture.")
    }
}
impl std::error::Error for NoPicture {}

/// The display could not be resized; `detail` says why, for the log.
#[derive(Debug)]
pub(crate) struct ResizeFailed {
    message: &'static str,
    pub(crate) detail: String,
}

impl std::fmt::Display for ResizeFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message)
    }
}
impl std::error::Error for ResizeFailed {}

/// Accepts the engine's connections on the picture socket.
#[cfg(unix)]
struct Accept(JoinHandle<()>);

#[cfg(unix)]
impl Accept {
    fn start(socket: &Path, link: Arc<Link>, shown: Arc<AtomicBool>) -> Result<Self> {
        use std::os::unix::fs::PermissionsExt as _;
        let listener =
            UnixListener::bind(socket).context("The browser picture socket could not open.")?;
        std::fs::set_permissions(socket, std::fs::Permissions::from_mode(0o600))
            .context("The browser picture socket could not be made private.")?;
        Ok(Self(tokio::spawn(accept(listener, link, shown))))
    }

    fn stop(&self, _socket: &Path) {
        self.0.abort();
    }
}

/// Windows sockets block, so the listener runs on its own thread and each
/// connection is copied to an in-process pipe that the async relay reads.
#[cfg(windows)]
struct Accept {
    stopped: Arc<AtomicBool>,
}

#[cfg(windows)]
impl Accept {
    fn start(socket: &Path, link: Arc<Link>, shown: Arc<AtomicBool>) -> Result<Self> {
        let listener = uds_windows::UnixListener::bind(socket)
            .context("The browser picture socket could not open.")?;
        let stopped = Arc::new(AtomicBool::new(false));
        let runtime = tokio::runtime::Handle::current();
        let stopping = stopped.clone();
        std::thread::Builder::new()
            .name("browser-picture-accept".into())
            .spawn(move || loop {
                let accepted = listener.accept();
                if stopping.load(Ordering::SeqCst) {
                    return;
                }
                match accepted {
                    Ok((stream, _)) => bridge(stream, &runtime, &link, &shown),
                    Err(error) => {
                        tracing::debug!("browser picture socket: {error}");
                        std::thread::sleep(Duration::from_millis(100));
                    }
                }
            })
            .context("The browser picture socket could not open.")?;
        Ok(Self { stopped })
    }

    /// Wakes the listening thread with a connection of our own so it sees the stop.
    fn stop(&self, socket: &Path) {
        if !self.stopped.swap(true, Ordering::SeqCst) {
            let _ = uds_windows::UnixStream::connect(socket);
        }
    }
}

/// One engine connection on Windows: a reading and a writing thread copy between the
/// socket and an in-process pipe, which `connect` serves as on Unix.
#[cfg(windows)]
fn bridge(
    stream: uds_windows::UnixStream,
    runtime: &tokio::runtime::Handle,
    link: &Arc<Link>,
    shown: &Arc<AtomicBool>,
) {
    use std::io::{Read as _, Write as _};
    let Ok(mut reading) = stream.try_clone() else {
        return;
    };
    let mut writing = stream;
    let (ours, theirs) = tokio::io::duplex(256 * 1024);
    let (mut from_daemon, mut to_daemon) = tokio::io::split(theirs);
    let reader = runtime.clone();
    let _ = std::thread::Builder::new()
        .name("browser-picture-read".into())
        .spawn(move || {
            let mut chunk = vec![0u8; 64 * 1024];
            while let Ok(read @ 1..) = reading.read(&mut chunk) {
                if reader
                    .block_on(to_daemon.write_all(&chunk[..read]))
                    .is_err()
                {
                    break;
                }
            }
            let _ = reader.block_on(to_daemon.shutdown());
        });
    let writer = runtime.clone();
    let _ = std::thread::Builder::new()
        .name("browser-picture-write".into())
        .spawn(move || {
            let mut chunk = vec![0u8; 16 * 1024];
            while let Ok(read @ 1..) = writer.block_on(from_daemon.read(&mut chunk)) {
                if writing.write_all(&chunk[..read]).is_err() {
                    break;
                }
            }
            let _ = writing.shutdown(std::net::Shutdown::Both);
        });
    let (read, write) = tokio::io::split(ours);
    let _entered = runtime.enter();
    connect(read, write, link, shown);
}

/// The engine only sends a picture when the page composites, and the last one went out
/// hidden. A page that is not changing would leave the viewer blank, so showing asks for
/// a new key picture.
fn show(link: &Link, shown: &AtomicBool) {
    if !shown.swap(true, Ordering::SeqCst) {
        link.lock().send(vec![b'K']);
    }
}

fn crop_command(crop: [i32; 4]) -> Vec<u8> {
    let mut command = vec![b'C'];
    for value in crop {
        command.extend(value.to_le_bytes());
    }
    command
}

/// Accepts the engine's connection, and its reconnection if the browser restarts.
#[cfg(unix)]
async fn accept(listener: UnixListener, link: Arc<Link>, shown: Arc<AtomicBool>) {
    let uid = rustix::process::getuid().as_raw();
    loop {
        let stream = match listener.accept().await {
            Ok((stream, _)) => stream,
            Err(error) => {
                tracing::debug!("browser picture socket: {error}");
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        // The display directory is private; the peer is this session's engine.
        if !stream.peer_cred().is_ok_and(|peer| peer.uid() == uid) {
            continue;
        }
        let (read, write) = stream.into_split();
        connect(read, write, &link, &shown);
    }
}

fn connect(
    mut read: impl AsyncRead + Unpin + Send + 'static,
    mut write: impl AsyncWrite + Unpin + Send + 'static,
    link: &Arc<Link>,
    shown: &Arc<AtomicBool>,
) {
    let (commands, mut queue) = mpsc::unbounded_channel::<Vec<u8>>();
    let connection = {
        let mut state = link.lock();
        state.connection += 1;
        state.config = None;
        state.encoder = None;
        state.sound.clear();
        if !state.standing.is_empty() {
            let _ = commands.send(state.standing.clone());
        }
        state.commands = Some(commands);
        state.connection
    };
    tokio::spawn(async move {
        while let Some(command) = queue.recv().await {
            if write.write_all(&command).await.is_err() {
                break;
            }
        }
    });
    let (link, shown) = (link.clone(), shown.clone());
    tokio::spawn(async move {
        if let Err(error) = relay(&mut read, &link, &shown, connection).await {
            tracing::debug!("browser picture stream ended: {error:#}");
        }
        let mut state = link.lock();
        if state.connection == connection {
            state.commands = None;
            drop(state);
            link.lost.notify_waiters();
        }
    });
}

/// Engine messages carry their length, so nothing guesses where a picture ends.
async fn relay(
    read: &mut (impl AsyncReadExt + Unpin),
    link: &Link,
    shown: &AtomicBool,
    connection: u64,
) -> Result<()> {
    loop {
        let mut length = [0u8; 4];
        read.read_exact(&mut length).await?;
        let length = u32::from_le_bytes(length) as usize;
        ensure!(
            (1..=MAX_MESSAGE).contains(&length),
            "The browser sent an invalid picture message."
        );
        let mut body = vec![0u8; length];
        read.read_exact(&mut body).await?;
        if body[0] == b'U' {
            let (sink, chunks) = {
                let mut state = link.lock();
                if state.connection != connection {
                    return Ok(());
                }
                match (state.sink.clone(), sound_message(&body)) {
                    (Some(sink), Some((at, samples))) => (sink, state.sound.push(at, samples)),
                    _ => {
                        state.sound.clear();
                        continue;
                    }
                }
            };
            for chunk in chunks {
                sink(Packet::Sound(chunk));
            }
            continue;
        }
        let (sink, config, packet) = {
            let mut state = link.lock();
            if state.connection != connection {
                return Ok(());
            }
            let Some(packet) = engine_packet(&body, shown.load(Ordering::SeqCst), &mut state)
            else {
                continue;
            };
            let mut config = None;
            match &packet {
                // Kept rather than sent: it goes out just before each key picture.
                Packet::Config { data, .. } => {
                    state.config = Some(data.clone());
                    continue;
                }
                Packet::Layer { data, .. } if data[0] == b'L' => {
                    if state.awaiting_first {
                        state.awaiting_first = false;
                        link.first.notify_waiters();
                    }
                    let captured = u64::from_le_bytes(
                        body[LAYER_CAPTURED..LAYER_CAPTURED + 8]
                            .try_into()
                            .unwrap_or_default(),
                    );
                    state.stats.record(captured, captured);
                }
                Packet::Picture { key, data, .. } => {
                    if state.awaiting_first {
                        state.awaiting_first = false;
                        link.first.notify_waiters();
                    }
                    let time = |at: usize| {
                        u64::from_le_bytes(body[at..at + 8].try_into().unwrap_or_default())
                    };
                    state.stats.record(time(6), time(14));
                    if *key {
                        config = key_record(data).or_else(|| state.config.clone());
                    }
                }
                _ => {}
            }
            let config = config.map(|data| Packet::Config {
                data,
                encoder: state.encoder.clone(),
            });
            (state.sink.clone(), config, packet)
        };
        if let Some(sink) = sink {
            if let Some(config) = config {
                sink(config);
            }
            sink(packet);
        }
    }
}

/// When the first frame of an engine sound message plays (on the picture clock),
/// and its samples: 48 kHz stereo s16le.
fn sound_message(body: &[u8]) -> Option<(u64, &[u8])> {
    let at = u64::from_le_bytes(body.get(1..9)?.try_into().ok()?);
    let frames = u32::from_le_bytes(body.get(9..SOUND_HEADER)?.try_into().ok()?) as usize;
    let samples = body.get(SOUND_HEADER..)?;
    ((1..=MAX_SOUND_FRAMES).contains(&frames) && samples.len() == frames * 4)
        .then_some((at, samples))
}

/// The engine's sound in the 20 ms chunks viewers play. When a chunk does not follow
/// the one before (the page went quiet, or the engine fell behind), what is left goes
/// out first, filled up with silence.
#[derive(Default)]
struct SoundChunks {
    pending: Vec<u8>,
    /// When the samples so far end, on the picture clock.
    ends_at: Option<u64>,
}

impl SoundChunks {
    fn push(&mut self, at: u64, samples: &[u8]) -> Vec<Vec<u8>> {
        let mut chunks = Vec::new();
        let follows = self
            .ends_at
            .is_some_and(|end| at.abs_diff(end) <= SOUND_SLACK_MICROS);
        if !follows && !self.pending.is_empty() {
            self.pending.resize(SOUND_CHUNK, 0);
            chunks.push(std::mem::take(&mut self.pending));
        }
        self.pending.extend_from_slice(samples);
        while self.pending.len() >= SOUND_CHUNK {
            let rest = self.pending.split_off(SOUND_CHUNK);
            chunks.push(std::mem::replace(&mut self.pending, rest));
        }
        let frames = (samples.len() / 4) as u64;
        self.ends_at = Some(at + frames * 1_000_000 / 48_000);
        chunks
    }

    fn clear(&mut self) {
        *self = Self::default();
    }
}

/// The decoder record for a key picture, built from the parameter sets it carries.
/// The record the engine's FFmpeg encoder reports repeats each set's NAL header byte
/// (`67 67 42 ..`), which decoders reject; the sets inside the picture are intact.
fn key_record(data: &[u8]) -> Option<Vec<u8>> {
    let (mut sps, mut pps) = (None, None);
    let mut rest = data;
    while let Some(length) = rest.get(..4) {
        let length = u32::from_be_bytes(length.try_into().ok()?) as usize;
        let unit = rest.get(4..4 + length)?;
        match unit.first().map(|header| header & 0x1f) {
            Some(7) if sps.is_none() => sps = Some(unit),
            Some(8) if pps.is_none() => pps = Some(unit),
            _ => {}
        }
        rest = &rest[4 + length..];
    }
    let (sps, pps) = (sps?, pps?);
    // Version, profile, compatibility and level, 4-byte lengths, one SPS.
    let mut record = vec![1, *sps.get(1)?, *sps.get(2)?, *sps.get(3)?, 0xff, 0xe1];
    record.extend(u16::try_from(sps.len()).ok()?.to_be_bytes());
    record.extend_from_slice(sps);
    record.push(1);
    record.extend(u16::try_from(pps.len()).ok()?.to_be_bytes());
    record.extend_from_slice(pps);
    Some(record)
}

/// One engine message: configuration, a picture, a wheel answer, its greeting or an
/// error.
fn engine_packet(body: &[u8], shown: bool, state: &mut LinkState) -> Option<Packet> {
    match *body.first()? {
        b'C' if body.len() > 5 => Some(Packet::Config {
            data: body[5..].to_vec(),
            encoder: state.encoder.clone(),
        }),
        b'F' if body.len() > FRAME_HEADER => {
            let (stamp, start) = if state.version >= SCROLL_VERSION {
                let length = usize::from(u16::from_le_bytes(
                    body.get(FRAME_HEADER..FRAME_HEADER + 2)?.try_into().ok()?,
                ));
                let block = body.get(FRAME_HEADER + 2..FRAME_HEADER + 2 + length)?;
                (Stamp::parse(block), FRAME_HEADER + 2 + length)
            } else {
                (None, FRAME_HEADER)
            };
            let data = body.get(start..).filter(|data| !data.is_empty())?;
            if data.len() > MAX_PICTURE {
                return Some(Packet::Gap);
            }
            let size = |at: usize| u32::from(u16::from_le_bytes([body[at], body[at + 1]]));
            let scroll = stamp.and_then(|stamp| stamp.scroll(size(2), size(4), state));
            Some(Packet::Picture {
                key: body[1] != 0,
                hidden: !shown,
                data: data.to_vec(),
                captured: u64::from_le_bytes(body[6..14].try_into().unwrap_or_default()),
                encoded: u64::from_le_bytes(body[14..22].try_into().unwrap_or_default()),
                scroll,
            })
        }
        b'V' => wheel_verdict(&body[1..], state).map(Packet::Wheel),
        // Layers are in window pixels: wheel answers are too.
        b'L' if body.len() >= LAYER_CAPTURED + 8 => {
            state.picture_scale = 1.0;
            Some(Packet::Layer {
                hidden: !shown,
                data: body.to_vec(),
            })
        }
        kind if kind != b'L' && LAYER_KINDS.contains(&kind) => Some(Packet::Layer {
            hidden: !shown,
            data: body.to_vec(),
        }),
        b'H' => {
            let (version, encoder) = greeting(body);
            state.version = version;
            // Once per stream, and again when the engine changes encoder or the way
            // pictures reach it, such as when hardware failed and it went on in
            // software.
            if encoder != state.encoder {
                if let Some(encoder) = &encoder {
                    let kind = if encoder.hardware {
                        "hardware"
                    } else {
                        "software"
                    };
                    match &encoder.copies {
                        Some(copies) => tracing::info!(
                            "live video encodes on {} ({kind}); pictures reach it by {}: {} GPU \
                             passes, {} CPU copies{}",
                            encoder.name,
                            copies.path,
                            copies.gpu_passes,
                            copies.cpu_copies,
                            if copies.cpu_convert {
                                ", colours converted on the CPU"
                            } else {
                                ""
                            }
                        ),
                        None => tracing::info!("live video encodes on {} ({kind})", encoder.name),
                    }
                }
                state.encoder = encoder;
            }
            None
        }
        b'E' => {
            let reason = String::from_utf8_lossy(&body[1..]);
            tracing::warn!("the browser picture encoder failed: {reason}");
            None
        }
        b'A' if body.len() >= INPUT_ACK => {
            let sequence = u32::from_le_bytes(body[1..5].try_into().ok()?);
            let dispatched = u64::from_le_bytes(body[5..13].try_into().ok()?);
            if let Some(input) = &state.acks {
                input.ack(sequence, dispatched);
            }
            None
        }
        _ => None,
    }
}

/// The engine's greeting: u8 message version, u8 flags, the name of its video
/// encoder (or `layers`) as a u8 length and its bytes, then how pictures reach that
/// encoder: the path as a u8 length and its bytes, u8 GPU passes, u8 CPU copies and
/// u8 copy flags. The layers greeting ends after its name. Names are kept to the
/// contract's length, without control characters.
fn greeting(body: &[u8]) -> (u8, Option<BrowserVideoEncoder>) {
    let version = body.get(1).copied().unwrap_or(0);
    let flags = body.get(2).copied().unwrap_or(0);
    let Some((name, rest)) = body.get(3..).and_then(short_field) else {
        return (version, None);
    };
    if name == LAYERS_GREETING {
        return (version, None);
    }
    let name = engine_text(name);
    if name.trim().is_empty() {
        return (version, None);
    }
    let copies = short_field(rest)
        .and_then(|(path, rest)| match *rest {
            [gpu_passes, cpu_copies, copy_flags, ..] => Some(FrameCopies {
                path: engine_text(path),
                gpu_passes,
                cpu_copies,
                cpu_convert: copy_flags & COPIES_CONVERT != 0,
            }),
            _ => None,
        })
        .filter(|copies| !copies.path.trim().is_empty());
    let encoder = BrowserVideoEncoder {
        name,
        hardware: flags & HARDWARE_ENCODER != 0,
        copies,
    };
    (version, Some(encoder))
}

/// A u8 length and that many bytes, and what follows them.
fn short_field(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
    let (&length, rest) = bytes.split_first()?;
    let length = usize::from(length);
    Some((rest.get(..length)?, &rest[length..]))
}

/// A name from the engine, without control characters and cut on a character
/// boundary to the contract's length.
fn engine_text(bytes: &[u8]) -> String {
    let mut text: String = String::from_utf8_lossy(bytes)
        .chars()
        .filter(|c| !c.is_control())
        .collect();
    let mut end = text.len().min(MAX_ENCODER_NAME);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    text
}

fn f32_at(bytes: &[u8], at: usize) -> Option<f64> {
    let value = f32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?);
    value.is_finite().then_some(f64::from(value))
}

fn i32_at(bytes: &[u8], at: usize) -> Option<i32> {
    Some(i32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

/// Where the engine's root page was scrolled in one picture (engine patch 0024): CSS
/// pixels, and the window rectangle the picture shows.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Stamp {
    valid: bool,
    remote: bool,
    snap: bool,
    hidden_x: bool,
    hidden_y: bool,
    zoom: f64,
    /// x, y, destination x, y, range min x, y, max x, y.
    values: [f64; 8],
    source: [i32; 4],
}

impl Stamp {
    fn parse(block: &[u8]) -> Option<Self> {
        if block.len() < SCROLL_BLOCK {
            return None;
        }
        let flags = block[0];
        let zoom = f32_at(block, 1)?;
        let mut values = [0.0; 8];
        for (index, value) in values.iter_mut().enumerate() {
            *value = f32_at(block, 5 + 4 * index)?;
        }
        let mut source = [0; 4];
        for (index, value) in source.iter_mut().enumerate() {
            *value = i32_at(block, 37 + 4 * index)?;
        }
        Some(Self {
            valid: flags & 1 != 0,
            remote: flags & 2 != 0,
            snap: flags & 8 != 0,
            hidden_x: flags & 16 != 0,
            hidden_y: flags & 32 != 0,
            zoom,
            values,
            source,
        })
    }

    /// In picture pixels, for a `width` x `height` picture. None when the picture is of
    /// a crop no longer known, so a viewer shows it whole.
    fn scroll(&self, width: u32, height: u32, state: &mut LinkState) -> Option<BrowserVideoScroll> {
        let page = state.page_for(self.source)?;
        let [_, source_y, source_width, source_height] = self.source;
        if source_width <= 0 || source_height <= 0 || width == 0 || height == 0 {
            return None;
        }
        let scale = f64::from(height) / f64::from(source_height);
        state.picture_scale = scale;
        let above = (f64::from(page.y - source_y) * scale).round();
        let rows = (f64::from(page.height) * scale).round();
        if above < 0.0 || above + rows > f64::from(height) + 1.0 {
            return None;
        }
        let above = above as u32;
        let below = height.saturating_sub(above + rows as u32);
        let overscan = self.remote && (page.overscan_top > 0 || page.overscan_bottom > 0);
        let zoom = self.zoom * scale;
        let page = (self.valid && zoom > 0.0).then(|| {
            let [x, y, to_x, to_y, min_x, min_y, max_x, max_y] =
                self.values.map(|value| value * zoom);
            BrowserPageScroll {
                x,
                y,
                to_x,
                to_y,
                min_x,
                min_y,
                max_x,
                max_y,
                snap: self.snap,
                locked_x: self.hidden_x,
                locked_y: self.hidden_y,
            }
        });
        Some(BrowserVideoScroll {
            above,
            below,
            overscan,
            page,
        })
    }
}

/// The engine's answer to what a new wheel at the pointer does, in picture pixels and
/// fractions of the page. None before the page's place is known.
fn wheel_verdict(body: &[u8], state: &LinkState) -> Option<BrowserWheelVerdict> {
    let page = state.crops.back()?.1;
    let scale = if state.picture_scale > 0.0 {
        state.picture_scale
    } else {
        1.0
    };
    let (pointer_x, pointer_y) = (f32_at(body, 0)?, f32_at(body, 4)?);
    let root = *body.get(8)?;
    let cancelable = *body.get(9)? != 0;
    let run = match *body.get(10)? {
        0 => BrowserWheelRun::None,
        1 => BrowserWheelRun::Page,
        _ => BrowserWheelRun::Other,
    };
    let (line_x, line_y) = (f32_at(body, 11)?, f32_at(body, 15)?);
    let predictable = *body.get(19)? != 0;
    let (fixed_count, sticky_count) = (usize::from(*body.get(20)?), usize::from(*body.get(21)?));
    if fixed_count > MAX_BOXES || sticky_count > MAX_BOXES {
        return None;
    }
    let boxes = |first: usize, count: usize| -> Option<Vec<BrowserBox>> {
        (first..first + count)
            .map(|index| {
                let at = 22 + 16 * index;
                let [x, y, width, height] = [
                    i32_at(body, at)?,
                    i32_at(body, at + 4)?,
                    i32_at(body, at + 8)?,
                    i32_at(body, at + 12)?,
                ]
                .map(|value| f64::from(value) * scale);
                Some(BrowserBox {
                    x: x.round() as i32,
                    y: y.round() as i32,
                    width: width.max(0.0).round() as u32,
                    height: height.max(0.0).round() as u32,
                })
            })
            .collect()
    };
    let fraction = |pointer: f64, offset: i32, side: u32| {
        (pointer - f64::from(offset)) / f64::from(side.max(1))
    };
    Some(BrowserWheelVerdict {
        x: fraction(pointer_x, page.x, page.width),
        y: fraction(pointer_y, page.y, page.height),
        down: root & 1 != 0,
        up: root & 2 != 0,
        right: root & 4 != 0,
        left: root & 8 != 0,
        cancelable,
        run,
        notch_x: LINES_PER_NOTCH * line_x.abs() * scale,
        notch_y: LINES_PER_NOTCH * line_y.abs() * scale,
        predictable,
        fixed: boxes(0, fixed_count)?,
        sticky: boxes(fixed_count, sticky_count)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(body: &[u8]) -> Vec<u8> {
        let mut message = (body.len() as u32).to_le_bytes().to_vec();
        message.extend_from_slice(body);
        message
    }

    fn frame(key: bool, data: &[u8]) -> Vec<u8> {
        let mut body = vec![b'F', u8::from(key), 16, 0, 16, 0];
        body.extend(1_000u64.to_le_bytes());
        body.extend(2_000u64.to_le_bytes());
        body.extend_from_slice(data);
        body
    }

    #[tokio::test]
    async fn each_key_picture_carries_the_config_and_pictures_stay_hidden_until_shown() {
        let mut stream = message(b"H\x01\x00\x0blibopenh264");
        stream.extend(message(&[b'C', 16, 0, 16, 0, 1, 2]));
        stream.extend(message(&frame(true, &vec![0; MAX_PICTURE + 1])));
        stream.extend(message(&frame(true, &[3])));
        stream.extend(message(&frame(false, &[4])));
        // A restarted encoder with the same settings sends no new config; a viewer
        // that joined since still needs it before this key picture.
        stream.extend(message(&frame(true, &[5])));
        stream.extend(message(b"Eencode"));
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let record = seen.clone();
        let sink: Sink = Arc::new(move |packet| {
            record.lock().unwrap().push(match packet {
                Packet::Config { data, encoder } => {
                    let encoder = encoder.expect("the greeting named the encoder");
                    format!("config {data:?} {} {}", encoder.name, encoder.hardware)
                }
                Packet::Picture {
                    key, hidden, data, ..
                } => format!("{key} {hidden} {data:?}"),
                Packet::Wheel(_) => "wheel".into(),
                Packet::Layer { hidden, data } => format!("layer {hidden} {}", data[0] as char),
                Packet::Sound(_) => "sound".into(),
                Packet::Gap => "gap".into(),
            })
        });
        let link = Link::default();
        {
            let mut state = link.lock();
            state.connection = 1;
            state.sink = Some(sink);
            state.awaiting_first = true;
        }
        let shown = AtomicBool::new(false);
        let ended = relay(&mut stream.as_slice(), &link, &shown, 1).await;
        assert!(ended.is_err(), "the stream ends at end of input");
        assert!(!link.lock().awaiting_first);
        assert_eq!(
            *seen.lock().unwrap(),
            [
                "gap",
                "config [1, 2] libopenh264 false",
                "true true [3]",
                "false true [4]",
                "config [1, 2] libopenh264 false",
                "true true [5]"
            ]
        );
    }

    #[tokio::test]
    async fn layer_messages_go_out_whole_and_a_frame_is_the_first_picture() {
        let mut frame = vec![b'L'];
        frame.extend(7u64.to_le_bytes());
        frame.extend(1_000u64.to_le_bytes());
        let mut stream = message(b"H\x04\x00\x06layers");
        stream.extend(message(&[b'G', 1, 0, 0, 0, 0, 0, 0, 0]));
        stream.extend(message(&frame));
        // Too short to carry its capture time.
        stream.extend(message(b"L\x01"));
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let record = seen.clone();
        let sink: Sink = Arc::new(move |packet| {
            if let Packet::Layer { hidden, data } = packet {
                record.lock().unwrap().push((hidden, data));
            }
        });
        let link = Link::default();
        {
            let mut state = link.lock();
            state.connection = 1;
            state.sink = Some(sink);
            state.awaiting_first = true;
            state.picture_scale = 0.5;
        }
        let shown = AtomicBool::new(false);
        let ended = relay(&mut stream.as_slice(), &link, &shown, 1).await;
        assert!(ended.is_err(), "the stream ends at end of input");
        let state = link.lock();
        assert!(!state.awaiting_first);
        assert_eq!(state.version, 4);
        assert_eq!(state.encoder, None);
        assert_eq!(state.picture_scale, 1.0);
        assert_eq!(
            *seen.lock().unwrap(),
            [(true, vec![b'G', 1, 0, 0, 0, 0, 0, 0, 0]), (true, frame)]
        );
    }

    #[test]
    fn the_greeting_names_the_encoder_and_how_pictures_reach_it() {
        let encoder = |name: &str, hardware, copies: Option<(&str, u8, u8, bool)>| {
            Some(BrowserVideoEncoder {
                name: name.into(),
                hardware,
                copies: copies.map(|(path, gpu_passes, cpu_copies, cpu_convert)| FrameCopies {
                    path: path.into(),
                    gpu_passes,
                    cpu_copies,
                    cpu_convert,
                }),
            })
        };
        // The bytes the engine's AppendHello writes (TestAgentFoxFrame.cpp).
        assert_eq!(
            greeting(b"H\x04\x01\x0ah264_vaapi\x06dmabuf\x02\x00\x00"),
            (
                4,
                encoder("h264_vaapi", true, Some(("dmabuf", 2, 0, false)))
            )
        );
        assert_eq!(
            greeting(b"H\x04\x00\x0blibopenh264\x08readback\x00\x02\x01"),
            (
                4,
                encoder("libopenh264", false, Some(("readback", 0, 2, true)))
            )
        );
        // Platform pictures on macOS and Windows (patches 0031 and 0032).
        assert_eq!(
            greeting(b"H\x04\x01\x19apple hardware VT encoder\x09iosurface\x02\x00\x00"),
            (
                4,
                encoder(
                    "apple hardware VT encoder",
                    true,
                    Some(("iosurface", 2, 0, false))
                )
            )
        );
        assert_eq!(
            greeting(b"H\x04\x00\x10H264 Encoder MFT\x05d3d11\x02\x02\x00"),
            (
                4,
                encoder("H264 Encoder MFT", false, Some(("d3d11", 2, 2, false)))
            )
        );
        // Only the lowest bit of the flags means hardware, and of the copy flags a
        // conversion on the CPU.
        assert_eq!(
            greeting(b"H\x04\x02\x0blibopenh264\x08readback\x02\x01\x02"),
            (
                4,
                encoder("libopenh264", false, Some(("readback", 2, 1, false)))
            )
        );
        // Copies cut short or without a path are not known; the encoder still is.
        assert_eq!(
            greeting(b"H\x04\x01\x0ah264_vaapi\x06dmabuf\x02\x00"),
            (4, encoder("h264_vaapi", true, None))
        );
        assert_eq!(
            greeting(b"H\x04\x01\x0ah264_vaapi"),
            (4, encoder("h264_vaapi", true, None))
        );
        assert_eq!(
            greeting(b"H\x04\x01\x0ah264_vaapi\x00\x02\x00\x00"),
            (4, encoder("h264_vaapi", true, None))
        );
        // The layers stream and a greeting cut short name no encoder.
        assert_eq!(greeting(b"H\x04\x00\x06layers"), (4, None));
        assert_eq!(greeting(b"H\x04\x01\x0ah264"), (4, None));
        assert_eq!(greeting(b"H\x04\x01\x00"), (4, None));
        assert_eq!(greeting(b"H\x04\x01"), (4, None));
        assert_eq!(greeting(b"H\x04"), (4, None));
        assert_eq!(greeting(b"H"), (0, None));
        // Control characters go; a long name is cut on a character boundary.
        assert_eq!(
            greeting(b"H\x04\x00\x0dlib\nopenh264\x07\x07d\tmabuf\x01\x00\x00"),
            (
                4,
                encoder("libopenh264", false, Some(("dmabuf", 1, 0, false)))
            )
        );
        let mut long = b"H\x04\x01\x50".to_vec();
        long.extend("\u{e9}".repeat(40).as_bytes());
        let name = greeting(&long).1.expect("a long name is kept").name;
        assert_eq!(name, "\u{e9}".repeat(MAX_ENCODER_NAME / 2));
    }

    #[test]
    fn configurations_carry_the_encoder_of_the_latest_greeting() {
        let mut state = LinkState::default();
        let current = |state: &LinkState| {
            state.encoder.as_ref().map(|e| {
                let path = e.copies.as_ref().map(|c| c.path.clone());
                (e.name.clone(), e.hardware, path)
            })
        };
        let vaapi = b"H\x04\x01\x0ah264_vaapi\x06dmabuf\x02\x00\x00";
        assert!(engine_packet(vaapi, true, &mut state).is_none());
        assert_eq!(state.version, 4);
        assert_eq!(
            current(&state),
            Some(("h264_vaapi".into(), true, Some("dmabuf".into())))
        );
        // A configuration carries the encoder that made it.
        let Some(Packet::Config { data, encoder }) =
            engine_packet(&[b'C', 16, 0, 16, 0, 1, 2], true, &mut state)
        else {
            panic!("a configuration");
        };
        assert_eq!(data, [1, 2]);
        assert_eq!(encoder, state.encoder);
        // Drawing into the encoder's pictures failed: the same encoder, read back.
        let failed = b"Edmabuf: the GPU did not finish a picture in time";
        assert!(engine_packet(failed, true, &mut state).is_none());
        let readback = b"H\x04\x01\x0ah264_vaapi\x08readback\x02\x02\x00";
        assert!(engine_packet(readback, true, &mut state).is_none());
        assert_eq!(
            current(&state),
            Some(("h264_vaapi".into(), true, Some("readback".into())))
        );
        // Hardware failed: the engine greets again with its software encoder.
        assert!(engine_packet(b"Ehardware: no surface", true, &mut state).is_none());
        let software = b"H\x04\x00\x0blibopenh264\x08readback\x02\x01\x00";
        assert!(engine_packet(software, true, &mut state).is_none());
        assert_eq!(
            current(&state),
            Some(("libopenh264".into(), false, Some("readback".into())))
        );
    }

    #[test]
    fn a_key_picture_record_comes_from_the_parameter_sets_it_carries() {
        let sps = [0x67, 0x42, 0xc0, 0x33, 0xda, 0x01];
        let pps = [0x68, 0xce, 0x02, 0x3c, 0x80];
        let mut picture = Vec::new();
        for unit in [&sps[..], &pps[..], &[0x65, 0x88, 0x84][..]] {
            picture.extend((unit.len() as u32).to_be_bytes());
            picture.extend_from_slice(unit);
        }
        let mut expected = vec![1, 0x42, 0xc0, 0x33, 0xff, 0xe1, 0, 6];
        expected.extend(sps);
        expected.extend([1, 0, 5]);
        expected.extend(pps);
        assert_eq!(key_record(&picture), Some(expected));
        // Without both sets, or with a cut-off unit, the engine's record is used.
        assert_eq!(key_record(&picture[10..]), None);
        assert_eq!(key_record(&picture[..picture.len() - 1]), None);
        assert_eq!(key_record(&[3]), None);
    }

    #[test]
    fn showing_hidden_pictures_asks_for_a_key_picture_once() {
        let link = Link::default();
        let (commands, mut sent) = mpsc::unbounded_channel();
        link.lock().commands = Some(commands);
        let shown = AtomicBool::new(false);
        show(&link, &shown);
        show(&link, &shown);
        assert!(shown.load(Ordering::SeqCst));
        assert_eq!(sent.try_recv().unwrap(), b"K");
        assert!(
            sent.try_recv().is_err(),
            "an already shown picture asks for nothing"
        );
    }

    /// An engine sound message as the engine writes it (engine patch 0029).
    fn sound(at: u64, samples: &[i16]) -> Vec<u8> {
        let mut body = vec![b'U'];
        body.extend(at.to_le_bytes());
        body.extend(((samples.len() / 2) as u32).to_le_bytes());
        for sample in samples {
            body.extend(sample.to_le_bytes());
        }
        body
    }

    #[test]
    fn a_sound_message_is_read_byte_for_byte() {
        let body = [
            b'U', 8, 7, 6, 5, 4, 3, 2, 1, 2, 0, 0, 0, 1, 0, 0xff, 0xff, 2, 0, 0x00, 0x80,
        ];
        assert_eq!(sound(0x0102_0304_0506_0708, &[1, -1, 2, i16::MIN]), body);
        assert_eq!(
            sound_message(&body),
            Some((0x0102_0304_0506_0708, &body[SOUND_HEADER..]))
        );
        assert_eq!(sound_message(&sound(5, &[])), None, "no frames");
        assert_eq!(sound_message(&body[..body.len() - 1]), None, "a cut sample");
        assert_eq!(
            sound_message(&body[..SOUND_HEADER - 1]),
            None,
            "a cut header"
        );
        let mut extra = body.to_vec();
        extra.extend([0, 0, 0, 0]);
        assert_eq!(sound_message(&extra), None, "more frames than it says");
        assert_eq!(
            sound_message(&sound(5, &[0; (MAX_SOUND_FRAMES + 1) * 2])),
            None,
            "too long to be the sink's"
        );
        assert!(sound_message(&sound(5, &[0; MAX_SOUND_FRAMES * 2])).is_some());
    }

    #[test]
    fn engine_sound_goes_out_in_twenty_millisecond_chunks() {
        let ten = |value: u8| vec![value; SOUND_CHUNK / 2];
        let mut chunks = SoundChunks::default();
        assert!(chunks.push(1_000_000, &ten(1)).is_empty());
        assert_eq!(chunks.push(1_010_000, &ten(2)), [[ten(1), ten(2)].concat()]);
        // A little late still follows.
        assert!(chunks.push(1_021_000, &ten(3)).is_empty());
        // After a pause, the half chunk goes out first, filled with silence.
        assert_eq!(chunks.push(1_200_000, &ten(4)), [[ten(3), ten(0)].concat()]);
        assert_eq!(chunks.push(1_210_000, &ten(5)), [[ten(4), ten(5)].concat()]);
        // A message that is not 10 ms long still lines up.
        let thirty = vec![6; SOUND_CHUNK / 2 * 3];
        let out = chunks.push(1_220_000, &thirty);
        assert_eq!(out, [vec![6; SOUND_CHUNK]]);
        assert_eq!(chunks.push(1_250_000, &ten(7)).len(), 1);
        chunks.clear();
        assert!(chunks.push(5_000_000, &ten(8)).is_empty());
    }

    #[tokio::test]
    async fn engine_sound_reaches_viewers_only_while_recording() {
        let tone: Vec<i16> = (0..960).map(|i| (i % 100) as i16).collect();
        let mut stream = message(&sound(1_000_000, &tone));
        stream.extend(message(&sound(1_010_000, &tone)));
        stream.extend(message(b"U\x00"));
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let record = seen.clone();
        let sink: Sink = Arc::new(move |packet| {
            if let Packet::Sound(data) = packet {
                record.lock().unwrap().push(data);
            }
        });
        let link = Link::default();
        {
            let mut state = link.lock();
            state.connection = 1;
            state.sink = Some(sink);
        }
        let shown = AtomicBool::new(false);
        assert!(relay(&mut stream.as_slice(), &link, &shown, 1)
            .await
            .is_err());
        let expected: Vec<u8> = tone
            .iter()
            .chain(&tone)
            .flat_map(|s| s.to_le_bytes())
            .collect();
        assert_eq!(*seen.lock().unwrap(), [expected]);

        // Without a viewer nothing is kept for later.
        link.lock().sink = None;
        let stream = message(&sound(2_000_000, &tone));
        assert!(relay(&mut stream.as_slice(), &link, &shown, 1)
            .await
            .is_err());
        assert!(link.lock().sound.pending.is_empty());
    }

    #[tokio::test]
    async fn an_oversized_message_ends_the_stream() {
        let mut stream = ((MAX_MESSAGE + 1) as u32).to_le_bytes().to_vec();
        stream.extend([0; 8]);
        let link = Link::default();
        let shown = AtomicBool::new(true);
        assert!(relay(&mut stream.as_slice(), &link, &shown, 0)
            .await
            .is_err());
    }

    fn page_with_overscan() -> PageRect {
        PageRect {
            x: 0,
            y: 85,
            width: 1280,
            height: 800,
            window_width: 1280,
            window_height: 981,
            scale: 1.0,
            overscan_top: 85,
            overscan_bottom: 96,
        }
    }

    fn stamped_frame(source: [i32; 4], flags: u8, values: [f32; 9], data: &[u8]) -> Vec<u8> {
        let mut body = vec![b'F', 1];
        body.extend(1280u16.to_le_bytes());
        body.extend((source[3] as u16).to_le_bytes());
        body.extend(1_000u64.to_le_bytes());
        body.extend(2_000u64.to_le_bytes());
        let mut block = vec![flags];
        for value in values {
            block.extend(value.to_le_bytes());
        }
        for value in source {
            block.extend(value.to_le_bytes());
        }
        body.extend((block.len() as u16).to_le_bytes());
        body.extend(block);
        body.extend_from_slice(data);
        body
    }

    #[test]
    fn a_stamped_picture_names_its_rows_and_where_the_page_was() {
        let page = page_with_overscan();
        let mut state = LinkState {
            version: SCROLL_VERSION,
            ..LinkState::default()
        };
        state.remember(page.crop(), page);
        assert_eq!(page.crop(), [0, 0, 1280, 981]);
        // Valid and remote, zoom 1, at 300 gliding to 357, range 0..4000.
        let values = [1.0, 0.0, 300.0, 0.0, 357.0, 0.0, 0.0, 0.0, 4000.0];
        let body = stamped_frame(page.crop(), 1 | 2 | 4, values, &[9]);
        let Some(Packet::Picture { data, scroll, .. }) = engine_packet(&body, true, &mut state)
        else {
            panic!("expected a picture");
        };
        assert_eq!(data, [9]);
        let scroll = scroll.expect("rows and scroll");
        assert_eq!(
            (scroll.above, scroll.below, scroll.overscan),
            (85, 96, true)
        );
        let at = scroll.page.expect("where the page was");
        assert_eq!((at.y, at.to_y, at.max_y), (300.0, 357.0, 4000.0));
        assert!(!at.locked_y && !at.snap);
        // A crop the daemon no longer knows is shown whole, without a scroll.
        let body = stamped_frame([0, 85, 1280, 800], 3, values, &[9]);
        let Some(Packet::Picture { scroll, .. }) = engine_packet(&body, true, &mut state) else {
            panic!("expected a picture");
        };
        assert_eq!(scroll, None);
        // A page painted in the parent has no rows past its edges, and an invalid
        // stamp says nothing about where the page was.
        let body = stamped_frame(page.crop(), 0, values, &[9]);
        let Some(Packet::Picture { scroll, .. }) = engine_packet(&body, true, &mut state) else {
            panic!("expected a picture");
        };
        let scroll = scroll.unwrap();
        assert!(!scroll.overscan && scroll.page.is_none());
        // A cut-off block is no picture at all.
        let mut short = stamped_frame(page.crop(), 3, values, &[]);
        short.truncate(30);
        assert!(engine_packet(&short, true, &mut state).is_none());
    }

    #[test]
    fn a_wheel_answer_is_in_page_fractions_and_picture_pixels() {
        let page = page_with_overscan();
        let mut state = LinkState::default();
        assert!(wheel_verdict(&[0; 22], &state).is_none(), "no page yet");
        state.remember(page.crop(), page);
        state.picture_scale = 1.0;
        let mut body = Vec::new();
        body.extend(640f32.to_le_bytes());
        body.extend(485f32.to_le_bytes());
        body.extend([1 | 2, 0, 1]);
        body.extend(0f32.to_le_bytes());
        body.extend(19f32.to_le_bytes());
        body.extend([1, 1, 0]);
        for value in [0i32, 0, 1280, 60] {
            body.extend(value.to_le_bytes());
        }
        let verdict = wheel_verdict(&body, &state).unwrap();
        assert_eq!((verdict.x, verdict.y), (0.5, 0.5));
        assert!(verdict.down && verdict.up && !verdict.left && !verdict.cancelable);
        assert_eq!(verdict.run, BrowserWheelRun::Page);
        assert_eq!(verdict.notch_y, 57.0);
        assert!(verdict.predictable);
        assert_eq!(
            verdict.fixed,
            [BrowserBox {
                x: 0,
                y: 0,
                width: 1280,
                height: 60
            }]
        );
        assert!(verdict.sticky.is_empty());
        // A box count past the end is refused.
        body[20] = 2;
        assert!(wheel_verdict(&body, &state).is_none());
    }

    #[test]
    fn start_commands_crop_before_starting() {
        let crop = crop_command([0, 80, 1280, 800]);
        assert_eq!(crop.len(), 17);
        assert_eq!(crop[0], b'C');
        assert_eq!(&crop[5..9], &80i32.to_le_bytes());
    }

    #[test]
    fn page_rects_must_sit_inside_their_window() {
        let page = PageRect {
            x: 0,
            y: 85,
            width: 1280,
            height: 800,
            window_width: 1280,
            window_height: 885,
            scale: 1.0,
            overscan_top: 0,
            overscan_bottom: 0,
        };
        assert!(page.plausible());
        assert!(PageRect {
            overscan_top: 85,
            ..page
        }
        .plausible());
        assert!(!PageRect {
            overscan_top: 86,
            ..page
        }
        .plausible());
        assert!(!PageRect {
            overscan_bottom: 1,
            ..page
        }
        .plausible());
        assert!(!PageRect {
            height: 900,
            ..page
        }
        .plausible());
        assert!(!PageRect { scale: 0.0, ..page }.plausible());
    }
}
