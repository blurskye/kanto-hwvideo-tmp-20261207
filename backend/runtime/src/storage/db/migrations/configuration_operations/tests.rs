use super::*;
#[tokio::test]
async fn foreign_second_version_refuses_before_schema_and_rerun_preserves_unrelated_exact_bytes() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    sqlx::query("create table canonical_schema_migrations(version bigint primary key,name text not null,applied_at bigint not null)").execute(db.pool()).await.unwrap();
    sqlx::query("create table users(id text primary key)")
        .execute(db.pool())
        .await
        .unwrap();
    sqlx::query("create table unrelated(id bigint primary key,text text not null)")
        .execute(db.pool())
        .await
        .unwrap();
    let exact = "disabled pin 👩‍💻 e\u{301}\r\n\r▎\n";
    sqlx::query("insert into unrelated values(1,$1)")
        .bind(exact)
        .execute(db.pool())
        .await
        .unwrap();
    sqlx::query("insert into canonical_schema_migrations values($1,'foreign',0)")
        .bind(INDEX)
        .execute(db.pool())
        .await
        .unwrap();
    assert!(migrate(&db).await.is_err());
    let exists: bool = sqlx::query_scalar(
        "select exists(select 1 from sqlite_master where name='configuration_original_operations')",
    )
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert!(!exists);
    sqlx::query("delete from canonical_schema_migrations where version=$1")
        .bind(INDEX)
        .execute(db.pool())
        .await
        .unwrap();
    migrate(&db).await.unwrap();
    migrate(&db).await.unwrap();
    let versions: i64 = sqlx::query_scalar(
        "select count(*) from canonical_schema_migrations where version in ($1,$2)",
    )
    .bind(SCHEMA)
    .bind(INDEX)
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(versions, 2);
    let kept: String = sqlx::query_scalar("select text from unrelated where id=1")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(kept.as_bytes(), exact.as_bytes());
}
