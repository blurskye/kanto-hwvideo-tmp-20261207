//! Pins every input rule the viewers share: what each gesture sends to the live page.

use kanto_contracts::browser::{BrowserInputEvent, MAX_INPUT_TEXT, MAX_KEY, MAX_SCROLL};
use kanto_live::input::{
    button, desktop_key, desktop_key_code, desktop_scroll, desktop_text, hid_code, key, moved,
    named_key, pan, picture_point, send_text, text_events, typed_key, us_key, us_types, wheel,
    DesktopScroll, Fit, Held, System, WheelDelta,
};

const LIMIT: f64 = MAX_SCROLL as f64;

fn scrolled(event: BrowserInputEvent) -> (f64, f64, bool) {
    match event {
        BrowserInputEvent::Wheel { dx, dy, notch, .. } => (dx, dy, notch),
        other => panic!("not a wheel: {other:?}"),
    }
}

/// The web viewer: a DOM wheel's lines and pages are notches the browser animates at its
/// own line size; pixels are a touchpad pan the page follows exactly.
#[test]
fn live_wheel_steps_animate_and_touchpad_pixels_pan() {
    let at = (0.25, 0.75);
    assert_eq!(
        wheel(at, WheelDelta::Lines { x: 0.0, y: 3.0 }),
        BrowserInputEvent::Wheel {
            x: 0.25,
            y: 0.75,
            dx: 0.0,
            dy: 57.0,
            notch: true
        }
    );
    let touchpad = WheelDelta::Pixels { x: 1.5, y: -24.25 };
    assert_eq!(scrolled(wheel(at, touchpad)), (1.5, -24.25, false));
    let page = WheelDelta::Pages { x: 0.0, y: -1.0 };
    assert_eq!(scrolled(wheel(at, page)), (0.0, -800.0, true));
    let flood = WheelDelta::Pixels { x: 0.0, y: 1e9 };
    assert_eq!(scrolled(wheel(at, flood)), (0.0, LIMIT, false));
    let flood = WheelDelta::Lines {
        x: -1e9,
        y: f64::NAN,
    };
    assert_eq!(scrolled(wheel(at, flood)), (-LIMIT, 0.0, true));
}

/// Phones: a finger pan is pixels the page follows, bounded like every scroll.
#[test]
fn pans_are_bounded_pixel_scrolls() {
    assert_eq!(scrolled(pan((0.5, 0.5), 3.5, -40.0)), (3.5, -40.0, false));
    assert_eq!(
        scrolled(pan((0.5, 0.5), 1e12, f64::INFINITY)),
        (LIMIT, 0.0, false)
    );
    assert_eq!(
        moved((0.1, 0.9)),
        BrowserInputEvent::Move { x: 0.1, y: 0.9 }
    );
    let click = button((0.5, 1.0), 2, true);
    assert_eq!(
        click,
        BrowserInputEvent::Button {
            x: 0.5,
            y: 1.0,
            button: 2,
            down: true
        }
    );
    assert!(click.validate().is_ok());
    assert!(button((0.5, 0.5), 5, false).validate().is_err());
}

/// What Chromium 155 on Wayland gave a page for the same wheel and touchpad input,
/// measured through a virtual pointer: a notch down is one 120 px pan, a notch right
/// 120 px sideways, a notch down held with Shift still 120 px down, and a finger scroll
/// of 2 axis units 24 px. GPUI gives these as 3 lines down, 3 lines sideways, 3 lines
/// sideways again (it turns Shift sideways) and 6 px. The desktop sends a notch as exactly
/// that pan, never as the engine's own animated notch.
#[test]
fn wheel_and_touchpad_send_what_chromium_gives_the_web_viewer() {
    let lines = |x, y| DesktopScroll::Lines { x, y };
    let pixels = |x, y| DesktopScroll::Pixels { x, y };
    for system in [System::Linux, System::MacOs] {
        assert_eq!(
            desktop_scroll(lines(0.0, -3.0), false, system),
            (0.0, 120.0)
        );
        assert_eq!(
            desktop_scroll(lines(0.0, 3.0), false, system),
            (0.0, -120.0)
        );
        assert_eq!(
            desktop_scroll(lines(-3.0, 0.0), false, system),
            (120.0, 0.0)
        );
        assert_eq!(
            desktop_scroll(lines(0.0, -0.75), false, system),
            (0.0, 30.0)
        );
        assert_eq!(desktop_scroll(pixels(0.0, -1e9), false, system).1, LIMIT);
    }
    // Windows: Chromium makes a notch 100 px.
    let windows = System::Windows;
    assert_eq!(
        desktop_scroll(lines(0.0, -3.0), false, windows),
        (0.0, 100.0)
    );
    assert_eq!(
        desktop_scroll(lines(0.0, -3.0), true, windows),
        (0.0, 100.0)
    );
    // Touchpads: Wayland's axis units are a quarter of Chromium's; elsewhere 1:1.
    let linux = System::Linux;
    assert_eq!(desktop_scroll(pixels(0.0, -6.0), false, linux), (0.0, 24.0));
    assert_eq!(
        desktop_scroll(pixels(-2.0, 0.0), false, System::MacOs),
        (2.0, 0.0)
    );
    assert_eq!(
        desktop_scroll(pixels(0.0, -6.0), false, windows),
        (0.0, 6.0)
    );
    // Linux turns a wheel held with Shift sideways; Chromium leaves it upright.
    assert_eq!(desktop_scroll(lines(-3.0, 0.0), true, linux), (0.0, 120.0));
    assert_eq!(
        desktop_scroll(lines(-3.0, 0.0), true, System::MacOs),
        (120.0, 0.0)
    );
    let (dx, dy) = desktop_scroll(lines(0.0, -3.0), false, linux);
    assert_eq!(scrolled(pan((0.5, 0.5), dx, dy)), (0.0, 120.0, false));
    assert_eq!(
        desktop_scroll(pixels(f64::NAN, 0.0), false, linux),
        (0.0, 0.0)
    );
}

#[test]
fn live_keys_are_physical_except_input_methods_and_paste() {
    let down = |code: &str, value: &str| {
        Some(BrowserInputEvent::Key {
            code: code.into(),
            key: value.into(),
            down: true,
        })
    };
    assert_eq!(key("KeyA", "a", true, false), down("KeyA", "a"));
    assert_eq!(key("Enter", "Enter", true, false), down("Enter", "Enter"));
    assert_eq!(
        key("ControlLeft", "Control", true, true),
        down("ControlLeft", "Control")
    );
    assert_eq!(key("KeyC", "c", true, true), down("KeyC", "c"));
    // Paste goes as text, in either case and on the way up too.
    assert_eq!(key("KeyV", "v", true, true), None);
    assert_eq!(key("KeyV", "V", false, true), None);
    assert_eq!(key("KeyV", "v", true, false), down("KeyV", "v"));
    // Input methods and dead keys compose text the page gets as text.
    for value in ["Process", "Dead", "Unidentified", "Compose"] {
        assert_eq!(key("KeyA", value, true, false), None, "{value}");
    }
    assert_eq!(key("Unidentified", "a", true, false), None);
    // Unknown and oversized codes or values never go on the channel.
    assert_eq!(key("VolumeUp", "AudioVolumeUp", true, false), None);
    assert_eq!(key("KeyA", "", true, false), None);
    assert_eq!(key("KeyA", &"a".repeat(MAX_KEY + 1), true, false), None);
    assert!(key("KeyA", &"a".repeat(MAX_KEY), false, false).is_some());
}

#[test]
fn every_printable_ascii_character_has_one_us_key() {
    let mut seen = std::collections::HashSet::new();
    for character in (b' '..=b'~').map(char::from) {
        let (code, shifted) = us_key(character).unwrap_or_else(|| panic!("{character:?}"));
        assert!(
            key(&code, &character.to_string(), true, false).is_some(),
            "{character:?} goes on the channel as {code}"
        );
        assert!(seen.insert((code, shifted)), "{character:?} shares a key");
    }
    assert_eq!(us_key('!'), Some(("Digit1".into(), true)));
    assert_eq!(us_key('Q'), Some(("KeyQ".into(), true)));
    assert_eq!(us_key('/'), Some(("Slash".into(), false)));
    assert_eq!(us_key('é'), None);
    assert_eq!(us_key('\n'), None);
}

#[test]
fn named_keys_are_the_dom_keys_of_gpuis_names() {
    let pair = |code: &str, value: &str| Some((code.to_owned(), value.to_owned()));
    assert_eq!(named_key("enter"), pair("Enter", "Enter"));
    assert_eq!(named_key("left"), pair("ArrowLeft", "ArrowLeft"));
    assert_eq!(named_key("space"), pair("Space", " "));
    assert_eq!(named_key("menu"), pair("ContextMenu", "ContextMenu"));
    assert_eq!(named_key("back"), pair("BrowserBack", "BrowserBack"));
    assert_eq!(named_key("f1"), pair("F1", "F1"));
    assert_eq!(named_key("f24"), pair("F24", "F24"));
    for name in ["f0", "f25", "f", "fx", "a", "shift", ""] {
        assert_eq!(named_key(name), None, "{name}");
    }
    let names = [
        "enter",
        "backspace",
        "tab",
        "escape",
        "left",
        "right",
        "up",
        "down",
        "delete",
        "insert",
        "home",
        "end",
        "pageup",
        "pagedown",
        "space",
        "menu",
        "back",
        "forward",
    ];
    let function_keys = (1..=24).map(|number| format!("f{number}"));
    for name in names.into_iter().map(String::from).chain(function_keys) {
        let (code, value) = named_key(&name).unwrap_or_else(|| panic!("{name}"));
        assert!(key(&code, &value, true, false).is_some(), "{name}");
    }
}

/// GPUI keystrokes: `name` is GPUI's key name and `typed` its key_char.
#[test]
fn live_keys_are_the_us_keys_that_type_them() {
    let pair = |code: &str, key: &str| Some((code.to_owned(), key.to_owned()));
    // Letters take the case Shift and Caps Lock give them, also under Ctrl.
    assert_eq!(desktop_key("a", Some("a"), false, false), pair("KeyA", "a"));
    assert_eq!(desktop_key("a", None, false, false), pair("KeyA", "a"));
    assert_eq!(desktop_key("a", None, true, false), pair("KeyA", "A"));
    assert_eq!(desktop_key("a", Some("a"), false, true), pair("KeyA", "A"));
    assert_eq!(desktop_key("a", Some("a"), true, true), pair("KeyA", "a"));
    assert_eq!(
        desktop_key("enter", None, false, false),
        pair("Enter", "Enter")
    );
    assert_eq!(
        desktop_key("space", Some(" "), false, false),
        pair("Space", " ")
    );
    assert_eq!(desktop_key("f5", None, false, false), pair("F5", "F5"));
    assert_eq!(
        desktop_key("pagedown", None, false, false),
        pair("PageDown", "PageDown")
    );
    // Symbols go on the Shift level a US keyboard has them on; another layout's go as
    // text, as do characters no US key types.
    assert_eq!(
        desktop_key("!", Some("!"), true, false),
        pair("Digit1", "!")
    );
    assert_eq!(desktop_key("!", Some("!"), false, false), None);
    assert_eq!(desktop_key("é", Some("é"), false, false), None);
    assert_eq!(desktop_key("a", Some("ab"), false, false), None);
    // The key let go matches the one sent down, whatever Shift did meanwhile.
    assert_eq!(desktop_key_code("1", Some("1")), Some("Digit1".into()));
    assert_eq!(desktop_key_code("!", Some("!")), Some("Digit1".into()));
    assert_eq!(desktop_key_code("a", None), Some("KeyA".into()));
    assert_eq!(desktop_key_code("enter", None), Some("Enter".into()));
    assert_eq!(desktop_key_code("é", Some("é")), None);
}

#[test]
fn hid_usages_are_chromiums_codes_and_all_go_on_the_channel() {
    let samples = [
        (0x04, "KeyA"),
        (0x1d, "KeyZ"),
        (0x1e, "Digit1"),
        (0x26, "Digit9"),
        (0x27, "Digit0"),
        (0x28, "Enter"),
        (0x2c, "Space"),
        (0x31, "Backslash"),
        (0x32, "Backslash"),
        (0x35, "Backquote"),
        (0x39, "CapsLock"),
        (0x3a, "F1"),
        (0x45, "F12"),
        (0x4f, "ArrowRight"),
        (0x52, "ArrowUp"),
        (0x59, "Numpad1"),
        (0x62, "Numpad0"),
        (0x64, "IntlBackslash"),
        (0x65, "ContextMenu"),
        (0x68, "F13"),
        (0x73, "F24"),
        (0x7f, "AudioVolumeMute"),
        (0x87, "IntlRo"),
        (0x90, "Lang1"),
        (0xe0, "ControlLeft"),
        (0xe7, "MetaRight"),
    ];
    for (usage, code) in samples {
        assert_eq!(hid_code(usage), Some(code), "{usage:#x}");
    }
    for usage in [0x00, 0x01, 0x03, 0x76, 0x82, 0x95, 0xdf, 0xe8, 0xffff] {
        assert_eq!(hid_code(usage), None, "{usage:#x}");
    }
    let mut codes = 0;
    for usage in 0..=u16::MAX {
        if let Some(code) = hid_code(usage) {
            assert!(key(code, "x", true, false).is_some(), "{usage:#x} {code}");
            codes += 1;
        }
    }
    assert_eq!(codes, 143);
}

#[test]
fn pointer_scales_into_the_letterboxed_picture() {
    let contain = |point, surface: (f64, f64), picture: (f64, f64)| {
        picture_point(
            point,
            (0.0, 0.0, surface.0, surface.1),
            picture,
            Fit::Contain,
            false,
        )
        .map(|(x, y)| (x * picture.0, y * picture.1))
    };
    // A 640x400 surface shows a 1280x800 picture exactly: half scale, no bars.
    assert_eq!(
        contain((320.0, 200.0), (640.0, 400.0), (1280.0, 800.0)),
        Some((640.0, 400.0))
    );
    // A wider surface letterboxes on the sides; the bar is not part of the page.
    assert_eq!(
        contain((10.0, 100.0), (800.0, 400.0), (1280.0, 800.0)),
        None
    );
    assert_eq!(
        contain((400.0, 200.0), (800.0, 400.0), (1280.0, 800.0)),
        Some((640.0, 400.0))
    );
    // A picture drawn at its own size maps a point to that point.
    for size in [(1280.0, 800.0), (812.0, 600.0), (390.0, 844.0)] {
        let surface = (0.0, 0.0, size.0, size.1);
        assert_eq!(
            picture_point((120.0, 200.0), surface, size, Fit::Contain, false),
            Some((120.0 / size.0, 200.0 / size.1))
        );
    }
    assert_eq!(
        contain((200.0, 300.0), (400.0, 600.0), (800.0, 1200.0)),
        Some((400.0, 600.0))
    );
    assert_eq!(contain((1.0, 1.0), (0.0, 400.0), (1280.0, 800.0)), None);
    assert_eq!(
        contain((1.0, 1.0), (f64::NAN, 400.0), (1280.0, 800.0)),
        None
    );
    // The desktop: a 600x400 area at its own origin shows a 1200x400 picture 600x200,
    // centred; the bars above and below are not the page, unless clamped onto it.
    let area = (50.0, 20.0, 600.0, 400.0);
    let picture = (1200.0, 400.0);
    assert_eq!(
        picture_point((350.0, 220.0), area, picture, Fit::Contain, false),
        Some((0.5, 0.5))
    );
    assert_eq!(
        picture_point((350.0, 70.0), area, picture, Fit::Contain, false),
        None
    );
    assert_eq!(
        picture_point((350.0, 70.0), area, picture, Fit::Contain, true),
        Some((0.5, 0.0))
    );
    assert_eq!(
        picture_point((650.0, 320.0), area, picture, Fit::Contain, false),
        Some((1.0, 1.0))
    );
}

#[test]
fn points_map_into_the_picture_drawn_at_the_top_left() {
    let fit = Fit::ScaleDownTopLeft;
    // A 1280x800 picture in an 800x400 box is drawn 640x400 at the left.
    let element = (100.0, 50.0, 800.0, 400.0);
    let picture = (1280.0, 800.0);
    assert_eq!(
        picture_point((420.0, 250.0), element, picture, fit, false),
        Some((0.5, 0.5))
    );
    assert_eq!(
        picture_point((100.0, 250.0), element, picture, fit, false),
        Some((0.0, 0.5))
    );
    assert_eq!(
        picture_point((760.0, 250.0), element, picture, fit, false),
        None
    );
    assert_eq!(
        picture_point((760.0, 250.0), element, picture, fit, true),
        Some((1.0, 0.5))
    );
    // A picture one pixel smaller than its box is shown 1:1, not stretched.
    assert_eq!(
        picture_point(
            (161.0, 50.0),
            (0.0, 0.0, 623.0, 771.0),
            (622.0, 770.0),
            fit,
            false
        ),
        Some((161.0 / 622.0, 50.0 / 770.0))
    );
    assert_eq!(
        picture_point((1.0, 1.0), element, (0.0, 800.0), fit, false),
        None
    );
}

fn text(text: &str) -> Option<BrowserInputEvent> {
    Some(BrowserInputEvent::Text { text: text.into() })
}

fn pressed(code: &str, key: &str) -> Option<BrowserInputEvent> {
    Some(BrowserInputEvent::Key {
        code: code.into(),
        key: key.into(),
        down: true,
    })
}

/// A character another layout types goes as text: the display's US keyboard would type
/// something else from that key. What the US keyboard types, named keys and shortcuts
/// stay keys.
#[test]
fn characters_the_us_key_does_not_type_go_as_text() {
    let plain = Held::default();
    let shift = Held {
        shift: true,
        ..Held::default()
    };
    // French é on the 2 key, Spanish ñ and Russian ж on the ; key, German ü on the [ key.
    assert_eq!(typed_key("Digit2", "é", true, plain), text("é"));
    assert_eq!(typed_key("Semicolon", "ñ", true, plain), text("ñ"));
    assert_eq!(typed_key("Semicolon", "ж", true, plain), text("ж"));
    assert_eq!(typed_key("BracketLeft", "ü", true, plain), text("ü"));
    // German z sits on the US Y key; French 1 takes Shift on the 1 key.
    assert_eq!(typed_key("KeyY", "z", true, plain), text("z"));
    assert_eq!(typed_key("Digit1", "1", true, shift), text("1"));
    // A German keypad's decimal comma, and a key with no code.
    assert_eq!(typed_key("NumpadDecimal", ",", true, plain), text(","));
    assert_eq!(typed_key("Unidentified", "é", true, plain), text("é"));
    // What the US keyboard types there stays a key, Caps Lock's capitals too.
    assert_eq!(typed_key("KeyA", "a", true, plain), pressed("KeyA", "a"));
    assert_eq!(typed_key("KeyA", "A", true, shift), pressed("KeyA", "A"));
    assert_eq!(typed_key("KeyA", "A", true, plain), pressed("KeyA", "A"));
    assert_eq!(
        typed_key("Digit1", "!", true, shift),
        pressed("Digit1", "!")
    );
    assert_eq!(typed_key("Space", " ", true, shift), pressed("Space", " "));
    assert_eq!(
        typed_key("Semicolon", ";", true, plain),
        pressed("Semicolon", ";")
    );
    assert_eq!(
        typed_key("Numpad1", "1", true, plain),
        pressed("Numpad1", "1")
    );
    assert_eq!(
        typed_key("Numpad1", "End", true, plain),
        pressed("Numpad1", "End")
    );
    assert_eq!(
        typed_key("Enter", "Enter", true, plain),
        pressed("Enter", "Enter")
    );
    // A shortcut is the key, whatever the layout types: Ctrl+C on a Russian keyboard.
    let control = Held {
        control: true,
        ..Held::default()
    };
    assert_eq!(typed_key("KeyC", "с", true, control), pressed("KeyC", "с"));
    // AltGr (Ctrl and Alt on Windows) and Option on macOS choose a character.
    let altgr = Held {
        control: true,
        alt: true,
        altgr: true,
        ..Held::default()
    };
    assert_eq!(typed_key("KeyE", "€", true, altgr), text("€"));
    let option = Held {
        alt: true,
        altgr: true,
        ..Held::default()
    };
    assert_eq!(typed_key("KeyQ", "@", true, option), text("@"));
    // Text goes on key down only; the release of its key sends nothing.
    assert_eq!(typed_key("Digit2", "é", false, plain), None);
    assert_eq!(
        typed_key("KeyA", "a", false, plain),
        Some(BrowserInputEvent::Key {
            code: "KeyA".into(),
            key: "a".into(),
            down: false
        })
    );
    // Input methods and dead keys compose; paste goes as text over HTTP.
    assert_eq!(typed_key("KeyA", "Process", true, plain), None);
    assert_eq!(typed_key("BracketLeft", "Dead", true, plain), None);
    assert_eq!(typed_key("KeyV", "v", true, control), None);
    assert!(us_types("Digit2", "@", true));
    assert!(!us_types("Digit2", "@", false));
    assert!(!us_types("KeyA", "ab", false));
}

#[test]
fn committed_text_goes_in_events_that_fit_the_channel() {
    assert_eq!(text_events("日本"), text("日本").map(|event| vec![event]));
    assert_eq!(text_events(""), None);
    assert_eq!(text_events("a\nb"), None);
    // Long text splits between characters, each part within the bound.
    let long = "日".repeat(MAX_INPUT_TEXT);
    let events = text_events(&long).unwrap();
    let parts: Vec<String> = events
        .iter()
        .map(|event| match event {
            BrowserInputEvent::Text { text } => text.clone(),
            other => panic!("not text: {other:?}"),
        })
        .collect();
    assert!(parts.len() > 1);
    assert!(events.iter().all(|event| event.validate().is_ok()));
    assert_eq!(parts.concat(), long);
    let mut sent = Vec::new();
    let rest = send_text("é ñ ж 日本 ü", |event| {
        sent.push(event);
        true
    });
    assert_eq!(rest, "");
    assert_eq!(sent, [text("é ñ ж 日本 ü").unwrap()]);
    // What did not go comes back for the caller to type another way: all of a text with a
    // key in it, or the rest from the first event the channel refused.
    assert_eq!(send_text("a\tb", |_| panic!("sent")), "a\tb");
    let mut first = true;
    let rest = send_text(&long, |_| std::mem::replace(&mut first, false));
    assert_eq!(rest, &long[parts[0].len()..]);
    assert_eq!(send_text("é", |_| false), "é");
}

#[test]
fn desktop_characters_go_to_the_text_input_unless_a_shortcut_is_held() {
    for system in [System::Linux, System::Windows, System::MacOs] {
        assert!(desktop_text(Some("é"), false, false, false, system));
        assert!(!desktop_text(Some("c"), true, false, false, system));
        assert!(!desktop_text(Some("v"), false, false, true, system));
        assert!(!desktop_text(None, false, false, false, system));
        assert!(!desktop_text(Some(""), false, false, false, system));
        assert!(!desktop_text(Some("\r"), false, false, false, system));
    }
    // Windows reports AltGr as Ctrl and Alt.
    assert!(desktop_text(Some("€"), true, true, false, System::Windows));
    assert!(!desktop_text(Some("t"), true, true, false, System::Linux));
    // Option chooses a character on macOS; elsewhere Alt is a shortcut.
    assert!(desktop_text(Some("œ"), false, true, false, System::MacOs));
    assert!(!desktop_text(Some("q"), false, true, false, System::Linux));
}
