//! SQLite custody for named and connector secrets. Provider credentials live
//! directly in `provider_credentials` and use the same canonical database.
use crate::credentials::vault::{Vault, PREFIX};
use crate::storage::db::{Database, Transaction};
use rusqlite::OptionalExtension;
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueSource {
    Environment,
    Default,
}

#[derive(Clone, PartialEq, Eq)]
pub struct EffectiveValue {
    pub value: String,
    pub source: ValueSource,
}
impl std::fmt::Debug for EffectiveValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EffectiveValue")
            .field("value", &"[REDACTED]")
            .field("source", &self.source)
            .finish()
    }
}

#[derive(Clone)]
pub struct CredentialStore {
    path: PathBuf,
    vault: Arc<Vault>,
    connection: Arc<Mutex<rusqlite::Connection>>,
    lease: Arc<OnceLock<Arc<crate::storage::db::StoreLease>>>,
}
impl std::fmt::Debug for CredentialStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CredentialStore")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}
impl CredentialStore {
    pub fn open(path: impl Into<PathBuf>) -> anyhow::Result<Self> {
        Self::open_with_vault(path, None)
    }

    pub(crate) fn open_with_vault(
        path: impl Into<PathBuf>,
        vault: Option<Arc<Vault>>,
    ) -> anyhow::Result<Self> {
        let path = path.into();
        let parent = path
            .parent()
            .ok_or_else(|| anyhow::anyhow!("Database path has no parent."))?;
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(parent)?;
        let connection = rusqlite::Connection::open(&path)?;
        #[cfg(unix)]
        restrict_file(&path)?;
        connection.busy_timeout(std::time::Duration::from_secs(10))?;
        connection.pragma_update(None, "secure_delete", true)?;
        // Disposable fixtures also use this entrypoint before canonical migration.
        connection.execute_batch("create table if not exists credential_values(key text primary key, value text not null)")?;
        let vault = match vault {
            Some(vault) => vault,
            None => {
                let values_encrypted: bool = connection.query_row(
                    "select exists(select 1 from credential_values where substr(value,1,length(?1))=?1)",
                    [PREFIX],
                    |row| row.get(0),
                )?;
                let has_providers: bool = connection.query_row(
                    "select exists(select 1 from sqlite_schema where type='table' and name='provider_credentials')",
                    [],
                    |row| row.get(0),
                )?;
                let providers_encrypted = has_providers && connection.query_row(
                    "select exists(select 1 from provider_credentials where substr(protected_blob,1,length(?1))=?1)",
                    [PREFIX],
                    |row| row.get(0),
                )?;
                Arc::new(Vault::open(
                    &path,
                    parent,
                    values_encrypted || providers_encrypted,
                )?)
            }
        };
        Ok(Self {
            path,
            vault,
            connection: Arc::new(Mutex::new(connection)),
            lease: Arc::new(OnceLock::new()),
        })
    }
    pub fn open_in(root: impl AsRef<Path>) -> anyhow::Result<Self> {
        Self::open(root.as_ref().join("kanto.sqlite3"))
    }
    pub(crate) fn attach_store_lease(&self, lease: Arc<crate::storage::db::StoreLease>) {
        let _ = self.lease.set(lease);
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
    pub(crate) fn shares_lock_with(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.connection, &other.connection)
    }
    fn connection(&self) -> anyhow::Result<std::sync::MutexGuard<'_, rusqlite::Connection>> {
        self.connection
            .lock()
            .map_err(|_| anyhow::anyhow!("Credential store is unavailable."))
    }
    pub fn credential(&self, key: &str) -> anyhow::Result<Option<String>> {
        let stored: Option<String> = self
            .connection()?
            .query_row(
                "select value from credential_values where key=?1",
                [key],
                |row| row.get(0),
            )
            .optional()?;
        stored
            .map(|value| self.vault.unseal("value", key, &value))
            .transpose()
    }
    pub(crate) fn credential_keys(&self) -> anyhow::Result<Vec<String>> {
        let connection = self.connection()?;
        let mut statement = connection.prepare("select key from credential_values")?;
        let keys = statement
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(keys)
    }
    pub fn set_credential(&self, key: &str, value: &str) -> anyhow::Result<()> {
        let value = self.vault.seal("value", key, value)?;
        self.connection()?.execute("insert into credential_values(key,value) values(?1,?2) on conflict(key) do update set value=excluded.value", (key,value))?;
        Ok(())
    }
    pub fn delete_credential(&self, key: &str) -> anyhow::Result<()> {
        self.connection()?
            .execute("delete from credential_values where key=?1", [key])?;
        Ok(())
    }
    /// Installation-only options come from the environment, not a second settings map.
    pub fn effective_setting(
        &self,
        environment_key: &str,
        default: &str,
    ) -> anyhow::Result<EffectiveValue> {
        Ok(match environment_value(environment_key) {
            Some(value) => EffectiveValue {
                value,
                source: ValueSource::Environment,
            },
            None => EffectiveValue {
                value: default.into(),
                source: ValueSource::Default,
            },
        })
    }
}
fn environment_value(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}
pub(crate) async fn credential(database: &Database, key: &str) -> anyhow::Result<Option<String>> {
    let stored: Option<String> =
        sqlx::query_scalar("select value from credential_values where key=$1")
            .bind(key)
            .fetch_optional(database.pool())
            .await?;
    stored
        .map(|value| database.vault()?.unseal("value", key, &value))
        .transpose()
}

pub(crate) async fn insert_credentials(
    tx: &mut Transaction<'_>,
    values: &[(String, String)],
) -> anyhow::Result<()> {
    for (key, value) in values {
        let value = tx.database().vault()?.seal("value", key, value)?;
        sqlx::query("insert into credential_values(key,value) values($1,$2)")
            .bind(key)
            .bind(value)
            .execute(&mut **tx.transaction_mut())
            .await?;
    }
    Ok(())
}

pub(crate) async fn remove_credentials(
    tx: &mut Transaction<'_>,
    keys: &[String],
) -> anyhow::Result<()> {
    for key in keys {
        sqlx::query("delete from credential_values where key=$1")
            .bind(key)
            .execute(&mut **tx.transaction_mut())
            .await?;
    }
    Ok(())
}

pub(crate) async fn sweep_connector_credentials(
    tx: &mut Transaction<'_>,
    referenced: &[String],
) -> anyhow::Result<()> {
    sqlx::query(
        "delete from credential_values where key>=$1 and key<$2
         and key not in (select value from json_each($3))",
    )
    // The binary range selects exactly the connector. namespace.
    .bind("connector.")
    .bind("connector/")
    .bind(serde_json::to_string(referenced)?)
    .execute(&mut **tx.transaction_mut())
    .await?;
    Ok(())
}

#[cfg(unix)]
fn restrict_file(path: &Path) -> anyhow::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(())
}

/// All credential material, not filtered by any principal, grant, or scope.
pub(crate) async fn scrubbing_values(
    tx: &mut Transaction<'_>,
) -> anyhow::Result<Vec<(String, String)>> {
    #[cfg(any(test, feature = "test-support"))]
    let rows = scrubbing_rows_for_fixture(tx).await?;
    #[cfg(not(any(test, feature = "test-support")))]
    let rows: Vec<ScrubRow> = sqlx::query_as(SCRUB_ROWS)
        .fetch_all(&mut **tx.transaction_mut())
        .await?;
    let mut values = Vec::new();
    for (label, id, stored, domain) in rows {
        let stored = stored.ok_or_else(|| anyhow::anyhow!("A saved secret's value is missing."))?;
        if domain == "provider" && crate::credentials::vault::is_placeholder(&stored) {
            continue;
        }
        let value = tx.database().vault()?.unseal(&domain, &id, &stored)?;
        if domain == "provider" {
            values.extend(
                crate::credentials::scrub::provider_values(&value)
                    .into_iter()
                    .map(|value| (String::new(), value)),
            );
        } else {
            values.push((label, value));
        }
    }
    Ok(values)
}

type ScrubRow = (String, String, Option<String>, String);

const SCRUB_ROWS: &str =
    "select '' as label,v.key,v.value,'value' from credential_values v
             where not exists(select 1 from named_secrets s where s.value_key=v.key and not s.deleted)
         union all
         select coalesce(json_extract(s.definition,'$.name'),''),s.value_key,v.value,'value'
             from named_secrets s left join credential_values v on v.key=s.value_key
             where not s.deleted and s.value_key is not null
         union all
         select '',p.account_id,p.protected_blob,'provider' from provider_credentials p";

#[cfg(any(test, feature = "test-support"))]
async fn scrubbing_rows_for_fixture(tx: &mut Transaction<'_>) -> anyhow::Result<Vec<ScrubRow>> {
    let tables: Vec<String> = sqlx::query_scalar(
        "select name from sqlite_schema where type='table' and name in ('credential_values','named_secrets','provider_credentials')",
    ).fetch_all(&mut **tx.transaction_mut()).await?;
    if tables.len() == 3 {
        return Ok(sqlx::query_as(SCRUB_ROWS)
            .fetch_all(&mut **tx.transaction_mut())
            .await?);
    }
    let mut rows = Vec::new();
    if tables.iter().any(|t| t == "credential_values") {
        rows.extend(
            sqlx::query_as::<_, ScrubRow>("select '', key, value, 'value' from credential_values")
                .fetch_all(&mut **tx.transaction_mut())
                .await?,
        );
    }
    if tables.iter().any(|t| t == "provider_credentials") {
        rows.extend(
            sqlx::query_as::<_, ScrubRow>(
                "select '', account_id, protected_blob, 'provider' from provider_credentials",
            )
            .fetch_all(&mut **tx.transaction_mut())
            .await?,
        );
    }
    Ok(rows)
}
