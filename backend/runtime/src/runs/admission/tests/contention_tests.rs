//! Disposable file-backed probes of the actual durable admission function.
//! Busy callbacks signal SQLite's real writer wait, not a scheduling sleep or
//! an admission retry. Both DELETE (fresh installations) and WAL are covered.
use super::*;
use crate::storage::db::test_support::writer_waiter;
use sqlx::sqlite::SqliteJournalMode;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::oneshot;

#[derive(Clone)]
struct OriginalWriter {
    resources: crate::resources::RuntimeResources,
    caller: crate::identity::caller::AuthenticatedCaller,
}
impl std::ops::Deref for OriginalWriter {
    type Target = Database;
    fn deref(&self) -> &Self::Target {
        &self.resources.store.database
    }
}
impl OriginalWriter {
    fn context(&self) -> RunContext<'_> {
        original_fixture::context(&self.resources, &self.caller)
            .with_chat_budget_policy(fixture_chat_budget_policy())
    }
    async fn persist(&self, prepared: PreparedChat) -> anyhow::Result<AdmittedChatRun> {
        persist_chat_admission_with_draft(&self.context(), self.caller.principal(), prepared, None)
            .await
    }
}

struct FileFixture {
    database: Database,
    writer: OriginalWriter,
    root: std::path::PathBuf,
    url: String,
    mode: SqliteJournalMode,
}

impl FileFixture {
    async fn new(mode: SqliteJournalMode) -> Self {
        let root = std::env::temp_dir().join(format!(
            "kanto-admission-contention-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir(&root).unwrap();
        let url = format!("sqlite://{}", root.join("state.sqlite3").display());
        let database = Database::connect(&url).await.unwrap();
        sqlx::query(match mode {
            SqliteJournalMode::Wal => "pragma journal_mode=wal",
            _ => "pragma journal_mode=delete",
        })
        .execute(database.sqlite_pool().unwrap())
        .await
        .unwrap();
        migrate_admission_fixture(&database).await;
        let resources = original_fixture::resources(&database, &root);
        let caller = original_fixture::caller(&resources, "owner").await;
        Self {
            database,
            writer: OriginalWriter { resources, caller },
            root,
            url,
            mode,
        }
    }

    async fn waiter(&self, bound: Duration) -> (OriginalWriter, oneshot::Receiver<()>) {
        let (database, observed) = writer_waiter(&self.url, self.mode, bound).await;
        // Only the disposable SQLite connection differs. Every writer retains
        // the original credential-store/custody/operation/session/lifecycle owners;
        // its identity service and issued caller use this ACTUAL supplied pool.
        let original = &self.writer.resources;
        let mut store = crate::storage::installed::DurableStore::from_test_database(
            database,
            self.root.clone(),
        );
        store.provider_operations = original.store.provider_operations.clone();
        store.provider_sessions = original.store.provider_sessions.clone();
        store.attachment_uploads = original.store.attachment_uploads.clone();
        let resources = crate::resources::RuntimeResources {
            store,
            ..original.clone()
        };
        assert!(Arc::ptr_eq(
            &resources.handles.lifecycle,
            &original.handles.lifecycle
        ));
        assert!(Arc::ptr_eq(
            &resources.handles.provider_operations,
            &original.handles.provider_operations
        ));
        assert!(Arc::ptr_eq(
            &resources.handles.provider_sessions,
            &original.handles.provider_sessions
        ));
        assert!(Arc::ptr_eq(
            &resources.handles.running_runs,
            &original.handles.running_runs
        ));
        assert!(resources
            .credential_store
            .shares_lock_with(&original.credential_store));
        assert!(resources
            .credentials
            .store()
            .shares_lock_with(original.credentials.store()));
        let caller = original_fixture::caller(&resources, "owner").await;
        (OriginalWriter { resources, caller }, observed)
    }
}

impl Drop for FileFixture {
    fn drop(&mut self) {
        // Disposable fixtures only. Live connections may finish closing after
        // unlink; no canonical paths/configuration or HOME are accessed.
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn prepared(chat_id: i64, prompt: &str) -> PreparedChat {
    let mut request =
        AdmittedRunRequest::from_intent(intent(Some("fixture"), Some("fixture"), Some("fixture")));
    request.chat_id = chat_id;
    request.prompt = prompt.into();
    request.execution_principal = Some("owner".into());
    request.instructions = Some("Disposable SQL fixture; no inference.".into());
    PreparedChat {
        request,
        project_record: None,
        bot_members: None,
        unbound_scratch: None,
    }
}

async fn observed(receiver: oneshot::Receiver<()>) {
    tokio::time::timeout(Duration::from_secs(5), receiver)
        .await
        .expect("SQLite never reached the contested writer lock")
        .unwrap();
}

async fn count(database: &Database, table: &str) -> i64 {
    let query = match table {
        "chats" => "select count(*) from chats",
        "messages" => "select count(*) from messages",
        "chat_runtime_selections" => "select count(*) from chat_runtime_selections",
        "agent_runs" => "select count(*) from agent_runs",
        "agent_run_events" => "select count(*) from agent_run_events",
        _ => panic!("unknown fixture table"),
    };
    sqlx::query_scalar(query)
        .fetch_one(database.sqlite_pool().unwrap())
        .await
        .unwrap()
}

async fn assert_no_admission(database: &Database) {
    for table in [
        "chats",
        "messages",
        "chat_runtime_selections",
        "agent_runs",
        "agent_run_events",
    ] {
        assert_eq!(count(database, table).await, 0, "partial {table}");
    }
}

async fn assert_intent(database: &Database, admitted: &AdmittedChatRun, prompt: &str) {
    let pool = database.sqlite_pool().unwrap();
    let (chat, json, status): (i64, String, String) =
        sqlx::query_as("select chat_id,request_json,lifecycle_status from agent_runs where id=$1")
            .bind(&admitted.run_id)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(chat, admitted.chat_id);
    assert_eq!(status, "queued");
    let stored = AdmittedRunRequest::decode_stored_snapshot(&json).unwrap();
    assert_eq!(stored.chat_id, chat);
    assert_eq!(stored.prompt, prompt);
    assert_eq!(stored.execution_principal(), Some("owner"));
    let turn: String =
        sqlx::query_scalar("select content from messages where chat_id=$1 and role='user'")
            .bind(chat)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(turn, prompt);
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "select count(*) from chat_runtime_selections where chat_id=$1"
        )
        .bind(chat)
        .fetch_one(pool)
        .await
        .unwrap(),
        1
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("select count(*) from agent_run_events where run_id=$1")
            .bind(&admitted.run_id)
            .fetch_one(pool)
            .await
            .unwrap(),
        1
    );
}

async fn deferred_upgrade(mode: SqliteJournalMode, expected_code: &str) {
    let fixture = FileFixture::new(mode).await;
    let (other, _) = fixture.waiter(Duration::from_secs(2)).await;
    let mut first = fixture.database.transaction().await.unwrap();
    let mut second = other.transaction().await.unwrap();
    assert!(chat_admission::principal_enabled(&mut first, "owner")
        .await
        .unwrap());
    assert!(chat_admission::principal_enabled(&mut second, "owner")
        .await
        .unwrap());
    let chat = chat_admission::insert_chat(&mut first, "winner", None)
        .await
        .unwrap();
    chat_admission::insert_run(&mut first, "winner", chat, "{}")
        .await
        .unwrap();
    if matches!(mode, SqliteJournalMode::Wal) {
        first.commit().await.unwrap();
        let error = chat_admission::insert_chat(&mut second, "loser", None)
            .await
            .unwrap_err();
        let sqlx::Error::Database(error) = error.downcast_ref::<sqlx::Error>().unwrap() else {
            panic!("not SQLite busy")
        };
        assert_eq!(error.code().as_deref(), Some(expected_code));
        second.rollback().await.unwrap();
    } else {
        // DELETE: the first writer cannot commit until the second reader drops.
        // The reader's upgrade cannot wait for that writer without deadlock.
        let error = chat_admission::insert_chat(&mut second, "loser", None)
            .await
            .unwrap_err();
        let sqlx::Error::Database(error) = error.downcast_ref::<sqlx::Error>().unwrap() else {
            panic!("not SQLite busy")
        };
        assert_eq!(error.code().as_deref(), Some(expected_code));
        second.rollback().await.unwrap();
        first.commit().await.unwrap();
    }
    assert_eq!(count(&fixture.database, "chats").await, 1);
    assert_eq!(count(&fixture.database, "agent_runs").await, 1);
    other.sqlite_pool().unwrap().close().await;
}

#[tokio::test]
async fn deferred_delete_upgrade_reproduces_precommit_busy_without_losing_winner() {
    deferred_upgrade(SqliteJournalMode::Delete, "5").await;
}

#[tokio::test]
async fn deferred_wal_upgrade_reproduces_busy_snapshot_without_losing_winner() {
    deferred_upgrade(SqliteJournalMode::Wal, "517").await;
}

async fn concurrent_valid(mode: SqliteJournalMode) {
    let fixture = FileFixture::new(mode).await;
    let (a, a_wait) = fixture.waiter(Duration::from_secs(2)).await;
    let (b, b_wait) = fixture.waiter(Duration::from_secs(2)).await;
    let blocker = fixture.database.write_transaction().await.unwrap();
    let a_db = a.clone();
    let b_db = b.clone();
    let first = tokio::spawn(async move { a_db.persist(prepared(0, "first")).await });
    let second = tokio::spawn(async move { b_db.persist(prepared(0, "second")).await });
    observed(a_wait).await;
    observed(b_wait).await;
    assert_no_admission(&fixture.database).await;
    blocker.rollback().await.unwrap();
    let first = first.await.unwrap().unwrap();
    let second = second.await.unwrap().unwrap();
    assert_ne!(first.chat_id, second.chat_id);
    assert_ne!(first.run_id, second.run_id);
    assert_intent(&fixture.database, &first, "first").await;
    assert_intent(&fixture.database, &second, "second").await;
    for table in [
        "chats",
        "messages",
        "chat_runtime_selections",
        "agent_runs",
        "agent_run_events",
    ] {
        assert_eq!(
            count(&fixture.database, table).await,
            2,
            "lost/duplicated {table}"
        );
    }
    a.sqlite_pool().unwrap().close().await;
    b.sqlite_pool().unwrap().close().await;
}

#[tokio::test]
async fn concurrent_valid_admissions_delete_commit_each_intent_once() {
    concurrent_valid(SqliteJournalMode::Delete).await;
}

#[tokio::test]
async fn concurrent_valid_admissions_wal_commit_each_intent_once() {
    concurrent_valid(SqliteJournalMode::Wal).await;
}

#[tokio::test]
async fn same_chat_competitors_recheck_active_run_after_writer_wait() {
    let fixture = FileFixture::new(SqliteJournalMode::Delete).await;
    let chat =
        crate::storage::db::queries::conversations::create_chat(&fixture.database, "existing")
            .await
            .unwrap();
    let (a, a_wait) = fixture.waiter(Duration::from_secs(2)).await;
    let (b, b_wait) = fixture.waiter(Duration::from_secs(2)).await;
    let blocker = fixture.database.write_transaction().await.unwrap();
    let a_db = a.clone();
    let b_db = b.clone();
    let first = tokio::spawn(async move { a_db.persist(prepared(chat, "first")).await });
    let second = tokio::spawn(async move { b_db.persist(prepared(chat, "second")).await });
    observed(a_wait).await;
    observed(b_wait).await;
    blocker.rollback().await.unwrap();
    let first = first.await.unwrap();
    let second = second.await.unwrap();
    assert_ne!(first.is_ok(), second.is_ok());
    let rejected = if let Err(error) = first {
        error
    } else {
        second.err().unwrap()
    };
    assert!(rejected
        .to_string()
        .contains("already has a run in progress"));
    for table in ["chats", "messages", "chat_runtime_selections", "agent_runs"] {
        assert_eq!(
            count(&fixture.database, table).await,
            1,
            "duplicate {table}"
        );
    }
    a.sqlite_pool().unwrap().close().await;
    b.sqlite_pool().unwrap().close().await;
}

#[tokio::test]
async fn principal_disable_and_role_revocation_during_wait_reject_without_rows() {
    for revocation in [
        "update users set enabled=false where id='owner'",
        "update users set role='viewer' where id='owner'",
    ] {
        let fixture = FileFixture::new(SqliteJournalMode::Delete).await;
        let (waiter, waiting) = fixture.waiter(Duration::from_secs(2)).await;
        let mut blocker = fixture
            .database
            .sqlite_pool()
            .unwrap()
            .begin_with("BEGIN IMMEDIATE")
            .await
            .unwrap();
        let db = waiter.clone();
        let admission = tokio::spawn(async move { db.persist(prepared(0, "revoked")).await });
        observed(waiting).await;
        sqlx::query(revocation)
            .execute(&mut *blocker)
            .await
            .unwrap();
        blocker.commit().await.unwrap();
        assert!(admission
            .await
            .unwrap()
            .err()
            .unwrap()
            .to_string()
            .contains("Only an administrator"));
        assert_no_admission(&fixture.database).await;
        waiter.sqlite_pool().unwrap().close().await;
    }
}

#[tokio::test]
async fn directory_and_project_revocation_during_wait_reject_without_admission() {
    for revocation in [
        "update workspaces set principal_id='intruder' where id='directory'",
        "update project_owners set principal_id='intruder' where project_id=1",
    ] {
        let fixture = FileFixture::new(SqliteJournalMode::Delete).await;
        let pool = fixture.database.sqlite_pool().unwrap();
        sqlx::query(
            "insert into workspaces(id,principal_id,label,path,device,inode) values('directory','owner','fixture','/disposable','0','0')",
        )
        .execute(pool)
        .await
        .unwrap();
        sqlx::query("insert into projects(id,title,location) values(1,'fixture','/disposable')")
            .execute(pool)
            .await
            .unwrap();
        sqlx::query("insert into project_owners values(1,'owner')")
            .execute(pool)
            .await
            .unwrap();
        let mut accepted = prepared(0, "revoked project");
        accepted.request.project_directory_id = Some("directory".into());
        accepted.project_record = Some(1);
        let (waiter, waiting) = fixture.waiter(Duration::from_secs(2)).await;
        let mut blocker = fixture
            .database
            .sqlite_pool()
            .unwrap()
            .begin_with("BEGIN IMMEDIATE")
            .await
            .unwrap();
        let db = waiter.clone();
        let admission = tokio::spawn(async move { db.persist(accepted).await });
        observed(waiting).await;
        sqlx::query(revocation)
            .execute(&mut *blocker)
            .await
            .unwrap();
        blocker.commit().await.unwrap();
        assert!(admission
            .await
            .unwrap()
            .err()
            .unwrap()
            .to_string()
            .contains("You no longer have access to this project"));
        assert_no_admission(&fixture.database).await;
        waiter.sqlite_pool().unwrap().close().await;
    }
}

#[tokio::test]
async fn cancelled_writer_acquisition_releases_sqlx_custody_without_partial_admission() {
    let fixture = FileFixture::new(SqliteJournalMode::Delete).await;
    let (waiter, waiting) = fixture.waiter(Duration::from_secs(2)).await;
    let blocker = fixture.database.write_transaction().await.unwrap();
    let db = waiter.clone();
    let admission = tokio::spawn(async move { db.persist(prepared(0, "cancelled")).await });
    observed(waiting).await;
    admission.abort();
    assert!(admission.await.err().unwrap().is_cancelled());
    blocker.rollback().await.unwrap();
    // One connection: reuse must observe rollback of any BEGIN acknowledged
    // after cancellation, not a leaked writer reservation/transaction depth.
    let probe = tokio::time::timeout(Duration::from_secs(5), waiter.write_transaction())
        .await
        .unwrap()
        .unwrap();
    probe.rollback().await.unwrap();
    assert_no_admission(&fixture.database).await;
    let admitted = waiter
        .persist(prepared(0, "after cancellation"))
        .await
        .unwrap();
    assert_intent(&fixture.database, &admitted, "after cancellation").await;
    waiter.sqlite_pool().unwrap().close().await;
}

#[tokio::test]
async fn held_writer_returns_bounded_busy_without_partial_admission_or_retry() {
    let fixture = FileFixture::new(SqliteJournalMode::Delete).await;
    let (waiter, waiting) = fixture.waiter(Duration::from_millis(40)).await;
    let blocker = fixture.database.write_transaction().await.unwrap();
    let db = waiter.clone();
    let admission = tokio::spawn(async move { db.persist(prepared(0, "blocked")).await });
    observed(waiting).await;
    let error = tokio::time::timeout(Duration::from_secs(5), admission)
        .await
        .unwrap()
        .unwrap()
        .err()
        .unwrap();
    let sqlx::Error::Database(error) = error.downcast_ref::<sqlx::Error>().unwrap() else {
        panic!("not SQLite busy")
    };
    assert_eq!(error.code().as_deref(), Some("5"));
    assert_no_admission(&fixture.database).await;
    blocker.rollback().await.unwrap();
    assert_no_admission(&fixture.database).await;
    waiter.sqlite_pool().unwrap().close().await;
}

#[tokio::test]
async fn sql_failure_after_run_insert_rolls_back_all_admission_facts() {
    let fixture = FileFixture::new(SqliteJournalMode::Delete).await;
    sqlx::query("create trigger fail_admission_event before insert on agent_run_events begin select raise(abort,'fixture event fault'); end")
        .execute(fixture.database.sqlite_pool().unwrap()).await.unwrap();
    let error = fixture
        .writer
        .persist(prepared(0, "rollback"))
        .await
        .err()
        .unwrap();
    assert!(error.to_string().contains("fixture event fault"));
    assert_no_admission(&fixture.database).await;
}

#[tokio::test]
async fn cancelled_after_sql_writes_rolls_back_chat_turn_selection_run_and_event() {
    let fixture = FileFixture::new(SqliteJournalMode::Delete).await;
    let db = fixture.database.clone();
    let (written, observed_writes) = oneshot::channel();
    let admission = tokio::spawn(async move {
        let mut tx = db.write_transaction().await.unwrap();
        assert!(chat_admission::principal_enabled(&mut tx, "owner")
            .await
            .unwrap());
        let chat = chat_admission::insert_chat(&mut tx, "cancelled", None)
            .await
            .unwrap();
        chat_admission::insert_user_message(&mut tx, chat, "cancelled", None, &[])
            .await
            .unwrap();
        chat_admission::save_runtime_selection(
            &mut tx, chat, "", "fixture", "fixture", "default", None,
        )
        .await
        .unwrap();
        chat_admission::save_access_scope(
            &mut tx,
            chat,
            kanto_contracts::runs::access::AccessScope::ReadOnly,
        )
        .await
        .unwrap();
        chat_admission::insert_run(&mut tx, "cancelled", chat, "{}")
            .await
            .unwrap();
        crate::storage::db::queries::runs::events::append_serialized_in(&mut tx, "cancelled", "{}")
            .await
            .unwrap();
        written.send(()).unwrap();
        std::future::pending::<()>().await;
        tx.commit().await.unwrap();
    });
    observed_writes.await.unwrap();
    admission.abort();
    assert!(admission.await.unwrap_err().is_cancelled());
    assert_no_admission(&fixture.database).await;
    let probe = fixture.database.write_transaction().await.unwrap();
    probe.rollback().await.unwrap();
}

#[tokio::test]
async fn cancellation_during_commit_wait_can_leave_one_complete_recoverable_intent() {
    let fixture = FileFixture::new(SqliteJournalMode::Delete).await;
    let (waiter, waiting) = fixture.waiter(Duration::from_secs(2)).await;
    let mut reader = fixture.database.transaction().await.unwrap();
    assert!(chat_admission::principal_enabled(&mut reader, "owner")
        .await
        .unwrap());
    let db = waiter.clone();
    let admission =
        tokio::spawn(async move { db.persist(prepared(0, "commit acknowledgement lost")).await });
    // In DELETE mode a reader does not block BEGIN IMMEDIATE or the writes;
    // its shared lock blocks COMMIT. This signal is therefore post-write, not
    // acquisition. Cancellation loses the acknowledgement, not SQL custody.
    // Do not open another reader now: SQLite's pending COMMIT blocks new
    // readers, which would exhaust the fixture deadline before cancellation.
    observed(waiting).await;
    admission.abort();
    assert!(admission.await.err().unwrap().is_cancelled());
    reader.rollback().await.unwrap();
    waiter.sqlite_pool().unwrap().close().await;
    // SQLx's worker finishes COMMIT and suppresses the cancelled caller's
    // queued rollback of an already-committed transaction. Never replay this
    // admission on the assumption that cancelled ingress means no chat exists.
    for table in [
        "chats",
        "messages",
        "chat_runtime_selections",
        "agent_runs",
        "agent_run_events",
    ] {
        assert_eq!(
            count(&fixture.database, table).await,
            1,
            "lost/partial {table}"
        );
    }
    let (run_id, chat_id): (String, i64) = sqlx::query_as("select id,chat_id from agent_runs")
        .fetch_one(fixture.database.sqlite_pool().unwrap())
        .await
        .unwrap();
    let admitted = AdmittedChatRun {
        run_id,
        chat_id,
        title: "commit acknowledgement lost".into(),
    };
    assert_intent(&fixture.database, &admitted, "commit acknowledgement lost").await;
}

#[tokio::test]
async fn default_read_transaction_does_not_reserve_the_writer() {
    let fixture = FileFixture::new(SqliteJournalMode::Wal).await;
    let mut reader = fixture.database.transaction().await.unwrap();
    assert!(chat_admission::principal_enabled(&mut reader, "owner")
        .await
        .unwrap());
    let admitted = tokio::time::timeout(
        Duration::from_secs(5),
        fixture
            .writer
            .persist(prepared(0, "writer alongside reader")),
    )
    .await
    .unwrap()
    .unwrap();
    assert_intent(&fixture.database, &admitted, "writer alongside reader").await;
    reader.rollback().await.unwrap();
}

#[tokio::test]
async fn postcommit_coordinator_busy_retains_intent_for_same_run_cancellation_recovery() {
    let fixture = FileFixture::new(SqliteJournalMode::Delete).await;
    let (waiter, waiting) = fixture.waiter(Duration::from_millis(40)).await;
    let admitted = waiter
        .persist(prepared(0, "committed before busy"))
        .await
        .unwrap();
    assert_eq!(
        crate::storage::db::queries::runs::update_agent_run_status(
            &fixture.database,
            &admitted.run_id,
            crate::runs::lifecycle::ActiveStatus::Cancelling,
            None,
        )
        .await
        .unwrap(),
        1
    );
    let blocker = fixture.database.write_transaction().await.unwrap();
    let context = waiter.context();
    let ((), result) = tokio::join!(observed(waiting), start_committed_chat(&context, &admitted));
    let error = result.unwrap_err();
    assert!(error.to_string().contains("admission committed"));
    let sqlx::Error::Database(sqlite) = error.downcast_ref::<sqlx::Error>().unwrap() else {
        panic!("not SQLite busy")
    };
    assert_eq!(sqlite.code().as_deref(), Some("5"));
    blocker.rollback().await.unwrap();
    for table in [
        "chats",
        "messages",
        "chat_runtime_selections",
        "agent_runs",
        "agent_run_events",
    ] {
        assert_eq!(
            count(&fixture.database, table).await,
            1,
            "postcommit busy lost/duplicated {table}"
        );
    }
    // Recover the SAME committed identity, never replay chat admission. Durable
    // cancellation still wins and no provider/unknown effect is replayed.
    start_committed_chat(&context, &admitted).await.unwrap();
    let status: String = sqlx::query_scalar("select lifecycle_status from agent_runs where id=$1")
        .bind(&admitted.run_id)
        .fetch_one(fixture.database.sqlite_pool().unwrap())
        .await
        .unwrap();
    assert_eq!(status, "cancelled");
    for table in ["chats", "messages", "chat_runtime_selections", "agent_runs"] {
        assert_eq!(
            count(&fixture.database, table).await,
            1,
            "recovery duplicated {table}"
        );
    }
    waiter.sqlite_pool().unwrap().close().await;
}

#[tokio::test]
async fn postcommit_coordinator_sql_failure_retains_exact_committed_intent() {
    let fixture = FileFixture::new(SqliteJournalMode::Delete).await;
    let admitted = fixture
        .writer
        .persist(prepared(0, "committed"))
        .await
        .unwrap();
    // Coordinator recovery really reads this table. Deliberately remove only
    // the disposable fixture table AFTER commit; no providers are contacted.
    sqlx::query("drop table agent_run_events")
        .execute(fixture.database.sqlite_pool().unwrap())
        .await
        .unwrap();
    let context = fixture.writer.context();
    let error = start_committed_chat(&context, &admitted).await.unwrap_err();
    let diagnostic = format!("{error:#}");
    assert!(diagnostic.contains("admission committed"), "{diagnostic}");
    assert!(diagnostic.contains(&admitted.run_id), "{diagnostic}");
    assert!(
        diagnostic.contains("no such table: agent_run_events"),
        "{diagnostic}"
    );
    for table in ["chats", "messages", "chat_runtime_selections", "agent_runs"] {
        assert_eq!(
            count(&fixture.database, table).await,
            1,
            "committed {table} was lost/duplicated"
        );
    }
    let json: String = sqlx::query_scalar("select request_json from agent_runs where id=$1")
        .bind(&admitted.run_id)
        .fetch_one(fixture.database.sqlite_pool().unwrap())
        .await
        .unwrap();
    let stored = AdmittedRunRequest::decode_stored_snapshot(&json).unwrap();
    assert_eq!(stored.chat_id, admitted.chat_id);
    assert_eq!(stored.prompt, "committed");
}
