//! Media CAS and dispatch journal. Production SQL stays in this owner.
use crate::storage::db::{Database, Transaction};
use kanto_contracts::media_settings::*;

pub(crate) async fn authorize(
    tx: &mut Transaction<'_>,
    principal: &str,
    project: Option<&str>,
) -> anyhow::Result<()> {
    crate::storage::db::queries::credentials::named::authorize(tx, principal, project, true).await
}
pub(crate) async fn load(
    tx: &mut Transaction<'_>,
    principal: &str,
) -> anyhow::Result<MediaSettingsView> {
    let row: Option<(i64, String)> =
        sqlx::query_as("select revision,payload from media_settings where principal_id=$1")
            .bind(principal)
            .fetch_optional(&mut **tx.transaction_mut())
            .await?;
    match row {
        Some((revision, payload)) => {
            anyhow::ensure!(payload.len() <= 65536, "Media settings exceed bounds.");
            Ok(MediaSettingsView {
                revision,
                settings: serde_json::from_str(&payload)?,
            })
        }
        None => Ok(MediaSettingsView {
            revision: 0,
            settings: Default::default(),
        }),
    }
}
pub(crate) async fn save(
    tx: &mut Transaction<'_>,
    principal: &str,
    request: &SaveMediaSettings,
) -> anyhow::Result<Option<MediaSettingsView>> {
    let current = load(tx, principal).await?;
    if current.revision != request.expected_revision {
        return Ok(None);
    }
    let revision = current
        .revision
        .checked_add(1)
        .ok_or_else(|| anyhow::anyhow!("Media revision exhausted."))?;
    let payload = serde_json::to_string(&request.settings)?;
    let changed = if current.revision == 0 {
        sqlx::query("insert into media_settings(principal_id,revision,payload) values($1,1,$2) on conflict(principal_id) do nothing")
            .bind(principal).bind(payload).execute(&mut **tx.transaction_mut()).await?.rows_affected()
    } else {
        sqlx::query("update media_settings set revision=$1,payload=$2 where principal_id=$3 and revision=$4")
            .bind(revision).bind(payload).bind(principal).bind(current.revision).execute(&mut **tx.transaction_mut()).await?.rows_affected()
    };
    Ok((changed == 1).then(|| MediaSettingsView {
        revision,
        settings: request.settings.clone(),
    }))
}
pub(crate) const MAX_VIEW_BYTES: usize = 65536;
pub(crate) const STARTUP_BATCH_SIZE: i64 = 64;

pub(crate) fn decode_view(json: &str, id: &str) -> anyhow::Result<MediaOperationView> {
    anyhow::ensure!(
        json.len() <= MAX_VIEW_BYTES,
        "Media projection exceeds bounds."
    );
    let view: MediaOperationView = serde_json::from_str(json)?;
    anyhow::ensure!(
        view.operation_id == id,
        "Media projection names a different operation."
    );
    Ok(view)
}

/// Not serialized across ingress.
pub(crate) struct Operation {
    pub view: MediaOperationView,
    pub project: String,
    pub transcript: Option<TranscriptionResult>,
}
pub(crate) async fn operation(
    tx: &mut Transaction<'_>,
    principal: &str,
    id: &str,
) -> anyhow::Result<Option<Operation>> {
    let row: Option<(String, String, Option<String>, String)> = sqlx::query_as("select view_json,project_id,transcript,state from media_operations where principal_id=$1 and operation_id=$2")
        .bind(principal).bind(id).fetch_optional(&mut **tx.transaction_mut()).await?;
    row.map(|(view, project, transcript, state)| {
        anyhow::ensure!(
            transcript
                .as_ref()
                .is_none_or(|s| s.len() <= MAX_TRANSCRIPT_BYTES),
            "Media projection exceeds bounds."
        );
        let view = decode_view(&view, id)?;
        anyhow::ensure!(
            view.operation_id == id && view.project_id == project && state_id(view.state) == state,
            "Media projection is unavailable."
        );
        Ok(Operation {
            view,
            project,
            transcript: transcript
                .as_deref()
                .map(serde_json::from_str)
                .transpose()?,
        })
    })
    .transpose()
}
pub(crate) async fn accept(
    tx: &mut Transaction<'_>,
    principal: &str,
    project: &str,
    view: &MediaOperationView,
    now: i64,
) -> anyhow::Result<bool> {
    Ok(sqlx::query("insert into media_operations(operation_id,principal_id,project_id,revision,view_json,state,updated_at) values($1,$2,$3,1,$4,'accepted',$5) on conflict(operation_id) do nothing")
        .bind(&view.operation_id).bind(principal).bind(project).bind(serde_json::to_string(view)?).bind(now)
        .execute(&mut **tx.transaction_mut()).await?.rows_affected() == 1)
}
pub(crate) async fn transition(
    tx: &mut Transaction<'_>,
    principal: &str,
    view: &MediaOperationView,
    expected: i64,
    transcript: Option<&TranscriptionResult>,
    now: i64,
) -> anyhow::Result<bool> {
    let state = state_id(view.state);
    let transcript = transcript.map(serde_json::to_string).transpose()?;
    anyhow::ensure!(
        transcript
            .as_ref()
            .is_none_or(|s| s.len() <= MAX_TRANSCRIPT_BYTES),
        "Media transcript exceeds bounds."
    );
    Ok(sqlx::query("update media_operations set revision=$1,view_json=$2,state=$3,transcript=coalesce($4,transcript),updated_at=$5 where principal_id=$6 and operation_id=$7 and revision=$8")
        .bind(view.revision).bind(serde_json::to_string(view)?).bind(state).bind(transcript).bind(now)
        .bind(principal).bind(&view.operation_id).bind(expected).execute(&mut **tx.transaction_mut()).await?.rows_affected() == 1)
}
/// Daemon startup calls before opening ingress. Accepted/dispatch/import states
/// are not replayable after loss of the supervisor.
pub(crate) async fn recover(database: &Database) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    let now = i64::try_from(crate::storage::unix_timestamp()?)?;
    let mut after = None::<String>;
    loop {
        let rows: Vec<(String, String, Option<Vec<u8>>, i64, bool)> = sqlx::query_as(
            "select operation_id,project_id,case when typeof(view_json)='text'
                    and length(cast(view_json as blob)) <= $2 then cast(view_json as blob) end,
                    revision,state='accepted' from media_operations
             where ($1 is null or operation_id>$1) and state in ('accepted','dispatching','importing')
             order by operation_id limit $3",
        )
        .bind(after.as_deref())
        .bind(MAX_VIEW_BYTES as i64)
        .bind(STARTUP_BATCH_SIZE)
        .fetch_all(&mut **tx.transaction_mut())
        .await?;
        let Some((last, ..)) = rows.last() else { break };
        after = Some(last.clone());
        for (id, project, bytes, revision, accepted) in rows {
            let json = bytes
                .as_deref()
                .and_then(|bytes| std::str::from_utf8(bytes).ok());
            let next = revision
                .checked_add(1)
                .ok_or_else(|| anyhow::anyhow!("Media revision exhausted."))?;
            // The durable state says whether a request may already have been sent.
            let (state, explanation) = if accepted {
                (
                    MediaState::FailedBeforeDispatch,
                    "Runtime restarted before this operation was sent. Nothing was sent.",
                )
            } else {
                (
                    MediaState::OutcomeUnknown,
                    "Kanto restarted before the result was saved. The provider may still finish and bill for it. Nothing was retried.",
                )
            };
            let projection = match json.and_then(|json| decode_view(json, &id).ok()) {
                Some(mut view) if view.operation_id == id && view.project_id == project => {
                    view.revision = next;
                    view.state = state;
                    view.explanation = Some(explanation.into());
                    Some(serde_json::to_string(&view)?)
                }
                _ => {
                    tracing::warn!(operation_id = %id, "Media operation projection is unavailable");
                    // Keep the unreadable projection unavailable; do not invent its missing fields.
                    None
                }
            };
            sqlx::query("update media_operations set revision=$1,view_json=coalesce($2,view_json),state=$3,updated_at=$4 where operation_id=$5")
                .bind(next).bind(projection).bind(state_id(state)).bind(now).bind(id)
                .execute(&mut **tx.transaction_mut()).await?;
        }
    }
    tx.commit().await
}

/// Whether an operation may still reserve capacity or send: journaled for this project,
/// not settled and not cancelled. Reservation and every send check this in their own
/// writer, so a request cancelled after admission starts no new send.
pub(crate) async fn dispatchable(
    tx: &mut Transaction<'_>,
    principal: &str,
    operation: &str,
    project: &str,
) -> anyhow::Result<bool> {
    let json: Option<String> = sqlx::query_scalar("select view_json from media_operations where principal_id=$1 and operation_id=$2 and project_id=$3 and state in ('accepted','dispatching') and cancel_requested_at is null")
        .bind(principal).bind(operation).bind(project).fetch_optional(&mut **tx.transaction_mut()).await?;
    Ok(json.is_some_and(|json| decode_view(&json, operation).is_ok()))
}
/// Keeps a cancel that arrived before its operation was journaled. It is scoped to the
/// caller's own operation id. It remains until admission consumes it; a delayed
/// request cannot outlive cancellation and unexpectedly start a paid send.
pub(crate) async fn record_pending_cancel(
    tx: &mut Transaction<'_>,
    principal: &str,
    operation: &str,
    now: i64,
) -> anyhow::Result<bool> {
    const MAX_PENDING_PER_OWNER: i64 = 1024;

    let recorded = sqlx::query_scalar(
        "select exists(select 1 from media_cancellations where principal_id=$1 and operation_id=$2)",
    )
    .bind(principal)
    .bind(operation)
    .fetch_one(&mut **tx.transaction_mut())
    .await?;
    if recorded {
        return Ok(true);
    }
    let inserted = sqlx::query("insert into media_cancellations(principal_id,operation_id,requested_at) select $1,$2,$3 where (select count(*) from (select 1 from media_cancellations where principal_id=$1 limit $4)) < $4")
        .bind(principal).bind(operation).bind(now).bind(MAX_PENDING_PER_OWNER)
        .execute(&mut **tx.transaction_mut()).await?;
    Ok(inserted.rows_affected() == 1)
}
/// Admission takes a pending cancel for its own operation, once.
pub(crate) async fn take_pending_cancel(
    tx: &mut Transaction<'_>,
    principal: &str,
    operation: &str,
) -> anyhow::Result<bool> {
    Ok(
        sqlx::query("delete from media_cancellations where principal_id=$1 and operation_id=$2")
            .bind(principal)
            .bind(operation)
            .execute(&mut **tx.transaction_mut())
            .await?
            .rows_affected()
            == 1,
    )
}
/// Records the caller's cancel request for its own open operation. It only stops
/// sends that have not started. It never settles the outcome of a sent request.
pub(crate) async fn request_cancel(
    tx: &mut Transaction<'_>,
    principal: &str,
    operation: &str,
    now: i64,
) -> anyhow::Result<()> {
    sqlx::query("update media_operations set cancel_requested_at=coalesce(cancel_requested_at,$3) where principal_id=$1 and operation_id=$2 and state in ('accepted','dispatching')")
        .bind(principal).bind(operation).bind(now).execute(&mut **tx.transaction_mut()).await?;
    Ok(())
}
/// Whether the caller asked to cancel, or no operation was found.
pub(crate) async fn cancel_requested(
    database: &Database,
    principal: &str,
    operation: &str,
) -> anyhow::Result<Option<bool>> {
    let row: Option<(bool, String)> = sqlx::query_as("select cancel_requested_at is not null,view_json from media_operations where principal_id=$1 and operation_id=$2")
        .bind(principal).bind(operation).fetch_optional(database.pool()).await?;
    row.map(|(requested, json)| decode_view(&json, operation).map(|_| requested))
        .transpose()
}

fn state_id(state: MediaState) -> &'static str {
    match state {
        MediaState::Accepted => "accepted",
        MediaState::Dispatching => "dispatching",
        MediaState::Importing => "importing",
        MediaState::Completed => "completed",
        MediaState::Failed | MediaState::FailedBeforeDispatch => "failed",
        MediaState::CancelledBeforeDispatch => "cancelled_before_dispatch",
        MediaState::OutcomeUnknown => "outcome_unknown",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    async fn database() -> Database {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        crate::storage::db::migrations::canonical::migrate(&db)
            .await
            .unwrap();
        sqlx::query("insert into users(id,username,role,enabled,created_at,updated_at) values('a','A','admin',true,1,1),('b','B','admin',true,1,1)").execute(db.pool()).await.unwrap();
        db
    }
    /// A view with every field the current build stores, including its folder and chat.
    fn projection_view(operation: &str, state: MediaState) -> MediaOperationView {
        MediaOperationView {
            operation_id: operation.into(),
            revision: 1,
            kind: MediaKind::Speech,
            state,
            attachments: vec![],
            explanation: None,
            usage: Default::default(),
            selection: kanto_contracts::providers::pools::ModelSelection::PoolAlias {
                pool_id: "p".into(),
                alias_id: "s".into(),
                revision: 1,
            },
            provider_id: "openai".into(),
            account_id: "a".into(),
            model_id: "tts-1".into(),
            project_id: "dir-c".into(),
            chat_id: Some(9),
        }
    }
    /// The same view as the build before this change stored it: no folder and no chat.
    fn projection_stored_before(view: &MediaOperationView) -> String {
        let mut json = serde_json::to_value(view).unwrap();
        let fields = json.as_object_mut().unwrap();
        fields.remove("project_id");
        fields.remove("chat_id");
        json.to_string()
    }
    async fn projection_insert(
        db: &Database,
        operation: &str,
        project: &str,
        view_json: &str,
        state: MediaState,
    ) {
        sqlx::query("insert into media_operations(operation_id,principal_id,project_id,revision,view_json,state,updated_at) values($1,'a',$2,1,$3,$4,1)")
            .bind(operation)
            .bind(project)
            .bind(view_json)
            .bind(state_id(state))
            .execute(db.pool())
            .await
            .unwrap();
    }
    async fn projection_json(db: &Database, operation: &str) -> String {
        sqlx::query_scalar("select view_json from media_operations where operation_id=$1")
            .bind(operation)
            .fetch_one(db.pool())
            .await
            .unwrap()
    }
    #[tokio::test]
    async fn a_view_stored_before_its_folder_and_chat_is_projected_once_and_recovers() {
        let db = database().await;
        // The fixture ran the projection when this database was created. Forget that it ran,
        // then store the rows an earlier build wrote, so the next startup is the upgrade.
        sqlx::query("delete from canonical_schema_migrations where version=$1")
            .bind(crate::storage::db::migrations::media::VIEW_VERSION)
            .execute(db.pool())
            .await
            .unwrap();
        let open_view = projection_view("old-open", MediaState::Accepted);
        projection_insert(
            &db,
            "old-open",
            "dir-b",
            &projection_stored_before(&open_view),
            MediaState::Accepted,
        )
        .await;
        sqlx::query("insert into media_operation_authority(operation_id,principal_id,origin,owner_epoch,session_hash,origin_epoch,chat_id) values('old-open','a','session',1,'hash',1,7)")
            .execute(db.pool())
            .await
            .unwrap();
        let settled_view = projection_view("old-settled", MediaState::Completed);
        projection_insert(
            &db,
            "old-settled",
            "dir-a",
            &projection_stored_before(&settled_view),
            MediaState::Completed,
        )
        .await;
        sqlx::query("insert into media_operation_authority(operation_id,principal_id,origin,run_id,chat_id) values('old-settled','a','run','run-1',3)")
            .execute(db.pool())
            .await
            .unwrap();
        // A complete view must not decode the retained proof's invalid chat ID.
        let mut newer_view = projection_view("newer", MediaState::Completed);
        newer_view.explanation = Some("kept".into());
        projection_insert(
            &db,
            "newer",
            "dir-c",
            &serde_json::to_string(&newer_view).unwrap(),
            MediaState::Completed,
        )
        .await;
        sqlx::query("insert into media_operation_authority(operation_id,principal_id,origin,run_id,chat_id) values('newer','a','run','run-2','invalid')")
            .execute(db.pool())
            .await
            .unwrap();
        for (id, json) in [("malformed", " {"), ("unprojectable", " { } ")] {
            projection_insert(&db, id, "dir-a", json, MediaState::Accepted).await;
        }
        sqlx::query(
            "insert into media_operations(operation_id,principal_id,project_id,revision,view_json,state,updated_at)
             values('invalid-utf8','a','dir-a',1,cast(x'FF' as text),'accepted',1),
                   ('blob-view','a','dir-a',1,x'7B7D','accepted',1)",
        )
        .execute(db.pool())
        .await
        .unwrap();
        let bad_proof = projection_view("bad-proof", MediaState::Completed);
        let unprojected = projection_stored_before(&bad_proof);
        projection_insert(
            &db,
            "bad-proof",
            "dir-a",
            &unprojected,
            MediaState::Completed,
        )
        .await;
        sqlx::query("insert into media_operation_authority(operation_id,principal_id,origin,run_id,chat_id) values('bad-proof','a','run','run-3','invalid')")
            .execute(db.pool())
            .await
            .unwrap();
        projection_insert(&db, "unreadable", "dir-c", "{", MediaState::Dispatching).await;
        // The upgrade runs at startup, before recovery and inspection read these views.
        crate::storage::db::migrations::canonical::migrate(&db)
            .await
            .unwrap();
        let mut tx = db.transaction().await.unwrap();
        let open = operation(&mut tx, "a", "old-open").await.unwrap().unwrap();
        assert_eq!(
            (open.view.project_id.as_str(), open.view.chat_id),
            ("dir-b", Some(7))
        );
        let settled = operation(&mut tx, "a", "old-settled")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            (settled.view.project_id.as_str(), settled.view.chat_id),
            ("dir-a", Some(3))
        );
        let newer = operation(&mut tx, "a", "newer").await.unwrap().unwrap();
        assert_eq!(
            (newer.view.project_id.as_str(), newer.view.chat_id),
            ("dir-c", Some(9))
        );
        assert_eq!(newer.view.explanation.as_deref(), Some("kept"));
        tx.rollback().await.unwrap();
        assert_eq!(projection_json(&db, "bad-proof").await, unprojected);
        // Recovery settles the unfinished operation from its projected view. Nothing is resent.
        recover(&db).await.unwrap();
        let mut tx = db.transaction().await.unwrap();
        let recovered = operation(&mut tx, "a", "old-open").await.unwrap().unwrap();
        assert_eq!(recovered.view.state, MediaState::FailedBeforeDispatch);
        assert_eq!(recovered.view.chat_id, Some(7));
        assert!(operation(&mut tx, "a", "unreadable").await.is_err());
        tx.rollback().await.unwrap();
        let unreadable: (String, i64) = sqlx::query_as(
            "select state,revision from media_operations where operation_id='unreadable'",
        )
        .fetch_one(db.pool())
        .await
        .unwrap();
        assert_eq!(unreadable, ("outcome_unknown".into(), 2));
        assert_eq!(projection_json(&db, "unreadable").await, "{");
        // Running the projection again changes no stored view, and the step stays recorded once.
        let settled_json = projection_json(&db, "old-settled").await;
        let newer_json = projection_json(&db, "newer").await;
        sqlx::query("delete from canonical_schema_migrations where version=$1")
            .bind(crate::storage::db::migrations::media::VIEW_VERSION)
            .execute(db.pool())
            .await
            .unwrap();
        crate::storage::db::migrations::canonical::migrate(&db)
            .await
            .unwrap();
        assert_eq!(projection_json(&db, "old-settled").await, settled_json);
        assert_eq!(projection_json(&db, "newer").await, newer_json);
        let recorded: i64 =
            sqlx::query_scalar("select count(*) from canonical_schema_migrations where version=$1")
                .bind(crate::storage::db::migrations::media::VIEW_VERSION)
                .fetch_one(db.pool())
                .await
                .unwrap();
        assert_eq!(recorded, 1);
    }
    #[tokio::test]
    async fn settings_are_scoped_and_cas_conflicts_do_not_replace_bytes() {
        let db = database().await;
        let mut tx = db.write_transaction().await.unwrap();
        let mut settings = MediaSettings::default();
        settings.speech.voice = "echo".into();
        assert!(save(
            &mut tx,
            "a",
            &SaveMediaSettings {
                expected_revision: 0,
                settings: settings.clone()
            }
        )
        .await
        .unwrap()
        .is_some());
        assert!(save(
            &mut tx,
            "a",
            &SaveMediaSettings {
                expected_revision: 0,
                settings: Default::default()
            }
        )
        .await
        .unwrap()
        .is_none());
        assert_eq!(load(&mut tx, "a").await.unwrap().settings, settings);
        assert_eq!(load(&mut tx, "b").await.unwrap().revision, 0);
        tx.commit().await.unwrap();
    }
    #[tokio::test]
    async fn current_enabled_role_and_rollback_protect_settings() {
        let db = database().await;
        let mut tx = db.write_transaction().await.unwrap();
        authorize(&mut tx, "a", None).await.unwrap();
        assert!(save(
            &mut tx,
            "a",
            &SaveMediaSettings {
                expected_revision: 0,
                settings: Default::default()
            }
        )
        .await
        .unwrap()
        .is_some());
        tx.rollback().await.unwrap();
        let mut tx = db.transaction().await.unwrap();
        assert_eq!(load(&mut tx, "a").await.unwrap().revision, 0);
        tx.rollback().await.unwrap();
        sqlx::query("update users set enabled=false where id='a'")
            .execute(db.pool())
            .await
            .unwrap();
        let mut tx = db.transaction().await.unwrap();
        assert!(authorize(&mut tx, "a", None).await.is_err());
    }
    #[tokio::test]
    async fn duplicate_identity_and_crash_never_authorize_redispatch() {
        let db = database().await;
        let mut tx = db.write_transaction().await.unwrap();
        let view = MediaOperationView {
            operation_id: "once".into(),
            revision: 1,
            kind: MediaKind::Speech,
            state: MediaState::Accepted,
            attachments: vec![],
            explanation: None,
            usage: Default::default(),
            selection: kanto_contracts::providers::pools::ModelSelection::PoolAlias {
                pool_id: "p".into(),
                alias_id: "s".into(),
                revision: 1,
            },
            provider_id: "openai".into(),
            account_id: "a".into(),
            model_id: "tts-1".into(),
            project_id: "project".into(),
            chat_id: None,
        };
        assert!(accept(&mut tx, "a", "project", &view, 1).await.unwrap());
        assert!(!accept(&mut tx, "b", "other", &view, 1).await.unwrap());
        assert!(operation(&mut tx, "b", "once").await.unwrap().is_none());
        let mut changed = view.clone();
        changed.revision = 2;
        changed.state = MediaState::Dispatching;
        assert!(transition(&mut tx, "a", &changed, 1, None, 2)
            .await
            .unwrap());
        assert!(!transition(&mut tx, "a", &changed, 1, None, 2)
            .await
            .unwrap());
        tx.commit().await.unwrap();
        recover(&db).await.unwrap();
        let mut tx = db.transaction().await.unwrap();
        assert_eq!(
            operation(&mut tx, "a", "once")
                .await
                .unwrap()
                .unwrap()
                .view
                .state,
            MediaState::OutcomeUnknown
        );
    }
    #[tokio::test]
    async fn cancel_only_prevents_unsent_sends_of_the_owner() {
        let db = database().await;
        let mut tx = db.write_transaction().await.unwrap();
        let view = MediaOperationView {
            operation_id: "cancel".into(),
            revision: 1,
            kind: MediaKind::Speech,
            state: MediaState::Accepted,
            attachments: vec![],
            explanation: None,
            usage: Default::default(),
            selection: kanto_contracts::providers::pools::ModelSelection::PoolAlias {
                pool_id: "p".into(),
                alias_id: "s".into(),
                revision: 1,
            },
            provider_id: "openai".into(),
            account_id: "a".into(),
            model_id: "tts-1".into(),
            project_id: "project".into(),
            chat_id: None,
        };
        assert!(accept(&mut tx, "a", "project", &view, 1).await.unwrap());
        assert!(dispatchable(&mut tx, "a", "cancel", "project")
            .await
            .unwrap());
        // Another user's request is not this operation's owner and changes nothing.
        request_cancel(&mut tx, "b", "cancel", 2).await.unwrap();
        assert!(dispatchable(&mut tx, "a", "cancel", "project")
            .await
            .unwrap());
        request_cancel(&mut tx, "a", "cancel", 3).await.unwrap();
        assert!(!dispatchable(&mut tx, "a", "cancel", "project")
            .await
            .unwrap());
        tx.commit().await.unwrap();
        assert_eq!(
            cancel_requested(&db, "a", "cancel").await.unwrap(),
            Some(true)
        );
        // A sent request keeps its state: cancellation requests do not settle it.
        let mut tx = db.write_transaction().await.unwrap();
        assert!(accept(
            &mut tx,
            "a",
            "project",
            &MediaOperationView {
                operation_id: "sent".into(),
                ..view.clone()
            },
            1
        )
        .await
        .unwrap());
        let mut dispatching = view.clone();
        dispatching.operation_id = "sent".into();
        dispatching.revision = 2;
        dispatching.state = MediaState::Dispatching;
        assert!(transition(&mut tx, "a", &dispatching, 1, None, 2)
            .await
            .unwrap());
        request_cancel(&mut tx, "a", "sent", 4).await.unwrap();
        tx.commit().await.unwrap();
        let mut tx = db.transaction().await.unwrap();
        let sent = operation(&mut tx, "a", "sent").await.unwrap().unwrap();
        assert_eq!(sent.view.state, MediaState::Dispatching);
        assert!(!dispatchable(&mut tx, "a", "sent", "project").await.unwrap());
    }
    #[tokio::test]
    async fn pending_cancel_is_taken_once_by_its_own_principal() {
        let db = database().await;
        let mut tx = db.write_transaction().await.unwrap();
        assert!(record_pending_cancel(&mut tx, "a", "media-early", 100)
            .await
            .unwrap());
        assert!(record_pending_cancel(&mut tx, "b", "media-later", 100000)
            .await
            .unwrap());
        assert!(!take_pending_cancel(&mut tx, "b", "media-early")
            .await
            .unwrap());
        assert!(take_pending_cancel(&mut tx, "a", "media-early")
            .await
            .unwrap());
        assert!(!take_pending_cancel(&mut tx, "a", "media-early")
            .await
            .unwrap());
        tx.commit().await.unwrap();
    }
    #[tokio::test]
    async fn acknowledged_remote_job_is_interrupted_at_startup() {
        let db = database().await;
        let mut view = MediaOperationView {
            operation_id: "video".into(),
            revision: 1,
            kind: MediaKind::Video,
            state: MediaState::Accepted,
            attachments: vec![],
            explanation: None,
            usage: Default::default(),
            selection: kanto_contracts::providers::pools::ModelSelection::PoolAlias {
                pool_id: "p".into(),
                alias_id: "v".into(),
                revision: 1,
            },
            provider_id: "google".into(),
            account_id: "a".into(),
            model_id: "veo-3.1-generate-preview".into(),
            project_id: "project".into(),
            chat_id: None,
        };
        let mut tx = db.write_transaction().await.unwrap();
        assert!(accept(&mut tx, "a", "project", &view, 1).await.unwrap());
        view.revision = 2;
        view.state = MediaState::Dispatching;
        assert!(transition(&mut tx, "a", &view, 1, None, 2).await.unwrap());
        assert!(
            crate::storage::db::queries::media_remote_jobs::bind_remote_operation(
                &mut tx,
                "a",
                "video",
                "models/veo-3.1-generate-preview/operations/op1",
            )
            .await
            .unwrap()
        );
        tx.commit().await.unwrap();
        recover(&db).await.unwrap();
        let mut tx = db.transaction().await.unwrap();
        assert_eq!(
            operation(&mut tx, "a", "video")
                .await
                .unwrap()
                .unwrap()
                .view
                .state,
            MediaState::OutcomeUnknown
        );
        tx.rollback().await.unwrap();
    }
    #[tokio::test]
    async fn foreground_output_joins_only_a_chat_its_principal_may_use_in_the_project() {
        let db = database().await;
        for sql in [
            "insert into workspaces(id,principal_id,label,path,device,inode) values('dir-a','a','A','/disposable/a','dev','1'),('dir-b','a','B','/disposable/b','dev','2')",
            "insert into projects(id,title,location) values(1,'One',null),(2,'Two',null)",
            "insert into project_directories(principal_id,project_id,directory_id) values('a',1,'dir-a'),('a',2,'dir-b')",
            "insert into bots(id,principal_id,name,icon,agent_id,created_at) values('bot-b','b','Bot','icon','agent',1)",
            "insert into chats(id,title,project_id) values(1,'unbound',null),(2,'in project',1),(3,'other project',2),(4,'bot of b',null)",
            "insert into chat_bots(chat_id,bot_id,position) values(4,'bot-b',0)",
        ] {
            sqlx::query(sql).execute(db.pool()).await.unwrap();
        }
        let mut tx = db.transaction().await.unwrap();
        assert!(
            crate::storage::db::queries::attachments::chat_output_allowed(&mut tx, "a", 1, "dir-a")
                .await
                .unwrap()
        );
        assert!(
            crate::storage::db::queries::attachments::chat_output_allowed(&mut tx, "a", 2, "dir-a")
                .await
                .unwrap()
        );
        assert!(
            !crate::storage::db::queries::attachments::chat_output_allowed(
                &mut tx, "a", 3, "dir-a"
            )
            .await
            .unwrap()
        );
        assert!(
            !crate::storage::db::queries::attachments::chat_output_allowed(
                &mut tx, "a", 4, "dir-a"
            )
            .await
            .unwrap()
        );
        assert!(
            crate::storage::db::queries::attachments::chat_output_allowed(&mut tx, "b", 4, "dir-a")
                .await
                .unwrap()
        );
        assert!(
            !crate::storage::db::queries::attachments::chat_output_allowed(
                &mut tx, "a", 9, "dir-a"
            )
            .await
            .unwrap()
        );
        tx.rollback().await.unwrap();
    }
}
