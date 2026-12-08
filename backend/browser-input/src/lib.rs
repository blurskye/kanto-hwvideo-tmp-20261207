//! A person's live input for the browser. Two ways in, chosen when the browser starts:
//!
//! - Linux: real input devices of the browser's own display. The viewer's events become a
//!   virtual pointer and a virtual keyboard in the session's private compositor (wlroots
//!   `zwlr_virtual_pointer_v1` and `zwp_virtual_keyboard_v1`, the way wayvnc does it), so
//!   the engine gets the same events a local mouse, wheel, touchpad and keyboard give it,
//!   and runs its own wheel and touchpad scrolling ([`Injector::start`]).
//! - Windows and macOS: short messages on the engine's picture socket, which the engine
//!   turns into its own widget events ([`Injector::engine`]). The engine answers each
//!   with the time it dispatched it ([`Injector::ack`]).
//!
//! Both read the viewer's events through the same translation: where the page sits in the
//! window, a move to the same spot sent once, wheel notches, and a finger scroll ending
//! when the fingers rest. Sending never waits for the browser. Whatever the current viewer
//! holds is let go of when another viewer takes over, on [`Injector::release`], and when
//! the injector ends.

mod engine;
#[cfg(target_os = "linux")]
mod keymap;
mod keys;
mod translate;
#[cfg(target_os = "linux")]
mod wayland;

use kanto_contracts::browser::BrowserInputEvent;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Instant;

pub use translate::Area;
use translate::{Op, Translator};
#[cfg(target_os = "linux")]
pub use wayland::DisplayMode;

/// How long a failed connection waits before the next event tries again.
#[cfg(target_os = "linux")]
const RECONNECT_WAIT: std::time::Duration = std::time::Duration::from_secs(1);
/// How long the display may take to show its seat when the browser starts. A loaded
/// machine drawing in software can be slow to answer.
#[cfg(target_os = "linux")]
const CONNECT_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

enum Command {
    Area(Area),
    /// The viewer, its event, and the event's trace stamp when a latency check sent it.
    Event(String, BrowserInputEvent, Option<u64>),
    Release(String),
    /// The engine dispatched the input message with this sequence number at this time.
    Ack(u32, u64),
    /// Answered once everything sent before it is written.
    Sync(mpsc::Sender<()>),
}

/// The live input of one browser. Cloning shares it; the last clone dropped lets go of
/// everything held and ends it.
#[derive(Clone)]
pub struct Injector {
    commands: mpsc::Sender<Command>,
}

impl Injector {
    /// Input devices for the compositor whose Wayland socket is in `display_dir`. They
    /// connect now, and the browser fails to start when the display has no seat or no
    /// virtual pointer and keyboard. Lost later, they connect again on the next event.
    #[cfg(target_os = "linux")]
    pub fn start(display_dir: PathBuf) -> std::io::Result<Self> {
        use std::io::{Error, ErrorKind};
        let (commands, inbox) = mpsc::channel();
        let (ready, connected) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("browser-input".into())
            .spawn(move || {
                let devices = match Devices::connect(display_dir) {
                    Ok(devices) => devices,
                    Err(error) => {
                        let _ = ready.send(Err(error));
                        return;
                    }
                };
                let _ = ready.send(Ok(()));
                run(Output::Devices(devices), Translator::new(), inbox);
            })?;
        match connected.recv_timeout(CONNECT_WAIT) {
            Ok(Ok(())) => Ok(Self { commands }),
            Ok(Err(error)) => Err(error),
            Err(mpsc::RecvTimeoutError::Timeout) => Err(Error::new(
                ErrorKind::TimedOut,
                format!(
                    "the browser display did not answer within {} s",
                    CONNECT_WAIT.as_secs()
                ),
            )),
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(Error::other(
                "the browser input thread ended before it connected",
            )),
        }
    }

    /// The browser's display has its own input devices only on Linux; elsewhere the
    /// engine takes input on its picture socket ([`Injector::engine`]).
    #[cfg(not(target_os = "linux"))]
    pub fn start(display_dir: PathBuf) -> std::io::Result<Self> {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            format!(
                "{} has no input devices on this system",
                display_dir.display()
            ),
        ))
    }

    /// Input for an engine that takes it on its picture socket: each event becomes
    /// messages handed to `out`, in order, which the runtime writes to the socket.
    pub fn engine(out: mpsc::Sender<Vec<u8>>) -> Self {
        let (commands, inbox) = mpsc::channel();
        let output = Output::Engine(engine::Engine::new(out));
        let spawned = std::thread::Builder::new()
            .name("browser-input".into())
            .spawn(move || run(output, Translator::engine(), inbox));
        if let Err(error) = spawned {
            tracing::warn!("browser input could not start: {error}");
        }
        Self { commands }
    }

    /// Where the page sits in the browser window, in device pixels.
    pub fn set_area(&self, area: Area) {
        let _ = self.commands.send(Command::Area(area));
    }

    /// One event from `viewer`, after every earlier one. Another viewer's held buttons
    /// and keys are let go of first. A traced event is noted once it is written (see
    /// [`trace`]).
    pub fn send(&self, viewer: &str, event: BrowserInputEvent, trace: Option<u64>) {
        let _ = self
            .commands
            .send(Command::Event(viewer.to_owned(), event, trace));
    }

    /// Lets go of everything `viewer` holds, after its sent input.
    pub fn release(&self, viewer: &str) {
        let _ = self.commands.send(Command::Release(viewer.to_owned()));
    }

    /// The engine's answer to an input message: message `seq` was dispatched at
    /// `dispatched_us`, in microseconds of the clock [`monotonic_micros`] reads. A traced
    /// event is noted as dispatched then.
    pub fn ack(&self, seq: u32, dispatched_us: u64) {
        let _ = self.commands.send(Command::Ack(seq, dispatched_us));
    }

    /// Waits until everything sent so far is written.
    pub fn sync(&self) {
        let (done, wait) = mpsc::channel();
        if self.commands.send(Command::Sync(done)).is_ok() {
            let _ = wait.recv();
        }
    }
}

/// Sets `output` of the display whose Wayland socket is in `display_dir` to `mode`,
/// through the compositor's output management (wlroots `zwlr_output_manager_v1`, what
/// wlr-randr uses), on a connection of its own. Blocks for at most `wait` while the
/// compositor answers; a display that does not answer in time is a `TimedOut` error.
/// Setting the same mode again is harmless.
#[cfg(target_os = "linux")]
pub fn resize_display(
    display_dir: &std::path::Path,
    output: &str,
    mode: DisplayMode,
    wait: std::time::Duration,
) -> std::io::Result<()> {
    wayland::resize(display_dir, output, mode, Instant::now() + wait)
}

/// Where translated input goes.
enum Output {
    #[cfg(target_os = "linux")]
    Devices(Devices),
    Engine(engine::Engine),
}

impl Output {
    fn apply(&mut self, ops: &[Op], traced: Option<u64>) {
        match self {
            #[cfg(target_os = "linux")]
            Output::Devices(devices) => devices.apply(ops, event_time()),
            Output::Engine(engine) => engine.apply(ops, traced),
        }
    }

    fn ack(&mut self, seq: u32, dispatched_us: u64) {
        match self {
            #[cfg(target_os = "linux")]
            Output::Devices(_) => {}
            Output::Engine(engine) => {
                engine.ack(seq, dispatched_us);
            }
        }
    }
}

fn run(mut output: Output, mut translator: Translator, inbox: mpsc::Receiver<Command>) {
    loop {
        let command = match translator.deadline() {
            Some(deadline) => {
                match inbox.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                    Ok(command) => Some(command),
                    Err(mpsc::RecvTimeoutError::Timeout) => None,
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
            None => match inbox.recv() {
                Ok(command) => Some(command),
                Err(_) => break,
            },
        };
        let now = Instant::now();
        let mut traced = None;
        let ops = match command {
            None => translator.idle(now),
            Some(Command::Area(area)) => {
                translator.set_area(area);
                Vec::new()
            }
            Some(Command::Event(viewer, event, stamp)) => {
                traced = stamp;
                translator.event(&viewer, &event, now)
            }
            Some(Command::Release(viewer)) => translator.release_viewer(&viewer, now),
            Some(Command::Ack(seq, at)) => {
                output.ack(seq, at);
                Vec::new()
            }
            Some(Command::Sync(done)) => {
                let _ = done.send(());
                Vec::new()
            }
        };
        output.apply(&ops, traced);
        if let Some(stamp) = traced {
            trace(stamp, "injected");
        }
    }
    let ops = translator.release(Instant::now());
    output.apply(&ops, None);
}

/// Event time as real input devices stamp it: CLOCK_MONOTONIC milliseconds, wrapping. The
/// engine turns it into the page's event times and its scroll velocity, so it has to be
/// on the clock the compositor and the engine read, not counted from this thread's start.
#[cfg(target_os = "linux")]
fn event_time() -> u32 {
    (monotonic_micros() / 1000) as u32
}

/// Microseconds of the clock every browser stamp is on: CLOCK_MONOTONIC on Linux and
/// macOS, QueryPerformanceCounter on Windows. The engine, the runtime and the latency
/// checks all read it, so their times line up.
#[cfg(unix)]
pub fn monotonic_micros() -> u64 {
    let now = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
    now.tv_sec as u64 * 1_000_000 + now.tv_nsec as u64 / 1000
}

/// Microseconds of the clock every browser stamp is on: CLOCK_MONOTONIC on Linux and
/// macOS, QueryPerformanceCounter on Windows. The engine, the runtime and the latency
/// checks all read it, so their times line up.
#[cfg(windows)]
pub fn monotonic_micros() -> u64 {
    #[link(name = "kernel32")]
    extern "system" {
        fn QueryPerformanceCounter(count: *mut i64) -> i32;
        fn QueryPerformanceFrequency(frequency: *mut i64) -> i32;
    }
    static FREQUENCY: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    let frequency = *FREQUENCY.get_or_init(|| {
        let mut frequency = 0i64;
        // SAFETY: the call writes one i64 through a valid pointer; it never fails on
        // Windows XP and later.
        unsafe { QueryPerformanceFrequency(&mut frequency) };
        frequency.max(1) as u64
    });
    let mut count = 0i64;
    // SAFETY: as above.
    unsafe { QueryPerformanceCounter(&mut count) };
    (u128::from(count.max(0) as u64) * 1_000_000 / u128::from(frequency)) as u64
}

/// Notes when the traced event sent at `stamp` passed `stage`: one JSON line with the
/// time in microseconds of [`monotonic_micros`], appended to the file
/// `KANTO_BROWSER_INPUT_TRACE` names. Only latency checks set it and trace their input;
/// nothing is written otherwise.
pub fn trace(stamp: u64, stage: &str) {
    append(|at| {
        Some(format!(
            "{{\"trace\":{stamp},\"stage\":\"{stage}\",\"at\":{at}}}\n"
        ))
    });
}

/// [`trace`] with a time some other part measured, on the same clock.
fn trace_at(stamp: u64, stage: &str, at: u64) {
    append(|_| {
        Some(format!(
            "{{\"trace\":{stamp},\"stage\":\"{stage}\",\"at\":{at}}}\n"
        ))
    });
}

/// Notes a wheel event as the daemon received it, whichever viewer sent it, in the file
/// [`trace`] writes: `{"received": event, "at": microseconds}`. Checks compare what the
/// web viewer and the desktop app send for the same wheel and touchpad with it.
pub fn trace_wheel(event: &BrowserInputEvent) {
    if matches!(event, BrowserInputEvent::Wheel { .. }) {
        append(|at| {
            let event = serde_json::to_string(event).ok()?;
            Some(format!("{{\"received\":{event},\"at\":{at}}}\n"))
        });
    }
}

/// Appends the line `line` makes from the time now to the trace file, when there is one.
fn append(line: impl FnOnce(u64) -> Option<String>) {
    use std::io::Write as _;
    use std::sync::{Mutex, OnceLock};
    static FILE: OnceLock<Option<Mutex<std::fs::File>>> = OnceLock::new();
    let file = FILE.get_or_init(|| {
        let path = std::env::var_os("KANTO_BROWSER_INPUT_TRACE")?;
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .ok()
            .map(Mutex::new)
    });
    let Some(file) = file else {
        return;
    };
    let Some(line) = line(monotonic_micros()) else {
        return;
    };
    if let Ok(mut file) = file.lock() {
        let _ = file.write_all(line.as_bytes());
    }
}

/// The compositor's input devices, connected when the browser starts and again after
/// the connection is lost.
#[cfg(target_os = "linux")]
struct Devices {
    display_dir: PathBuf,
    seat: Option<wayland::Seat>,
    retry: Option<Instant>,
    /// Losing the devices and getting them back are each a warning once per session;
    /// later times only show in the debug log.
    lost_said: bool,
    back_said: bool,
}

#[cfg(target_os = "linux")]
impl Devices {
    /// Makes the devices now. The browser only takes pointer and keyboard events once it
    /// has seen the seat gain them, so events sent right after the devices appear are lost;
    /// made before the first event, they are there in time.
    fn connect(display_dir: PathBuf) -> std::io::Result<Self> {
        let seat = wayland::Seat::connect(&display_dir)?;
        Ok(Self {
            display_dir,
            seat: Some(seat),
            retry: None,
            lost_said: false,
            back_said: false,
        })
    }

    /// Connects again after a loss, at most once per [`RECONNECT_WAIT`].
    fn reconnect(&mut self) -> bool {
        if self.seat.is_some() {
            return true;
        }
        if self.retry.is_some_and(|retry| Instant::now() < retry) {
            return false;
        }
        match wayland::Seat::connect(&self.display_dir) {
            Ok(seat) => {
                self.seat = Some(seat);
                if self.back_said {
                    tracing::debug!("browser input devices are back");
                } else {
                    self.back_said = true;
                    tracing::warn!("browser input devices are back");
                }
                true
            }
            Err(error) => {
                tracing::debug!("browser input devices are still not available: {error:#}");
                self.retry = Some(Instant::now() + RECONNECT_WAIT);
                false
            }
        }
    }

    fn apply(&mut self, ops: &[Op], time: u32) {
        if ops.is_empty() || !self.reconnect() {
            return;
        }
        if let Some(seat) = &mut self.seat {
            if let Err(error) = seat.apply(ops, time) {
                if self.lost_said {
                    tracing::debug!("browser input devices were lost: {error:#}");
                } else {
                    self.lost_said = true;
                    tracing::warn!("browser input devices were lost: {error:#}");
                }
                self.seat = None;
                self.retry = Some(Instant::now() + RECONNECT_WAIT);
            }
        }
    }
}
