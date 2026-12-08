//! Typing text the US keyboard has no key for, the way wtype does: by key symbol.
//!
//! The display's keyboard sends key codes, and the browser reads what each key types from
//! the keyboard's keymap, the US one. For committed text (an input method's result, a dead
//! key's letter, a character of another layout) the keyboard uploads the US keymap with
//! extra keys, one per character, each typing that character's Unicode key symbol
//! (`U00E9` for é). The US keys keep their places, so physical keys work on and nothing is
//! put back afterwards, and a character keeps its key for later text: a keymap goes up only
//! when text brings a character that has no key yet. The keymap is complete text; nothing
//! comes from the machine's XKB data.

/// A standard US keyboard, compiled by `xkbcli compile-keymap --rules evdev --model pc105
/// --layout us`. The browser reads its key symbols from it.
pub(crate) const US: &str = include_str!("../keymap/us.xkb");
/// The Linux key code of the first text key.
pub(crate) const FIRST_TEXT_KEY: u32 = 702;
/// Text keys at most. When they run out they start over with the text being typed.
pub(crate) const TEXT_KEYS: usize = 256;
/// An xkb key code is the Linux one plus 8.
const XKB_OFFSET: u32 = 8;
/// The US keymap's highest key code, which the text keys raise.
const US_MAXIMUM: &str = "\tmaximum = 709;";

// The text keys are above every US key, and above the X11 key codes the browser gives a
// DOM code (0xE1 and below), so the page sees their character alone. xkb takes key codes
// up to 4095.
const _: () = assert!(FIRST_TEXT_KEY + XKB_OFFSET > 709);
const _: () = assert!(FIRST_TEXT_KEY + XKB_OFFSET > 0xe1);
const _: () = assert!(FIRST_TEXT_KEY + XKB_OFFSET + TEXT_KEYS as u32 - 1 <= 0xfff);

/// The key symbol of a character: its Unicode code point. xkb makes the ones below U+0100
/// their Latin-1 symbols and the others 0x1000000 plus the code point.
fn keysym(character: char) -> String {
    format!("U{:04X}", u32::from(character))
}

/// The xkb key code of text key `index`.
fn xkb_code(index: usize) -> u32 {
    FIRST_TEXT_KEY + XKB_OFFSET + index as u32
}

/// The US keymap with a text key for each of `characters`, in order: the first types the
/// first character, and so on. The US keymap alone when there are none.
pub(crate) fn keymap(characters: &[char]) -> String {
    let characters = &characters[..characters.len().min(TEXT_KEYS)];
    let Some((keycodes_end, symbols_end)) = places().filter(|_| !characters.is_empty()) else {
        return US.to_owned();
    };
    let mut codes = String::new();
    let mut keys = String::new();
    for (index, character) in characters.iter().enumerate() {
        // Key names are four characters, as xkb key names are.
        codes.push_str(&format!("\t<T{index:03}> = {};\n", xkb_code(index)));
        keys.push_str(&format!(
            "\tkey <T{index:03}> {{ [ {} ] }};\n",
            keysym(*character)
        ));
    }
    let maximum = format!("\tmaximum = {};", xkb_code(characters.len() - 1));
    let mut text = String::with_capacity(US.len() + codes.len() + keys.len());
    text.push_str(&US[..keycodes_end].replacen(US_MAXIMUM, &maximum, 1));
    text.push_str(&codes);
    text.push_str(&US[keycodes_end..symbols_end]);
    text.push_str(&keys);
    text.push_str(&US[symbols_end..]);
    text
}

/// Where the US keymap's key code and key symbol sections end: the start of each one's
/// closing line.
fn places() -> Option<(usize, usize)> {
    let keycodes = US.find("\n};")? + 1;
    let keymap = US.trim_end().rfind("\n};")?;
    let symbols = US[..keymap].rfind("\n};")? + 1;
    (US[..keycodes].contains(US_MAXIMUM) && keycodes < symbols).then_some((keycodes, symbols))
}

/// The characters the keyboard's keymap has text keys for, in key order.
#[derive(Debug, Default)]
pub(crate) struct TextKeys {
    characters: Vec<char>,
}

impl TextKeys {
    /// Gives every character of `text` a key. The keymap to upload when that takes new
    /// keys; None when every character has one already. When the keys run out they start
    /// over with this text's characters alone.
    pub(crate) fn add(&mut self, text: &str) -> Option<String> {
        let mut new = Vec::new();
        for character in text.chars() {
            if !self.characters.contains(&character) && !new.contains(&character) {
                new.push(character);
            }
        }
        if new.is_empty() {
            return None;
        }
        if self.characters.len() + new.len() > TEXT_KEYS {
            self.characters.clear();
            for character in text.chars() {
                if !self.characters.contains(&character) {
                    self.characters.push(character);
                }
            }
        } else {
            self.characters.extend(new);
        }
        self.characters.truncate(TEXT_KEYS);
        Some(keymap(&self.characters))
    }

    /// The Linux key code that types `character`, once [`add`](Self::add) gave it a key.
    pub(crate) fn code(&self, character: char) -> Option<u32> {
        let index = self.characters.iter().position(|held| *held == character)?;
        Some(FIRST_TEXT_KEY + index as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A section of a keymap, up to its closing line.
    fn section<'a>(keymap: &'a str, name: &str) -> &'a str {
        let start = keymap.find(name).unwrap();
        let end = start + keymap[start..].find("\n};").unwrap();
        &keymap[start..end]
    }

    #[test]
    fn no_text_keeps_the_us_keymap() {
        assert!(places().is_some());
        assert_eq!(keymap(&[]), US);
    }

    #[test]
    fn the_us_keys_end_below_the_text_keys() {
        let highest = section(US, "xkb_keycodes")
            .lines()
            .map(str::trim)
            .filter(|line| line.starts_with('<'))
            .filter_map(|line| {
                line.split('=')
                    .nth(1)?
                    .trim()
                    .trim_end_matches(';')
                    .parse::<u32>()
                    .ok()
            })
            .max()
            .unwrap();
        assert!(highest < xkb_code(0), "{highest}");
        assert!(US.contains(US_MAXIMUM));
        assert!(!US.contains("include"));
    }

    #[test]
    fn text_keys_type_their_characters_by_unicode_symbol() {
        let text = keymap(&['é', '日', 'A', ' ']);
        assert!(text.contains("\tmaximum = 713;"));
        assert!(!text.contains(US_MAXIMUM));
        let keycodes = section(&text, "xkb_keycodes");
        assert!(keycodes.contains("\t<T000> = 710;"));
        assert!(keycodes.contains("\t<T003> = 713;"));
        let symbols = section(&text, "xkb_symbols");
        for line in [
            "\tkey <T000> { [ U00E9 ] };",
            "\tkey <T001> { [ U65E5 ] };",
            "\tkey <T002> { [ U0041 ] };",
            "\tkey <T003> { [ U0020 ] };",
        ] {
            assert!(symbols.contains(line), "{line}");
        }
        // Every US section is still whole, and nothing asks for the machine's XKB files.
        for name in ["xkb_types", "xkb_compatibility"] {
            assert_eq!(section(&text, name), section(US, name));
        }
        assert!(symbols.starts_with(section(US, "xkb_symbols")));
        assert!(!text.contains("include"));
        assert!(text.ends_with("};\n"));
    }

    #[test]
    fn key_symbols_are_unicode_code_points() {
        assert_eq!(keysym('é'), "U00E9");
        assert_eq!(keysym('日'), "U65E5");
        assert_eq!(keysym('🙂'), "U1F642");
        assert_eq!(keysym('a'), "U0061");
    }

    #[test]
    fn characters_keep_their_keys_until_the_keys_run_out() {
        let mut keys = TextKeys::default();
        let first = keys.add("é ñ").unwrap();
        assert!(first.contains("U00E9") && first.contains("U00F1") && first.contains("U0020"));
        assert_eq!(keys.code('é'), Some(FIRST_TEXT_KEY));
        assert_eq!(keys.code(' '), Some(FIRST_TEXT_KEY + 1));
        assert_eq!(keys.code('ñ'), Some(FIRST_TEXT_KEY + 2));
        // Characters that have keys need no new keymap.
        assert_eq!(keys.add("ñé"), None);
        // A new one goes after them; the others keep their keys.
        let second = keys.add("ж é").unwrap();
        assert!(second.contains("\tmaximum = 713;"));
        assert_eq!(keys.code('ж'), Some(FIRST_TEXT_KEY + 3));
        assert_eq!(keys.code('é'), Some(FIRST_TEXT_KEY));
        assert_eq!(keys.code('ü'), None);
        // When the keys run out they start over with the new text alone.
        let many: String = (0..TEXT_KEYS as u32)
            .filter_map(|n| char::from_u32(0x4e00 + n))
            .collect();
        assert!(keys.add(&many).is_some());
        assert_eq!(keys.code('é'), None);
        assert_eq!(keys.code('\u{4e00}'), Some(FIRST_TEXT_KEY));
        assert_eq!(keys.code('\u{4eff}'), Some(FIRST_TEXT_KEY + 255));
        assert!(keys.add("ü").is_some());
        assert_eq!(keys.code('ü'), Some(FIRST_TEXT_KEY));
        assert_eq!(keys.code('\u{4e00}'), None);
    }
}
