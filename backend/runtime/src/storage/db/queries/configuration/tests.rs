use super::*;

async fn database() -> Database {
    let database = Database::connect("sqlite::memory:").await.unwrap();
    create_table(&database).await.unwrap();
    database
}

#[tokio::test]
async fn bootstrap_never_overwrites_a_live_document() {
    let database = database().await;
    assert!(!exists(&database).await.unwrap());
    insert_if_absent(&database, "{\"revision\":1}")
        .await
        .unwrap();
    insert_if_absent(&database, "{\"revision\":9}")
        .await
        .unwrap();
    assert!(exists(&database).await.unwrap());
    assert_eq!(
        load(&database).await.unwrap(),
        (1, "{\"revision\":1}".into())
    );
    create_table(&database).await.unwrap();
}

#[tokio::test]
async fn save_is_compare_and_swap_on_the_revision() {
    let database = database().await;
    insert_if_absent(&database, "{\"revision\":1}")
        .await
        .unwrap();
    assert_eq!(save(&database, 2, "{\"revision\":2}", 9).await.unwrap(), 0);
    assert_eq!(
        load(&database).await.unwrap(),
        (1, "{\"revision\":1}".into())
    );
    assert_eq!(save(&database, 2, "{\"revision\":2}", 1).await.unwrap(), 1);
    assert_eq!(
        load(&database).await.unwrap(),
        (2, "{\"revision\":2}".into())
    );
    assert_eq!(save(&database, 3, "{\"revision\":3}", 1).await.unwrap(), 0);
}

#[tokio::test]
async fn composer_stick_migration_upgrades_existing_preferences_table() {
    let pool = sqlx::SqlitePool::connect("sqlite::memory:").await.unwrap();
    sqlx::query("create table canonical_schema_migrations (version bigint primary key, name text not null, applied_at bigint not null)")
            .execute(&pool)
            .await
            .unwrap();
    sqlx::query("insert into canonical_schema_migrations(version,name,applied_at) values (2,'app_preferences',0)")
            .execute(&pool)
            .await
            .unwrap();
    sqlx::query("create table app_preferences (id integer primary key check(id=1), display_name text not null default '', custom_instructions text not null default '', composer_motion integer not null default 1, updated_at text not null default current_timestamp)")
            .execute(&pool)
            .await
            .unwrap();
    sqlx::query("insert into app_preferences(id) values (1)")
        .execute(&pool)
        .await
        .unwrap();
    let database = Database::from_sqlite_pool(pool);

    crate::storage::db::queries::configuration::migrate_composer_stick_to_bottom(&database)
        .await
        .unwrap();
    crate::storage::db::queries::configuration::migrate_composer_stick_to_bottom(&database)
        .await
        .unwrap();

    let pool = database.sqlite_pool().expect("sqlite fixture");
    let stick_to_bottom: bool =
        sqlx::query_scalar("select composer_stick_to_bottom from app_preferences where id=1")
            .fetch_one(pool)
            .await
            .unwrap();
    assert!(!stick_to_bottom);
}
