//! What needs the owner, across runs, bots, schedules and accounts. The runtime
//! computes every row, including quota, reset and sign-in; clients only poll.
//! A row names a thing (a secret by name, an account by id), never a credential value.
use crate::{connectors::ConnectorStatus, runs::questions::PendingQuestion, secrets::SecretState};
use serde::{Deserialize, Serialize};

/// Maximum number of rows sent in one feed, in display order.
pub const MAX_ROWS: usize = 1000;
/// Maximum compact JSON response size, including the feed itself.
pub const MAX_FEED_BYTES: usize = 4 * 1024 * 1024;
/// Maximum number of pending questions in a feed, oldest first.
pub const PENDING_QUESTION_LIMIT: usize = 100;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct AttentionFeed {
    /// In display order: band first, then the one that has waited longest.
    pub rows: Vec<AttentionRow>,
    /// Total Needs you rows, including those omitted from the response. Excludes upkeep and quota.
    pub count: u32,
}

/// Pending-request data for sorting an existing sidebar without changing its layout.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RequestOrder<'a> {
    pub chats: std::collections::BTreeMap<i64, RequestSummary>,
    pub bots: std::collections::BTreeMap<&'a str, RequestSummary>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RequestSummary {
    pub count: u32,
    /// Earliest known start, in Unix seconds.
    pub oldest_since: Option<i64>,
}

impl RequestSummary {
    fn add(&mut self, since: i64) {
        self.count += 1;
        if since > 0 {
            self.oldest_since = Some(self.oldest_since.map_or(since, |oldest| oldest.min(since)));
        }
    }
}

impl AttentionFeed {
    /// Place rows with a summary first; preserve ordinary sidebar order within each group.
    pub fn request_order(&self) -> RequestOrder<'_> {
        let mut order = RequestOrder::default();
        for row in self.rows.iter().filter(|row| row.kind.is_request()) {
            if let Some(chat) = row.chat_id {
                order.chats.entry(chat).or_default().add(row.since);
            }
            if let Some(bot) = row.bot_id.as_deref() {
                order.bots.entry(bot).or_default().add(row.since);
            }
        }
        order
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct AttentionRow {
    /// Stable across polls and devices; `kind:id`, such as `question:7`.
    pub event_id: String,
    pub kind: AttentionKind,
    pub bot_id: Option<String>,
    /// The project directory the thing belongs to, when it belongs to one.
    pub project_id: Option<String>,
    pub chat_id: Option<i64>,
    /// Unix seconds since the thing has waited. Zero when the runtime keeps no start time.
    pub since: i64,
    /// Someone marked this event seen. Informational rows that are seen leave the feed.
    pub seen: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AttentionKind {
    /// A run is paused on one tool call; the answer is Allow or Deny.
    BotAsk {
        ask_id: String,
        run_id: String,
        bot_name: String,
        action: String,
        command: Option<String>,
        #[serde(default)]
        command_truncated: Option<bool>,
        scope: crate::bots::BotScope,
    },
    Question {
        question: PendingQuestion,
    },
    FailedRun {
        run_id: String,
        title: String,
        message: String,
        settled_at: i64,
    },
    Changes {
        target: crate::bots::BotChangeTarget,
        revision: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scan_fault: Option<String>,
        files: u32,
        added: u32,
        removed: u32,
        #[serde(default)]
        branch: Option<String>,
    },
    ConnectorDown {
        connection_id: String,
        status: ConnectorStatus,
        explanation: String,
    },
    /// A scheduled occurrence is waiting for the owner's decision.
    ScheduleConfirm {
        schedule_id: String,
        revision: i64,
        occurrence_id: String,
        title: String,
    },
    /// A schedule cannot run: its saved settings are unsupported or its last occurrence was blocked.
    ScheduleBlocked {
        schedule_id: String,
        revision: i64,
        title: String,
        reason: String,
    },
    /// An agent asked the owner to take a browser tab and hand it back.
    BrowserTakeover {
        profile: String,
        page: crate::browser::BrowserPage,
        url: Option<String>,
        reason: String,
    },
    /// Named only. Never carries the value.
    SecretExpiring {
        name: String,
        expires_at: Option<i64>,
        state: SecretState,
    },
    AccountSignIn {
        account_id: String,
        provider_id: String,
        label: String,
    },
    /// `window` is the window's own label; the row is on while it is at or above 90 %,
    /// or while the provider says ordinary use is off (then 100).
    QuotaLow {
        account_id: String,
        window: String,
        used_percent: f64,
        resets_at: Option<i64>,
    },
    ResetExpiring {
        account_id: String,
        benefit_id: String,
        expires_at: i64,
    },
}

impl AttentionKind {
    /// The kind's own tag, as `kind` carries it on the wire.
    pub fn name(&self) -> &'static str {
        match self {
            Self::BotAsk { .. } => "bot_ask",
            Self::Question { .. } => "question",
            Self::FailedRun { .. } => "failed_run",
            Self::ConnectorDown { .. } => "connector_down",
            Self::Changes { .. } => "changes",
            Self::ScheduleConfirm { .. } => "schedule_confirm",
            Self::ScheduleBlocked { .. } => "schedule_blocked",
            Self::BrowserTakeover { .. } => "browser_takeover",
            Self::SecretExpiring { .. } => "secret_expiring",
            Self::AccountSignIn { .. } => "account_sign_in",
            Self::QuotaLow { .. } => "quota_low",
            Self::ResetExpiring { .. } => "reset_expiring",
        }
    }
    pub const fn is_request(&self) -> bool {
        matches!(
            self,
            Self::BotAsk { .. }
                | Self::Question { .. }
                | Self::AccountSignIn { .. }
                | Self::ScheduleConfirm { .. }
                | Self::BrowserTakeover { .. }
        )
    }

    /// Display band, top to bottom: a run is waiting (0), something broke (1),
    /// review (3), upkeep (4).
    pub fn band(&self) -> u8 {
        match self {
            Self::BotAsk { .. }
            | Self::Question { .. }
            | Self::AccountSignIn { .. }
            | Self::ScheduleConfirm { .. }
            | Self::BrowserTakeover { .. } => 0,
            Self::FailedRun { .. } | Self::ConnectorDown { .. } | Self::ScheduleBlocked { .. } => 1,
            Self::Changes { .. } => 2,
            Self::SecretExpiring { .. } | Self::QuotaLow { .. } | Self::ResetExpiring { .. } => 4,
        }
    }
    /// Upkeep and quota facts are available in the feed, but do not count as Needs you.
    pub const fn needs_you(&self) -> bool {
        !matches!(
            self,
            Self::SecretExpiring { .. } | Self::QuotaLow { .. } | Self::ResetExpiring { .. }
        )
    }

    /// Rows that a seen mark removes. The others wait for an answer or for the fact to change.
    pub fn informational(&self) -> bool {
        matches!(
            self,
            Self::FailedRun { .. } | Self::ResetExpiring { .. } | Self::Changes { .. }
        )
    }
}

/// Maximum rows and serialized bytes in one attention page.
pub const MAX_ATTENTION_PAGE_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Serialize, Deserialize)]
pub struct AttentionPage {
    #[serde(flatten)]
    pub feed: AttentionFeed,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_after: Option<AttentionCursor>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttentionCursor {
    pub band: u8,
    pub since: i64,
    pub event_id: String,
}

impl AttentionCursor {
    pub fn order_key(&self) -> (u8, i64, &str) {
        (self.band, self.since, &self.event_id)
    }
}

impl AttentionRow {
    pub fn order_key(&self) -> (u8, i64, &str) {
        (self.kind.band(), self.since, &self.event_id)
    }

    pub fn cursor(&self) -> AttentionCursor {
        AttentionCursor {
            band: self.kind.band(),
            since: self.since,
            event_id: self.event_id.clone(),
        }
    }
}

/// Valid attention event prefixes, including requests which cannot be dismissed.
pub const EVENT_PREFIXES: [&str; 11] = [
    "changes:",
    "bot-ask:",
    "question:",
    "run-failed:",
    "connector:",
    "schedule-blocked:",
    "browser-takeover:",
    "secret:",
    "account:",
    "quota:",
    "reset:",
];

pub fn valid_event_id(event_id: &str) -> bool {
    // Quota IDs combine two independently bounded references. Keep the full
    // tuple so the same window on different accounts remains distinguishable.
    let max = if event_id.starts_with("quota:") {
        "quota:".len() + 256 + 1 + 256
    } else {
        256
    };
    event_id.len() <= max
        && !event_id.chars().any(char::is_control)
        && EVENT_PREFIXES.iter().any(|prefix| {
            event_id
                .strip_prefix(prefix)
                .is_some_and(|rest| !rest.is_empty())
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_travel_with_their_kind_tag_and_no_value_field() {
        let row = AttentionRow {
            event_id: "secret:GITHUB_TOKEN".into(),
            kind: AttentionKind::SecretExpiring {
                name: "GITHUB_TOKEN".into(),
                expires_at: Some(9),
                state: SecretState::Configured,
            },
            bot_id: None,
            project_id: None,
            chat_id: None,
            since: 0,
            seen: false,
        };
        let json = serde_json::to_value(&row).unwrap();
        assert_eq!(json["kind"]["kind"], "secret_expiring");
        assert_eq!(json["kind"]["name"], "GITHUB_TOKEN");
        assert_eq!(serde_json::from_value::<AttentionRow>(json).unwrap(), row);
    }

    #[test]
    fn only_known_event_ids_can_be_marked_seen() {
        assert!(valid_event_id("run-failed:abc"));
        assert!(valid_event_id("quota:acct:weekly"));
        assert!(!valid_event_id("run-failed:"));
        assert!(!valid_event_id("anything:else"));
        assert!(!valid_event_id("question:7\n"));
    }

    #[test]
    fn answerable_kinds_are_not_informational() {
        let failed = AttentionKind::FailedRun {
            run_id: "r".into(),
            title: "t".into(),
            message: "m".into(),
            settled_at: 1,
        };
        let blocked = AttentionKind::ScheduleBlocked {
            schedule_id: "s".into(),
            revision: 1,
            title: "t".into(),
            reason: "m".into(),
        };
        assert!(failed.informational() && !blocked.informational());
    }
}

#[cfg(test)]
mod request_order_tests {
    use super::*;

    #[test]
    fn sidebar_request_order_counts_only_open_requests() {
        let make = |event_id: &str, kind, since, chat_id, bot_id: Option<&str>| AttentionRow {
            event_id: event_id.into(),
            kind,
            bot_id: bot_id.map(str::to_owned),
            project_id: None,
            chat_id,
            since,
            seen: false,
        };
        let ask = AttentionKind::BotAsk {
            ask_id: "ask".into(),
            run_id: "run".into(),
            bot_name: "Bot".into(),
            action: "send a message".into(),
            command: None,
            command_truncated: Some(false),
            scope: crate::bots::BotScope::Commands,
        };
        let mut feed = AttentionFeed {
            count: 4,
            rows: vec![
                make("bot-ask:ask", ask.clone(), 52, Some(1), Some("bot")),
                make("bot-ask:older", ask, 20, Some(2), Some("bot")),
                make(
                    "run-failed:expired",
                    AttentionKind::FailedRun {
                        run_id: "old".into(),
                        title: String::new(),
                        message: String::new(),
                        settled_at: 8,
                    },
                    8,
                    Some(3),
                    Some("other"),
                ),
                make(
                    "account:setup",
                    AttentionKind::AccountSignIn {
                        account_id: "setup".into(),
                        provider_id: "openai".into(),
                        label: "Account".into(),
                    },
                    10,
                    None,
                    None,
                ),
            ],
        };
        let order = feed.request_order();
        assert_eq!(
            order.bots["bot"],
            RequestSummary {
                count: 2,
                oldest_since: Some(20)
            }
        );
        assert!(!order.bots.contains_key("other"));
        let mut chats = [3, 2, 1];
        chats.sort_by_key(|chat| !order.chats.contains_key(chat));
        assert_eq!(chats, [2, 1, 3]);
        feed.rows.remove(0);
        assert!(!feed.request_order().chats.contains_key(&1));
    }
}
