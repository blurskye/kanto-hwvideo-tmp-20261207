//! The feed over a disposable database that holds one fact of every kind.
use super::*;
use crate::storage::db::queries::attention::fixture as seed;
use crate::storage::db::queries::schedules::{self as q, tests as scheduled};
use kanto_contracts::{
    connectors::*,
    providers::quota::{MeasuredWindow, Period, ResetBenefit, WindowKind},
    runs::questions::{Question, QuestionKind, QuestionOption},
    schedules::*,
    secrets::*,
    tasks::TaskHandle,
};

const NOW: i64 = 1_800_000_000;
const OWNER: &str = "owner";
const BENEFIT: &str = "benefit-1";
const WEEKLY: &str = concat!(
    "weekly-weekly-weekly-weekly-weekly-weekly-weekly-weekly-weekly-weekly-",
    "weekly-weekly-weekly-weekly-weekly-weekly-weekly-weekly-weekly-weekly-",
    "weekly-weekly-weekly-weekly-weekly-weekly-weekly-weekly-weekly-weekly-",
    "weekly-weekly-weekly-weekly-weekly-weekly-week"
);
const LEGACY: &str = "00000000-0000-4000-8000-0000000000c1";
const RESULT: &str = "00000000-0000-4000-8000-0000000000c2";
const BLOCKED: &str = "00000000-0000-4000-8000-0000000000c3";
const UNSUPPORTED: &str = "00000000-0000-4000-8000-0000000000c4";

fn owner() -> Principal {
    Principal::verified(OWNER.into(), "admin".into())
}

fn prompt(header: &str, options: &[&str]) -> String {
    serde_json::to_string(&[Question {
        question: format!("{header} question?"),
        header: Some(header.into()),
        options: options
            .iter()
            .map(|label| QuestionOption {
                label: (*label).into(),
                description: None,
            })
            .collect(),
        multi_select: false,
        kind: QuestionKind::Choice,
        allow_other: false,
    }])
    .unwrap()
}

async fn run(db: &Database, id: &str, chat: i64, state: &str, error: Option<&str>) {
    seed::run(db, id, chat, OWNER, state, error, NOW - 3600).await;
}

async fn ask(db: &Database, id: &str, run: &str, chat: i64, at: i64, header: &str) {
    seed::question(db, id, run, chat, at, &prompt(header, &["Allow", "Deny"])).await;
}

async fn schedule(
    db: &Database,
    id: &str,
    name: &str,
    definition: ScheduleDefinition,
) -> q::Record {
    let mut definition = definition;
    definition.name = name.into();
    let mut tx = db.write_transaction().await.unwrap();
    let input = SaveSchedule {
        id: id.into(),
        expected_revision: 0,
        definition,
    };
    assert!(q::save(&mut tx, OWNER, &input, Some(NOW + 3600), 0)
        .await
        .unwrap());
    let record = q::load(&mut tx, OWNER, id).await.unwrap().unwrap();
    tx.commit().await.unwrap();
    record
}

async fn occurrence(
    db: &Database,
    record: &q::Record,
    id: &str,
    state: OccurrenceState,
    reason: Option<&str>,
    due: i64,
) {
    let hash = crate::schedules::request_hash(&record.definition).unwrap();
    let mut tx = db.write_transaction().await.unwrap();
    assert!(q::insert_occurrence(
        &mut tx,
        record,
        &q::NewOccurrence {
            id,
            operation: id,
            intent_hash: &hash,
            due,
            now: due,
            omitted: 0,
            state,
            reason,
            manual_key: None,
        },
    )
    .await
    .unwrap());
    tx.commit().await.unwrap();
}

/// A schedule whose last occurrence ran and left a report for the owner.
async fn finished_schedule(db: &Database) {
    let record = schedule(db, RESULT, "Nightly review", scheduled::definition()).await;
    occurrence(
        db,
        &record,
        "occurrence-result",
        OccurrenceState::Admitting,
        None,
        NOW - 7200,
    )
    .await;
    let mut tx = db.write_transaction().await.unwrap();
    let found = q::find_occurrence(&mut tx, OWNER, "occurrence-result")
        .await
        .unwrap()
        .unwrap();
    scheduled::accepted_task_in(&mut tx, &found, "run-result", 71, 70, true).await;
    tx.commit().await.unwrap();
    q::bind_work(
        db,
        "occurrence-result",
        &TaskHandle {
            task_id: 71,
            chat_id: 70,
            run_id: "run-result".into(),
        },
    )
    .await
    .unwrap();
    seed::report(db, "run-result", 71, 70, 55, NOW - 7000).await;
}

async fn seed_schedules(db: &Database) {
    let mut unsupported = scheduled::definition();
    unsupported.timing = ScheduleTiming::Once {
        at: NOW + 60,
        timezone: "Nowhere/Land".into(),
    };
    schedule(db, UNSUPPORTED, "Morning review", unsupported).await;
    let blocked = schedule(db, BLOCKED, "Weekly digest", scheduled::definition()).await;
    occurrence(
        db,
        &blocked,
        "occurrence-blocked",
        OccurrenceState::Blocked,
        Some("No task was accepted for this occurrence."),
        NOW - 100,
    )
    .await;
    finished_schedule(db).await;
}

async fn providers(db: &scheduled::Fixture) {
    for (id, label, owner) in [
        ("acct-low", "OpenCode", Some(OWNER)),
        ("acct-out", "Codex", Some(OWNER)),
        ("acct-reset", "Reset", Some(OWNER)),
        // Nobody has signed this one in yet.
        ("acct-new", "Claude", None),
    ] {
        seed::account(db, id, label, owner).await;
    }
    let window = |id: &str, percent: f64, reset: Option<i64>| MeasuredWindow {
        window: kanto_contracts::providers::quota::Window {
            id: id.into(),
            label: id.to_uppercase(),
            kind: WindowKind::Tokens,
            period: Period::Weekly,
            used: None,
            limit: None,
            remaining: None,
            used_percent: Some(percent),
            reset_at: reset.map(|at| {
                chrono::DateTime::from_timestamp(at, 0)
                    .unwrap()
                    .to_rfc3339()
            }),
            breakdown: vec![],
        },
        unit: "percent".into(),
        semantics: "weekly".into(),
        model_ids: vec![],
        operation: None,
    };
    let snapshot = |account: &str, allowed: Option<bool>, windows, benefits| SubjectSnapshot {
        provider_id: "p".into(),
        account_id: account.into(),
        verified_subject: None,
        revision: 1,
        observed_at: NOW - 60,
        observed_at_millis: None,
        fresh_until: NOW + 3000,
        source: "test".into(),
        ordinary_usage_allowed: allowed,
        windows,
        benefits,
        available_reset_count: None,
    };
    let low = snapshot(
        "acct-low",
        Some(true),
        vec![
            window(WEEKLY, 90.0, Some(NOW + 86_400)),
            window("daily", 20.0, Some(NOW + 3600)),
            // Already reset: its percentage no longer says anything.
            window("monthly", 99.0, Some(NOW - 10)),
        ],
        Some(vec![
            ResetBenefit {
                id: BENEFIT.into(),
                expires_at: Some(NOW + 86_400),
                affected_windows: vec![],
                available: true,
            },
            ResetBenefit {
                id: "benefit-late".into(),
                expires_at: Some(NOW + 10 * 86_400),
                affected_windows: vec![],
                available: true,
            },
            ResetBenefit {
                id: "benefit-used".into(),
                expires_at: Some(NOW + 3600),
                affected_windows: vec![],
                available: false,
            },
        ]),
    );
    let out = snapshot(
        "acct-out",
        Some(false),
        vec![window("primary", 40.0, None)],
        Some(vec![ResetBenefit {
            id: BENEFIT.into(),
            expires_at: Some(NOW + 86_400),
            affected_windows: vec![],
            available: true,
        }]),
    );
    let reset = snapshot(
        "acct-reset",
        Some(false),
        vec![window("primary", 100.0, Some(NOW - 10))],
        None,
    );
    let reporting = UsageReporting::new((**db).clone());
    for snapshot in [low, out, reset] {
        reporting.record_quota(OWNER, &snapshot).await.unwrap();
    }
    for (account, windows) in [
        (
            "acct-low",
            vec![
                window(WEEKLY, 94.0, Some(NOW + 86_400)),
                window("daily", 20.0, Some(NOW + 3600)),
                window("monthly", 99.0, Some(NOW - 10)),
            ],
        ),
        ("acct-out", vec![window("secondary", 40.0, None)]),
    ] {
        let mut passive = snapshot(account, None, windows, None);
        passive.observed_at = NOW - 30;
        reporting
            .record_passive_quota(OWNER, &passive)
            .await
            .unwrap();
    }
}

fn connector(id: &str, status: ConnectorStatus) -> ConnectorView {
    ConnectorView {
        definition: ConnectorDefinition {
            id: id.into(),
            revision: 1,
            draft: ConnectorDraft {
                service: ConnectorService::Telegram,
                label: "Telegram".into(),
                bot_id: "bot-kanto".into(),
                access: ConnectorAccess::default(),
            },
        },
        status,
        binding: BotConnectorBinding {
            bot_id: "bot-kanto".into(),
            revision: 1,
            connection_id: Some(id.into()),
        },
        credential_configured: true,
        platform_identity: None,
        last_activity_at: Some(NOW - 1800),
        explanation: "Gave up after 8 reconnects.".into(),
    }
}

fn secret(name: &str, state: SecretState, expires_at: Option<i64>, updated_at: i64) -> SecretView {
    SecretView {
        reference: SecretRef {
            id: format!("id-{name}"),
            revision: 1,
        },
        definition: SecretDefinition {
            owner: kanto_contracts::secrets::SecretOwner::You,
            metadata: None,
            name: name.into(),
            consumers: vec![],
            expires_at,
        },
        state,
        updated_at,
    }
}

fn outside() -> Outside {
    let mut detached = connector("conn-detached", ConnectorStatus::Disconnected);
    detached.binding.connection_id = Some("conn-fine".into());
    let mut unbound = connector("conn-unbound", ConnectorStatus::Disconnected);
    unbound.binding.connection_id = None;
    let mut other_secret = secret(
        "SOON_KEY",
        SecretState::Configured,
        Some(NOW + 3 * DAY),
        NOW - 10_000,
    );
    other_secret.reference.id = "id-SOON_KEY-other".into();
    other_secret.definition.owner = kanto_contracts::secrets::SecretOwner::Project {
        id: "other-project".into(),
    };

    Outside {
        browser_takeovers: Vec::new(),
        connectors: vec![
            connector("conn-down", ConnectorStatus::ReconnectRequired),
            connector("conn-fine", ConnectorStatus::Connected),
            detached,
            unbound,
        ],
        secrets: vec![
            secret(
                "EXPIRED_TOKEN",
                SecretState::Expired,
                Some(NOW - 1000),
                NOW - 9000,
            ),
            secret("REVOKED_KEY", SecretState::Revoked, None, NOW - 5000),
            secret("GONE_KEY", SecretState::Unavailable, None, NOW - 3000),
            secret(
                "SOON_KEY",
                SecretState::Configured,
                Some(NOW + 3 * 86_400),
                NOW - 10_000,
            ),
            other_secret,
            secret(
                "FINE_KEY",
                SecretState::Configured,
                Some(NOW + 30 * 86_400),
                NOW - 10_000,
            ),
        ],
    }
}

async fn fixture() -> scheduled::Fixture {
    let db = scheduled::fixture().await;
    run(&db, "run-ask", 2, "running", None).await;
    run(&db, "run-ask-bot", 3, "running", None).await;
    run(
        &db,
        "run-failed",
        4,
        "failed",
        Some("Three links return 404."),
    )
    .await;
    ask(&db, "q-ask", "run-ask", 2, NOW - 540, "Choice").await;
    crate::storage::db::test_support::execute(&db,
        "insert into bots(id,principal_id,name,icon,agent_id,created_at) values('ask-bot','owner','Bot','','agent',0)"
    ).await.unwrap();
    crate::storage::db::test_support::execute(&db,
        "update agent_runs set request_json=json_set(request_json,'$.bot_id','ask-bot') where id='run-ask-bot'"
    ).await.unwrap();
    let mut tx = db.write_transaction().await.unwrap();
    crate::storage::db::queries::runs::bot_asks::insert_in(
        &mut tx,
        &kanto_contracts::bots::BotAsk {
            id: "ask".into(),
            run_id: "run-ask-bot".into(),
            bot_id: "ask-bot".into(),
            chat_id: 3,
            call_id: Some("command".into()),
            scope: kanto_contracts::bots::BotScope::Commands,
            action: "run a command".into(),
            command: Some("git status".into()),
            command_truncated: Some(false),
            created_at: NOW - 240,
            answer: None,
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    seed_schedules(&db).await;
    providers(&db).await;
    db
}

fn ids(feed: &AttentionFeed) -> Vec<&str> {
    feed.rows.iter().map(|row| row.event_id.as_str()).collect()
}

#[tokio::test]
async fn one_of_each_kind_comes_out_in_band_order_oldest_first() {
    let db = fixture().await;
    let feed = feed(&db, &owner(), outside(), NOW).await.unwrap();
    assert_eq!(WEEKLY.len(), 256);
    assert!(quota_event_id("quota", "acct-low", Some(WEEKLY)).len() < 256);
    let mut quota = vec![
        (NOW - 30, quota_event_id("quota", "acct-low", Some(WEEKLY))),
        (
            NOW - 60,
            quota_event_id("quota", "acct-out", Some("primary")),
        ),
        (NOW - 60, reset_event_id("acct-low", BENEFIT, NOW + DAY)),
        (NOW - 60, reset_event_id("acct-out", BENEFIT, NOW + DAY)),
    ];
    quota.sort();
    let mut expected: Vec<String> = vec![
        "account:acct-new".into(),
        "question:q-ask".into(),
        "bot-ask:ask".into(),
        // No start time (0) first, then oldest to newest.
        format!("schedule-blocked:{UNSUPPORTED}"),
        "run-failed:run-failed".into(),
        "connector:conn-down".into(),
        format!("schedule-blocked:{BLOCKED}"),
        format!("secret:id-SOON_KEY-other:warning:{}", NOW + 3 * DAY),
        format!("secret:id-SOON_KEY:warning:{}", NOW + 3 * DAY),
        "secret:id-REVOKED_KEY:revoked:none".into(),
        "secret:id-GONE_KEY:unavailable:none".into(),
        format!("secret:id-EXPIRED_TOKEN:expired:{}", NOW - 1000),
    ];
    expected.extend(quota.into_iter().map(|(_, id)| id));
    assert_eq!(
        ids(&feed),
        expected.iter().map(String::as_str).collect::<Vec<_>>()
    );
    assert_eq!(
        feed.count, 7,
        "only Needs you rows count; upkeep and quota do not"
    );
    assert!(feed.rows.iter().all(|row| !row.seen));
    assert!(feed.rows.iter().all(|row| valid_event_id(&row.event_id)));
}

#[tokio::test]
async fn unreadable_copy_reviews_do_not_hide_pending_questions() {
    let db = fixture().await;
    crate::storage::db::test_support::execute(&db, "update bots set engine='{' where id='ask-bot'")
        .await
        .unwrap();
    let current = feed(&db, &owner(), outside(), NOW).await.unwrap();
    assert!(ids(&current).contains(&"question:q-ask"));
}

#[tokio::test]
async fn feed_bound_keeps_requests_ahead_of_upkeep() {
    let db = scheduled::fixture().await;
    let mut rows = (0..MAX_ROWS)
        .map(|i| {
            row(
                format!("quota:{i}"),
                AttentionKind::QuotaLow {
                    account_id: "account".into(),
                    window: "Weekly".into(),
                    used_percent: 94.0,
                    resets_at: None,
                },
                NOW,
            )
        })
        .collect::<Vec<_>>();
    rows.push(account_row(
        "waiting".into(),
        "openai".into(),
        "Waiting".into(),
        NOW,
    ));
    let projected = finish(&db, OWNER, rows).await.unwrap();
    assert_eq!(projected.rows.len(), MAX_ROWS + 1);
    let bounded = page(projected, None).unwrap().feed;
    assert_eq!(bounded.rows.len(), MAX_ROWS);
    assert_eq!(bounded.count, 1, "only Needs you rows count");
    assert_eq!(bounded.rows[0].event_id, "account:waiting");
}

#[tokio::test]
async fn long_questions_fit_the_feed_byte_budget_without_changing_the_total() {
    use kanto_contracts::runs::questions::{AskUser, PendingQuestion, QuestionStatus};

    let db = scheduled::fixture().await;
    let body = AskUser {
        questions: vec![
            Question {
                question: "🙂".repeat(2000),
                header: None,
                options: (0..4)
                    .map(|n| QuestionOption {
                        label: format!("Choice {n}"),
                        description: Some("🙂".repeat(2000)),
                    })
                    .collect(),
                multi_select: false,
                kind: QuestionKind::Choice,
                allow_other: false,
            };
            4
        ],
    };
    body.validate_for_ask_user().unwrap();
    let mut rows = vec![account_row(
        "waiting".into(),
        "openai".into(),
        "Waiting".into(),
        NOW - 1,
    )];
    rows.extend((0..PENDING_QUESTION_LIMIT as i64).map(|i| {
        row(
            format!("question:{i:02}"),
            AttentionKind::Question {
                question: PendingQuestion {
                    id: format!("{i:02}"),
                    chat_id: i,
                    run_id: format!("run-{i}"),
                    tool_call_id: "ask".into(),
                    handoff: None,
                    questions: body.questions.clone(),
                    created_at: NOW,
                    answers: None,
                    answered_at: None,
                    status: QuestionStatus::Pending,
                },
            },
            NOW,
        )
    }));
    rows.push(row(
        "changes:example".into(),
        AttentionKind::Changes {
            target: kanto_contracts::bots::BotChangeTarget {
                bot_id: "bot".into(),
                project_id: "project".into(),
            },
            revision: "example".into(),
            scan_fault: None,
            files: 1,
            added: 1,
            removed: 0,

            branch: None,
        },
        NOW,
    ));
    let projected = finish(&db, OWNER, rows).await.unwrap();
    assert!(serde_json::to_vec(&projected).unwrap().len() > MAX_FEED_BYTES);
    let bounded = page(projected, None).unwrap().feed;
    assert!(serde_json::to_vec(&bounded).unwrap().len() <= MAX_FEED_BYTES);
    assert_eq!(bounded.count as usize, PENDING_QUESTION_LIMIT + 2);
    assert!(!ids(&bounded).contains(&"changes:example"));
    assert!(bounded.rows.len() < bounded.count as usize);
    assert_eq!(bounded.rows[0].event_id, "account:waiting");
    assert_eq!(bounded.rows[1].event_id, "question:00");
}

#[tokio::test]
async fn each_row_names_what_it_is_about_and_never_a_value() {
    let db = fixture().await;
    let current = feed(&db, &owner(), outside(), NOW).await.unwrap();
    let find = |id: &str| {
        current
            .rows
            .iter()
            .find(|r| r.event_id == id)
            .unwrap_or_else(|| panic!("Missing {id}; have {:?}", ids(&current)))
    };
    assert!(matches!(
        &find("question:q-ask").kind,
        AttentionKind::Question { question } if question.id == "q-ask" && question.chat_id == 2
    ));
    assert!(matches!(
        &find("bot-ask:ask").kind,
        AttentionKind::BotAsk { run_id, .. } if run_id == "run-ask-bot"
    ));
    assert_eq!(find("bot-ask:ask").chat_id, Some(3));
    let failed = find("run-failed:run-failed");
    assert_eq!(failed.since, NOW - 3600);
    assert!(matches!(
        &failed.kind,
        AttentionKind::FailedRun { title, message, .. }
            if title == "Chat 4" && message == "Three links return 404."
    ));
    let connector = find("connector:conn-down");
    assert_eq!(connector.bot_id.as_deref(), Some("bot-kanto"));
    let unsupported = find(&format!("schedule-blocked:{UNSUPPORTED}"));
    assert!(matches!(
        &unsupported.kind,
        AttentionKind::ScheduleBlocked { title, reason, .. }
            if title == "Morning review" && reason == schedules::IANA_UNAVAILABLE
    ));
    assert!(matches!(
        &find(&format!("schedule-blocked:{BLOCKED}")).kind,
        AttentionKind::ScheduleBlocked { reason, .. } if reason.contains("No task was accepted")
    ));
    assert!(matches!(
        &find(&format!("secret:id-SOON_KEY:warning:{}", NOW + 3 * DAY)).kind,
        AttentionKind::SecretExpiring {
            state: SecretState::Configured,
            ..
        }
    ));
    assert!(matches!(
        &find("account:acct-new").kind,
        AttentionKind::AccountSignIn { label, .. } if label == "Claude"
    ));
    assert!(matches!(
        &find(&quota_event_id("quota", "acct-low", Some(WEEKLY))).kind,
        AttentionKind::QuotaLow { window, used_percent, resets_at: Some(at), .. }
            if window == &WEEKLY.to_uppercase() && *used_percent == 94.0 && *at == NOW + DAY
    ));
    // The provider said ordinary use is off, so its fullest window reads as spent.
    assert!(matches!(
        &find(&quota_event_id("quota", "acct-out", Some("primary"))).kind,
        AttentionKind::QuotaLow { used_percent, .. } if *used_percent == 100.0
    ));
    let reset = find(&reset_event_id("acct-low", BENEFIT, NOW + DAY));
    assert!(matches!(
        &reset.kind,
        AttentionKind::ResetExpiring { account_id, benefit_id, expires_at }
            if account_id == "acct-low" && benefit_id == BENEFIT && *expires_at == NOW + DAY
    ));
    let wire = serde_json::to_string(&current).unwrap();
    for absent in ["FINE_KEY", "conn-fine", "conn-detached", "conn-unbound"] {
        assert!(!wire.contains(absent), "{absent} does not need attention");
    }

    let stale = feed(&db, &owner(), outside(), NOW + 3000).await.unwrap();
    assert!(stale.rows.iter().all(|row| {
        !matches!(
            row.kind,
            AttentionKind::QuotaLow { .. } | AttentionKind::ResetExpiring { .. }
        )
    }));
}

#[tokio::test]
async fn dismissing_hides_informational_rows_for_the_principal_only() {
    let db = fixture().await;
    let caller = db.caller(OWNER).await;
    let reset = reset_event_id("acct-low", BENEFIT, NOW + DAY);
    let events = ["run-failed:run-failed", reset.as_str()];
    for event in events {
        dismiss(&caller, event, NOW).await.unwrap();
        // Marking again keeps the first mark.
        dismiss(&caller, event, NOW + 5).await.unwrap();
    }
    let after = feed(&db, &owner(), outside(), NOW).await.unwrap();
    for gone in events {
        assert!(
            !ids(&after).contains(&gone),
            "{gone} stays hidden once seen"
        );
    }
    let other_reset = reset_event_id("acct-out", BENEFIT, NOW + DAY);
    assert!(ids(&after).contains(&other_reset.as_str()));
    assert_eq!(after.rows.len(), 14);
    let seen_at = seed::seen_at(&db, OWNER, "run-failed:run-failed").await;
    assert_eq!(seen_at, Some(NOW));

    feed(&db, &owner(), outside(), NOW + RECENT + 1)
        .await
        .unwrap();
    for event in events {
        assert_eq!(seed::seen_at(&db, OWNER, event).await, None);
    }
}

#[tokio::test]
async fn marking_seen_cannot_dismiss_requests_or_warnings() {
    let db = fixture().await;
    let caller = db.caller(OWNER).await;
    let events = [
        "question:q-ask".to_owned(),
        format!("secret:id-SOON_KEY:warning:{}", NOW + 3 * DAY),
        quota_event_id("quota", "acct-low", Some(WEEKLY)),
    ];
    for event in &events {
        let error = dismiss(&caller, event, NOW).await.unwrap_err();
        assert!(error.downcast_ref::<NotAnEvent>().is_some(), "{event}");
        assert_eq!(seed::seen_at(&db, OWNER, event).await, None);
    }
}

#[tokio::test]
async fn only_attention_events_can_be_marked_seen() {
    let db = fixture().await;
    let caller = db.caller(OWNER).await;
    for bad in [
        "",
        "run-failed:",
        "unknown:7",
        "question:1\n2",
        "run-failed:future-run",
        "run-failed:run-ask",
        "connector:conn-down",
        "secret:id-REVOKED_KEY:revoked:none",
    ] {
        let error = dismiss(&caller, bad, NOW).await.unwrap_err();
        assert!(error.downcast_ref::<NotAnEvent>().is_some(), "{bad:?}");
    }
    let rows = seed::seen_count(&db).await;
    assert_eq!(rows, 0);
}

#[tokio::test]
async fn another_principal_sees_none_of_this() {
    let db = fixture().await;
    let caller = db.caller("other").await;
    let other = Principal::verified("other".into(), "admin".into());
    let theirs = feed(&db, &other, Outside::default(), NOW).await.unwrap();
    // The unclaimed account is open to any administrator; nothing else is theirs.
    assert_eq!(ids(&theirs), ["account:acct-new"]);
    let error = dismiss(&caller, "run-failed:run-failed", NOW)
        .await
        .unwrap_err();
    assert!(error.downcast_ref::<NotAnEvent>().is_some());
    let mine = feed(&db, &owner(), outside(), NOW).await.unwrap();
    assert!(ids(&mine).contains(&"run-failed:run-failed"));
}

#[tokio::test]
async fn old_failures_and_replaced_attempts_are_not_news() {
    let db = fixture().await;
    let me = owner();
    let feed_at = |at| feed(&db, &me, Outside::default(), at);
    assert!(ids(&feed_at(NOW).await.unwrap()).contains(&"run-failed:run-failed"));
    let eight_days = NOW + 8 * 86_400;
    assert!(!ids(&feed_at(eight_days).await.unwrap()).contains(&"run-failed:run-failed"));
    run(&db, "run-retry", 4, "running", None).await;
    seed::retry_of(&db, "run-retry", "run-failed").await;
    assert!(!ids(&feed_at(NOW).await.unwrap()).contains(&"run-failed:run-failed"));

    for index in 0..FAILED_LIMIT {
        let id = format!("failed-page-{index:02}");
        seed::run(&db, &id, 4, OWNER, "failed", None, NOW - 100).await;
    }
    seed::run(&db, "newest", 4, OWNER, "failed", None, NOW - 10).await;
    let first = feed_at(NOW).await.unwrap();
    assert!(!ids(&first).contains(&"run-failed:newest"));
    for row in first
        .rows
        .iter()
        .filter(|row| matches!(row.kind, AttentionKind::FailedRun { .. }))
    {
        dismiss(&db.caller(OWNER).await, &row.event_id, NOW)
            .await
            .unwrap();
    }
    assert!(ids(&feed_at(NOW).await.unwrap()).contains(&"run-failed:newest"));
}

#[tokio::test]
async fn a_skipped_run_does_not_ask_for_attention() {
    let db = fixture().await;
    let record = schedule(&db, LEGACY, "Reading pass", scheduled::definition()).await;
    occurrence(
        &db,
        &record,
        "occurrence-confirm",
        OccurrenceState::Skipped,
        None,
        NOW,
    )
    .await;
    let attention = feed(&db, &owner(), outside(), NOW).await.unwrap();
    assert!(!attention
        .rows
        .iter()
        .any(|row| row.event_id.contains("occurrence-confirm")));
    assert!(
        seed::notification_kinds(&db, OWNER, "schedule-confirm:occurrence-confirm")
            .await
            .is_empty()
    );
}

#[tokio::test]
async fn scheduled_results_never_enter_the_attention_feed() {
    let db = fixture().await;
    let event = "schedule-result:occurrence-result";
    let when = NOW;
    let principal = owner();
    let before = feed(&db, &principal, outside(), when).await.unwrap();
    assert!(before.rows.iter().all(|row| row.event_id != event));
    let mut tx = db.write_transaction().await.unwrap();
    q::save_outcome_in(
        &mut tx,
        "occurrence-result",
        ScheduleOutcome::NothingChanged,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let after = feed(&db, &principal, outside(), when).await.unwrap();
    assert!(after.rows.iter().all(|row| row.event_id != event));
}
