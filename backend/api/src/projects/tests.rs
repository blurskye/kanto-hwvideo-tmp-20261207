//! Private on-disk roots and real router composition for project ingress tests.
use crate::{auth::http::HttpState, host, resources::RuntimeResources};
use dioxus::server::axum::Router;
use kanto_runtime::{projects::Projects, storage::installed::DurableStore};
use std::{os::unix::fs::DirBuilderExt, path::PathBuf};

pub(super) struct Root(pub(super) PathBuf);

impl Root {
    pub(super) fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("kanto-{name}-{}", uuid::Uuid::new_v4()));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .unwrap();
        Self(path)
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub(super) async fn project_fixture(
    name: &str,
    origin: &str,
) -> (Root, DurableStore, Router, RuntimeResources, String, String) {
    let root = Root::new(name);
    let project = root.0.join("project");
    std::fs::create_dir(&project).unwrap();
    let installation = root.0.join("installation");
    let store = DurableStore::connect_at("sqlite::memory:", &installation)
        .await
        .unwrap();
    store
        .identity()
        .create_initial_admin("owner", "Owner", "unused-fixture-hash", 1)
        .await
        .unwrap();
    let now = crate::auth::http::now().unwrap();
    let session = store.identity().issue_session("owner", now).await.unwrap();
    let owner = store
        .identity()
        .authenticate(&session.token, now)
        .await
        .unwrap()
        .unwrap();
    let grant = Projects::new(store.database.clone())
        .register(&owner, project.to_str().unwrap())
        .await
        .unwrap();
    let resources = RuntimeResources::from_store(store.clone(), &installation).unwrap();
    let state = HttpState::new(&store, resources.data_dir.clone(), origin).unwrap();
    let router = host::router(host::headless_frontend(), resources.clone(), state);
    (root, store, router, resources, session.token, grant.id)
}
