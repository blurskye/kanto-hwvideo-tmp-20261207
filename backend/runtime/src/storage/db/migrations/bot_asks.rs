use crate::storage::db::{migrations, Database};

pub(super) async fn migrate(database: &Database) -> anyhow::Result<()> {
    let applied = migrations::applied(database, 71015106).await?;
    let mut tx = database.write_transaction().await?;
    if !applied {
        sqlx::raw_sql("
        create table if not exists bot_asks (
            id text primary key,
            run_id text not null references agent_runs(id) on delete cascade,
            bot_id text not null,
            chat_id integer not null,
            call_id text,
            scope text not null,
            action text not null,
            command text,
            command_truncated integer check (command_truncated in (0,1)),
            created_at integer not null,
            answered_at integer,
            answer text check (answer in ('allowed','denied_by_you','stopped'))
        );
        create unique index if not exists bot_asks_step
            on bot_asks(run_id,scope,coalesce(case when scope not like 'secret:%' then call_id end,''));
        ").execute(&mut **tx.transaction_mut()).await?;
        migrations::record_in(&mut tx, 71015106, "bot_asks").await?;
    }
    super::bookkeeping::add_column(
        &mut tx,
        "bot_asks",
        "command_truncated",
        "alter table bot_asks add column command_truncated integer check (command_truncated in (0,1))",
    )
    .await?;
    tx.commit().await
}
