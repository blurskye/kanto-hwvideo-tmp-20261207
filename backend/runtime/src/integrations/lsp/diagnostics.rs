//! One document per process: publishDiagnostics is a full replacement, so a
//! single latest, version-matched report is the bounded notification queue.
//! Unrelated notifications never consume a request response or evict this slot.
use super::positions::{Encoding, Lines};
use anyhow::{ensure, Context, Result};
use kanto_contracts::projects::language::*;
use serde_json::Value;

#[derive(Default)]
pub(super) struct Inbox {
    document: Option<(String, i32)>,
    latest: Option<Value>,
    unversioned: bool,
}
impl Inbox {
    pub fn track(&mut self, uri: &str, version: i32) {
        self.document = Some((uri.into(), version));
        self.latest = None;
        self.unversioned = false;
    }
    pub fn clear(&mut self) {
        *self = Self::default();
    }
    pub fn publish(&mut self, params: &Value) -> Result<()> {
        let Some((uri, version)) = &self.document else {
            return Ok(());
        };
        // Never export foreign URIs or content, nor let foreign notifications
        // overwrite the retained current report.
        if params.get("uri").and_then(Value::as_str) != Some(uri.as_str()) {
            return Ok(());
        }
        match params.get("version") {
            None | Some(Value::Null) => {
                self.latest = None;
                self.unversioned = true;
                return Ok(());
            }
            Some(value) => {
                let value = value
                    .as_i64()
                    .context("Malformed published diagnostic version.")?;
                if value != i64::from(*version) {
                    return Ok(());
                }
            }
        }
        ensure!(
            params.get("diagnostics").is_some_and(Value::is_array),
            "Malformed published diagnostics."
        );
        self.unversioned = false;
        self.latest = Some(params["diagnostics"].clone());
        Ok(())
    }
    pub fn current(&self) -> Option<LanguagePush> {
        self.latest
            .as_ref()
            .map(|items| LanguagePush::Report(items.clone()))
            .or_else(|| self.unversioned.then_some(LanguagePush::Unversioned))
    }
}
pub(super) enum LanguagePush {
    Report(Value),
    Unversioned,
}

pub(super) fn parse(
    encoding: Encoding,
    text: &str,
    value: &Value,
) -> Result<Vec<LanguageDiagnostic>> {
    let values = value.as_array().context("Invalid diagnostic items.")?;
    ensure!(values.len() <= 1024, "Diagnostic result limit exceeded.");
    let lines = Lines::new(text);
    values
        .iter()
        .map(|value| {
            let severity = match value.get("severity") {
                None => None,
                Some(value) => Some(
                    value
                        .as_u64()
                        .filter(|value| (1..=4).contains(value))
                        .context("Invalid diagnostic severity.")? as u8,
                ),
            };
            let code = match value.get("code") {
                None => None,
                Some(Value::String(code)) => {
                    ensure!(code.len() <= 4096, "Diagnostic code exceeds limit.");
                    Some(code.clone())
                }
                Some(Value::Number(code)) if code.is_i64() || code.is_u64() => {
                    Some(code.to_string())
                }
                _ => anyhow::bail!("Invalid diagnostic code."),
            };
            Ok(LanguageDiagnostic {
                range: lines.range(encoding, &value["range"])?,
                severity,
                message: super::session::string(value, "message")?,
                source: super::session::optional_string(value, "source")?,
                code,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn inbox_is_versioned_bounded_and_foreign_messages_do_not_replace_it() {
        let mut inbox = Inbox::default();
        inbox.track("file:///project/main.rs", 2);
        for (uri, version) in [
            ("file:///secret", 2),
            ("file:///project/main.rs", 1),
            ("file:///project/main.rs", 3),
        ] {
            inbox
                .publish(&json!({"uri":uri,"version":version,"diagnostics":[]}))
                .unwrap();
            assert!(inbox.current().is_none());
        }
        inbox
            .publish(&json!({"uri":"file:///project/main.rs","diagnostics":[]}))
            .unwrap();
        assert!(matches!(inbox.current(), Some(LanguagePush::Unversioned)));
        for _ in 0..1000 {
            inbox
                .publish(&json!({"uri":"file:///project/main.rs","version":2,"diagnostics":[]}))
                .unwrap();
        }
        assert!(matches!(inbox.current(), Some(LanguagePush::Report(value)) if value == json!([])));
        inbox
            .publish(&json!({"uri":"file:///project/main.rs","diagnostics":[]}))
            .unwrap();
        assert!(matches!(inbox.current(), Some(LanguagePush::Unversioned)));
        inbox.track("file:///project/main.rs", 3);
        assert!(inbox.current().is_none());
        inbox.clear();
        inbox
            .publish(&json!({"uri":"file:///project/main.rs","version":3,"diagnostics":[]}))
            .unwrap();
        assert!(inbox.current().is_none());
    }
    #[test]
    fn diagnostics_decode_exact_unicode_and_reject_malformed_results() {
        for (encoding, end) in [
            (Encoding::Utf8, 6),
            (Encoding::Utf16, 3),
            (Encoding::Utf32, 2),
        ] {
            let items = json!([{"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":end}},"message":"exact\nmessage","severity":2,"source":"fixture","code":42}]);
            let result = parse(encoding, "é🙂", &items).unwrap();
            assert_eq!(result[0].range, ByteRange { start: 0, end: 6 });
            assert_eq!(result[0].code.as_deref(), Some("42"));
            let mut bad = items.clone();
            bad[0]["range"]["end"]["character"] = json!(2147483647);
            assert_eq!(parse(encoding, "é🙂", &bad).unwrap()[0].range.end, 6);
            bad[0]["range"]["end"]["line"] = json!(99);
            assert!(parse(encoding, "é🙂", &bad).is_err());
            let mut bad = items;
            bad[0]["severity"] = json!(5);
            assert!(parse(encoding, "é🙂", &bad).is_err());
        }
        assert!(parse(Encoding::Utf16, "", &Value::Null).is_err());
        assert!(parse(Encoding::Utf16, "", &json!([])).unwrap().is_empty());
    }
}
