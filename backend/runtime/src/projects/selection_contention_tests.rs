use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_selections_and_background_writes_serialize() {
    let root = std::env::temp_dir().join(format!("kanto-selection-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    let url = format!("sqlite://{}", root.join("state.db").display());
    let store = DurableStore::connect(&url).await.unwrap();
    store.migrate().await.unwrap();
    let owner = principal(&store, "owner").await;
    let path = root.join("project");
    std::fs::create_dir(&path).unwrap();
    let directory = Projects::new(store.database.clone())
        .register(&owner, path.to_str().unwrap())
        .await
        .unwrap();
    let chat = store.create_chat("Background output").await.unwrap();
    let select_project = || {
        select(
            &store.database,
            &owner,
            ProjectTarget::Registered(directory.id.clone()),
            Some(chat),
        )
    };
    let writes = async {
        for _ in 0..20 {
            let mut tx = store.database.sqlite_pool().unwrap().begin().await.unwrap();
            sqlx::query(
                "insert into messages(chat_id,role,content) values($1,'assistant','stream')",
            )
            .bind(chat)
            .execute(&mut *tx)
            .await
            .unwrap();
            tokio::task::yield_now().await;
            tx.commit().await.unwrap();
        }
    };
    let (first, second, ()) = tokio::join!(select_project(), select_project(), writes);
    let first = first.unwrap();
    assert_eq!(first, second.unwrap());
    assert_eq!(list(&store.database, &owner).await.unwrap().len(), 1);
    assert_eq!(
        store.list_chats().await.unwrap()[0].project_id,
        Some(first.record.unwrap().id)
    );
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}
