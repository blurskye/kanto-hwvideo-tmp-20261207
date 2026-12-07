//! Bounded projections of committed attention facts, never execution authority.
use crate::device_preferences::CommittedNotification;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NotificationPageRequest {
    pub after: Option<u64>,
    pub limit: u16,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NotificationPage {
    pub runtime_id: String,
    /// Initial request establishes a baseline, not a replay of historical notices.
    pub baseline: u64,
    /// Last scanned cursor; malformed stored notifications are not delivered.
    pub next: u64,
    pub more: bool,
    pub events: Vec<CommittedNotification>,
    /// Requests still open and eligible for delivery on this runtime.
    pub open_requests: Vec<String>,
}
impl NotificationPage {
    pub fn valid_for(&self, after: Option<u64>, limit: u16) -> bool {
        if !(1..=32).contains(&limit)
            || self.events.len() > usize::from(limit)
            || self.baseline > i64::MAX as u64
            || self.runtime_id.is_empty()
            || self.runtime_id.len() > 128
            || self.runtime_id.chars().any(char::is_control)
        {
            return false;
        }
        match after {
            None => self.events.is_empty() && !self.more && self.next == self.baseline,
            Some(after) => {
                if self.baseline < after {
                    return false;
                }
                let mut previous = after;
                for event in &self.events {
                    if event.cursor <= previous
                        || event.cursor > self.baseline
                        || event.event_id.is_empty()
                        || event.event_id.len() > 128
                        || event.event_id.chars().any(char::is_control)
                    {
                        return false;
                    }
                    previous = event.cursor;
                }
                // Skipped stored records can advance the scan beyond the
                // last event we can deliver, including on an empty page.
                self.next >= previous
                    && if self.more {
                        self.next > after && self.next < self.baseline
                    } else {
                        self.next == self.baseline
                    }
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn partial_pages_may_advance_past_skipped_records_but_must_make_progress() {
        let mut page = NotificationPage {
            open_requests: vec![],
            runtime_id: "runtime".into(),
            baseline: 15,
            next: 11,
            more: true,
            events: vec![],
        };
        assert!(page.valid_for(Some(8), 3));
        page.next = 8;
        assert!(!page.valid_for(Some(8), 3));
        page.next = page.baseline;
        assert!(!page.valid_for(Some(8), 3));
        page.more = false;
        assert!(page.valid_for(Some(8), 3));
    }

    #[test]
    fn baseline_and_order_are_not_stream_eof_or_fabricated_notifications() {
        let mut page = NotificationPage {
            open_requests: vec![],
            runtime_id: "runtime".into(),
            baseline: 9,
            next: 9,
            more: false,
            events: vec![],
        };
        assert!(page.valid_for(None, 32));
        assert!(page.valid_for(Some(8), 32));
        page.more = true;
        assert!(!page.valid_for(Some(8), 32));
        page.more = false;
        page.events.push(CommittedNotification {
            event_id: "run:1:completed".into(),
            cursor: 9,
            kind: crate::device_preferences::NotificationKind::Completion,
        });
        assert!(page.valid_for(Some(8), 32));
        assert!(!page.valid_for(None, 32));
        page.more = true;
        assert!(!page.valid_for(Some(8), 32));
        page.more = false;
        page.events.push(page.events[0].clone());
        assert!(!page.valid_for(Some(8), 32));
        assert!(serde_json::from_str::<NotificationPageRequest>(
            r#"{"after":null,"limit":32,"principal_id":"admin"}"#
        )
        .is_err());
    }
}
