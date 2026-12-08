//! Disposable owner fixtures and tests for the schedules query owner.
use super::*;
use kanto_contracts::{runs::access::AccessScope, tasks::TaskLimits};
/// Canonical schema, real ABA triggers and append-only notification migration.
/// File-backed so contention probes exercise SQLite's writer wait rather than
/// shared-cache in-memory LOCKED behavior. Never opens installation/user data.
pub(crate) struct Fixture(crate::storage::db::test_support::Fixture);
impl std::ops::Deref for Fixture {
    type Target = Database;
    fn deref(&self) -> &Database {
        &self.0.database
    }
}
impl Fixture {
    pub(crate) async fn owner(&self) -> crate::identity::caller::AuthenticatedCaller {
        self.caller("owner").await
    }

    pub(crate) async fn caller(&self, user: &str) -> crate::identity::caller::AuthenticatedCaller {
        let store = crate::storage::installed::DurableStore::from_test_database(
            self.0.database.clone(),
            self.0.root.clone(),
        );
        let resources = crate::resources::RuntimeResources::from_store(store, &self.0.root)
            .expect("compose schedule fixture");
        crate::identity::caller::test_support::caller(&resources, user)
            .await
            .expect("authenticate schedule fixture owner")
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0.root);
    }
}
pub(crate) async fn fixture() -> Fixture {
    let owned = crate::storage::db::test_support::Fixture::sqlite().await;
    let database = &owned.database;
    for id in ["owner", "other"] {
        crate::storage::db::test_support::seed_user(database, id).await;
    }
    for sql in [
        "create table preservation(id text primary key,payload blob)",
        "insert into preservation values('disabled-memory',x'00ff0d0ae4b896e7958c')",
    ] {
        sqlx::query(sql).execute(database.pool()).await.unwrap();
    }
    Fixture(owned)
}

pub(crate) async fn available_direct_selection(db: &Database) -> ScheduleSelection {
    let mut agent = crate::storage::db::queries::registry::reviewer_agent();
    agent.id = kanto_contracts::configuration::SISYPHUS_AGENT_ID.into();
    agent.name = "Schedule fixture".into();
    agent.is_main_agent = true;
    crate::configuration::service::save_agent(db, &agent)
        .await
        .unwrap();
    let observation = serde_json::json!({
        "models": [{
            "id": "original-model", "name": "Fixture",
            "endpoint": "https://provider.invalid/v1/responses",
            "protocol": "OpenAiResponses",
            "thinking_variants": [],
            "supports_forced_tool_choice": false,
            "operations": ["conversation"]
        }],
        "usage": {"subscription_quota": {"status": "unavailable"}, "payg": {"status": "unavailable"}},
        "cached_at": 0,
    });
    let pool = db.pool();
    sqlx::query("insert into provider_accounts(id,provider_id,label,enabled,created_at,updated_at) values('original-account','openai','Fixture',1,0,0)")
        .execute(pool)
        .await
        .unwrap();
    let credential = db
        .vault()
        .unwrap()
        .seal("provider", "original-account", "fixture")
        .unwrap();
    sqlx::query("insert into provider_credentials(account_id,protected_blob,updated_at) values('original-account',$1,0)")
        .bind(credential)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query(
        "insert into provider_account_scopes(account_id,principal_id,valid,observation)
         values('original-account','owner',1,$1)",
    )
    .bind(observation.to_string())
    .execute(pool)
    .await
    .unwrap();
    ScheduleSelection::Direct {
        provider_id: "openai".into(),
        account_id: "original-account".into(),
        model_id: "original-model".into(),
    }
}

/// SQL-level accepted lineage, in ONE writer: chat/task/run + the exact intent
/// + optional authority capture. Deliberately not a fabricated runtime admission
/// capability. Negative probes omit capture to model ordinary matching work.
pub(crate) async fn accepted_task_in(
    tx: &mut Transaction<'_>,
    occurrence: &Occurrence,
    run: &str,
    task: i64,
    chat: i64,
    with_capture: bool,
) {
    sqlx::query("insert into chats(id,title) values($1,'schedule fixture')")
        .bind(chat)
        .execute(&mut **tx.transaction_mut())
        .await
        .unwrap();
    sqlx::query("insert into tasks(id,title) values($1,'schedule fixture')")
        .bind(task)
        .execute(&mut **tx.transaction_mut())
        .await
        .unwrap();
    sqlx::query("insert into agent_runs(id,chat_id,request_json,status,lifecycle_status,root_run_id) values($1,$2,$3,'running','running',$1)")
        .bind(run).bind(chat).bind(serde_json::json!({"execution_principal":occurrence.principal,"prompt":occurrence.definition.prompt}).to_string()).execute(&mut **tx.transaction_mut()).await.unwrap();
    sqlx::query("insert into task_executions(task_id,chat_id,run_id,principal_id,operation_id,intent_hash,objective,criteria_json,limits_json,model_limit,tool_limit,worker_limit,deadline) values($1,$2,$3,$4,$5,$6,$7,'[]',$8,3,5,0,4102444800)")
        .bind(task).bind(chat).bind(run).bind(&occurrence.principal).bind(&occurrence.operation).bind(crate::schedules::request_hash(&occurrence.definition).unwrap())
        .bind(&occurrence.definition.prompt).bind(serde_json::to_string(&occurrence.definition.limits).unwrap()).execute(&mut **tx.transaction_mut()).await.unwrap();
    if with_capture {
        let capture = authority::epochs(
            tx,
            &occurrence.principal,
            occurrence.definition.bot_id.as_deref(),
        )
        .await
        .unwrap()
        .unwrap();
        authority::freeze(
            tx,
            &occurrence.view.id,
            run,
            &occurrence.principal,
            occurrence.definition.bot_id.as_deref(),
            &capture,
        )
        .await
        .unwrap();
        assert!(
            authority::matches_capture_in(tx, &occurrence.view.id, run, &occurrence.principal)
                .await
                .unwrap()
        );
    }
}
pub(crate) async fn seed_run(database: &Database, run: &str, root: Option<&str>, state: &str) {
    crate::storage::db::queries::runs::submissions::fixture::insert_agent_run(
        database,
        run,
        1,
        r#"{"execution_principal":"owner"}"#,
    )
    .await
    .unwrap();
    sqlx::query("update agent_runs set lifecycle_status=$2,root_run_id=$3 where id=$1")
        .bind(run)
        .bind(state)
        .bind(root.unwrap_or(run))
        .execute(database.pool())
        .await
        .unwrap();
}
pub(crate) fn definition() -> ScheduleDefinition {
    ScheduleDefinition {
        name: "Morning α".into(),
        prompt: "  α\r\n你好\n\n".into(),
        project_directory_id: None,
        bot_id: None,
        agent_id: None,
        selection: ScheduleSelection::Direct {
            provider_id: "p".into(),
            account_id: "a".into(),
            model_id: "m".into(),
        },
        access_scope: AccessScope::AutoReview,
        approval: ScheduleApproval::RunByItself,
        target_chat_id: None,
        timing: ScheduleTiming::Daily {
            timezone: "UTC".into(),
            hour: 9,
            minute: 0,
            ambiguous: AmbiguousTime::Earlier,
            gap: GapTime::Skip,
        },
        overlap: OverlapPolicy::QueueOne,
        missed: MissedPolicy::CatchUp,
        limits: TaskLimits {
            model_attempts: 3,
            tool_calls: 5,
            parallel_workers: 0,
            elapsed_seconds: 30,
        },
        paused: false,
        workflow: None,
    }
}
#[test]
fn stored_approval_preserves_auto_review_and_defaults_missing_to_confirmation() {
    let definition = definition();
    let mut old = serde_json::to_value(&definition).unwrap();
    assert_eq!(stored_definition(&old.to_string()).unwrap(), definition);
    old.as_object_mut().unwrap().remove("approval");
    let legacy = stored_definition(&old.to_string()).unwrap();
    assert_eq!(legacy.approval, ScheduleApproval::AskEachTime);
    assert_eq!(legacy.access_scope, definition.access_scope);
}

pub(crate) async fn inserted(database: &Database) -> Record {
    insert_definition(database, definition()).await
}
pub(crate) async fn runnable(database: &Database) -> Record {
    let mut definition = definition();
    definition.selection = available_direct_selection(database).await;
    insert_definition(database, definition).await
}
pub(crate) async fn insert_definition(
    database: &Database,
    definition: ScheduleDefinition,
) -> Record {
    let input = SaveSchedule {
        id: "00000000-0000-4000-8000-000000000071".into(),
        expected_revision: 0,
        definition,
    };
    let mut tx = database.write_transaction().await.unwrap();
    assert!(save(&mut tx, "owner", &input, Some(32400), 0)
        .await
        .unwrap());
    let row = load(&mut tx, "owner", &input.id).await.unwrap().unwrap();
    tx.commit().await.unwrap();
    row
}
pub(crate) async fn insert(
    database: &Database,
    row: &Record,
    id: &str,
    state: OccurrenceState,
) -> Occurrence {
    let mut tx = database.write_transaction().await.unwrap();
    let hash = crate::schedules::request_hash(&row.definition).unwrap();
    assert!(insert_occurrence(
        &mut tx,
        row,
        &NewOccurrence {
            id,
            operation: id,
            intent_hash: &hash,
            due: 32400,
            now: 32400,
            omitted: 0,
            state,
            reason: None,
            manual_key: None,
        }
    )
    .await
    .unwrap());
    let occurrence = find_occurrence(&mut tx, "owner", id)
        .await
        .unwrap()
        .unwrap();
    tx.commit().await.unwrap();
    occurrence
}
#[tokio::test]
async fn batched_pool_reference_projection_is_scoped_revision_exact_and_not_route_admission() {
    use kanto_contracts::providers::pools::{AliasDraft, CapabilityRequirements, PoolDraft};
    let db = fixture().await;
    let mut pool = PoolDraft::default();
    pool.aliases.push(AliasDraft {
        id: Some("alias".into()),
        slug: "alias".into(),
        label: "Exact saved reference".into(),
        declared_identity: "fixture".into(),
        requirements: CapabilityRequirements::default(),
        targets: vec![],
    });
    // Metadata-only query fixture. Zero routes is deliberately NOT support or
    // permission to admit inference; the actual pool owner separately validates.
    sqlx::query("insert into provider_pools(id,principal_id,slug,revision,retired,payload,updated_at) values('pool','owner','pool',7,0,$1,0)").bind(serde_json::to_string(&pool).unwrap()).execute(db.pool()).await.unwrap();
    let references = vec![("schedule".into(), "pool".into(), "alias".into(), 7)];
    assert!(current_pool_references(&db, "owner", &references)
        .await
        .unwrap()
        .contains("schedule"));
    assert!(current_pool_references(&db, "other", &references)
        .await
        .unwrap()
        .is_empty());
    for mutation in [
        "update provider_pools set revision=8",
        "update provider_pools set revision=7,retired=1",
        "update provider_pools set retired=0,payload=json_set(payload,'$.paused',1)",
    ] {
        sqlx::query(mutation).execute(db.pool()).await.unwrap();
        assert!(current_pool_references(&db, "owner", &references)
            .await
            .unwrap()
            .is_empty());
    }
}
#[tokio::test]
async fn additive_migration_cas_exact_text_and_unrelated_bytes() {
    let db = fixture().await;
    let row = inserted(&db).await;
    crate::storage::db::migrations::schedules::migrate(&db)
        .await
        .unwrap();
    assert_eq!(row.definition.prompt, "  α\r\n你好\n\n");
    let input = SaveSchedule {
        id: row.id.clone(),
        expected_revision: 1,
        definition: definition(),
    };
    async fn update(db: &Database, input: &SaveSchedule) -> bool {
        let mut tx = db.write_transaction().await.unwrap();
        let changed = save(&mut tx, "owner", input, Some(118800), 1)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        changed
    }
    let (a, b) = tokio::join!(update(&db, &input), update(&db, &input));
    assert_ne!(a, b);
    let bytes: Vec<u8> = sqlx::query_scalar("select payload from preservation")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(bytes, [0, 255, 13, 10, 228, 184, 150, 231, 149, 140]);
    let mut tx = db.transaction().await.unwrap();
    assert!(load(&mut tx, "other", &row.id).await.unwrap().is_none());
}
#[tokio::test]
async fn concurrent_due_claim_has_one_stable_occurrence_and_cursor() {
    let db = fixture().await;
    let row = inserted(&db).await;
    let (a, b) = tokio::join!(
        crate::schedules::claim_due(
            &db,
            &crate::schedules::calendar::FixedCalendar,
            &row,
            32401,
            0
        ),
        crate::schedules::claim_due(
            &db,
            &crate::schedules::calendar::FixedCalendar,
            &row,
            32401,
            0
        )
    );
    assert_ne!(a.unwrap(), b.unwrap());
    let count: i64 = sqlx::query_scalar("select count(*) from prompt_schedule_occurrences")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(count, 1);
    let mut tx = db.transaction().await.unwrap();
    let latest = load(&mut tx, "owner", &row.id).await.unwrap().unwrap();
    assert_eq!(latest.next_at, Some(118800));
}
#[tokio::test]
async fn edit_pause_retire_suppress_only_not_yet_accepted_occurrences() {
    let db = fixture().await;
    let row = inserted(&db).await;
    insert(&db, &row, "pending", OccurrenceState::Queued).await;
    insert(&db, &row, "accepted", OccurrenceState::Admitting).await;
    let mut definition = definition();
    definition.paused = true;
    let input = SaveSchedule {
        id: row.id.clone(),
        expected_revision: 1,
        definition,
    };
    let mut tx = db.write_transaction().await.unwrap();
    assert!(save(&mut tx, "owner", &input, Some(118800), 1)
        .await
        .unwrap());
    assert_eq!(
        find_occurrence(&mut tx, "owner", "pending")
            .await
            .unwrap()
            .unwrap()
            .view
            .state,
        OccurrenceState::Skipped
    );
    assert_eq!(
        find_occurrence(&mut tx, "owner", "accepted")
            .await
            .unwrap()
            .unwrap()
            .view
            .state,
        OccurrenceState::Admitting
    );
    assert!(retire(
        &mut tx,
        "owner",
        &ScheduleMutation {
            id: row.id.clone(),
            expected_revision: 2
        },
        2
    )
    .await
    .unwrap());
    tx.commit().await.unwrap();
    let mut tx = db.transaction().await.unwrap();
    assert!(
        load(&mut tx, "owner", &row.id)
            .await
            .unwrap()
            .unwrap()
            .retired
    );
}
#[tokio::test]
async fn revoke_before_atomic_admission_and_concurrent_admission_winner() {
    let db = fixture().await;
    let row = inserted(&db).await;
    let occurrence = insert(&db, &row, "one", OccurrenceState::Queued).await;
    sqlx::query("update prompt_schedule_occurrences set intent_hash='old-hash' where id='one'")
        .execute(db.pool())
        .await
        .unwrap();
    async fn begin(db: &Database, o: &Occurrence) -> bool {
        let mut tx = db.write_transaction().await.unwrap();
        let changed = begin_admission(&mut tx, o).await.unwrap();
        tx.commit().await.unwrap();
        changed
    }
    let (a, b) = tokio::join!(begin(&db, &occurrence), begin(&db, &occurrence));
    assert_ne!(a, b);
    let hash: String =
        sqlx::query_scalar("select intent_hash from prompt_schedule_occurrences where id='one'")
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(
        hash,
        crate::schedules::request_hash(&row.definition).unwrap()
    );
    let second = insert(&db, &row, "two", OccurrenceState::Queued).await;
    sqlx::query("update users set enabled=false where id='owner'")
        .execute(db.pool())
        .await
        .unwrap();
    assert!(!begin(&db, &second).await);
}
#[tokio::test]
async fn lost_admission_ack_restart_reconciles_exact_handle_never_requeues() {
    let db = fixture().await;
    let row = inserted(&db).await;
    let lost = insert(&db, &row, "lost", OccurrenceState::Admitting).await;
    insert(&db, &row, "uncertain", OccurrenceState::Admitting).await;
    let mut tx = db.write_transaction().await.unwrap();
    accepted_task_in(&mut tx, &lost, "actual-run", 7, 9, true).await;
    // A committed pair from before the hash change must still reconcile.
    for query in [
        "update task_executions set intent_hash='old-hash' where task_id=7",
        "update prompt_schedule_occurrences set intent_hash='old-hash' where id='lost'",
    ] {
        sqlx::query(query)
            .execute(&mut **tx.transaction_mut())
            .await
            .unwrap();
    }
    tx.commit().await.unwrap();
    recover(&db, 0).await.unwrap();
    recover(&db, 0).await.unwrap();
    let mut tx = db.transaction().await.unwrap();
    assert_eq!(
        find_occurrence(&mut tx, "owner", "lost")
            .await
            .unwrap()
            .unwrap()
            .view
            .state,
        OccurrenceState::Submitted
    );
    assert_eq!(
        find_occurrence(&mut tx, "owner", "uncertain")
            .await
            .unwrap()
            .unwrap()
            .view
            .state,
        OccurrenceState::CheckingAdmission
    );
    tx.commit().await.unwrap();
    assert!(ready_page(&db, 0).await.unwrap().is_empty());
    let rows = activity_page(&db, "owner", &row.id, None).await.unwrap();
    let lost = rows.iter().find(|r| r.1.id == "lost").unwrap();
    assert_eq!(lost.1.work.as_ref().unwrap().run_id, "actual-run");
    assert_eq!(
        lost.1.execution_status,
        Some(kanto_contracts::tasks::TaskExecutionStatus::Running)
    );
    sqlx::query("update agent_runs set lifecycle_status='completed' where id='actual-run'")
        .execute(db.pool())
        .await
        .unwrap();
    sqlx::query("insert into task_results(task_id,run_id,chat_id,status,through_message_id,committed_at) values(7,'actual-run',9,'completed',42,1)").execute(db.pool()).await.unwrap();
    let rows = activity_page(&db, "owner", &row.id, None).await.unwrap();
    let lost = rows.iter().find(|r| r.1.id == "lost").unwrap();
    assert_eq!(lost.1.result_through_message_id, Some(42));
    assert_eq!(
        lost.1.report, None,
        "missing terminal rows don't become reports"
    );
    sqlx::query("insert into messages(id,chat_id,role,content) values (40,9,'assistant',$1),(41,9,'assistant','Another answer'),(42,9,'tool','Tool output')")
        .bind("\n  Checks passed  \nTwo links repaired.")
        .execute(db.pool()).await.unwrap();
    sqlx::query("update messages set run_id='actual-run' where id=40")
        .execute(db.pool())
        .await
        .unwrap();
    let rows = activity_page(&db, "owner", &row.id, None).await.unwrap();
    let lost = rows.iter().find(|r| r.1.id == "lost").unwrap();
    assert_eq!(lost.1.summary.as_deref(), Some("Checks passed"));
    assert_eq!(
        lost.1.report.as_deref(),
        Some("\n  Checks passed  \nTwo links repaired.")
    );
    assert_eq!(
        lost.1.execution_status,
        Some(kanto_contracts::tasks::TaskExecutionStatus::Completed)
    );
}
#[tokio::test]
async fn exclusive_restart_resolves_proven_absence_without_replaying_or_resetting_budget() {
    let db = fixture().await;
    let row = inserted(&db).await;
    insert(&db, &row, "not-committed", OccurrenceState::Admitting).await;
    recover(&db, 0).await.unwrap();
    assert_eq!(resolve_absent_after_restart(&db).await.unwrap(), 1);
    assert_eq!(resolve_absent_after_restart(&db).await.unwrap(), 0);
    assert!(ready_page(&db, 0).await.unwrap().is_empty());
    let rows = activity_page(&db, "owner", &row.id, None).await.unwrap();
    assert_eq!(rows[0].1.state, OccurrenceState::Blocked);
    assert!(rows[0].1.work.is_none());
    assert_eq!((rows[0].1.started_at, rows[0].1.finished_at), (None, None));
    let count: i64 = sqlx::query_scalar("select count(*) from task_executions")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(count, 0);
}
#[tokio::test]
async fn wrong_intent_at_same_operation_id_never_fabricates_schedule_lineage() {
    let db = fixture().await;
    let row = inserted(&db).await;
    let occurrence = insert(&db, &row, "collision", OccurrenceState::Admitting).await;
    let mut tx = db.write_transaction().await.unwrap();
    accepted_task_in(&mut tx, &occurrence, "different", 7, 9, false).await;
    tx.commit().await.unwrap();
    sqlx::query("update task_executions set intent_hash='different-hash' where task_id=7")
        .execute(db.pool())
        .await
        .unwrap();
    recover(&db, 0).await.unwrap();
    let rows = activity_page(&db, "owner", &row.id, None).await.unwrap();
    assert_eq!(rows[0].1.state, OccurrenceState::Blocked);
    assert!(rows[0].1.work.is_none());
}
#[tokio::test]
async fn overlap_uses_real_terminal_state_and_unknown_holds_slot() {
    let db = fixture().await;
    let row = inserted(&db).await;
    insert(&db, &row, "held", OccurrenceState::CheckingAdmission).await;
    let mut tx = db.transaction().await.unwrap();
    assert!(active(&mut tx, &row.id).await.unwrap());
    tx.commit().await.unwrap();
    sqlx::query("update prompt_schedule_occurrences set state='blocked' where id='held'")
        .execute(db.pool())
        .await
        .unwrap();
    let mut tx = db.transaction().await.unwrap();
    assert!(!active(&mut tx, &row.id).await.unwrap());
    tx.commit().await.unwrap();
    insert(&db, &row, "submitted", OccurrenceState::Submitted).await;
    let mut tx = db.transaction().await.unwrap();
    assert!(active(&mut tx, &row.id).await.unwrap());
}
#[tokio::test]
async fn completed_root_with_active_descendant_still_overlaps() {
    let db = fixture().await;
    let row = inserted(&db).await;
    insert(&db, &row, "work", OccurrenceState::Submitted).await;
    seed_run(&db, "root", None, "completed").await;
    seed_run(&db, "child", Some("root"), "running").await;
    sqlx::query("update prompt_schedule_occurrences set run_id='root' where id='work'")
        .execute(db.pool())
        .await
        .unwrap();
    let mut tx = db.transaction().await.unwrap();
    assert!(active(&mut tx, &row.id).await.unwrap());
    tx.commit().await.unwrap();
    sqlx::query("update agent_runs set lifecycle_status='cancelled' where id='child'")
        .execute(db.pool())
        .await
        .unwrap();
    let mut tx = db.transaction().await.unwrap();
    assert!(!active(&mut tx, &row.id).await.unwrap());
}
#[tokio::test]
async fn queue_one_coalesces_downtime_without_replaying_assistant_turns() {
    let db = fixture().await;
    let row = inserted(&db).await;
    insert(&db, &row, "held", OccurrenceState::CheckingAdmission).await;
    assert!(crate::schedules::claim_due(
        &db,
        &crate::schedules::calendar::FixedCalendar,
        &row,
        32401,
        0,
    )
    .await
    .unwrap());
    let mut tx = db.transaction().await.unwrap();
    let next = load(&mut tx, "owner", &row.id).await.unwrap().unwrap();
    tx.commit().await.unwrap();
    assert!(crate::schedules::claim_due(
        &db,
        &crate::schedules::calendar::FixedCalendar,
        &next,
        118801,
        0,
    )
    .await
    .unwrap());
    let rows = activity_page(&db, "owner", &row.id, None).await.unwrap();
    assert_eq!(
        rows.iter()
            .filter(|r| r.1.state == OccurrenceState::Queued)
            .count(),
        1
    );
    assert_eq!(
        rows.iter()
            .filter(|r| r.1.state == OccurrenceState::Skipped)
            .count(),
        1
    );
}
#[tokio::test]
async fn manual_identity_and_changed_revision_are_not_replayed() {
    let db = fixture().await;
    let row = runnable(&db).await;
    let principal = db.owner().await;
    let input = RunScheduleNow {
        target: ScheduleMutation {
            id: row.id.clone(),
            expected_revision: 1,
        },
        operation_id: "manual-1".into(),
    };
    let one = crate::schedules::run_now_at(&principal, input.clone(), 50)
        .await
        .unwrap();
    let two = crate::schedules::run_now_at(&principal, input, 51)
        .await
        .unwrap();
    assert_eq!(one, two);
    let mut stale = RunScheduleNow {
        target: ScheduleMutation {
            id: row.id.clone(),
            expected_revision: 2,
        },
        operation_id: "manual-1".into(),
    };
    assert!(crate::schedules::run_now_at(&principal, stale.clone(), 52)
        .await
        .is_err());
    stale.operation_id = "different".into();
    assert!(crate::schedules::run_now_at(&principal, stale, 52)
        .await
        .is_err());
}
#[tokio::test]
async fn skipped_test_stays_in_history_and_reuses_its_receipt() {
    let db = fixture().await;
    let row = runnable(&db).await;
    insert(&db, &row, "queued-before-test", OccurrenceState::Queued).await;
    let owner = db.owner().await;
    let request = RunScheduleNow {
        target: ScheduleMutation {
            id: row.id.clone(),
            expected_revision: row.revision,
        },
        operation_id: "skipped-test".into(),
    };
    let (first, retry) = tokio::join!(
        crate::schedules::run_now_at(&owner, request.clone(), 50),
        crate::schedules::run_now_at(&owner, request, 51),
    );
    let first = first.unwrap();
    assert_eq!(first, retry.unwrap());
    assert!(first.manual);
    assert_eq!(first.outcome, Some(ScheduleOutcome::Skipped));
    assert_eq!(first.delivery, ResultDelivery::NotSent);
    let history = activity_page(&db, "owner", &row.id, None).await.unwrap();
    assert_eq!(history.iter().filter(|(_, row)| row.manual).count(), 1);
    assert_eq!(history[0].1, first);
}

#[tokio::test]
async fn ordinary_matching_operation_and_intent_are_not_scheduled_acceptance() {
    let db = fixture().await;
    let row = inserted(&db).await;
    let o = insert(&db, &row, "ordinary-match", OccurrenceState::Admitting).await;
    let mut tx = db.write_transaction().await.unwrap();
    accepted_task_in(&mut tx, &o, "ordinary-run", 7, 9, false).await;
    tx.commit().await.unwrap();
    let handle = TaskHandle {
        task_id: 7,
        chat_id: 9,
        run_id: "ordinary-run".into(),
    };
    // Parent must require the SAME occurrence/run/principal capture in bind and
    // recover. An ordinary task is not upgraded by knowing its operation ID.
    assert!(bind_work(&db, "ordinary-match", &handle).await.is_err());
    recover(&db, 0).await.unwrap();
    recover(&db, 0).await.unwrap();
    let rows = activity_page(&db, "owner", &row.id, None).await.unwrap();
    assert_eq!(rows[0].1.state, OccurrenceState::Blocked);
    assert!(rows[0].1.work.is_none());
    assert_eq!(authority::current(&db, "ordinary-run").await.unwrap(), None);
    assert!(ready_page(&db, 0).await.unwrap().is_empty());
}
#[tokio::test]
async fn another_occurrence_capture_cannot_reconcile_same_task_operation() {
    let db = fixture().await;
    let row = inserted(&db).await;
    let o = insert(&db, &row, "claimed", OccurrenceState::Admitting).await;
    insert(&db, &row, "other-occurrence", OccurrenceState::Admitting).await;
    let mut tx = db.write_transaction().await.unwrap();
    accepted_task_in(&mut tx, &o, "different-capture-run", 7, 9, false).await;
    let epoch = authority::epochs(&mut tx, "owner", None)
        .await
        .unwrap()
        .unwrap();
    authority::freeze(
        &mut tx,
        "other-occurrence",
        "different-capture-run",
        "owner",
        None,
        &epoch,
    )
    .await
    .unwrap();
    assert!(
        !authority::matches_capture_in(&mut tx, "claimed", "different-capture-run", "owner")
            .await
            .unwrap()
    );
    tx.commit().await.unwrap();
    recover(&db, 0).await.unwrap();
    let rows = activity_page(&db, "owner", &row.id, None).await.unwrap();
    let claimed = rows.iter().find(|r| r.1.id == "claimed").unwrap();
    assert_eq!(claimed.1.state, OccurrenceState::Blocked);
    assert!(claimed.1.work.is_none());
}
#[tokio::test]
async fn same_writer_rollback_removes_task_run_intent_and_authority_without_touching_occurrence_or_bytes(
) {
    let db = fixture().await;
    let row = inserted(&db).await;
    let o = insert(&db, &row, "rollback", OccurrenceState::Admitting).await;
    let mut tx = db.write_transaction().await.unwrap();
    accepted_task_in(&mut tx, &o, "rolled-back-run", 7, 9, true).await;
    tx.rollback().await.unwrap();
    for query in [
        "select count(*) from task_executions",
        "select count(*) from schedule_effect_authority_captures",
        "select count(*) from agent_runs",
    ] {
        assert_eq!(
            sqlx::query_scalar::<_, i64>(query)
                .fetch_one(db.pool())
                .await
                .unwrap(),
            0
        );
    }
    let mut tx = db.transaction().await.unwrap();
    assert_eq!(
        find_occurrence(&mut tx, "owner", "rollback")
            .await
            .unwrap()
            .unwrap()
            .view
            .state,
        OccurrenceState::Admitting
    );
    assert_eq!(
        load(&mut tx, "owner", &row.id)
            .await
            .unwrap()
            .unwrap()
            .definition
            .prompt,
        "  α\r\n你好\n\n"
    );
    let bytes: Vec<u8> = sqlx::query_scalar("select payload from preservation")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(bytes, [0, 255, 13, 10, 228, 184, 150, 231, 149, 140]);
}

#[tokio::test]
async fn continued_root_keeps_its_schedule_occurrence_active() {
    let db = fixture().await;
    let row = inserted(&db).await;
    insert(&db, &row, "work", OccurrenceState::Submitted).await;
    seed_run(&db, "root", None, "completed").await;
    seed_run(&db, "continuation", None, "running").await;
    sqlx::query("update agent_runs set previous_run_id='root' where id='continuation'")
        .execute(db.pool())
        .await
        .unwrap();
    sqlx::query("update prompt_schedule_occurrences set run_id='root' where id='work'")
        .execute(db.pool())
        .await
        .unwrap();
    let mut tx = db.transaction().await.unwrap();
    assert!(active(&mut tx, &row.id).await.unwrap());
    tx.commit().await.unwrap();
    sqlx::query("update agent_runs set lifecycle_status='completed' where id='continuation'")
        .execute(db.pool())
        .await
        .unwrap();
    let mut tx = db.transaction().await.unwrap();
    assert!(!active(&mut tx, &row.id).await.unwrap());
}

#[tokio::test]
async fn completed_schedule_attempt_stays_active_until_its_command_exits() {
    let db = fixture().await;
    let row = inserted(&db).await;
    insert(&db, &row, "work", OccurrenceState::Submitted).await;
    seed_run(&db, "root", None, "completed").await;
    seed_run(&db, "continuation", None, "completed").await;
    sqlx::query("update agent_runs set previous_run_id='root' where id='continuation'")
        .execute(db.pool())
        .await
        .unwrap();
    sqlx::query("update prompt_schedule_occurrences set run_id='root' where id='work'")
        .execute(db.pool())
        .await
        .unwrap();
    sqlx::query("insert into background_jobs(id,chat_id,started_by_run_id,principal,command,cwd,notify,status,started_at) values('command',1,'continuation','owner','wait','/tmp','exit','running',1)").execute(db.pool()).await.unwrap();
    let mut tx = db.transaction().await.unwrap();
    assert!(active(&mut tx, &row.id).await.unwrap());
    tx.commit().await.unwrap();
    sqlx::query("update background_jobs set status='exited',ended_at=2 where id='command'")
        .execute(db.pool())
        .await
        .unwrap();
    let mut tx = db.transaction().await.unwrap();
    assert!(!active(&mut tx, &row.id).await.unwrap());
}

#[tokio::test]
async fn delayed_binding_and_recovery_keep_original_admission_but_follow_current_attempt() {
    for recover_first in [false, true] {
        let db = fixture().await;
        let row = inserted(&db).await;
        let occurrence = insert(&db, &row, "delayed", OccurrenceState::Admitting).await;
        let mut tx = db.write_transaction().await.unwrap();
        accepted_task_in(&mut tx, &occurrence, "original", 7, 9, true).await;
        tx.commit().await.unwrap();
        seed_run(&db, "next", None, "running").await;
        sqlx::query("update agent_runs set chat_id=9,previous_run_id='original' where id='next'")
            .execute(db.pool())
            .await
            .unwrap();
        sqlx::query("update agent_runs set lifecycle_status='completed' where id='original'")
            .execute(db.pool())
            .await
            .unwrap();
        sqlx::query(
            "insert into agent_run_events(run_id,sequence,event_json,created_at) values
            ('original',1,'{\"type\":\"run_started\"}','2000-01-01 00:00:01'),
            ('original',2,'{\"type\":\"run_completed\"}','2000-01-01 00:00:02'),
            ('next',1,'{\"type\":\"run_started\"}','2000-01-01 00:00:10')",
        )
        .execute(db.pool())
        .await
        .unwrap();
        sqlx::query("update task_executions set run_id='next' where task_id=7")
            .execute(db.pool())
            .await
            .unwrap();
        if recover_first {
            recover(&db, 0).await.unwrap();
        } else {
            bind_work(
                &db,
                "delayed",
                &TaskHandle {
                    task_id: 7,
                    chat_id: 9,
                    run_id: "original".into(),
                },
            )
            .await
            .unwrap();
        }
        let rows = activity_page(&db, "owner", &row.id, None).await.unwrap();
        assert_eq!(rows[0].1.state, OccurrenceState::Submitted);
        assert_eq!(rows[0].1.work.as_ref().unwrap().run_id, "next");
        assert_eq!(
            rows[0].1.execution_status,
            Some(kanto_contracts::tasks::TaskExecutionStatus::Running)
        );
        assert_eq!(rows[0].1.started_at, Some(946684810));
        assert_eq!(rows[0].1.finished_at, None);
        sqlx::query(
            "insert into agent_run_events(run_id,sequence,event_json,created_at) values
            ('next',2,'{\"type\":\"run_failed\"}','2000-01-01 00:00:35'),
            ('next',3,'{\"type\":\"done\"}','2000-01-01 00:00:40')",
        )
        .execute(db.pool())
        .await
        .unwrap();
        sqlx::query("update agent_runs set lifecycle_status='failed' where id='next'")
            .execute(db.pool())
            .await
            .unwrap();
        sqlx::query("insert into task_results(task_id,run_id,chat_id,status,through_message_id,committed_at) values(7,'next',9,'failed',99,1)").execute(db.pool()).await.unwrap();
        let rows = activity_page(&db, "owner", &row.id, None).await.unwrap();
        assert_eq!(
            rows[0].1.execution_status,
            Some(kanto_contracts::tasks::TaskExecutionStatus::Failed)
        );
        assert_eq!(rows[0].1.result_through_message_id, Some(99));
        assert_eq!(rows[0].1.started_at, Some(946684810));
        assert_eq!(rows[0].1.finished_at, Some(946684835));
        let latest = last_for_schedules(&db, "owner", &[row.id.clone()], false)
            .await
            .unwrap();
        assert_eq!(latest[&row.id], rows[0].1);
    }
}
