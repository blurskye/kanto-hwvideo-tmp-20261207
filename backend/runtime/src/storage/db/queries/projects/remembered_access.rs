//! Remembered access per project. The key '' stands for chats with no project.
use super::PROJECT_WORKSPACE;
#[cfg(test)]
use crate::storage::db::Database;
use crate::storage::db::Transaction;
use kanto_contracts::{projects::RememberedAccess, runs::access::AccessScope};

/// Chat's choice and the choices for projects the person can still see.
pub(crate) async fn read(
    tx: &mut Transaction<'_>,
    principal: &str,
) -> anyhow::Result<RememberedAccess> {
    let mut sql = sqlx::QueryBuilder::new(format!(
        "select a.project_key,a.access_scope from remembered_access a where a.principal_id=$1
         and (a.project_key='' or exists(select 1 {PROJECT_WORKSPACE} and w.forgotten=0 and w.id=a.project_key))"
    ));
    let rows: Vec<(String, String)> = sql
        .build_query_as()
        .bind(principal)
        .fetch_all(&mut **tx.transaction_mut())
        .await?;
    let mut access = RememberedAccess::default();
    for (key, scope) in rows {
        let scope: AccessScope = serde_json::from_value(serde_json::Value::String(scope))?;
        if key.is_empty() {
            access.chat = Some(scope);
        } else {
            access.projects.insert(key, scope);
        }
    }
    Ok(access)
}

/// Saves one choice. Returns false, saving nothing, for a project the person cannot see.
pub(crate) async fn save(
    tx: &mut Transaction<'_>,
    principal: &str,
    key: &str,
    scope: AccessScope,
    now: i64,
) -> anyhow::Result<bool> {
    if !key.is_empty() {
        let mut sql = sqlx::QueryBuilder::new(format!(
            "select exists(select 1 {PROJECT_WORKSPACE} and w.forgotten=0 and w.id=$2)"
        ));
        let known: bool = sql
            .build_query_scalar()
            .bind(principal)
            .bind(key)
            .fetch_one(&mut **tx.transaction_mut())
            .await?;
        if !known {
            return Ok(false);
        }
    }
    sqlx::query(
        "insert into remembered_access(principal_id,project_key,access_scope,updated_at) values($1,$2,$3,$4)
         on conflict(principal_id,project_key) do update set access_scope=excluded.access_scope,updated_at=excluded.updated_at",
    )
    .bind(principal)
    .bind(key)
    .bind(scope.as_str())
    .bind(now)
    .execute(&mut **tx.transaction_mut())
    .await?;
    Ok(true)
}

/// A removed project's choice goes with it, in the removal's transaction.
pub(crate) async fn forget(
    tx: &mut Transaction<'_>,
    principal: &str,
    directory: &str,
) -> anyhow::Result<()> {
    sqlx::query("delete from remembered_access where principal_id=$1 and project_key=$2")
        .bind(principal)
        .bind(directory)
        .execute(&mut **tx.transaction_mut())
        .await?;
    Ok(())
}

/// Tests: how many project rows (not Chat's) are stored, whoever they belong to.
#[cfg(test)]
pub(crate) async fn stored_project_rows(database: &Database) -> i64 {
    sqlx::query_scalar("select count(*) from remembered_access where project_key<>''")
        .fetch_one(database.pool())
        .await
        .unwrap()
}
