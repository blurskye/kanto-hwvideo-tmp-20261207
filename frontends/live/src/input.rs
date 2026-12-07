//! What a viewer's pointer, wheel and keys send to the live page. Every viewer maps its
//! input here, so the web, desktop and phone apps send the same events for the same
//! gesture. Positions are fractions of the picture (0 to 1), as the runtime takes them.

use kanto_contracts::browser::{
    BrowserInputEvent, MAX_INPUT_TEXT, MAX_KEY, MAX_SCROLL, WHEEL_LINE_PIXELS,
};

/// Units of a DOM WheelEvent (deltaMode 0, 1 and 2).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WheelDelta {
    Pixels { x: f64, y: f64 },
    Lines { x: f64, y: f64 },
    Pages { x: f64, y: f64 },
}

/// Page pixels per page, when a DOM wheel scrolls by pages.
const PAGE_PIXELS: f64 = 800.0;

/// The wheel event a DOM wheel at `at` sends. Lines and pages come from a mouse wheel
/// the browser animates as its own wheel; pixels are a touchpad pan the page follows
/// exactly.
pub fn wheel(at: (f64, f64), delta: WheelDelta) -> BrowserInputEvent {
    let (x, y, scale, notch) = match delta {
        WheelDelta::Pixels { x, y } => (x, y, 1.0, false),
        WheelDelta::Lines { x, y } => (x, y, WHEEL_LINE_PIXELS, true),
        WheelDelta::Pages { x, y } => (x, y, PAGE_PIXELS, true),
    };
    BrowserInputEvent::Wheel {
        x: at.0,
        y: at.1,
        dx: scroll(x, scale),
        dy: scroll(y, scale),
        notch,
    }
}

/// A finger or touchpad pan of the page by `dx`, `dy` CSS pixels. Positive scrolls the
/// page down and right, like a DOM wheel's positive delta; the page follows it at once.
pub fn pan(at: (f64, f64), dx: f64, dy: f64) -> BrowserInputEvent {
    BrowserInputEvent::Wheel {
        x: at.0,
        y: at.1,
        dx: scroll(dx, 1.0),
        dy: scroll(dy, 1.0),
        notch: false,
    }
}

/// Scroll pixels, bounded. A value that is not a number scrolls nothing.
fn scroll(value: f64, scale: f64) -> f64 {
    let limit = MAX_SCROLL as f64;
    if value.is_finite() {
        (value * scale).clamp(-limit, limit)
    } else {
        0.0
    }
}

pub fn moved(at: (f64, f64)) -> BrowserInputEvent {
    BrowserInputEvent::Move { x: at.0, y: at.1 }
}

/// `button` is the DOM button: 0 main, 1 middle, 2 secondary, 3 back, 4 forward.
pub fn button(at: (f64, f64), button: u8, down: bool) -> BrowserInputEvent {
    BrowserInputEvent::Button {
        x: at.0,
        y: at.1,
        button,
        down,
    }
}

/// Key values a platform gives while an input method or a dead key composes text.
const COMPOSING: [&str; 4] = ["Process", "Dead", "Unidentified", "Compose"];

/// A physical key as its DOM code and key value. None when it must not go on the
/// channel: input methods and dead keys, the paste shortcut and unknown or oversized
/// codes. The caller then types it as text over HTTP. `shortcut`: Ctrl or Meta is held.
pub fn key(code: &str, key: &str, down: bool, shortcut: bool) -> Option<BrowserInputEvent> {
    if COMPOSING.contains(&key) || code == "Unidentified" {
        return None;
    }
    // Paste goes as text, so the page gets the viewer's clipboard and not the browser's.
    if shortcut && key.eq_ignore_ascii_case("v") {
        return None;
    }
    if key.is_empty() || key.len() > MAX_KEY || code.len() > MAX_KEY {
        return None;
    }
    let event = BrowserInputEvent::Key {
        code: code.to_owned(),
        key: key.to_owned(),
        down,
    };
    event.validate().is_ok().then_some(event)
}

/// The modifiers a viewer holds with a key.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Held {
    pub shift: bool,
    pub control: bool,
    pub alt: bool,
    pub meta: bool,
    /// The held Alt chooses a character, not a shortcut: AltGr, which Windows reports as
    /// Ctrl and Alt, or Option on macOS.
    pub altgr: bool,
}

/// A key as the page gets it on the live channel. A character the US keyboard does not
/// type from that key with that Shift (another layout's, AltGr's, a dead key's letter)
/// goes as text, on key down only: the display's keyboard is US, so the key itself would
/// type something else there. Shortcuts and other keys go as [`key`] sends them; None as
/// there, and for the release of a key that went as text.
pub fn typed_key(code: &str, key: &str, down: bool, held: Held) -> Option<BrowserInputEvent> {
    let chord = (held.control || held.alt || held.meta) && !held.altgr;
    if !chord && !COMPOSING.contains(&key) && typed_text(key) && !us_types(code, key, held.shift) {
        if !down {
            return None;
        }
        let event = BrowserInputEvent::Text {
            text: key.to_owned(),
        };
        return event.validate().is_ok().then_some(event);
    }
    self::key(code, key, down, (held.control || held.meta) && !held.altgr)
}

/// Whether a key value is text the key typed rather than a key's name: one character, or
/// several that are no name. Never a control character.
fn typed_text(key: &str) -> bool {
    let mut characters = key.chars();
    let single = characters.next().is_some() && characters.next().is_none();
    !key.is_empty()
        && !key.chars().any(char::is_control)
        && (single
            || !key
                .chars()
                .all(|character| character.is_ascii_alphanumeric()))
}

/// The character a keypad key types with Num Lock on.
fn keypad_character(code: &str) -> Option<char> {
    if let Some(digit) = code.strip_prefix("Numpad").filter(|digit| digit.len() == 1) {
        return digit.chars().next().filter(char::is_ascii_digit);
    }
    Some(match code {
        "NumpadDecimal" => '.',
        "NumpadAdd" => '+',
        "NumpadSubtract" => '-',
        "NumpadMultiply" => '*',
        "NumpadDivide" => '/',
        _ => return None,
    })
}

/// Whether the US keyboard types `text` from the key `code` with Shift as held. Letters
/// and Space type whatever Shift is, as Caps Lock turns letters; a keypad key types its own
/// character.
pub fn us_types(code: &str, text: &str, shift: bool) -> bool {
    let mut characters = text.chars();
    let (Some(character), None) = (characters.next(), characters.next()) else {
        return false;
    };
    if let Some(keypad) = keypad_character(code) {
        return character == keypad;
    }
    us_key(character).is_some_and(|(us_code, shifted)| {
        us_code == code && (shifted == shift || character.is_ascii_alphabetic() || character == ' ')
    })
}

/// Committed text as Text events that each fit the input channel, split between
/// characters. None for empty text or text with a control character: Enter and Tab are
/// keys, so such text is typed another way.
pub fn text_events(text: &str) -> Option<Vec<BrowserInputEvent>> {
    if text.is_empty() || text.chars().any(char::is_control) {
        return None;
    }
    let mut events = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let mut end = rest.len().min(MAX_INPUT_TEXT);
        while !rest.is_char_boundary(end) {
            end -= 1;
        }
        events.push(BrowserInputEvent::Text {
            text: rest[..end].to_owned(),
        });
        rest = &rest[end..];
    }
    Some(events)
}

/// Sends committed text on the live channel with `send`, which says whether an event
/// went. Returns what did not go, for the caller to type as a command: all of it when it
/// has a control character, so its order holds, or the rest from the first event that did
/// not go.
pub fn send_text<'a>(text: &'a str, mut send: impl FnMut(BrowserInputEvent) -> bool) -> &'a str {
    let Some(events) = text_events(text) else {
        return text;
    };
    let mut sent = 0;
    for event in events {
        let length = match &event {
            BrowserInputEvent::Text { text } => text.len(),
            _ => 0,
        };
        if !send(event) {
            return &text[sent..];
        }
        sent += length;
    }
    ""
}

const LETTERS: [&str; 26] = [
    "KeyA", "KeyB", "KeyC", "KeyD", "KeyE", "KeyF", "KeyG", "KeyH", "KeyI", "KeyJ", "KeyK", "KeyL",
    "KeyM", "KeyN", "KeyO", "KeyP", "KeyQ", "KeyR", "KeyS", "KeyT", "KeyU", "KeyV", "KeyW", "KeyX",
    "KeyY", "KeyZ",
];
/// The digit row as USB orders it: 1 to 9, then 0.
const DIGITS: [&str; 10] = [
    "Digit1", "Digit2", "Digit3", "Digit4", "Digit5", "Digit6", "Digit7", "Digit8", "Digit9",
    "Digit0",
];
const NUMPAD_DIGITS: [&str; 10] = [
    "Numpad1", "Numpad2", "Numpad3", "Numpad4", "Numpad5", "Numpad6", "Numpad7", "Numpad8",
    "Numpad9", "Numpad0",
];
const FUNCTION_KEYS: [&str; 24] = [
    "F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12", "F13", "F14", "F15",
    "F16", "F17", "F18", "F19", "F20", "F21", "F22", "F23", "F24",
];

/// The DOM code of a USB HID keyboard usage (page 0x07), as Chromium names it. Phones
/// forward hardware keyboards with this. None for usages the page has no code for.
pub fn hid_code(usage: u16) -> Option<&'static str> {
    let index = |first: u16| usize::from(usage - first);
    let code = match usage {
        0x04..=0x1d => LETTERS[index(0x04)],
        0x1e..=0x27 => DIGITS[index(0x1e)],
        0x28 => "Enter",
        0x29 => "Escape",
        0x2a => "Backspace",
        0x2b => "Tab",
        0x2c => "Space",
        0x2d => "Minus",
        0x2e => "Equal",
        0x2f => "BracketLeft",
        0x30 => "BracketRight",
        // 0x32 is the key beside Enter on ISO keyboards (#~ on a UK one): the same code.
        0x31 | 0x32 => "Backslash",
        0x33 => "Semicolon",
        0x34 => "Quote",
        0x35 => "Backquote",
        0x36 => "Comma",
        0x37 => "Period",
        0x38 => "Slash",
        0x39 => "CapsLock",
        0x3a..=0x45 => FUNCTION_KEYS[index(0x3a)],
        0x46 => "PrintScreen",
        0x47 => "ScrollLock",
        0x48 => "Pause",
        0x49 => "Insert",
        0x4a => "Home",
        0x4b => "PageUp",
        0x4c => "Delete",
        0x4d => "End",
        0x4e => "PageDown",
        0x4f => "ArrowRight",
        0x50 => "ArrowLeft",
        0x51 => "ArrowDown",
        0x52 => "ArrowUp",
        0x53 => "NumLock",
        0x54 => "NumpadDivide",
        0x55 => "NumpadMultiply",
        0x56 => "NumpadSubtract",
        0x57 => "NumpadAdd",
        0x58 => "NumpadEnter",
        0x59..=0x62 => NUMPAD_DIGITS[index(0x59)],
        0x63 => "NumpadDecimal",
        0x64 => "IntlBackslash",
        0x65 => "ContextMenu",
        0x66 => "Power",
        0x67 => "NumpadEqual",
        0x68..=0x73 => FUNCTION_KEYS[index(0x68) + 12],
        0x74 => "Open",
        0x75 => "Help",
        0x77 => "Select",
        0x79 => "Again",
        0x7a => "Undo",
        0x7b => "Cut",
        0x7c => "Copy",
        0x7d => "Paste",
        0x7e => "Find",
        0x7f => "AudioVolumeMute",
        0x80 => "AudioVolumeUp",
        0x81 => "AudioVolumeDown",
        0x85 => "NumpadComma",
        0x87 => "IntlRo",
        0x88 => "KanaMode",
        0x89 => "IntlYen",
        0x8a => "Convert",
        0x8b => "NonConvert",
        0x90 => "Lang1",
        0x91 => "Lang2",
        0x92 => "Lang3",
        0x93 => "Lang4",
        0x94 => "Lang5",
        0xe0 => "ControlLeft",
        0xe1 => "ShiftLeft",
        0xe2 => "AltLeft",
        0xe3 => "MetaLeft",
        0xe4 => "ControlRight",
        0xe5 => "ShiftRight",
        0xe6 => "AltRight",
        0xe7 => "MetaRight",
        _ => return None,
    };
    Some(code)
}

/// How a viewer draws the picture in its surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fit {
    /// Scaled to fit and centred, letterboxed: the desktop and phone apps.
    Contain,
    /// Scaled down to fit but never up, at the top left: the web viewer.
    ScaleDownTopLeft,
}

/// Where `point` falls on the picture drawn in `surface` (left, top, width, height), as
/// fractions of the picture (0 to 1). None outside the picture, or for an empty surface
/// or picture; `clamp` keeps a point outside on the picture's nearest edge instead.
pub fn picture_point(
    point: (f64, f64),
    surface: (f64, f64, f64, f64),
    picture: (f64, f64),
    fit: Fit,
    clamp: bool,
) -> Option<(f64, f64)> {
    let (left, top, width, height) = surface;
    let (picture_width, picture_height) = picture;
    if [width, height, picture_width, picture_height]
        .iter()
        .any(|value| !value.is_finite() || *value <= 0.0)
    {
        return None;
    }
    let scale = (width / picture_width).min(height / picture_height);
    let (scale, left, top) = match fit {
        Fit::Contain => (
            scale,
            left + (width - picture_width * scale) / 2.0,
            top + (height - picture_height * scale) / 2.0,
        ),
        // A picture that fits is never resampled.
        Fit::ScaleDownTopLeft => (scale.min(1.0), left, top),
    };
    let x = (point.0 - left) / (picture_width * scale);
    let y = (point.1 - top) / (picture_height * scale);
    if !x.is_finite() || !y.is_finite() {
        None
    } else if clamp {
        Some((x.clamp(0.0, 1.0), y.clamp(0.0, 1.0)))
    } else {
        ((0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y)).then_some((x, y))
    }
}

/// The desktop system a viewer runs on: GPUI reports wheels and touchpads in its units.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum System {
    Linux,
    Windows,
    MacOs,
}

impl System {
    /// This build's system. Any other reports scrolling as macOS does.
    pub fn current() -> Self {
        if cfg!(target_os = "linux") {
            Self::Linux
        } else if cfg!(target_os = "windows") {
            Self::Windows
        } else {
            Self::MacOs
        }
    }
}

/// One GPUI scroll: wheel lines (a notch is three) or touchpad pixels. Positive moves the
/// content down and right, as GPUI gives it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DesktopScroll {
    Lines { x: f64, y: f64 },
    Pixels { x: f64, y: f64 },
}

/// Lines in one GPUI wheel notch.
const LINES_PER_NOTCH: f64 = 3.0;

/// One desktop scroll as the page pixels the web viewer sends for the same wheel or
/// touchpad in a Chromium-based browser, for [`pan`]: a pixel pan the page applies at once,
/// never one of the engine's own animated notches. Chromium makes a notch 120 px (100 px
/// on Windows). On Wayland GPUI gives 3 px per touchpad axis unit and Chromium 12; on
/// macOS both give the system's pixels. On Linux GPUI also turns a wheel held with Shift
/// sideways; Chromium leaves it upright and the page sees the Shift key itself.
pub fn desktop_scroll(delta: DesktopScroll, shift: bool, system: System) -> (f64, f64) {
    let notch = if system == System::Windows {
        100.0
    } else {
        120.0
    };
    let pan = if system == System::Linux { 4.0 } else { 1.0 };
    let (x, y) = match delta {
        DesktopScroll::Lines { x, y } => (x * notch / LINES_PER_NOTCH, y * notch / LINES_PER_NOTCH),
        DesktopScroll::Pixels { x, y } => (x * pan, y * pan),
    };
    let (x, y) = if system == System::Linux && shift {
        (0.0, x + y)
    } else {
        (x, y)
    };
    (scroll(-x, 1.0), scroll(-y, 1.0))
}

/// The DOM code and key value of a key GPUI names: Enter, the arrows, the function row and
/// such. None for a key that types a character.
pub fn named_key(name: &str) -> Option<(String, String)> {
    let (code, value) = match name {
        "enter" => ("Enter", "Enter"),
        "backspace" => ("Backspace", "Backspace"),
        "tab" => ("Tab", "Tab"),
        "escape" => ("Escape", "Escape"),
        "left" => ("ArrowLeft", "ArrowLeft"),
        "right" => ("ArrowRight", "ArrowRight"),
        "up" => ("ArrowUp", "ArrowUp"),
        "down" => ("ArrowDown", "ArrowDown"),
        "delete" => ("Delete", "Delete"),
        "insert" => ("Insert", "Insert"),
        "home" => ("Home", "Home"),
        "end" => ("End", "End"),
        "pageup" => ("PageUp", "PageUp"),
        "pagedown" => ("PageDown", "PageDown"),
        "space" => ("Space", " "),
        "menu" => ("ContextMenu", "ContextMenu"),
        "back" => ("BrowserBack", "BrowserBack"),
        "forward" => ("BrowserForward", "BrowserForward"),
        _ => {
            let number = name
                .strip_prefix('f')?
                .parse::<usize>()
                .ok()
                .filter(|number| (1..=FUNCTION_KEYS.len()).contains(number))?;
            let key = FUNCTION_KEYS[number - 1];
            (key, key)
        }
    };
    Some((code.into(), value.into()))
}

/// The DOM code of the US key that types `character`, and whether it needs Shift held.
/// The browser's display has a US keymap, so a character reaches the page from the key
/// that types it there. None for characters no US key types.
pub fn us_key(character: char) -> Option<(String, bool)> {
    if character.is_ascii_lowercase() {
        return Some((format!("Key{}", character.to_ascii_uppercase()), false));
    }
    if character.is_ascii_uppercase() {
        return Some((format!("Key{character}"), true));
    }
    if character.is_ascii_digit() {
        return Some((format!("Digit{character}"), false));
    }
    if let Some(digit) = ")!@#$%^&*(".find(character) {
        return Some((format!("Digit{digit}"), true));
    }
    let (code, shifted) = match character {
        ' ' => ("Space", false),
        '-' => ("Minus", false),
        '_' => ("Minus", true),
        '=' => ("Equal", false),
        '+' => ("Equal", true),
        '[' => ("BracketLeft", false),
        '{' => ("BracketLeft", true),
        ']' => ("BracketRight", false),
        '}' => ("BracketRight", true),
        '\\' => ("Backslash", false),
        '|' => ("Backslash", true),
        ';' => ("Semicolon", false),
        ':' => ("Semicolon", true),
        '\'' => ("Quote", false),
        '"' => ("Quote", true),
        '`' => ("Backquote", false),
        '~' => ("Backquote", true),
        ',' => ("Comma", false),
        '<' => ("Comma", true),
        '.' => ("Period", false),
        '>' => ("Period", true),
        '/' => ("Slash", false),
        '?' => ("Slash", true),
        _ => return None,
    };
    Some((code.into(), shifted))
}

/// The one character a keystroke typed, or its key's character under Ctrl.
fn key_character(name: &str, typed: Option<&str>) -> Option<char> {
    let mut characters = typed.unwrap_or(name).chars();
    match (characters.next(), characters.next()) {
        (Some(character), None) => Some(character),
        _ => None,
    }
}

/// The DOM code and key value a GPUI keystroke is on the display's US keyboard. `name` is
/// GPUI's key name, `typed` the text it typed (none under Ctrl), `shift` and `capslock`
/// whether they are on. None for a key the US keyboard has no key for, or a character
/// another layout puts on the other Shift level: those go to the page as text.
pub fn desktop_key(
    name: &str,
    typed: Option<&str>,
    shift: bool,
    capslock: bool,
) -> Option<(String, String)> {
    if let Some(named) = named_key(name) {
        return Some(named);
    }
    let character = key_character(name, typed)?;
    let (code, shifted) = us_key(character)?;
    if character.is_ascii_alphabetic() {
        // Under Ctrl the keystroke has no character: Shift and Caps Lock give the case.
        let letter = if shift != capslock {
            character.to_ascii_uppercase()
        } else {
            character.to_ascii_lowercase()
        };
        return Some((code, letter.to_string()));
    }
    (shifted == shift).then(|| (code, character.to_string()))
}

/// Whether a desktop keystroke that typed `typed` goes to the page as text through the
/// platform's text input: a printable character typed with no shortcut modifier, or chosen
/// with AltGr (Ctrl and Alt on Windows) or Option on macOS.
pub fn desktop_text(
    typed: Option<&str>,
    control: bool,
    alt: bool,
    platform: bool,
    system: System,
) -> bool {
    let printable =
        typed.is_some_and(|text| !text.is_empty() && !text.chars().any(char::is_control));
    let altgr = match system {
        System::Windows => control && alt && !platform,
        System::MacOs => alt && !control && !platform,
        System::Linux => false,
    };
    printable && (altgr || !(control || alt || platform))
}

/// The DOM code of a GPUI key let go, to find the key sent down for it.
pub fn desktop_key_code(name: &str, typed: Option<&str>) -> Option<String> {
    if let Some((code, _)) = named_key(name) {
        return Some(code);
    }
    us_key(key_character(name, typed)?).map(|(code, _)| code)
}
