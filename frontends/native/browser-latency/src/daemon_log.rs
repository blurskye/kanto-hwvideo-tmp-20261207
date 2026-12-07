//! The daemon's own account of each browser launch, read from its log: a warning on
//! target `kanto_runtime::browser::launch` for each failed step, an info line
//! `browser started` with each step's time, `browser session ended: <reason>`, and the
//! encoder the live picture uses. Reads the plain lines the daemon writes (colours
//! removed) and JSON lines alike.
use serde_json::Value;
use std::collections::BTreeMap;
use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::PathBuf;

/// The target the runtime's launch warnings are on.
pub const LAUNCH_TARGET: &str = "kanto_runtime::browser::launch";
/// The longest stderr tail a report keeps for one failure.
const MAX_DETAIL: usize = 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Line {
    pub level: String,
    pub target: String,
    pub message: String,
    pub fields: BTreeMap<String, String>,
}

impl Line {
    pub fn field(&self, name: &str) -> Option<&str> {
        self.fields.get(name).map(String::as_str)
    }

    /// A failed launch step, as C4 logs it.
    pub fn is_launch_failure(&self) -> bool {
        self.level == "WARN" && self.target == LAUNCH_TARGET
    }

    pub fn is_started(&self) -> bool {
        self.level == "INFO" && self.message.starts_with("browser started")
    }

    /// Why a session ended, when this line says one did.
    pub fn ended(&self) -> Option<&str> {
        let reason = self.message.strip_prefix("browser session ended")?;
        Some(reason.trim_start_matches(':').trim())
    }

    /// The encoder's name and whether it is the video hardware, from "live video encodes
    /// on <name> (hardware|software)".
    pub fn encoder(&self) -> Option<(String, bool)> {
        let rest = self.message.split_once("live video encodes on ")?.1.trim();
        let (name, kind) = rest.rsplit_once(" (")?;
        let hardware = match kind.trim_end_matches(')') {
            "hardware" => true,
            "software" => false,
            _ => return None,
        };
        Some((name.trim().to_owned(), hardware))
    }

    /// What went wrong, in short: the stderr tail when there is one, else the message.
    pub fn detail(&self) -> String {
        let text = ["stderr", "stderr_tail", "tail", "detail", "error"]
            .iter()
            .find_map(|name| self.field(name))
            .unwrap_or(&self.message);
        tail(text, MAX_DETAIL)
    }
}

/// The last `limit` bytes of `text`, cut at a character boundary.
pub fn tail(text: &str, limit: usize) -> String {
    if text.len() <= limit {
        return text.to_owned();
    }
    let mut start = text.len() - limit;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    text[start..].to_owned()
}

/// The daemon's log file, read from a mark onwards. Without a file nothing is found.
pub struct DaemonLog {
    path: Option<PathBuf>,
}

impl DaemonLog {
    pub fn new(path: Option<PathBuf>) -> Self {
        Self { path }
    }

    /// Where the log ends now.
    pub fn mark(&self) -> u64 {
        self.path
            .as_ref()
            .and_then(|path| std::fs::metadata(path).ok())
            .map_or(0, |meta| meta.len())
    }

    /// Every line written since `mark`.
    pub fn since(&self, mark: u64) -> Vec<Line> {
        let Some(path) = &self.path else {
            return Vec::new();
        };
        let Ok(mut file) = std::fs::File::open(path) else {
            return Vec::new();
        };
        let mut bytes = Vec::new();
        if file.seek(SeekFrom::Start(mark)).is_err() || file.read_to_end(&mut bytes).is_err() {
            return Vec::new();
        }
        String::from_utf8_lossy(&bytes)
            .lines()
            .filter_map(parse)
            .collect()
    }
}

/// One log line, plain or JSON; None for lines that are no log record.
pub fn parse(line: &str) -> Option<Line> {
    let line = strip_colours(line);
    let line = line.trim();
    if line.starts_with('{') {
        return parse_json(line);
    }
    parse_plain(line)
}

fn strip_colours(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' && chars.peek() == Some(&'[') {
            chars.next();
            // The parameters run to the final letter.
            for c in chars.by_ref() {
                if c.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

const LEVELS: [&str; 5] = ["ERROR", "WARN", "INFO", "DEBUG", "TRACE"];

/// "<time>  LEVEL span{..}: target: message key=value key=\"quoted value\"".
fn parse_plain(line: &str) -> Option<Line> {
    let mut tokens = split(line).into_iter();
    let level = tokens
        .by_ref()
        .find(|token| LEVELS.contains(&token.as_str()))?;
    let rest: Vec<String> = tokens.collect();
    // The target is the last "path:" before the message; spans before it end in "}:".
    let target_at = rest.iter().position(|token| {
        token.len() > 1
            && token.ends_with(':')
            && token[..token.len() - 1]
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == ':')
    });
    let (target, body) = match target_at {
        Some(at) => (rest[at].trim_end_matches(':').to_owned(), &rest[at + 1..]),
        None => (String::new(), &rest[..]),
    };
    let mut message = Vec::new();
    let mut fields = BTreeMap::new();
    for token in body {
        match field(token) {
            Some((name, value)) => {
                fields.insert(name, value);
            }
            None if fields.is_empty() => message.push(token.clone()),
            None => {}
        }
    }
    Some(Line {
        level,
        target,
        message: message.join(" "),
        fields,
    })
}

/// "name=value" with a plain name; the value is already unquoted.
fn field(token: &str) -> Option<(String, String)> {
    let (name, value) = token.split_once('=')?;
    let plain = !name.is_empty()
        && name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.');
    plain.then(|| (name.to_owned(), value.to_owned()))
}

/// Splits on spaces, keeping each double-quoted part whole and unquoted (Rust's debug
/// quoting: \" \\ \n \t).
fn split(line: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut token = String::new();
    let mut quoted = false;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => quoted = !quoted,
            '\\' if quoted => match chars.next() {
                Some('n') => token.push('\n'),
                Some('t') => token.push('\t'),
                Some(other) => token.push(other),
                None => {}
            },
            c if c.is_whitespace() && !quoted => {
                if !token.is_empty() {
                    tokens.push(std::mem::take(&mut token));
                }
            }
            c => token.push(c),
        }
    }
    if !token.is_empty() {
        tokens.push(token);
    }
    tokens
}

fn parse_json(line: &str) -> Option<Line> {
    let value: Value = serde_json::from_str(line).ok()?;
    let text = |value: &Value| match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    };
    let fields_value = value.get("fields").unwrap_or(&value);
    let mut fields = BTreeMap::new();
    if let Some(map) = fields_value.as_object() {
        for (name, value) in map {
            if name != "message" {
                fields.insert(name.clone(), text(value));
            }
        }
    }
    Some(Line {
        level: value.get("level").map(text)?.to_ascii_uppercase(),
        target: value.get("target").map(text).unwrap_or_default(),
        message: fields_value
            .get("message")
            .or_else(|| value.get("message"))
            .map(text)
            .unwrap_or_default(),
        fields,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_launch_warnings_give_their_fields() {
        let line = "\u{1b}[2m2026-12-07T10:00:00.123456Z\u{1b}[0m \u{1b}[33m WARN\u{1b}[0m \
                    kanto_runtime::browser::launch: browser did not start step=\"engine\" \
                    attempt=2 elapsed_ms=1834 renderer=pixman cause=\"engine_exited\" \
                    stderr=\"line one\\nExiting due to \\\"channel error\\\"\"";
        let line = parse(line).unwrap();
        assert!(line.is_launch_failure());
        assert_eq!(line.message, "browser did not start");
        assert_eq!(line.field("step"), Some("engine"));
        assert_eq!(line.field("attempt"), Some("2"));
        assert_eq!(line.field("renderer"), Some("pixman"));
        assert_eq!(line.field("cause"), Some("engine_exited"));
        assert_eq!(line.detail(), "line one\nExiting due to \"channel error\"");
    }

    #[test]
    fn started_lines_and_spans_before_the_target() {
        let line = parse(
            "2026-12-07T10:00:01Z  INFO open{profile=\"x\"}: kanto_runtime::browser::launch: \
             browser started attempt=1 renderer=vulkan audio_ms=12 helper_ms=40 bidi_ms=900 \
             fit_ms=30 input_ms=5 total_ms=1400",
        )
        .unwrap();
        assert!(line.is_started());
        assert_eq!(line.target, LAUNCH_TARGET);
        assert_eq!(line.field("total_ms"), Some("1400"));
        assert_eq!(line.field("renderer"), Some("vulkan"));
    }

    #[test]
    fn session_ends_and_the_encoder() {
        let ended = parse(
            "2026-12-07T10:00:02Z  WARN kanto_runtime::browser::sessions: browser session ended: \
             the engine exited uptime_s=31",
        )
        .unwrap();
        assert_eq!(ended.ended(), Some("the engine exited"));
        assert_eq!(ended.field("uptime_s"), Some("31"));
        let encoder = parse(
            "2026-12-07T10:00:03Z  INFO kanto_runtime::execution::browser::screen: live video \
             encodes on h264_vaapi (hardware)",
        )
        .unwrap();
        assert_eq!(encoder.encoder(), Some(("h264_vaapi".into(), true)));
        let software =
            parse("x  INFO a: live video encodes on Media Foundation H.264 (software)").unwrap();
        assert_eq!(
            software.encoder(),
            Some(("Media Foundation H.264".into(), false))
        );
    }

    #[test]
    fn json_lines_read_the_same() {
        let line = parse(
            r#"{"timestamp":"t","level":"WARN","target":"kanto_runtime::browser::launch","fields":{"message":"browser did not start","step":"bidi","attempt":1,"cause":"bidi_timeout"}}"#,
        )
        .unwrap();
        assert!(line.is_launch_failure());
        assert_eq!(line.field("step"), Some("bidi"));
        assert_eq!(line.field("attempt"), Some("1"));
        assert_eq!(line.message, "browser did not start");
    }

    #[test]
    fn other_lines_are_skipped_and_tails_stay_whole_characters() {
        assert!(parse("cage: starting compositor").is_none());
        assert_eq!(tail("aé", 1), "");
        assert_eq!(tail("abcdef", 3), "def");
    }

    #[test]
    fn reading_starts_at_the_mark() {
        let dir = std::env::temp_dir().join(format!("kanto-latency-log-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("daemon.log");
        std::fs::write(&path, "x  INFO a: first\n").unwrap();
        let log = DaemonLog::new(Some(path.clone()));
        let mark = log.mark();
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        std::io::Write::write_all(&mut file, b"x  WARN a: second\n").unwrap();
        let lines = log.since(mark);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].message, "second");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
