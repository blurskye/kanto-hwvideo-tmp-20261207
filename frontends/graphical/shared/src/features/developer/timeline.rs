//! Merge display captures into the conversation without changing inference history.
use super::*;
use crate::features::conversations::state::ChatMessage;
use crate::features::conversations::state::MessageRole;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, PartialEq)]
pub(crate) enum Item {
    Message(ChatMessage, bool),
    Context(Injection, Position),
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(crate) enum Position {
    #[default]
    Placed,
    BeforeHistory,
    Pending,
}
impl Item {
    fn message(message: ChatMessage, actions: bool) -> Self {
        if message.role == MessageRole::Compaction {
            // Same component/key as its live capture: syncing the transcript
            // must not collapse an open continuation preview.
            Self::Context(
                Injection {
                    id: message.id as i64,
                    label: message.content,
                    role: "continuation context".into(),
                    text: String::new(),
                    total_chars: 0,
                    after_message: Some(message.id as i64),
                    after_tool_call: None,
                    position_known: true,
                },
                Position::Placed,
            )
        } else {
            Self::Message(message, actions)
        }
    }
    pub(crate) fn key(&self) -> String {
        match self {
            Self::Message(m, _) => format!("message-{}", m.id),
            Self::Context(e, _) => format!("context-{}", e.id),
        }
    }
}
pub(crate) fn timeline(app: Signal<AppState>, messages: Vec<(ChatMessage, bool)>) -> Vec<Item> {
    // Single scoped read for both the inspector lookup and the known-set.
    let (inspector, known, has_older) = {
        let state = app.read();
        let inspector =
            try_use_context::<Inspector>().filter(|i| i.visibility.read().show_context_injection);
        let known = inspector
            .is_some()
            .then(|| state.chat.history.entries.keys().copied().collect())
            .unwrap_or_default();
        (inspector, known, state.chat.history.before.is_some())
    };
    let Some(inspector) = inspector else {
        return messages
            .into_iter()
            .map(|(m, a)| Item::message(m, a))
            .collect();
    };
    merge(messages, inspector.page(), &known, has_older)
}
fn merge(
    messages: Vec<(ChatMessage, bool)>,
    page: InspectionPage,
    known: &BTreeSet<usize>,
    has_older: bool,
) -> Vec<Item> {
    let mut slots: BTreeMap<usize, Vec<(Injection, Position)>> = BTreeMap::new();
    let baseline_id = page.baseline.as_ref().map(|b| b.id);
    let mut entries = page.injections;
    entries.sort_by_key(|e| e.id);
    for entry in entries {
        // Tool definitions retain their recorded anchor but InjectionRow labels
        // them request configuration, not steering/inference instructions.
        if Some(entry.id) == baseline_id
            || messages.iter().any(|(m, _)| {
                m.role == MessageRole::Compaction && i64::try_from(m.id).ok() == Some(entry.id)
            })
        {
            continue;
        }
        let (index, placement) = position(&entry, &messages, known, has_older);
        slots.entry(index).or_default().push((entry, placement));
    }
    let mut result = Vec::new();
    if let Some(baseline) = page.baseline {
        let (_, placement) = position(&baseline, &messages, known, has_older);
        result.push(Item::Context(baseline, placement));
    }
    let count = messages.len();
    for (index, (message, actions)) in messages.into_iter().enumerate() {
        for (entry, placement) in slots.remove(&index).unwrap_or_default() {
            result.push(Item::Context(entry, placement));
        }
        result.push(Item::message(message, actions));
    }
    for (entry, placement) in slots.remove(&count).unwrap_or_default() {
        result.push(Item::Context(entry, placement));
    }
    result
}
fn position(
    entry: &Injection,
    messages: &[(ChatMessage, bool)],
    known: &BTreeSet<usize>,
    has_older: bool,
) -> (usize, Position) {
    if entry.after_message == Some(0) {
        return (
            0,
            if has_older {
                Position::BeforeHistory
            } else {
                Position::Placed
            },
        );
    }
    if let Some(anchor) = entry.after_message.and_then(|id| usize::try_from(id).ok()) {
        if entry.position_known && known.first().is_some_and(|first| anchor < *first) {
            return (0, Position::BeforeHistory);
        }
        if known.last().is_some_and(|last| anchor <= *last) {
            let next = messages
                .iter()
                .position(|(m, _)| known.contains(&m.id) && m.id > anchor);
            let after_last = messages
                .iter()
                .rposition(|(m, _)| known.contains(&m.id))
                .map_or(0, |i| i + 1);
            return (next.unwrap_or(after_last), Position::Placed);
        }
    }
    // Canonical IDs win. Providers can reuse call IDs across turns, so only an
    // unambiguous unsynced tool bubble can supply a live correlation.
    if let Some(call) = entry.after_tool_call.as_deref() {
        let mut matches = messages.iter().enumerate().filter(|(_, (m, _))| {
            !known.contains(&m.id) && m.tool.as_ref().is_some_and(|t| t.id == call)
        });
        if let Some((index, _)) = matches.next() {
            if matches.next().is_none() {
                return (index + 1, Position::Placed);
            }
        }
    }
    // A live bubble ID is not a database ID. Until correlation/sync is available,
    // keep the capture before the streaming answer and disclose provisional placement.
    (
        messages
            .iter()
            .position(|(m, _)| {
                matches!(m.role, MessageRole::Assistant | MessageRole::Thinking)
                    && !known.contains(&m.id)
            })
            .unwrap_or(messages.len()),
        Position::Pending,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn message(id: usize, role: MessageRole) -> (ChatMessage, bool) {
        (
            ChatMessage {
                plan_request: false,
                attachments: Vec::new(),
                id,
                role,
                content: "text".into(),
                tool: None,
                persisted: true,
                reminder_names: Vec::new(),
            },
            false,
        )
    }
    fn injection(id: i64, after: i64) -> Injection {
        Injection {
            id,
            label: "Context".into(),
            role: "user".into(),
            text: "actual".into(),
            total_chars: 6,
            after_message: Some(after),
            after_tool_call: None,
            position_known: true,
        }
    }
    #[test]
    fn tool_definitions_remain_inspectable_as_recorded_request_configuration() {
        let page = InspectionPage {
            injections: vec![
                Injection {
                    role: "tools".into(),
                    ..injection(54, 51)
                },
                injection(55, 51),
            ],
            ..Default::default()
        };
        let result = merge(
            vec![message(51, MessageRole::User)],
            page,
            &BTreeSet::from([51]),
            false,
        );
        let ids: Vec<_> = result
            .into_iter()
            .map(|item| match item {
                Item::Message(m, _) => m.id as i64,
                Item::Context(e, _) => e.id,
            })
            .collect();
        assert_eq!(ids, vec![51, 54, 55]);
    }

    #[test]
    fn persisted_compaction_markers_are_not_duplicated_by_developer_captures() {
        let mut capture = injection(12, 10);
        capture.label = "Compaction · Native".into();
        capture.role = "continuation context".into();
        let live = merge(
            vec![message(10, MessageRole::User)],
            InspectionPage {
                injections: vec![capture.clone()],
                ..Default::default()
            },
            &BTreeSet::from([10]),
            false,
        );
        let mut marker = message(12, MessageRole::Compaction);
        marker.0.content = capture.label.clone();
        let messages = vec![
            message(10, MessageRole::User),
            marker,
            message(14, MessageRole::Assistant),
        ];
        let page = InspectionPage {
            injections: vec![capture],
            ..Default::default()
        };
        let result = merge(messages, page, &BTreeSet::from([10, 12, 14]), false);
        assert_eq!(result.len(), 3);
        assert!(matches!(&result[1],Item::Context(entry,_) if entry.id==12));
        assert_eq!(result[1].key(), "context-12");
        assert_eq!(result[1].key(), live[1].key());
        assert!(
            matches!(&result[1],Item::Context(entry,_) if entry.text.is_empty() && entry.label=="Compaction · Native")
        );
    }
    #[test]
    fn baseline_first_and_later_context_stays_between_its_user_and_answer() {
        let baseline = injection(53, 51);
        let page = InspectionPage {
            baseline: Some(baseline.clone()),
            injections: vec![
                baseline,
                injection(54, 51),
                injection(55, 51),
                injection(59, 58),
            ],
            ..Default::default()
        };
        let messages = vec![
            message(51, MessageRole::User),
            message(57, MessageRole::Assistant),
            message(58, MessageRole::User),
            message(61, MessageRole::Assistant),
        ];
        let result = merge(messages, page, &BTreeSet::from([51, 57, 58, 61]), false);
        let ids: Vec<_> = result
            .into_iter()
            .map(|item| match item {
                Item::Message(m, _) => m.id as i64,
                Item::Context(e, placement) => {
                    assert_eq!(placement, Position::Placed);
                    e.id
                }
            })
            .collect();
        assert_eq!(ids, vec![53, 51, 54, 55, 57, 58, 59, 61]);
    }
    #[test]
    fn older_pages_and_replacement_summaries_use_logical_not_capture_write_order() {
        let messages = vec![
            message(51, MessageRole::User),
            message(57, MessageRole::Assistant),
            message(58, MessageRole::User),
        ];
        let known = BTreeSet::from([51, 57, 58]);
        assert_eq!(
            position(&injection(90, 57), &messages, &known, false),
            (2, Position::Placed)
        );
        assert_eq!(
            position(&injection(12, 10), &messages, &known, true),
            (0, Position::BeforeHistory)
        );
        assert_eq!(
            position(&injection(90, 0), &[], &BTreeSet::new(), false),
            (0, Position::Placed)
        );
        assert_eq!(
            position(&injection(90, 0), &messages, &known, true),
            (0, Position::BeforeHistory)
        );
        assert_eq!(
            Item::Context(injection(90, 57), Position::Placed).key(),
            Item::Context(injection(90, 58), Position::Pending).key()
        );
        assert_ne!(
            Item::Context(injection(90, 57), Position::Placed).key(),
            Item::Message(message(90, MessageRole::User).0, false).key()
        );
    }
    #[test]
    fn a_live_tool_is_correlated_by_call_id_not_its_temporary_bubble_id() {
        let mut tool = message(52, MessageRole::Tool);
        tool.0.tool = Some(crate::features::conversations::state::ToolCallDisplay {
            id: "call-real".into(),
            name: "file_read".into(),
            title: "Read".into(),
            target: None,
            presentation_json: None,
            arguments_json: "{}".into(),
            details: String::new(),
            status: crate::features::conversations::state::ToolStatus::Succeeded,
            duration_ms: None,
        });
        let mut capture = injection(80, 79);
        capture.after_tool_call = Some("call-real".into());
        let mut later = tool.clone();
        later.0.id = 55;
        let reused = vec![message(51, MessageRole::User), tool.clone(), later];
        capture.after_message = Some(55);
        assert_eq!(
            position(&capture, &reused, &BTreeSet::from([51, 52, 55]), false),
            (3, Position::Placed)
        );
        capture.after_message = Some(79);
        assert_eq!(
            position(&capture, &reused, &BTreeSet::from([51, 52]), false),
            (3, Position::Placed)
        );
        assert_eq!(
            position(&capture, &reused, &BTreeSet::from([51]), false),
            (3, Position::Pending)
        );
        assert_eq!(
            position(
                &capture,
                &[
                    message(51, MessageRole::User),
                    tool,
                    message(53, MessageRole::Assistant),
                ],
                &BTreeSet::from([51]),
                false,
            ),
            (2, Position::Placed)
        );
    }
    #[test]
    fn live_ids_are_not_mistaken_for_canonical_ids_and_unknown_positions_are_disclosed() {
        let mut live = message(52, MessageRole::Assistant);
        live.0.persisted = false;
        assert_eq!(
            position(
                &injection(70, 69),
                &[message(51, MessageRole::User), live],
                &BTreeSet::from([51]),
                false,
            ),
            (1, Position::Pending)
        );
    }
}
