//! Disposable Settings test mutations. Driver access stays in the database corner.
//! This module is compiled only for tests; it is not an application operation.
use crate::storage::db::Database;

pub(crate) async fn disable_principal(database: &Database, principal: &str) {
    let changed = sqlx::query("update users set enabled=false where id=$1")
        .bind(principal)
        .execute(database.pool())
        .await
        .unwrap()
        .rows_affected();
    assert_eq!(changed, 1);
}

pub(crate) async fn transfer_project(database: &Database, project: &str, principal: &str) {
    let changed = sqlx::query("update workspaces set principal_id=$1 where id=$2")
        .bind(principal)
        .bind(project)
        .execute(database.pool())
        .await
        .unwrap()
        .rows_affected();
    assert_eq!(changed, 1);
}

pub(crate) async fn set_account_provider(database: &Database, account: &str, provider: &str) {
    let changed = sqlx::query("update provider_accounts set provider_id=$1 where id=$2")
        .bind(provider)
        .bind(account)
        .execute(database.pool())
        .await
        .unwrap()
        .rows_affected();
    assert_eq!(changed, 1);
}

pub(crate) async fn set_observation(database: &Database, account: &str, payload: &str) {
    let changed =
        sqlx::query("update provider_account_scopes set observation=$1 where account_id=$2")
            .bind(payload)
            .bind(account)
            .execute(database.pool())
            .await
            .unwrap()
            .rows_affected();
    assert_eq!(changed, 1);
}

pub(crate) async fn observation(database: &Database, account: &str) -> String {
    sqlx::query_scalar("select observation from provider_account_scopes where account_id=$1")
        .bind(account)
        .fetch_one(database.pool())
        .await
        .unwrap()
}
