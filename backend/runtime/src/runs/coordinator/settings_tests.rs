//! Installed-context identity/custody tests only; no provider is involved.
use super::*;
use crate::{
    resources::RuntimeResources,
    storage::{db::test_support::Fixture, installed::DurableStore},
};

#[tokio::test]
async fn installed_hooks_require_same_database_lifecycle_and_data_root_and_survive_child_capture() {
    let first = Fixture::sqlite().await;
    let second = Fixture::sqlite().await;
    let resources = RuntimeResources::from_store(
        DurableStore::from_test_database(first.database.clone(), first.root.clone()),
        &first.root,
    )
    .unwrap();
    let installation = crate::hooks::HookInstallation {
        events: vec![kanto_contracts::hooks::HookEventKind::BeforeRun],
        ..Default::default()
    };
    let make = || {
        RunContext::new(
            &first.database,
            &first.root,
            &resources.credential_store,
            &resources.credentials,
            resources.handles.clone(),
        )
    };
    assert!(make().admission_hook_installation().unwrap().is_none());
    let context = make().with_hooks(resources.clone(), installation.clone());
    assert_eq!(
        context
            .admission_hook_installation()
            .unwrap()
            .unwrap()
            .events,
        installation.events
    );
    let child = make().with_hook_dependencies(context.hook_dependencies());
    assert_eq!(
        child.admission_hook_installation().unwrap().unwrap().events,
        installation.events
    );
    assert!(
        child.run_owner().is_none(),
        "installation propagation is not parent physical run authority"
    );

    let mut foreign = resources.clone();
    foreign.store = DurableStore::from_test_database(second.database.clone(), first.root.clone());
    assert!(
        make()
            .with_hooks(foreign, installation.clone())
            .admission_hook_installation()
            .is_err(),
        "matching lifecycle/data paths cannot authorize a different database"
    );
    let mut foreign = resources.clone();
    foreign.handles.lifecycle = crate::resources::RuntimeLifecycle::new_shared();
    assert!(make()
        .with_hooks(foreign, installation.clone())
        .admission_hook_installation()
        .is_err());
    let mut foreign = resources.clone();
    foreign.data_dir = second.root.clone();
    assert!(make()
        .with_hooks(foreign, installation)
        .admission_hook_installation()
        .is_err());
    assert_eq!(resources.handles.lifecycle.outstanding(), 0);
    drop(child);
    drop(context);
    drop(make);
    drop(resources);
    std::fs::remove_dir_all(first.root).unwrap();
    std::fs::remove_dir_all(second.root).unwrap();
}
