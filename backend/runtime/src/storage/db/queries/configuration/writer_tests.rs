//! Disposable writer/epoch probes for the configuration owner. These fixtures
//! mutate real issued identity rows; they do not mint Principal/caller authority.
use super::*;

pub(crate) async fn revoke_session_in(tx: &mut Transaction<'_>, token: &str, restore: bool) {
    let hash = crate::identity::token_hash(token);
    let original: (String, i64, i64) = sqlx::query_as(
        "select user_id,expires_at,created_at from auth_sessions where token_hash=$1",
    )
    .bind(&hash)
    .fetch_one(&mut **tx.transaction_mut())
    .await
    .unwrap();
    let changed = sqlx::query("delete from auth_sessions where token_hash=$1")
        .bind(&hash)
        .execute(&mut **tx.transaction_mut())
        .await
        .unwrap()
        .rows_affected();
    assert_eq!(changed, 1);
    if restore {
        // Deliberate exact row A-B-A probes the canonical tombstoned epoch.
        // The token was really issued/authenticated before this adversarial restore.
        sqlx::query("insert into auth_sessions(token_hash,user_id,expires_at,created_at) values($1,$2,$3,$4)")
            .bind(hash).bind(original.0).bind(original.1).bind(original.2)
            .execute(&mut **tx.transaction_mut()).await.unwrap();
    }
}

pub(crate) async fn role_in(tx: &mut Transaction<'_>, principal: &str, role: &str) {
    assert_eq!(
        sqlx::query("update users set role=$1 where id=$2")
            .bind(role)
            .bind(principal)
            .execute(&mut **tx.transaction_mut())
            .await
            .unwrap()
            .rows_affected(),
        1
    );
}

pub(crate) async fn enabled_in(tx: &mut Transaction<'_>, principal: &str, enabled: bool) {
    assert_eq!(
        sqlx::query("update users set enabled=$1 where id=$2")
            .bind(enabled)
            .bind(principal)
            .execute(&mut **tx.transaction_mut())
            .await
            .unwrap()
            .rows_affected(),
        1
    );
}

pub(crate) async fn device_enabled_in(tx: &mut Transaction<'_>, device: &str, enabled: bool) {
    assert_eq!(
        sqlx::query("update iroh_devices set enabled=$1 where id=$2")
            .bind(enabled)
            .bind(device)
            .execute(&mut **tx.transaction_mut())
            .await
            .unwrap()
            .rows_affected(),
        1
    );
}

pub(crate) async fn device_revoke_in(tx: &mut Transaction<'_>, device: &str) {
    assert_eq!(
        sqlx::query("update iroh_devices set revoked_at=1 where id=$1")
            .bind(device)
            .execute(&mut **tx.transaction_mut())
            .await
            .unwrap()
            .rows_affected(),
        1
    );
}

#[tokio::test]
async fn staged_cas_uses_same_writer_and_explicit_or_dropped_rollback_preserves_raw_payload() {
    let database = Database::connect("sqlite::memory:").await.unwrap();
    create_table(&database).await.unwrap();
    let initial = kanto_contracts::configuration::Configuration {
        revision: 1,
        machine_name: Some("Exact machine".into()),
        preferences: AppPreferences {
            prompts: {
                let mut prompts = kanto_contracts::prompts::PromptSettings::default();
                prompts.set_personal_text(
                    kanto_contracts::configuration::SISYPHUS_AGENT_ID,
                    " 日本 e\u{301}\r\n\r\n末\n".into(),
                );
                prompts
            },
            ..Default::default()
        },
        ..Default::default()
    };
    let payload = serde_json::to_string(&initial).unwrap();
    insert_if_absent(&database, &payload).await.unwrap();
    let original = load(&database).await.unwrap();
    let mut next = initial.clone();
    next.revision = 2;
    next.preferences.display_name = "changed".into();
    let encoded = serde_json::to_string(&next).unwrap();
    for explicit in [false, true] {
        let mut tx = database.write_transaction().await.unwrap();
        assert_eq!(load_configuration_in(&mut tx).await.unwrap(), initial);
        assert_eq!(save_in(&mut tx, 2, &encoded, 1).await.unwrap(), 1);
        assert_eq!(load_configuration_in(&mut tx).await.unwrap(), next);
        // No second publication may consume the same expected revision.
        assert_eq!(save_in(&mut tx, 3, "must-not-commit", 1).await.unwrap(), 0);
        if explicit {
            tx.rollback().await.unwrap();
        } else {
            drop(tx);
        }
        assert_eq!(load(&database).await.unwrap(), original);
    }
    let mut tx = database.write_transaction().await.unwrap();
    assert_eq!(save_in(&mut tx, 2, &encoded, 1).await.unwrap(), 1);
    tx.commit().await.unwrap();
    assert_eq!(load(&database).await.unwrap(), (2, encoded));
    assert_eq!(load_configuration(&database).await.unwrap(), next);
}
