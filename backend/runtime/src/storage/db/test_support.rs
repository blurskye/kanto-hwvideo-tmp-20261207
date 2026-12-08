//! Disposable SQLite fixtures for runtime tests.
//!
//! Fixtures are in-memory or temporary-file SQLite databases owned by this
//! process; they never connect to an existing database or user state. Fixture
//! SQL and raw driver access stay in this module so a later opaque
//! `Database`/`Transaction` change adapts one test-support owner instead of
//! scattering driver access through test files.

use crate::storage::db::{Database, Transaction};
use rusqlite::ffi;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};
use std::{
    ffi::c_void,
    path::PathBuf,
    str::FromStr,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
use tokio::sync::oneshot;

struct BusyWait {
    reached: Mutex<Option<oneshot::Sender<()>>>,
    started: Mutex<Option<Instant>>,
    bound: Duration,
}

// SQLx's locked handle excludes its worker during installation. SQLite owns
// this Arc through a test-only function's destructor until connection close;
// even a panicking/cancelled fixture cannot leave a dangling busy-handler arg.
unsafe extern "C" fn busy_wait(arg: *mut c_void, prior: i32) -> i32 {
    let wait = unsafe { &*arg.cast::<BusyWait>() };
    if let Ok(mut reached) = wait.reached.lock() {
        if let Some(reached) = reached.take() {
            let _ = reached.send(());
        }
    }
    let Ok(mut started) = wait.started.lock() else {
        return 0;
    };
    if prior == 0 {
        *started = Some(Instant::now());
    }
    if started.is_none_or(|started| started.elapsed() >= wait.bound) {
        return 0;
    }
    drop(started);
    std::thread::sleep(Duration::from_millis(1));
    1
}

unsafe extern "C" fn observer_anchor(
    context: *mut ffi::sqlite3_context,
    _: i32,
    _: *mut *mut ffi::sqlite3_value,
) {
    unsafe { ffi::sqlite3_result_null(context) };
}

unsafe extern "C" fn drop_observer(arg: *mut c_void) {
    drop(unsafe { Arc::from_raw(arg.cast::<BusyWait>()) });
}

/// A separate SQLite pool with a bounded observation of an actual writer wait.
pub(crate) async fn writer_waiter(
    url: &str,
    mode: SqliteJournalMode,
    bound: Duration,
) -> (Database, oneshot::Receiver<()>) {
    let (reached, observed) = oneshot::channel();
    let wait = Arc::new(BusyWait {
        reached: Mutex::new(Some(reached)),
        started: Mutex::new(None),
        bound,
    });
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .after_connect(move |conn, _| {
            let wait = wait.clone();
            Box::pin(async move {
                let mut handle = conn.lock_handle().await?;
                let raw = Arc::into_raw(wait).cast_mut().cast::<c_void>();
                let rc = unsafe {
                    ffi::sqlite3_create_function_v2(
                        handle.as_raw_handle().as_ptr(),
                        c"kanto_busy_observer".as_ptr(),
                        0,
                        ffi::SQLITE_UTF8,
                        raw,
                        Some(observer_anchor),
                        None,
                        None,
                        Some(drop_observer),
                    )
                };
                // SQLite invokes the destructor even on registration error.
                assert_eq!(rc, ffi::SQLITE_OK);
                assert_eq!(
                    unsafe {
                        ffi::sqlite3_busy_handler(
                            handle.as_raw_handle().as_ptr(),
                            Some(busy_wait),
                            raw,
                        )
                    },
                    ffi::SQLITE_OK
                );
                Ok(())
            })
        })
        .connect_with(
            SqliteConnectOptions::from_str(url)
                .unwrap()
                .foreign_keys(true)
                .journal_mode(mode),
        )
        .await
        .unwrap();
    (Database::from_sqlite_pool(pool), observed)
}

/// Reserve the real SQLite writer without taking the runtime's writer mutex.
pub(crate) async fn hold_writer(database: &Database) -> Transaction<'_> {
    let mut tx = database.transaction().await.unwrap();
    sqlx::query("update canonical_schema_migrations set version=version where 0")
        .execute(&mut **tx.transaction_mut())
        .await
        .unwrap();
    tx
}

/// Wait until the only competing operation has entered the runtime writer
/// and is blocked by the fixture's SQLite transaction.
pub(crate) async fn wait_for_writer(database: &Database) {
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            if database.writer.try_lock().is_err() {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the competing operation did not take the runtime writer mutex");
}

/// Whether a provider request body is the app's own chat-title request, which
/// fixtures that count model calls do not count.
pub(crate) fn is_title_request(input: &serde_json::Value) -> bool {
    input["messages"]
        .as_array()
        .and_then(|messages| messages.iter().rev().find(|m| m["role"] == "user"))
        .and_then(|m| m["content"].as_str())
        .is_some_and(|content| content.starts_with("Write a title"))
}

pub(crate) struct TestDirectory {
    root: PathBuf,
    preserve: AtomicBool,
}
impl TestDirectory {
    pub(crate) fn new() -> Self {
        let root = temp_root();
        std::fs::create_dir_all(&root).unwrap();
        Self {
            root,
            preserve: AtomicBool::new(false),
        }
    }

    pub(crate) fn preserve(&self) {
        self.preserve.store(true, Ordering::Relaxed);
    }
}
impl std::ops::Deref for TestDirectory {
    type Target = std::path::Path;
    fn deref(&self) -> &Self::Target {
        &self.root
    }
}
impl Drop for TestDirectory {
    fn drop(&mut self) {
        if !self.preserve.load(Ordering::Relaxed) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }
}

pub(crate) async fn owner_caller(
    database: &Database,
    root: &std::path::Path,
) -> crate::identity::caller::AuthenticatedCaller {
    seed_user(database, "owner").await;
    let store = crate::storage::installed::DurableStore::from_test_database(
        database.clone(),
        root.to_owned(),
    );
    let resources = crate::resources::RuntimeResources::from_store(store, root).unwrap();
    crate::identity::caller::test_support::caller(&resources, "owner")
        .await
        .unwrap()
}

pub(crate) struct Fixture {
    pub(crate) database: Database,
    pub(crate) root: PathBuf,
    _directory: std::sync::Arc<TestDirectory>,
}

impl Fixture {
    pub(crate) async fn sqlite() -> Self {
        Self::open(true).await
    }

    pub(crate) fn directory(&self) -> std::sync::Arc<TestDirectory> {
        self._directory.clone()
    }

    /// An empty disposable database without the partial runtime fixture
    /// schema. Canonical migration fixtures use this so the real migration
    /// chain owns the schema.
    pub(crate) async fn canonical() -> Self {
        Self::open(false).await
    }

    async fn open(fixture_schema: bool) -> Self {
        let directory = TestDirectory::new();
        let root = directory.to_path_buf();
        // File-backed SQLite: shared-cache in-memory pools can reject the
        // concurrent read/write races these fixtures exercise.
        let url = format!("sqlite://{}", root.join("fixture.sqlite3").display());
        let database = Database::connect(&url).await.unwrap_or_else(|error| {
            panic!("fixture database '{url}' could not be opened: {error:#}")
        });
        if fixture_schema {
            schema(&database).await;
        }
        Self {
            database,
            root,
            _directory: std::sync::Arc::new(directory),
        }
    }
}

#[tokio::test]
async fn fixture_directory_is_removed_on_drop_and_unwind() {
    let fixture = Fixture::sqlite().await;
    let root = fixture.root.clone();
    fixture.database.pool().close().await;
    drop(fixture);
    assert!(!root.exists());
    let fixture = Fixture::sqlite().await;
    let root = fixture.root.clone();
    fixture.database.pool().close().await;
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            let _fixture = fixture;
            panic!("fixture unwind");
        }))
        .is_err()
    );
    assert!(!root.exists());
}

fn temp_root() -> PathBuf {
    std::env::temp_dir().join(format!(
        "kanto-sqlite-fixture-{:032x}",
        rand::random::<u128>()
    ))
}

/// Actual installed schema on an owned disposable database. No routes, saved
/// limits, active hooks, grants or model overrides are invented by the fixture.
async fn schema(database: &Database) {
    crate::storage::db::migrations::canonical::migrate(database)
        .await
        .unwrap();
    execute(
        database,
        "insert into chats(id,title) values(1,'fixture') on conflict(id) do nothing",
    )
    .await
    .unwrap();
}

/// Run one fixture statement. Literal SQL only; no production SQL lives here.
pub(crate) async fn execute(database: &Database, statement: &'static str) -> anyhow::Result<()> {
    sqlx::query(statement).execute(database.pool()).await?;
    Ok(())
}

pub(crate) async fn seed_user(database: &Database, id: &str) {
    sqlx::query("insert into users(id,username,role,enabled,created_at,updated_at) values($1,$1,'admin',true,0,0) on conflict(id) do nothing")
        .bind(id)
        .execute(database.pool())
        .await
        .unwrap();
}

pub(crate) async fn seed_task(database: &Database, id: i64, title: &str) {
    sqlx::query("insert into tasks(id,title) values($1,$2)")
        .bind(id)
        .bind(title)
        .execute(database.pool())
        .await
        .unwrap();
}

/// Attach an executable task to a run so terminal settlement must commit the
/// task result in the same transaction. `execution_chat_id` is unique per
/// execution, so callers seed a dedicated chat row for each attached task.
pub(crate) async fn attach_task_execution(
    database: &Database,
    task_id: i64,
    operation_id: &str,
    run_id: &str,
    execution_chat_id: i64,
) {
    let statement = "insert into task_executions(task_id,principal_id,operation_id,intent_hash,objective,criteria_json,caller_chat_id,bot_id,run_id,limits_json,model_limit,tool_limit,worker_limit,deadline,chat_id) values($1,'owner',$2,'hash','objective','[]',null,null,$3,'{}',1,1,1,4102444800,$4)";
    sqlx::query(statement)
        .bind(task_id)
        .bind(operation_id)
        .bind(run_id)
        .bind(execution_chat_id)
        .execute(database.pool())
        .await
        .unwrap();
}

pub(crate) async fn seed_chat(database: &Database, id: i64) {
    let query = "insert into chats(id,title) values($1,'fixture') on conflict(id) do nothing";
    sqlx::query(query)
        .bind(id)
        .execute(database.pool())
        .await
        .unwrap();
}

/// Make the task-result insert fail so a terminal settlement must roll back
/// the whole transaction, including the lifecycle write and events.
pub(crate) async fn reject_task_results(database: &Database) {
    sqlx::query("create trigger reject_result before insert on task_results begin select raise(abort,'fixture rejection'); end")
        .execute(database.pool())
        .await
        .unwrap();
}

pub(crate) async fn task_result(
    database: &Database,
    task_id: i64,
    run_id: &str,
) -> Option<(String, i64)> {
    let query = "select status,committed_at from task_results where task_id=$1 and run_id=$2";
    sqlx::query_as(query)
        .bind(task_id)
        .bind(run_id)
        .fetch_optional(database.pool())
        .await
        .unwrap()
}

pub(crate) async fn task_result_count(database: &Database, run_id: &str) -> i64 {
    let query = "select count(*) from task_results where run_id=$1";
    sqlx::query_scalar(query)
        .bind(run_id)
        .fetch_one(database.pool())
        .await
        .unwrap()
}

/// Raw stored legacy `status` column; production code derives it from
/// `lifecycle_status`, and this read exists only to prove that derivation.
pub(crate) async fn legacy_status(database: &Database, run_id: &str) -> Option<String> {
    let query = "select status from agent_runs where id=$1";
    sqlx::query_scalar(query)
        .bind(run_id)
        .fetch_optional(database.pool())
        .await
        .unwrap()
}

pub(crate) async fn force_legacy_status(database: &Database, run_id: &str, value: &str) {
    let query = "update agent_runs set status=$2 where id=$1";
    sqlx::query(query)
        .bind(run_id)
        .bind(value)
        .execute(database.pool())
        .await
        .unwrap();
}

pub(crate) async fn force_lifecycle_status(database: &Database, run_id: &str, value: &str) {
    let query = "update agent_runs set lifecycle_status=$2 where id=$1";
    sqlx::query(query)
        .bind(run_id)
        .bind(value)
        .execute(database.pool())
        .await
        .unwrap();
}

#[tokio::test]
async fn execution_fixture_does_not_fabricate_a_chat_runtime() {
    let fixture = Fixture::sqlite().await;
    let database = &fixture.database;
    assert!(
        crate::storage::db::queries::conversations::load_chat_runtime(database, 1)
            .await
            .unwrap()
            .is_none(),
        "the fixture must not invent an access/model choice"
    );
    let legacy = r#"{"chat_id":1,"prompt":"legacy","execution_principal":"owner"}"#;
    crate::storage::db::queries::runs::submissions::fixture::insert_agent_run(
        database,
        "legacy-fixture",
        1,
        legacy,
    )
    .await
    .unwrap();
    let stored = crate::storage::db::queries::runs::agent_run_execution(database, "legacy-fixture")
        .await
        .unwrap()
        .unwrap()
        .1;
    assert_eq!(stored, legacy);
    let request =
        crate::runs::context::AdmittedRunRequest::decode_stored_snapshot(&stored).unwrap();
    assert_eq!(request.access_scope(), None);
    assert!(crate::runs::service::incomplete_snapshot_reason(&request).is_some());
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn seed_attachment(
    database: &Database,
    id: &str,
    name: &str,
    content_type: &str,
    original_size: i64,
    inline: &[u8],
    backend: &str,
    object_key: &str,
    stored_size: i64,
) -> anyhow::Result<()> {
    let q = "insert into attachments(id,name,content_type,original_size,compressed_data,storage_backend,object_key,compression,compressed_size) values($1,$2,$3,$4,$5,$6,$7,'zstd',$8) on conflict(id) do update set name=excluded.name,content_type=excluded.content_type,storage_backend=excluded.storage_backend,object_key=excluded.object_key,compression=excluded.compression,compressed_size=excluded.compressed_size";
    {
        let pool = database.pool();
        sqlx::query(q)
            .bind(id)
            .bind(name)
            .bind(content_type)
            .bind(original_size)
            .bind(inline)
            .bind(backend)
            .bind(object_key)
            .bind(stored_size)
            .execute(pool)
            .await?;
    }
    Ok(())
}
