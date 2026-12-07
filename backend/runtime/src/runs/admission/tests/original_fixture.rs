//! Test-only original session/resource composition. No alternate acceptance
//! writer, synthetic Principal, credential readback or execution owner.
use crate::{
    identity::caller::AuthenticatedCaller,
    resources::RuntimeResources,
    runs::coordinator::RunContext,
    storage::{db::Database, installed::DurableStore},
};
use std::path::{Path, PathBuf};

pub(super) struct OwnedRoot(PathBuf);
impl OwnedRoot {
    pub(super) fn new() -> Self {
        let root =
            std::env::temp_dir().join(format!("kanto-original-admission-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        Self(root)
    }
    pub(super) fn path(&self) -> &Path {
        &self.0
    }
}
impl Drop for OwnedRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub(super) fn resources(database: &Database, root: &Path) -> RuntimeResources {
    RuntimeResources::from_store(
        DurableStore::from_test_database(database.clone(), root.to_owned()),
        root,
    )
    .unwrap()
}

/// Issue before the fixture holds a writer, injects a fault or revokes a fact.
/// Subsequent calls must retain/clone this proof, never mint a replacement.
pub(super) async fn caller(resources: &RuntimeResources, user_id: &str) -> AuthenticatedCaller {
    let now = i64::try_from(crate::storage::unix_timestamp().unwrap()).unwrap();
    let session = resources
        .store
        .identity()
        .issue_session(user_id, now)
        .await
        .unwrap();
    let caller = AuthenticatedCaller::from_session(resources.clone(), session.token)
        .await
        .unwrap();
    assert_eq!(caller.principal().user_id(), user_id);
    assert!(caller.runtime_matches(resources));
    caller
}

pub(super) fn context<'a>(
    resources: &'a RuntimeResources,
    caller: &AuthenticatedCaller,
) -> RunContext<'a> {
    resources
        .run_context()
        .with_authenticated_admission(caller.clone())
}
