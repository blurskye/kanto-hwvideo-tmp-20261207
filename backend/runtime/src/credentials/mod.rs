//! Owns protected provider credentials, named secrets and the SQLite credential store.
//! `CredentialCustody` binds one open credential file to its shared lock;
//! `service::credential`, `service::upsert_account` and `named::NamedSecrets`
//! provide credential operations.
//! It does not choose models or send provider requests; those jobs belong to `providers`.

pub mod named;
mod outbound;
pub(crate) mod output;
pub(crate) mod scrub;
pub mod service;
pub mod store;
pub(crate) mod vault;

use crate::credentials::store::CredentialStore;
use crate::storage::db::Database;
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Weak};

/// Account-refresh and OAuth-scope locks. A lock exists only while a guard
/// holds it, so idle accounts and sign-ins cost nothing.
#[derive(Clone, Default)]
struct CredentialLocks<K>(Arc<std::sync::Mutex<HashMap<K, Weak<tokio::sync::Mutex<()>>>>>);

impl<K: Eq + std::hash::Hash> CredentialLocks<K> {
    /// The one mutex for `key`, shared by every guard and waiter that names it.
    fn mutex(&self, key: K) -> Arc<tokio::sync::Mutex<()>> {
        let mut locks = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        locks.retain(|_, lock| lock.strong_count() > 0);
        locks.get(&key).and_then(Weak::upgrade).unwrap_or_else(|| {
            let lock = Arc::new(tokio::sync::Mutex::new(()));
            locks.insert(key, Arc::downgrade(&lock));
            lock
        })
    }
    fn try_lock(&self, key: K) -> Option<tokio::sync::OwnedMutexGuard<()>> {
        self.mutex(key).try_lock_owned().ok()
    }
    /// Waits for the holder. Dropping the returned future cancels the wait.
    async fn lock(&self, key: K) -> tokio::sync::OwnedMutexGuard<()> {
        self.mutex(key).lock_owned().await
    }
}

/// The installation's provider-credential custody.
///
/// Installed composition opens custody on the canonical SQLite database and
/// shares its credential-operation lock across all users of that handle.
#[derive(Clone)]
pub struct CredentialCustody {
    store: CredentialStore,
    operations: Arc<tokio::sync::Mutex<()>>,
    account_locks: CredentialLocks<String>,
    oauth_locks: CredentialLocks<(String, String)>,
}

impl CredentialCustody {
    /// Binds one already-open file handle to the runtime's shared operation
    /// guard. The handle must be the only handle for that physical file.
    pub fn new(store: CredentialStore, operations: Arc<tokio::sync::Mutex<()>>) -> Self {
        Self {
            store,
            operations,
            account_locks: CredentialLocks::default(),
            oauth_locks: CredentialLocks::default(),
        }
    }

    /// Opens the credential file at an explicit custody root. Composition uses
    /// this only after it resolved the real database-adjacent root; credential
    /// operations never open a file themselves.
    pub fn open(root: &Path, operations: Arc<tokio::sync::Mutex<()>>) -> anyhow::Result<Self> {
        Ok(Self::new(CredentialStore::open_in(root)?, operations))
    }

    /// The credential file handle (also the file lock for that real file).
    pub fn store(&self) -> &CredentialStore {
        &self.store
    }

    /// The per-runtime mutex that serializes credential read-modify-write
    /// across API, inference and compaction. Exported tools coordinate per
    /// account through [`Self::try_lock_account`] instead.
    pub fn operations(&self) -> &Arc<tokio::sync::Mutex<()>> {
        &self.operations
    }

    /// One account's credential-refresh lock, taken without waiting. Every path
    /// that may refresh, rotate, replace, edit or delete that account holds it, so
    /// the credential is never refreshed twice at once and no edit or deletion
    /// lands in the middle of a refresh; a path that needs nothing else (exported
    /// tools) is not rejected by other accounts' operations.
    pub(crate) fn try_lock_account(
        &self,
        account_id: &str,
    ) -> anyhow::Result<tokio::sync::OwnedMutexGuard<()>> {
        self.account_locks
            .try_lock(account_id.to_owned())
            .ok_or_else(|| anyhow::anyhow!("Provider credential operation in progress."))
    }

    /// One account's refresh lock, waited for rather than refused. The exported
    /// catalog uses this: a sibling run holding the same account delays the
    /// catalog, it does not fail the sibling's assignment.
    pub(crate) async fn lock_account(&self, account_id: &str) -> tokio::sync::OwnedMutexGuard<()> {
        self.account_locks.lock(account_id.to_owned()).await
    }

    /// One live sign-in per principal/provider, held through completion by the
    /// owned OAuth task. A newer sign-in has already marked the older one
    /// replaced, so this waits briefly for the older task to notice and let go
    /// (it frees the browser callback port the newer one needs).
    pub(crate) async fn lock_oauth(
        &self,
        principal: &str,
        provider: &str,
    ) -> anyhow::Result<tokio::sync::OwnedMutexGuard<()>> {
        tokio::time::timeout(
            std::time::Duration::from_secs(10),
            self.oauth_locks
                .lock((principal.to_owned(), provider.to_owned())),
        )
        .await
        .map_err(|_| anyhow::anyhow!("The previous sign-in is still closing. Try again."))
    }

    /// Remove unreferenced connector and named secret values.
    pub(crate) async fn sweep_unreferenced(&self, database: &Database) -> anyhow::Result<usize> {
        let _operation = self.operations.lock().await;
        self.remove_unreferenced(database).await
    }

    /// Skip this sweep if another credential operation holds the lock.
    pub(crate) async fn try_sweep_unreferenced(&self, database: &Database) -> anyhow::Result<()> {
        let Ok(_operation) = self.operations.try_lock() else {
            return Ok(());
        };
        self.remove_unreferenced(database).await?;
        Ok(())
    }

    async fn remove_unreferenced(&self, database: &Database) -> anyhow::Result<usize> {
        use crate::storage::db::queries::{
            connectors,
            credentials::{named, values},
        };

        let mut tx = database.write_transaction().await?;
        let referenced = connectors::credential_references_in(&mut tx).await?;
        values::sweep_connector_credentials(&mut tx, &referenced).await?;
        let removed = usize::try_from(named::sweep_unused_values(&mut tx).await?)?;
        tx.commit().await?;
        Ok(removed)
    }

    /// The real credential file path.
    pub fn path(&self) -> &Path {
        self.store.path()
    }
}

impl std::ops::Deref for CredentialCustody {
    type Target = CredentialStore;

    fn deref(&self) -> &Self::Target {
        &self.store
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    /// A custody handle owns exactly one file lock per real file, and a clone
    /// background owner keeps sharing it instead of reopening the file.
    #[test]
    fn custody_clone_shares_the_file_lock() {
        let root =
            std::env::temp_dir().join(format!("kanto-custody-{:032x}", rand::random::<u128>()));
        std::fs::create_dir_all(&root).unwrap();
        let operations = Arc::new(tokio::sync::Mutex::new(()));
        let custody = CredentialCustody::open(&root, operations.clone()).unwrap();
        assert!(custody.store().shares_lock_with(custody.clone().store()));
        assert_eq!(custody.path(), custody.clone().path());
        assert!(Arc::ptr_eq(custody.operations(), &operations));
        drop(custody);
        std::fs::remove_dir_all(root).unwrap();
    }

    /// A refresh lock excludes only its own account, is released on drop and
    /// leaves no entry behind for idle accounts.
    #[test]
    fn account_locks_exclude_only_the_same_account() {
        let locks = CredentialLocks::<String>::default();
        let first = locks.try_lock("first".into()).unwrap();
        assert!(locks.try_lock("first".into()).is_none());
        let second = locks
            .try_lock("second".into())
            .expect("another account is not rejected");
        drop(first);
        assert!(locks.try_lock("first".into()).is_some());
        drop(second);
        assert!(locks.try_lock("third".into()).is_some());
        assert_eq!(
            locks.0.lock().unwrap().len(),
            1,
            "idle accounts are not retained"
        );
    }

    /// A waiting caller gets the account once its holder releases it, and is
    /// not served while the holder is still there.
    #[tokio::test]
    async fn account_lock_waits_for_its_holder() {
        let locks = CredentialLocks::<String>::default();
        let held = locks.try_lock("account".into()).unwrap();
        let waiting = tokio::time::timeout(
            std::time::Duration::from_millis(50),
            locks.lock("account".into()),
        )
        .await;
        assert!(waiting.is_err(), "a held account must not be granted");
        drop(held);
        let _granted = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            locks.lock("account".into()),
        )
        .await
        .expect("the released account is granted");
    }

    #[test]
    fn oauth_locks_are_scoped_shared_by_clones_and_released_on_exit() {
        let locks = CredentialLocks::<(String, String)>::default();
        let scope = ("owner".into(), "openai".into());
        let held = locks.try_lock(scope.clone()).unwrap();
        assert!(locks.clone().try_lock(scope.clone()).is_none());
        let other_principal = locks.try_lock(("other".into(), "openai".into())).unwrap();
        let other_provider = locks.try_lock(("owner".into(), "google".into())).unwrap();
        drop(held);
        assert!(locks.try_lock(scope).is_some());
        drop((other_principal, other_provider));
        assert!(locks.try_lock(("owner".into(), "openai".into())).is_some());
        assert_eq!(
            locks.0.lock().unwrap().len(),
            1,
            "idle scopes are not retained"
        );
    }
}
