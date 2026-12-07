//! Machine enrollment storage: pairing invitations, paired device records and
//! the atomic first-owner-over-Iroh bootstrap. Pairing proof, principal checks
//! and device policy stay with the machines domain owner; this module only
//! performs explicit scoped reads/writes and returns typed records.

use crate::{
    machines::{IrohDevice, IrohInvitation},
    storage::db::{migrations::bookkeeping, Database, Transaction},
};
use std::time::Duration;

type InvitationRow = (
    String,
    String,
    String,
    Option<String>,
    i64,
    Option<i64>,
    Option<String>,
    Option<String>,
    i64,
);
type DeviceRow = (
    String,
    String,
    String,
    String,
    String,
    bool,
    i64,
    i64,
    Option<i64>,
);

fn decode_invitation(row: InvitationRow) -> IrohInvitation {
    IrohInvitation {
        id: row.0,
        secret_hash: row.1,
        purpose: row.2,
        target_user_id: row.3,
        expires_at: row.4,
        consumed_at: row.5,
        consumed_by_endpoint_id: row.6,
        created_by_user_id: row.7,
        created_at: row.8,
    }
}

fn decode_device(row: DeviceRow) -> IrohDevice {
    IrohDevice {
        id: row.0,
        endpoint_id: row.1,
        user_id: row.2,
        device_name: row.3,
        auth_secret_hash: row.4,
        enabled: row.5,
        created_at: row.6,
        last_seen_at: row.7,
        revoked_at: row.8,
    }
}

/// Actual opaque device identity plus its canonical tombstoned epoch. Equal
/// final device bytes after disable/re-enable are not the captured authority.
/// Protected hash is comparison-only and never leaves this query in a result.
pub(crate) async fn device_epoch(
    tx: &mut crate::storage::db::Transaction<'_>,
    principal: &str,
    device: &str,
    endpoint: &str,
    secret_hash: &str,
) -> anyhow::Result<i64> {
    sqlx::query_scalar("select e.epoch from iroh_devices d join connector_authority_epochs e on e.kind='device' and e.id=d.id join users u on u.id=d.user_id where d.id=$1 and d.endpoint_id=$2 and d.auth_secret_hash=$3 and d.user_id=$4 and d.enabled=1 and d.revoked_at is null and u.enabled=1 and u.role='admin'")
        .bind(device).bind(endpoint).bind(secret_hash).bind(principal).fetch_optional(&mut **tx.transaction_mut()).await?
        .ok_or_else(|| super::credentials::named::Denied::Authority.into())
}

#[cfg(test)]
pub(crate) async fn fixture_device_enabled(database: &Database, device: &str, enabled: bool) {
    sqlx::query("update iroh_devices set enabled=$1 where id=$2")
        .bind(enabled)
        .bind(device)
        .execute(database.pool())
        .await
        .unwrap();
}

pub async fn migrate(database: &Database) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    for sql in [
        "create table if not exists iroh_invitations (id text primary key, secret_hash text not null, purpose text not null, target_user_id text, expires_at bigint not null, consumed_at bigint, consumed_by_endpoint_id text, created_by_user_id text, created_at bigint not null)",
        "create table if not exists iroh_devices (id text primary key, endpoint_id text not null unique, user_id text not null, device_name text not null, auth_secret_hash text not null, enabled boolean not null default true, created_at bigint not null, last_seen_at bigint not null, revoked_at bigint, last_revoked_at bigint)",
    ] {
        sqlx::query(sql).execute(&mut **tx.transaction_mut()).await?;
    }
    bookkeeping::add_column(
        &mut tx,
        "iroh_devices",
        "last_revoked_at",
        "alter table iroh_devices add column last_revoked_at bigint",
    )
    .await?;
    sqlx::query("update iroh_devices set last_revoked_at=revoked_at where last_revoked_at is null and revoked_at is not null")
        .execute(&mut **tx.transaction_mut())
        .await?;
    tx.commit().await
}

pub(crate) async fn create_invitation(
    tx: &mut Transaction<'_>,
    invitation: &IrohInvitation,
) -> anyhow::Result<()> {
    let sql = "insert into iroh_invitations (id,secret_hash,purpose,target_user_id,expires_at,consumed_at,consumed_by_endpoint_id,created_by_user_id,created_at) values ($1,$2,$3,$4,$5,$6,$7,$8,$9)";
    sqlx::query("delete from iroh_invitations where expires_at<=$1")
        .bind(invitation.created_at)
        .execute(&mut **tx.transaction_mut())
        .await?;
    sqlx::query(sql)
        .bind(&invitation.id)
        .bind(&invitation.secret_hash)
        .bind(&invitation.purpose)
        .bind(&invitation.target_user_id)
        .bind(invitation.expires_at)
        .bind(invitation.consumed_at)
        .bind(&invitation.consumed_by_endpoint_id)
        .bind(&invitation.created_by_user_id)
        .bind(invitation.created_at)
        .execute(&mut **tx.transaction_mut())
        .await?;
    Ok(())
}

pub async fn invitation(database: &Database, id: &str) -> anyhow::Result<Option<IrohInvitation>> {
    let sql = "select id,secret_hash,purpose,target_user_id,expires_at,consumed_at,consumed_by_endpoint_id,created_by_user_id,created_at from iroh_invitations where id=$1";
    let row: Option<InvitationRow> = {
        let pool = database.pool();
        sqlx::query_as(sql).bind(id).fetch_optional(pool).await?
    };
    Ok(row.map(decode_invitation))
}

/// Consume one pairing invitation and insert its device in a single transaction.
/// Returns the target user id; the domain re-authenticates the saved proof after
/// commit so a lost response can recover without reusing the invitation.
pub(crate) async fn consume_pairing_invitation(
    database: &Database,
    invitation_id: &str,
    invitation_secret_hash: &str,
    endpoint_id: &str,
    device_id: &str,
    device_name: &str,
    device_secret_hash: &str,
) -> anyhow::Result<String> {
    let claim = "update iroh_invitations set consumed_at=$1,consumed_by_endpoint_id=$2 where id=$3 and secret_hash=$4 and purpose='pair_device' and consumed_at is null and expires_at>$1 and created_by_user_id=target_user_id and exists(select 1 from users where users.id=iroh_invitations.target_user_id and users.enabled=true and users.role='admin') and not exists(select 1 from iroh_devices where endpoint_id=$2 and last_revoked_at>=iroh_invitations.created_at) returning target_user_id";
    // A fresh owner invitation authorizes replacing this endpoint's enrollment,
    // including when the client forgot its still-enabled proof.
    let insert = "insert into iroh_devices (id,endpoint_id,user_id,device_name,auth_secret_hash,enabled,created_at,last_seen_at,revoked_at) values ($1,$2,$3,$4,$5,true,$6,$6,null) on conflict(endpoint_id) do update set id=excluded.id,user_id=excluded.user_id,device_name=excluded.device_name,auth_secret_hash=excluded.auth_secret_hash,enabled=true,created_at=excluded.created_at,last_seen_at=excluded.last_seen_at,revoked_at=null";
    let mut tx = database.write_transaction().await?;
    let now = i64::try_from(crate::storage::unix_timestamp()?)?;
    let connection = &mut **tx.transaction_mut();
    let user_id: String = sqlx::query_scalar(claim)
        .bind(now)
        .bind(endpoint_id)
        .bind(invitation_id)
        .bind(invitation_secret_hash)
        .fetch_optional(&mut *connection)
        .await?
        .ok_or_else(|| anyhow::anyhow!("Invitation is invalid, expired, used, or revoked."))?;
    let enrolled = sqlx::query(insert)
        .bind(device_id)
        .bind(endpoint_id)
        .bind(&user_id)
        .bind(device_name)
        .bind(device_secret_hash)
        .bind(now)
        .execute(&mut *connection)
        .await?
        .rows_affected();
    anyhow::ensure!(enrolled == 1, "This device is already paired.");
    tx.commit().await?;
    Ok(user_id)
}

/// An in-memory code claim has already been consumed. Recheck the target
/// and revocation in the same writer as enrollment; never replace an active
/// machine using a short code.
pub(crate) async fn enroll_setup_code_device(
    database: &Database,
    owner: &str,
    endpoint: &str,
    device: &str,
    name: &str,
    secret_hash: &str,
    issued_at: i64,
    expires_at: i64,
    deadline: std::time::Instant,
) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    let now = i64::try_from(crate::storage::unix_timestamp()?)?;
    anyhow::ensure!(
        now < expires_at && std::time::Instant::now() < deadline,
        "Setup code expired."
    );
    let inserted = sqlx::query(
        "insert into iroh_devices (id,endpoint_id,user_id,device_name,auth_secret_hash,enabled,created_at,last_seen_at,revoked_at)
         select $1,$2,$3,$4,$5,true,$6,$6,null
         where exists(select 1 from users where id=$3 and enabled=true and role='admin')
         on conflict(endpoint_id) do update set id=excluded.id,user_id=excluded.user_id,
           device_name=excluded.device_name,auth_secret_hash=excluded.auth_secret_hash,
           enabled=true,created_at=excluded.created_at,last_seen_at=excluded.last_seen_at,revoked_at=null
         where iroh_devices.user_id=$3 and not iroh_devices.enabled and iroh_devices.last_revoked_at<$7"
    ).bind(device).bind(endpoint).bind(owner).bind(name).bind(secret_hash).bind(now).bind(issued_at)
        .execute(&mut **tx.transaction_mut()).await?.rows_affected();
    anyhow::ensure!(inserted == 1, "Setup code enrollment was rejected.");
    tx.commit().await
}

async fn consume_bootstrap_invitation(
    tx: &mut Transaction<'_>,
    invitation_id: &str,
    secret_hash: &str,
    endpoint_id: &str,
    now: i64,
) -> anyhow::Result<()> {
    let claimed = sqlx::query("update iroh_invitations set consumed_at=$1,consumed_by_endpoint_id=$2 where id=$3 and secret_hash=$4 and purpose='bootstrap_owner' and consumed_at is null and expires_at > $1")
        .bind(now).bind(endpoint_id).bind(invitation_id).bind(secret_hash)
        .execute(&mut **tx.transaction_mut()).await?.rows_affected();
    anyhow::ensure!(
        claimed == 1,
        "the invitation is invalid, expired, or already used"
    );
    Ok(())
}

/// First-owner bootstrap over Iroh: one transaction consumes the invitation,
/// claims setup, creates the administrator and inserts the device.
pub async fn claim_initial_admin_via_iroh(
    database: &Database,
    invitation_id: &str,
    secret_hash: &str,
    endpoint_id: &str,
    device: &IrohDevice,
    username: &str,
    password_hash: &str,
) -> anyhow::Result<()> {
    let device_insert = "insert into iroh_devices (id,endpoint_id,user_id,device_name,auth_secret_hash,enabled,created_at,last_seen_at,revoked_at) values ($1,$2,$3,$4,$5,true,$6,$6,null)";
    let mut tx = database.write_transaction().await?;
    let now = i64::try_from(crate::storage::unix_timestamp()?)?;
    consume_bootstrap_invitation(&mut tx, invitation_id, secret_hash, endpoint_id, now).await?;
    super::identity::create_first_owner_in(
        &mut tx,
        &device.user_id,
        username,
        Some(password_hash),
        now,
    )
    .await?;
    sqlx::query(device_insert)
        .bind(&device.id)
        .bind(&device.endpoint_id)
        .bind(&device.user_id)
        .bind(&device.device_name)
        .bind(&device.auth_secret_hash)
        .bind(now)
        .execute(&mut **tx.transaction_mut())
        .await?;
    tx.commit().await?;
    Ok(())
}

pub async fn list_devices(database: &Database) -> anyhow::Result<Vec<IrohDevice>> {
    let sql = "select id,endpoint_id,user_id,device_name,auth_secret_hash,enabled,created_at,last_seen_at,revoked_at from iroh_devices order by created_at";
    let rows: Vec<DeviceRow> = {
        let pool = database.pool();
        sqlx::query_as(sql).fetch_all(pool).await?
    };
    Ok(rows.into_iter().map(decode_device).collect())
}

pub async fn device(database: &Database, id: &str) -> anyhow::Result<Option<IrohDevice>> {
    let sql = "select id,endpoint_id,user_id,device_name,auth_secret_hash,enabled,created_at,last_seen_at,revoked_at from iroh_devices where id=$1";
    let row: Option<DeviceRow> = {
        let pool = database.pool();
        sqlx::query_as(sql).bind(id).fetch_optional(pool).await?
    };
    Ok(row.map(decode_device))
}

/// The device proof and enabled account role are read from one snapshot.
pub(crate) async fn active_device(
    database: &Database,
    device_id: &str,
    endpoint_id: &str,
) -> anyhow::Result<Option<(String, String, String, i64)>> {
    let sql = "select d.user_id,u.role,d.auth_secret_hash,d.last_seen_at from iroh_devices d join users u on u.id=d.user_id where d.id=$1 and d.endpoint_id=$2 and d.enabled=true and d.revoked_at is null and u.enabled=true";
    Ok(sqlx::query_as(sql)
        .bind(device_id)
        .bind(endpoint_id)
        .fetch_optional(database.pool())
        .await?)
}

pub(crate) async fn record_last_seen(database: &Database, id: &str, now: i64, cutoff: i64) {
    // Skip instead of queuing behind a real mutation or waiting for a connection.
    let Ok(_writer) = database.writer.try_lock() else {
        return;
    };
    let Some(mut connection) = database.pool().try_acquire() else {
        return;
    };
    let restored = {
        let Ok(mut handle) = connection.lock_handle().await else {
            return;
        };
        // SAFETY: The locked handle excludes the SQLx worker. The non-owning
        // wrapper drops before the handle is returned to the worker.
        let Ok(sqlite) =
            (unsafe { rusqlite::Connection::from_handle(handle.as_raw_handle().as_ptr().cast()) })
        else {
            return;
        };
        let Ok(timeout_ms) =
            sqlite.query_row("pragma busy_timeout", [], |row| row.get::<_, i64>(0))
        else {
            return;
        };
        let Ok(timeout_ms) = u64::try_from(timeout_ms) else {
            return;
        };
        // Do not wait on a SQLite lock held outside the shared mutex.
        if sqlite.busy_timeout(Duration::ZERO).is_ok() {
            let _ = sqlite.execute(
                "update iroh_devices set last_seen_at=?1 where id=?2 and enabled=true and revoked_at is null and last_seen_at<=?3",
                (now, id, cutoff),
            );
        }
        sqlite.busy_timeout(Duration::from_millis(timeout_ms))
    };
    if restored.is_err() {
        connection.close_on_drop();
    }
}

pub(crate) async fn has_active_endpoint(
    database: &Database,
    endpoint_id: &str,
) -> anyhow::Result<bool> {
    let active = sqlx::query_scalar(
        "select exists(select 1 from iroh_devices d join users u on u.id=d.user_id \
         where d.endpoint_id=$1 and d.enabled=true and d.revoked_at is null and u.enabled=true)",
    )
    .bind(endpoint_id)
    .fetch_one(database.pool())
    .await?;
    Ok(active)
}

pub(crate) async fn revoke_device_in(
    tx: &mut Transaction<'_>,
    id: &str,
    now: i64,
) -> anyhow::Result<bool> {
    let sql = "update iroh_devices set enabled=false,revoked_at=$1,
        last_revoked_at=max($1,coalesce(last_revoked_at,$1)) where id=$2 and enabled=true";
    let affected = sqlx::query(sql)
        .bind(now)
        .bind(id)
        .execute(&mut **tx.transaction_mut())
        .await?
        .rows_affected();
    Ok(affected == 1)
}

/// Compare-and-swap the display name. Pairing proof columns are untouched.
pub async fn rename_device(
    database: &Database,
    user_id: &str,
    device_id: &str,
    expected: &str,
    name: &str,
) -> anyhow::Result<bool> {
    let sql = "update iroh_devices set device_name=$1 where id=$2 and user_id=$3 and device_name=$4 and enabled=true and revoked_at is null";
    let changed = {
        let pool = database.pool();
        sqlx::query(sql)
            .bind(name)
            .bind(device_id)
            .bind(user_id)
            .bind(expected)
            .execute(pool)
            .await?
            .rows_affected()
    };
    Ok(changed == 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn database() -> Database {
        let database = Database::connect("sqlite::memory:").await.unwrap();
        crate::storage::db::queries::identity::migrate(&database)
            .await
            .unwrap();
        crate::storage::db::queries::identity::create_initial_admin(
            &database, "owner-id", "owner", "hash", 1,
        )
        .await
        .unwrap();
        migrate(&database).await.unwrap();
        database
    }

    async fn seed_invitation(database: &Database, invitation: &IrohInvitation) {
        let mut tx = database.write_transaction().await.unwrap();
        create_invitation(&mut tx, invitation).await.unwrap();
        tx.commit().await.unwrap();
    }

    fn invitation() -> IrohInvitation {
        IrohInvitation {
            id: "invite_AAAAAAAAAAAAAAAAAAAAAA".into(),
            secret_hash: "invitation-hash".into(),
            purpose: "pair_device".into(),
            target_user_id: Some("owner-id".into()),
            expires_at: i64::try_from(crate::storage::unix_timestamp().unwrap()).unwrap() + 900,
            consumed_at: None,
            consumed_by_endpoint_id: None,
            created_by_user_id: Some("owner-id".into()),
            created_at: 1,
        }
    }

    #[tokio::test]
    async fn first_owner_claim_refuses_expired_invitations_atomically() {
        let database = Database::connect("sqlite::memory:").await.unwrap();
        crate::storage::db::queries::identity::migrate(&database)
            .await
            .unwrap();
        migrate(&database).await.unwrap();
        let now = i64::try_from(crate::storage::unix_timestamp().unwrap()).unwrap();
        let mut ticket = invitation();
        ticket.expires_at = now;
        ticket.purpose = "bootstrap_owner".into();
        ticket.target_user_id = None;
        ticket.created_by_user_id = None;
        ticket.expires_at = i64::try_from(crate::storage::unix_timestamp().unwrap()).unwrap();
        seed_invitation(&database, &ticket).await;
        let device = IrohDevice {
            id: "device".into(),
            endpoint_id: "endpoint".into(),
            user_id: "owner".into(),
            device_name: "Phone".into(),
            auth_secret_hash: "hash".into(),
            enabled: true,
            created_at: now,
            last_seen_at: now,
            revoked_at: None,
        };
        let mut tx = database.write_transaction().await.unwrap();
        assert!(consume_bootstrap_invitation(
            &mut tx,
            &ticket.id,
            &ticket.secret_hash,
            &device.endpoint_id,
            ticket.expires_at,
        )
        .await
        .is_err());
        consume_bootstrap_invitation(
            &mut tx,
            &ticket.id,
            &ticket.secret_hash,
            &device.endpoint_id,
            ticket.expires_at - 1,
        )
        .await
        .unwrap();
        tx.rollback().await.unwrap();

        assert!(claim_initial_admin_via_iroh(
            &database,
            &ticket.id,
            &ticket.secret_hash,
            &device.endpoint_id,
            &device,
            "owner",
            "hash",
        )
        .await
        .is_err());
        assert!(super::invitation(&database, &ticket.id)
            .await
            .unwrap()
            .unwrap()
            .consumed_at
            .is_none());
        assert!(list_devices(&database).await.unwrap().is_empty());
        let count: i64 = sqlx::query_scalar("select count(*) from users")
            .fetch_one(database.pool())
            .await
            .unwrap();
        assert_eq!(count, 0);
        ticket.id = "invite_BBBBBBBBBBBBBBBBBBBBBB".into();
        ticket.expires_at = now + 900;
        seed_invitation(&database, &ticket).await;
        claim_initial_admin_via_iroh(
            &database,
            &ticket.id,
            &ticket.secret_hash,
            &device.endpoint_id,
            &device,
            "owner",
            "hash",
        )
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn pairing_invitation_is_consumed_once() {
        let database = database().await;
        seed_invitation(&database, &invitation()).await;
        let endpoint = "a".repeat(64);
        let user = consume_pairing_invitation(
            &database,
            &invitation().id,
            "invitation-hash",
            &endpoint,
            "dev_AAAAAAAAAAAAAAAAAAAAAA",
            "Phone",
            "device-hash",
        )
        .await
        .unwrap();
        assert_eq!(user, "owner-id");
        assert!(consume_pairing_invitation(
            &database,
            &invitation().id,
            "invitation-hash",
            &"b".repeat(64),
            "dev_BBBBBBBBBBBBBBBBBBBBBB",
            "Other",
            "other-device-hash",
        )
        .await
        .is_err());
        assert_eq!(list_devices(&database).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn rename_is_a_conditional_write() {
        let database = database().await;
        seed_invitation(&database, &invitation()).await;
        consume_pairing_invitation(
            &database,
            &invitation().id,
            "invitation-hash",
            &"a".repeat(64),
            "dev_AAAAAAAAAAAAAAAAAAAAAA",
            "Phone",
            "device-hash",
        )
        .await
        .unwrap();
        assert!(rename_device(
            &database,
            "owner-id",
            "dev_AAAAAAAAAAAAAAAAAAAAAA",
            "Phone",
            "My phone"
        )
        .await
        .unwrap());
        assert!(!rename_device(
            &database,
            "owner-id",
            "dev_AAAAAAAAAAAAAAAAAAAAAA",
            "Phone",
            "Stale"
        )
        .await
        .unwrap());
        assert!(!rename_device(
            &database,
            "other-id",
            "dev_AAAAAAAAAAAAAAAAAAAAAA",
            "My phone",
            "Foreign"
        )
        .await
        .unwrap());
    }

    #[tokio::test]
    async fn forgotten_device_can_pair_again_with_a_fresh_invitation() {
        let database = database().await;
        seed_invitation(&database, &invitation()).await;
        let endpoint = "a".repeat(64);
        consume_pairing_invitation(
            &database,
            &invitation().id,
            "invitation-hash",
            &endpoint,
            "dev_AAAAAAAAAAAAAAAAAAAAAA",
            "Phone",
            "device-hash",
        )
        .await
        .unwrap();
        let mut tx = database.write_transaction().await.unwrap();
        assert!(revoke_device_in(&mut tx, "dev_AAAAAAAAAAAAAAAAAAAAAA", 2)
            .await
            .unwrap());
        tx.commit().await.unwrap();
        let mut stale = invitation();
        stale.id = "stale-invitation".into();
        stale.created_at = 2;
        seed_invitation(&database, &stale).await;

        let mut second = invitation();
        second.created_at = 3;
        second.id = "invite_BBBBBBBBBBBBBBBBBBBBBB".into();
        second.secret_hash = "second-invitation-hash".into();
        seed_invitation(&database, &second).await;
        consume_pairing_invitation(
            &database,
            &second.id,
            "second-invitation-hash",
            &endpoint,
            "dev_CCCCCCCCCCCCCCCCCCCCCC",
            "Phone",
            "new-device-hash",
        )
        .await
        .unwrap();
        assert!(consume_pairing_invitation(
            &database,
            &stale.id,
            &stale.secret_hash,
            &endpoint,
            "dev_DDDDDDDDDDDDDDDDDDDDDD",
            "Stale phone",
            "stale-device-hash",
        )
        .await
        .is_err());
        assert!(super::invitation(&database, &stale.id)
            .await
            .unwrap()
            .unwrap()
            .consumed_at
            .is_none());
        let devices = list_devices(&database).await.unwrap();
        assert_eq!(devices.len(), 1);
        assert!(devices[0].enabled);
        assert_eq!(devices[0].auth_secret_hash, "new-device-hash");
        assert!(device(&database, "dev_AAAAAAAAAAAAAAAAAAAAAA")
            .await
            .unwrap()
            .is_none());
    }
}
