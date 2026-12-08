//! Inline summaries of known result shapes. Inspection keeps the exact data.
use super::K;
use serde_json::Value;

const OUTPUT: &str = "i show full output";

pub(super) fn rows(kind: K, raw: &str) -> Vec<String> {
    if let Ok(value @ (Value::Object(_) | Value::Array(_))) = serde_json::from_str(raw) {
        let mut lines = Vec::new();
        summarize(kind, &value, &mut lines);
        if lines.is_empty() || lines.len() >= 512 {
            lines.truncate(512);
            lines.push(OUTPUT.into());
        }
        return lines;
    }
    let first = raw.trim_start().lines().next().unwrap_or("");
    if first.starts_with(['{', '[']) && serde_json::from_str::<Value>(first).is_err() {
        return vec![OUTPUT.into()];
    }
    let mut lines = Vec::new();
    for line in raw.split('\n') {
        if let Ok(value @ (Value::Object(_) | Value::Array(_))) = serde_json::from_str(line) {
            let before = lines.len();
            summarize(kind, &value, &mut lines);
            if lines.len() == before && !lines.iter().any(|line| line == OUTPUT) {
                lines.push(OUTPUT.into());
            }
        } else if line.trim_start().starts_with(['{', '[']) {
            if !lines.iter().any(|line| line == OUTPUT) {
                lines.push(OUTPUT.into());
            }
        } else {
            lines.push(line.into());
        }
    }
    lines
}

fn summarize(kind: K, value: &Value, lines: &mut Vec<String>) {
    let search_row = |v: &Value| {
        let path = v.get("path")?.as_str()?;
        let line = v.get("line")?.as_u64()?;
        let text = v.get("text")?.as_str()?;
        Some(format!("{path}:{line}  {text}"))
    };
    let remaining = 512usize.saturating_sub(lines.len());
    match kind {
        K::Search => {
            if let Some(matches) = value.get("matches").unwrap_or(value).as_array() {
                lines.extend(matches.iter().take(remaining).filter_map(search_row));
            } else if let Some(row) = search_row(value).filter(|_| remaining > 0) {
                lines.push(row);
            }
        }
        K::List => {
            if let Some(entries) = value.get("entries").unwrap_or(value).as_array() {
                lines.extend(entries.iter().take(remaining).filter_map(|entry| {
                    entry
                        .as_str()
                        .or_else(|| entry.get("path")?.as_str())
                        .map(str::to_owned)
                }));
            }
        }
        K::Delegate => {
            if let Some(summary) = value
                .get("summary")
                .and_then(Value::as_str)
                .filter(|_| remaining > 0)
            {
                lines.push(summary.into());
            }
        }
        _ => {}
    }
}
