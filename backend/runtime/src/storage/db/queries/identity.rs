//! Identity storage: users, password credential lookup, revocable sessions and
//! authentication-attempt budgets. Password hashing, token derivation and the
//! rate-limit policy stay with the identity domain owner; these functions only
//! perform explicit scoped reads/writes and return typed records.

use crate::storage::db::{Database, Transaction};

/// Exact noncaller visibility subjects for disposable tool fixtures. No password
/// or authenticated session is created by this storage-only helper.
#[cfg(any(test, feature = "test-support"))]
pub async fn fixture_tool_visibility_subjects(database: &Database) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    sqlx::query("insert into users(id,username,role,enabled,created_at,updated_at) values('owner-b','b','admin',true,1,1),('reader','reader','user',true,1,1)")
        .execute(&mut **tx.transaction_mut()).await?;
    tx.commit().await
}

#[cfg(any(test, feature = "test-support"))]
pub async fn fixture_set_enabled(
    database: &Database,
    user: &str,
    enabled: bool,
) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    let changed = sqlx::query("update users set enabled=$2 where id=$1")
        .bind(user)
        .bind(enabled)
        .execute(&mut **tx.transaction_mut())
        .await?
        .rows_affected();
    anyhow::ensure!(changed == 1, "Disposable user was not found.");
    tx.commit().await
}

/// Ordered identity schema statements. `create table if not exists` keeps real
/// user/session records across repeated migration runs.
pub async fn migrate(database: &Database) -> anyhow::Result<()> {
    let statements = [
        "create table if not exists app_setup (id integer primary key, owner_configured boolean not null default false, updated_at bigint not null default 0)",
        "create table if not exists users (id text primary key, username text not null unique, role text not null, enabled boolean not null default true, created_at bigint not null, updated_at bigint not null)",
        "create table if not exists password_credentials (user_id text primary key, password_hash text not null, must_change_password boolean not null default false, updated_at bigint not null)",
        "create table if not exists auth_sessions (token_hash text primary key, user_id text not null references users(id) on delete cascade, expires_at bigint not null, created_at bigint not null)",
        "create index if not exists auth_sessions_expiry on auth_sessions(expires_at)",
        "create table if not exists auth_links (token_hash text primary key, user_id text not null references users(id) on delete cascade, expires_at bigint not null)",
        "create table if not exists auth_attempt_limits (id text primary key, window_end bigint not null, attempts bigint not null)",
    ];
    for statement in statements {
        {
            let pool = database.pool();
            sqlx::query(statement).execute(pool).await?;
        }
    }
    Ok(())
}

/// The enabled principal behind a live session token hash.
pub async fn session_principal(
    database: &Database,
    token_hash: &str,
    now: i64,
) -> anyhow::Result<Option<(String, String)>> {
    let sql = "select users.id,users.role from auth_sessions join users on users.id=auth_sessions.user_id where auth_sessions.token_hash=$1 and auth_sessions.expires_at>$2 and users.enabled=true";
    {
        let pool = database.pool();
        Ok(sqlx::query_as(sql)
            .bind(token_hash)
            .bind(now)
            .fetch_optional(pool)
            .await?)
    }
}

pub async fn delete_session(database: &Database, token_hash: &str) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    sqlx::query("delete from auth_sessions where token_hash=$1")
        .bind(token_hash)
        .execute(&mut **tx.transaction_mut())
        .await?;
    collect_session_epochs(&mut tx).await?;
    tx.commit().await
}

/// Keep counters referenced by saved permissions or retained run proofs. Identity
/// can also be used without the connector schema (for example during setup).
async fn collect_session_epochs(tx: &mut Transaction<'_>) -> anyhow::Result<()> {
    let installed: bool = sqlx::query_scalar("select exists(select 1 from sqlite_schema where type='table' and name='connector_authority_epochs')")
        .fetch_one(&mut **tx.transaction_mut()).await?;
    if installed {
        sqlx::query("delete from connector_authority_epochs where kind='session' and not exists(select 1 from auth_sessions s where s.token_hash=connector_authority_epochs.id) and not exists(select 1 from connector_sender_grants g where g.granting_session=connector_authority_epochs.id) and not exists(select 1 from run_original_authority_roots r where r.session_hash=connector_authority_epochs.id)")
            .execute(&mut **tx.transaction_mut()).await?;
    }
    Ok(())
}

async fn prune_sessions(tx: &mut Transaction<'_>, now: i64) -> anyhow::Result<()> {
    sqlx::query("delete from auth_sessions where expires_at<=$1")
        .bind(now)
        .execute(&mut **tx.transaction_mut())
        .await?;
    collect_session_epochs(tx).await
}

/// One atomic attempt-budget claim. The conditional upsert counts only when the
/// existing window is still live and below `limit`.
pub async fn claim_attempt(
    database: &Database,
    id: &str,
    now: i64,
    seconds: i64,
    limit: i64,
) -> anyhow::Result<bool> {
    let end = now
        .checked_add(seconds)
        .ok_or_else(|| anyhow::anyhow!("Invalid authentication time."))?;
    let sql = "insert into auth_attempt_limits (id,window_end,attempts) values ($1,$2,1) on conflict(id) do update set window_end=case when auth_attempt_limits.window_end<=$3 then excluded.window_end else auth_attempt_limits.window_end end,attempts=case when auth_attempt_limits.window_end<=$3 then 1 else auth_attempt_limits.attempts+1 end where auth_attempt_limits.window_end<=$3 or auth_attempt_limits.attempts<$4";
    let changed = {
        let pool = database.pool();
        sqlx::query("delete from auth_attempt_limits where window_end<=$1")
            .bind(now)
            .execute(pool)
            .await?;
        sqlx::query(sql)
            .bind(id)
            .bind(end)
            .bind(now)
            .bind(limit)
            .execute(pool)
            .await?
            .rows_affected()
    };
    Ok(changed == 1)
}

pub async fn owner_configured(database: &Database) -> anyhow::Result<bool> {
    let sql = "select owner_configured from app_setup where id=1";
    let value: Option<(bool,)> = {
        let pool = database.pool();
        sqlx::query_as(sql).fetch_optional(pool).await?
    };
    Ok(value.map(|value| value.0).unwrap_or(false))
}

/// `(user_id, password_hash)` for an enabled username, or `None`.
pub async fn password_credential(
    database: &Database,
    username: &str,
) -> anyhow::Result<Option<(String, String)>> {
    let sql = "select users.id,password_credentials.password_hash from users join password_credentials on password_credentials.user_id=users.id where users.username=$1 and users.enabled=true";
    {
        let pool = database.pool();
        Ok(sqlx::query_as(sql)
            .bind(username.trim())
            .fetch_optional(pool)
            .await?)
    }
}

/// Password verification happens outside SQLite; publish only if that hash is still current.
pub async fn create_verified_session(
    database: &Database,
    token_hash: &str,
    user_id: &str,
    expires_at: i64,
    created_at: i64,
    password_hash: Option<&str>,
) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    prune_sessions(&mut tx, created_at).await?;
    let changed = sqlx::query("insert into auth_sessions(token_hash,user_id,expires_at,created_at) select $1,$2,$3,$4 where exists(select 1 from users where id=$2 and enabled=true) and ($5 is null or exists(select 1 from password_credentials where user_id=$2 and password_hash=$5))")
        .bind(token_hash).bind(user_id).bind(expires_at).bind(created_at).bind(password_hash)
        .execute(&mut **tx.transaction_mut()).await?.rows_affected();
    anyhow::ensure!(
        changed == 1,
        "Password changed during sign-in; sign in again."
    );
    tx.commit().await
}

pub async fn username(database: &Database, user_id: &str) -> anyhow::Result<Option<String>> {
    let sql = "select username from users where id=$1 and enabled=true";
    {
        let pool = database.pool();
        Ok(sqlx::query_scalar(sql)
            .bind(user_id)
            .fetch_optional(pool)
            .await?)
    }
}

pub async fn role(database: &Database, user_id: &str) -> anyhow::Result<Option<String>> {
    let sql = "select role from users where id=$1 and enabled=true";
    {
        let pool = database.pool();
        Ok(sqlx::query_scalar(sql)
            .bind(user_id)
            .fetch_optional(pool)
            .await?)
    }
}

/// Single-use first-owner claim: the setup row gates the admin/user/password
/// insert, so concurrent initializations cannot both succeed.
pub async fn create_initial_admin(
    database: &Database,
    user_id: &str,
    username: &str,
    password_hash: &str,
    now: i64,
) -> anyhow::Result<()> {
    create_first_owner(database, user_id, username, Some(password_hash), now).await
}

/// First owner created by this machine's own user over the private socket. It has
/// no password credential, so remote password sign-in is unavailable for it.
pub async fn create_local_owner(
    database: &Database,
    user_id: &str,
    username: &str,
    now: i64,
) -> anyhow::Result<()> {
    create_first_owner(database, user_id, username, None, now).await
}

async fn create_first_owner(
    database: &Database,
    user_id: &str,
    username: &str,
    password_hash: Option<&str>,
    now: i64,
) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    create_first_owner_in(&mut tx, user_id, username, password_hash, now).await?;
    tx.commit().await
}

pub(crate) async fn create_first_owner_in(
    tx: &mut crate::storage::db::Transaction<'_>,
    user_id: &str,
    username: &str,
    password_hash: Option<&str>,
    now: i64,
) -> anyhow::Result<()> {
    let setup_insert = "insert into app_setup (id,owner_configured,updated_at) values (1,false,$1) on conflict(id) do nothing";
    let claim = "update app_setup set owner_configured=true,updated_at=$1 where id=1 and owner_configured=false";
    let user_insert = "insert into users (id,username,role,enabled,created_at,updated_at) values ($1,$2,'admin',true,$3,$3)";
    let password_insert = "insert into password_credentials (user_id,password_hash,must_change_password,updated_at) values ($1,$2,false,$3)";
    {
        let transaction = &mut **tx.transaction_mut();
        sqlx::query(setup_insert)
            .bind(now)
            .execute(&mut *transaction)
            .await?;
        if sqlx::query(claim)
            .bind(now)
            .execute(&mut *transaction)
            .await?
            .rows_affected()
            != 1
        {
            anyhow::bail!("runtime is already initialized")
        }
        sqlx::query(user_insert)
            .bind(user_id)
            .bind(username)
            .bind(now)
            .execute(&mut *transaction)
            .await?;
        if let Some(password_hash) = password_hash {
            sqlx::query(password_insert)
                .bind(user_id)
                .bind(password_hash)
                .bind(now)
                .execute(&mut *transaction)
                .await?;
        }
    }
    Ok(())
}

/// The single enabled admin, which is the owner of this installation.
pub async fn owner_user_id(database: &Database) -> anyhow::Result<Option<String>> {
    let sql =
        "select id from users where role='admin' and enabled=true order by created_at,id limit 1";
    let pool = database.pool();
    Ok(sqlx::query_scalar(sql).fetch_optional(pool).await?)
}

/// Stores only the hash of a one-time browser sign-in link, after pruning expired ones.
pub async fn create_web_link(
    database: &Database,
    token_hash: &str,
    user_id: &str,
    expires_at: i64,
    now: i64,
) -> anyhow::Result<()> {
    let pool = database.pool();
    sqlx::query("delete from auth_links where expires_at<=$1")
        .bind(now)
        .execute(pool)
        .await?;
    sqlx::query("insert into auth_links(token_hash,user_id,expires_at) values($1,$2,$3)")
        .bind(token_hash)
        .bind(user_id)
        .bind(expires_at)
        .execute(pool)
        .await?;
    Ok(())
}

/// Consumes a live link in one statement; the delete is the single-use claim.
pub async fn claim_web_link(
    database: &Database,
    token_hash: &str,
    session_hash: &str,
    session_seconds: i64,
) -> anyhow::Result<Option<(String, i64)>> {
    let sql = "delete from auth_links where token_hash=$1 and expires_at>$2 returning user_id";
    let mut tx = database.write_transaction().await?;
    let now = i64::try_from(crate::storage::unix_timestamp()?)?;
    let expires_at = now
        .checked_add(session_seconds)
        .ok_or_else(|| anyhow::anyhow!("Invalid session time."))?;
    let user: Option<String> = sqlx::query_scalar(sql)
        .bind(token_hash)
        .bind(now)
        .fetch_optional(&mut **tx.transaction_mut())
        .await?;
    if let Some(user) = &user {
        prune_sessions(&mut tx, now).await?;
        sqlx::query("insert into auth_sessions(token_hash,user_id,expires_at,created_at) values($1,$2,$3,$4)")
            .bind(session_hash).bind(user).bind(expires_at).bind(now)
            .execute(&mut **tx.transaction_mut()).await?;
    }
    tx.commit().await?;
    Ok(user.map(|id| (id, expires_at)))
}

/// The stored password hash of a user, or `None` while no password is set.
pub async fn password_hash(database: &Database, user_id: &str) -> anyhow::Result<Option<String>> {
    let sql = "select password_hash from password_credentials where user_id=$1";
    let pool = database.pool();
    Ok(sqlx::query_scalar(sql)
        .bind(user_id)
        .fetch_optional(pool)
        .await?)
}

/// Stores the first password hash of a user. Returns false when one is already
/// stored, so a concurrent first set cannot overwrite another one.
pub async fn insert_password_hash(
    tx: &mut super::super::Transaction<'_>,
    user_id: &str,
    password_hash: &str,
    now: i64,
    keep_session: Option<&str>,
) -> anyhow::Result<bool> {
    let sql = "insert into password_credentials (user_id,password_hash,must_change_password,updated_at) values ($1,$2,false,$3) on conflict(user_id) do nothing";
    let changed = sqlx::query(sql)
        .bind(user_id)
        .bind(password_hash)
        .bind(now)
        .execute(&mut **tx.transaction_mut())
        .await?
        .rows_affected();
    if changed == 1 {
        revoke_password_sessions(tx, user_id, keep_session).await?;
    }
    Ok(changed == 1)
}

/// Replaces a stored password hash only while it is still the hash that was
/// checked. Returns false when another change got there first.
pub async fn replace_password_hash(
    tx: &mut super::super::Transaction<'_>,
    user_id: &str,
    checked_hash: &str,
    password_hash: &str,
    now: i64,
    keep_session: Option<&str>,
) -> anyhow::Result<bool> {
    let sql = "update password_credentials set password_hash=$2,updated_at=$3 where user_id=$1 and password_hash=$4";
    let changed = sqlx::query(sql)
        .bind(user_id)
        .bind(password_hash)
        .bind(now)
        .bind(checked_hash)
        .execute(&mut **tx.transaction_mut())
        .await?
        .rows_affected();
    if changed == 1 {
        revoke_password_sessions(tx, user_id, keep_session).await?;
    }
    Ok(changed == 1)
}

async fn revoke_password_sessions(
    tx: &mut crate::storage::db::Transaction<'_>,
    user: &str,
    keep: Option<&str>,
) -> anyhow::Result<()> {
    sqlx::query("delete from auth_sessions where user_id=$1 and ($2 is null or token_hash<>$2)")
        .bind(user)
        .bind(keep)
        .execute(&mut **tx.transaction_mut())
        .await?;
    sqlx::query("delete from auth_links where user_id=$1")
        .bind(user)
        .execute(&mut **tx.transaction_mut())
        .await?;
    Ok(())
}
