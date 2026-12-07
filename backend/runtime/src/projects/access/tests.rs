//! Remembered access: round trip, Chat, unknown projects, removal and other people.
use super::*;
use crate::{
    projects::{selection, Projects},
    resources::RuntimeResources,
    storage::db::test_support::{seed_user, TestDirectory},
};
use kanto_contracts::projects::{ForgetProject, ProjectTarget, SavedProjectIdentity};
use std::collections::BTreeMap;

struct Fixture {
    _root: TestDirectory,
    resources: RuntimeResources,
    owner: AuthenticatedCaller,
    other: AuthenticatedCaller,
    project: SavedProjectIdentity,
}

async fn fixture() -> Fixture {
    let root = TestDirectory::new();
    let install = root.join("install");
    let store = crate::storage::installed::DurableStore::connect_at("sqlite::memory:", &install)
        .await
        .unwrap();
    seed_user(&store.database, "owner").await;
    seed_user(&store.database, "other").await;
    let database = store.database.clone();
    let resources = RuntimeResources::from_store(store, &install).unwrap();
    let owner = crate::identity::caller::test_support::caller(&resources, "owner")
        .await
        .unwrap();
    let other = crate::identity::caller::test_support::caller(&resources, "other")
        .await
        .unwrap();
    let work = selection::select(
        &database,
        owner.principal(),
        ProjectTarget::Directory(root.to_str().unwrap().into()),
        None,
    )
    .await
    .unwrap();
    let project = SavedProjectIdentity {
        project_id: work.record.unwrap().id,
        directory_id: work.directory.unwrap().id,
    };
    Fixture {
        _root: root,
        resources,
        owner,
        other,
        project,
    }
}

fn unknown(result: Result<()>) -> bool {
    result.is_err_and(|error| error.is::<UnknownProject>())
}

#[tokio::test]
async fn a_choice_round_trips_and_no_project_means_chat() {
    let f = fixture().await;
    let project = f.project.directory_id.as_str();
    assert_eq!(
        remembered(&f.owner).await.unwrap(),
        RememberedAccess::default()
    );
    remember(&f.owner, None, AccessScope::ReadOnly)
        .await
        .unwrap();
    remember(&f.owner, Some(project), AccessScope::FullAccess)
        .await
        .unwrap();
    assert_eq!(
        remembered(&f.owner).await.unwrap(),
        RememberedAccess {
            chat: Some(AccessScope::ReadOnly),
            projects: BTreeMap::from([(project.to_owned(), AccessScope::FullAccess)]),
        }
    );
    // The latest choice replaces the earlier one.
    remember(&f.owner, Some(project), AccessScope::AutoReview)
        .await
        .unwrap();
    remember(&f.owner, None, AccessScope::WorkspaceWrite)
        .await
        .unwrap();
    assert_eq!(
        remembered(&f.owner).await.unwrap(),
        RememberedAccess {
            chat: Some(AccessScope::WorkspaceWrite),
            projects: BTreeMap::from([(project.to_owned(), AccessScope::AutoReview)]),
        }
    );
}

#[tokio::test]
async fn an_unknown_project_is_refused_and_nothing_is_saved() {
    let f = fixture().await;
    assert!(unknown(
        remember(&f.owner, Some("missing"), AccessScope::FullAccess).await
    ));
    // The empty id is Chat's key; it is never accepted as a project.
    assert!(unknown(
        remember(&f.owner, Some(""), AccessScope::FullAccess).await
    ));
    // Another person's project is unknown to this person.
    assert!(unknown(
        remember(
            &f.other,
            Some(f.project.directory_id.as_str()),
            AccessScope::FullAccess
        )
        .await
    ));
    assert_eq!(
        remembered(&f.owner).await.unwrap(),
        RememberedAccess::default()
    );
    assert_eq!(
        remembered(&f.other).await.unwrap(),
        RememberedAccess::default()
    );
}

#[tokio::test]
async fn each_person_keeps_their_own_choices() {
    let f = fixture().await;
    remember(&f.owner, None, AccessScope::ReadOnly)
        .await
        .unwrap();
    remember(
        &f.owner,
        Some(f.project.directory_id.as_str()),
        AccessScope::FullAccess,
    )
    .await
    .unwrap();
    remember(&f.other, None, AccessScope::AutoReview)
        .await
        .unwrap();
    assert_eq!(
        remembered(&f.other).await.unwrap(),
        RememberedAccess {
            chat: Some(AccessScope::AutoReview),
            projects: BTreeMap::new(),
        }
    );
    let owner = remembered(&f.owner).await.unwrap();
    assert_eq!(owner.chat, Some(AccessScope::ReadOnly));
    assert_eq!(owner.projects.len(), 1);
}

#[tokio::test]
async fn removing_a_project_forgets_its_choice() {
    let f = fixture().await;
    remember(
        &f.owner,
        Some(f.project.directory_id.as_str()),
        AccessScope::FullAccess,
    )
    .await
    .unwrap();
    remember(&f.owner, None, AccessScope::ReadOnly)
        .await
        .unwrap();
    Projects::forget_for_caller(
        &f.owner,
        ForgetProject {
            project: f.project.clone(),
            expected_visible: true,
        },
    )
    .await
    .unwrap();
    let rows = crate::storage::db::queries::projects::remembered_access::stored_project_rows(
        &f.resources.store.database,
    )
    .await;
    assert_eq!(rows, 0);
    assert_eq!(
        remembered(&f.owner).await.unwrap(),
        RememberedAccess {
            chat: Some(AccessScope::ReadOnly),
            projects: BTreeMap::new(),
        }
    );
}
