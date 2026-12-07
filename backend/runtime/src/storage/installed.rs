//! Installed-runtime storage composition. This is the one owner that opens the
//! canonical database for an explicit installation root, applies migrations and
//! holds the per-runtime credential, machine and upload state. Ingress
//! receives this store as a request-scoped handle; API never opens storage.

use crate::conversations::StoredMessage;
use crate::storage::db::Database;

#[cfg(test)]
use crate::machines::{IrohDevice, IrohInvitation};
#[cfg(test)]
use kanto_contracts::configuration::AppPreferences;
use kanto_contracts::conversations::sessions::{ChatRuntimeSelection, StoredChatSummary};
use std::path::{Path, PathBuf};

pub fn ensure_application_database_supported(url: &str) -> anyhow::Result<()> {
    // External or unknown schemes fail with the actionable unsupported error
    // before any file is created; only a real local SQLite file is admitted.
    crate::storage::db::reject_external_storage_url(url)?;
    // The driver owns the in-memory fact: reject every spelling it resolves to
    // an in-memory database (`sqlite::memory:`, `sqlite://:memory:`, any
    // query-parameter mode, including percent-encoded values) and any
    // unparseable SQLite URL. A filename the driver would reinterpret as a
    // nested `file:` URI is refused by the canonical resolver before the
    // lease, the connect or any configuration effect, so the recorded path and
    // the driver's physical target can never disagree. Disposable fixtures
    // compose through `connect_at` or `from_store` instead of the canonical
    // installation path.
    if crate::storage::db::canonical_sqlite_file_from_url(url)?.is_none() {
        anyhow::bail!(
            "The canonical application store must be a real SQLite file; in-memory and unparseable SQLite URLs are refused"
        )
    }
    Ok(())
}

pub fn local_sqlite_url(data_dir: impl AsRef<Path>) -> anyhow::Result<String> {
    std::fs::create_dir_all(data_dir.as_ref())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(data_dir.as_ref(), std::fs::Permissions::from_mode(0o700))?;
    }
    let filename = std::fs::canonicalize(data_dir.as_ref())?.join("kanto.sqlite3");
    let file_url = url::Url::from_file_path(&filename)
        .map_err(|()| anyhow::anyhow!("Installation database path cannot be encoded."))?;
    #[cfg(not(windows))]
    let url = format!("sqlite://{}", file_url.path());
    #[cfg(windows)]
    let url = sqlite_url_of(&file_url);
    Ok(url)
}

/// `sqlite://` and the file a `file:` URL names, as the driver reads it on
/// Windows: a drive path without the URL's leading slash, a share as
/// `//server/share`. The driver percent-decodes the rest as the URL encoded it.
#[cfg(windows)]
fn sqlite_url_of(file_url: &url::Url) -> String {
    let path = file_url.path();
    match file_url.host_str() {
        Some(server) => format!("sqlite:////{server}{path}"),
        None => format!("sqlite://{}", path.strip_prefix('/').unwrap_or(path)),
    }
}

fn sqlite_data_dir_from_url(url: &str) -> PathBuf {
    // The physical identity the lease and the connected driver use: percent
    // escapes are decoded, a relative name is relative to the process working
    // directory, and a file symlink resolves to the directory of its real
    // target. This fixture helper stays infallible; canonical composition
    // validates through the fallible resolver below and fails closed.
    resolved_sqlite_dir(url).ok().flatten().unwrap_or_default()
}

pub(crate) fn database_url_override() -> anyhow::Result<Option<String>> {
    match std::env::var("KANTO_DATABASE_URL") {
        Ok(value) => {
            let url = value.trim();
            if url.is_empty() {
                return Ok(None);
            }
            ensure_application_database_supported(url)?;
            Ok(Some(url.to_owned()))
        }
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(std::env::VarError::NotUnicode(_)) => {
            anyhow::bail!("KANTO_DATABASE_URL must be valid UTF-8.")
        }
    }
}

/// Only the explicit environment or installation-local SQLite file selects storage.
pub fn database_url_and_source(
    data_dir: impl AsRef<Path>,
    _store: &crate::credentials::store::CredentialStore,
) -> anyhow::Result<(String, crate::credentials::store::ValueSource)> {
    if let Some(url) = database_url_override()? {
        Ok((url, crate::credentials::store::ValueSource::Environment))
    } else {
        Ok((
            local_sqlite_url(data_dir)?,
            crate::credentials::store::ValueSource::Default,
        ))
    }
}
pub fn database_url(
    data_dir: impl AsRef<Path>,
    store: &crate::credentials::store::CredentialStore,
) -> anyhow::Result<String> {
    database_url_and_source(data_dir, store).map(|(url, _)| url)
}
fn resolved_sqlite_dir(url: &str) -> anyhow::Result<Option<PathBuf>> {
    let Some(file) = crate::storage::db::canonical_sqlite_file_from_url(url)? else {
        return Ok(None);
    };
    Ok(crate::storage::db::resolve_physical_file(&file)?
        .parent()
        .map(Path::to_owned))
}

#[derive(Clone)]
pub struct DurableStore {
    pub database: Database,
    data_dir: PathBuf,
    /// The real on-disk SQLite file this store is connected to, when there is
    /// one. Provider credential custody stays beside it instead of silently
    /// moving to the installation root.
    sqlite_file: Option<PathBuf>,
    identity: crate::identity::IdentityService,
    // ponytail: one non-queued credential mutation boundary per runtime. Refreshing, rotating, editing or deleting one account also holds that account's own lock (`CredentialCustody::try_lock_account`); exported tools take only that.
    pub provider_operations: std::sync::Arc<tokio::sync::Mutex<()>>,
    pub provider_sessions: std::sync::Arc<crate::providers::inference::session::Pool>,
    pub attachment_uploads: std::sync::Arc<crate::attachments::uploads::Uploads>,
    machines: crate::machines::MachineService,
}
pub use crate::providers::accounts::{ConnectionAttempt, ProviderAccount, ProviderToolBinding};
/// Protects plaintext before it crosses the persistence boundary.
impl DurableStore {
    /// Connects from the URL alone. File SQLite derives its installation root
    /// from the database path; other drivers have no implicit data directory.
    pub async fn connect(url: &str) -> anyhow::Result<Self> {
        let data_dir = sqlite_data_dir_from_url(url);
        Self::connect_at(url, &data_dir).await
    }
    /// Canonical composition supplies the explicit installation root. Credential
    /// records and the credential store never fall back to another directory.
    pub async fn connect_at(url: &str, data_dir: &Path) -> anyhow::Result<Self> {
        let store = Self::connect_at_unmigrated(url, data_dir).await?;
        store.migrate().await?;
        Ok(store)
    }

    /// Connects and composes the store without running migrations. Installed
    /// composition verifies the driver-selected SQLite file against the
    /// physical lease before any schema change reaches the database.
    pub(crate) async fn connect_at_unmigrated(url: &str, data_dir: &Path) -> anyhow::Result<Self> {
        Self::connect_at_with_store_lease(url, data_dir, None).await
    }

    /// Canonical composition also supplies the physical lease already taken for
    /// `url`. The lease is attached to the [`Database`] so every clone retains
    /// it until the last clone drops.
    pub(crate) async fn connect_at_with_store_lease(
        url: &str,
        data_dir: &Path,
        lease: Option<&std::sync::Arc<crate::storage::db::StoreLease>>,
    ) -> anyhow::Result<Self> {
        let database =
            Database::connect_with_store_lease(url, lease.map(std::sync::Arc::as_ref)).await?;
        // The driver probe is the authority for a legacy database-adjacent
        // credential file; fixtures without a driver connection keep None.
        let sqlite_file =
            crate::storage::db::queries::credentials::sqlite_database_file(&database).await?;
        database.set_vault_data_dir(data_dir);
        let store = Self::compose(database, data_dir.to_owned(), sqlite_file);
        if let Some(lease) = lease {
            store.attach_store_lease(std::sync::Arc::clone(lease));
        }
        Ok(store)
    }
    /// Disposable-fixture composition from a raw driver handle. The handler is
    /// only constructible through the `test-support` feature or in-crate tests.
    #[cfg(any(test, feature = "test-support"))]
    pub fn from_test_database(database: Database, data_dir: PathBuf) -> Self {
        Self::compose(database, data_dir, None)
    }

    fn compose(database: Database, data_dir: PathBuf, sqlite_file: Option<PathBuf>) -> Self {
        let identity = crate::identity::IdentityService::new(database.clone());
        let machines = crate::machines::MachineService::new(database.clone(), identity.clone());
        Self {
            database,
            data_dir,
            sqlite_file,
            identity,
            machines,
            provider_operations: Default::default(),
            provider_sessions: Default::default(),
            attachment_uploads: Default::default(),
        }
    }
    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }
    /// The real on-disk SQLite file this store connected to, when there is one.
    /// Installed composition verifies this against the leased physical
    /// identity instead of trusting the URL spelling alone.
    pub(crate) fn sqlite_file(&self) -> Option<&Path> {
        self.sqlite_file.as_deref()
    }
    /// Attaches the physical lease composed for this store's database to the
    /// [`Database`] itself. Every clone of that handle — the store, the
    /// identity service, the machines service, query owners and transactions —
    /// retains the lease until the last clone drops.
    pub(crate) fn attach_store_lease(&self, lease: std::sync::Arc<crate::storage::db::StoreLease>) {
        self.database.attach_store_lease(lease);
    }
    /// Test-only identity check: whether this store's database handle retains
    /// the physical ownership lease attached by installed composition.
    #[cfg(test)]
    pub(crate) fn holds_store_lease(&self) -> bool {
        self.database.holds_store_lease()
    }
    /// The directory that owns provider-credential custody for this store: the
    /// real SQLite file's directory when it has one (legacy rule), otherwise the
    /// explicit installation root. Never derived from home, cwd or a checkout.
    pub fn credential_custody_dir(&self, installation_root: &Path) -> PathBuf {
        self.sqlite_file
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_owned)
            .unwrap_or_else(|| installation_root.to_owned())
    }
    pub(crate) fn bind_machine_lifecycle(
        &mut self,
        lifecycle: &std::sync::Arc<crate::resources::RuntimeLifecycle>,
    ) {
        self.machines.bind_lifecycle(lifecycle);
    }
    pub fn machines(&self) -> &crate::machines::MachineService {
        &self.machines
    }
    pub fn identity(&self) -> &crate::identity::IdentityService {
        &self.identity
    }
    pub async fn migrate(&self) -> anyhow::Result<()> {
        crate::storage::db::migrations::canonical::migrate(&self.database).await
    }

    pub async fn list_chats(&self) -> anyhow::Result<Vec<StoredChatSummary>> {
        crate::conversations::service::list_chats(&self.database)
            .await
            .map_err(Into::into)
    }

    /// Upserts account metadata and its backend-owned credential into the
    /// installed runtime's credential store.
    pub async fn upsert_account(
        &self,
        credential_store: &crate::credentials::store::CredentialStore,
        account: &ProviderAccount,
        plaintext_credential: Option<&str>,
        now: i64,
    ) -> anyhow::Result<()> {
        crate::credentials::service::upsert_account(
            &self.database,
            credential_store,
            account,
            plaintext_credential,
            now,
        )
        .await
    }
}

#[cfg(test)]
mod tests;

impl DurableStore {
    pub async fn credential(
        &self,
        credential_store: &crate::credentials::store::CredentialStore,
        account_id: &str,
    ) -> anyhow::Result<Option<String>> {
        crate::credentials::service::credential(&self.database, credential_store, account_id).await
    }
    /// Removing an account also clears its stored secret.
    pub async fn delete_account(
        &self,
        credential_store: &crate::credentials::store::CredentialStore,
        provider_id: &str,
        account_id: &str,
    ) -> anyhow::Result<bool> {
        crate::credentials::service::delete_account(
            &self.database,
            credential_store,
            provider_id,
            account_id,
        )
        .await
    }
}

// Conversation persistence conveniences over the conversation domain service.
// They keep one call shape for daemon/ingress consumers and contain no policy
// or SQL of their own.
impl DurableStore {
    pub async fn create_chat(&self, title: &str) -> anyhow::Result<i64> {
        crate::conversations::service::create_chat(&self.database, title).await
    }
    pub async fn load_chat(&self, chat_id: i64) -> anyhow::Result<Vec<StoredMessage>> {
        crate::conversations::service::load_chat(&self.database, chat_id).await
    }
    pub async fn save_message(&self, message: &StoredMessage) -> anyhow::Result<i64> {
        crate::conversations::service::save_message(&self.database, message).await
    }
    pub async fn load_chat_runtime(
        &self,
        chat_id: i64,
    ) -> anyhow::Result<Option<ChatRuntimeSelection>> {
        crate::conversations::service::load_chat_runtime(&self.database, chat_id).await
    }
}

#[cfg(all(test, windows))]
mod windows_url_tests {
    use super::sqlite_url_of;
    use std::path::Path;

    #[test]
    fn windows_paths_become_urls_the_driver_opens() {
        let of = |path: &str| sqlite_url_of(&url::Url::from_file_path(path).unwrap());
        let drive = of(r"C:\Users\me x\Kanto\kanto.sqlite3");
        assert_eq!(drive, "sqlite://C:/Users/me%20x/Kanto/kanto.sqlite3");
        assert_eq!(
            of(r"\\?\C:\Kanto\kanto.sqlite3"),
            "sqlite://C:/Kanto/kanto.sqlite3"
        );
        let share = of(r"\\server\share\Kanto\kanto.sqlite3");
        assert_eq!(share, "sqlite:////server/share/Kanto/kanto.sqlite3");
        for (url, file) in [
            (drive, r"C:\Users\me x\Kanto\kanto.sqlite3"),
            (share, r"\\server\share\Kanto\kanto.sqlite3"),
        ] {
            let parsed = crate::storage::db::canonical_sqlite_file_from_url(&url);
            assert_eq!(parsed.unwrap().unwrap(), Path::new(file));
        }
    }
}
