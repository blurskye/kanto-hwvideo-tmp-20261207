//! The browser display's virtual pointer and keyboard, over the compositor's Wayland
//! socket. Requests are written and flushed; nothing waits for the compositor.
//!
//! The display's size is set here too, through the compositor's output management
//! (`zwlr_output_manager_v1`, what wlr-randr uses), on a short connection of its own
//! that waits for the compositor's answer.

use crate::keymap::{self, TextKeys};
use crate::translate::Op;
use std::io::{Error, ErrorKind, Result, Write as _};
use std::os::fd::AsFd as _;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Instant;
use wayland_client::backend::WaylandError;
use wayland_client::globals::{registry_queue_init, BindError, GlobalListContents};
use wayland_client::protocol::{wl_callback, wl_pointer, wl_registry, wl_seat};
use wayland_client::{
    delegate_noop, event_created_child, Connection, Dispatch, EventQueue, Proxy as _, QueueHandle,
};
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::{
    zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1,
    zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1,
};
use wayland_protocols_wlr::output_management::v1::client::{
    zwlr_output_configuration_head_v1::ZwlrOutputConfigurationHeadV1,
    zwlr_output_configuration_v1::{self, ZwlrOutputConfigurationV1},
    zwlr_output_head_v1::{self, ZwlrOutputHeadV1},
    zwlr_output_manager_v1::{self, ZwlrOutputManagerV1},
    zwlr_output_mode_v1::ZwlrOutputModeV1,
};
use wayland_protocols_wlr::virtual_pointer::v1::client::{
    zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1,
    zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1,
};

/// `wl_keyboard.keymap_format.xkb_v1`.
const XKB_V1: u32 = 1;
/// A wheel notch's scroll distance, as libinput reports one click. Firefox scrolls by the
/// notch count; the distance only matters to other clients.
const NOTCH_DISTANCE: f64 = 15.0;
/// Touchpad axis units per page pixel. GTK divides a finger scroll's axis value by 10 and
/// Firefox multiplies it by its apz.gtk.pangesture.pixel_delta_mode_multiplier (40), so one
/// unit scrolls 4 pixels; the display is always at scale 1.
const PAN_UNITS_PER_PIXEL: f64 = 0.25;

struct Globals;

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Globals {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

delegate_noop!(Globals: ignore wl_seat::WlSeat);
delegate_noop!(Globals: ZwlrVirtualPointerManagerV1);
delegate_noop!(Globals: ZwlrVirtualPointerV1);
delegate_noop!(Globals: ZwpVirtualKeyboardManagerV1);
delegate_noop!(Globals: ZwpVirtualKeyboardV1);

/// The display lacks something live input needs, so the browser cannot take input there.
fn missing(what: &'static str) -> impl Fn(BindError) -> Error {
    move |error| {
        Error::new(
            ErrorKind::NotFound,
            format!("the browser display has no {what} ({error})"),
        )
    }
}

pub(crate) struct Seat {
    connection: Connection,
    queue: EventQueue<Globals>,
    pointer: ZwlrVirtualPointerV1,
    keyboard: ZwpVirtualKeyboardV1,
    /// The memory file of the keyboard's keymap, kept open until the next one so it is
    /// there when the request is flushed.
    _keymap: Option<std::fs::File>,
    /// The characters the keyboard's keymap has text keys for.
    text_keys: TextKeys,
}

impl Seat {
    pub(crate) fn connect(display_dir: &Path) -> Result<Self> {
        let socket = UnixStream::connect(socket(display_dir)?)?;
        let connection = Connection::from_socket(socket).map_err(Error::other)?;
        let (globals, queue) = registry_queue_init::<Globals>(&connection).map_err(Error::other)?;
        let handle = queue.handle();
        let seat: wl_seat::WlSeat = globals.bind(&handle, 1..=1, ()).map_err(missing("seat"))?;
        let pointers: ZwlrVirtualPointerManagerV1 = globals
            .bind(&handle, 1..=2, ())
            .map_err(missing("virtual pointer"))?;
        let keyboards: ZwpVirtualKeyboardManagerV1 = globals
            .bind(&handle, 1..=1, ())
            .map_err(missing("virtual keyboard"))?;
        let pointer = pointers.create_virtual_pointer(Some(&seat), &handle, ());
        let keyboard = keyboards.create_virtual_keyboard(&seat, &handle, ());
        let mut seat = Self {
            connection,
            queue,
            pointer,
            keyboard,
            _keymap: None,
            text_keys: TextKeys::default(),
        };
        seat.upload(keymap::US)?;
        seat.flush()?;
        Ok(seat)
    }

    /// Gives the keyboard `keymap`, in an anonymous memory file the compositor maps.
    fn upload(&mut self, keymap: &str) -> Result<()> {
        let mut file = std::fs::File::from(rustix::fs::memfd_create(
            "kanto-keymap",
            rustix::fs::MemfdFlags::CLOEXEC,
        )?);
        file.write_all(keymap.as_bytes())?;
        file.write_all(&[0])?;
        let size = u32::try_from(keymap.len() + 1).map_err(Error::other)?;
        self.keyboard.keymap(XKB_V1, file.as_fd(), size);
        self._keymap = Some(file);
        Ok(())
    }

    pub(crate) fn apply(&mut self, ops: &[Op], time: u32) -> Result<()> {
        use wl_pointer::{Axis, AxisSource, ButtonState};
        for op in ops {
            match *op {
                Op::Motion {
                    x,
                    y,
                    width,
                    height,
                } => self.pointer.motion_absolute(time, x, y, width, height),
                Op::Button { code, down } => self.pointer.button(
                    time,
                    code,
                    if down {
                        ButtonState::Pressed
                    } else {
                        ButtonState::Released
                    },
                ),
                Op::Notches { x, y } => {
                    self.pointer.axis_source(AxisSource::Wheel);
                    for (axis, count) in [(Axis::VerticalScroll, y), (Axis::HorizontalScroll, x)] {
                        if count != 0 {
                            let distance = NOTCH_DISTANCE * f64::from(count);
                            self.pointer.axis_discrete(time, axis, distance, count);
                        }
                    }
                }
                Op::Pan { x, y } => {
                    self.pointer.axis_source(AxisSource::Finger);
                    for (axis, distance) in [(Axis::VerticalScroll, y), (Axis::HorizontalScroll, x)]
                    {
                        if distance != 0.0 {
                            self.pointer
                                .axis(time, axis, distance * PAN_UNITS_PER_PIXEL);
                        }
                    }
                }
                Op::PanStop => {
                    self.pointer.axis_source(AxisSource::Finger);
                    self.pointer.axis_stop(time, Axis::VerticalScroll);
                    self.pointer.axis_stop(time, Axis::HorizontalScroll);
                }
                Op::Frame => self.pointer.frame(),
                Op::Key { code, down } => self.keyboard.key(time, code, u32::from(down)),
                Op::Modifiers { depressed, locked } => {
                    self.keyboard.modifiers(depressed, 0, locked, 0)
                }
                // Text keys type with no modifier, so Ctrl, Alt or Caps Lock held with the
                // text never change it; the held ones come back after it.
                Op::Text {
                    ref text,
                    depressed,
                    locked,
                } => {
                    if let Some(keymap) = self.text_keys.add(text) {
                        self.upload(&keymap)?;
                    }
                    self.keyboard.modifiers(0, 0, 0, 0);
                    for character in text.chars() {
                        if let Some(code) = self.text_keys.code(character) {
                            self.keyboard.key(time, code, 1);
                            self.keyboard.key(time, code, 0);
                        }
                    }
                    self.keyboard.modifiers(depressed, 0, locked, 0);
                }
                // Keys and leaving for an engine that takes input itself; the display's
                // devices press keys by their Linux codes above.
                Op::DomKey { .. } | Op::Leave => {}
            }
        }
        self.flush()
    }

    /// Sends what is written and reads whatever the compositor said, without waiting.
    fn flush(&mut self) -> Result<()> {
        self.connection.flush().map_err(Error::other)?;
        if let Some(read) = self.queue.prepare_read() {
            match read.read() {
                Ok(_) => {}
                Err(WaylandError::Io(error)) if error.kind() == ErrorKind::WouldBlock => {}
                Err(error) => return Err(Error::other(error)),
            }
        }
        self.queue
            .dispatch_pending(&mut Globals)
            .map_err(Error::other)?;
        Ok(())
    }
}

/// The newest output management version this client speaks.
const OUTPUT_MANAGER_VERSION: u32 = 4;

/// A display mode: the output's size in pixels, its whole-number scale and how many
/// times a second it is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DisplayMode {
    pub width: u32,
    pub height: u32,
    pub scale: u32,
    pub refresh_hz: u32,
}

/// What the compositor has said on the resize connection.
#[derive(Default)]
struct Outputs {
    /// The output manager global's name and version.
    manager: Option<(u32, u32)>,
    /// Every global has been listed.
    listed: bool,
    heads: Vec<Head>,
    /// The serial of the last complete description of the heads.
    serial: Option<u32>,
    answer: Option<Answer>,
}

struct Head {
    proxy: ZwlrOutputHeadV1,
    state: HeadState,
}

/// What a configuration needs to know about one head.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct HeadState {
    name: String,
    enabled: bool,
    /// The head went away; it is left out of a configuration.
    gone: bool,
}

/// What a configuration does with one head. Every head must be named in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Change {
    SetMode,
    Keep,
    Disable,
    Skip,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Answer {
    Succeeded,
    Failed,
    Cancelled,
}

impl Dispatch<wl_registry::WlRegistry, ()> for Outputs {
    fn event(
        state: &mut Self,
        _: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        {
            if interface == ZwlrOutputManagerV1::interface().name {
                state.manager = Some((name, version));
            }
        }
    }
}

impl Dispatch<wl_callback::WlCallback, ()> for Outputs {
    fn event(
        state: &mut Self,
        _: &wl_callback::WlCallback,
        event: wl_callback::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_callback::Event::Done { .. } = event {
            state.listed = true;
        }
    }
}

impl Dispatch<ZwlrOutputManagerV1, ()> for Outputs {
    fn event(
        state: &mut Self,
        _: &ZwlrOutputManagerV1,
        event: zwlr_output_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_output_manager_v1::Event::Head { head } => state.heads.push(Head {
                proxy: head,
                state: HeadState::default(),
            }),
            zwlr_output_manager_v1::Event::Done { serial } => state.serial = Some(serial),
            _ => {}
        }
    }

    event_created_child!(Outputs, ZwlrOutputManagerV1, [
        zwlr_output_manager_v1::EVT_HEAD_OPCODE => (ZwlrOutputHeadV1, ()),
    ]);
}

impl Dispatch<ZwlrOutputHeadV1, ()> for Outputs {
    fn event(
        state: &mut Self,
        proxy: &ZwlrOutputHeadV1,
        event: zwlr_output_head_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(head) = state.heads.iter_mut().find(|head| &head.proxy == proxy) else {
            return;
        };
        match event {
            zwlr_output_head_v1::Event::Name { name } => head.state.name = name,
            zwlr_output_head_v1::Event::Enabled { enabled } => head.state.enabled = enabled != 0,
            zwlr_output_head_v1::Event::Finished => head.state.gone = true,
            _ => {}
        }
    }

    event_created_child!(Outputs, ZwlrOutputHeadV1, [
        zwlr_output_head_v1::EVT_MODE_OPCODE => (ZwlrOutputModeV1, ()),
    ]);
}

impl Dispatch<ZwlrOutputConfigurationV1, ()> for Outputs {
    fn event(
        state: &mut Self,
        _: &ZwlrOutputConfigurationV1,
        event: zwlr_output_configuration_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        state.answer = match event {
            zwlr_output_configuration_v1::Event::Succeeded => Some(Answer::Succeeded),
            zwlr_output_configuration_v1::Event::Failed => Some(Answer::Failed),
            zwlr_output_configuration_v1::Event::Cancelled => Some(Answer::Cancelled),
            _ => state.answer,
        };
    }
}

delegate_noop!(Outputs: ignore ZwlrOutputModeV1);
delegate_noop!(Outputs: ZwlrOutputConfigurationHeadV1);

/// Sets `output` to `mode` and keeps every other head as it is, then waits
/// until `deadline` for the compositor to apply it. Nothing here blocks past the
/// deadline: every wait polls the socket with what is left of it.
pub(crate) fn resize(
    display_dir: &Path,
    output: &str,
    mode: DisplayMode,
    deadline: Instant,
) -> Result<()> {
    let width = i32::try_from(mode.width).map_err(Error::other)?;
    let height = i32::try_from(mode.height).map_err(Error::other)?;
    // The protocol counts refresh in millihertz.
    let refresh = mode
        .refresh_hz
        .checked_mul(1000)
        .and_then(|millihertz| i32::try_from(millihertz).ok())
        .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "refresh rate out of range"))?;
    let socket = UnixStream::connect(socket(display_dir)?)?;
    let connection = Connection::from_socket(socket).map_err(Error::other)?;
    let mut queue = connection.new_event_queue::<Outputs>();
    let handle = queue.handle();
    let display = connection.display();
    let registry = display.get_registry(&handle, ());
    display.sync(&handle, ());
    let mut outputs = Outputs::default();
    let (name, version) = wait(&connection, &mut queue, &mut outputs, deadline, |outputs| {
        outputs.listed.then_some(outputs.manager)
    })?
    .ok_or_else(|| {
        Error::new(
            ErrorKind::NotFound,
            "the browser display has no output management",
        )
    })?;
    let manager: ZwlrOutputManagerV1 =
        registry.bind(name, version.min(OUTPUT_MANAGER_VERSION), &handle, ());
    let serial = wait(&connection, &mut queue, &mut outputs, deadline, |outputs| {
        outputs.serial
    })?;
    let states: Vec<HeadState> = outputs
        .heads
        .iter()
        .map(|head| head.state.clone())
        .collect();
    let changes = changes(&states, output)?;
    let configuration = manager.create_configuration(serial, &handle, ());
    for (head, change) in outputs.heads.iter().zip(changes) {
        match change {
            Change::SetMode => {
                let config = configuration.enable_head(&head.proxy, &handle, ());
                config.set_custom_mode(width, height, refresh);
                config.set_scale(f64::from(mode.scale));
            }
            // A configured head starts from its current state.
            Change::Keep => {
                configuration.enable_head(&head.proxy, &handle, ());
            }
            Change::Disable => configuration.disable_head(&head.proxy),
            Change::Skip => {}
        }
    }
    configuration.apply();
    let answer = wait(&connection, &mut queue, &mut outputs, deadline, |outputs| {
        outputs.answer
    });
    configuration.destroy();
    let _ = connection.flush();
    match answer? {
        Answer::Succeeded => Ok(()),
        Answer::Failed => Err(Error::other(format!(
            "the browser display refused {}x{} at scale {} and {} Hz",
            mode.width, mode.height, mode.scale, mode.refresh_hz
        ))),
        Answer::Cancelled => Err(Error::new(
            ErrorKind::Interrupted,
            "the browser display changed while it was being resized",
        )),
    }
}

/// What the configuration does with each head, in order: `output` gets the new mode,
/// other enabled heads stay as they are, disabled ones stay off, and heads that went
/// away are left out.
fn changes(heads: &[HeadState], output: &str) -> Result<Vec<Change>> {
    if !heads.iter().any(|head| !head.gone && head.name == output) {
        return Err(Error::new(
            ErrorKind::NotFound,
            format!("the browser display has no output {output}"),
        ));
    }
    Ok(heads
        .iter()
        .map(|head| match head {
            HeadState { gone: true, .. } => Change::Skip,
            HeadState { name, .. } if name == output => Change::SetMode,
            HeadState { enabled: true, .. } => Change::Keep,
            HeadState { .. } => Change::Disable,
        })
        .collect())
}

/// Reads what the compositor says until `ready` gives an answer or the deadline
/// passes.
fn wait<T>(
    connection: &Connection,
    queue: &mut EventQueue<Outputs>,
    outputs: &mut Outputs,
    deadline: Instant,
    ready: impl Fn(&Outputs) -> Option<T>,
) -> Result<T> {
    use rustix::event::{PollFd, PollFlags, Timespec};
    loop {
        queue.dispatch_pending(outputs).map_err(Error::other)?;
        if let Some(value) = ready(outputs) {
            return Ok(value);
        }
        connection.flush().map_err(Error::other)?;
        // Events already queued are dispatched first.
        let Some(read) = queue.prepare_read() else {
            continue;
        };
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(Error::new(
                ErrorKind::TimedOut,
                "the browser display did not answer in time",
            ));
        }
        let timeout = Timespec {
            tv_sec: left.as_secs().try_into().unwrap_or(i64::MAX),
            tv_nsec: left.subsec_nanos() as _,
        };
        let woke = {
            let mut fds = [PollFd::from_borrowed_fd(
                read.connection_fd(),
                PollFlags::IN | PollFlags::ERR,
            )];
            match rustix::event::poll(&mut fds, Some(&timeout)) {
                Ok(count) => count > 0,
                Err(rustix::io::Errno::INTR) => false,
                Err(error) => return Err(error.into()),
            }
        };
        if !woke {
            continue;
        }
        match read.read() {
            Ok(_) => {}
            Err(WaylandError::Io(error)) if error.kind() == ErrorKind::WouldBlock => {}
            Err(error) => return Err(Error::other(error)),
        }
    }
}

/// The compositor's `wayland-N` socket in the display directory.
fn socket(display_dir: &Path) -> Result<PathBuf> {
    std::fs::read_dir(display_dir)?
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .find(|name| {
            name.strip_prefix("wayland-")
                .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
        })
        .map(|name| display_dir.join(name))
        .ok_or_else(|| {
            Error::new(
                ErrorKind::NotFound,
                "The browser display has no Wayland socket.",
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_keymap_is_a_complete_us_keymap() {
        assert!(keymap::US.starts_with("xkb_keymap {"));
        for part in [
            "xkb_keycodes",
            "xkb_types",
            "xkb_compatibility",
            "xkb_symbols",
        ] {
            assert!(keymap::US.contains(part), "{part}");
        }
        assert!(keymap::US.contains("modifier_map Mod1 { <LALT>, <RALT>"));
    }

    #[test]
    fn only_the_compositor_socket_is_found() {
        let dir = std::env::temp_dir().join(format!("kanto-input-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["wayland-proxy-12", "wayland-0.lock", "native"] {
            std::fs::write(dir.join(name), b"").unwrap();
        }
        assert!(socket(&dir).is_err());
        std::fs::write(dir.join("wayland-0"), b"").unwrap();
        assert_eq!(socket(&dir).unwrap(), dir.join("wayland-0"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn head(name: &str, enabled: bool, gone: bool) -> HeadState {
        HeadState {
            name: name.into(),
            enabled,
            gone,
        }
    }

    #[test]
    fn a_resize_names_every_head_and_changes_only_the_asked_one() {
        let heads = [
            head("HEADLESS-2", false, true),
            head("HEADLESS-1", true, false),
            head("HEADLESS-3", true, false),
            head("HEADLESS-4", false, false),
        ];
        assert_eq!(
            changes(&heads, "HEADLESS-1").unwrap(),
            [Change::Skip, Change::SetMode, Change::Keep, Change::Disable]
        );
        // A head that is off is turned on with its new mode.
        assert_eq!(
            changes(&heads, "HEADLESS-4").unwrap(),
            [Change::Skip, Change::Keep, Change::Keep, Change::SetMode]
        );
    }

    #[test]
    fn a_missing_or_gone_output_is_not_resized() {
        let heads = [
            head("HEADLESS-1", true, true),
            head("HEADLESS-2", true, false),
        ];
        for name in ["HEADLESS-1", "HEADLESS-9"] {
            let error = changes(&heads, name).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::NotFound, "{name}");
        }
        assert!(changes(&[], "HEADLESS-1").is_err());
    }
}
