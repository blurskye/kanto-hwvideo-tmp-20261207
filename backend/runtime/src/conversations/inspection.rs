use crate::conversations::StoredMessage;
use crate::identity::caller::AuthenticatedCaller;
use crate::storage::db::queries::conversations::{inspection as inspection_queries, save_message};
use crate::storage::db::queries::settings_context_memory;
use crate::storage::db::Database;
use kanto_contracts::inspection::*;

/// One page of captured context for trusted internal readers, already authorized
/// by their caller. Caller-facing reads use [`page_for_caller`].
pub async fn page(db: &Database, request: &InspectionRequest) -> anyhow::Result<InspectionPage> {
    anyhow::ensure!(request.valid(), "Invalid inspection page");
    let mut rows = records(db, request).await?;
    // A baseline is prompt-wide, not an append at its later capture timestamp.
    // Select only the known main-baseline labels, never a subagent's system row.
    let baseline_id = if request.message_id.is_none() {
        inspection_queries::baseline_id(db, request.chat_id).await?
    } else {
        None
    };
    let baseline = if let Some(id) = baseline_id {
        records(
            db,
            &InspectionRequest {
                chat_id: request.chat_id,
                message_id: Some(id),
                ..Default::default()
            },
        )
        .await?
        .into_iter()
        .next()
    } else {
        None
    };
    let more = rows.len() > 10;
    rows.truncate(10);
    let next_before = more.then(|| rows.last().unwrap().id);
    rows.reverse();
    let metrics = inspection_queries::latest_metrics(db, request.chat_id).await?;
    Ok(InspectionPage {
        baseline,
        injections: rows,
        next_before,
        metrics,
    })
}

/// Reads captured context and checks both chat access and the original caller proof.
pub async fn page_for_caller(
    caller: &AuthenticatedCaller,
    request: &InspectionRequest,
) -> anyhow::Result<InspectionPage> {
    let db = &caller.resources().store.database;
    let principal = caller.principal().user_id();
    let mut tx = db.transaction().await?;
    settings_context_memory::authorize(&mut tx, principal, Some(request.chat_id)).await?;
    tx.commit().await?;
    let rows = page(db, request).await?;
    let mut tx = db.transaction().await?;
    settings_context_memory::authorize(&mut tx, principal, Some(request.chat_id)).await?;
    caller.verify_in_transaction(&mut tx).await?;
    tx.commit().await?;
    Ok(rows)
}

async fn records(db: &Database, request: &InspectionRequest) -> anyhow::Result<Vec<Injection>> {
    let rows = inspection_queries::injection_rows(
        db,
        &inspection_queries::InjectionQuery {
            chat_id: request.chat_id,
            before: request.before.unwrap_or(i64::MAX),
            message_id: request.message_id,
        },
    )
    .await?;
    let scrub = crate::credentials::scrub::Scrubber::load(db).await?;
    Ok(rows
        .into_iter()
        .map(
            |(id, label, role, text, _total, mut after_message, mut after_tool_call, position)| {
                // Older replay captures do not prove their original insertion position.
                let mut position_known =
                    !label.contains("replayed data") && label != "System prompt update";
                if let Some(raw) = position {
                    let anchor = serde_json::from_str::<CapturePosition>(&raw)
                        .ok()
                        .and_then(|p| p.after_message)
                        .filter(|id| *id >= 0);
                    position_known = anchor.is_some();
                    if let Some(anchor) = anchor {
                        if after_message != Some(anchor) {
                            after_tool_call = None;
                        }
                        after_message = Some(anchor);
                    }
                }
                let text = scrub.redact_output(&text);
                let total_chars = text.chars().count() as u64;
                Injection {
                    id,
                    label: scrub.redact_output(&label).chars().take(1024).collect(),
                    role: scrub.redact_output(&role).chars().take(64).collect(),
                    text: text
                        .chars()
                        .skip(request.offset as usize)
                        .take(4096)
                        .collect(),
                    total_chars,
                    after_message,
                    after_tool_call: after_tool_call
                        .map(|s| scrub.redact_output(&s).chars().take(256).collect()),
                    position_known,
                }
            },
        )
        .collect())
}

/// Record an injected context row with no known logical position.
pub async fn record(
    database: &Database,
    chat: i64,
    label: &str,
    role: &str,
    text: &str,
) -> anyhow::Result<()> {
    record_position(database, chat, label, role, text, None).await
}

/// Explicit logical placement for replay seeding and compacted replacement input.
/// None means the original position is unavailable; zero is before the first user.
pub async fn record_at(
    database: &Database,
    chat: i64,
    label: &str,
    role: &str,
    text: &str,
    after_message: Option<i64>,
) -> anyhow::Result<()> {
    record_position(
        database,
        chat,
        label,
        role,
        text,
        Some(CapturePosition {
            after_message,
            compaction_id: None,
        }),
    )
    .await
}

async fn record_position(
    database: &Database,
    chat: i64,
    label: &str,
    role: &str,
    text: &str,
    position: Option<CapturePosition>,
) -> anyhow::Result<()> {
    let captured = capture_message(chat, label, role, text, position)?;
    save_message(database, &captured).await.map(|_| ())
}

/// Pure existing presentation/capture preparation; original native memory owns
/// its final SAME-writer authority/policy/cancellation check before persistence.
pub(crate) fn capture_message(
    chat: i64,
    label: &str,
    role: &str,
    text: &str,
    position: Option<CapturePosition>,
) -> anyhow::Result<StoredMessage> {
    anyhow::ensure!(
        text.len() <= 512 * 1024,
        "Injected context exceeds inspection limit."
    );
    // SQL text slicing is not a lossless representation of embedded NULs
    // (and PostgreSQL text rejects them). Do not mislabel a prefix as complete.
    let unavailable = text.contains('\0');
    let label = if unavailable {
        format!("Capture unavailable · {label}")
    } else {
        label.to_owned()
    };
    let (role, text) = if unavailable {
        (
            "not captured",
            "This context contains NUL characters and cannot be displayed losslessly. The model input was not changed.",
        )
    } else {
        (role, text)
    };
    Ok(StoredMessage {
        steered: false,
        bot_id: None,
        attachments: Vec::new(),
        id: 0,
        chat_id: chat,
        role: "runtime_injection".into(),
        content: text.into(),
        tool_name: None,
        tool_title: Some(label),
        tool_target: Some(role.into()),
        tool_success: None,
        tool_presentation_json: position.map(|p| serde_json::to_string(&p)).transpose()?,
        provider_payload_json: None,
    })
}

/// Record a request-metrics row. Metrics are never part of the model input.
pub async fn record_metrics(
    database: &Database,
    chat: i64,
    metrics: &RequestMetrics,
) -> anyhow::Result<()> {
    save_message(
        database,
        &StoredMessage {
            steered: false,
            bot_id: None,
            attachments: Vec::new(),
            id: 0,
            chat_id: chat,
            role: "runtime_metrics".into(),
            content: serde_json::to_string(metrics)?,
            tool_name: None,
            tool_title: None,
            tool_target: None,
            tool_success: None,
            tool_presentation_json: None,
            provider_payload_json: None,
        },
    )
    .await
    .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::db::queries::conversations::create_chat;

    async fn fixture() -> (Database, i64, i64) {
        let database = Database::connect("sqlite::memory:").await.unwrap();
        crate::storage::db::migrations::canonical::migrate(&database)
            .await
            .unwrap();
        let chat = create_chat(&database, "Order").await.unwrap();
        let other = create_chat(&database, "Other").await.unwrap();
        (database, chat, other)
    }

    async fn message(database: &Database, chat: i64, role: &str, payload: Option<String>) -> i64 {
        save_message(
            database,
            &StoredMessage {
                steered: false,
                bot_id: None,
                attachments: Vec::new(),
                id: 0,
                chat_id: chat,
                role: role.into(),
                content: "fixture".into(),
                tool_name: None,
                tool_title: None,
                tool_target: None,
                tool_success: None,
                tool_presentation_json: None,
                provider_payload_json: payload,
            },
        )
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn baseline_survives_paging_and_anchors_never_cross_chats_or_expose_native_replay() {
        let (database, chat, other) = fixture().await;
        let user = message(&database, chat, "user", None).await;
        record(&database, chat, "System prompt", "system", "baseline")
            .await
            .unwrap();
        record(&database, chat, "Runtime context", "user", "first data")
            .await
            .unwrap();
        let req = InspectionRequest {
            chat_id: chat,
            ..Default::default()
        };
        let first = page(&database, &req).await.unwrap();
        let baseline = first.baseline.unwrap();
        assert_eq!(first.injections[1].after_message, Some(user));
        let assistant = message(&database, chat, "assistant", Some(serde_json::json!({"tool_calls":[{"id":"call-fixture"}],"native":{"encrypted_content":"NEVER DISPLAY NATIVE"}}).to_string())).await;
        message(&database, other, "user", None).await;
        for index in 0..12 {
            record(
                &database,
                chat,
                "Tail file",
                "user",
                &format!("tail {index}"),
            )
            .await
            .unwrap();
        }
        let latest = page(&database, &req).await.unwrap();
        assert_eq!(latest.injections.len(), 10);
        assert_eq!(latest.baseline.as_ref().unwrap().id, baseline.id);
        assert!(latest
            .injections
            .iter()
            .all(|e| e.after_message == Some(assistant)
                && e.after_tool_call.as_deref() == Some("call-fixture")));
        assert!(!serde_json::to_string(&latest)
            .unwrap()
            .contains("NEVER DISPLAY NATIVE"));
        let older = page(
            &database,
            &InspectionRequest {
                before: latest.next_before,
                ..req.clone()
            },
        )
        .await
        .unwrap();
        assert_eq!(older.baseline.as_ref().unwrap().id, baseline.id);
        assert!(older
            .injections
            .iter()
            .all(|e| e.id < latest.injections[0].id));
        record_at(
            &database,
            chat,
            "Compaction · Harness",
            "continuation context",
            "continuation",
            Some(user),
        )
        .await
        .unwrap();
        let replacement = page(&database, &req)
            .await
            .unwrap()
            .injections
            .pop()
            .unwrap();
        assert_eq!(replacement.after_message, Some(user));
        assert!(replacement.after_tool_call.is_none());
        assert!(replacement.position_known);
        record_at(&database, chat, "Replayed data", "user", "old bytes", None)
            .await
            .unwrap();
        assert!(
            !page(&database, &req)
                .await
                .unwrap()
                .injections
                .last()
                .unwrap()
                .position_known
        );
    }

    #[tokio::test]
    async fn inspection_only_returns_bounded_display_records_in_the_requested_chat() {
        let (database, chat, other) = fixture().await;
        record(
            &database,
            chat,
            "System prompt",
            "system",
            &"界".repeat(8000),
        )
        .await
        .unwrap();
        record(&database, other, "Other", "user", "not this chat")
            .await
            .unwrap();
        let req = InspectionRequest {
            chat_id: chat,
            ..Default::default()
        };
        let first = page(&database, &req).await.unwrap();
        assert_eq!(first.injections.len(), 1);
        assert_eq!(first.injections[0].text.chars().count(), 4096);
        let next = page(
            &database,
            &InspectionRequest {
                message_id: Some(first.injections[0].id),
                offset: 4096,
                ..req.clone()
            },
        )
        .await
        .unwrap();
        assert_eq!(next.injections[0].text.chars().count(), 3904);
        let wrong = page(
            &database,
            &InspectionRequest {
                chat_id: other,
                message_id: Some(first.injections[0].id),
                ..req
            },
        )
        .await
        .unwrap();
        assert!(wrong.injections.is_empty());
        record(&database, chat, "NUL fixture", "user", "before\0after")
            .await
            .unwrap();
        let captures = page(
            &database,
            &InspectionRequest {
                chat_id: chat,
                ..Default::default()
            },
        )
        .await
        .unwrap();
        let unavailable = captures.injections.last().unwrap();
        assert_eq!(unavailable.role, "not captured");
        assert!(unavailable.label.contains("unavailable"));
        assert!(unavailable.text.contains("model input was not changed"));
        assert!(!unavailable.text.contains('\0'));
    }
}
