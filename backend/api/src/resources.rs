//! Reads the daemon-supplied runtime resources attached to the current API request.
//! `current`, `store`, `credential_store`, `credentials` and `data_dir`
//! expose those existing handles and fail when the required request context is absent.
//! It does not open storage or create an executor; daemon startup owns resource
//! creation, and background work must capture its handles before detaching.

use kanto_runtime::credentials::store::CredentialStore;
use kanto_runtime::storage::installed::DurableStore;
use std::path::PathBuf;

pub use kanto_runtime::resources::RuntimeResources;

// Request-scoped fixture access to the installed runtime's resources. Tests
// and verified in-process composition use this instead of installing a process
// global; the scope ends with the future.
#[cfg(all(test, feature = "server"))]
pub(crate) trait RuntimeResourceScope {
    async fn scope<F>(&self, future: F) -> F::Output
    where
        F: std::future::Future;
}

#[cfg(all(test, feature = "server"))]
impl RuntimeResourceScope for RuntimeResources {
    async fn scope<F>(&self, future: F) -> F::Output
    where
        F: std::future::Future,
    {
        let (mut parts, ()) = dioxus::fullstack::http::Request::builder()
            .body(())
            .expect("resource scope request")
            .into_parts();
        parts.extensions.insert(self.clone());
        dioxus::fullstack::FullstackContext::new(parts)
            .scope(future)
            .await
    }
}

// The resources of the request being served, if one is active.
pub fn current() -> anyhow::Result<RuntimeResources> {
    dioxus::fullstack::FullstackContext::current()
        .and_then(|context| context.extension::<RuntimeResources>())
        .ok_or_else(|| anyhow::anyhow!("This isn't available for background work."))
}

pub async fn store() -> anyhow::Result<DurableStore> {
    current().map(|resources| resources.store)
}

pub fn credential_store() -> anyhow::Result<CredentialStore> {
    current().map(|resources| resources.credential_store)
}

// The installed runtime's provider-credential custody: the same handle and
// file lock the composition root opened, which may be database-adjacent rather
// than under the configuration root.
pub fn credentials() -> anyhow::Result<kanto_runtime::credentials::CredentialCustody> {
    current().map(|resources| resources.credentials)
}

pub fn data_dir() -> anyhow::Result<PathBuf> {
    current().map(|resources| resources.data_dir)
}

#[cfg(all(test, feature = "server"))]
mod tests {
    use super::*;

    async fn fixture() -> (crate::test_directory::TestDirectory, RuntimeResources) {
        let root = crate::test_directory::TestDirectory::new("kanto-resources");
        let store = DurableStore::connect("sqlite::memory:").await.unwrap();
        store.migrate().await.unwrap();
        let resources = RuntimeResources::from_store(store, &root).unwrap();
        (root, resources)
    }

    #[tokio::test]
    async fn request_scope_exposes_only_the_supplied_resources() {
        let (_first_root, first) = fixture().await;
        let (_second_root, second) = fixture().await;
        assert_ne!(first.data_dir, second.data_dir);
        let seen_first = first
            .scope(async {
                let store = store().await.unwrap();
                let data_dir = data_dir().unwrap();
                (
                    std::sync::Arc::ptr_eq(
                        &store.provider_operations,
                        &first.store.provider_operations,
                    ),
                    data_dir,
                )
            })
            .await;
        let seen_second = second
            .scope(async {
                let store = store().await.unwrap();
                let data_dir = data_dir().unwrap();
                (
                    std::sync::Arc::ptr_eq(
                        &store.provider_operations,
                        &second.store.provider_operations,
                    ),
                    data_dir,
                )
            })
            .await;
        assert!(seen_first.0, "request store is the supplied instance");
        assert!(seen_second.0, "request store is the supplied instance");
        assert_eq!(seen_first.1, first.data_dir);
        assert_eq!(seen_second.1, second.data_dir);
    }

    #[tokio::test]
    async fn accessors_fail_closed_without_an_installed_runtime() {
        assert!(
            store().await.is_err(),
            "no lazy store may open outside a request"
        );
        assert!(credential_store().is_err());
        assert!(credentials().is_err());
        assert!(data_dir().is_err());
        assert!(current().is_err());
    }

    // Two installed runtimes in one process keep distinct roots, credential store,
    // observations, blob stores, session pools and run-owner guards. Blob
    // custody writes only under the owning root; a cloned handle set keeps
    // sharing that runtime's resources for background work.
}
