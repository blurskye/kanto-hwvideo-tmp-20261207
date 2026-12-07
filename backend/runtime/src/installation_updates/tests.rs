use super::*;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
struct Fixture {
    activation_entries: AtomicUsize,
    effects: AtomicUsize,
    observed: AtomicBool,
    lose_ack: AtomicBool,
    candidate_changed: AtomicBool,
    observed_other: AtomicBool,
}
impl Fixture {
    fn new(lose_ack: bool) -> Arc<Self> {
        Arc::new(Self {
            activation_entries: AtomicUsize::new(0),
            effects: AtomicUsize::new(0),
            observed: AtomicBool::new(false),
            lose_ack: AtomicBool::new(lose_ack),
            candidate_changed: AtomicBool::new(false),
            observed_other: AtomicBool::new(false),
        })
    }
}
fn build() -> InstalledBuild {
    InstalledBuild {
        version: "2".into(),
        build_id: "verified-bundle".into(),
        source_revision: "source".into(),
        target: "x86_64-unknown-linux-gnu".into(),
        installed_at: None,
    }
}
fn installed() -> InstalledBuild {
    let mut b = build();
    b.version = "1".into();
    b.build_id = "installed-bundle".into();
    b
}
impl InstallationDriver for Arc<Fixture> {
    fn metadata(&self) -> InstallationFuture<InstallationMetadata> {
        Box::pin(async {
            Ok(InstallationMetadata {
                runtime_id: "runtime".into(),
                revision: 7,
                daemon: installed(),
                update_support: UpdateSupport::InstallationOwner {
                    policy: "Manual verified staged bundle".into(),
                },
            })
        })
    }
    fn check(&self) -> InstallationFuture<UpdateCheck> {
        let f = self.clone();
        Box::pin(async move {
            let mut candidate = build();
            if f.candidate_changed.load(Ordering::SeqCst) {
                candidate.build_id = "substituted-bundle".into();
            }
            Ok(UpdateCheck::Available {
                checked_at: "1".into(),
                candidate,
                candidate_id: "candidate".into(),
            })
        })
    }
    fn impact(&self, _: String) -> InstallationFuture<RestartImpact> {
        Box::pin(async {
            Ok(RestartImpact {
                frontend_reconnect: true,
                daemon_restart: true,
                active_work_blocks_apply: true,
                retained_drafts_block_apply: true,
                explanation: "Guarded restart, no data reset".into(),
            })
        })
    }
    fn activate(&self, _: String, current: LiveAuthority) -> InstallationFuture<()> {
        let f = self.clone();
        Box::pin(async move {
            f.activation_entries.fetch_add(1, Ordering::SeqCst);
            current().await?;
            f.effects.fetch_add(1, Ordering::SeqCst);
            if f.lose_ack.load(Ordering::SeqCst) {
                anyhow::bail!("lost ACK")
            };
            Ok(())
        })
    }
    fn observe(&self, _: String) -> InstallationFuture<Option<InstalledBuild>> {
        let f = self.clone();
        Box::pin(async move {
            let mut b = build();
            if f.observed_other.load(Ordering::SeqCst) {
                b.build_id = "unrelated-running-bundle".into();
            }
            Ok(f.observed.load(Ordering::SeqCst).then_some(b))
        })
    }
    fn licences(&self) -> InstallationFuture<InstalledLicences> {
        Box::pin(async {
            Ok(InstalledLicences {
                build_id: "installed-bundle".into(),
                complete: true,
                notices: vec![LicenceNotice {
                    package: "fixture".into(),
                    version: "1".into(),
                    expression: "MIT".into(),
                    notice: "Disposable fixture notice".into(),
                }],
            })
        })
    }
}
fn gate(allowed: Arc<AtomicBool>) -> LiveAuthority {
    Arc::new(move || {
        let a = allowed.clone();
        Box::pin(async move {
            anyhow::ensure!(a.load(Ordering::SeqCst), "revoked");
            Ok(())
        })
    })
}
#[tokio::test]
async fn late_revocation_lost_ack_and_restart_never_replay_activation() {
    let root = std::env::temp_dir().join(format!("kanto-update-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    let url = format!("sqlite://{}", root.join("updates.sqlite3").display());
    let db = queries::fixture(&url).await;
    let fixture = Fixture::new(true);
    let owner = InstallationUpdates::new(db, Arc::new(fixture.clone()));
    let principal = Principal::verified("alice".into(), "admin".into());
    let allowed = Arc::new(AtomicBool::new(true));
    let current = gate(allowed.clone());
    let preview = owner
        .preview(&principal, 7, "candidate".into(), current.clone())
        .await
        .unwrap();
    let request = ApplyUpdate {
        operation_id: "once".into(),
        expected_revision: 7,
        preview_id: preview.preview_id,
        candidate_id: "candidate".into(),
    };
    assert!(matches!(
        owner
            .apply(&principal, request.clone(), current.clone())
            .await
            .unwrap(),
        UpdateOutcome::Unknown { .. }
    ));
    assert_eq!(fixture.effects.load(Ordering::SeqCst), 1);
    owner.database.sqlite_pool().unwrap().close().await;
    drop(owner);

    let db = Database::connect(&url).await.unwrap();
    let owner = InstallationUpdates::new(db, Arc::new(fixture.clone()));
    assert!(matches!(
        owner
            .apply(&principal, request, current.clone())
            .await
            .unwrap(),
        UpdateOutcome::Unknown { .. }
    ));
    assert!(matches!(
        owner.status(&principal, "once".into()).await.unwrap(),
        UpdateOutcome::Unknown { .. }
    ));
    assert_eq!(fixture.effects.load(Ordering::SeqCst), 1);
    fixture.observed.store(true, Ordering::SeqCst);
    assert!(matches!(
        owner.status(&principal, "once".into()).await.unwrap(),
        UpdateOutcome::Applied { .. }
    ));
    assert_eq!(fixture.effects.load(Ordering::SeqCst), 1);
    let preview = owner
        .preview(&principal, 7, "candidate".into(), current.clone())
        .await
        .unwrap();
    allowed.store(false, Ordering::SeqCst);
    let request = ApplyUpdate {
        operation_id: "revoked".into(),
        expected_revision: 7,
        preview_id: preview.preview_id,
        candidate_id: "candidate".into(),
    };
    assert!(matches!(
        owner.apply(&principal, request, current).await.unwrap(),
        UpdateOutcome::Blocked { .. }
    ));
    assert_eq!(fixture.effects.load(Ordering::SeqCst), 1);
    owner.database.sqlite_pool().unwrap().close().await;
    drop(owner);
    std::fs::remove_dir_all(root).unwrap();
}
#[tokio::test]
async fn preview_is_exact_principal_revision_candidate_and_restart_not_copy_success() {
    let db = queries::fixture("sqlite::memory:").await;
    let fixture = Fixture::new(false);
    let owner = InstallationUpdates::new(db, Arc::new(fixture.clone()));
    let a = Principal::verified("alice".into(), "admin".into());
    let b = Principal::verified("bob".into(), "admin".into());
    let current = gate(Arc::new(AtomicBool::new(true)));
    assert!(owner
        .preview(&a, 6, "candidate".into(), current.clone())
        .await
        .is_err());
    let preview = owner
        .preview(&a, 7, "candidate".into(), current.clone())
        .await
        .unwrap();
    let request = ApplyUpdate {
        operation_id: "scoped".into(),
        expected_revision: 7,
        preview_id: preview.preview_id,
        candidate_id: "candidate".into(),
    };
    assert!(owner
        .apply(&b, request.clone(), current.clone())
        .await
        .is_err());
    assert_eq!(fixture.effects.load(Ordering::SeqCst), 0);
    assert!(matches!(
        owner.apply(&a, request.clone(), current).await.unwrap(),
        UpdateOutcome::Accepted { .. }
    ));
    assert!(owner.status(&b, "scoped".into()).await.is_err());
    assert_eq!(fixture.effects.load(Ordering::SeqCst), 1);
    let mut changed = request;
    changed.candidate_id = "other".into();
    assert!(owner
        .apply(&a, changed, gate(Arc::new(AtomicBool::new(true))))
        .await
        .is_err());
    assert!(owner.licences(&a).await.unwrap().complete);
}
#[tokio::test]
async fn same_candidate_id_cannot_substitute_an_artifact_under_a_saved_preview() {
    let db = queries::fixture("sqlite::memory:").await;
    let fixture = Fixture::new(false);
    let owner = InstallationUpdates::new(db, Arc::new(fixture.clone()));
    let principal = Principal::verified("alice".into(), "admin".into());
    let current = gate(Arc::new(AtomicBool::new(true)));
    let preview = owner
        .preview(&principal, 7, "candidate".into(), current.clone())
        .await
        .unwrap();
    fixture.candidate_changed.store(true, Ordering::SeqCst);
    let request = ApplyUpdate {
        operation_id: "substitution".into(),
        expected_revision: 7,
        preview_id: preview.preview_id,
        candidate_id: "candidate".into(),
    };
    assert!(matches!(
        owner.apply(&principal, request, current).await.unwrap(),
        UpdateOutcome::Blocked { .. }
    ));
    assert_eq!(fixture.effects.load(Ordering::SeqCst), 0);
}
#[tokio::test]
async fn unrelated_running_provenance_never_settles_unknown_as_applied() {
    let db = queries::fixture("sqlite::memory:").await;
    let fixture = Fixture::new(true);
    let owner = InstallationUpdates::new(db, Arc::new(fixture.clone()));
    let principal = Principal::verified("alice".into(), "admin".into());
    let current = gate(Arc::new(AtomicBool::new(true)));
    let preview = owner
        .preview(&principal, 7, "candidate".into(), current.clone())
        .await
        .unwrap();
    let request = ApplyUpdate {
        operation_id: "lost".into(),
        expected_revision: 7,
        preview_id: preview.preview_id,
        candidate_id: "candidate".into(),
    };
    assert!(matches!(
        owner.apply(&principal, request, current).await.unwrap(),
        UpdateOutcome::Unknown { .. }
    ));
    fixture.observed.store(true, Ordering::SeqCst);
    fixture.observed_other.store(true, Ordering::SeqCst);
    assert!(owner.status(&principal, "lost".into()).await.is_err());
    assert_eq!(fixture.effects.load(Ordering::SeqCst), 1);
    fixture.observed_other.store(false, Ordering::SeqCst);
    assert!(matches!(
        owner.status(&principal, "lost".into()).await.unwrap(),
        UpdateOutcome::Applied { .. }
    ));
    assert_eq!(fixture.effects.load(Ordering::SeqCst), 1);
}
#[tokio::test]
async fn last_effect_gate_rejects_revoked_caller_after_acceptance() {
    let db = queries::fixture("sqlite::memory:").await;
    let fixture = Fixture::new(false);
    let owner = InstallationUpdates::new(db, Arc::new(fixture.clone()));
    let principal = Principal::verified("alice".into(), "admin".into());
    let at_gate = fixture.clone();
    let current: LiveAuthority = Arc::new(move || {
        let fixture = at_gate.clone();
        Box::pin(async move {
            anyhow::ensure!(
                fixture.activation_entries.load(Ordering::SeqCst) == 0,
                "caller changed at last gate"
            );
            Ok(())
        })
    });
    let preview = owner
        .preview(&principal, 7, "candidate".into(), current.clone())
        .await
        .unwrap();
    let request = ApplyUpdate {
        operation_id: "late".into(),
        expected_revision: 7,
        preview_id: preview.preview_id,
        candidate_id: "candidate".into(),
    };
    assert!(matches!(
        owner.apply(&principal, request, current).await.unwrap(),
        UpdateOutcome::Unknown { .. }
    ));
    let mut tx = owner.database.transaction().await.unwrap();
    let operation = queries::operation(&mut tx, principal.user_id(), "late")
        .await
        .unwrap()
        .expect("the operation was accepted");
    assert!(operation.dispatched);
    tx.rollback().await.unwrap();
    assert_eq!(fixture.activation_entries.load(Ordering::SeqCst), 1);
    assert_eq!(fixture.effects.load(Ordering::SeqCst), 0);
    assert!(matches!(
        owner.status(&principal, "late".into()).await.unwrap(),
        UpdateOutcome::Unknown { .. }
    ));
    assert_eq!(fixture.effects.load(Ordering::SeqCst), 0);
}
