//! The browser display's virtual pointer and keyboard, over the compositor's Wayland
//! socket. Requests are written and flushed; nothing waits for the compositor.

use crate::translate::Op;
use std::io::{Error, ErrorKind, Result, Write as _};
use std::os::fd::AsFd as _;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use wayland_client::globals::{registry_queue_init, BindError, GlobalListContents};
use wayland_client::protocol::{wl_pointer, wl_registry, wl_seat};
use wayland_client::{delegate_noop, Connection, Dispatch, EventQueue, QueueHandle};
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::{
    zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1,
    zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1,
};
use wayland_protocols_wlr::virtual_pointer::v1::client::{
    zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1,
    zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1,
};

/// A standard US keyboard, compiled by `xkbcli compile-keymap --rules evdev --model pc105
/// --layout us`. The browser reads its key symbols from it.
const KEYMAP: &str = include_str!("../keymap/us.xkb");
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
        // The keymap goes in an anonymous memory file the compositor maps.
        let mut file = std::fs::File::from(rustix::fs::memfd_create(
            "kanto-keymap",
            rustix::fs::MemfdFlags::CLOEXEC,
        )?);
        file.write_all(KEYMAP.as_bytes())?;
        file.write_all(&[0])?;
        let size = u32::try_from(KEYMAP.len() + 1).map_err(Error::other)?;
        keyboard.keymap(XKB_V1, file.as_fd(), size);
        let mut seat = Self {
            connection,
            queue,
            pointer,
            keyboard,
        };
        seat.flush()?;
        Ok(seat)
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
                Err(wayland_client::backend::WaylandError::Io(error))
                    if error.kind() == ErrorKind::WouldBlock => {}
                Err(error) => return Err(Error::other(error)),
            }
        }
        self.queue
            .dispatch_pending(&mut Globals)
            .map_err(Error::other)?;
        Ok(())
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
        assert!(KEYMAP.starts_with("xkb_keymap {"));
        for part in [
            "xkb_keycodes",
            "xkb_types",
            "xkb_compatibility",
            "xkb_symbols",
        ] {
            assert!(KEYMAP.contains(part), "{part}");
        }
        assert!(KEYMAP.contains("modifier_map Mod1 { <LALT>, <RALT>"));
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
}
