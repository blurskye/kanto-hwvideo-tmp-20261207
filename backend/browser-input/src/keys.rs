//! DOM key codes as Linux input event codes, and the keyboard's modifier state.
//!
//! The codes follow the UI Events KeyboardEvent code tables' evdev column
//! (<https://www.w3.org/TR/uievents-code/>, as Chromium's `dom_code_data.inc` lists them).
//! The modifier masks are the real modifiers of the US keymap the keyboard uploads.

pub(crate) const SHIFT: u32 = 1;
pub(crate) const CAPS_LOCK: u32 = 2;
pub(crate) const CONTROL: u32 = 4;
pub(crate) const ALT: u32 = 8;
pub(crate) const NUM_LOCK: u32 = 16;
pub(crate) const SUPER: u32 = 64;

/// The Linux input event code of a DOM `code`, for the keys a browser uses.
pub(crate) fn evdev(code: &str) -> Option<u32> {
    if let Some(letter) = code.strip_prefix("Key").filter(|rest| rest.len() == 1) {
        const LETTERS: [u32; 26] = [
            30, 48, 46, 32, 18, 33, 34, 35, 23, 36, 37, 38, 50, 49, 24, 25, 16, 19, 31, 20, 22, 47,
            17, 45, 21, 44,
        ];
        let index = letter.bytes().next()?.checked_sub(b'A')?;
        return LETTERS.get(usize::from(index)).copied();
    }
    if let Some(digit) = code.strip_prefix("Digit").filter(|rest| rest.len() == 1) {
        return match digit.bytes().next()? {
            b'0' => Some(11),
            d @ b'1'..=b'9' => Some(u32::from(d - b'1') + 2),
            _ => None,
        };
    }
    if let Some(digit) = code.strip_prefix("Numpad").filter(|rest| rest.len() == 1) {
        const PAD: [u32; 10] = [82, 79, 80, 81, 75, 76, 77, 71, 72, 73];
        let index = digit.bytes().next()?.checked_sub(b'0')?;
        return PAD.get(usize::from(index)).copied();
    }
    if let Some(number) = code
        .strip_prefix('F')
        .and_then(|rest| rest.parse::<u32>().ok())
    {
        return match number {
            1..=10 => Some(58 + number),
            11 => Some(87),
            12 => Some(88),
            13..=24 => Some(170 + number),
            _ => None,
        };
    }
    Some(match code {
        "Escape" => 1,
        "Minus" => 12,
        "Equal" => 13,
        "Backspace" => 14,
        "Tab" => 15,
        "BracketLeft" => 26,
        "BracketRight" => 27,
        "Enter" => 28,
        "ControlLeft" => 29,
        "Semicolon" => 39,
        "Quote" => 40,
        "Backquote" => 41,
        "ShiftLeft" => 42,
        "Backslash" => 43,
        "Comma" => 51,
        "Period" => 52,
        "Slash" => 53,
        "ShiftRight" => 54,
        "NumpadMultiply" | "NumpadStar" => 55,
        "AltLeft" => 56,
        "Space" => 57,
        "CapsLock" => 58,
        "NumLock" => 69,
        "ScrollLock" => 70,
        "NumpadSubtract" => 74,
        "NumpadAdd" => 78,
        "NumpadDecimal" => 83,
        "Lang5" | "ZenkakuHankaku" => 85,
        "IntlBackslash" => 86,
        "IntlRo" => 89,
        "Lang3" | "Katakana" => 90,
        "Lang4" | "Hiragana" => 91,
        "Convert" => 92,
        "KanaMode" => 93,
        "NonConvert" => 94,
        "NumpadEnter" => 96,
        "ControlRight" => 97,
        "NumpadDivide" => 98,
        "PrintScreen" => 99,
        "AltRight" => 100,
        "Home" => 102,
        "ArrowUp" => 103,
        "PageUp" => 104,
        "ArrowLeft" => 105,
        "ArrowRight" => 106,
        "End" => 107,
        "ArrowDown" => 108,
        "PageDown" => 109,
        "Insert" => 110,
        "Delete" => 111,
        "AudioVolumeMute" => 113,
        "AudioVolumeDown" => 114,
        "AudioVolumeUp" => 115,
        "Power" => 116,
        "NumpadEqual" => 117,
        "Pause" => 119,
        "NumpadComma" => 121,
        "Lang1" => 122,
        "Lang2" => 123,
        "IntlYen" => 124,
        "MetaLeft" => 125,
        "MetaRight" => 126,
        "ContextMenu" => 127,
        "BrowserStop" => 128,
        "Again" => 129,
        "Props" => 130,
        "Undo" => 131,
        "Copy" => 133,
        "Open" => 134,
        "Paste" => 135,
        "Find" => 136,
        "Cut" => 137,
        "Help" => 138,
        "Sleep" => 142,
        "WakeUp" => 143,
        "LaunchMail" => 155,
        "BrowserFavorites" => 156,
        "BrowserBack" => 158,
        "BrowserForward" => 159,
        "Eject" => 161,
        "MediaTrackNext" => 163,
        "MediaPlayPause" => 164,
        "MediaTrackPrevious" => 165,
        "MediaStop" => 166,
        "MediaRecord" => 167,
        "MediaRewind" => 168,
        "BrowserHome" => 172,
        "BrowserRefresh" => 173,
        "NumpadParenLeft" => 179,
        "NumpadParenRight" => 180,
        "MediaPlay" => 200,
        "MediaPause" => 201,
        "MediaFastForward" => 208,
        "BrowserSearch" => 217,
        "BrightnessDown" => 224,
        "BrightnessUp" => 225,
        "MediaSelect" => 226,
        "MailSend" => 231,
        "MailReply" => 232,
        "MailForward" => 233,
        _ => return None,
    })
}

/// The modifiers the held keys press.
pub(crate) fn modifiers(held: &[u32]) -> u32 {
    held.iter().fold(0, |mask, code| {
        mask | match code {
            42 | 54 => SHIFT,
            29 | 97 => CONTROL,
            56 | 100 => ALT,
            125 | 126 => SUPER,
            _ => 0,
        }
    })
}

/// The lock state a key press shows the viewer has: a letter's case gives Caps Lock,
/// a keypad key's digit or arrow gives Num Lock. Other keys say nothing about them.
pub(crate) fn locks_for(code: &str, key: &str, depressed: u32, locked: u32) -> u32 {
    let mut chars = key.chars();
    let single = match (chars.next(), chars.next()) {
        (Some(character), None) => Some(character),
        _ => None,
    };
    if code.len() == 4 && code.starts_with("Key") {
        if let Some(letter) = single.filter(|c| c.is_ascii_alphabetic()) {
            let caps = letter.is_ascii_uppercase() != (depressed & SHIFT != 0);
            return if caps {
                locked | CAPS_LOCK
            } else {
                locked & !CAPS_LOCK
            };
        }
    }
    let keypad = code.len() == 7 && code.starts_with("Numpad") || code == "NumpadDecimal";
    if keypad {
        let number = single.is_some_and(|c| c.is_ascii_digit() || c == '.' || c == ',');
        return if number {
            locked | NUM_LOCK
        } else {
            locked & !NUM_LOCK
        };
    }
    locked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_have_their_linux_codes() {
        let pairs = [
            ("KeyA", 30),
            ("KeyQ", 16),
            ("KeyZ", 44),
            ("KeyM", 50),
            ("KeyP", 25),
            ("Digit1", 2),
            ("Digit9", 10),
            ("Digit0", 11),
            ("Numpad0", 82),
            ("Numpad7", 71),
            ("F1", 59),
            ("F10", 68),
            ("F11", 87),
            ("F12", 88),
            ("F13", 183),
            ("F24", 194),
            ("Escape", 1),
            ("Enter", 28),
            ("Space", 57),
            ("Backspace", 14),
            ("Tab", 15),
            ("ArrowLeft", 105),
            ("ArrowRight", 106),
            ("ArrowUp", 103),
            ("ArrowDown", 108),
            ("ShiftLeft", 42),
            ("ShiftRight", 54),
            ("ControlLeft", 29),
            ("ControlRight", 97),
            ("AltLeft", 56),
            ("AltRight", 100),
            ("MetaLeft", 125),
            ("Delete", 111),
            ("Home", 102),
            ("End", 107),
            ("PageUp", 104),
            ("PageDown", 109),
        ];
        for (code, linux) in pairs {
            assert_eq!(evdev(code), Some(linux), "{code}");
        }
        for code in [
            "Fn", "FnLock", "F25", "Key", "KeyAB", "Numpad", "Digit10", "Hyper",
        ] {
            assert_eq!(evdev(code), None, "{code}");
        }
    }

    #[test]
    fn every_key_has_its_own_code() {
        let mut seen = std::collections::HashMap::new();
        let letters = ('A'..='Z').map(|c| format!("Key{c}"));
        let digits = ('0'..='9').flat_map(|c| [format!("Digit{c}"), format!("Numpad{c}")]);
        let functions = (1..=24).map(|n| format!("F{n}"));
        for code in letters.chain(digits).chain(functions) {
            let linux = evdev(&code).unwrap();
            assert!(
                seen.insert(linux, code.clone()).is_none(),
                "{code} repeats {linux}"
            );
        }
    }

    #[test]
    fn modifiers_come_from_both_sides() {
        assert_eq!(modifiers(&[42, 97]), SHIFT | CONTROL);
        assert_eq!(modifiers(&[100, 126, 30]), ALT | SUPER);
        assert_eq!(modifiers(&[]), 0);
    }

    #[test]
    fn locks_follow_what_the_key_typed() {
        assert_eq!(locks_for("KeyA", "A", 0, 0), CAPS_LOCK);
        assert_eq!(locks_for("KeyA", "A", SHIFT, CAPS_LOCK), 0);
        assert_eq!(locks_for("KeyA", "a", SHIFT, 0), CAPS_LOCK);
        assert_eq!(locks_for("Numpad1", "1", 0, 0), NUM_LOCK);
        assert_eq!(
            locks_for("Numpad1", "End", 0, NUM_LOCK | CAPS_LOCK),
            CAPS_LOCK
        );
        assert_eq!(locks_for("NumpadDecimal", ".", 0, 0), NUM_LOCK);
        assert_eq!(locks_for("Digit1", "!", SHIFT, CAPS_LOCK), CAPS_LOCK);
        // A non-Latin letter says nothing about Caps Lock.
        assert_eq!(locks_for("KeyA", "ф", 0, CAPS_LOCK), CAPS_LOCK);
    }
}
