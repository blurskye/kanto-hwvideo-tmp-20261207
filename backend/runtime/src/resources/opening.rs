//! Opens runtime resources over the single canonical SQLite database.
use super::*;

impl InstallationLease {
    pub fn try_lock(file: std::fs::File) -> anyhow::Result<Self> {
        match file.try_lock() {
            Ok(()) => Ok(Self { file }),
            Err(std::fs::TryLockError::WouldBlock) => {
                anyhow::bail!("Another runtime owns this installation.")
            }
            Err(std::fs::TryLockError::Error(error)) => Err(error.into()),
        }
    }
}
impl Drop for InstallationLease {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}
impl RuntimeHandles {
    pub fn new(blobs: BlobStore) -> Self {
        Self {
            mcp_stdio: Default::default(),
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            jobs: Default::default(),
            browsers: Default::default(),
            #[cfg(target_os = "linux")]
            desktops: Default::default(),
            #[cfg(target_os = "linux")]
            terminals: Default::default(),
            #[cfg(target_os = "linux")]
            engine_plugins: Default::default(),
            #[cfg(unix)]
            language: Default::default(),
            engine_endpoint: Default::default(),
            blobs,
            provider_sessions: Default::default(),
            provider_operations: Default::default(),
            running_runs: Default::default(),
            questions: Default::default(),
            lifecycle: RuntimeLifecycle::new_shared(),
            installation: None,
        }
    }
}
impl RuntimeResources {
    pub async fn open(data_dir: &Path) -> anyhow::Result<Self> {
        let database_url = match configuration::installation_database_override()? {
            Some(url) => url,
            None => {
                let url = crate::storage::installed::local_sqlite_url(data_dir)?;
                crate::storage::installed::ensure_application_database_supported(&url)?;
                url
            }
        };
        let store_lease = Arc::new(
            StoreLease::try_acquire(&database_url)
                .await
                .context("Another runtime owns the active database.")?,
        );
        let store =
            DurableStore::connect_at_with_store_lease(&database_url, data_dir, Some(&store_lease))
                .await?;
        if let Some(file) = store.sqlite_file() {
            anyhow::ensure!(
                store_lease.covers_sqlite_file(file),
                "The connected database is not the leased file."
            );
        }
        store.migrate().await?;
        #[cfg(unix)]
        if let Err(error) = crate::projects::scratch::move_folders(
            &store.database,
            data_dir,
            &crate::projects::scratch::parent(data_dir),
        )
        .await
        {
            tracing::warn!(%error, "Chats' temp folders could not be moved.");
        }
        if let Err(error) =
            crate::storage::db::queries::data_maintenance::discard_expired_import_payloads(
                &store.database,
            )
            .await
        {
            tracing::warn!(%error, "Expired import payloads could not be removed.");
        }
        crate::browser::downloads::interrupt(&store.database).await?;
        crate::browser::service::recover_profile_deletions(&store.database, data_dir).await?;
        let credential_store = CredentialStore::open_with_vault(
            store
                .sqlite_file()
                .ok_or_else(|| anyhow::anyhow!("Database file is unavailable."))?,
            Some(store.database.vault()?.clone()),
        )?;
        let blobs = BlobStore::from_effective_config(data_dir, &credential_store)?;
        let recover_root = environment_value("KANTO_RECOVER_BLOB_ROOT");
        blobs
            .accept_root(
                &store.database,
                &credential_store,
                recover_root.as_deref().map(Path::new),
            )
            .await?;
        // A clone used by named/connector work must retain the canonical lease too.
        credential_store.attach_store_lease(Arc::clone(&store_lease));
        Self::compose(store, credential_store, data_dir, blobs, Some(store_lease))
    }
    pub async fn open_exclusive(
        data_dir: &Path,
        lease: Arc<InstallationLease>,
    ) -> anyhow::Result<Self> {
        let mut resources = Self::open(data_dir).await?;
        if crate::integrations::lsp::upgrade_registry(data_dir).is_err() {
            tracing::warn!(
                "Could not update saved LSP language IDs; check protected backend configuration."
            );
        }
        if let Err(error) = resources
            .credentials
            .sweep_unreferenced(&resources.store.database)
            .await
        {
            tracing::warn!(%error, "Unused credential values could not be removed.");
        }
        if let Err(error) =
            crate::providers::accounts::service::end_unfinished_oauth(&resources.store.database)
                .await
        {
            tracing::warn!(%error, "Sign-ins left open by the last run could not be ended.");
        }
        if let Err(error) =
            crate::providers::pools::end_abandoned_operations(&resources.store.database).await
        {
            tracing::warn!(%error, "Provider operations left open by the last run could not be closed.");
        }
        // Before any browser opens: what is missing, and what stopped browsers left.
        resources.handles.browsers.startup(data_dir);
        resources
            .handles
            .lifecycle
            .bind_installation(Arc::clone(&lease));
        resources.handles.installation = Some(lease);
        Ok(resources)
    }
    /// Include existing fallback custody in the connector's protected file inventory.
    #[cfg(unix)]
    pub fn vault_file_root(&self) -> anyhow::Result<Option<std::path::PathBuf>> {
        let Some(path) = crate::credentials::vault::fallback_directory() else {
            return Ok(None);
        };
        match path.canonicalize() {
            Ok(path) => Ok(Some(path)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(_) => anyhow::bail!("Couldn't isolate the credential vault."),
        }
    }

    pub fn from_store(store: DurableStore, data_dir: &Path) -> anyhow::Result<Self> {
        let credential_store = match store.sqlite_file() {
            Some(file) => {
                CredentialStore::open_with_vault(file, Some(store.database.vault()?.clone()))?
            }
            None => CredentialStore::open_in(data_dir)?,
        };
        Self::from_store_and_credential_store(store, credential_store, data_dir)
    }
    pub fn from_store_and_credential_store(
        store: DurableStore,
        credential_store: CredentialStore,
        data_dir: &Path,
    ) -> anyhow::Result<Self> {
        Self::compose(
            store,
            credential_store,
            data_dir,
            BlobStore::new(data_dir.join("blobs"))?,
            None,
        )
    }
    fn compose(
        mut store: DurableStore,
        credential_store: CredentialStore,
        data_dir: &Path,
        blobs: BlobStore,
        store_lease: Option<Arc<StoreLease>>,
    ) -> anyhow::Result<Self> {
        let credentials =
            CredentialCustody::new(credential_store.clone(), store.provider_operations.clone());
        let handles = RuntimeHandles {
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            jobs: Arc::new(crate::execution::command::jobs::Jobs::new(data_dir)),
            browsers: Arc::new(crate::browser::sessions::Sessions::new(
                crate::execution::browser::BrowserRuntime::from_installation(),
            )),
            provider_sessions: store.provider_sessions.clone(),
            provider_operations: store.provider_operations.clone(),
            ..RuntimeHandles::new(blobs)
        };
        if let Some(lease) = store_lease {
            store.attach_store_lease(Arc::clone(&lease));
            handles.lifecycle.bind_store_lease(lease);
        }
        handles.lifecycle.bind_command_vault(store.database.clone());
        store.bind_machine_lifecycle(&handles.lifecycle);
        Ok(Self {
            store,
            credential_store,
            credentials,
            data_dir: data_dir.to_owned(),
            handles,
            hook_installation: None,
        })
    }
}
