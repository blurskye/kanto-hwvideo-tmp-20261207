//! Disposable fixtures only. Uses real stored users/sessions/resources; never
//! constructs a synthetic Principal, grants, custody or alternate lifecycle.
use super::AuthenticatedCaller;
use crate::resources::RuntimeResources;
#[cfg(test)]
use crate::storage::db::test_support::TestDirectory;

pub async fn caller(
    resources: &RuntimeResources,
    principal: &str,
) -> anyhow::Result<AuthenticatedCaller> {
    let session = resources
        .store
        .identity()
        .issue_session(principal, i64::try_from(crate::storage::unix_timestamp()?)?)
        .await?;
    AuthenticatedCaller::from_session(resources.clone(), session.token).await
}

#[cfg(test)]
pub(crate) async fn caller_for_database(
    database: &crate::storage::db::Database,
    principal: &str,
) -> (TestDirectory, AuthenticatedCaller) {
    let root = TestDirectory::new();
    let store = crate::storage::installed::DurableStore::from_test_database(
        database.clone(),
        root.to_path_buf(),
    );
    let resources = RuntimeResources::from_store(store, &root).unwrap();
    let caller = caller(&resources, principal).await.unwrap();
    (root, caller)
}
