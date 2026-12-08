//! Skill on/off switches. A skill with no row is on.
use crate::storage::db::{Database, Transaction};
use std::collections::HashSet;

pub(crate) async fn migrate_preferences(database: &Database) -> anyhow::Result<()> {
    use crate::storage::db::migrations::bookkeeping;

    if bookkeeping::applied(database, 12).await? {
        return Ok(());
    }
    let mut tx = database.write_transaction().await?;
    sqlx::query(
        "create table skill_preferences (skill_id text primary key,enabled integer not null,updated_at text not null default current_timestamp)",
    )
    .execute(&mut **tx.transaction_mut())
    .await?;
    bookkeeping::record_in(&mut tx, 12, "skill_preferences").await?;
    tx.commit().await
}

pub async fn disabled_skills(database: &Database) -> anyhow::Result<HashSet<String>> {
    let pool = database.pool();
    let names: Vec<String> =
        sqlx::query_scalar("select skill_id from skill_preferences where enabled=0")
            .fetch_all(pool)
            .await?;
    Ok(names.into_iter().collect())
}

pub(crate) async fn disabled_on_page(
    database: &Database,
    entries: &[kanto_contracts::skills::SkillListingEntry],
) -> anyhow::Result<HashSet<String>> {
    if entries.is_empty() {
        return Ok(HashSet::new());
    }
    let mut query = sqlx::QueryBuilder::new(
        "select skill_id from skill_preferences where enabled=0 and skill_id in (",
    );
    let mut names = query.separated(",");
    for entry in entries {
        names.push_bind(&entry.target.name);
    }
    names.push_unseparated(")");
    let pool = database.pool();
    let disabled: Vec<String> = query.build_query_scalar().fetch_all(pool).await?;
    Ok(disabled.into_iter().collect())
}

pub(crate) async fn set_skill_enabled(
    tx: &mut Transaction<'_>,
    name: &str,
    enabled: bool,
) -> anyhow::Result<()> {
    sqlx::query("insert into skill_preferences(skill_id,enabled) values($1,$2) on conflict(skill_id) do update set enabled=excluded.enabled,updated_at=current_timestamp")
        .bind(name)
        .bind(enabled)
        .execute(&mut **tx.transaction_mut())
        .await?;
    Ok(())
}
