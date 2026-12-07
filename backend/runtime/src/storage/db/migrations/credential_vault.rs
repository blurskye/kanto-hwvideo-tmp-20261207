//! Encrypt legacy credential rows before installed resources can serve requests.
use crate::credentials::vault::{is_placeholder, PREFIX};
use crate::storage::db::Database;

const UPGRADE: &str = "credential_vault_aes256gcm";
const CLEANUP: &str = "credential_vault_vacuum";

pub(super) async fn migrate(db: &Database) -> anyhow::Result<()> {
    let mut tx = db.write_transaction().await?;
    let has_ciphertext: bool = sqlx::query_scalar(
        "select exists(select 1 from credential_values where substr(value,1,length($1))=$1)
             or exists(select 1 from provider_credentials where substr(protected_blob,1,length($1))=$1)",
    )
    .bind(PREFIX)
    .fetch_one(&mut **tx.transaction_mut())
    .await?;
    db.initialize_vault(has_ciphertext).await?;
    let vault = db.vault()?;
    for (domain, sql) in [
        ("value", "select key,value from credential_values where substr(value,1,length($1))=$1 limit 1"),
        ("provider", "select account_id,protected_blob from provider_credentials where substr(protected_blob,1,length($1))=$1 limit 1"),
    ] {
        let row: Option<(String, String)> = sqlx::query_as(sql)
            .bind(PREFIX).fetch_optional(&mut **tx.transaction_mut()).await?;
        if let Some((id, value)) = row {
            vault.unseal(domain, &id, &value)
                .map_err(|_| anyhow::anyhow!("The credential vault key is unavailable."))?;
        }
    }
    let applied: bool = sqlx::query_scalar(
        "select exists(select 1 from settings_semantic_migrations where name=$1)",
    )
    .bind(UPGRADE)
    .fetch_one(&mut **tx.transaction_mut())
    .await?;
    if !applied {
        let values: Vec<(String, String)> =
            sqlx::query_as("select key,value from credential_values")
                .fetch_all(&mut **tx.transaction_mut())
                .await?;
        for (id, value) in values {
            if value.starts_with(PREFIX) {
                continue;
            }
            let encrypted = vault.seal("value", &id, &value)?;
            sqlx::query("update credential_values set value=$2 where key=$1")
                .bind(id)
                .bind(encrypted)
                .execute(&mut **tx.transaction_mut())
                .await?;
        }
        let values: Vec<(String, String)> =
            sqlx::query_as("select account_id,protected_blob from provider_credentials")
                .fetch_all(&mut **tx.transaction_mut())
                .await?;
        for (id, value) in values {
            if !is_placeholder(&value) && !value.starts_with(PREFIX) {
                let encrypted = vault.seal("provider", &id, &value)?;
                sqlx::query(
                    "update provider_credentials set protected_blob=$2 where account_id=$1",
                )
                .bind(id)
                .bind(encrypted)
                .execute(&mut **tx.transaction_mut())
                .await?;
            }
        }
        sqlx::query(
            "insert into settings_semantic_migrations(name,applied_at) values($1,unixepoch())",
        )
        .bind(UPGRADE)
        .execute(&mut **tx.transaction_mut())
        .await?;
    }
    let cleaned: bool = sqlx::query_scalar(
        "select exists(select 1 from settings_semantic_migrations where name=$1)",
    )
    .bind(CLEANUP)
    .fetch_one(&mut **tx.transaction_mut())
    .await?;
    tx.commit().await?;
    if !cleaned {
        // If interrupted after encrypting, the next startup must still vacuum and
        // truncate the WAL before recording that cleanup succeeded.
        let mut conn = db.pool().acquire().await?;
        sqlx::query("vacuum").execute(&mut *conn).await?;
        let (busy, _, _): (i64, i64, i64) = sqlx::query_as("pragma wal_checkpoint(truncate)")
            .fetch_one(&mut *conn)
            .await?;
        anyhow::ensure!(busy == 0, "Couldn't clean the credential vault.");
        sqlx::query(
            "insert into settings_semantic_migrations(name,applied_at) values($1,unixepoch())",
        )
        .bind(CLEANUP)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}
