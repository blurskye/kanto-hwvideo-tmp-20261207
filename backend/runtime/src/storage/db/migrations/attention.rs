//! Which attention events a person has seen, kept per principal so a dismissal on
//! one device reaches every device. Rows name events; they carry no run content.
use crate::storage::db::{Database, Transaction};

pub(super) const VERSION: i64 = 71115101;
const NAME: &str = "attention_seen";
pub(super) const RESET_MARKS_VERSION: i64 = 71115109;
const RESET_MARKS_NAME: &str = "attention_reset_marks_by_account";

pub async fn migrate(database: &Database) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    let recorded: Option<String> =
        sqlx::query_scalar("select name from canonical_schema_migrations where version=$1")
            .bind(VERSION)
            .fetch_optional(&mut **tx.transaction_mut())
            .await?;
    anyhow::ensure!(
        recorded.as_deref().is_none_or(|name| name == NAME),
        "Attention migration version belongs to another owner."
    );
    sqlx::query("create table if not exists attention_seen(principal_id text not null,event_id text not null,seen_at integer not null,primary key(principal_id,event_id))")
        .execute(&mut **tx.transaction_mut())
        .await?;
    if recorded.is_none() {
        super::bookkeeping::record_in(&mut tx, VERSION, NAME).await?;
    }
    let recorded: Option<String> =
        sqlx::query_scalar("select name from canonical_schema_migrations where version=$1")
            .bind(RESET_MARKS_VERSION)
            .fetch_optional(&mut **tx.transaction_mut())
            .await?;
    anyhow::ensure!(
        recorded
            .as_deref()
            .is_none_or(|name| name == RESET_MARKS_NAME),
        "Attention reset mark migration version belongs to another owner."
    );
    if recorded.is_none() {
        upgrade_reset_marks(&mut tx).await?;
        super::bookkeeping::record_in(&mut tx, RESET_MARKS_VERSION, RESET_MARKS_NAME).await?;
    }
    tx.commit().await
}

async fn upgrade_reset_marks(tx: &mut Transaction<'_>) -> anyhow::Result<()> {
    // An old key did not identify an account. Retain it only if the stored quota
    // facts identify one eligible occurrence at the time of dismissal.
    let marks: Vec<(String, String, i64, String, i64)> = sqlx::query_as(
        "with matches as (
            select s.principal_id,s.event_id,s.seen_at,q.account_id,
                json_extract(case when b.type='object' then b.value else '{}' end,'$.expires_at') as expiry
            from attention_seen s
            join provider_quota_samples q on q.principal_id=s.principal_id
                and q.observed_at<=s.seen_at and q.fresh_until>s.seen_at
            join provider_account_scopes scope on scope.account_id=q.account_id
                and scope.principal_id=q.principal_id and scope.revision=q.revision and scope.valid=true
            join provider_accounts a on a.id=q.account_id and a.provider_id=q.provider_id and a.enabled=true
            join json_each(case when json_valid(q.payload) then q.payload else '{}' end,'$.benefits') b
            where s.event_id glob 'reset:*' and
                json_type(case when b.type='object' then b.value else '{}' end,'$.available')='true' and
                json_extract(case when b.type='object' then b.value else '{}' end,'$.id')=substr(s.event_id,7)
        )
        select principal_id,event_id,seen_at,account_id,expiry
        from matches
        where typeof(expiry)='integer' and expiry>seen_at and expiry<=seen_at+$1
        group by principal_id,event_id
        having count(*)=1",
    )
    .bind(crate::attention::RESET_WARNING)
    .fetch_all(&mut **tx.transaction_mut())
    .await?;
    sqlx::query("delete from attention_seen where event_id glob 'reset:*'")
        .execute(&mut **tx.transaction_mut())
        .await?;
    for (principal, old, seen_at, account, expiry) in marks {
        let id = crate::attention::reset_event_id(&account, &old["reset:".len()..], expiry);
        sqlx::query("insert into attention_seen(principal_id,event_id,seen_at) values($1,$2,$3)")
            .bind(principal)
            .bind(id)
            .bind(seen_at)
            .execute(&mut **tx.transaction_mut())
            .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn migration_is_idempotent_and_refuses_a_foreign_owner() {
        let database = Database::connect("sqlite::memory:").await.unwrap();
        crate::storage::db::migrations::canonical::migrate(&database)
            .await
            .unwrap();
        migrate(&database).await.unwrap();
        sqlx::query("delete from canonical_schema_migrations where version=$1")
            .bind(VERSION)
            .execute(database.pool())
            .await
            .unwrap();
        sqlx::query("insert into canonical_schema_migrations values($1,'foreign',0)")
            .bind(VERSION)
            .execute(database.pool())
            .await
            .unwrap();
        assert!(migrate(&database).await.is_err());
    }
}
