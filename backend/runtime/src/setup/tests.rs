use super::*;

#[cfg(unix)]
#[test]
fn suggestions_are_bounded_read_only_and_ignore_registered_and_linked_folders() {
    use std::{collections::HashSet, fs, os::unix::fs::symlink};
    let home = tempfile::tempdir().unwrap();
    let dev = home.path().join("dev");
    let root = dev.join("repo");
    fs::create_dir_all(root.join(".git")).unwrap();
    fs::create_dir_all(dev.join("registered")).unwrap();
    fs::create_dir_all(dev.join(".hidden")).unwrap();
    fs::create_dir_all(home.path().join("Downloads")).unwrap();
    symlink(home.path().join("Downloads"), dev.join("linked")).unwrap();
    for i in 0..20 {
        fs::create_dir(dev.join(format!("folder-{i}"))).unwrap();
    }
    let registered = HashSet::from([dev.join("registered").to_str().unwrap().to_owned()]);
    let found = find_project_folders(home.path(), &registered);
    assert_eq!(found.len(), 12);
    assert_eq!(found[0].name, "repo");
    assert!(found[0].git);
    assert!(found
        .iter()
        .all(|folder| !["registered", ".hidden", "linked", "Downloads"]
            .contains(&folder.name.as_str())));
}
use crate::runs::admission::original_authority::tests::fixture;
use kanto_contracts::runs::access::AccessScope;
use std::sync::atomic::Ordering;

#[tokio::test]
async fn setup_detects_missing_account_for_a_local_session() {
    let fixture = crate::storage::db::test_support::Fixture::sqlite().await;
    crate::storage::db::test_support::seed_user(&fixture.database, "owner").await;
    let store = crate::storage::installed::DurableStore::from_test_database(
        fixture.database.clone(),
        fixture.root.clone(),
    );
    let resources = RuntimeResources::from_store(store, &fixture.root).unwrap();
    let caller = crate::identity::caller::test_support::caller(&resources, "owner")
        .await
        .unwrap();
    let state = status(&caller).await.unwrap();
    assert_eq!(state.outcome, None);
    assert!(!state.account_connected);
    assert!(!state.machine_paired);
    assert!(!state.has_project);
    assert!(!state.defaults_set);
    assert_eq!(state.machine_os, std::env::consts::OS);
    assert_eq!(
        state.machine_name,
        crate::configuration::default_machine_name()
    );
}

#[tokio::test]
async fn setup_progress_finish_skip_and_reset_are_shared_without_inference() {
    let f = fixture().await;
    let db = &f.resources.store.database;
    let owner = f.caller.principal();
    let second = f.fresh().await;
    crate::storage::db::test_support::seed_user(db, "other").await;
    let other = crate::identity::caller::test_support::caller(&f.resources, "other")
        .await
        .unwrap();
    let initial = status(&f.caller).await.unwrap();
    assert!(initial.account_connected);
    assert!(!initial.machine_paired);
    assert!(!initial.has_project);
    assert!(!initial.defaults_set);

    let folder = f.resources.data_dir.join("setup-project");
    std::fs::create_dir(&folder).unwrap();
    crate::projects::Projects::new(db.clone())
        .register(owner, folder.to_str().unwrap())
        .await
        .unwrap();
    assert!(status(&second).await.unwrap().has_project);

    let defaults = SetupDefaults {
        model: DefaultRuntimeSelection {
            model_selection: None,
            agent_id: "coding".into(),
            provider_id: "custom".into(),
            model_id: "original-model".into(),
            thinking_variant: Default::default(),
        },
        access: AccessScope::ReadOnly,
    };
    save_defaults(&f.resources, &f.caller, defaults.clone())
        .await
        .unwrap();
    set_outcome(&f.resources, &f.caller, Some(SetupOutcome::Finished))
        .await
        .unwrap();
    let finished = status(&second).await.unwrap();
    assert_eq!(finished.outcome, Some(SetupOutcome::Finished));
    assert!(!finished.machine_paired);
    assert!(finished.defaults_set);
    assert_eq!(finished.default_model, Some(defaults.model.clone()));
    assert_eq!(finished.default_access, Some(defaults.access));
    assert_eq!(status(&other).await.unwrap().outcome, None);

    set_outcome(&f.resources, &second, None).await.unwrap();
    let reopened = status(&f.caller).await.unwrap();
    assert_eq!(reopened.outcome, None);
    assert!(reopened.account_connected && reopened.has_project && reopened.defaults_set);
    set_outcome(&f.resources, &second, Some(SetupOutcome::Skipped))
        .await
        .unwrap();
    set_outcome(&f.resources, &f.caller, Some(SetupOutcome::Finished))
        .await
        .unwrap();
    assert_eq!(
        status(&f.caller).await.unwrap().outcome,
        Some(SetupOutcome::Skipped)
    );
    assert_eq!(f.calls.load(Ordering::SeqCst), 0);
    let runs: i64 = sqlx::query_scalar("select count(*) from agent_runs")
        .fetch_one(db.sqlite_pool().unwrap())
        .await
        .unwrap();
    assert_eq!(runs, 0);
    f.close().await;
}
