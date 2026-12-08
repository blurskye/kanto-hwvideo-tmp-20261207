//! Translation from desktop input to browser commands and live input events.
use dioxus::{
    html::{geometry::WheelDelta, input_data::MouseButton, Code},
    prelude::{Key, Modifiers},
};
use kanto_contracts::browser::{BrowserCommand, BrowserInputEvent, MAX_SCROLL};
use kanto_live::input::{self as live_input, Fit};

pub(super) fn viewport_size(width: f64, height: f64) -> Option<(u32, u32)> {
    use kanto_contracts::browser::{
        MAX_VIEWPORT_HEIGHT, MAX_VIEWPORT_WIDTH, MIN_VIEWPORT_HEIGHT, MIN_VIEWPORT_WIDTH,
    };
    if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
        return None;
    }
    Some((
        width
            .round()
            .clamp(f64::from(MIN_VIEWPORT_WIDTH), f64::from(MAX_VIEWPORT_WIDTH)) as u32,
        height.round().clamp(
            f64::from(MIN_VIEWPORT_HEIGHT),
            f64::from(MAX_VIEWPORT_HEIGHT),
        ) as u32,
    ))
}

pub(super) fn navigates(command: &BrowserCommand) -> bool {
    matches!(
        command,
        BrowserCommand::Navigate { .. } | BrowserCommand::NewTab { url: Some(_) }
    ) || matches!(command, BrowserCommand::Press { key } if matches!(key.as_str(), "F5" | "Alt+ArrowLeft" | "Alt+ArrowRight"))
}

/// Ordinary text uses Type (including Unicode); shortcuts use the browser's Press API.
/// Tab stays local so keyboard users can leave the viewer without a focus trap.
pub(super) fn key_command(key: Key, modifiers: Modifiers) -> Option<BrowserCommand> {
    if key == Key::Tab {
        return None;
    }
    let shortcut = modifiers.intersects(Modifiers::CONTROL | Modifiers::META | Modifiers::ALT);
    if let Key::Character(text) = &key {
        if !shortcut {
            return Some(BrowserCommand::Type { text: text.clone() });
        }
    }
    let name = match &key {
        Key::Character(text)
            if text.len() == 1 && text.chars().all(|c| c.is_ascii_alphanumeric()) =>
        {
            text.clone()
        }
        Key::Enter
        | Key::Backspace
        | Key::Delete
        | Key::Escape
        | Key::ArrowLeft
        | Key::ArrowRight
        | Key::ArrowUp
        | Key::ArrowDown
        | Key::Home
        | Key::End
        | Key::PageUp
        | Key::PageDown
        | Key::F1
        | Key::F2
        | Key::F3
        | Key::F4
        | Key::F5
        | Key::F6
        | Key::F7
        | Key::F8
        | Key::F9
        | Key::F10
        | Key::F11
        | Key::F12 => key.to_string(),
        _ => return None,
    };
    let mut parts = Vec::new();
    for (modifier, name) in [
        (Modifiers::CONTROL, "Control"),
        (Modifiers::META, "Meta"),
        (Modifiers::ALT, "Alt"),
        (Modifiers::SHIFT, "Shift"),
    ] {
        if modifiers.contains(modifier) {
            parts.push(name.to_owned());
        }
    }
    parts.push(name);
    Some(BrowserCommand::Press {
        key: parts.join("+"),
    })
}

/// Pixels per wheel line and per page when the platform reports scroll in those units.
const PIXELS_PER_LINE: f64 = 16.0;
const PIXELS_PER_PAGE: f64 = 800.0;

/// Wheel movement in viewport pixels. Line and page units are converted here so a
/// mouse that reports lines still scrolls at a useful speed.
pub(super) fn wheel_command(delta: WheelDelta) -> BrowserCommand {
    let (x, y) = wheel_pixels(delta);
    BrowserCommand::Wheel {
        dx: scroll_amount(x),
        dy: scroll_amount(y),
    }
}

/// Wheel movement in pixels, bounded.
fn wheel_pixels(delta: WheelDelta) -> (f64, f64) {
    let (x, y, scale) = match delta {
        WheelDelta::Pixels(v) => (v.x, v.y, 1.0),
        WheelDelta::Lines(v) => (v.x, v.y, PIXELS_PER_LINE),
        WheelDelta::Pages(v) => (v.x, v.y, PIXELS_PER_PAGE),
    };
    let limit = MAX_SCROLL as f64;
    let bounded = |value: f64| {
        if value.is_finite() {
            (value * scale).clamp(-limit, limit)
        } else {
            0.0
        }
    };
    (bounded(x), bounded(y))
}

/// The live wheel event for a DOM wheel at `at`, a point on the picture; see
/// [`live_input::wheel`].
pub(super) fn live_wheel(at: (f64, f64), delta: WheelDelta) -> BrowserInputEvent {
    let delta = match delta {
        WheelDelta::Pixels(v) => live_input::WheelDelta::Pixels { x: v.x, y: v.y },
        WheelDelta::Lines(v) => live_input::WheelDelta::Lines { x: v.x, y: v.y },
        WheelDelta::Pages(v) => live_input::WheelDelta::Pages { x: v.x, y: v.y },
    };
    live_input::wheel(at, delta)
}

/// The DOM button number of a pointer button.
pub(super) fn pointer_button(button: Option<MouseButton>) -> Option<u8> {
    match button? {
        MouseButton::Primary => Some(0),
        MouseButton::Auxiliary => Some(1),
        MouseButton::Secondary => Some(2),
        MouseButton::Fourth => Some(3),
        MouseButton::Fifth => Some(4),
        MouseButton::Unknown => None,
    }
}

/// The live input event a key down sends: the physical key, or the text of a character the
/// display's US keyboard does not type from that key (see [`live_input::typed_key`]). None
/// leaves the key to the page's text input: input methods, dead keys and paste type there.
/// `mac`: Option chooses characters, as on macOS.
pub(super) fn live_key(
    key: &Key,
    code: &Code,
    modifiers: Modifiers,
    mac: bool,
) -> Option<BrowserInputEvent> {
    let control = modifiers.contains(Modifiers::CONTROL);
    let alt = modifiers.contains(Modifiers::ALT);
    let meta = modifiers.contains(Modifiers::META);
    // Windows reports AltGr as Ctrl and Alt.
    let altgr = if mac {
        alt && !control && !meta
    } else {
        control && alt && !meta
    };
    let held = live_input::Held {
        shift: modifiers.contains(Modifiers::SHIFT),
        control,
        alt,
        meta,
        altgr: altgr || modifiers.contains(Modifiers::ALT_GRAPH),
    };
    live_input::typed_key(&code.to_string(), &key.to_string(), true, held)
}

fn scroll_amount(pixels: f64) -> i64 {
    let limit = MAX_SCROLL as f64;
    pixels.round().clamp(-limit, limit) as i64
}

/// Maps a point inside the picture surface to viewport pixels of the still frame, which
/// is letterboxed (`contain`). Points in the letterbox return None.
pub(super) fn frame_point(
    point: (f64, f64),
    surface: (f64, f64),
    frame: (f64, f64),
) -> Option<(f64, f64)> {
    let surface = (0.0, 0.0, surface.0, surface.1);
    live_input::picture_point(point, surface, frame, Fit::Contain, false)
        .map(|(x, y)| (x * frame.0, y * frame.1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_keyboard_preserves_text_shortcuts_and_local_tab_navigation() {
        assert_eq!(
            key_command(Key::Character("研究🙂".into()), Modifiers::empty()),
            Some(BrowserCommand::Type {
                text: "研究🙂".into()
            })
        );
        assert_eq!(
            key_command(Key::Character("A".into()), Modifiers::SHIFT),
            Some(BrowserCommand::Type { text: "A".into() })
        );
        assert_eq!(
            key_command(Key::Character("a".into()), Modifiers::CONTROL),
            Some(BrowserCommand::Press {
                key: "Control+a".into()
            })
        );
        assert_eq!(
            key_command(Key::ArrowLeft, Modifiers::ALT),
            Some(BrowserCommand::Press {
                key: "Alt+ArrowLeft".into()
            })
        );
        assert_eq!(key_command(Key::Tab, Modifiers::empty()), None);
        assert_eq!(key_command(Key::Shift, Modifiers::SHIFT), None);
        for key in [
            Key::Enter,
            Key::Backspace,
            Key::Delete,
            Key::Escape,
            Key::F5,
        ] {
            assert!(key_command(key, Modifiers::empty())
                .unwrap()
                .validate()
                .is_ok());
        }
    }

    #[test]
    fn wheel_units_convert_to_pixels_and_stay_bounded() {
        let lines = WheelDelta::Lines(dioxus::html::geometry::LinesVector::new(0.0, 2.0, 0.0));
        assert_eq!(
            wheel_command(lines),
            BrowserCommand::Wheel { dx: 0, dy: 32 }
        );
        let pixels = WheelDelta::Pixels(dioxus::html::geometry::PixelsVector3D::new(
            0.0, -5000.0, 0.0,
        ));
        assert_eq!(
            wheel_command(pixels),
            BrowserCommand::Wheel { dx: 0, dy: -5000 }
        );
        let flood = WheelDelta::Pixels(dioxus::html::geometry::PixelsVector3D::new(0.0, 1e9, 0.0));
        assert_eq!(
            wheel_command(flood),
            BrowserCommand::Wheel {
                dx: 0,
                dy: MAX_SCROLL
            }
        );
    }

    /// Dioxus's wheel and key types reach the shared live input rules as the DOM gives
    /// them; the rules themselves are pinned in kanto-live.
    #[test]
    fn dom_wheels_and_keys_go_through_the_shared_live_rules() {
        let lines = WheelDelta::Lines(dioxus::html::geometry::LinesVector::new(0.0, 3.0, 0.0));
        assert_eq!(
            live_wheel((0.5, 0.25), lines),
            BrowserInputEvent::Wheel {
                x: 0.5,
                y: 0.25,
                dx: 0.0,
                dy: 57.0,
                notch: true
            }
        );
        let pages = WheelDelta::Pages(dioxus::html::geometry::PagesVector::new(0.0, 1.0, 0.0));
        assert_eq!(
            live_wheel((0.0, 0.0), pages),
            BrowserInputEvent::Wheel {
                x: 0.0,
                y: 0.0,
                dx: 0.0,
                dy: 800.0,
                notch: true
            }
        );
        let pressed = |code: &str, key: &str| {
            Some(BrowserInputEvent::Key {
                code: code.into(),
                key: key.into(),
                down: true,
            })
        };
        assert_eq!(
            live_key(
                &Key::Character("a".into()),
                &Code::KeyA,
                Modifiers::empty(),
                false
            ),
            pressed("KeyA", "a")
        );
        assert_eq!(
            live_key(&Key::Control, &Code::ControlLeft, Modifiers::CONTROL, false),
            pressed("ControlLeft", "Control")
        );
        assert_eq!(
            live_key(
                &Key::Character("V".into()),
                &Code::KeyV,
                Modifiers::META,
                true
            ),
            None
        );
        assert_eq!(
            live_key(&Key::Process, &Code::KeyA, Modifiers::empty(), false),
            None
        );
        assert_eq!(pointer_button(Some(MouseButton::Secondary)), Some(2));
        assert_eq!(pointer_button(None), None);
    }

    #[test]
    fn live_keys_another_layout_types_go_as_text() {
        let text = |text: &str| Some(BrowserInputEvent::Text { text: text.into() });
        let character = |text: &str| Key::Character(text.into());
        let plain = Modifiers::empty();
        // French é on the 2 key; Russian ж on the ; key.
        assert_eq!(
            live_key(&character("é"), &Code::Digit2, plain, false),
            text("é")
        );
        assert_eq!(
            live_key(&character("ж"), &Code::Semicolon, plain, false),
            text("ж")
        );
        // AltGr: Windows reports Ctrl and Alt; a browser may say AltGraph.
        let windows_altgr = Modifiers::CONTROL | Modifiers::ALT;
        assert_eq!(
            live_key(&character("€"), &Code::KeyE, windows_altgr, false),
            text("€")
        );
        assert_eq!(
            live_key(&character("€"), &Code::KeyE, Modifiers::ALT_GRAPH, false),
            text("€")
        );
        // Option chooses a character on macOS.
        assert_eq!(
            live_key(&character("œ"), &Code::KeyQ, Modifiers::ALT, true),
            text("œ")
        );
        // Ctrl+C on a Russian keyboard is still Ctrl+C.
        assert_eq!(
            live_key(&character("с"), &Code::KeyC, Modifiers::CONTROL, false),
            Some(BrowserInputEvent::Key {
                code: "KeyC".into(),
                key: "с".into(),
                down: true
            })
        );
        // A dead key composes in the page's text input.
        assert_eq!(live_key(&Key::Dead, &Code::BracketLeft, plain, false), None);
    }

    #[test]
    fn navigation_actions_start_loading_but_typing_and_resize_do_not() {
        assert!(navigates(&BrowserCommand::Navigate {
            url: "https://example.com".into(),
            target: None,
        }));
        for key in ["F5", "Alt+ArrowLeft", "Alt+ArrowRight"] {
            assert!(navigates(&BrowserCommand::Press { key: key.into() }));
        }
        assert!(!navigates(&BrowserCommand::Resize {
            width: 812,
            height: 600,
            device_scale_factor: 1.0
        }));
        assert!(!navigates(&BrowserCommand::Type {
            text: "draft".into()
        }));
    }

    #[test]
    fn resized_frames_keep_pointer_coordinates_and_bound_the_viewport() {
        assert_eq!(viewport_size(812.4, 600.2), Some((812, 600)));
        assert_eq!(viewport_size(100.0, 10_000.0), Some((320, 1600)));
        assert_eq!(viewport_size(f64::NAN, 600.0), None);
        assert_eq!(viewport_size(0.0, 600.0), None);
        // A picture shown at its own size maps 1:1, to within rounding.
        for size in [(1280.0, 800.0), (812.0, 600.0), (390.0, 844.0)] {
            let (x, y) = frame_point((120.0, 200.0), size, size).unwrap();
            assert!((x - 120.0).abs() < 1e-9 && (y - 200.0).abs() < 1e-9);
        }
        assert_eq!(
            frame_point((200.0, 300.0), (400.0, 600.0), (800.0, 1200.0)),
            Some((400.0, 600.0))
        );
    }

    #[test]
    fn pointer_scales_into_the_letterboxed_frame() {
        // A 640x400 surface shows a 1280x800 frame exactly: half scale, no bars.
        assert_eq!(
            frame_point((320.0, 200.0), (640.0, 400.0), (1280.0, 800.0)),
            Some((640.0, 400.0))
        );
        // A wider surface letterboxes on the sides; the bar is not part of the page.
        assert_eq!(
            frame_point((10.0, 100.0), (800.0, 400.0), (1280.0, 800.0)),
            None
        );
        let centre = frame_point((400.0, 200.0), (800.0, 400.0), (1280.0, 800.0));
        assert_eq!(centre, Some((640.0, 400.0)));
        assert_eq!(frame_point((1.0, 1.0), (0.0, 400.0), (1280.0, 800.0)), None);
        assert_eq!(
            frame_point((1.0, 1.0), (f64::NAN, 400.0), (1280.0, 800.0)),
            None
        );
    }
}
