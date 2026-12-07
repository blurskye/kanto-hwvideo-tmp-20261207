//! Regressions for the actual original admission and native memory writer. Positive original
//! provider work precedes every fault assertion.
use crate::{
    memory::service,
    runs::{
        admission::original_authority::tests::{fixture, Fixture},
        lifecycle,
    },
    storage::db::{
        queries::{conversations, runs::original_authority, settings_context_memory as settings},
        test_support as db_fixture,
    },
};
use kanto_contracts::{
    memory::MemorySettingsSnapshot,
    memory::{operations::*, MemoryLayers},
};
use std::{sync::atomic::Ordering, time::Duration};
const EXACT: &str = "original 雪 e\u{301} 日本語 ▎\r\nline\rfinal\n";

async fn enabled(f: &Fixture) -> MemorySettingsSnapshot {
    enabled_mode(f, MemoryLayers::LEARNER).await
}
async fn enabled_mode(f: &Fixture, mode: MemoryLayers) -> MemorySettingsSnapshot {
    let mut value = settings::settings(&f.resources.store.database, "owner")
        .await
        .unwrap();
    value.settings.layers = mode;
    value.settings.embedding_descriptor = None;
    let intent = MemoryOperationIntent::Settings(SaveMemorySettings {
        operation_id: "native-memory-original-enable".into(),
        value,
    });
    // Domain correlation only. No manufactured installed identity/grants; HTTP
    // ingress binds its separate protected installation identity in API tests.
    let runtime = uuid::Uuid::new_v4().simple().to_string();
    let reference = service::original::reference(runtime.clone(), &intent).unwrap();
    let result = service::original::submit(
        &f.resources,
        &f.caller,
        &runtime,
        SubmitMemoryOperation { reference, intent },
    )
    .await
    .unwrap();
    let MemoryOperationOutcome::ConfirmedSettings(value) = result.outcome else {
        panic!("real original policy enablement");
    };
    value
}
async fn running(f: &Fixture, label: &str) -> (String, crate::runs::context::AdmittedRunRequest) {
    let accepted = f.queue(label).await;
    assert!(
        lifecycle::mark_running(&f.resources.store.database, &accepted.run_id)
            .await
            .unwrap()
    );
    let request =
        crate::runs::service::load_execution(&f.resources.store.database, &accepted.run_id)
            .await
            .unwrap()
            .unwrap()
            .1;
    (accepted.run_id, request)
}
fn capture(chat: i64) -> crate::conversations::StoredMessage {
    crate::conversations::inspection::capture_message(
        chat,
        "Original memory source/version evidence",
        "sourced evidence",
        EXACT,
        None,
    )
    .unwrap()
}

#[tokio::test]
async fn admitted_file_tools_save_update_forget_and_refuse_bad_matches() {
    let f = fixture().await;
    let policy = enabled_mode(&f, MemoryLayers::FOLDER).await;
    let (run, request) = running(&f, "file-memory").await;
    let path = crate::memory::file::path(&f.resources.data_dir, "owner").unwrap();
    for (arguments, expected) in [
        (
            serde_json::json!({"operation":"save","text":"Likes tea"}),
            "- Likes tea\n",
        ),
        (
            serde_json::json!({"operation":"update","old_text":"tea","new_text":"coffee"}),
            "- Likes coffee\n",
        ),
        (
            serde_json::json!({"operation":"save","text":"Drinks coffee at noon"}),
            "- Likes coffee\n- Drinks coffee at noon\n",
        ),
    ] {
        service::execute_for_run(
            &f.resources.store.database,
            &f.resources.data_dir,
            &f.resources.credential_store,
            &f.resources.credentials,
            &f.resources.handles.lifecycle,
            &request,
            &run,
            "file-call",
            &arguments,
            Some(&policy),
        )
        .await
        .unwrap();
        assert_eq!(crate::memory::file::read(&path).unwrap(), expected);
    }
    for (arguments, error) in [
        (
            serde_json::json!({"operation":"update","old_text":"juice","new_text":"milk"}),
            "No memory line",
        ),
        (
            serde_json::json!({"operation":"update","old_text":"coffee","new_text":"tea"}),
            "appears 2 times",
        ),
        (
            serde_json::json!({"operation":"forget","text":"coffee"}),
            "appears 2 times",
        ),
    ] {
        let result = service::execute_for_run(
            &f.resources.store.database,
            &f.resources.data_dir,
            &f.resources.credential_store,
            &f.resources.credentials,
            &f.resources.handles.lifecycle,
            &request,
            &run,
            "file-call",
            &arguments,
            Some(&policy),
        )
        .await;
        assert!(result.unwrap_err().to_string().contains(error));
        assert_eq!(
            crate::memory::file::read(&path).unwrap(),
            "- Likes coffee\n- Drinks coffee at noon\n"
        );
    }
    service::execute_for_run(
        &f.resources.store.database,
        &f.resources.data_dir,
        &f.resources.credential_store,
        &f.resources.credentials,
        &f.resources.handles.lifecycle,
        &request,
        &run,
        "file-call",
        &serde_json::json!({"operation":"forget","text":"Likes"}),
        Some(&policy),
    )
    .await
    .unwrap();
    assert_eq!(
        crate::memory::file::read(&path).unwrap(),
        "- Drinks coffee at noon\n"
    );
    f.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn memory_writer_rejects_a_tool_policy_changed_while_waiting() {
    let f = fixture().await;
    let policy = enabled(&f).await;
    let (run, mut request) = running(&f, "memory-policy-wait").await;
    request.memory_worker = true;
    let database = &f.resources.store.database;
    let mut writer = db_fixture::hold_writer(database).await;
    let resources = f.resources.clone();
    let chat = request.chat_id;
    let task = tokio::spawn(async move {
        service::execute_for_run(&resources.store.database, &resources.data_dir, &resources.credential_store, &resources.credentials, &resources.handles.lifecycle, &request, &run, "policy-wait", &serde_json::json!({"operation":"save","scope":"session","title":"blocked","folder":"","kind":"decision","content":"must not save"}), Some(&policy)).await
    });
    db_fixture::wait_for_writer(database).await;
    let current = crate::storage::db::queries::tool_policy_settings::load(&mut writer, "owner")
        .await
        .unwrap();
    let mut changed = current.policy;
    changed
        .rules
        .push(kanto_contracts::tools::policy::ToolRule {
            tool: "memory".into(),
            approval: kanto_contracts::tools::policy::ToolApproval::Off,
            previous_approval: None,
            projects: None,
            paths: None,
            programs: None,
            hosts: None,
        });
    crate::storage::db::queries::tool_policy_settings::save(
        &mut writer,
        "owner",
        &kanto_contracts::tools::policy::SaveToolPolicy {
            expected_revision: current.revision,
            policy: changed,
        },
    )
    .await
    .unwrap();
    writer.commit().await.unwrap();
    assert_eq!(
        task.await.unwrap().unwrap_err().to_string(),
        "Tool permissions changed before memory write."
    );
    assert!(
        settings::inspect(&f.resources.store.database, "owner", chat, "", None, 100)
            .await
            .unwrap()
            .records
            .is_empty()
    );
    let versions: i64 = sqlx::query_scalar("select count(*) from memory_versions")
        .fetch_one(f.resources.store.database.sqlite_pool().unwrap())
        .await
        .unwrap();
    assert_eq!(versions, 0);
    f.close().await;
}

#[tokio::test]
async fn actual_native_memory_tool_and_provenance_use_original_run_writer_and_exact_source() {
    let f = fixture().await;
    f.positive().await;
    let policy = enabled(&f).await;
    let (run, mut request) = running(&f, "memory-original-native").await;
    request.memory_worker = true;
    let database = &f.resources.store.database;
    let arguments = serde_json::json!({"operation":"save", "scope":"session", "title":"original 雪", "folder":"", "kind":"decision", "content":EXACT});
    let result = service::execute_for_run(
        database,
        &f.resources.data_dir,
        &f.resources.credential_store,
        &f.resources.credentials,
        &f.resources.handles.lifecycle,
        &request,
        &run,
        "original-memory-call",
        &arguments,
        Some(&policy),
    )
    .await
    .unwrap();
    assert!(!result.is_empty());
    let records = settings::inspect(database, "owner", request.chat_id, "", None, 100)
        .await
        .unwrap();
    assert_eq!(records.records.len(), 1);
    assert_eq!(records.records[0].content.as_bytes(), EXACT.as_bytes());
    assert_eq!(
        records.records[0].scope,
        kanto_contracts::memory::MemoryScope::Session
    );
    assert_eq!(records.records[0].scope_id, request.chat_id);
    let captured = capture(request.chat_id);
    settings::record_profile_for_run(
        database,
        "owner",
        &captured,
        &policy,
        &run,
        &f.resources.handles.lifecycle,
    )
    .await
    .unwrap();
    let messages = conversations::load_chat(database, request.chat_id)
        .await
        .unwrap();
    let evidence: Vec<_> = messages
        .iter()
        .filter(|m| m.role == "runtime_injection")
        .collect();
    assert_eq!(evidence.len(), 1);
    assert_eq!(evidence[0].content.as_bytes(), EXACT.as_bytes());
    assert!(evidence[0].provider_payload_json.is_none());
    assert_eq!(
        f.calls.load(Ordering::SeqCst),
        1,
        "memory writer starts no replacement inference"
    );
    f.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn provenance_writer_wait_rechecks_original_session_and_fresh_login_cannot_replace_it() {
    let f = fixture().await;
    f.positive().await;
    let policy = enabled(&f).await;
    let (run, mut request) = running(&f, "memory-original-proof-wait").await;
    request.memory_worker = true;
    let database = f.resources.store.database.clone();
    let captured = capture(request.chat_id);
    settings::record_profile_for_run(
        &database,
        "owner",
        &captured,
        &policy,
        &run,
        &f.resources.handles.lifecycle,
    )
    .await
    .unwrap();
    let before = conversations::load_chat(&database, request.chat_id)
        .await
        .unwrap();
    let mut writer = db_fixture::hold_writer(&database).await;
    let db = database.clone();
    let lifecycle = f.resources.handles.lifecycle.clone();
    let original = tokio::spawn(async move {
        settings::record_profile_for_run(&db, "owner", &captured, &policy, &run, &lifecycle).await
    });
    db_fixture::wait_for_writer(&database).await;
    original_authority::fixture_revoke_session_in(&mut writer, &f.token).await;
    writer.commit().await.unwrap();
    let fresh = f.fresh().await;
    fresh.verify().await.unwrap();
    assert!(tokio::time::timeout(Duration::from_secs(10), original)
        .await
        .unwrap()
        .unwrap()
        .is_err());
    assert_eq!(
        conversations::load_chat(&database, request.chat_id)
            .await
            .unwrap(),
        before
    );
    assert_eq!(f.calls.load(Ordering::SeqCst), 1);
    drop(fresh);
    f.close().await;
}

#[tokio::test]
async fn cancelled_original_run_or_replacement_policy_cannot_publish_memory_provenance() {
    let f = fixture().await;
    f.positive().await;
    let policy = enabled(&f).await;
    let (run, mut request) = running(&f, "memory-original-cancelled").await;
    request.memory_worker = true;
    let database = &f.resources.store.database;
    let captured = capture(request.chat_id);
    settings::record_profile_for_run(
        database,
        "owner",
        &captured,
        &policy,
        &run,
        &f.resources.handles.lifecycle,
    )
    .await
    .unwrap();
    let before = conversations::load_chat(database, request.chat_id)
        .await
        .unwrap();
    let mut replacement = policy.clone();
    replacement.settings.layers.file = !replacement.settings.layers.file;
    assert!(settings::record_profile_for_run(
        database,
        "owner",
        &captured,
        &replacement,
        &run,
        &f.resources.handles.lifecycle
    )
    .await
    .is_err());
    assert!(
        crate::runs::cancellation::request_cancellation(database, &run)
            .await
            .unwrap()
    );
    assert!(settings::record_profile_for_run(
        database,
        "owner",
        &captured,
        &policy,
        &run,
        &f.resources.handles.lifecycle
    )
    .await
    .is_err());
    assert_eq!(
        conversations::load_chat(database, request.chat_id)
            .await
            .unwrap(),
        before
    );
    assert_eq!(f.calls.load(Ordering::SeqCst), 1);
    f.close().await;
}
