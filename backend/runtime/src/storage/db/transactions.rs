//! The one database transaction boundary.
//!
//! A domain operation begins a [`Transaction`], passes it to named query
//! functions from any query module, then commits once or drops/rolls it back.
//! The SQLx transaction type never leaves [`crate::storage::db`].

use crate::storage::db::Database;
use anyhow::Context;

/// Opaque transaction over the installation's SQLite database.
///
/// Dropping an uncommitted transaction rolls it back; callers do not receive a
/// raw SQLx handle and therefore cannot commit a subset of the operation.
pub struct Transaction<'a> {
    inner: sqlx::Transaction<'static, sqlx::Sqlite>,
    writer: Option<tokio::sync::OwnedMutexGuard<()>>,
    database: &'a Database,
    pending: Vec<super::signals::Pending>,
}

impl Database {
    /// Begin one atomic boundary. Query modules share this handle instead of
    /// opening and committing per write.
    pub async fn transaction(&self) -> anyhow::Result<Transaction<'_>> {
        Ok(Transaction {
            inner: self.pool().begin().await?,
            writer: None,
            database: self,
            pending: Vec::new(),
        })
    }

    /// Begin a boundary known to write, acquiring SQLite's writer reservation
    /// BEFORE any authority/snapshot read. A deferred read-to-write upgrade can
    /// fail immediately with BUSY (or BUSY_SNAPSHOT in WAL), bypassing the busy
    /// timeout. BEGIN IMMEDIATE waits under the existing connection timeout;
    /// it does not retry the operation or change ordinary read transactions.
    /// SQLx retains rollback custody if acquisition is cancelled before ack.
    pub(crate) async fn write_transaction(&self) -> anyhow::Result<Transaction<'_>> {
        // SQLite has one writer. Waiting writers must not occupy every pool
        // connection while the current writer revalidates its caller.
        let writer = tokio::time::timeout(
            std::time::Duration::from_secs(30),
            self.writer.clone().lock_owned(),
        )
        .await
        .context("Timed out waiting for the database writer.")?;
        Ok(Transaction {
            inner: self.pool().begin_with("BEGIN IMMEDIATE").await?,
            writer: Some(writer),
            database: self,
            pending: Vec::new(),
        })
    }
}

impl<'a> Transaction<'a> {
    /// Durably commit every query executed on this transaction.
    pub async fn commit(self) -> anyhow::Result<()> {
        let Self {
            inner,
            writer,
            database,
            pending,
        } = self;
        if pending.is_empty() {
            let _writer = writer;
            inner.commit().await?;
            return Ok(());
        }
        // Retain the writer until the committed signals have been published.
        let database = database.clone();
        tokio::spawn(async move {
            let _writer = writer;
            inner.commit().await?;
            for item in pending {
                match item {
                    super::signals::Pending::Run(run) => database.signals().wake_run(&run),
                    super::signals::Pending::Touch(principal) => {
                        database.signals().touch(&principal)
                    }
                    super::signals::Pending::Event(principal, event) => {
                        database.signals().publish(&principal, event);
                    }
                }
            }
            Ok(())
        })
        .await?
    }

    /// This person's attention list may change once this transaction commits.
    pub(crate) fn touch(&mut self, principal: &str) {
        self.pending
            .push(super::signals::Pending::Touch(principal.to_owned()));
    }

    /// Announce an event to this person's devices once this transaction commits.
    pub(crate) fn publish(&mut self, principal: &str, event: kanto_contracts::events::AppEvent) {
        // Several writes can invalidate the same domain in one outcome. Devices
        // only need one reread after the entire transaction commits.
        if matches!(event, kanto_contracts::events::AppEvent::DataChanged { .. })
            && self.pending.iter().any(|pending| {
                matches!(pending, super::signals::Pending::Event(person, queued)
                    if person == principal && queued == &event)
            })
        {
            return;
        }
        self.pending
            .push(super::signals::Pending::Event(principal.to_owned(), event));
    }

    /// Wake readers of this run if this transaction commits.
    pub(crate) fn wake_run(&mut self, run: &str) {
        use super::signals::Pending;
        if !self
            .pending
            .iter()
            .any(|signal| matches!(signal, Pending::Run(id) if id == run))
        {
            self.pending.push(Pending::Run(run.to_owned()));
        }
    }

    /// Discard every query executed on this transaction.
    pub async fn rollback(self) -> anyhow::Result<()> {
        self.inner.rollback().await?;
        Ok(())
    }

    pub(crate) fn database(&self) -> &Database {
        self.database
    }

    /// Borrowed transaction handed to concrete query functions.
    pub(in crate::storage::db) fn transaction_mut(
        &mut self,
    ) -> &mut sqlx::Transaction<'static, sqlx::Sqlite> {
        &mut self.inner
    }
}

/// Run one query body against the transaction. Concrete query modules keep
/// literal SQL and bindings; this only removes the repeated borrow.
macro_rules! with_transaction {
    ($tx:expr, |$conn:ident| $body:expr) => {{
        let $conn = $tx.transaction_mut();
        $body
    }};
}

pub(in crate::storage::db) use with_transaction;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::db::queries::conversations::{edit, sidebar};

    async fn fixture() -> Database {
        let database = Database::connect("sqlite::memory:").await.unwrap();
        let pool = database.sqlite_pool().expect("sqlite fixture");
        sqlx::query(
            "create table chats(id integer primary key, title text not null, project_id integer, updated_at text)",
        )
        .execute(pool)
        .await
        .unwrap();
        sqlx::query("insert into chats(id,title) values(1,'original')")
            .execute(pool)
            .await
            .unwrap();
        sidebar::migrate(&database).await.unwrap();
        database
    }

    async fn title(database: &Database) -> String {
        sqlx::query_scalar("select title from chats where id=1")
            .fetch_one(database.sqlite_pool().expect("sqlite fixture"))
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn waiting_event_writers_leave_pool_connections_available_for_authorization() {
        let root = std::env::temp_dir().join(format!(
            "kanto-event-writers-{:032x}",
            rand::random::<u128>()
        ));
        std::fs::create_dir(&root).unwrap();
        let database = Database::connect(&format!("sqlite://{}/test.sqlite", root.display()))
            .await
            .unwrap();
        crate::storage::db::migrations::canonical::migrate(&database)
            .await
            .unwrap();
        crate::storage::db::queries::identity::create_local_owner(&database, "owner", "owner", 1)
            .await
            .unwrap();
        crate::storage::db::queries::identity::create_verified_session(
            &database, "token", "owner", 100, 1, None,
        )
        .await
        .unwrap();
        sqlx::query("insert into chats(id,title) values(1,'Fixture')")
            .execute(database.pool())
            .await
            .unwrap();
        sqlx::query("insert into agent_runs(id,chat_id,request_json,status,lifecycle_status) values('run',1,'{}','running','running')").execute(database.pool()).await.unwrap();
        let blocker = database.write_transaction().await.unwrap();
        let mut writers = tokio::task::JoinSet::new();
        for _ in 0..4 {
            let database = database.clone();
            writers.spawn(async move {
                for _ in 0..16 {
                    crate::storage::db::queries::runs::append_agent_event(
                        &database,
                        "run",
                        "{\"type\":\"thinking_completed\"}",
                    )
                    .await?;
                }
                Ok::<_, anyhow::Error>(())
            });
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        let principal = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            crate::storage::db::queries::identity::session_principal(&database, "token", 2),
        )
        .await
        .expect("event writers exhausted the authorization pool")
        .unwrap();
        assert_eq!(principal, Some(("owner".into(), "admin".into())));
        blocker.commit().await.unwrap();
        while let Some(result) = writers.join_next().await {
            result.unwrap().unwrap();
        }
        let events = crate::storage::db::queries::runs::agent_events_after(&database, "run", 0)
            .await
            .unwrap();
        assert_eq!(
            events
                .iter()
                .map(|(sequence, _)| *sequence)
                .collect::<Vec<_>>(),
            (1..=64).collect::<Vec<_>>()
        );
        let mut tx = database.write_transaction().await.unwrap();
        crate::storage::db::queries::runs::events::append_in(
            &mut tx,
            "run",
            kanto_contracts::runs::AgentEvent::ThinkingCompleted,
        )
        .await
        .unwrap();
        tx.rollback().await.unwrap();
        assert!(
            crate::storage::db::queries::runs::agent_events_after(&database, "run", 64)
                .await
                .unwrap()
                .is_empty()
        );
        let next = crate::storage::db::queries::runs::append_agent_event(&database, "run", "{}")
            .await
            .unwrap();
        assert_eq!(next, 65, "a rolled-back append must not consume a sequence");
        database.pool().close().await;
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn waiting_bot_writers_leave_pool_connections_available_for_authorization() {
        let root = std::env::temp_dir().join(format!(
            "kanto-event-writers-{:032x}",
            rand::random::<u128>()
        ));
        std::fs::create_dir(&root).unwrap();
        let database = Database::connect(&format!("sqlite://{}/test.sqlite", root.display()))
            .await
            .unwrap();
        crate::storage::db::migrations::canonical::migrate(&database)
            .await
            .unwrap();
        crate::storage::db::queries::identity::create_local_owner(&database, "owner", "owner", 1)
            .await
            .unwrap();
        crate::storage::db::queries::identity::create_verified_session(
            &database, "token", "owner", 100, 1, None,
        )
        .await
        .unwrap();
        sqlx::query("insert into chats(id,title) values(1,'Fixture')")
            .execute(database.pool())
            .await
            .unwrap();
        sqlx::query("insert into agent_runs(id,chat_id,request_json,status,lifecycle_status) values('run',1,'{}','running','running')").execute(database.pool()).await.unwrap();
        let blocker = database.write_transaction().await.unwrap();
        let mut writers = tokio::task::JoinSet::new();
        for index in 0..4 {
            let database = database.clone();
            writers.spawn(async move {
                crate::storage::db::queries::bots::insert(
                    &database,
                    "owner",
                    &kanto_contracts::bots::Bot {
                        memory: kanto_contracts::memory::MemoryLayers::BOTH,
                        secrets: Vec::new(),

                        id: format!("bot-{index}"),
                        name: "Bot".into(),
                        icon: "bot".into(),
                        avatar_seed: String::new(),
                        instructions: String::new(),
                        agent_id: "coding".into(),
                        model_selection: None,
                        provider: String::new(),
                        model: String::new(),
                        thinking_variant: String::new(),
                        engine: Default::default(),
                        ask_first: vec![],
                        tag: None,
                        browser: false,
                        projects: Default::default(),
                        created_at: 0,
                        revision: 1,
                    },
                )
                .await
            });
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        let principal = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            crate::storage::db::queries::identity::session_principal(&database, "token", 2),
        )
        .await
        .expect("event writers exhausted the authorization pool")
        .unwrap();
        assert_eq!(principal, Some(("owner".into(), "admin".into())));
        blocker.commit().await.unwrap();
        while let Some(result) = writers.join_next().await {
            result.unwrap().unwrap();
        }
        assert_eq!(
            crate::storage::db::queries::bots::list(&database, "owner")
                .await
                .unwrap()
                .len(),
            4
        );
        database.pool().close().await;
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn waiting_writers_leave_pool_connections_available_for_authorization() {
        let database = fixture().await;
        let blocker = database.write_transaction().await.unwrap();
        let mut writers = tokio::task::JoinSet::new();
        for _ in 0..8 {
            let database = database.clone();
            writers.spawn(async move { database.write_transaction().await?.commit().await });
        }
        // Let every pending writer reach its wait before requesting a reader.
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        let value: i64 = tokio::time::timeout(std::time::Duration::from_secs(1), async {
            sqlx::query_scalar("select 1")
                .fetch_one(database.pool())
                .await
        })
        .await
        .expect("pending SQLite writers exhausted the connection pool")
        .unwrap();
        assert_eq!(value, 1);
        blocker.commit().await.unwrap();
        while let Some(result) = writers.join_next().await {
            result.unwrap().unwrap();
        }
    }

    /// A multi-module transition that is dropped without commit must leave no
    /// partial write behind.
    #[tokio::test]
    async fn dropped_transaction_rolls_back_every_query_module() {
        let database = fixture().await;
        {
            let mut tx = database.write_transaction().await.unwrap();
            sidebar::bump_version(&mut tx).await.unwrap();
            edit::rename(&mut tx, 1, "changed").await.unwrap();
            // Dropped without commit.
        }
        assert_eq!(title(&database).await, "original");
        let mut tx = database.transaction().await.unwrap();
        assert_eq!(sidebar::revision(&mut tx).await.unwrap(), 0);
    }

    /// Explicit rollback on one module discards a write made through another.
    #[tokio::test]
    async fn explicit_rollback_discards_cross_module_writes() {
        let database = fixture().await;
        let mut tx = database.write_transaction().await.unwrap();
        sidebar::bump_version(&mut tx).await.unwrap();
        edit::rename(&mut tx, 1, "changed").await.unwrap();
        tx.rollback().await.unwrap();
        assert_eq!(title(&database).await, "original");
        let mut tx = database.transaction().await.unwrap();
        assert_eq!(sidebar::revision(&mut tx).await.unwrap(), 0);
    }

    /// Commit persists both modules' writes together.
    #[tokio::test]
    async fn commit_persists_cross_module_writes() {
        let database = fixture().await;
        let mut tx = database.write_transaction().await.unwrap();
        sidebar::bump_version(&mut tx).await.unwrap();
        edit::rename(&mut tx, 1, "changed").await.unwrap();
        tx.commit().await.unwrap();
        assert_eq!(title(&database).await, "changed");
        let mut tx = database.transaction().await.unwrap();
        assert_eq!(sidebar::revision(&mut tx).await.unwrap(), 1);
    }
}
