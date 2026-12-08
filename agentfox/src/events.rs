//! Bounded, replayable browser event streams.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Map, Value};
use tokio::sync::Notify;
use url::Url;

pub(crate) const MAX_EVENT_ENTRIES: usize = 2_048;
const MAX_EVENT_BYTES: usize = 16 * 1024 * 1024;
const MAX_SINGLE_EVENT_BYTES: usize = 256 * 1024;
pub(crate) const DOM_CHANNEL: &str = "agentfox-dom-mutations";

#[derive(Clone, Debug)]
pub(crate) struct EventDraft {
    kind: &'static str,
    fields: Map<String, Value>,
}

#[derive(Clone)]
struct StoredEvent {
    bytes: usize,
    id: u64,
    value: Value,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct EventFilter {
    kinds: Vec<String>,
    origins: Vec<String>,
}

impl EventFilter {
    pub(crate) fn new(kinds: Vec<String>, origins: Vec<String>) -> Self {
        Self { kinds, origins }
    }

    pub(crate) fn matches(&self, event: &Value) -> bool {
        let kind = event.get("kind").and_then(Value::as_str);
        if matches!(kind, Some("browser.session-disconnected" | "stream.gap")) {
            return true;
        }
        let origin = event.get("origin").and_then(Value::as_str);
        (self.kinds.is_empty() || kind.is_some_and(|kind| self.kinds.iter().any(|v| v == kind)))
            && (self.origins.is_empty()
                || origin.is_some_and(|origin| self.origins.iter().any(|v| v == origin)))
    }

    fn uses_priority_lane(&self) -> bool {
        !self.kinds.is_empty()
            && self
                .kinds
                .iter()
                .all(|kind| is_priority_kind(kind.as_str()))
    }
}

#[derive(Default)]
struct LedgerState {
    bytes: usize,
    entries: VecDeque<StoredEvent>,
    evicted_through: u64,
    next_id: u64,
    priority_bytes: usize,
    priority_entries: VecDeque<StoredEvent>,
    priority_evicted_through: u64,
}

pub(crate) struct EventLedger {
    disconnected: AtomicBool,
    notify: Notify,
    session: String,
    pub(crate) stream_id: String,
    state: Mutex<LedgerState>,
}

#[derive(Debug)]
pub(crate) struct EventBatch {
    pub(crate) events: Vec<Value>,
    pub(crate) replay_gap: Option<Value>,
    pub(crate) newest_id: u64,
}

pub(crate) struct EventPage {
    pub(crate) events: Vec<Value>,
    pub(crate) replay_gap: Option<Value>,
    pub(crate) next_cursor: u64,
    pub(crate) newest_id: u64,
    pub(crate) has_more: bool,
}

impl EventLedger {
    pub(crate) fn new(session: impl Into<String>) -> Arc<Self> {
        Arc::new(Self {
            disconnected: AtomicBool::new(false),
            notify: Notify::new(),
            session: session.into(),
            stream_id: crate::page::uuid4(),
            state: Mutex::new(LedgerState::default()),
        })
    }

    pub(crate) fn emit(&self, draft: EventDraft) -> u64 {
        let lost = draft.fields.get("unscannedNodes").and_then(Value::as_u64);
        let id = self.emit_value(draft.kind, draft.fields);
        if let Some(lost) = lost.filter(|count| *count > 0) {
            self.gap("dom-status-url-scan", lost);
        }
        id
    }

    pub(crate) fn gap(&self, source: &str, lost: u64) -> u64 {
        self.emit_value(
            "stream.gap",
            Map::from_iter([
                ("source".into(), json!(source)),
                ("lost".into(), json!(lost)),
            ]),
        )
    }

    pub(crate) fn disconnect(&self, reason: &str) {
        if !self.disconnected.swap(true, Ordering::AcqRel) {
            self.emit_value(
                "browser.session-disconnected",
                Map::from_iter([("reason".into(), json!(reason))]),
            );
        }
    }

    fn emit_value(&self, kind: &str, fields: Map<String, Value>) -> u64 {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let mut value = Value::Object(fields);
        let object = value.as_object_mut().expect("event fields are an object");
        object.insert("session".into(), json!(self.session));
        object.insert("kind".into(), json!(kind));
        object.insert("timestamp".into(), json!(rfc3339_now()));
        object.insert("redelivered".into(), json!(false));

        let mut bytes = serde_json::to_vec(&value).map_or(MAX_SINGLE_EVENT_BYTES + 1, |v| v.len());
        if bytes > MAX_SINGLE_EVENT_BYTES {
            value = json!({
                "session": self.session,
                "kind": "stream.gap",
                "timestamp": rfc3339_now(),
                "redelivered": false,
                "source": "oversized-event",
                "lost": 1,
            });
            bytes = serde_json::to_vec(&value).map_or(0, |v| v.len());
        }

        state.next_id = state.next_id.saturating_add(1);
        let id = state.next_id;
        value
            .as_object_mut()
            .expect("event is an object")
            .insert("id".into(), json!(id.to_string()));
        let bytes = serde_json::to_vec(&value).map_or(bytes, |v| v.len());
        let event = StoredEvent { bytes, id, value };
        // Eviction stays local; stale subscribers receive a synthetic replay gap.
        let LedgerState {
            entries,
            bytes,
            evicted_through,
            ..
        } = &mut *state;
        retain_bounded(entries, bytes, evicted_through, event.clone());
        // Keep notifications and control records independent of telemetry pressure.
        if event
            .value
            .get("kind")
            .and_then(Value::as_str)
            .is_some_and(is_priority_kind)
        {
            let LedgerState {
                priority_entries,
                priority_bytes,
                priority_evicted_through,
                ..
            } = &mut *state;
            retain_bounded(
                priority_entries,
                priority_bytes,
                priority_evicted_through,
                event,
            );
        }
        drop(state);
        self.notify.notify_waiters();
        id
    }

    pub(crate) fn after(&self, cursor: u64, redelivered: bool) -> EventBatch {
        self.after_filtered(cursor, redelivered, &EventFilter::default())
    }

    pub(crate) fn after_filtered(
        &self,
        cursor: u64,
        redelivered: bool,
        filter: &EventFilter,
    ) -> EventBatch {
        let state = self
            .state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let (entries, evicted_through) = if filter.uses_priority_lane() {
            (&state.priority_entries, state.priority_evicted_through)
        } else {
            (&state.entries, state.evicted_through)
        };
        let events = entries
            .iter()
            .filter(|event| event.id > cursor && filter.matches(&event.value))
            .map(|event| {
                let mut value = event.value.clone();
                if redelivered {
                    value["redelivered"] = json!(true);
                }
                value
            })
            .collect();
        let replay_gap = (cursor < evicted_through).then(|| {
            json!({
                "id": evicted_through.to_string(),
                "session": self.session,
                "kind": "stream.replay-gap",
                "timestamp": rfc3339_now(),
                "redelivered": redelivered,
                "requested_after": cursor.to_string(),
                "earliest_available": entries.front().map(|event| event.id.to_string()),
                "latest_available": entries.back().map(|event| event.id.to_string()),
                "unavailable_through": evicted_through.to_string(),
            })
        });
        EventBatch {
            events,
            replay_gap,
            newest_id: state.next_id,
        }
    }

    pub(crate) fn page(
        &self,
        cursor: u64,
        replay_through: u64,
        filter: &EventFilter,
        limit: usize,
    ) -> EventPage {
        let state = self
            .state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let (entries, evicted_through) = if filter.uses_priority_lane() {
            (&state.priority_entries, state.priority_evicted_through)
        } else {
            (&state.entries, state.evicted_through)
        };
        let mut next_cursor = cursor.max(evicted_through);
        let mut events = Vec::new();
        let mut bytes = 0;
        let mut has_more = false;
        for event in entries.iter().filter(|event| event.id > cursor) {
            if filter.matches(&event.value) {
                if events.len() >= limit || bytes + event.bytes > 1024 * 1024 {
                    has_more = true;
                    break;
                }
                let mut value = event.value.clone();
                if event.id <= replay_through {
                    value["redelivered"] = json!(true);
                }
                events.push(value);
                bytes += event.bytes;
            }
            next_cursor = event.id;
        }
        if !has_more {
            next_cursor = state.next_id;
        }
        let replay_gap = (cursor < evicted_through).then(|| {
            json!({
                "requested_after": cursor.to_string(),
                "earliest_available": entries.front().map(|event| event.id.to_string()),
                "latest_available": entries.back().map(|event| event.id.to_string()),
                "unavailable_through": evicted_through.to_string(),
            })
        });
        EventPage {
            events,
            next_cursor,
            newest_id: state.next_id,
            replay_gap,
            has_more,
        }
    }

    pub(crate) async fn wait_page(
        &self,
        cursor: u64,
        replay_through: u64,
        filter: &EventFilter,
        limit: usize,
        duration: std::time::Duration,
    ) -> (EventPage, bool) {
        let deadline = tokio::time::Instant::now() + duration;
        let mut cursor = cursor;
        loop {
            let notified = self.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let page = self.page(cursor, replay_through, filter, limit);
            if !page.events.is_empty() || page.replay_gap.is_some() || self.is_disconnected() {
                return (page, false);
            }
            cursor = page.next_cursor;
            if tokio::time::timeout_at(deadline, notified).await.is_err() {
                let page = self.page(cursor, replay_through, filter, limit);
                let timed_out =
                    page.events.is_empty() && page.replay_gap.is_none() && !self.is_disconnected();
                return (page, timed_out);
            }
        }
    }

    pub(crate) fn is_disconnected(&self) -> bool {
        self.disconnected.load(Ordering::Acquire)
    }

    pub(crate) async fn wait_after(
        &self,
        cursor: u64,
        redelivered: bool,
        filter: &EventFilter,
    ) -> EventBatch {
        loop {
            let notified = self.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let batch = self.after_filtered(cursor, redelivered, filter);
            if !batch.events.is_empty() || batch.replay_gap.is_some() {
                return batch;
            }
            notified.await;
        }
    }
}

fn is_priority_kind(kind: &str) -> bool {
    matches!(
        kind,
        "browser.notification" | "browser.session-disconnected" | "stream.gap"
    )
}

fn retain_bounded(
    entries: &mut VecDeque<StoredEvent>,
    bytes: &mut usize,
    evicted_through: &mut u64,
    event: StoredEvent,
) {
    while !entries.is_empty()
        && (entries.len() + 1 > MAX_EVENT_ENTRIES
            || bytes.saturating_add(event.bytes) > MAX_EVENT_BYTES)
    {
        if let Some(removed) = entries.pop_front() {
            *bytes = bytes.saturating_sub(removed.bytes);
            *evicted_through = (*evicted_through).max(removed.id);
        }
    }
    *bytes = bytes.saturating_add(event.bytes);
    entries.push_back(event);
}

pub(crate) fn normalize_bidi_event(packet: &Value) -> Option<EventDraft> {
    let method = packet.get("method")?.as_str()?;
    let params = packet.get("params")?.as_object()?;
    match method {
        "agentfox:browser.notification" => normalize_notification(params),
        "network.responseCompleted" => normalize_network(params),
        "script.message" if params.get("channel").and_then(Value::as_str) == Some(DOM_CHANNEL) => {
            normalize_dom(params)
        }
        _ => None,
    }
}

fn normalize_notification(params: &Map<String, Value>) -> Option<EventDraft> {
    let origin = params.get("origin")?.as_str()?;
    let parsed = Url::parse(origin).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return None;
    }
    let mut fields = Map::new();
    for key in ["action", "origin", "title", "body", "url", "tag"] {
        if let Some(value) = params.get(key) {
            fields.insert(key.into(), value.clone());
        }
    }
    Some(EventDraft {
        kind: "browser.notification",
        fields,
    })
}

fn normalize_network(params: &Map<String, Value>) -> Option<EventDraft> {
    let response = params.get("response")?.as_object()?;
    let url = response.get("url")?.as_str()?;
    let parsed = Url::parse(url).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return None;
    }
    let mut fields = Map::from_iter([
        (
            "origin".into(),
            json!(parsed.origin().ascii_serialization()),
        ),
        ("url".into(), json!(url)),
    ]);
    for key in ["status", "statusText", "mimeType", "bytesReceived"] {
        if let Some(value) = response.get(key) {
            fields.insert(key.into(), value.clone());
        }
    }
    for key in ["context", "navigation"] {
        if let Some(value) = params.get(key) {
            fields.insert(key.into(), value.clone());
        }
    }
    if let Some(request) = params
        .get("request")
        .and_then(Value::as_object)
        .and_then(|request| request.get("request"))
    {
        fields.insert("request".into(), request.clone());
    }
    Some(EventDraft {
        kind: "network.response",
        fields,
    })
}

fn normalize_dom(params: &Map<String, Value>) -> Option<EventDraft> {
    let data = decode_remote(params.get("data")?);
    let object = data.as_object()?;
    let origin = object.get("origin")?.as_str()?;
    let parsed = Url::parse(origin).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return None;
    }
    let mut fields = Map::new();
    for key in [
        "origin",
        "url",
        "addedNodes",
        "removedNodes",
        "attributes",
        "statusUrls",
        "unscannedNodes",
    ] {
        if let Some(value) = object.get(key) {
            fields.insert(key.into(), value.clone());
        }
    }
    if let Some(source) = params.get("source").and_then(Value::as_object) {
        if let Some(context) = source.get("context") {
            fields.insert("context".into(), context.clone());
        }
    }
    Some(EventDraft {
        kind: "browser.dom-mutation",
        fields,
    })
}

fn decode_remote(remote: &Value) -> Value {
    match remote.get("type").and_then(Value::as_str) {
        Some("undefined" | "null") => Value::Null,
        Some("string" | "boolean" | "number" | "bigint") => {
            remote.get("value").cloned().unwrap_or(Value::Null)
        }
        Some("array" | "set" | "nodelist" | "htmlcollection") => Value::Array(
            remote
                .get("value")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .map(decode_remote)
                .collect(),
        ),
        Some("object" | "map") => {
            let mut object = Map::new();
            for pair in remote
                .get("value")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_array)
            {
                if let (Some(key), Some(value)) =
                    (pair.first().and_then(Value::as_str), pair.get(1))
                {
                    object.insert(key.into(), decode_remote(value));
                }
            }
            Value::Object(object)
        }
        _ => remote.get("value").cloned().unwrap_or(Value::Null),
    }
}

fn rfc3339_now() -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let seconds = now.as_secs();
    let days = (seconds / 86_400) as i64;
    let (year, month, day) = civil_from_days(days);
    let remainder = seconds % 86_400;
    let hour = remainder / 3_600;
    let minute = remainder % 3_600 / 60;
    let second = remainder % 60;
    format!(
        "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{:03}Z",
        now.subsec_millis()
    )
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let year = yoe as i64 + era * 400;
    let day_of_year = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * month_prime + 2) / 5 + 1) as i64;
    let month = if month_prime < 10 {
        month_prime + 3
    } else {
        month_prime - 9
    } as i64;
    (if month <= 2 { year + 1 } else { year }, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn paged_replay_never_skips_a_matching_record_and_wait_can_time_out() {
        let ledger = EventLedger::new("paged");
        for kind in [
            "browser.notification",
            "network.response",
            "browser.notification",
        ] {
            ledger.emit(EventDraft {
                kind,
                fields: Map::new(),
            });
        }
        let filter = EventFilter::new(vec!["browser.notification".into()], vec![]);
        let first = ledger.page(0, 3, &filter, 1);
        assert!(first.has_more);
        assert_eq!(first.events[0]["id"], "1");
        assert_eq!(first.events[0]["redelivered"], true);
        let last = ledger.page(first.next_cursor, 3, &filter, 1);
        assert!(!last.has_more);
        assert_eq!(last.events[0]["id"], "3");
        assert_eq!(last.next_cursor, 3);
        let (page, timed_out) = ledger
            .wait_page(3, 3, &filter, 1, std::time::Duration::from_millis(1))
            .await;
        assert!(timed_out && page.events.is_empty());
        ledger.disconnect("closed");
        let (page, timed_out) = ledger
            .wait_page(3, 3, &filter, 1, std::time::Duration::from_secs(1))
            .await;
        assert!(!timed_out);
        assert_eq!(page.events[0]["kind"], "browser.session-disconnected");
        assert_eq!(page.events[0]["redelivered"], false);
    }

    #[test]
    fn ledger_ids_replay_and_disconnect_are_stable() {
        let ledger = EventLedger::new("trader-x");
        ledger.emit(EventDraft {
            kind: "network.response",
            fields: Map::new(),
        });
        ledger.emit(EventDraft {
            kind: "browser.notification",
            fields: Map::new(),
        });
        let replay = ledger.after(1, true);
        assert_eq!(replay.events.len(), 1);
        assert_eq!(replay.events[0]["id"], "2");
        assert_eq!(replay.events[0]["redelivered"], true);
        ledger.disconnect("closed");
        ledger.disconnect("duplicate");
        let all = ledger.after(0, false);
        assert_eq!(all.events.len(), 3);
        assert_eq!(all.events[2]["kind"], "browser.session-disconnected");
        assert!(all.events[0]["timestamp"].as_str().unwrap().ends_with('Z'));
    }

    #[test]
    fn normalizes_notification_network_and_dom_without_payload_secrets() {
        let notification = normalize_bidi_event(&json!({"method":"agentfox:browser.notification","params":{"action":"shown","origin":"https://x.com","title":"T","body":"B","url":null,"tag":"tag"}})).unwrap();
        assert_eq!(notification.kind, "browser.notification");
        let network = normalize_bidi_event(&json!({"method":"network.responseCompleted","params":{"context":"c","request":{"request":"r"},"response":{"url":"https://x.com/i/api/graphql?q=secret","status":200,"headers":[{"name":"authorization","value":{"type":"string","value":"secret"}}]}}})).unwrap();
        assert_eq!(network.kind, "network.response");
        assert!(!network.fields.contains_key("headers"));
        assert_eq!(network.fields["request"], "r");
        assert!(!network.fields["request"].is_object());
        let dom = normalize_bidi_event(&json!({"method":"script.message","params":{"channel":DOM_CHANNEL,"source":{"context":"c"},"data":{"type":"object","value":[["origin",{"type":"string","value":"https://x.com"}],["url",{"type":"string","value":"https://x.com/list"}],["addedNodes",{"type":"number","value":2}],["statusUrls",{"type":"array","value":[{"type":"string","value":"https://x.com/a/status/1"}]}]]}}})).unwrap();
        assert_eq!(dom.kind, "browser.dom-mutation");
        assert_eq!(dom.fields["addedNodes"], 2);
    }

    #[test]
    fn dom_status_scan_overflow_emits_a_ledger_gap() {
        let ledger = EventLedger::new("mutations");
        ledger.emit(EventDraft {
            kind: "browser.dom-mutation",
            fields: Map::from_iter([("unscannedNodes".into(), json!(5))]),
        });
        let batch = ledger.after(0, false);
        assert_eq!(batch.events[0]["unscannedNodes"], 5);
        assert_eq!(batch.events[1]["kind"], "stream.gap");
        assert_eq!(batch.events[1]["source"], "dom-status-url-scan");
        assert_eq!(batch.events[1]["lost"], 5);
    }

    #[test]
    fn reports_replay_gaps_without_storing_gap_events() {
        let ledger = EventLedger::new("bounded");
        for _ in 0..=MAX_EVENT_ENTRIES {
            ledger.emit(EventDraft {
                kind: "network.response",
                fields: Map::new(),
            });
        }
        let batch = ledger.after(0, true);
        assert_eq!(batch.events.len(), MAX_EVENT_ENTRIES);
        assert_eq!(batch.newest_id, (MAX_EVENT_ENTRIES + 1) as u64);
        let gap = batch.replay_gap.unwrap();
        assert_eq!(gap["kind"], "stream.replay-gap");
        assert_eq!(gap["unavailable_through"], "1");
        assert!(batch
            .events
            .iter()
            .all(|event| event["kind"] != "stream.gap"));
        assert!(ledger.after(1, true).replay_gap.is_none());
    }

    #[test]
    fn notification_lane_survives_unrelated_telemetry_and_filters_origin() {
        let ledger = EventLedger::new("priority");
        for index in 0..100_000 {
            ledger.emit(EventDraft {
                kind: "network.response",
                fields: Map::new(),
            });
            if index % 1_000 == 0 {
                ledger.emit(EventDraft {
                    kind: "browser.notification",
                    fields: Map::from_iter([(
                        "origin".into(),
                        json!(if index % 2_000 == 0 {
                            "https://x.com"
                        } else {
                            "https://example.com"
                        }),
                    )]),
                });
            }
        }
        let filter = EventFilter::new(
            vec!["browser.notification".into()],
            vec!["https://x.com".into()],
        );
        assert!(filter.matches(&json!({"kind": "stream.gap"})));
        assert!(filter.matches(&json!({"kind": "browser.session-disconnected"})));
        let batch = ledger.after_filtered(0, true, &filter);
        assert!(batch.replay_gap.is_none());
        assert_eq!(batch.events.len(), 50);
        assert!(batch.events.iter().all(|event| {
            event["kind"] == "browser.notification"
                && event["origin"] == "https://x.com"
                && event["redelivered"] == true
        }));
        assert!(batch.events.windows(2).all(|events| {
            events[0]["id"].as_str().unwrap().parse::<u64>().unwrap()
                < events[1]["id"].as_str().unwrap().parse::<u64>().unwrap()
        }));
    }
}
