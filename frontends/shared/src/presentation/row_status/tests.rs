use super::*;
use kanto_contracts::{
    attention::AttentionRow,
    bots::BotScope,
    runs::questions::{PendingQuestion, QuestionStatus},
};

#[test]
fn row_status_prioritizes_facts_and_keeps_waiting_groups_stable() {
    use RowStatus::*;
    let priority = [Ask, Question, Limited, Working, Failed, Done, Idle];
    for (i, expected) in priority.into_iter().enumerate() {
        for j in i..priority.len() {
            let on = |rank| rank == i || rank == j;
            let facts = StatusFacts {
                bot_ask: on(0),
                question: on(1),
                limited: on(2),
                working: on(3),
                failed_unseen: on(4),
                done_unseen: on(5),
            };
            assert_eq!(row_status(&facts), expected, "ranks {i} and {j}");
        }
    }

    let mut rows = [
        (Idle, 0),
        (Question, 1),
        (Done, 2),
        (Ask, 3),
        (Question, 4),
        (Ask, 5),
    ];
    waiting_first(&mut rows, |row| row.0);
    assert_eq!(rows.map(|row| row.1), [3, 5, 1, 4, 0, 2]);
}

#[test]
fn row_status_uses_chat_facts_and_settles_only_after_working() {
    use RowStatus::*;
    let mut chat = StoredChatSummary {
        started_by: None,
        running_since: None,
        queued: false,
        unread: 0,
        order: None,
        id: 1,
        title: String::new(),
        updated_at: String::new(),
        seen_through: Some(10),
        last_message_id: Some(11),
        project_id: None,
        bot_ids: vec!["bot".into()],
        limited: false,
        resets_at: None,
        stop: None,
    };
    let mut feed = AttentionFeed {
        rows: vec![],
        count: 0,
    };
    let row = |chat_id, kind| AttentionRow {
        event_id: String::new(),
        kind,
        bot_id: Some("bot".into()),
        project_id: None,
        chat_id: Some(chat_id),
        since: 0,
        seen: false,
    };
    let failed = AttentionKind::FailedRun {
        run_id: "r".into(),
        title: String::new(),
        message: String::new(),
        settled_at: 0,
    };
    feed.rows.extend([row(2, failed.clone()), row(1, failed)]);
    let raw = |feed: &AttentionFeed, chat: &StoredChatSummary, running| {
        row_status(&facts_from(feed, chat, running))
    };

    let working = settle(None, raw(&feed, &chat, true), 0);
    assert_eq!(working.status, Working);
    let failed = raw(&feed, &chat, false);
    assert_eq!(failed, Failed);
    let pending = settle(Some(working), failed, 1);
    assert_eq!(due_at(&pending), Some(5_001));
    assert_eq!(settle(Some(pending), failed, 5_000).status, Working);
    assert_eq!(settle(Some(pending), failed, 5_001).status, Failed);

    feed.rows[1].seen = true;
    assert_eq!(raw(&feed, &chat, false), Done);
    chat.seen_through = chat.last_message_id;
    assert_eq!(raw(&feed, &chat, false), Idle);
    chat.seen_through = None;
    assert_eq!(raw(&feed, &chat, false), Done);
    chat.last_message_id = None;
    assert_eq!(raw(&feed, &chat, false), Idle);

    chat.limited = true;
    assert_eq!(raw(&feed, &chat, true), Limited);
    feed.rows.push(row(
        1,
        AttentionKind::Question {
            question: PendingQuestion {
                id: "q".into(),
                chat_id: 1,
                run_id: "r".into(),
                tool_call_id: "t".into(),
                handoff: None,
                questions: vec![],
                created_at: 0,
                answers: None,
                answered_at: None,
                status: QuestionStatus::Pending,
            },
        },
    ));
    assert_eq!(raw(&feed, &chat, true), Question);
    feed.rows.push(row(
        1,
        AttentionKind::BotAsk {
            ask_id: "a".into(),
            run_id: "r".into(),
            bot_name: "Bot".into(),
            action: String::new(),
            command: None,
            command_truncated: Some(false),
            scope: BotScope::Commands,
        },
    ));
    assert_eq!(raw(&feed, &chat, true), Ask);
    for status in [Ask, Question, Limited, Working] {
        let shown = settle(Some(pending), status, 2);
        assert_eq!((shown.status, due_at(&shown)), (status, None));
    }
    for status in [Done, Idle] {
        let changed = settle(Some(pending), status, 2);
        assert_eq!((changed.status, due_at(&changed)), (Working, Some(5_002)));
        assert_eq!(settle(Some(changed), status, 5_002).status, status);
    }
}
