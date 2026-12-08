//! Final connector transport predicates. Epochs are private physical evidence,
//! never public grants, labels or an authenticated sender identity.
use crate::storage::db::Transaction;
pub(crate) async fn epochs(
    tx: &mut Transaction<'_>,
    owner: &str,
    bot: &str,
) -> anyhow::Result<(i64, i64)> {
    current_epochs(tx, owner, bot).await?.ok_or_else(|| {
        anyhow::anyhow!("Connector current owner/Bot effect authority is unavailable.")
    })
}

pub(crate) async fn current_epochs(
    tx: &mut Transaction<'_>,
    owner: &str,
    bot: &str,
) -> anyhow::Result<Option<(i64, i64)>> {
    Ok( sqlx::query_as("select eu.epoch,eb.epoch from users u join connector_authority_epochs eu on eu.kind='owner' and eu.id=u.id join bots b on b.id=$2 and b.principal_id=u.id join connector_authority_epochs eb on eb.kind='bot' and eb.id=b.id where u.id=$1 and u.enabled=1 and u.role='admin'")
        .bind(owner).bind(bot).fetch_optional(&mut **tx.transaction_mut()).await?)
}

#[cfg(test)]
pub(crate) async fn seed_runtime_test_records(database: &crate::storage::db::Database) {
    crate::storage::db::migrations::canonical::migrate(database)
        .await
        .unwrap();
    crate::identity::IdentityService::new(database.clone())
        .create_initial_admin("owner", "owner", "unused fixture hash", 1)
        .await
        .unwrap();
    for sql in ["insert into bots(id,principal_id,name,icon,agent_id,created_at) values('bot_a','owner','fixture','bot','agent',1)",
        "insert into chats(id,title) values(1,'fixture')"] { sqlx::query(sql).execute(database.pool()).await.unwrap(); }
}
#[cfg(test)]
pub(crate) async fn fixture_role(database: &crate::storage::db::Database, role: &str) {
    sqlx::query("update users set role=$1 where id='owner'")
        .bind(role)
        .execute(database.pool())
        .await
        .unwrap();
}
