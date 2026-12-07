//! Low-level disposable SQL fixture and exact SAME writer rollback probes.
use super::*;
use crate::storage::db::{queries::configuration as config, Database};
use kanto_contracts::configuration::Configuration;

pub(crate) async fn count_writes(database: &Database) {
    sqlx::query("create table fixture_configuration_write_count(n bigint not null)")
        .execute(database.pool())
        .await
        .unwrap();
    sqlx::query("insert into fixture_configuration_write_count values(0)")
        .execute(database.pool())
        .await
        .unwrap();
    sqlx::query("create trigger fixture_configuration_write_counter after update on machine_configuration begin update fixture_configuration_write_count set n=n+1; end").execute(database.pool()).await.unwrap();
}
pub(crate) async fn counts(database: &Database) -> (i64, i64) {
    let rows = sqlx::query_scalar("select count(*) from configuration_original_operations")
        .fetch_one(database.pool())
        .await
        .unwrap();
    let writes = sqlx::query_scalar("select n from fixture_configuration_write_count")
        .fetch_one(database.pool())
        .await
        .unwrap();
    (rows, writes)
}
#[tokio::test]
async fn staged_original_receipt_and_configuration_cas_rollback_together() {
    let database = Database::connect("sqlite::memory:").await.unwrap();
    sqlx::query("create table canonical_schema_migrations(version bigint primary key,name text not null,applied_at bigint not null)").execute(database.pool()).await.unwrap();
    sqlx::query("create table users(id text primary key,enabled bool not null,role text not null)")
        .execute(database.pool())
        .await
        .unwrap();
    sqlx::query("insert into users values('owner',true,'admin')")
        .execute(database.pool())
        .await
        .unwrap();
    config::create_table(&database).await.unwrap();
    crate::storage::db::migrations::configuration_operations::migrate(&database)
        .await
        .unwrap();
    let initial = Configuration {
        revision: 1,
        machine_name: Some("Kept".into()),
        ..Default::default()
    };
    let payload = serde_json::to_string(&initial).unwrap();
    config::insert_if_absent(&database, &payload).await.unwrap();
    count_writes(&database).await;
    let reference = ConfigurationOperationReference {
        runtime_id: "a".repeat(32),
        nonce: "b".repeat(64),
        fingerprint: "c".repeat(64),
    };
    let submitted = SubmitConfigurationOperation {
        reference: reference.clone(),
        configuration: initial.clone(),
    };
    let mut saved = initial.clone();
    saved.revision = 2;
    let status = ConfigurationOperationStatus::Accepted(ConfigurationOperationReceipt {
        reference: reference.clone(),
        expected_revision: 1,
        configuration: saved.clone(),
    });
    for explicit in [true, false] {
        let mut tx = database.write_transaction().await.unwrap();
        assert_eq!(
            config::save_in(&mut tx, 2, &serde_json::to_string(&saved).unwrap(), 1)
                .await
                .unwrap(),
            1
        );
        record(&mut tx, "owner", &submitted, &status).await.unwrap();
        assert!(
            find(&mut tx, "owner", &reference)
                .await
                .unwrap()
                .unwrap()
                .status
                == status
        );
        assert!(find(&mut tx, "other-owner", &reference)
            .await
            .unwrap()
            .is_none());
        if explicit {
            tx.rollback().await.unwrap();
        } else {
            drop(tx);
        }
        assert_eq!(counts(&database).await, (0, 0));
        assert_eq!(config::load(&database).await.unwrap(), (1, payload.clone()));
    }
}

#[tokio::test]
async fn settled_saves_past_the_retention_window_are_dropped_when_a_save_is_recorded() {
    let database = Database::connect("sqlite::memory:").await.unwrap();
    sqlx::query("create table canonical_schema_migrations(version bigint primary key,name text not null,applied_at bigint not null)").execute(database.pool()).await.unwrap();
    sqlx::query("create table users(id text primary key,enabled bool not null,role text not null)")
        .execute(database.pool())
        .await
        .unwrap();
    sqlx::query("insert into users values('owner',true,'admin')")
        .execute(database.pool())
        .await
        .unwrap();
    crate::storage::db::migrations::configuration_operations::migrate(&database)
        .await
        .unwrap();
    sqlx::query("insert into configuration_original_operations(runtime_id,principal_id,nonce,fingerprint,expected_revision,outcome,recorded_at) values($1,'owner',$2,$3,1,'{}',1)")
        .bind("a".repeat(32))
        .bind("d".repeat(64))
        .bind("e".repeat(64))
        .execute(database.pool())
        .await
        .unwrap();
    let configuration = Configuration {
        revision: 1,
        ..Default::default()
    };
    let reference = ConfigurationOperationReference {
        runtime_id: "a".repeat(32),
        nonce: "b".repeat(64),
        fingerprint: "c".repeat(64),
    };
    let submitted = SubmitConfigurationOperation {
        reference: reference.clone(),
        configuration: configuration.clone(),
    };
    let mut accepted = configuration.clone();
    accepted.revision = 2;
    let status = ConfigurationOperationStatus::Accepted(ConfigurationOperationReceipt {
        reference: reference.clone(),
        expected_revision: 1,
        configuration: accepted,
    });
    let mut tx = database.write_transaction().await.unwrap();
    record(&mut tx, "owner", &submitted, &status).await.unwrap();
    tx.commit().await.unwrap();
    let old: i64 =
        sqlx::query_scalar("select count(*) from configuration_original_operations where nonce=$1")
            .bind("d".repeat(64))
            .fetch_one(database.pool())
            .await
            .unwrap();
    assert_eq!(old, 0);
}
