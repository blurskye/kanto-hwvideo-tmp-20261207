//! Installation-wide matching for text leaving trusted credential consumers.
use aho_corasick::AhoCorasick;
use base64::{engine::general_purpose as b64, Engine};
use std::{
    collections::BTreeMap,
    ops::{Bound, Range},
    sync::{Arc, Mutex, Weak},
};

use crate::storage::db::{Database, Transaction};

pub(crate) const MASK: &str = "[REDACTED]";
const MIN_BYTES: usize = 4;

/// Tracks the exact value read by a consumer until that consumer drops it.
#[derive(Clone, Default)]
pub(crate) struct PinnedSecrets(Arc<Mutex<Vec<(String, Weak<str>)>>>);

impl PinnedSecrets {
    pub(crate) fn pin(&self, name: &str, value: String) -> Arc<str> {
        let value: Arc<str> = value.into();
        let mut entries = self.0.lock().expect("credential revision tracker poisoned");
        entries.retain(|(_, value)| value.strong_count() != 0);
        entries.push((name.to_owned(), Arc::downgrade(&value)));
        value
    }

    pub(crate) fn pin_provider(&self, encoded: &str) -> Vec<Arc<str>> {
        provider_values(encoded)
            .into_iter()
            .map(|value| self.pin("", value))
            .collect()
    }

    fn snapshot(&self) -> Vec<(String, Arc<str>)> {
        let mut entries = self.0.lock().expect("credential revision tracker poisoned");
        let mut live = Vec::new();
        entries.retain(|(name, value)| {
            if let Some(value) = value.upgrade() {
                live.push((name.clone(), value));
                true
            } else {
                false
            }
        });
        live
    }
}

#[derive(Clone, Default)]
pub(crate) struct Scrubber(Option<Arc<Patterns>>);

struct Patterns {
    matcher: AhoCorasick,
    labels: Vec<String>,
    lookahead: usize,
    starts: [bool; 256],
    entries: BTreeMap<Vec<u8>, String>,
    marker: &'static str,
}

impl Scrubber {
    pub(crate) async fn load(database: &Database) -> anyhow::Result<Self> {
        let mut tx = database.transaction().await?;
        let scrub = Self::load_in(&mut tx).await?;
        tx.commit().await?;
        Ok(scrub)
    }

    pub(crate) async fn load_in(tx: &mut Transaction<'_>) -> anyhow::Result<Self> {
        // This read is nested in output, admission and effect futures. Keep
        // the SQL/vault state machine out of those callers' frames.
        let values =
            Box::pin(crate::storage::db::queries::credentials::values::scrubbing_values(tx))
                .await?;
        // Collect pins after the SQL snapshot so rotations during that read
        // cannot create a gap between the snapshot and the active consumer set.
        let pinned = tx.database().pinned_secrets.snapshot();
        Ok(Self::new(
            values
                .iter()
                .map(|(name, value)| (name.as_str(), value.as_str()))
                .chain(
                    pinned
                        .iter()
                        .map(|(name, value)| (name.as_str(), value.as_ref())),
                ),
        ))
    }

    pub(crate) fn new<'a>(values: impl IntoIterator<Item = (&'a str, &'a str)>) -> Self {
        Self::with_minimum(values, MIN_BYTES)
    }

    pub(crate) fn for_consumer<'a>(values: impl IntoIterator<Item = (&'a str, &'a str)>) -> Self {
        Self::with_minimum(values, 1)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_none()
    }

    fn with_minimum<'a>(values: impl IntoIterator<Item = (&'a str, &'a str)>, min: usize) -> Self {
        let mut needles = BTreeMap::new();
        for (label, value) in values {
            if value.len() < min {
                continue;
            }
            // A tool can print only part of a PEM or another multiline credential.
            let multiline = value.contains('\n');
            let body_lines = value.lines().filter(|line| {
                multiline
                    && line.len() >= 16
                    && !line.starts_with("-----BEGIN ")
                    && !line.starts_with("-----END ")
            });
            for form in std::iter::once(value).chain(body_lines).flat_map(forms) {
                needles
                    .entry(form.into_bytes())
                    .and_modify(|name: &mut String| {
                        if label < name.as_str() {
                            *name = label.to_owned();
                        }
                    })
                    .or_insert_with(|| label.to_owned());
            }
        }
        Self::from_patterns(needles)
    }

    pub(crate) fn lookahead(&self) -> usize {
        self.0.as_ref().map_or(0, |p| p.lookahead)
    }

    pub(crate) fn combined(&self, newer: &Self) -> Self {
        match (&self.0, &newer.0) {
            (Some(current), Some(new)) if current.entries != new.entries => {
                let mut entries = current.entries.clone();
                entries.extend(new.entries.clone());
                Self::from_patterns(entries)
            }
            (None, _) => newer.clone(),
            _ => self.clone(),
        }
    }

    fn from_patterns(needles: BTreeMap<Vec<u8>, String>) -> Self {
        if needles.is_empty() {
            return Self::default();
        }
        let lookahead = needles.keys().map(Vec::len).max().unwrap_or(1) - 1;
        let matcher =
            AhoCorasick::new(needles.keys()).expect("credential match patterns fit in memory");
        let marker = if matcher.is_match(MASK) { "" } else { MASK };
        let labels = needles
            .values()
            .map(|name| {
                let label = format!("[secret {name}]");
                if name.is_empty() || matcher.is_match(&label) {
                    marker.to_owned()
                } else {
                    label
                }
            })
            .collect();
        let mut starts = [false; 256];
        for needle in needles.keys() {
            starts[usize::from(needle[0])] = true;
        }
        Self(Some(Arc::new(Patterns {
            matcher,
            labels,
            lookahead,
            starts,
            entries: needles,
            marker,
        })))
    }

    pub(crate) fn contains(&self, text: &str) -> bool {
        self.0.as_ref().is_some_and(|p| p.matcher.is_match(text))
    }

    pub(crate) fn named_redactions<'a>(
        &'a self,
        output: &str,
    ) -> impl Iterator<Item = (Range<usize>, String)> + 'a {
        self.matches(output.as_bytes())
            .into_iter()
            .map(|(range, id)| {
                let label = self.0.as_ref().expect("matches require patterns").labels[id].clone();
                (range, label)
            })
    }

    pub(crate) fn redact_output(&self, text: &str) -> String {
        let marker = self.0.as_ref().map_or(MASK, |p| p.marker);
        render(
            text,
            self.matches(text.as_bytes())
                .into_iter()
                .map(|(range, _)| (range, marker)),
        )
    }

    pub(crate) fn redact_named_output(&self, text: &str) -> String {
        render(text, self.named_redactions(text))
    }

    pub(crate) fn redact_answer(&self, text: &str) -> String {
        self.redact_named_output(text)
    }

    pub(crate) fn redact_named_json(
        &self,
        value: &mut serde_json::Value,
    ) -> Result<(), RedactionCollision> {
        redact_json_strings(value, &|text| self.redact_named_output(text))
    }

    pub(crate) fn contains_json(&self, value: &serde_json::Value) -> bool {
        match value {
            serde_json::Value::String(s) => self.contains(s),
            serde_json::Value::Array(items) => items.iter().any(|v| self.contains_json(v)),
            serde_json::Value::Object(fields) => fields
                .iter()
                .any(|(k, v)| self.contains(k) || self.contains_json(v)),
            serde_json::Value::Number(n) => self.contains(&n.to_string()),
            _ => false,
        }
    }

    pub(crate) fn check_json_keys(
        &self,
        value: &serde_json::Value,
    ) -> Result<(), RedactionCollision> {
        match value {
            serde_json::Value::Array(items) => {
                for item in items {
                    self.check_json_keys(item)?;
                }
            }
            serde_json::Value::Object(fields) => {
                let mut seen = std::collections::BTreeSet::new();
                for (key, value) in fields {
                    if !seen.insert(self.redact_output(key)) {
                        return Err(RedactionCollision);
                    }
                    self.check_json_keys(value)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn matches(&self, bytes: &[u8]) -> Vec<(Range<usize>, usize)> {
        let Some(patterns) = &self.0 else {
            return Vec::new();
        };
        let mut matches: Vec<_> = patterns
            .matcher
            .find_overlapping_iter(bytes)
            .map(|m| (m.start(), m.end(), m.pattern().as_usize()))
            .collect();
        matches.sort_unstable();
        let mut result: Vec<(Range<usize>, usize)> = Vec::new();
        for (start, end, id) in matches {
            if let Some((previous, _)) = result.last_mut() {
                if start < previous.end {
                    previous.end = previous.end.max(end);
                    continue;
                }
            }
            result.push((start..end, id));
        }
        result
    }

    pub(crate) fn stream(&self) -> ScrubStream {
        ScrubStream {
            scrub: self.clone(),
            pending: Vec::new(),
            covered: 0,
        }
    }
}

fn render<T: AsRef<str>>(
    text: &str,
    ranges: impl IntoIterator<Item = (Range<usize>, T)>,
) -> String {
    let mut output = String::new();
    let mut end = 0;
    for (range, replacement) in ranges {
        output.push_str(&text[end..range.start]);
        output.push_str(replacement.as_ref());
        end = range.end;
    }
    output.push_str(&text[end..]);
    output
}

fn forms(value: &str) -> Vec<String> {
    let json = |s: &str| {
        let encoded = serde_json::to_string(s).expect("serialize credential string");
        encoded[1..encoded.len() - 1].to_owned()
    };
    let escaped = json(value);
    let form = url::form_urlencoded::byte_serialize(value.as_bytes()).collect::<String>();
    let uri = percent(value, false, false);
    let uri_lower = percent(value, false, true);
    let full = percent(value, true, false);
    let full_lower = percent(value, true, true);
    let form_lower = lower_triplets(&form);
    vec![
        value.to_owned(),
        json(&escaped),
        escaped,
        b64::STANDARD.encode(value),
        b64::STANDARD_NO_PAD.encode(value),
        b64::URL_SAFE.encode(value),
        b64::URL_SAFE_NO_PAD.encode(value),
        uri,
        uri_lower,
        full,
        full_lower,
        form,
        form_lower,
    ]
}

fn lower_triplets(form: &str) -> String {
    let mut chars = form.chars();
    let mut result = String::with_capacity(form.len());
    while let Some(ch) = chars.next() {
        result.push(ch);
        if ch == '%' {
            result.extend(chars.by_ref().take(2).map(|c| c.to_ascii_lowercase()));
        }
    }
    result
}

fn percent(value: &str, all: bool, lower: bool) -> String {
    use std::fmt::Write;
    let mut result = String::new();
    for byte in value.bytes() {
        if !all && (byte.is_ascii_alphanumeric() || b"-._~".contains(&byte)) {
            result.push(char::from(byte));
        } else if lower {
            let _ = write!(result, "%{byte:02x}");
        } else {
            let _ = write!(result, "%{byte:02X}");
        }
    }
    result
}

/// Decodes known provider credential containers for matching only. Transport
/// continues to receive the original serialized credential.
pub(crate) fn provider_values(credential: &str) -> Vec<String> {
    fn visit(value: serde_json::Value, out: &mut Vec<String>) {
        match value {
            serde_json::Value::String(s) => out.push(s),
            serde_json::Value::Array(items) => items.into_iter().for_each(|v| visit(v, out)),
            serde_json::Value::Object(fields) => {
                for (name, value) in fields {
                    if name.ends_with("_token")
                        || name.ends_with("_key")
                        || name.ends_with("_secret")
                        || matches!(
                            name.as_str(),
                            "token" | "password" | "secret" | "cookie" | "apiKey" | "clientSecret"
                        )
                        || value.is_object()
                        || value.is_array()
                    {
                        visit(value, out);
                    }
                }
            }
            _ => {}
        }
    }
    let mut values = vec![credential.to_owned()];
    if let Ok(decoded) = serde_json::from_str(credential) {
        visit(decoded, &mut values);
    }
    values
}

/// Hold back enough raw bytes to decide matches spanning two or more reads.
/// Coverage counts already masked bytes without storing an unbounded chain of
/// overlapping matches.
pub(crate) struct ScrubStream {
    scrub: Scrubber,
    pending: Vec<u8>,
    covered: usize,
}

impl ScrubStream {
    pub(crate) fn push_bytes(&mut self, bytes: &[u8], eof: bool) -> Vec<u8> {
        self.push(bytes, eof, false)
    }

    pub(crate) fn push_text(&mut self, text: &str, eof: bool) -> String {
        String::from_utf8(self.push(text.as_bytes(), eof, true))
            .expect("scrubbed text preserves UTF-8")
    }

    fn push(&mut self, bytes: &[u8], eof: bool, utf8: bool) -> Vec<u8> {
        let Some(patterns) = &self.scrub.0 else {
            return bytes.to_vec();
        };
        self.pending.extend_from_slice(bytes);
        let mut limit = if eof {
            self.pending.len()
        } else {
            // A long private key must not delay unrelated short deltas. Retain
            // only a suffix that could become a match in a later chunk.
            let end = self.pending.len();
            (end.saturating_sub(patterns.lookahead)..end)
                .find(|&start| {
                    let suffix = &self.pending[start..];
                    if !patterns.starts[usize::from(suffix[0])] {
                        return false;
                    }
                    patterns
                        .entries
                        .range::<[u8], _>((Bound::Excluded(suffix), Bound::Unbounded))
                        .next()
                        .is_some_and(|(needle, _)| needle.starts_with(suffix))
                })
                .unwrap_or(end)
        };
        if utf8 {
            limit = std::str::from_utf8(&self.pending)
                .expect("text input is UTF-8")
                .floor_char_boundary(limit);
        }
        let mut matches = vec![0; limit];
        for m in patterns.matcher.find_overlapping_iter(&self.pending) {
            if let Some(end) = matches.get_mut(m.start()) {
                *end = (*end).max(m.end() - m.start());
            }
        }
        let mut result = Vec::new();
        for (index, len) in matches.into_iter().enumerate() {
            if len != 0 {
                if self.covered == 0 {
                    result.extend_from_slice(patterns.marker.as_bytes());
                }
                self.covered = self.covered.max(len);
            }
            if self.covered == 0 {
                result.push(self.pending[index]);
            } else {
                self.covered -= 1;
            }
        }
        self.pending.drain(..limit);
        result
    }
}

#[derive(Debug)]
pub(crate) struct RedactionCollision;

impl std::fmt::Display for RedactionCollision {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Result withheld because secret masking made two JSON keys identical.")
    }
}

impl std::error::Error for RedactionCollision {}

pub(crate) fn redact_json_strings(
    value: &mut serde_json::Value,
    redact: &dyn Fn(&str) -> String,
) -> Result<(), RedactionCollision> {
    match value {
        serde_json::Value::String(text) => *text = redact(text),
        serde_json::Value::Number(number) => {
            let raw = number.to_string();
            let scrubbed = redact(&raw);
            if scrubbed != raw {
                *value = serde_json::Value::String(scrubbed);
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                redact_json_strings(item, redact)?;
            }
        }
        serde_json::Value::Object(map) => {
            let mut redacted = serde_json::Map::new();
            for (key, mut value) in std::mem::take(map) {
                let key = redact(&key);
                redact_json_strings(&mut value, redact)?;
                if redacted.insert(key, value).is_some() {
                    return Err(RedactionCollision);
                }
            }
            *map = redacted;
        }
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrubs_encoded_credentials_and_split_stream_chunks() {
        let value = "a+ \n\"é🎉?!";
        let scrub = Scrubber::new([("", value), ("", "1234"), ("", "123")]);
        for encoded in [
            value.to_owned(),
            r#"a+ \n\"é🎉?!"#.to_owned(),
            b64::STANDARD.encode(value),
            b64::STANDARD_NO_PAD.encode(value),
            b64::URL_SAFE.encode(value),
            b64::URL_SAFE_NO_PAD.encode(value),
            "a%2B%20%0A%22%C3%A9%F0%9F%8E%89%3F%21".into(),
            "a%2b%20%0a%22%c3%a9%f0%9f%8e%89%3f%21".into(),
            "a%2B+%0A%22%C3%A9%F0%9F%8E%89%3F%21".into(),
        ] {
            assert_eq!(scrub.redact_output(&encoded), MASK, "{encoded:?}");
            for split in encoded.char_indices().map(|(i, _)| i) {
                let mut stream = scrub.stream();
                let mut actual = stream.push_text(&encoded[..split], false);
                actual.push_str(&stream.push_text(&encoded[split..], true));
                assert_eq!(actual, MASK, "{encoded:?} split at {split}");
            }
        }
        assert_eq!(scrub.redact_output("1234 123"), "[REDACTED] 123");
    }

    #[test]
    fn streams_unrelated_text_without_waiting_for_the_longest_pattern() {
        let body = "L1x/R7E+fPuGyz99qRbvYf4cKjWDH3x+Z/0=";
        let key = format!("-----BEGIN PRIVATE KEY-----\n{body}\n-----END PRIVATE KEY-----");
        let scrub = Scrubber::new([("", key.as_str())]);
        let mut stream = scrub.stream();
        assert_eq!(stream.push_text("ok: ", false), "ok: ");
        assert_eq!(stream.push_text(&body[..10], false), "");
        assert_eq!(
            stream.push_text(&format!("{}.", &body[10..]), false),
            "[REDACTED]."
        );
    }

    #[test]
    fn scrubs_a_private_key_body_line_even_when_the_rest_is_absent() {
        let body = "L1x/R7E+fPuGyz99qRbvYf4cKjWDH3x+Z/0=";
        let key = format!(
            "-----BEGIN OPENSSH PRIVATE KEY-----\n{body}\nshort\n-----END OPENSSH PRIVATE KEY-----"
        );
        let scrub = Scrubber::new([("", key.as_str())]);
        for encoded in forms(body) {
            assert_eq!(scrub.redact_output(&encoded), MASK);
        }
        assert_eq!(
            scrub.redact_output(&format!("prefix\n{body}\nshort")),
            "prefix\n[REDACTED]\nshort"
        );
    }

    #[test]
    fn retired_revision_is_included_only_while_the_consumer_holds_it() {
        let pinned = PinnedSecrets::default();
        let old = pinned.pin("TOKEN", "retired-test-token".into());
        let snapshot = pinned.snapshot();
        assert_eq!(&*snapshot[0].1, &*old);
        drop(old);
        drop(snapshot);
        assert!(pinned.snapshot().is_empty());
    }
}
