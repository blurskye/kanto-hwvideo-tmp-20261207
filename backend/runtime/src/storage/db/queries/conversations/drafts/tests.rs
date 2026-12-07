//! Actual disposable SQLite fixtures shared with draft-domain tests. No SQL or
//! driver handle escapes into production domain/API code.
use super::*;
use crate::{
    identity::{caller::AuthenticatedCaller, IdentityService, Principal},
    resources::RuntimeResources,
    storage::{
        db::{migrations, Database},
        installed::DurableStore,
    },
};
use std::path::PathBuf;

#[tokio::test]
async fn admission_consumption_commits_with_acceptance_and_never_erases_newer_text() {
    use kanto_contracts::conversations::drafts::SaveComposerDraft;
    let f = Fixture::new().await;
    let submitted = crate::conversations::drafts::save(
        &f.caller,
        SaveComposerDraft {
            chat_id: 0,
            expected_revision: 0,
            text: "sent exactly\r\n▎".into(),
        },
    )
    .await
    .unwrap();
    let mut tx = f.db.write_transaction().await.unwrap();
    assert!(consume_submitted(&mut tx, "owner", &submitted)
        .await
        .unwrap());
    tx.rollback().await.unwrap();
    assert_eq!(
        crate::conversations::drafts::load(&f.db, &f.owner, 0, &f.guard())
            .await
            .unwrap(),
        submitted
    );
    let mut tx = f.db.write_transaction().await.unwrap();
    assert!(consume_submitted(&mut tx, "owner", &submitted)
        .await
        .unwrap());
    tx.commit().await.unwrap();
    let cleared = crate::conversations::drafts::load(&f.db, &f.owner, 0, &f.guard())
        .await
        .unwrap();
    assert!(cleared.text.is_empty());
    assert_eq!(cleared.revision, submitted.revision + 1);
    let next = crate::conversations::drafts::save(
        &f.caller,
        SaveComposerDraft {
            chat_id: 0,
            expected_revision: cleared.revision,
            text: "another connected session's newer input".into(),
        },
    )
    .await
    .unwrap();
    let mut tx = f.db.write_transaction().await.unwrap();
    assert!(!consume_submitted(&mut tx, "owner", &submitted)
        .await
        .unwrap());
    tx.commit().await.unwrap();
    assert_eq!(
        crate::conversations::drafts::load(&f.db, &f.owner, 0, &f.guard())
            .await
            .unwrap(),
        next
    );
}

pub(crate) struct Fixture {
    pub db: Database,
    pub identity: IdentityService,
    pub owner: Principal,
    pub caller: AuthenticatedCaller,
    pub token: String,
    root: PathBuf,
}
impl Fixture {
    pub async fn new() -> Self {
        let root =
            std::env::temp_dir().join(format!("kanto-composer-drafts-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let db = Database::connect(&format!(
            "sqlite://{}",
            root.join("fixture.sqlite3").display()
        ))
        .await
        .unwrap();
        migrations::canonical::migrate(&db).await.unwrap();
        sqlx::query("insert into users(id,username,role,created_at,updated_at) values('owner','owner','admin',0,0),('other','other','admin',0,0),('viewer','viewer','viewer',0,0)")
            .execute(db.pool()).await.unwrap();
        sqlx::query("insert into chats(id,title) values(1,'ordinary'),(2,'foreign project'),(3,'foreign bot'),(4,'foreign task')").execute(db.pool()).await.unwrap();
        sqlx::query("insert into projects(id,title) values(1,'foreign')")
            .execute(db.pool())
            .await
            .unwrap();
        sqlx::query("insert into project_owners(project_id,principal_id) values(1,'other')")
            .execute(db.pool())
            .await
            .unwrap();
        sqlx::query("update chats set project_id=1 where id=2")
            .execute(db.pool())
            .await
            .unwrap();
        sqlx::query("insert into bots(id,principal_id,name,icon,agent_id,created_at) values('foreign','other','Foreign','bot','coding',0)").execute(db.pool()).await.unwrap();
        sqlx::query("insert into chat_bots(chat_id,bot_id,position) values(3,'foreign',0)")
            .execute(db.pool())
            .await
            .unwrap();
        let identity = IdentityService::new(db.clone());
        let token = identity.issue_session("owner", now()).await.unwrap().token;
        let caller =
            AuthenticatedCaller::from_session(Self::resources_for(&db, &root), token.clone())
                .await
                .unwrap();
        let owner = caller.principal().clone();
        Self {
            db,
            identity,
            owner,
            caller,
            token,
            root,
        }
    }
    fn resources_for(db: &Database, root: &std::path::Path) -> RuntimeResources {
        let store = DurableStore::from_test_database(db.clone(), root.to_owned());
        RuntimeResources::from_store(store, root).unwrap()
    }

    pub fn resources(&self) -> RuntimeResources {
        self.caller.resources().clone()
    }

    pub fn guard(
        &self,
    ) -> impl Fn() -> std::pin::Pin<Box<dyn std::future::Future<Output = anyhow::Result<()>> + Send>>
           + Clone {
        let identity = self.identity.clone();
        let token = self.token.clone();
        let expected = self.owner.clone();
        move || {
            let identity = identity.clone();
            let token = token.clone();
            let expected = expected.clone();
            Box::pin(async move {
                anyhow::ensure!(
                    identity.authenticate(&token, now()).await?.as_ref() == Some(&expected),
                    "Fixture session revoked."
                );
                Ok(())
            })
        }
    }
    pub async fn reopen(&mut self) {
        self.db.pool().close().await;
        self.db = Database::connect(&format!(
            "sqlite://{}",
            self.root.join("fixture.sqlite3").display()
        ))
        .await
        .unwrap();
        migrations::canonical::migrate(&self.db).await.unwrap();
        self.identity = IdentityService::new(self.db.clone());
        self.caller = AuthenticatedCaller::from_session(
            Self::resources_for(&self.db, &self.root),
            self.token.clone(),
        )
        .await
        .unwrap();
    }
    pub async fn delete_chat(&self, chat: i64) {
        sqlx::query("delete from chats where id=$1")
            .bind(chat)
            .execute(self.db.pool())
            .await
            .unwrap();
    }
    pub async fn change_chat_to_foreign_project(&self, chat: i64) {
        sqlx::query("update chats set project_id=1 where id=$1")
            .bind(chat)
            .execute(self.db.pool())
            .await
            .unwrap();
    }
    pub async fn disable_owner(&self) {
        sqlx::query("update users set enabled=false where id='owner'")
            .execute(self.db.pool())
            .await
            .unwrap();
    }
    pub async fn foreign_task(&self) {
        sqlx::query("insert into tasks(id,title) values(99,'foreign')")
            .execute(self.db.pool())
            .await
            .unwrap();
        sqlx::query("insert into agent_runs(id,chat_id,request_json,status) values('foreign',4,'{}','queued')").execute(self.db.pool()).await.unwrap();
        sqlx::query("insert into task_executions(task_id,chat_id,principal_id,operation_id,intent_hash,objective,criteria_json,run_id,limits_json,model_limit,tool_limit,worker_limit,deadline) values(99,4,'other','foreign','hash','foreign','[]','foreign','{}',1,1,1,9999999999)").execute(self.db.pool()).await.unwrap();
    }
    pub async fn branches(&self, principal: &str, chat: i64) -> Vec<String> {
        sqlx::query_scalar("select text from composer_draft_conflicts where principal_id=$1 and chat_id=$2 order by id")
            .bind(principal).bind(chat).fetch_all(self.db.pool()).await.unwrap()
    }
    pub async fn counts(&self, principal: &str) -> (i64, i64) {
        let drafts =
            sqlx::query_scalar("select count(*) from composer_drafts where principal_id=$1")
                .bind(principal)
                .fetch_one(self.db.pool())
                .await
                .unwrap();
        let conflicts = sqlx::query_scalar(
            "select count(*) from composer_draft_conflicts where principal_id=$1",
        )
        .bind(principal)
        .fetch_one(self.db.pool())
        .await
        .unwrap();
        (drafts, conflicts)
    }
    pub async fn caller_waiting_for_sqlite(
        &self,
        bound: std::time::Duration,
    ) -> (AuthenticatedCaller, tokio::sync::oneshot::Receiver<()>) {
        let url = format!("sqlite://{}", self.root.join("fixture.sqlite3").display());
        let (db, waiting) = crate::storage::db::test_support::writer_waiter(
            &url,
            sqlx::sqlite::SqliteJournalMode::Delete,
            bound,
        )
        .await;
        let caller = AuthenticatedCaller::from_session(
            Self::resources_for(&db, &self.root),
            self.token.clone(),
        )
        .await
        .unwrap();
        (caller, waiting)
    }

    pub async fn revoke_in_transaction(&self, tx: &mut Transaction<'_>) {
        sqlx::query("delete from auth_sessions where token_hash=$1")
            .bind(crate::identity::token_hash(&self.token))
            .execute(&mut **tx.transaction_mut())
            .await
            .unwrap();
    }
    pub async fn owned_chats(&self, through: i64) {
        sqlx::query("with recursive ids(n) as (select 10 union all select n+1 from ids where n<$1) insert into chats(id,title) select n,'owned' from ids")
            .bind(through).execute(self.db.pool()).await.unwrap();
    }
    pub async fn fill_draft_slots(&self, count: i64) {
        self.owned_chats(10 + count).await;
        sqlx::query("with recursive ids(n) as (select 10 union all select n+1 from ids where n<$1) insert into composer_drafts(principal_id,chat_id,saved_chat_id,revision,text) select 'owner',n,n,1,'active' from ids")
            .bind(9 + count).execute(self.db.pool()).await.unwrap();
    }
    pub async fn set_revision(&self, revision: i64) {
        sqlx::query(
            "update composer_drafts set revision=$1 where principal_id='owner' and chat_id=0",
        )
        .bind(revision)
        .execute(self.db.pool())
        .await
        .unwrap();
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}
fn now() -> i64 {
    crate::storage::unix_timestamp()
        .unwrap()
        .try_into()
        .unwrap()
}

#[tokio::test]
async fn schema_checks_utf8_bytes_scope_foreign_keys_and_empty_branches() {
    let f = Fixture::new().await;
    for (chat, saved, text) in [
        (0, Some(1), "bad".to_string()),
        (1, None, "bad".to_string()),
        (1, Some(2), "bad".to_string()),
        (999, Some(999), "bad".to_string()),
        (0, None, "雪".repeat(100000)),
    ] {
        assert!(sqlx::query("insert into composer_drafts(principal_id,chat_id,saved_chat_id,revision,text) values('owner',$1,$2,1,$3)")
            .bind(chat).bind(saved).bind(text).execute(f.db.pool()).await.is_err());
    }
    assert!(sqlx::query("insert into composer_draft_conflicts(principal_id,chat_id,expected_revision,observed_revision,text,created_at) values('owner',0,0,0,'',0)")
        .execute(f.db.pool()).await.is_err());
    assert_eq!(f.counts("owner").await, (0, 0));
}

#[tokio::test]
async fn dropping_a_multi_statement_draft_transaction_rolls_back_every_byte() {
    let f = Fixture::new().await;
    let mut tx = f.db.write_transaction().await.unwrap();
    let mut snapshots = Vec::new();
    for (chat, text) in [(0, "new chat draft"), (1, "saved chat draft")] {
        let empty = authorized_snapshot(&mut tx, "owner", chat)
            .await
            .unwrap()
            .unwrap();
        replace(&mut tx, "owner", &empty, text).await.unwrap();
        snapshots.push(
            authorized_snapshot(&mut tx, "owner", chat)
                .await
                .unwrap()
                .unwrap(),
        );
    }
    tx.commit().await.unwrap();

    let mut tx = f.db.write_transaction().await.unwrap();
    for snapshot in &snapshots {
        replace(&mut tx, "owner", snapshot, "provisional")
            .await
            .unwrap();
    }
    drop(tx);

    let mut tx = f.db.transaction().await.unwrap();
    for snapshot in snapshots {
        let restored = authorized_snapshot(&mut tx, "owner", snapshot.chat_id)
            .await
            .unwrap();
        assert!(
            restored.as_ref() == Some(&snapshot),
            "Both draft slots must roll back to the original revision and text"
        );
    }
}
