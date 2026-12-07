use super::*;
use crate::features::conversations::state::{ChatMessage, MessageRole};

fn line(kind: Kind, yours: bool, bot: Option<&str>) -> Line<'_> {
    Line {
        kind,
        yours,
        bot,
        at: None,
    }
}

fn at(kind: Kind, yours: bool, at: Option<i64>) -> Line<'static> {
    Line {
        kind,
        yours,
        bot: None,
        at,
    }
}

fn juno() -> kanto_contracts::bots::Bot {
    serde_json::from_value(serde_json::json!({
        "id": "b1", "name": "Juno", "icon": "", "instructions": "Keeps your week in order.\nMore.",
        "agent_id": "a", "provider": "p", "model": "m",
        "thinking_variant": "Default", "created_at": 1,
    }))
    .unwrap()
}

#[test]
fn runs_follow_who_spoke_and_bubbles_join_inside_a_run() {
    let lines = [
        line(Kind::Said, true, None),
        line(Kind::Work, false, None),
        line(Kind::Said, false, None),
        line(Kind::Said, false, None),
        line(Kind::Said, false, Some("b2")),
        line(Kind::Said, true, None),
        line(Kind::Said, true, None),
    ];
    let placed = layout(&lines, "b1", None, false, |_| 0);
    let authors: Vec<_> = placed.iter().map(|bubble| bubble.bot.as_deref()).collect();
    assert_eq!(
        authors,
        [
            None,
            Some("b1"),
            Some("b1"),
            Some("b1"),
            Some("b2"),
            None,
            None
        ],
        "work belongs to whoever speaks next"
    );
    let heads: Vec<_> = placed.iter().map(|bubble| bubble.head).collect();
    assert_eq!(heads, [true, true, false, false, true, true, false]);
    // The work line breaks the join; the two replies after it join each other.
    assert!(!placed[2].up && placed[2].down);
    assert!(placed[3].up && !placed[3].down);
    assert!(
        !placed[4].up && !placed[4].down,
        "another bot opens its own run"
    );
    assert!(placed[5].down && placed[6].up);
    assert_eq!(placed[2].class(), "bc-bubble down");
    assert_eq!(placed[4].class(), "bc-bubble lead");
    assert_eq!(placed[6].class(), "bc-bubble up");
    assert_eq!((placed[0].side(), placed[2].side()), ("you", "them"));
}

#[test]
fn the_new_line_starts_a_run_and_trailing_work_is_the_chat_bot() {
    let lines = [
        line(Kind::Said, false, None),
        line(Kind::Said, false, None),
        line(Kind::Work, false, None),
    ];
    let placed = layout(&lines, "b1", Some(1), false, |_| 0);
    assert!(placed[1].head && !placed[1].up && !placed[0].down);
    assert_eq!(placed[2].bot.as_deref(), Some("b1"));
    assert!(layout(&[], "b1", None, false, |_| 0).is_empty());
}

#[test]
fn tables_code_headings_and_long_replies_take_the_column() {
    assert!(!wide("Done. Two files changed."));
    assert!(wide("| a | b |\n|---|---|\n| 1 | 2 |"));
    assert!(wide("Here:\n```rust\nfn main() {}\n```"));
    assert!(wide("## Plan\nFirst"));
    assert!(!wide("#hashtag and ##### deep"));
    assert!(wide(&"word ".repeat(200)));
}

#[test]
fn a_stored_line_names_its_bot() {
    let message: TranscriptMessage = serde_json::from_value(serde_json::json!({
        "id": 1, "chat_id": 7, "role": "assistant", "content": "Hi",
        "sender": {"kind": "bot", "bot_id": "b2"}, "bot_id": "b1"
    }))
    .unwrap();
    assert_eq!(sender(&message).as_deref(), Some("b2"));
    let person: TranscriptMessage = serde_json::from_value(serde_json::json!({
        "id": 2, "chat_id": 7, "role": "user", "content": "Hi", "sender": {"kind": "person"}
    }))
    .unwrap();
    assert_eq!(sender(&person), None);
    let older: TranscriptMessage = serde_json::from_value(serde_json::json!({
        "id": 3, "chat_id": 7, "role": "assistant", "content": "Hi", "bot_id": "b1"
    }))
    .unwrap();
    assert_eq!(sender(&older).as_deref(), Some("b1"));
}

#[test]
fn a_bot_chat_writes_to_its_bot_and_a_plain_chat_to_nobody() {
    let mut state = AppState::default();
    state.bots.items.push(juno());
    state.chat.selected_chat = 7;
    assert_eq!(write_to(&state), None);
    state.chat.history.chat = 7;
    state.chat.history.started_by = Some("b1".into());
    assert_eq!(
        write_to(&state).as_deref(),
        Some("Juno"),
        "a chat the bot started"
    );
    state.chat.history.started_by = None;
    state.projects.chat_activity.insert(
        7,
        crate::features::conversations::browse::ChatActivity {
            bot_ids: vec!["b1".into()],
            ..Default::default()
        },
    );
    assert_eq!(write_to(&state).as_deref(), Some("Juno"));
    assert_eq!(intro_bot(&state).as_deref(), Some("b1"));
    state.chat.selected_chat = 0;
    state.bots.pending_chat_bot = Some("b1".into());
    assert_eq!(
        intro_bot(&state).as_deref(),
        Some("b1"),
        "a new chat with the bot"
    );
}

fn message(id: usize, role: MessageRole, content: &str) -> ChatMessage {
    ChatMessage {
        attachments: Vec::new(),
        id,
        role,
        content: content.into(),
        plan_request: false,
        tool: None,
        persisted: true,
        reminder_names: Vec::new(),
    }
}

#[test]
fn a_bot_chat_draws_bubbles_with_the_bot_face_opening_its_run() {
    fn fixture() -> Element {
        use_context_provider(crate::platform::clipboard::Clipboard::default);
        let app = use_context_provider(|| {
            let mut state = AppState::default();
            state.bots.items.push(juno());
            state.chat.selected_chat = 7;
            state.projects.chat_activity.insert(
                7,
                crate::features::conversations::browse::ChatActivity {
                    bot_ids: vec!["b1".into()],
                    ..Default::default()
                },
            );
            Signal::new(state)
        });
        crate::features::conversations::transcript::provide(app);
        let messages = vec![
            message(1, MessageRole::User, "Plan my week"),
            message(2, MessageRole::Assistant, "Sure."),
            message(3, MessageRole::Assistant, "Monday is free."),
        ];
        rsx! {
            crate::features::conversations::transcript::ChatTranscript { app, messages,
                style: crate::features::conversations::transcript::TranscriptStyle { scroll_class: "", column_class: "", scroll_style: "" },
                on_scroll_edge: None,
            }
        }
    }
    let mut dom = VirtualDom::new(fixture);
    dom.rebuild_in_place();
    let html = dioxus::ssr::render(&dom);
    assert!(html.contains("chat-message-column  bc-flow"), "{html}");
    assert_eq!(html.matches(" data-bc=\"you\"").count(), 1, "{html}");
    assert_eq!(html.matches("class=\"bc-head\"").count(), 1, "{html}");
    assert!(html.contains("aria-label=\"Open Juno’s page\""), "{html}");
    assert!(html.contains("class=\"bc-bubble lead down\""), "{html}");
    assert!(html.contains("class=\"bc-bubble up\""), "{html}");
    assert!(html.contains("Monday is free."), "{html}");
    // Plain transcript chrome stays out of a messenger.
    assert!(!html.contains("answer-actions"), "{html}");
}

#[test]
fn the_empty_bot_chat_shows_the_bot_and_three_starters() {
    fn fixture() -> Element {
        let app = use_signal(|| {
            let mut state = AppState::default();
            state.bots.items.push(juno());
            state
        });
        rsx! { Intro { app, bot: "b1".to_owned() } }
    }
    let mut dom = VirtualDom::new(fixture);
    dom.rebuild_in_place();
    let html = dioxus::ssr::render(&dom);
    assert!(html.contains("<h1>Juno</h1>"), "{html}");
    assert!(html.contains("<p>Keeps your week in order.</p>"), "{html}");
    assert_eq!(
        html.matches("class=\"bot-empty-starter\"").count(),
        3,
        "{html}"
    );
    assert!(html.contains("What can you do for me?"), "{html}");
}

// Mon 2026-11-30 09:00 UTC.
const MONDAY_NINE: i64 = 1_796_029_200;

#[test]
fn day_lines_open_each_day_and_a_long_pause_in_a_one_to_one_chat() {
    let hour = 3_600;
    let lines = [
        at(Kind::Said, true, Some(MONDAY_NINE - 86_400)),
        at(Kind::Said, false, Some(MONDAY_NINE - 86_400 + 60)),
        at(Kind::Said, true, Some(MONDAY_NINE)),
        at(Kind::Work, false, Some(MONDAY_NINE + 30)),
        at(Kind::Work, false, Some(MONDAY_NINE + 300)),
        at(Kind::Said, false, None),
        at(Kind::Said, true, Some(MONDAY_NINE + 3 * hour)),
    ];
    let placed = layout(&lines, "b1", None, true, |_| 0);
    let days: Vec<_> = placed.iter().map(|bubble| bubble.day).collect();
    assert_eq!(
        days,
        [
            Some(MONDAY_NINE - 86_400),
            None,
            Some(MONDAY_NINE),
            None,
            None,
            None,
            Some(MONDAY_NINE + 3 * hour)
        ],
        "one folded work line counts once, and a reply with no time carries the one before"
    );
    assert_eq!(placed[5].at, Some(MONDAY_NINE + 300));
    // In a group only the day changes draw a line.
    let group = layout(&lines, "b1", None, false, |_| 0);
    assert_eq!(group[6].day, None);
    assert!(group[6].head, "an hour's pause still opens a new run");
}

#[test]
fn a_pause_of_more_than_ten_minutes_breaks_the_run() {
    let lines = [
        at(Kind::Said, false, Some(MONDAY_NINE)),
        at(Kind::Said, false, Some(MONDAY_NINE + GROUP_GAP)),
        at(Kind::Said, false, Some(MONDAY_NINE + 2 * GROUP_GAP + 1)),
    ];
    let placed = layout(&lines, "b1", None, true, |_| 0);
    assert!(
        placed[1].up && !placed[1].head,
        "ten minutes is still the same run"
    );
    assert!(placed[2].head && !placed[1].down);
}

#[test]
fn day_lines_say_today_yesterday_a_weekday_then_the_date() {
    let now = MONDAY_NINE;
    assert_eq!(day_line(now - 4 * 3_600, now, 0), "Today 5:00");
    assert_eq!(day_line(now - 86_400 + 9 * 60, now, 0), "Yesterday 9:09");
    assert_eq!(day_line(now - 3 * 86_400, now, 0), "Friday 9:00");
    assert_eq!(day_line(now - 9 * 86_400, now, 0), "Nov 21 9:00");
    assert_eq!(day_line(now - 365 * 86_400, now, 0), "Nov 30, 2025 9:00");
    // The viewer's offset moves the day: 1:00 UTC Monday is Sunday evening in New York.
    assert_eq!(day_line(now - 8 * 3_600, now, -300), "Yesterday 20:00");
}

#[test]
fn a_chat_a_bot_started_says_where_it_works() {
    use super::place_line;
    let given = place_line("scout", "Scout", Some(("Research lab", None)));
    assert_eq!(given.line, "Research lab, Scout\u{2019}s copy");
    assert_eq!(given.copy.as_deref(), Some("Scout\u{2019}s copy"));
    assert_eq!(given.title, "Works in Scout\u{2019}s copy of Research lab");
    // A project the bot made is its own: just the project.
    let made = place_line("scout", "Scout", Some(("Notes", Some("scout"))));
    assert_eq!((made.line.as_str(), made.copy), ("Notes", None));
    assert_eq!(made.title, "Works in Notes");
    // Another bot's project is still a copy.
    let other = place_line("scout", "Scout", Some(("Notes", Some("atlas"))));
    assert_eq!(other.copy.as_deref(), Some("Scout\u{2019}s copy"));
    let none = place_line("scout", "Scout", None);
    assert_eq!((none.line.as_str(), none.copy), ("", None));
}
