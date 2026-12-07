//! Chat-scoped, test-only failure of tool-message inserts. Terminal/event and
//! other-chat writes remain available, distinguishing evidence from DB outage.
use crate::storage::db::Database;

pub(crate) const MESSAGE: &str = "fixture tool receipt fault";

pub(crate) async fn install(database: &Database, chat_id: i64) -> anyhow::Result<()> {
    anyhow::ensure!(
        chat_id > 0,
        "Disposable fault requires its actual accepted chat."
    );
    // Keep DDL literal too: the typed chat crosses only a bound INSERT, never
    // an AssertSqlSafe bypass. Install predicate and trigger atomically.
    let mut tx = database.write_transaction().await?;
    sqlx::query("create table fixture_tool_receipt_fault(chat_id integer primary key)")
        .execute(&mut **tx.transaction_mut())
        .await?;
    sqlx::query("insert into fixture_tool_receipt_fault(chat_id) values($1)")
        .bind(chat_id)
        .execute(&mut **tx.transaction_mut())
        .await?;
    sqlx::query("create trigger fixture_reject_tool_receipt before insert on messages when new.role='tool' and exists(select 1 from fixture_tool_receipt_fault where chat_id=new.chat_id) begin select raise(abort,'fixture tool receipt fault'); end")
        .execute(&mut **tx.transaction_mut()).await?;
    tx.commit().await
}

pub(crate) async fn clear(database: &Database) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    sqlx::query("drop trigger fixture_reject_tool_receipt")
        .execute(&mut **tx.transaction_mut())
        .await?;
    sqlx::query("drop table fixture_tool_receipt_fault")
        .execute(&mut **tx.transaction_mut())
        .await?;
    tx.commit().await
}
