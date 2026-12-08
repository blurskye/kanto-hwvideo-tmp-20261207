use super::*;
use crate::{
    memory::{embedding, vector_store},
    resources::RuntimeResources,
    storage::{db::queries::memory as queries, installed::DurableStore},
};
use kanto_contracts::memory::MemorySettingsSnapshot;
use kanto_contracts::memory::{
    MemoryKind, MemoryLayers, MemoryLifecycle, MemoryScope, MemorySettings, StoredMemory,
};

async fn fixture(enabled: bool) -> RuntimeResources {
    let root = std::env::temp_dir().join(format!("kanto-memory-worker-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let store = DurableStore::connect("sqlite::memory:").await.unwrap();
    let resources = RuntimeResources::from_store(store, &root).unwrap();
    settings(&resources, enabled).await;
    resources
}
async fn settings(resources: &RuntimeResources, enabled: bool) {
    let mode = if enabled {
        MemoryLayers::LEARNER
    } else {
        MemoryLayers::OFF
    };
    save_settings(resources, mode, Some(embedding::LOCAL_MINILM_ID)).await;
}
// Saves the memory settings through the same revision-checked writer the runtime uses.
async fn save_settings(resources: &RuntimeResources, mode: MemoryLayers, descriptor: Option<&str>) {
    let mut tx = resources.store.database.write_transaction().await.unwrap();
    let revision = crate::storage::db::queries::settings_context_memory::captured_settings(&mut tx)
        .await
        .unwrap()
        .revision;
    crate::storage::db::queries::settings_context_memory::save_settings_in(
        &mut tx,
        &MemorySettingsSnapshot {
            revision,
            settings: MemorySettings {
                layers: mode,
                embedding_descriptor: descriptor.map(str::to_owned),
                ..Default::default()
            },
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
}
async fn queue(resources: &RuntimeResources, id: &str, version: u64, lifecycle: MemoryLifecycle) {
    let memory = StoredMemory {
        id: id.into(),
        version,
        scope: MemoryScope::Session,
        scope_id: 7,
        title: "Local memory".into(),
        owner_id: String::new(),
        folder: String::new(),
        kind: MemoryKind::Fact,
        when: None,
        content: "Remember the quiet Japanese garden 日本語".into(),
        pinned: false,
        lifecycle,
        provenance: "explicit test capture".into(),
        sources: vec![],
        desired_embedding_space: Some(embedding::LOCAL_MINILM_ID.into()),
        updated_at: String::new(),
    };
    let mutation = format!("{id}:{version}");
    let mut tx = resources.store.database.write_transaction().await.unwrap();
    queries::persist_memory_in(&mut tx, &memory, &mutation, &mutation)
        .await
        .unwrap();
    tx.commit().await.unwrap();
}
async fn state(
    resources: &RuntimeResources,
    id: &str,
    version: u64,
) -> (String, i64, Option<String>) {
    sqlx::query_as("select state,attempts,vector_generation from embedding_jobs where memory_id=$1 and memory_version=$2")
        .bind(id)
        .bind(version as i64)
        .fetch_one(resources.store.database.sqlite_pool().unwrap())
        .await
        .unwrap()
}
async fn wait_for_erasure(resources: &RuntimeResources, id: &str, version: u64) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while state(resources, id, version).await.0 != "committed" {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("unready indexing or disabled memory stranded erasure");
}
async fn stop(resources: &RuntimeResources, worker: Worker) {
    resources.handles.lifecycle.request_stop();
    assert!(worker.stop(Duration::from_secs(5)).await);
    assert!(resources
        .shutdown_owned_work(Duration::from_secs(5))
        .await
        .clean());
}

#[tokio::test]
async fn erasure_runs_in_off_file_and_with_a_full_batch_of_unready_upserts() {
    for mode in [
        MemoryLayers::OFF,
        MemoryLayers::FOLDER,
        MemoryLayers::LEARNER,
    ] {
        let resources = fixture(true).await;
        for n in 0..BATCH_SIZE {
            queue(
                &resources,
                &format!("unready-{n}"),
                1,
                MemoryLifecycle::Active,
            )
            .await;
        }
        queue(&resources, "forgotten", 1, MemoryLifecycle::Active).await;
        vector_store::upsert(
            &resources.credential_store,
            &resources.data_dir,
            embedding::LOCAL_MINILM_ID,
            embedding::LOCAL_MINILM_DIMENSIONS,
            "forgotten",
            1,
            vec![1.0; embedding::LOCAL_MINILM_DIMENSIONS],
        )
        .unwrap();
        queue(&resources, "forgotten", 2, MemoryLifecycle::Deleted).await;
        // Equal timestamps can sort the delete ahead of the old reindex job.
        sqlx::query("update embedding_jobs set created_at='1'")
            .execute(resources.store.database.sqlite_pool().unwrap())
            .await
            .unwrap();
        save_settings(&resources, mode, Some(embedding::LOCAL_MINILM_ID)).await;
        let worker = Worker::start(&resources.run_context());
        wait_for_erasure(&resources, "forgotten", 2).await;
        stop(&resources, worker).await;
        assert!(!resources.data_dir.join("embedding-models").exists());
        assert!(vector_store::search(
            &resources.credential_store,
            &resources.data_dir,
            embedding::LOCAL_MINILM_ID,
            embedding::LOCAL_MINILM_DIMENSIONS,
            vec![1.0; embedding::LOCAL_MINILM_DIMENSIONS],
            5,
            None,
        )
        .unwrap()
        .is_empty());
        assert!(
            !queries::lease_embedding_job(
                &resources.store.database,
                &format!("emb_forgotten_1_upsert_{}", embedding::LOCAL_MINILM_ID)
            )
            .await
            .unwrap(),
            "historical upserts must never recreate the erased vector"
        );
        assert!(
            queries::pending_embedding_jobs(&resources.store.database, "upsert", 100)
                .await
                .unwrap()
                .iter()
                .all(|job| job.memory_id != "forgotten")
        );
        std::fs::remove_dir_all(&resources.data_dir).unwrap();
    }
}

#[tokio::test]
async fn enabling_memory_without_a_model_keeps_jobs_pending_and_shutdown_stops_the_loop() {
    let resources = fixture(false).await;
    queue(&resources, "missing-model", 1, MemoryLifecycle::Active).await;
    queue(&resources, "off-erasure", 1, MemoryLifecycle::Deleted).await;
    let worker = Worker::start(&resources.run_context());
    wait_for_erasure(&resources, "off-erasure", 1).await;
    assert_eq!(
        state(&resources, "missing-model", 1).await,
        ("pending".into(), 0, None)
    );

    settings(&resources, true).await;
    queue(&resources, "direct-erasure", 1, MemoryLifecycle::Deleted).await;
    wait_for_erasure(&resources, "direct-erasure", 1).await;
    assert_eq!(
        state(&resources, "missing-model", 1).await,
        ("pending".into(), 0, None)
    );

    stop(&resources, worker).await;
    queue(&resources, "after-stop", 1, MemoryLifecycle::Deleted).await;
    assert_eq!(
        state(&resources, "after-stop", 1).await,
        ("pending".into(), 0, None)
    );
    std::fs::remove_dir_all(&resources.data_dir).unwrap();
}
