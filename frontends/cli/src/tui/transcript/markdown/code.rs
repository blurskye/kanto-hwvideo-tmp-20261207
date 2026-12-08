//! Display-only lexer for fenced examples. Fence state checkpoints retain the
//! lexical state at each line, so streaming only reparses the changed tail.
use super::{display_text, style};
use crate::tui::theme::*;
use ratatui::{
    style::Color,
    text::{Line, Span},
};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Language {
    #[default]
    Plain,
    Rust,
    Js,
    Python,
    Go,
    Shell,
    Json,
    Toml,
    Yaml,
}

impl Language {
    pub(super) fn from_label(label: &str) -> Self {
        match label.to_ascii_lowercase().as_str() {
            "rust" | "rs" => Self::Rust,
            "ts" | "typescript" | "js" | "javascript" | "tsx" | "jsx" => Self::Js,
            "py" | "python" => Self::Python,
            "go" | "golang" => Self::Go,
            "sh" | "bash" | "shell" => Self::Shell,
            "json" => Self::Json,
            "toml" => Self::Toml,
            "yaml" | "yml" => Self::Yaml,
            _ => Self::Plain,
        }
    }

    fn keywords(self) -> &'static str {
        match self {
            Self::Plain => "",
            Self::Rust => "as async await break const continue crate dyn else enum extern false fn for if impl in let loop match mod move mut pub ref return self Self static struct super trait true type unsafe use where while",
            Self::Js => "abstract as async await break case catch class const continue debugger declare default delete do else enum export extends false finally for from function if implements import in instanceof interface let new null of private protected public readonly return static super switch this throw true try type typeof undefined var void while yield",
            Self::Python => "and as assert async await break class continue def del elif else except False finally for from global if import in is lambda None nonlocal not or pass raise return True try while with yield",
            Self::Go => "break case chan const continue default defer else fallthrough false for func go goto if import interface map nil package range return select struct switch true type var",
            Self::Shell => "case do done elif else esac export fi for function if in local readonly return select then time until while",
            Self::Json => "true false null",
            Self::Toml => "true false",
            Self::Yaml => "true false null True False Null",
        }
    }
}

#[derive(Clone, Copy, Default)]
pub(super) enum State {
    #[default]
    Normal,
    Comment(usize),
    String(&'static str, bool),
}

fn initial(c: char) -> bool {
    c == '_' || c.is_alphabetic() || c == '$'
}
fn ident(c: char) -> bool {
    initial(c) || c.is_alphanumeric()
}
fn first(s: &str) -> char {
    s.chars().next().expect("nonempty token")
}

fn quote(language: Language, s: &str) -> Option<(&'static str, bool)> {
    let c = first(s);
    if matches!(language, Language::Python | Language::Toml) {
        if s.starts_with("\"\"\"") {
            return Some(("\"\"\"", true));
        }
        if s.starts_with("'''") {
            return Some(("'''", language == Language::Python));
        }
    }
    match c {
        '"' => Some(("\"", true)),
        '\'' if language != Language::Json
            && (language != Language::Rust
                || s[1..].starts_with('\\')
                || s[1..].chars().nth(1) == Some('\'')) =>
        {
            Some((
                "'",
                !matches!(language, Language::Shell | Language::Toml | Language::Yaml),
            ))
        }
        '`' if matches!(language, Language::Js | Language::Go | Language::Shell) => {
            Some(("`", language != Language::Go))
        }
        _ => None,
    }
}

fn comment_end(s: &str, mut depth: usize, nested: bool) -> (usize, State) {
    let mut i = 0;
    while i < s.len() {
        if s[i..].starts_with("*/") {
            i += 2;
            depth -= 1;
            if depth == 0 {
                return (i, State::Normal);
            }
        } else if nested && s[i..].starts_with("/*") {
            i += 2;
            depth += 1;
        } else {
            i += first(&s[i..]).len_utf8();
        }
    }
    (i, State::Comment(depth))
}

fn string_end(s: &str, delimiter: &'static str, escapes: bool) -> (usize, State) {
    let mut i = 0;
    while i < s.len() {
        if s[i..].starts_with(delimiter) {
            return (i + delimiter.len(), State::Normal);
        }
        let c = first(&s[i..]);
        i += c.len_utf8();
        if c == '\\' && escapes && i < s.len() {
            i += first(&s[i..]).len_utf8();
        }
    }
    (i, State::String(delimiter, escapes))
}

fn number(s: &str) -> usize {
    let mut end = 0;
    let mut previous = '\0';
    for c in s.chars() {
        if !(c.is_ascii_alphanumeric()
            || c == '_'
            || c == '.' && !s[end..].starts_with("..")
            || matches!(c, '+' | '-') && (end == 0 || matches!(previous, 'e' | 'E' | 'p' | 'P')))
        {
            break;
        }
        end += c.len_utf8();
        previous = c;
    }
    end
}

pub(super) fn line(raw: &str, lang: Language, state: &mut State, no_color: bool) -> Line<'static> {
    if no_color || lang == Language::Plain {
        return Line::styled(display_text(raw), style(TEXT, no_color));
    }
    let mut runs = Vec::<(usize, Color)>::new();
    let mut start = 0;
    while start < raw.len() {
        let s = &raw[start..];
        let c = first(s);
        let slash = matches!(lang, Language::Rust | Language::Js | Language::Go);
        let hash = matches!(
            lang,
            Language::Python | Language::Shell | Language::Toml | Language::Yaml
        );
        let (length, color) = match *state {
            State::Comment(depth) => {
                let (len, next) = comment_end(s, depth, lang == Language::Rust);
                *state = next;
                (len, SYNTAX_COMMENT)
            }
            State::String(delimiter, escapes) => {
                let (len, next) = string_end(s, delimiter, escapes);
                *state = next;
                (len, SYNTAX_STRING)
            }
            State::Normal if slash && s.starts_with("/*") => {
                let (len, next) = comment_end(&s[2..], 1, lang == Language::Rust);
                *state = next;
                (len + 2, SYNTAX_COMMENT)
            }
            State::Normal if slash && s.starts_with("//") || hash && c == '#' => {
                (s.len(), SYNTAX_COMMENT)
            }
            State::Normal => {
                if let Some((delimiter, escapes)) = quote(lang, s) {
                    let (len, next) = string_end(&s[delimiter.len()..], delimiter, escapes);
                    *state = next;
                    (len + delimiter.len(), SYNTAX_STRING)
                } else if c.is_ascii_digit()
                    || c == '-' && s.as_bytes().get(1).is_some_and(u8::is_ascii_digit)
                {
                    (number(s), SYNTAX_NUMBER)
                } else if initial(c) {
                    let len = s.find(|c: char| !ident(c)).unwrap_or(s.len());
                    let token = &s[..len];
                    let rest = s[len..].trim_start();
                    let color = if lang.keywords().split(' ').any(|word| word == token) {
                        SYNTAX_KEYWORD
                    } else if rest.starts_with('(') {
                        SYNTAX_FUNCTION
                    } else if c.is_uppercase()
                        && matches!(lang, Language::Rust | Language::Js | Language::Go)
                    {
                        SYNTAX_TYPE
                    } else {
                        TEXT
                    };
                    (len, color)
                } else {
                    (c.len_utf8(), TEXT)
                }
            }
        };
        start += length;
        if let Some((end, previous)) = runs.last_mut().filter(|(_, previous)| *previous == color) {
            let _ = previous;
            *end = start;
        } else {
            runs.push((start, color));
        }
    }
    let mut start = 0;
    Line::from(
        runs.into_iter()
            .map(|(end, color)| {
                let span = Span::styled(display_text(&raw[start..end]), style(color, false));
                start = end;
                span
            })
            .collect::<Vec<_>>(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(lang: Language, text: &str, expected: &[Color]) {
        let mut state = State::default();
        let actual: Vec<_> = text
            .split('\n')
            .flat_map(|raw| line(raw, lang, &mut state, false).spans)
            .filter_map(|span| span.style.fg.filter(|color| *color != TEXT))
            .collect();
        assert_eq!(actual, expected);
    }

    #[test]
    fn rust() {
        check(
            Language::Rust,
            "let Thing = make(3); /* a\nb */",
            &[
                SYNTAX_KEYWORD,
                SYNTAX_TYPE,
                SYNTAX_FUNCTION,
                SYNTAX_NUMBER,
                SYNTAX_COMMENT,
                SYNTAX_COMMENT,
            ],
        );
    }
    #[test]
    fn js() {
        check(
            Language::Js,
            "const Example = make(`hi\nthere`);",
            &[
                SYNTAX_KEYWORD,
                SYNTAX_TYPE,
                SYNTAX_FUNCTION,
                SYNTAX_STRING,
                SYNTAX_STRING,
            ],
        );
    }
    #[test]
    fn python() {
        check(
            Language::Python,
            "def greet():\n  '''hello\nworld''' # end",
            &[
                SYNTAX_KEYWORD,
                SYNTAX_FUNCTION,
                SYNTAX_STRING,
                SYNTAX_STRING,
                SYNTAX_COMMENT,
            ],
        );
    }
    #[test]
    fn go() {
        check(
            Language::Go,
            "var Value = run(8) // one",
            &[
                SYNTAX_KEYWORD,
                SYNTAX_TYPE,
                SYNTAX_FUNCTION,
                SYNTAX_NUMBER,
                SYNTAX_COMMENT,
            ],
        );
    }
    #[test]
    fn shell() {
        check(
            Language::Shell,
            "if echo 'hi'; then # one",
            &[
                SYNTAX_KEYWORD,
                SYNTAX_STRING,
                SYNTAX_KEYWORD,
                SYNTAX_COMMENT,
            ],
        );
    }
    #[test]
    fn json() {
        check(
            Language::Json,
            r#"{"yes": true, "delta": -3.5}"#,
            &[SYNTAX_STRING, SYNTAX_KEYWORD, SYNTAX_STRING, SYNTAX_NUMBER],
        );
    }
    #[test]
    fn toml() {
        check(
            Language::Toml,
            "enabled = true # one",
            &[SYNTAX_KEYWORD, SYNTAX_COMMENT],
        );
    }
    #[test]
    fn yaml() {
        check(
            Language::Yaml,
            "ok: false # one",
            &[SYNTAX_KEYWORD, SYNTAX_COMMENT],
        );
    }
}
