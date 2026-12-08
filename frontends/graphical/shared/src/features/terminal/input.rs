use kanto_contracts::projects::terminal::TerminalModes;
use kanto_frontend_shared::terminal::{Key, KeyName};

/// The engine's key for a DOM key press: its key value and its physical code. Keypad keys are the
/// keypad's own keys only while the program asks for application keypad mode, and they ignore
/// modifiers. The engine turns the key into the bytes a shell reads.
pub(super) fn terminal_key(
    key: &str,
    code: &str,
    ctrl: bool,
    alt: bool,
    shift: bool,
    modes: TerminalModes,
) -> Option<Key> {
    if modes.application_keypad {
        if let Some(name) = keypad_name(code) {
            return Some(Key {
                name,
                ctrl: false,
                alt: false,
                shift: false,
                keypad: true,
            });
        }
    }
    let name = named_key(key).or_else(|| {
        let mut chars = key.chars();
        let c = chars.next()?;
        chars.next().is_none().then_some(KeyName::Char(c))
    })?;
    Some(Key {
        name,
        ctrl,
        alt,
        shift,
        keypad: false,
    })
}

/// The key a DOM key value names, for keys that are not characters.
fn named_key(key: &str) -> Option<KeyName> {
    Some(match key {
        "ArrowUp" => KeyName::Up,
        "ArrowDown" => KeyName::Down,
        "ArrowLeft" => KeyName::Left,
        "ArrowRight" => KeyName::Right,
        "Home" => KeyName::Home,
        "End" => KeyName::End,
        "Insert" => KeyName::Insert,
        "Delete" => KeyName::Delete,
        "PageUp" => KeyName::PageUp,
        "PageDown" => KeyName::PageDown,
        "Enter" => KeyName::Enter,
        "Backspace" => KeyName::Backspace,
        "Tab" => KeyName::Tab,
        "Escape" => KeyName::Escape,
        _ => {
            let number = key.strip_prefix('F')?.parse::<u8>().ok()?;
            return (1..=12)
                .contains(&number)
                .then_some(KeyName::Function(number));
        }
    })
}

/// The keypad key a physical numpad code names.
fn keypad_name(code: &str) -> Option<KeyName> {
    Some(match code {
        "Numpad0" => KeyName::Char('0'),
        "Numpad1" => KeyName::Char('1'),
        "Numpad2" => KeyName::Char('2'),
        "Numpad3" => KeyName::Char('3'),
        "Numpad4" => KeyName::Char('4'),
        "Numpad5" => KeyName::Char('5'),
        "Numpad6" => KeyName::Char('6'),
        "Numpad7" => KeyName::Char('7'),
        "Numpad8" => KeyName::Char('8'),
        "Numpad9" => KeyName::Char('9'),
        "NumpadDecimal" => KeyName::Char('.'),
        "NumpadAdd" => KeyName::Char('+'),
        "NumpadSubtract" => KeyName::Char('-'),
        "NumpadMultiply" => KeyName::Char('*'),
        "NumpadDivide" => KeyName::Char('/'),
        "NumpadComma" => KeyName::Char(','),
        "NumpadEqual" => KeyName::Char('='),
        "NumpadEnter" => KeyName::Enter,
        _ => return None,
    })
}

/// Dioxus diffs controlled values. Keeping the native sink's acknowledged
/// scratch value avoids resending an accumulated prefix when setting an already
/// empty value would produce no DOM patch. Coordinates are UTF-8 boundaries.
pub(super) fn scratch_delta(before: &str, after: &str) -> String {
    let prefix: usize = before
        .chars()
        .zip(after.chars())
        .take_while(|(a, b)| a == b)
        .map(|(c, _)| c.len_utf8())
        .sum();
    let old = &before[prefix..];
    let new = &after[prefix..];
    // The PTY cursor is at the end, not at the native editor's replacement.
    // Erase and retype the whole changed tail, including any common suffix.
    let deleted = old.chars().count();
    format!("{}{}", "\x7f".repeat(deleted), new)
}
#[cfg(test)]
mod tests {
    use super::*;
    use kanto_frontend_shared::terminal::encode_key;

    /// The bytes a DOM key press sends in `modes`, or None when it sends none.
    fn bytes(key: &str, code: &str, ctrl: bool, modes: TerminalModes) -> Option<String> {
        terminal_key(key, code, ctrl, false, false, modes).and_then(|key| encode_key(key, modes))
    }

    #[test]
    fn keyboard_respects_application_modes_and_text_is_not_double_sent() {
        let mut modes = TerminalModes::default();
        assert_eq!(bytes("界", "", false, modes), Some("界".into()));
        assert_eq!(bytes("c", "KeyC", true, modes), Some("\x03".into()));
        assert_eq!(
            bytes("ArrowUp", "ArrowUp", false, modes),
            Some("\x1b[A".into())
        );
        modes.application_cursor = true;
        assert_eq!(
            bytes("ArrowUp", "ArrowUp", false, modes),
            Some("\x1bOA".into())
        );
        assert_eq!(
            bytes("ArrowUp", "ArrowUp", true, modes),
            Some("\x1b[1;5A".into())
        );
        modes.application_keypad = true;
        assert_eq!(bytes("1", "Numpad1", false, modes), Some("\x1bOq".into()));
    }

    #[test]
    fn accumulated_native_paste_soft_keyboard_and_ime_values_do_not_replay_prefix() {
        assert_eq!(scratch_delta("", "界"), "界");
        assert_eq!(scratch_delta("界", "界界"), "界");
        assert_eq!(scratch_delta("abc", "abc"), "");
        assert_eq!(scratch_delta("abc", "ab"), "\x7f");
        assert_eq!(scratch_delta("a界c", "a語c"), "\x7f\x7f語c");
        for (before, after) in [("abc", "axc"), ("a界c", "a語c"), ("abc", "ac")] {
            let mut line = before.to_owned();
            for ch in scratch_delta(before, after).chars() {
                if ch == '\x7f' {
                    line.pop();
                } else {
                    line.push(ch);
                }
            }
            assert_eq!(line, after);
        }
    }
}
