//! Database connections. The only place that opens a SQLx pool or knows which
//! driver backs a [`Database`].
//!
//! `Database` is opaque to domain code: it exposes begin/commit boundaries and
//! a tiny metadata surface, not raw pools or driver handles. Concrete SQL,
//! driver dispatch and row decoding live in the query modules beside this file.

use sqlx::{
    sqlite::{SqliteConnectOptions, SqlitePoolOptions},
    SqlitePool,
};
use std::str::FromStr;
use std::sync::{Arc, OnceLock};

use super::lease::{reject_external_storage_url, StoreLease};

/// The runtime's database handle. The backing SQLite pool is private so
/// production code outside [`crate::storage::db`] cannot acquire it.
#[derive(Clone)]
pub struct Database {
    pool: SqlitePool,
    /// Queue SQLite writers before they take pooled connections, leaving room
    /// for the active writer's read-only authorization queries.
    pub(in crate::storage::db) writer: Arc<tokio::sync::Mutex<()>>,
    /// Execution generation; clones retain it, reopening never resumes Git effects.
    pub(in crate::storage::db) git_owner_token: String,
    /// The physical owner lease for this database, attached by installed
    /// composition. The slot is shared by every clone made before or after
    /// attachment, so a domain or HTTP owner holding only
    /// `store.database.clone()` still retains the real resource's lease until
    /// its last clone drops.
    lease: Arc<OnceLock<Arc<StoreLease>>>,
    /// Told after a change commits; shared by every clone.
    signals: Arc<super::signals::Signals>,
    vault: Arc<OnceLock<Arc<crate::credentials::vault::Vault>>>,
    vault_path: Option<std::path::PathBuf>,
    vault_data_dir: Arc<OnceLock<std::path::PathBuf>>,
    pub(crate) pinned_secrets: crate::credentials::scrub::PinnedSecrets,
}

impl Database {
    /// Clones share the exact lease slot and execution generation. Reopening or
    /// wrapping another pool is not this runtime instance, even at the same URL.
    pub(crate) fn same_instance(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.lease, &other.lease) && self.git_owner_token == other.git_owner_token
    }

    pub(crate) async fn connect(url: &str) -> anyhow::Result<Self> {
        Self::connect_with_store_lease(url, None).await
    }

    /// Connects under the physical lease already taken for the real SQLite
    /// file. The file lease is what keeps a second runtime out; the connection
    /// itself never trusts a second URL spelling of the same file. After the
    /// driver opens the database, the file it actually selected is compared
    /// with the lease, so a mismatch fails before any migration or copy can
    /// write through this handle.
    pub(crate) async fn connect_with_store_lease(
        url: &str,
        lease: Option<&StoreLease>,
    ) -> anyhow::Result<Self> {
        let url = url.trim();
        reject_external_storage_url(url)?;
        // Canonical admission refuses a filename the driver would reinterpret as
        // a nested `file:` URI before the pool can create the wrong physical
        // file; the post-open lease comparison alone cannot undo that creation.
        let file = super::lease::canonical_sqlite_file_from_url(url)?;
        let options = SqliteConnectOptions::from_str(url)?
            .create_if_missing(true)
            .foreign_keys(true)
            .busy_timeout(std::time::Duration::from_secs(30))
            .pragma("secure_delete", "ON");
        // Every connection to an in-memory database must see the same schema.
        let options = if file.is_none() {
            options.shared_cache(true)
        } else {
            options
        };
        let pool = SqlitePoolOptions::new()
            .max_connections(5)
            .after_connect(|connection, _| {
                Box::pin(async move {
                    let mut handle = connection.lock_handle().await?;
                    // SQLx holds exclusive access while we register the function. This
                    // non-owning rusqlite wrapper never closes SQLx's connection.
                    let sqlite = unsafe {
                        rusqlite::Connection::from_handle(handle.as_raw_handle().as_ptr().cast())
                    }
                    .map_err(|error| sqlx::Error::Protocol(error.to_string()))?;
                    sqlite
                        .create_scalar_function(
                            "unicode_lower",
                            1,
                            rusqlite::functions::FunctionFlags::SQLITE_UTF8
                                | rusqlite::functions::FunctionFlags::SQLITE_DETERMINISTIC,
                            |context| Ok(context.get::<String>(0)?.to_lowercase()),
                        )
                        .map_err(|error| sqlx::Error::Protocol(error.to_string()))?;
                    Ok(())
                })
            })
            .connect_with(options)
            .await?;
        let database = Self {
            pool,
            writer: Arc::new(tokio::sync::Mutex::new(())),
            git_owner_token: uuid::Uuid::new_v4().to_string(),
            lease: Arc::new(OnceLock::new()),
            signals: Arc::default(),
            vault: Arc::default(),
            vault_path: file.clone(),
            vault_data_dir: Arc::default(),
            pinned_secrets: Default::default(),
        };
        if let Some(lease) = lease {
            match super::queries::credentials::sqlite_database_file(&database).await? {
                Some(connected) => anyhow::ensure!(
                    lease.covers_sqlite_file(&connected),
                    "The connected SQLite database is not the leased physical resource; refusing to use it."
                ),
                None => anyhow::bail!(
                    "The database URL connected to an in-memory SQLite database instead of the leased physical resource; refusing to use it."
                ),
            }
        }
        // Restrict the driver-selected file, never a literal URL spelling that
        // can differ by percent escapes or query parameters from the real path.
        #[cfg(unix)]
        if let Some(path) = file {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        }
        if database.vault_path.is_none() {
            database
                .vault
                .get_or_init(|| Arc::new(crate::credentials::vault::Vault::temporary()));
        }
        #[cfg(test)]
        database.initialize_vault(false).await?;
        Ok(database)
    }

    pub(crate) fn set_vault_data_dir(&self, path: &std::path::Path) {
        let _ = self.vault_data_dir.set(path.to_owned());
    }

    pub(crate) async fn initialize_vault(&self, has_ciphertext: bool) -> anyhow::Result<()> {
        if self.vault.get().is_none() {
            let file = self
                .vault_path
                .clone()
                .ok_or_else(|| anyhow::anyhow!("The credential vault key is unavailable."))?;
            let data = self
                .vault_data_dir
                .get()
                .map(std::path::PathBuf::as_path)
                .or_else(|| file.parent())
                .ok_or_else(|| anyhow::anyhow!("The credential vault key is unavailable."))?
                .to_owned();
            let vault = tokio::task::spawn_blocking(move || {
                crate::credentials::vault::Vault::open(&file, &data, has_ciphertext)
            })
            .await?
            .map_err(|_| anyhow::anyhow!("The credential vault key is unavailable."))?;
            let _ = self.vault.set(Arc::new(vault));
        }
        Ok(())
    }

    pub(crate) fn vault(&self) -> anyhow::Result<&Arc<crate::credentials::vault::Vault>> {
        self.vault
            .get()
            .ok_or_else(|| anyhow::anyhow!("The credential vault key is unavailable."))
    }

    /// Where committed changes are announced and where devices listen for them.
    pub fn signals(&self) -> &super::signals::Signals {
        &self.signals
    }

    /// Attaches the physical lease composed for this database. The shared slot
    /// makes the lease visible to every clone, including the domain services
    /// built from earlier clones of this handle.
    pub(crate) fn attach_store_lease(&self, lease: Arc<StoreLease>) {
        let _ = self.lease.set(lease);
    }

    /// Test-only identity check that this handle (or a clone) retains the
    /// physical ownership lease attached by installed composition.
    #[cfg(test)]
    pub(crate) fn holds_store_lease(&self) -> bool {
        self.lease.get().is_some()
    }

    /// The connection pool for query modules. Database-corner private: domain
    /// code never matches on a driver handle.
    pub(in crate::storage::db) fn pool(&self) -> &SqlitePool {
        &self.pool
    }
}

#[cfg(test)]
mod instance_tests {
    use super::*;
    #[tokio::test]
    async fn clones_share_identity_but_same_url_or_pool_wrapper_does_not() {
        let original = Database::connect("sqlite::memory:").await.unwrap();
        assert!(original.same_instance(&original.clone()));
        let reopened = Database::connect("sqlite::memory:").await.unwrap();
        assert!(!original.same_instance(&reopened));
        let wrapper = Database::from_sqlite_pool(original.pool().clone());
        assert!(!original.same_instance(&wrapper));
    }
}

/// Raw fixture handles. Tests and explicit test-support wiring only; production
/// users of the runtime receive an opaque [`Database`].
#[cfg(any(test, feature = "test-support"))]
impl Database {
    pub fn sqlite_pool(&self) -> Option<&SqlitePool> {
        Some(&self.pool)
    }

    pub fn from_sqlite_pool(pool: SqlitePool) -> Self {
        Self {
            pool,
            writer: Arc::new(tokio::sync::Mutex::new(())),
            git_owner_token: uuid::Uuid::new_v4().to_string(),
            lease: Arc::new(OnceLock::new()),
            signals: Arc::default(),
            vault: Arc::new(OnceLock::from(Arc::new(
                crate::credentials::vault::Vault::temporary(),
            ))),
            vault_path: None,
            vault_data_dir: Arc::default(),
            pinned_secrets: Default::default(),
        }
    }
}
