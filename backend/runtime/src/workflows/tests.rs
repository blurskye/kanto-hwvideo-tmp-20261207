use super::*;
use crate::{
    attachments::blob_store::BlobStore,
    credentials::{store::CredentialStore, CredentialCustody},
    resources::{RuntimeHandles, RuntimeResources},
    storage::installed::DurableStore,
};

struct Fixture {
    root: std::path::PathBuf,
    resources: RuntimeResources,
}

impl Fixture {
    async fn new() -> Self {
        let root = std::env::temp_dir().join(format!("kanto-workflows-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let store = DurableStore::connect_at("sqlite::memory:", &root)
            .await
            .unwrap();
        let credential_store = CredentialStore::open_in(&root).unwrap();
        let credentials =
            CredentialCustody::new(credential_store.clone(), store.provider_operations.clone());
        let mut handles = RuntimeHandles::new(BlobStore::new(root.join("blobs")).unwrap());
        handles.provider_operations = store.provider_operations.clone();
        handles.provider_sessions = store.provider_sessions.clone();
        let resources = RuntimeResources {
            store,
            credential_store,
            credentials,
            data_dir: root.clone(),
            handles,
            hook_installation: None,
        };
        Self { root, resources }
    }

    async fn caller(&self, user: &str) -> AuthenticatedCaller {
        queries::fixture_principal(&self.resources.store.database, user).await;
        crate::identity::caller::test_support::caller(&self.resources, user)
            .await
            .unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn definition() -> Definition {
    Definition {
        title: "Review project".into(),
        description: String::new(),
        code: "let reviews = await agents({specs:args}); reviews".into(),
    }
}

#[tokio::test]
async fn large_valid_workflows_have_bounded_pages_and_complete_cursors() {
    let fixture = Fixture::new().await;
    let db = &fixture.resources.store.database;
    let caller = fixture.caller("large-workflows").await;
    let owner = caller.principal();
    let seeded = 32;
    for i in 0..seeded {
        save(
            &caller,
            SaveWorkflow {
                id: format!("large-{i:02}"),
                expected_revision: 0,
                definition: Definition {
                    code: ";\n".repeat(65_536),
                    ..definition()
                },
            },
        )
        .await
        .unwrap();
    }
    let mut after = None;
    let mut ids = std::collections::BTreeSet::new();
    for _ in 0..seeded {
        let page = list(db, owner, after.clone()).await.unwrap();
        if let Some(next) = page.next_after.as_ref() {
            let last = page.workflows.last().expect("nonterminal page is empty");
            assert_eq!(next, &last.reference.id);
            assert!(after.as_ref().is_none_or(|previous| next > previous));
        }
        assert!(serde_json::to_vec(&page).unwrap().len() < 4 * 1024 * 1024);
        for workflow in page.workflows {
            assert!(ids.insert(workflow.reference.id));
            assert_eq!(workflow.definition.code.len(), 128 * 1024);
        }
        after = page.next_after;
        if after.is_none() {
            break;
        }
    }
    assert!(after.is_none(), "pagination did not reach its end");
    assert_eq!(ids.len(), seeded);
}

#[tokio::test]
async fn versions_survive_cas_conflicts_retirement_and_foreign_read_attempts() {
    let fixture = Fixture::new().await;
    let db = &fixture.resources.store.database;
    let caller_a = fixture.caller("workflow-a").await;
    let caller_b = fixture.caller("workflow-b").await;
    let a = caller_a.principal();
    let b = caller_b.principal();
    let request = SaveWorkflow {
        id: "inspect-project".into(),
        expected_revision: 0,
        definition: definition(),
    };
    let first = save(&caller_a, request.clone()).await.unwrap();
    assert_eq!(save(&caller_a, request.clone()).await.unwrap(), first);
    assert_eq!(
        list(db, a, None).await.unwrap().workflows,
        vec![first.clone()]
    );
    assert!(matches!(
        load(db, b, first.reference.clone()).await,
        Err(Failure::NotFound)
    ));
    assert!(list(db, b, None).await.unwrap().workflows.is_empty());
    let other = save(&caller_b, request.clone()).await.unwrap();
    assert_eq!(
        other.reference, first.reference,
        "names are scoped to their owner"
    );
    let mut other_edit = request.clone();
    other_edit.expected_revision = 1;
    other_edit.definition.code = "args".into();
    let other_edit = save(&caller_b, other_edit).await.unwrap();
    assert_ne!(other_edit.definition, first.definition);
    assert_eq!(load(db, a, first.reference.clone()).await.unwrap(), first);
    let mut edit = request.clone();
    edit.expected_revision = 1;
    edit.definition.title = "Changed title".into();
    let second = save(&caller_a, edit.clone()).await.unwrap();
    assert_eq!(second.reference.revision, 2);
    assert_eq!(save(&caller_a, edit).await.unwrap(), second);
    let mut stale = request.clone();
    stale.definition.title = "Stale title".into();
    assert!(matches!(
        save(&caller_a, stale).await,
        Err(Failure::Conflict)
    ));
    assert!(matches!(
        save(&caller_a, request).await,
        Err(Failure::Conflict)
    ));
    assert_eq!(
        load(db, a, first.reference.clone())
            .await
            .unwrap()
            .definition,
        first.definition
    );
    retire(&caller_a, second.reference.clone()).await.unwrap();
    let old = load(db, a, first.reference).await.unwrap();
    assert!(old.retired);
    assert_eq!(old.definition, first.definition);
    let edit = SaveWorkflow {
        id: second.reference.id.clone(),
        expected_revision: 2,
        definition: second.definition,
    };
    assert!(matches!(
        save(&caller_a, edit).await,
        Err(Failure::Conflict)
    ));
    crate::storage::db::queries::settings_fixtures::disable_principal(db, a.user_id()).await;
    assert!(matches!(list(db, a, None).await, Err(Failure::Forbidden)));
}

#[tokio::test]
async fn scheduled_pin_must_name_a_current_version_at_save_time() {
    let fixture = Fixture::new().await;
    let db = &fixture.resources.store.database;
    let caller = fixture.caller("scheduled-workflow").await;
    let owner = caller.principal();
    let saved = save(
        &caller,
        SaveWorkflow {
            id: "review-projects".into(),
            expected_revision: 0,
            definition: definition(),
        },
    )
    .await
    .unwrap();
    let pin = kanto_contracts::schedules::ScheduledWorkflow {
        reference: saved.reference.clone(),
        args: serde_json::json!({"topics": ["first"]}),
    };
    validate_pin(db, owner, &pin).await.unwrap();
    let missing = kanto_contracts::schedules::ScheduledWorkflow {
        reference: Reference {
            id: "missing".into(),
            revision: 1,
        },
        args: serde_json::json!({}),
    };
    assert!(validate_pin(db, owner, &missing).await.is_err());
    retire(&caller, saved.reference.clone()).await.unwrap();
    assert!(
        validate_pin(db, owner, &pin).await.is_err(),
        "a retired pin cannot be saved; its occurrences are blocked instead"
    );
}
