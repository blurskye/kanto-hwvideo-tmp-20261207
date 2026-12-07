//! Chat and bot row status, independent of rendering and timers.

use kanto_contracts::{
    attention::{AttentionFeed, AttentionKind},
    conversations::sessions::StoredChatSummary,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowStatus {
    Ask,
    Question,
    Limited,
    Working,
    Failed,
    Done,
    Idle,
}

impl RowStatus {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Ask => "Needs your OK",
            Self::Question => "Needs an answer",
            Self::Limited => "Usage limit",
            Self::Working => "Working",
            Self::Failed => "Failed",
            Self::Done => "New",
            Self::Idle => "",
        }
    }

    pub const fn glyph(self) -> char {
        match self {
            Self::Ask => '!',
            Self::Question => '?',
            Self::Limited => '◷',
            Self::Working => '◐',
            Self::Failed => '×',
            Self::Done => '•',
            Self::Idle => ' ',
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StatusFacts {
    /// Only bot rows show this fact. Clear it before computing a chat row or tab.
    pub bot_ask: bool,
    pub question: bool,
    pub limited: bool,
    pub working: bool,
    pub failed_unseen: bool,
    pub done_unseen: bool,
}

pub fn row_status(facts: &StatusFacts) -> RowStatus {
    if facts.bot_ask {
        RowStatus::Ask
    } else if facts.question {
        RowStatus::Question
    } else if facts.limited {
        RowStatus::Limited
    } else if facts.working {
        RowStatus::Working
    } else if facts.failed_unseen {
        RowStatus::Failed
    } else if facts.done_unseen {
        RowStatus::Done
    } else {
        RowStatus::Idle
    }
}

impl StatusFacts {
    pub fn add_attention(&mut self, kind: &AttentionKind) {
        match kind {
            AttentionKind::BotAsk { .. } => self.bot_ask = true,
            AttentionKind::Question { .. } => self.question = true,
            AttentionKind::FailedRun { .. } => self.failed_unseen = true,
            _ => {}
        }
    }

    pub fn with_chat(mut self, chat: &StoredChatSummary, running: bool) -> Self {
        self.working = running;
        self.limited = chat.limited;
        self.done_unseen = chat
            .last_message_id
            .is_some_and(|last| chat.seen_through.is_none_or(|seen| last > seen));
        self
    }
}

/// Collect facts for this chat, including its bot ask for use on a bot row.
pub fn facts_from(feed: &AttentionFeed, chat: &StoredChatSummary, running: bool) -> StatusFacts {
    let mut facts = StatusFacts::default();
    for row in &feed.rows {
        if row.chat_id == Some(chat.id) && !row.seen {
            facts.add_attention(&row.kind);
        }
    }
    facts.with_chat(chat, running)
}

pub const STATUS_SETTLE_MS: u64 = 5_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shown {
    pub status: RowStatus,
    pending: Option<(RowStatus, u64)>,
}

/// Keep showing Working until the new final status holds for five seconds.
/// Supply a monotonic time in milliseconds; use the same clock for the wake.
pub fn settle(previous: Option<Shown>, raw: RowStatus, now: u64) -> Shown {
    let immediate = Shown {
        status: raw,
        pending: None,
    };
    let Some(previous) = previous else {
        return immediate;
    };
    if previous.status != RowStatus::Working
        || !matches!(raw, RowStatus::Failed | RowStatus::Done | RowStatus::Idle)
    {
        return immediate;
    }

    match previous.pending {
        Some((next, due)) if next == raw => {
            if now >= due {
                immediate
            } else {
                previous
            }
        }
        _ => Shown {
            status: previous.status,
            pending: Some((raw, now.saturating_add(STATUS_SETTLE_MS))),
        },
    }
}

/// The deadline for a single wake, or none when the displayed status is current.
pub fn due_at(shown: &Shown) -> Option<u64> {
    shown.pending.map(|(_, due)| due)
}

/// Asks first, then questions; other rows keep their existing order.
pub fn waiting_first<T>(rows: &mut [T], status: impl Fn(&T) -> RowStatus) {
    rows.sort_by_key(|row| match status(row) {
        RowStatus::Ask => 0,
        RowStatus::Question => 1,
        _ => 2,
    });
}

#[cfg(test)]
mod tests;
