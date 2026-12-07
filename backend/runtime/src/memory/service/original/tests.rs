//! Genuine first-owner/session/device issuance, SAME physical runtime/database.
use super::*;
use crate::storage::db::{
    queries::memory::original_operations::tests as db_fixture,
    test_support::{hold_writer, wait_for_writer},
};
use kanto_contracts::{
    memory::MemorySettingsSnapshot,
    memory::{MemoryKind, MemoryLayers, RememberMemoryRequest, UpdateMemoryRequest},
};
use std::{path::PathBuf, time::Duration};
const EXACT: &str = "  日本 👩‍💻 e\u{301}\r\n\r▎\n  final  \n";
struct Fixture {
    root: PathBuf,
    resources: RuntimeResources,
    caller: AuthenticatedCaller,
    token: String,
    runtime: String,
    chat: i64,
    a: i64,
    b: i64,
}
impl Fixture {
    async fn new() -> Self {
        let root =
            std::env::temp_dir().join(format!("kanto-original-memory-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let store = crate::storage::installed::DurableStore::connect_at(
            &format!("sqlite://{}", root.join("fixture.sqlite3").display()),
            &root,
        )
        .await
        .unwrap();
        let phc = store
            .identity()
            .hash_password("disposable original memory owner password")
            .await
            .unwrap();
        store
            .identity()
            .create_initial_admin("owner", "owner", &phc, now())
            .await
            .unwrap();
        let resources = RuntimeResources::from_store(store, &root).unwrap();
        let (chat, a, b) = db_fixture::prepare(&resources.store.database).await;
        let session = resources
            .store
            .identity()
            .issue_session("owner", now())
            .await
            .unwrap();
        let caller = AuthenticatedCaller::from_session(resources.clone(), session.token.clone())
            .await
            .unwrap();
        // Domain correlation only, not identity/grants. Ingress tests use
        // HttpState's actual protected installation identity. Runtime cannot
        // mint that verified ingress proof and has no platform dependency.
        let runtime = uuid::Uuid::new_v4().simple().to_string();
        Self {
            root,
            resources,
            caller,
            token: session.token,
            runtime,
            chat,
            a,
            b,
        }
    }
    fn db(&self) -> &crate::storage::db::Database {
        &self.resources.store.database
    }
    fn request(&self, intent: MemoryOperationIntent) -> SubmitMemoryOperation {
        SubmitMemoryOperation {
            reference: reference(self.runtime.clone(), &intent).unwrap(),
            intent,
        }
    }
    async fn settings(&self, id: &str) -> SubmitMemoryOperation {
        self.request(MemoryOperationIntent::Settings(SaveMemorySettings {
            operation_id: id.into(),
            value: settings::settings(self.db(), "owner").await.unwrap(),
        }))
    }
    async fn enable(&self) -> MemorySettingsSnapshot {
        let mut request = self.settings("explicit-enable").await;
        let MemoryOperationIntent::Settings(value) = &mut request.intent else {
            panic!("settings");
        };
        value.value.settings.layers = MemoryLayers::LEARNER;
        request.reference = reference(self.runtime.clone(), &request.intent).unwrap();
        let status = submit(&self.resources, &self.caller, &self.runtime, request)
            .await
            .unwrap();
        let MemoryOperationOutcome::ConfirmedSettings(v) = status.outcome else {
            panic!("real positive save");
        };
        v
    }
    async fn remember(&self) -> StoredMemory {
        self.remember_in(MemoryScope::Session).await
    }
    async fn remember_in(&self, scope: MemoryScope) -> StoredMemory {
        let r = self.request(MemoryOperationIntent::Remember(RememberMemoryRequest {
            chat_id: self.chat,
            title: " 原 ".into(),
            kind: MemoryKind::Decision,
            folder: String::new(),
            when: None,
            pinned: false,
            content: EXACT.into(),
            scope: Some(scope),
            mutation_id: "original-capture".into(),
            call_id: None,
            provenance: Some("user".into()),
        }));
        let result = submit(&self.resources, &self.caller, &self.runtime, r)
            .await
            .unwrap();
        let MemoryOperationOutcome::ConfirmedMemory(v) = result.outcome else {
            panic!("real positive capture");
        };
        v
    }
    async fn fresh(&self) -> AuthenticatedCaller {
        let issued = self
            .resources
            .store
            .identity()
            .issue_session("owner", now())
            .await
            .unwrap();
        AuthenticatedCaller::from_session(self.resources.clone(), issued.token)
            .await
            .unwrap()
    }
    fn finish(self) {
        let root = self.root.clone();
        drop(self);
        std::fs::remove_dir_all(root).unwrap();
    }
}
fn now() -> i64 {
    i64::try_from(crate::storage::unix_timestamp().unwrap()).unwrap()
}
#[test]
fn original_optional_fields_use_the_native_validation() {
    for (folder, when, accepted) in [
        ("personal/health", Some("when planning"), true),
        ("", None, true),
        ("", Some("bad\0text"), false),
        ("Personal/Health", None, false),
        ("", Some(" "), false),
    ] {
        assert_eq!(canonical_fields("Title", "Text", folder, when), accepted);
        if accepted {
            let parsed = parse_record_fields("Title", "Text", folder, when).unwrap();
            assert_eq!(parsed.folder, folder);
            assert_eq!(parsed.when, when);
        }
    }
}

#[tokio::test]
async fn positive_original_save_lost_ack_newer_configuration_and_read_only_receipt_preserve_disabled_memory(
) {
    let f = Fixture::new().await;
    let original = f.settings("save-disabled").await;
    let before = crate::configuration::service::load(f.db(), f.caller.principal())
        .await
        .unwrap();
    let receipt = submit(&f.resources, &f.caller, &f.runtime, original.clone())
        .await
        .unwrap();
    assert!(receipt.matches(&original));
    assert!(
        matches!(&receipt.outcome,MemoryOperationOutcome::ConfirmedSettings(v) if v.settings.layers == MemoryLayers::FOLDER)
    );
    let exact = db_fixture::exact_intent(f.db(), &original.reference.operation_id).await;
    assert_eq!(exact, serde_json::to_string(&original.intent).unwrap());
    let mut newer = f.settings("newer-settings").await;
    let MemoryOperationIntent::Settings(v) = &mut newer.intent else {
        panic!("settings");
    };
    v.value.settings.layers.file = false;
    let revision = v.value.revision + 1;
    newer.reference = reference(f.runtime.clone(), &newer.intent).unwrap();
    let newer = submit(&f.resources, &f.caller, &f.runtime, newer)
        .await
        .unwrap();
    let MemoryOperationOutcome::ConfirmedSettings(newer) = newer.outcome else {
        panic!("newer settings must be saved");
    };
    assert_eq!(newer.revision, revision);
    assert_eq!(newer.settings.layers.file, false);
    let counts = db_fixture::counts(f.db()).await;
    let read = status(
        &f.resources,
        &f.caller,
        &f.runtime,
        original.reference.clone(),
    )
    .await
    .unwrap();
    assert!(read == receipt);
    assert!(
        submit(&f.resources, &f.caller, &f.runtime, original)
            .await
            .unwrap()
            == receipt
    );
    assert_eq!(db_fixture::counts(f.db()).await, counts);
    assert_eq!(settings::settings(f.db(), "owner").await.unwrap(), newer);
    assert_eq!(
        crate::configuration::service::load(f.db(), f.caller.principal())
            .await
            .unwrap(),
        before
    );
    f.finish();
}
#[tokio::test]
async fn scoped_correction_deletion_and_export_keep_exact_original_versions_after_lost_ack() {
    let f = Fixture::new().await;
    f.enable().await;
    let first = f.remember_in(MemoryScope::User).await;
    assert_eq!(first.content.as_bytes(), EXACT.as_bytes());
    let correcting_chat: i64 =
        sqlx::query_scalar("insert into chats(title) values('Correcting chat') returning id")
            .fetch_one(f.db().sqlite_pool().unwrap())
            .await
            .unwrap();
    let correction = f.request(MemoryOperationIntent::Correct(UpdateMemoryRequest {
        chat_id: correcting_chat,
        id: first.id.clone(),
        expected_version: first.version,
        title: first.title.clone(),
        kind: first.kind,
        folder: first.folder.clone(),
        when: first.when.clone(),
        pinned: first.pinned,
        content: format!("{EXACT} correction\r"),
        mutation_id: "original-correct".into(),
        provenance: None,
    }));
    let receipt = submit(&f.resources, &f.caller, &f.runtime, correction.clone())
        .await
        .unwrap();
    assert!(receipt.matches(&correction));
    let MemoryOperationOutcome::ConfirmedMemory(corrected) = &receipt.outcome else {
        panic!("positive correction");
    };
    assert_eq!(corrected.sources.len(), 1);
    assert_eq!(corrected.sources[0].chat_id, correcting_chat);
    assert_eq!(
        records::load_memory(f.db(), &first.id, Some(first.version))
            .await
            .unwrap()
            .unwrap()
            .sources,
        first.sources
    );
    let page = settings::inspect(f.db(), "owner", f.chat, "", None, 100)
        .await
        .unwrap();
    assert_eq!(
        page.records[0].content.as_bytes(),
        corrected.content.as_bytes()
    );
    let service = super::super::MemoryService::for_principal(
        f.db(),
        &f.root,
        &f.resources.credential_store,
        f.caller.principal(),
        Some(f.chat),
    )
    .await
    .unwrap();
    let exported = service.export_page(None).await.unwrap();
    let encoded = serde_json::to_vec(&exported).unwrap();
    let decoded: kanto_contracts::memory::MemoryPage = serde_json::from_slice(&encoded).unwrap();
    assert_eq!(decoded.records, page.records);
    assert_eq!(decoded.more, page.more);
    let after = decoded.records.last().unwrap().id.as_str();
    let next = service.export_page(Some(after)).await.unwrap();
    assert!(next.records.is_empty());
    assert!(!next.more);
    let deletion = f.request(MemoryOperationIntent::Delete(DeleteMemory {
        chat_id: f.chat,
        id: first.id,
        expected_version: corrected.version,
        mutation_id: "original-delete".into(),
        confirmed: true,
    }));
    let deleted = submit(&f.resources, &f.caller, &f.runtime, deletion.clone())
        .await
        .unwrap();
    assert!(deleted.matches(&deletion));
    assert!(settings::inspect(f.db(), "owner", f.chat, "", None, 100)
        .await
        .unwrap()
        .records
        .is_empty());
    assert!(
        status(&f.resources, &f.caller, &f.runtime, correction.reference)
            .await
            .unwrap()
            == receipt,
        "newer/deleted version never replaces original result"
    );
    assert!(
        status(&f.resources, &f.caller, &f.runtime, deletion.reference)
            .await
            .unwrap()
            == deleted
    );
    assert_eq!(db_fixture::counts(f.db()).await, (4, 3, 3));
    f.finish();
}
#[tokio::test]
async fn user_only_forget_is_versioned_and_cannot_touch_a_chat_note() {
    for scope in [MemoryScope::User, MemoryScope::Session] {
        let f = Fixture::new().await;
        f.enable().await;
        let note = f.remember_in(scope).await;
        let deletion = f.request(MemoryOperationIntent::Delete(DeleteMemory {
            chat_id: 0,
            id: note.id.clone(),
            expected_version: note.version,
            mutation_id: "user-only-forget".into(),
            confirmed: true,
        }));
        let result = submit(&f.resources, &f.caller, &f.runtime, deletion.clone())
            .await
            .unwrap();
        assert!(result.matches(&deletion));
        if scope == MemoryScope::User {
            assert!(
                matches!(&result.outcome, MemoryOperationOutcome::ConfirmedMemory(v)
                if v.lifecycle == MemoryLifecycle::Deleted && v.version == note.version + 1)
            );
        } else {
            assert!(matches!(
                result.outcome,
                MemoryOperationOutcome::Refused(MemoryOperationRefusal::VersionConflict)
            ));
        }
        assert!(
            status(&f.resources, &f.caller, &f.runtime, deletion.reference)
                .await
                .unwrap()
                == result
        );
        f.finish();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_cas_records_positive_and_definite_conflict_without_clobber() {
    let f = Fixture::new().await;
    let a = f.settings("left").await;
    let b = f.settings("right").await;
    let (left, right) = tokio::join!(
        submit(&f.resources, &f.caller, &f.runtime, a.clone()),
        submit(&f.resources, &f.caller, &f.runtime, b.clone())
    );
    let (left, right) = (left.unwrap(), right.unwrap());
    assert!(matches!(
        (&left.outcome, &right.outcome),
        (
            MemoryOperationOutcome::ConfirmedSettings(_),
            MemoryOperationOutcome::Refused(MemoryOperationRefusal::VersionConflict)
        ) | (
            MemoryOperationOutcome::Refused(MemoryOperationRefusal::VersionConflict),
            MemoryOperationOutcome::ConfirmedSettings(_)
        )
    ));
    assert!(
        status(&f.resources, &f.caller, &f.runtime, a.reference)
            .await
            .unwrap()
            == left
    );
    assert!(
        status(&f.resources, &f.caller, &f.runtime, b.reference)
            .await
            .unwrap()
            == right
    );
    assert_eq!(db_fixture::counts(f.db()).await, (2, 0, 0));
    f.finish();
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn revoke_new_login_while_waiting_cannot_revive_original_writer_or_mutate() {
    let f = Fixture::new().await;
    let submitted = f.settings("revoked").await;
    let mut writer = hold_writer(f.db()).await;
    let (resources, caller, runtime) = (f.resources.clone(), f.caller.clone(), f.runtime.clone());
    let original = submitted.clone();
    let task = tokio::spawn(async move { submit(&resources, &caller, &runtime, original).await });
    wait_for_writer(f.db()).await;
    crate::storage::db::queries::runs::original_authority::fixture_revoke_session_in(
        &mut writer,
        &f.token,
    )
    .await;
    writer.commit().await.unwrap();
    let fresh = f.fresh().await;
    assert!(task.await.unwrap().is_err());
    assert!(matches!(
        status(&f.resources, &fresh, &f.runtime, submitted.reference)
            .await
            .unwrap()
            .outcome,
        MemoryOperationOutcome::NotObserved
    ));
    assert_eq!(db_fixture::counts(f.db()).await, (0, 0, 0));
    drop(fresh);
    f.finish();
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn project_aba_while_waiting_has_original_scope_changed_receipt_not_new_grants() {
    let f = Fixture::new().await;
    f.enable().await;
    let first = f.remember().await;
    let original = f.request(MemoryOperationIntent::Delete(DeleteMemory {
        chat_id: f.chat,
        id: first.id.clone(),
        expected_version: first.version,
        mutation_id: "scope-aba".into(),
        confirmed: true,
    }));
    let mut writer = hold_writer(f.db()).await;
    let (resources, caller, runtime) = (f.resources.clone(), f.caller.clone(), f.runtime.clone());
    let submitted = original.clone();
    let task = tokio::spawn(async move { submit(&resources, &caller, &runtime, submitted).await });
    wait_for_writer(f.db()).await;
    db_fixture::project_aba_in(&mut writer, f.chat, f.a, f.b).await;
    writer.commit().await.unwrap();
    let receipt = task.await.unwrap().unwrap();
    assert!(matches!(
        receipt.outcome,
        MemoryOperationOutcome::Refused(MemoryOperationRefusal::ScopeChanged)
    ));
    assert!(
        status(&f.resources, &f.caller, &f.runtime, original.reference)
            .await
            .unwrap()
            == receipt
    );
    assert_eq!(
        records::load_memory(f.db(), &first.id, None)
            .await
            .unwrap()
            .unwrap(),
        first
    );
    f.finish();
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shutdown_while_waiting_for_writer_leaves_no_intent_or_settings() {
    let f = Fixture::new().await;
    let submitted = f.settings("stop").await;
    let writer = hold_writer(f.db()).await;
    let (resources, caller, runtime) = (f.resources.clone(), f.caller.clone(), f.runtime.clone());
    let task = tokio::spawn(async move { submit(&resources, &caller, &runtime, submitted).await });
    wait_for_writer(f.db()).await;
    f.resources.handles.lifecycle.request_stop();
    writer.rollback().await.unwrap();
    assert!(task.await.unwrap().is_err());
    assert_eq!(db_fixture::counts(f.db()).await, (0, 0, 0));
    assert_eq!(
        settings::settings(f.db(), "owner")
            .await
            .unwrap()
            .settings
            .layers,
        MemoryLayers::FOLDER
    );
    f.finish();
}
#[tokio::test]
async fn genuine_deferred_commit_fault_is_unknown_missing_read_is_not_replay_permission() {
    let f = Fixture::new().await;
    let original = f.settings("commit-fault").await;
    db_fixture::install_commit_fault(f.db()).await;
    let result = submit(&f.resources, &f.caller, &f.runtime, original.clone())
        .await
        .unwrap();
    assert!(matches!(result.outcome, MemoryOperationOutcome::Unknown));
    assert!(matches!(
        status(&f.resources, &f.caller, &f.runtime, original.reference)
            .await
            .unwrap()
            .outcome,
        MemoryOperationOutcome::NotObserved
    ));
    assert_eq!(db_fixture::counts(f.db()).await, (0, 0, 0));
    f.finish();
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn committed_result_survives_revocation_and_fresh_caller_reads_original_result() {
    let f = Fixture::new().await;
    let original = f.settings("post-commit-revocation").await;
    let accepted = submit(&f.resources, &f.caller, &f.runtime, original.clone())
        .await
        .unwrap();
    f.resources
        .store
        .identity()
        .revoke_session(&f.token)
        .await
        .unwrap();
    assert!(status(
        &f.resources,
        &f.caller,
        &f.runtime,
        original.reference.clone()
    )
    .await
    .is_err());
    let fresh = f.fresh().await;
    let read = status(&f.resources, &fresh, &f.runtime, original.reference)
        .await
        .unwrap();
    assert!(read == accepted);
    assert!(matches!(
        read.outcome,
        MemoryOperationOutcome::ConfirmedSettings(_)
    ));
    assert_eq!(db_fixture::counts(f.db()).await, (1, 0, 0));
    drop(fresh);
    f.finish();
}
#[tokio::test]
async fn real_paired_device_positive_and_revoked_device_cannot_write_or_read_as_equal_owner() {
    let f = Fixture::new().await;
    let machines = f.resources.store.machines();
    let endpoint = "a".repeat(64);
    let invite = "invite_AAAAAAAAAAAAAAAAAAAAAA";
    let device = "dev_AAAAAAAAAAAAAAAAAAAAAA";
    machines
        .create_pairing_invitation(
            &f.caller,
            invite,
            &crate::machines::secret_hash(&[1; 32]),
            now() + 60,
            now(),
        )
        .await
        .unwrap();
    machines
        .pair_device(
            invite,
            &[1; 32],
            &endpoint,
            device,
            "Disposable phone",
            &[3; 32],
            now(),
        )
        .await
        .unwrap();
    let authority = machines
        .authenticate_device_authority(&endpoint, device, &[3; 32], now())
        .await
        .unwrap();
    let paired = AuthenticatedCaller::from_device(f.resources.clone(), authority)
        .await
        .unwrap();
    let original = f.settings("paired-save").await;
    let positive = submit(&f.resources, &paired, &f.runtime, original.clone())
        .await
        .unwrap();
    assert!(positive.matches(&original));
    let MemoryOperationOutcome::ConfirmedSettings(saved) = positive.outcome else {
        panic!("device must save Settings before revocation");
    };
    crate::storage::db::queries::machines::fixture_device_enabled(f.db(), device, false).await;
    crate::storage::db::queries::machines::fixture_device_enabled(f.db(), device, true).await;
    assert!(paired.verify().await.is_err());
    assert!(
        status(&f.resources, &paired, &f.runtime, original.reference)
            .await
            .is_err()
    );
    let mut update = f.settings("revoked-device-save").await;
    let MemoryOperationIntent::Settings(value) = &mut update.intent else {
        panic!("settings");
    };
    value.value.settings.layers.file = !saved.settings.layers.file;
    update.reference = reference(f.runtime.clone(), &update.intent).unwrap();
    assert!(submit(&f.resources, &paired, &f.runtime, update)
        .await
        .is_err());
    let fresh = f.fresh().await;
    fresh.verify().await.unwrap();
    let live = settings::settings(f.db(), fresh.principal().user_id())
        .await
        .unwrap();
    assert_eq!(live, saved);
    drop(fresh);
    drop(paired);
    f.finish();
}
#[tokio::test]
async fn foreign_runtime_and_owner_disable_enable_aba_never_authorize_a_replacement_writer() {
    let f = Fixture::new().await;
    let other = Fixture::new().await;
    let original = f.settings("original-owner").await;
    assert!(
        submit(&other.resources, &f.caller, &f.runtime, original.clone())
            .await
            .is_err()
    );
    crate::storage::db::queries::credentials::named::http_identity::fixture_admin_enabled(
        f.db(),
        "owner",
        false,
    )
    .await;
    crate::storage::db::queries::credentials::named::http_identity::fixture_admin_enabled(
        f.db(),
        "owner",
        true,
    )
    .await;
    assert!(
        submit(&f.resources, &f.caller, &f.runtime, original.clone())
            .await
            .is_err()
    );
    let fresh = f.fresh().await;
    assert!(matches!(
        status(&f.resources, &fresh, &f.runtime, original.reference)
            .await
            .unwrap()
            .outcome,
        MemoryOperationOutcome::NotObserved
    ));
    assert_eq!(db_fixture::counts(f.db()).await, (0, 0, 0));
    assert_eq!(db_fixture::counts(other.db()).await, (0, 0, 0));
    drop(fresh);
    other.finish();
    f.finish();
}
#[tokio::test]
async fn restart_same_sqlite_and_installed_identity_reads_receipt_without_an_effect_owner_fallback()
{
    let f = Fixture::new().await;
    let original = f.settings("restart").await;
    let receipt = submit(&f.resources, &f.caller, &f.runtime, original.clone())
        .await
        .unwrap();
    let root = f.root.clone();
    let runtime = f.runtime.clone();
    drop(f);
    let store = crate::storage::installed::DurableStore::connect_at(
        &format!("sqlite://{}", root.join("fixture.sqlite3").display()),
        &root,
    )
    .await
    .unwrap();
    let resources = RuntimeResources::from_store(store, &root).unwrap();
    // Same persisted original reference; the API fixture independently binds
    // its actual installed runtime identity to authenticated ingress.
    let session = resources
        .store
        .identity()
        .issue_session("owner", now())
        .await
        .unwrap();
    let caller = AuthenticatedCaller::from_session(resources.clone(), session.token)
        .await
        .unwrap();
    assert!(
        status(&resources, &caller, &runtime, original.reference)
            .await
            .unwrap()
            == receipt
    );
    assert_eq!(
        db_fixture::counts(&resources.store.database).await,
        (1, 0, 0)
    );
    drop(caller);
    drop(resources);
    std::fs::remove_dir_all(root).unwrap();
}

mod provider_embeddings;
