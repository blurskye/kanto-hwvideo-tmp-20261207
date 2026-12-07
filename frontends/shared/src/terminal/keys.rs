//! Key presses as terminal input. A frontend turns its own key events into a [`Key`], and
//! [`encode_key`] gives the xterm-compatible bytes a shell reads for it, given the modes the
//! screen reports.

use kanto_contracts::projects::terminal::{TerminalModes, MAX_INPUT_BYTES};

/// A key press, as a terminal sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Key {
    pub name: KeyName,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    /// The key is on the keypad. Programs in keypad mode read it as their own keys.
    pub keypad: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyName {
    Char(char),
    Enter,
    Tab,
    Backspace,
    Escape,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Insert,
    Delete,
    /// Function keys, F1 to F12.
    Function(u8),
}

/// The bytes a key press sends, or None when the key has none.
pub fn encode_key(key: Key, modes: TerminalModes) -> Option<String> {
    let modifier = 1 + u8::from(key.shift) + 2 * u8::from(key.alt) + 4 * u8::from(key.ctrl);
    let cursor = |suffix: char| {
        if modifier > 1 {
            format!("\x1b[1;{modifier}{suffix}")
        } else if modes.application_cursor {
            format!("\x1bO{suffix}")
        } else {
            format!("\x1b[{suffix}")
        }
    };
    let tilde = |number: u8| {
        if modifier > 1 {
            format!("\x1b[{number};{modifier}~")
        } else {
            format!("\x1b[{number}~")
        }
    };
    let text = match key.name {
        KeyName::Up => return Some(cursor('A')),
        KeyName::Down => return Some(cursor('B')),
        KeyName::Right => return Some(cursor('C')),
        KeyName::Left => return Some(cursor('D')),
        KeyName::Home => return Some(cursor('H')),
        KeyName::End => return Some(cursor('F')),
        KeyName::Insert => return Some(tilde(2)),
        KeyName::Delete => return Some(tilde(3)),
        KeyName::PageUp => return Some(tilde(5)),
        KeyName::PageDown => return Some(tilde(6)),
        KeyName::Function(number @ 1..=4) => {
            let suffix = (b'P' + number - 1) as char;
            return Some(if modifier > 1 {
                format!("\x1b[1;{modifier}{suffix}")
            } else {
                format!("\x1bO{suffix}")
            });
        }
        KeyName::Function(number @ 5..=12) => {
            return Some(tilde(
                [15, 17, 18, 19, 20, 21, 23, 24][usize::from(number - 5)],
            ))
        }
        KeyName::Function(_) => return None,
        KeyName::Tab if key.shift => return Some("\x1b[Z".into()),
        KeyName::Tab => "\t".into(),
        KeyName::Escape => "\x1b".into(),
        KeyName::Enter if modes.application_keypad && key.keypad => return Some("\x1bOM".into()),
        KeyName::Enter => "\r".into(),
        KeyName::Backspace => "\x7f".into(),
        KeyName::Char(c) if key.ctrl => {
            let c = c.to_ascii_lowercase();
            let byte = match c {
                'a'..='z' => c as u8 - b'a' + 1,
                ' ' | '@' | '2' => 0,
                '[' | '3' => 27,
                '\\' | '4' => 28,
                ']' | '5' => 29,
                '^' | '6' => 30,
                '_' | '7' => 31,
                '?' | '8' => 127,
                _ => return None,
            };
            (byte as char).to_string()
        }
        KeyName::Char(c) if !c.is_control() => {
            if modes.application_keypad && key.keypad {
                let suffix = match c {
                    '0'..='9' => (b'p' + c as u8 - b'0') as char,
                    '.' => 'n',
                    '+' => 'k',
                    '-' => 'm',
                    '*' => 'j',
                    '/' => 'o',
                    ',' => 'l',
                    '=' => 'X',
                    _ => return None,
                };
                return Some(format!("\x1bO{suffix}"));
            }
            c.to_string()
        }
        KeyName::Char(_) => return None,
    };
    Some(if key.alt { format!("\x1b{text}") } else { text })
}

/// Whether text may be pasted. It must be non-empty, within the runtime's input limit, and free of
/// escape characters, which could end the paste early.
pub fn valid_paste(text: &str) -> bool {
    !text.is_empty() && text.len() <= MAX_INPUT_BYTES && !text.contains('\x1b')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(name: KeyName) -> Key {
        Key {
            name,
            ctrl: false,
            alt: false,
            shift: false,
            keypad: false,
        }
    }

    #[test]
    fn cursor_keys_follow_the_application_mode_and_modifiers() {
        let plain = TerminalModes::default();
        let application = TerminalModes {
            application_cursor: true,
            ..TerminalModes::default()
        };
        assert_eq!(
            encode_key(key(KeyName::Up), plain).as_deref(),
            Some("\x1b[A")
        );
        assert_eq!(
            encode_key(key(KeyName::Up), application).as_deref(),
            Some("\x1bOA")
        );
        assert_eq!(
            encode_key(
                Key {
                    shift: true,
                    ..key(KeyName::Up)
                },
                application
            )
            .as_deref(),
            Some("\x1b[1;2A")
        );
    }

    #[test]
    fn control_letters_alt_prefixes_and_typed_text_are_exact() {
        let plain = TerminalModes::default();
        let control_c = Key {
            ctrl: true,
            ..key(KeyName::Char('c'))
        };
        assert_eq!(encode_key(control_c, plain).as_deref(), Some("\x03"));
        let alt_x = Key {
            alt: true,
            ..key(KeyName::Char('x'))
        };
        assert_eq!(encode_key(alt_x, plain).as_deref(), Some("\x1bx"));
        assert_eq!(
            encode_key(key(KeyName::Char('é')), plain).as_deref(),
            Some("é")
        );
    }

    #[test]
    fn shift_tab_is_back_tab_and_keypad_enter_follows_the_keypad_mode() {
        let plain = TerminalModes::default();
        let keypad = TerminalModes {
            application_keypad: true,
            ..TerminalModes::default()
        };
        let shift_tab = Key {
            shift: true,
            ..key(KeyName::Tab)
        };
        assert_eq!(encode_key(shift_tab, plain).as_deref(), Some("\x1b[Z"));
        let keypad_enter = Key {
            keypad: true,
            ..key(KeyName::Enter)
        };
        assert_eq!(encode_key(keypad_enter, keypad).as_deref(), Some("\x1bOM"));
        assert_eq!(encode_key(keypad_enter, plain).as_deref(), Some("\r"));
    }

    #[test]
    fn a_paste_with_an_escape_character_or_no_text_is_refused() {
        assert!(valid_paste("line\nnext"));
        assert!(!valid_paste("\x1b[201~"));
        assert!(!valid_paste(""));
    }
}
