//! Real Settings caller/journal, memory source and paid-job custody on a
//! disposable runtime. HTTP protocol behavior lives with the OpenAI adapter.
use super::*;
use crate::{
    memory::embedding::provider, storage::db::queries::memory::provider_embeddings as jobs,
};
use kanto_contracts::memory::ProviderEmbeddingConsent;

async fn selected(f: &Fixture) -> String {
    f.enable().await;
    let mut model = crate::storage::db::queries::providers::pools::tests::model(
        "text-embedding-3-small",
        kanto_contracts::providers::catalog::ModelProtocol::OpenAiCompatible,
    );
    model.operations = vec![kanto_contracts::providers::operations::ProviderOperation::Embeddings];
    crate::providers::adapters::openai::embeddings::capabilities(std::slice::from_mut(&mut model));
    crate::storage::db::queries::providers::pools::tests::seed_account(
        f.db(),
        "owner",
        "openai",
        "embedding-owned",
        model,
    )
    .await;
    let mut submitted = f.settings("consent-openai").await;
    let MemoryOperationIntent::Settings(v) = &mut submitted.intent else {
        panic!("settings")
    };
    let binding = ProviderEmbeddingConsent {
        provider_id: "openai".into(),
        account_id: "embedding-owned".into(),
        model_id: "text-embedding-3-small".into(),
        protocol: kanto_contracts::providers::catalog::ModelProtocol::OpenAiCompatible,
        dimensions: 2,
        consented_revision: v.value.revision + 1,
    };
    let id = provider::space_id("owner", &binding).unwrap();
    v.value.settings.embedding_descriptor = Some(id.clone());
    v.value.settings.provider_embedding = Some(binding);
    submitted.reference = reference(f.runtime.clone(), &submitted.intent).unwrap();
    let receipt = submit(&f.resources, &f.caller, &f.runtime, submitted.clone())
        .await
        .unwrap();
    assert!(receipt.matches(&submitted));
    assert!(matches!(
        receipt.outcome,
        MemoryOperationOutcome::ConfirmedSettings(_)
    ));
    id
}

#[tokio::test]
async fn consented_owned_space_cannot_be_used_by_another_principal_or_an_index_only_hit() {
    let f = Fixture::new().await;
    let space = selected(&f).await;
    let memory = f.remember().await;
    let ids = jobs::pending(f.db(), 4).await.unwrap();
    assert_eq!(ids.len(), 1);
    let (request, captured, source) = jobs::claim_job(f.db(), &ids[0]).await.unwrap().unwrap();
    assert_eq!(source.content.as_bytes(), EXACT.as_bytes());
    assert_eq!(captured.consent.dimensions, 2);
    let mut tx = f.db().write_transaction().await.unwrap();
    assert!(
        jobs::require_request_in(&mut tx, &request.id, "different-principal")
            .await
            .is_err()
    );
    let saved = settings::captured_settings(&mut tx).await.unwrap();
    assert!(
        jobs::require_settings_owner(&mut tx, "different-principal", &saved)
            .await
            .is_err()
    );
    tx.rollback().await.unwrap();
    crate::memory::vector_store::upsert(
        &f.resources.credential_store,
        &f.root,
        &space,
        2,
        &memory.id,
        memory.version,
        vec![1.0, 0.0],
    )
    .unwrap();
    assert!(
        !jobs::published(f.db(), "owner", &space, &memory.id, memory.version)
            .await
            .unwrap(),
        "An orphan vector is never a published semantic record."
    );
    let choices = provider::descriptors(
        f.db(),
        &f.root,
        f.caller.principal(),
        &f.resources.handles.lifecycle,
    )
    .await
    .unwrap();
    assert_eq!(choices.iter().filter(|d| d.provider.is_some()).count(), 1);
    assert!(choices.iter().any(|d| d.id == space && d.dimensions == 2));
    f.finish();
}

#[tokio::test]
async fn malformed_erasure_does_not_block_healthy_jobs_or_due_retries() {
    let f = Fixture::new().await;
    let space = selected(&f).await;
    let memory = f.remember().await;
    let pool = f.db().sqlite_pool().unwrap();
    // Local erasure still works if unrelated consent fields are missing.
    crate::memory::vector_store::upsert(
        &f.resources.credential_store,
        &f.root,
        &space,
        2,
        &memory.id,
        memory.version,
        vec![1.0, 0.0],
    )
    .unwrap();
    sqlx::query("update memory_embedding_spaces set binding_json=$2 where id=$1")
        .bind(&space)
        .bind(r#"{"dimensions":2}"#)
        .execute(pool)
        .await
        .unwrap();
    // Use real deletion jobs, without running the queued provider upsert.
    sqlx::query("delete from embedding_jobs where action='upsert'")
        .execute(pool)
        .await
        .unwrap();
    sqlx::query(
        "insert into memory_embedding_spaces(id,principal_id,settings_operation_id,binding_json)
         select 'bad-space',principal_id,settings_operation_id,'{' from memory_embedding_spaces where id=$1",
    )
    .bind(&space)
    .execute(pool)
    .await
    .unwrap();
    for (id, target, queued_at) in [
        ("bad", "bad-space", "2000-01-01 00:00:00"),
        ("healthy", space.as_str(), "2000-01-02 00:00:00"),
    ] {
        sqlx::query(
            "insert into embedding_jobs(id,memory_id,memory_version,embedding_space,action,updated_at)
             values($1,$2,$3,$4,'delete',$5)",
        )
        .bind(id)
        .bind(&memory.id)
        .bind(memory.version as i64)
        .bind(target)
        .bind(queued_at)
        .execute(pool)
        .await
        .unwrap();
    }
    let process = |limit| {
        provider::process_pending(
            f.db(),
            &f.root,
            &f.resources.credential_store,
            &f.resources.credentials,
            &f.resources.handles.lifecycle,
            limit,
        )
    };

    process(2).await.unwrap();
    let states: Vec<(String, String, i64)> =
        sqlx::query_as("select id,state,attempts from embedding_jobs order by id")
            .fetch_all(pool)
            .await
            .unwrap();
    assert_eq!(
        states,
        [
            ("bad".to_owned(), "pending".to_owned(), 1),
            ("healthy".to_owned(), "committed".to_owned(), 1),
        ]
    );

    assert!(crate::memory::vector_store::search(
        &f.resources.credential_store,
        &f.root,
        &space,
        2,
        vec![1.0, 0.0],
        1,
        None,
    )
    .unwrap()
    .is_empty());

    sqlx::query(
        "update embedding_jobs set state='failed',attempts=3,updated_at=$1 where id='healthy'",
    )
    .bind((now() - 7200).to_string())
    .execute(pool)
    .await
    .unwrap();
    // The malformed job is still pending and would fill this one-job batch.
    process(1).await.unwrap();
    let state: String = sqlx::query_scalar("select state from embedding_jobs where id='healthy'")
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(state, "committed");
    let attempts: i64 = sqlx::query_scalar("select attempts from embedding_jobs where id='bad'")
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(attempts, 1);
    f.finish();
}

#[tokio::test]
async fn original_consent_revoke_and_source_aba_fail_at_dispatch_and_publication() {
    for revoke in [false, true] {
        let f = Fixture::new().await;
        selected(&f).await;
        f.remember().await;
        let ids = jobs::pending(f.db(), 4).await.unwrap();
        let (request, _, _) = jobs::claim_job(f.db(), &ids[0]).await.unwrap().unwrap();
        if revoke {
            f.resources
                .store
                .identity()
                .revoke_session(&f.token)
                .await
                .unwrap();
            let newer = f.fresh().await;
            newer.verify().await.unwrap();
        } else {
            let mut tx = f.db().write_transaction().await.unwrap();
            db_fixture::project_aba_in(&mut tx, f.chat, f.a, f.b).await;
            tx.commit().await.unwrap();
        }
        let mut tx = f.db().write_transaction().await.unwrap();
        assert!(jobs::require_request_in(&mut tx, &request.id, "owner")
            .await
            .is_err());
        assert!(jobs::dispatch_in(&mut tx, &request.id, "owner")
            .await
            .is_err());
        tx.rollback().await.unwrap();
        f.finish();
    }
}

#[tokio::test]
async fn another_ordinary_turn_does_not_invalidate_a_claimed_embedding() {
    let f = Fixture::new().await;
    selected(&f).await;
    f.remember().await;
    let ids = jobs::pending(f.db(), 4).await.unwrap();
    let (request, _, _) = jobs::claim_job(f.db(), &ids[0]).await.unwrap().unwrap();
    crate::storage::db::queries::runs::submissions::fixture::insert_agent_run(
        f.db(),
        "next-memory-turn",
        f.chat,
        "{}",
    )
    .await
    .unwrap();
    let mut tx = f.db().write_transaction().await.unwrap();
    jobs::dispatch_in(&mut tx, &request.id, "owner")
        .await
        .unwrap();
    jobs::require_request_in(&mut tx, &request.id, "owner")
        .await
        .unwrap();
    jobs::settle_in(&mut tx, &request.id, "completed")
        .await
        .unwrap();
    tx.commit().await.unwrap();
    f.finish();
}

#[tokio::test]
async fn unknown_paid_job_survives_restart_and_later_settings_save_without_requeue() {
    let f = Fixture::new().await;
    selected(&f).await;
    f.remember().await;
    let ids = jobs::pending(f.db(), 4).await.unwrap();
    let (request, _, _) = jobs::claim_job(f.db(), &ids[0]).await.unwrap().unwrap();
    let mut tx = f.db().write_transaction().await.unwrap();
    jobs::dispatch_in(&mut tx, &request.id, "owner")
        .await
        .unwrap();
    tx.commit().await.unwrap();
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
    let db = &resources.store.database;
    crate::memory::embedding::recover_embedding_jobs(db)
        .await
        .unwrap();
    let mut tx = db.transaction().await.unwrap();
    assert_eq!(
        jobs::request_in(&mut tx, &request.id).await.unwrap().state,
        "unknown"
    );
    tx.rollback().await.unwrap();

    let session = resources
        .store
        .identity()
        .issue_session("owner", now())
        .await
        .unwrap();
    let caller = AuthenticatedCaller::from_session(resources.clone(), session.token)
        .await
        .unwrap();
    let mut value = settings::settings(db, "owner").await.unwrap();
    let revision = value.revision + 1;
    value.settings.layers.file = false;
    let intent = MemoryOperationIntent::Settings(SaveMemorySettings {
        operation_id: "budget-change-after-unknown".into(),
        value,
    });
    let reference = reference(runtime.clone(), &intent).unwrap();
    let result = submit(
        &resources,
        &caller,
        &runtime,
        SubmitMemoryOperation { reference, intent },
    )
    .await
    .unwrap();
    let MemoryOperationOutcome::ConfirmedSettings(saved) = result.outcome else {
        panic!("settings must advance after recovery");
    };
    assert_eq!(saved.revision, revision);
    assert_eq!(saved.settings.layers.file, false);
    assert!(jobs::pending(db, 4).await.unwrap().is_empty());
    assert!(jobs::claim_job(db, &ids[0]).await.unwrap().is_none());
    drop(caller);
    drop(resources);
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn disconnected_embedding_account_does_not_prevent_disabling_memory() {
    for mode in [MemoryLayers::OFF, MemoryLayers::FOLDER] {
        let f = Fixture::new().await;
        selected(&f).await;
        f.remember().await;
        let ids = jobs::pending(f.db(), 4).await.unwrap();
        assert_eq!(ids.len(), 1);
        sqlx::query("update provider_accounts set enabled=0 where id='embedding-owned'")
            .execute(f.db().sqlite_pool().unwrap())
            .await
            .unwrap();
        assert!(jobs::claim_job(f.db(), &ids[0]).await.unwrap().is_none());
        assert!(jobs::pending(f.db(), 4).await.unwrap().is_empty());
        let mut request = f.settings("disable-disconnected-memory").await;
        let MemoryOperationIntent::Settings(value) = &mut request.intent else {
            panic!("settings")
        };
        value.value.settings.layers = mode;
        request.reference = reference(f.runtime.clone(), &request.intent).unwrap();
        let result = submit(&f.resources, &f.caller, &f.runtime, request)
            .await
            .unwrap();
        assert!(
            matches!(result.outcome, MemoryOperationOutcome::ConfirmedSettings(saved) if saved.settings.layers == mode)
        );
        let mut enabled = f.settings("reenable-disconnected-memory").await;
        let MemoryOperationIntent::Settings(value) = &mut enabled.intent else {
            panic!("settings")
        };
        value.value.settings.layers = MemoryLayers::LEARNER;
        enabled.reference = reference(f.runtime.clone(), &enabled.intent).unwrap();
        let result = submit(&f.resources, &f.caller, &f.runtime, enabled)
            .await
            .unwrap();
        assert!(matches!(
            result.outcome,
            MemoryOperationOutcome::Refused(MemoryOperationRefusal::InvalidIntent)
        ));
        f.finish();
    }
}

#[tokio::test]
async fn forgetting_erases_provider_vectors_after_switching_to_off_or_file() {
    for mode in [MemoryLayers::OFF, MemoryLayers::FOLDER] {
        let f = Fixture::new().await;
        let space = selected(&f).await;
        let memory = f.remember().await;
        // Seed a real derived vector without making a provider request.
        crate::memory::vector_store::upsert(
            &f.resources.credential_store,
            &f.root,
            &space,
            2,
            &memory.id,
            memory.version,
            vec![1.0, 0.0],
        )
        .unwrap();
        let deletion = f.request(MemoryOperationIntent::Delete(DeleteMemory {
            chat_id: f.chat,
            id: memory.id,
            expected_version: memory.version,
            mutation_id: "forget-before-disabling".into(),
            confirmed: true,
        }));
        let receipt = submit(&f.resources, &f.caller, &f.runtime, deletion)
            .await
            .unwrap();
        assert!(matches!(
            receipt.outcome,
            MemoryOperationOutcome::ConfirmedMemory(_)
        ));
        let mut off = f.settings("disable-before-index-cleanup").await;
        let MemoryOperationIntent::Settings(value) = &mut off.intent else {
            panic!("settings");
        };
        value.value.settings.layers = mode;
        off.reference = reference(f.runtime.clone(), &off.intent).unwrap();
        submit(&f.resources, &f.caller, &f.runtime, off)
            .await
            .unwrap();
        assert!(!jobs::deletions(f.db(), 4).await.unwrap().is_empty());
        let worker = crate::memory::worker::Worker::start(&f.resources.run_context());
        tokio::time::timeout(Duration::from_secs(10), async {
            while !jobs::deletions(f.db(), 4).await.unwrap().is_empty() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("disabled memory stranded its erasure job");
        assert!(crate::memory::vector_store::search(
            &f.resources.credential_store,
            &f.root,
            &space,
            2,
            vec![1.0, 0.0],
            5,
            None,
        )
        .unwrap()
        .is_empty());
        assert!(jobs::pending(f.db(), 4).await.unwrap().is_empty());
        f.resources.handles.lifecycle.request_stop();
        assert!(worker.stop(Duration::from_secs(5)).await);
        assert!(f
            .resources
            .shutdown_owned_work(Duration::from_secs(5))
            .await
            .clean());
        f.finish();
    }
}
