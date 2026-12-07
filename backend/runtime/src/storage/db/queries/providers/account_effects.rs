//! Account effect journal: one accepted identity, scoped conditional settlement.
//! Uses existing provider_connection_attempts/provider_oauth_scopes; no secrets,
//! hashes, provider HTTP or independent lifecycle.
use crate::{
    identity::caller::AuthenticatedCaller,
    providers::accounts::{service::AccountRefused, ConnectionAttempt},
    storage::db::{Database, Transaction},
};
use kanto_contracts::events::{AppEvent, ChangeDomain};

/// Resolve the recipient from the accepted operation, never from a request.
async fn publish_accounts_in(
    tx: &mut crate::storage::db::Transaction<'_>,
    id: &str,
) -> anyhow::Result<()> {
    let principal: String =
        sqlx::query_scalar("select principal_id from provider_oauth_scopes where attempt_id=$1")
            .bind(id)
            .fetch_one(&mut **tx.transaction_mut())
            .await?;
    tx.publish(
        &principal,
        AppEvent::DataChanged {
            domain: ChangeDomain::Accounts,
        },
    );
    Ok(())
}

pub(crate) async fn accept(
    database: &Database,
    principal: &str,
    attempt: &ConnectionAttempt,
    now: i64,
    caller: &AuthenticatedCaller,
) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    caller.verify_in_transaction(&mut tx).await?;
    insert_accepted(&mut tx, principal, attempt, None, now).await?;
    tx.commit().await
}

/// The caller holds the account lock, so any older open observation has no
/// task left that can publish it. End it without touching credentials or cache.
pub(crate) async fn accept_observation(
    database: &Database,
    principal: &str,
    attempt: &ConnectionAttempt,
    now: i64,
    caller: &AuthenticatedCaller,
) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    caller.verify_in_transaction(&mut tx).await?;
    sqlx::query(
        "update provider_connection_attempts
         set status='failed',error='The refresh was replaced by a newer one.',updated_at=$4
         where provider_id=$2 and account_id=$3 and auth_kind='observation_refresh'
           and status='outcome_unknown' and id<>$5
           and id in (select attempt_id from provider_oauth_scopes where principal_id=$1)",
    )
    .bind(principal)
    .bind(&attempt.provider_id)
    .bind(&attempt.account_id)
    .bind(now)
    .bind(&attempt.id)
    .execute(&mut **tx.transaction_mut())
    .await?;
    // If acceptance fails, the update is rolled back as well. Its Accounts
    // notification covers both changes when the transaction commits.
    insert_accepted(&mut tx, principal, attempt, None, now).await?;
    tx.commit().await
}

#[cfg(test)]
pub(crate) async fn accept_oauth(
    database: &Database,
    principal: &str,
    attempt: &ConnectionAttempt,
    now: i64,
) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    accept_oauth_in(&mut tx, principal, attempt, None, now).await?;
    tx.commit().await
}

/// Accepts a sign-in with its binding before ending the principal's earlier
/// unfinished sign-ins for that provider. A rejected start replaces nothing.
pub(crate) async fn accept_oauth_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    attempt: &ConnectionAttempt,
    expected_revision: Option<i64>,
    now: i64,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        attempt.auth_kind == "oauth" && attempt.account_id.is_some() == expected_revision.is_some(),
        "Sign-in target is incomplete."
    );
    insert_accepted(tx, principal, attempt, expected_revision, now).await?;
    sqlx::query("update provider_connection_attempts set status='failed',error='This sign-in was replaced by a newer one. Start again.',verification_uri=null,user_code=null,expires_at=null,updated_at=$3 where id<>$4 and auth_kind='oauth' and provider_id=$2 and status in ('outcome_unknown','authorizing','browser_authorization_required','device_code_required') and id in (select attempt_id from provider_oauth_scopes where principal_id=$1)")
        .bind(principal).bind(&attempt.provider_id).bind(now).bind(&attempt.id).execute(&mut **tx.transaction_mut()).await?;
    Ok(())
}

pub(crate) async fn oauth_redirect_pending_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    attempt: &ConnectionAttempt,
    now: i64,
) -> anyhow::Result<bool> {
    Ok(sqlx::query_scalar(
        "select exists(
            select 1 from provider_connection_attempts a
            join provider_oauth_scopes s on s.attempt_id=a.id
            where a.id=$1 and s.principal_id=$2 and a.provider_id=$3 and a.method=$4
              and a.account_id is $5 and a.verification_uri=$6 and a.auth_kind='oauth'
              and a.status='browser_authorization_required'
              and (a.expires_at is null or a.expires_at>$7)
        )",
    )
    .bind(&attempt.id)
    .bind(principal)
    .bind(&attempt.provider_id)
    .bind(&attempt.method)
    .bind(&attempt.account_id)
    .bind(&attempt.verification_uri)
    .bind(now)
    .fetch_one(&mut **tx.transaction_mut())
    .await?)
}

/// An open sign-in may dispatch only against the account and revision it was accepted for.
pub(crate) async fn oauth_can_dispatch(
    database: &Database,
    principal: &str,
    attempt: &ConnectionAttempt,
    now: i64,
) -> anyhow::Result<bool> {
    Ok(sqlx::query_scalar(
        "select exists(
            select 1 from provider_connection_attempts a
            join provider_oauth_scopes s on s.attempt_id=a.id
            where a.id=$1 and s.principal_id=$2 and a.provider_id=$3 and a.method=$4
              and a.account_id is $5 and a.auth_kind='oauth'
              and a.status in ('outcome_unknown','authorizing','browser_authorization_required','device_code_required')
              and (a.expires_at is null or a.expires_at>$6)
              and ((a.account_id is null and s.expected_revision is null) or exists(
                  select 1 from provider_accounts p
                  join provider_account_scopes b on b.account_id=p.id
                  where p.id=a.account_id and p.provider_id=a.provider_id and p.method=a.method
                    and b.principal_id=s.principal_id and b.revision=s.expected_revision)))",
    )
    .bind(&attempt.id)
    .bind(principal)
    .bind(&attempt.provider_id)
    .bind(&attempt.method)
    .bind(&attempt.account_id)
    .bind(now)
    .fetch_one(database.pool())
    .await?)
}

/// Sign-ins still open when the runtime starts have no task left to finish them.
pub(crate) async fn end_unfinished_oauth(database: &Database, now: i64) -> anyhow::Result<u64> {
    let mut tx = database.write_transaction().await?;
    let ids: Vec<String> = sqlx::query_scalar("update provider_connection_attempts set status='failed',error='The sign-in was interrupted. Start again.',verification_uri=null,user_code=null,expires_at=null,updated_at=$1 where auth_kind='oauth' and status in ('outcome_unknown','authorizing','browser_authorization_required','device_code_required') returning id")
        .bind(now).fetch_all(&mut **tx.transaction_mut()).await?;
    for id in &ids {
        publish_accounts_in(&mut tx, id).await?;
    }
    tx.commit().await?;
    Ok(ids.len() as u64)
}

pub(crate) async fn accept_new_account(
    database: &Database,
    principal: &str,
    account: &crate::providers::accounts::ProviderAccount,
    attempt: &ConnectionAttempt,
    now: i64,
    caller: &AuthenticatedCaller,
) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    caller.verify_in_transaction(&mut tx).await?;
    sqlx::query("insert into provider_accounts(id,provider_id,label,enabled,created_at,updated_at) select $1,$2,$3,$4,$5,$5 where not exists(select 1 from provider_account_tombstones where id=$1)")
        .bind(&account.id).bind(&account.provider_id).bind(&account.label).bind(account.enabled).bind(now).execute(&mut **tx.transaction_mut()).await?;
    sqlx::query("insert into provider_account_scopes(account_id,principal_id) values($1,$2)")
        .bind(&account.id)
        .bind(principal)
        .execute(&mut **tx.transaction_mut())
        .await?;
    insert_accepted(&mut tx, principal, attempt, None, now).await?;
    tx.commit().await?;
    Ok(())
}

/// Settle a rejected new connection and remove only its unpublished placeholder.
/// Keep the scoped attempt so a lost reply can still report the reason.
pub(crate) async fn fail_new_account(
    database: &Database,
    principal: &str,
    attempt: &ConnectionAttempt,
    revision: i64,
    now: i64,
) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    settle_in(&mut tx, principal, attempt, now).await?;
    sqlx::query("delete from provider_accounts where id=$1 and provider_id=$2 and exists(select 1 from provider_account_scopes s where s.account_id=$1 and s.principal_id=$3 and s.revision=$4 and s.valid=false and s.observation is null) and not exists(select 1 from provider_credentials c where c.account_id=$1)")
        .bind(&attempt.account_id).bind(&attempt.provider_id).bind(principal).bind(revision)
        .execute(&mut **tx.transaction_mut()).await?;
    tx.commit().await
}

async fn insert_accepted(
    tx: &mut crate::storage::db::Transaction<'_>,
    principal: &str,
    attempt: &ConnectionAttempt,
    expected_revision: Option<i64>,
    now: i64,
) -> anyhow::Result<()> {
    let inserted = sqlx::query(
        "insert into provider_connection_attempts(id,provider_id,account_id,auth_kind,status,verification_uri,user_code,expires_at,error,updated_at,method)
         select $1,$2,$3,$4,$5,null,null,null,null,$6,$8 from users u
         where u.id=$7 and u.enabled=1 and u.role='admin'
           and not exists(select 1 from provider_retired_attempt_ids where id=$1)
           and ($3 is null or exists(
               select 1 from provider_account_scopes s join provider_accounts a on a.id=s.account_id
               where s.account_id=$3 and s.principal_id=u.id and a.provider_id=$2
                 and ($9 is null or (s.revision=$9 and a.method=$8))))
         on conflict(id) do nothing"
    )
        .bind(&attempt.id).bind(&attempt.provider_id).bind(&attempt.account_id).bind(&attempt.auth_kind).bind(&attempt.status).bind(now).bind(principal).bind(&attempt.method).bind(expected_revision)
        .execute(&mut **tx.transaction_mut()).await?.rows_affected();
    if inserted == 0 && expected_revision.is_some() {
        // A repeated attempt may already have been accepted. Only refuse the
        // reconnect if there is no existing attempt to inspect.
        let already_accepted: bool = sqlx::query_scalar(
            "select exists(
                select 1 from provider_connection_attempts a
                join provider_oauth_scopes s on s.attempt_id=a.id
                where a.id=$1 and s.principal_id=$2 and a.auth_kind='oauth'
                  and a.provider_id=$3 and a.account_id=$4 and a.method=$5
                  and s.expected_revision=$6
            )",
        )
        .bind(&attempt.id)
        .bind(principal)
        .bind(&attempt.provider_id)
        .bind(&attempt.account_id)
        .bind(&attempt.method)
        .bind(expected_revision)
        .fetch_one(&mut **tx.transaction_mut())
        .await?;
        if !already_accepted {
            return Err(AccountRefused(
                "Couldn't reconnect this account. Reload it before trying again.".into(),
            )
            .into());
        }
    }
    anyhow::ensure!(
        inserted == 1,
        "Account operation already accepted or resource no longer authorized; inspect, never replay."
    );
    sqlx::query("insert into provider_oauth_scopes(attempt_id,principal_id,expected_revision) values($1,$2,$3)")
        .bind(&attempt.id)
        .bind(principal)
        .bind(expected_revision)
        .execute(&mut **tx.transaction_mut())
        .await?;
    publish_accounts_in(tx, &attempt.id).await
}

/// Completion may set OAuth's discovered account_id, which legacy upsert never
/// updated. Only the originally owned open operation can settle. Removed rows
/// are never recreated by a late response; terminal connected cannot regress.
pub(crate) async fn settle(
    database: &Database,
    principal: &str,
    attempt: &ConnectionAttempt,
    now: i64,
) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    settle_in(&mut tx, principal, attempt, now).await?;
    tx.commit().await
}

/// [`settle`] inside the writer that publishes the outcome it settles, so the
/// receipt can never say "connected" for an outcome that did not commit.
pub(crate) async fn settle_in(
    tx: &mut crate::storage::db::Transaction<'_>,
    principal: &str,
    attempt: &ConnectionAttempt,
    now: i64,
) -> anyhow::Result<()> {
    let readable_changed: Option<bool> = sqlx::query_scalar("select status is not $1 or account_id is not $2 or verification_uri is not $3 or user_code is not $4 or expires_at is not $5 or error is not $6 from provider_connection_attempts where id=$7")
        .bind(&attempt.status).bind(&attempt.account_id).bind(&attempt.verification_uri).bind(&attempt.user_code).bind(attempt.expires_at).bind(&attempt.error).bind(&attempt.id)
        .fetch_optional(&mut **tx.transaction_mut()).await?;
    let changed = sqlx::query(
        "update provider_connection_attempts as attempt
         set status=$1,account_id=$2,verification_uri=$3,user_code=$4,expires_at=$5,error=$6,updated_at=$7
         where id=$8 and provider_id=$9 and auth_kind=$10
           and status in ('outcome_unknown','authorizing','browser_authorization_required','device_code_required')
           and (auth_kind<>'oauth' or (method=$12 and (account_id is null or account_id=$2)))
           and exists(
               select 1 from provider_oauth_scopes s join users u on u.id=s.principal_id
               where s.attempt_id=$8 and s.principal_id=$11 and u.enabled=1 and u.role='admin'
                 and ($2 is null or exists(
                     select 1 from provider_account_scopes a join provider_accounts p on p.id=a.account_id
                     where a.account_id=$2 and a.principal_id=$11 and p.provider_id=$9
                       and (s.expected_revision is null or $1 in ('failed','expired')
                            or (a.revision=s.expected_revision and p.method=attempt.method)))))"
    )
        .bind(&attempt.status).bind(&attempt.account_id).bind(&attempt.verification_uri).bind(&attempt.user_code).bind(attempt.expires_at).bind(&attempt.error).bind(now)
        .bind(&attempt.id).bind(&attempt.provider_id).bind(&attempt.auth_kind).bind(principal).bind(&attempt.method).execute(&mut **tx.transaction_mut()).await?.rows_affected();
    anyhow::ensure!(changed == 1, "Account operation changed before settlement.");
    if readable_changed == Some(true) {
        publish_accounts_in(tx, &attempt.id).await?;
    }
    Ok(())
}

#[derive(sqlx::FromRow)]
pub(crate) struct Summary {
    pub id: String,
    pub provider_id: String,
    pub account_id: Option<String>,
    pub auth_kind: String,
    pub status: String,
}
/// Pending original operations survive restart. No OAuth code/URL, credential,
/// hashes or account observation payload is selected. Fixed bounded page.
pub(crate) async fn pending(database: &Database, principal: &str) -> anyhow::Result<Vec<Summary>> {
    Ok(sqlx::query_as("select a.id,a.provider_id,a.account_id,a.auth_kind,a.status from provider_connection_attempts a join provider_oauth_scopes s on s.attempt_id=a.id join users u on u.id=s.principal_id where s.principal_id=$1 and u.enabled=1 and u.role='admin' and a.status not in ('connected','failed','expired') order by a.updated_at desc,a.id limit 65")
        .bind(principal).fetch_all(database.pool()).await?)
}

/// Actual observed publication revision, including paused or invalid catalogs.
pub(crate) async fn revision(
    database: &Database,
    principal: &str,
    provider: &str,
    account: &str,
) -> anyhow::Result<Option<i64>> {
    Ok(sqlx::query_scalar("select s.revision from provider_account_scopes s join provider_accounts a on a.id=s.account_id where s.principal_id=$1 and a.provider_id=$2 and a.id=$3")
        .bind(principal).bind(provider).bind(account).fetch_optional(database.pool()).await?)
}

pub(crate) async fn revision_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    provider: &str,
    account: &str,
) -> anyhow::Result<Option<i64>> {
    Ok(sqlx::query_scalar(
        "select s.revision from provider_account_scopes s join provider_accounts a on a.id=s.account_id
         where s.principal_id=$1 and a.provider_id=$2 and a.id=$3",
    )
    .bind(principal)
    .bind(provider)
    .bind(account)
    .fetch_optional(&mut **tx.transaction_mut())
    .await?)
}

/// The account no longer matches the revision used for the edit.
#[derive(Debug)]
pub struct AccountRevisionConflict;

impl std::fmt::Display for AccountRevisionConflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Account edit revision conflict; edits were not overwritten.")
    }
}
impl std::error::Error for AccountRevisionConflict {}

/// Metadata-only CAS; a paused account and credential/catalog payload are
/// untouched. Scope revision and metadata commit together in the same writer.
pub(crate) async fn update_metadata_in(
    tx: &mut crate::storage::db::Transaction<'_>,
    principal: &str,
    request: &kanto_contracts::providers::accounts::UpdateProviderAccountRequest,
    now: i64,
) -> anyhow::Result<i64> {
    let method = kanto_contracts::providers::inventory::find_provider(&request.provider_id)
        .and_then(|spec| spec.method(&request.method))
        .map(|m| m.id)
        .unwrap_or(&request.method);
    let next = request
        .expected_revision
        .checked_add(1)
        .ok_or_else(|| anyhow::anyhow!("Account revision exhausted."))?;
    let id = format!("account-metadata:{}", request.operation_id);
    insert_accepted(
        tx,
        principal,
        &ConnectionAttempt {
            method: String::new(),
            id: id.clone(),
            provider_id: request.provider_id.clone(),
            account_id: Some(request.id.clone()),
            auth_kind: "account_metadata".into(),
            status: "outcome_unknown".into(),
            verification_uri: None,
            user_code: None,
            expires_at: None,
            error: None,
        },
        None,
        now,
    )
    .await?;
    let previous: Option<i64> = sqlx::query_scalar("select model_revision from provider_account_scopes where account_id=$1 and principal_id=$2")
        .bind(&request.id).bind(principal).fetch_optional(&mut **tx.transaction_mut()).await?;
    let changed = sqlx::query("update provider_account_scopes set revision=revision+1,model_revision=model_revision+case when (select enabled from provider_accounts where id=$1) is not $5 or ((select method from provider_accounts where id=$1) is not $6 or (select region from provider_accounts where id=$1) is not $7) then 1 else 0 end,valid=case when ((select method from provider_accounts where id=$1) is not $6 or (select region from provider_accounts where id=$1) is not $7) then false else valid end,observation=case when ((select method from provider_accounts where id=$1) is not $6 or (select region from provider_accounts where id=$1) is not $7) then null else observation end where account_id=$1 and principal_id=$2 and revision=$3 and revision<9223372036854775807 and model_revision<9223372036854775807 and exists(select 1 from provider_accounts a where a.id=$1 and a.provider_id=$4) and exists(select 1 from users u where u.id=$2 and u.enabled=1 and u.role='admin')")
        .bind(&request.id).bind(principal).bind(request.expected_revision).bind(&request.provider_id).bind(request.enabled).bind(method).bind(&request.region).execute(&mut **tx.transaction_mut()).await?.rows_affected();
    if changed != 1 {
        return Err(AccountRevisionConflict.into());
    }
    let changed = sqlx::query("update provider_accounts set label=$1,enabled=$2,updated_at=$3,method=$6,region=$7 where id=$4 and provider_id=$5")
        .bind(&request.label).bind(request.enabled).bind(now).bind(&request.id).bind(&request.provider_id).bind(method).bind(&request.region).execute(&mut **tx.transaction_mut()).await?.rows_affected();
    anyhow::ensure!(changed == 1, "Account changed before metadata update.");
    sqlx::query("update provider_connection_attempts set status='connected' where id=$1 and auth_kind='account_metadata' and status='outcome_unknown'")
        .bind(id).execute(&mut **tx.transaction_mut()).await?;
    let current: (String, i64) = sqlx::query_as(
        "select principal_id,model_revision from provider_account_scopes where account_id=$1",
    )
    .bind(&request.id)
    .fetch_one(&mut **tx.transaction_mut())
    .await?;
    if previous == Some(current.1) {
        let updated = sqlx::query("update provider_quota_samples set revision=$1,payload=json_replace(payload,'$.revision',$1) where account_id=$2 and principal_id=$3 and provider_id=$4 and revision=$5")
            .bind(next).bind(&request.id).bind(principal).bind(&request.provider_id).bind(request.expected_revision)
            .execute(&mut **tx.transaction_mut()).await?.rows_affected();
        if updated != 0 {
            super::usage_reporting::publish_change_in(tx, principal);
        }
    } else {
        tx.publish(
            &current.0,
            AppEvent::DataChanged {
                domain: ChangeDomain::Catalog,
            },
        );
    }
    Ok(next)
}

#[cfg(test)]
async fn update_metadata(
    database: &Database,
    principal: &str,
    request: &kanto_contracts::providers::accounts::UpdateProviderAccountRequest,
    now: i64,
) -> anyhow::Result<i64> {
    let mut tx = database.write_transaction().await?;
    let next = update_metadata_in(&mut tx, principal, request, now).await?;
    tx.commit().await?;
    Ok(next)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn metadata_revision_receipt_and_rollback_preserve_exact_catalog_credentials_and_disabled_state(
    ) {
        let root =
            std::env::temp_dir().join(format!("kanto-account-cas-{:032x}", rand::random::<u128>()));
        std::fs::create_dir(&root).unwrap();
        let store = crate::storage::installed::DurableStore::connect_at("sqlite::memory:", &root)
            .await
            .unwrap();
        store
            .identity()
            .create_initial_admin("owner", "owner", "fixture", 1)
            .await
            .unwrap();
        let db = &store.database;
        let account = crate::providers::accounts::ProviderAccount {
            region: String::new(),
            method: String::new(),
            id: "stable".into(),
            provider_id: "custom".into(),
            label: "旧\r\nlabel\n".into(),
            enabled: false,
            credential_present: false,
        };
        super::super::reserve_account(db, "owner", &account, 1)
            .await
            .unwrap();
        super::super::upsert_account(db, &account, Some("serialized:owned-fixture-reference"), 1)
            .await
            .unwrap();
        let catalog = "opaque catalog 字\r\n末\n";
        super::super::publish_account_observation(db, "owner", "stable", catalog, 0, false)
            .await
            .unwrap();
        let original = super::super::publication_payload(db, "owner", "stable")
            .await
            .unwrap()
            .unwrap();
        let request = kanto_contracts::providers::accounts::UpdateProviderAccountRequest {
            region: String::new(),
            method: String::new(),
            operation_id: "metadata-one".into(),
            expected_revision: original.0,
            id: "stable".into(),
            provider_id: "custom".into(),
            label: " 新\r\nlabel\n".into(),
            enabled: false,
        };
        let revision = update_metadata(db, "owner", &request, 2).await.unwrap();
        assert_eq!(revision, original.0 + 1);
        let current = super::super::account_by_id(db, "stable")
            .await
            .unwrap()
            .unwrap();
        assert!(!current.enabled);
        assert!(current.credential_present);
        assert_eq!(current.label, " 新\r\nlabel\n");
        assert_eq!(
            super::super::publication_payload(db, "owner", "stable")
                .await
                .unwrap()
                .unwrap()
                .2
                .as_deref(),
            Some(catalog)
        );
        assert!(
            update_metadata(db, "owner", &request, 3).await.is_err(),
            "same operation is inspect-only"
        );
        let stale = kanto_contracts::providers::accounts::UpdateProviderAccountRequest {
            region: String::new(),
            method: String::new(),
            operation_id: "stale-new-intent".into(),
            label: "must-not-overwrite".into(),
            enabled: true,
            ..request
        };
        assert!(update_metadata(db, "owner", &stale, 3).await.is_err());
        assert!(
            super::super::connection_attempt(db, "account-metadata:stale-new-intent")
                .await
                .unwrap()
                .is_none(),
            "failed local CAS rolls back accepted receipt as well"
        );
        assert_eq!(
            super::super::account_by_id(db, "stable")
                .await
                .unwrap()
                .unwrap(),
            current
        );
        assert_eq!(
            super::super::connection_attempt(db, "account-metadata:metadata-one")
                .await
                .unwrap()
                .unwrap()
                .status,
            "connected"
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn unknown_receipts_allow_new_ids_and_pending_page_is_bounded_and_redacted() {
        let root = std::env::temp_dir().join(format!(
            "kanto-account-pending-{:032x}",
            rand::random::<u128>()
        ));
        std::fs::create_dir(&root).unwrap();
        let store = crate::storage::installed::DurableStore::connect_at("sqlite::memory:", &root)
            .await
            .unwrap();
        store
            .identity()
            .create_initial_admin("owner", "owner", "fixture", 1)
            .await
            .unwrap();
        let db = &store.database;
        let (_caller_root, caller) =
            crate::identity::caller::test_support::caller_for_database(db, "owner").await;
        super::super::reserve_account(
            db,
            "owner",
            &crate::providers::accounts::ProviderAccount {
                region: String::new(),
                method: String::new(),
                id: "stable".into(),
                provider_id: "custom".into(),
                label: "Exact\r\n".into(),
                enabled: false,
                credential_present: false,
            },
            1,
        )
        .await
        .unwrap();
        let effect = ConnectionAttempt {
            method: String::new(),
            id: "credential-edit:original".into(),
            provider_id: "custom".into(),
            account_id: Some("stable".into()),
            auth_kind: "credential_replacement".into(),
            status: "outcome_unknown".into(),
            verification_uri: None,
            user_code: None,
            expires_at: None,
            error: None,
        };
        accept(db, "owner", &effect, 1, &caller).await.unwrap();
        assert!(accept(db, "owner", &effect, 2, &caller).await.is_err());
        accept(
            db,
            "owner",
            &ConnectionAttempt {
                method: String::new(),
                id: "observation-refresh:new-id".into(),
                auth_kind: "observation_refresh".into(),
                ..effect.clone()
            },
            2,
            &caller,
        )
        .await
        .unwrap();
        let sign_in = ConnectionAttempt {
            method: String::new(),
            id: "oauth-original".into(),
            provider_id: "oauth-fixture".into(),
            account_id: None,
            auth_kind: "oauth".into(),
            ..effect.clone()
        };
        accept(db, "owner", &sign_in, 2, &caller).await.unwrap();
        assert!(accept(db, "owner", &sign_in, 3, &caller).await.is_err());
        accept(
            db,
            "owner",
            &ConnectionAttempt {
                method: String::new(),
                id: "oauth-new-id".into(),
                ..sign_in.clone()
            },
            3,
            &caller,
        )
        .await
        .unwrap();
        for original in [&effect, &sign_in] {
            assert_eq!(
                super::super::connection_attempt(db, &original.id)
                    .await
                    .unwrap()
                    .unwrap(),
                *original,
                "a new operation must preserve the old receipt"
            );
        }
        for index in 0..65 {
            accept(
                db,
                "owner",
                &ConnectionAttempt {
                    method: String::new(),
                    id: format!("redirect-{index}"),
                    provider_id: "oauth-fixture".into(),
                    account_id: None,
                    auth_kind: "oauth_redirect".into(),
                    ..effect.clone()
                },
                4,
                &caller,
            )
            .await
            .unwrap();
        }
        assert_eq!(
            pending(db, "owner").await.unwrap().len(),
            65,
            "query retains one overflow marker"
        );
        let page = crate::providers::accounts::service::pending_account_operations(db, "owner")
            .await
            .unwrap();
        assert!(page.has_more);
        assert_eq!(page.operations.len(), 64);
        let wire = serde_json::to_string(&page).unwrap();
        assert!(
            !wire.contains("verification_uri")
                && !wire.contains("user_code")
                && !wire.contains("credential\":")
                && !wire.contains("hash")
        );
        assert!(pending(db, "foreign").await.unwrap().is_empty());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn journal_claim_is_one_winner_and_settlement_links_discovered_account_without_secrets() {
        let root = std::env::temp_dir().join(format!(
            "kanto-account-journal-{:032x}",
            rand::random::<u128>()
        ));
        std::fs::create_dir(&root).unwrap();
        let store = crate::storage::installed::DurableStore::connect_at("sqlite::memory:", &root)
            .await
            .unwrap();
        store
            .identity()
            .create_initial_admin("owner", "owner", "fixture", 1)
            .await
            .unwrap();
        let db = &store.database;
        let (_caller_root, caller) =
            crate::identity::caller::test_support::caller_for_database(db, "owner").await;
        let mut attempt = ConnectionAttempt {
            method: String::new(),
            id: "oauth-owned".into(),
            provider_id: "custom".into(),
            account_id: None,
            auth_kind: "oauth".into(),
            status: "outcome_unknown".into(),
            verification_uri: None,
            user_code: None,
            expires_at: None,
            error: None,
        };
        let mut changes = db.signals().subscribe();
        accept(db, "owner", &attempt, 1, &caller).await.unwrap();
        let accepted = changes.try_recv().unwrap();
        assert_eq!(accepted.principal, "owner");
        assert_eq!(
            accepted.event,
            AppEvent::DataChanged {
                domain: ChangeDomain::Accounts
            }
        );
        assert!(accept(db, "owner", &attempt, 2, &caller).await.is_err());
        assert!(accept(
            db,
            "foreign",
            &ConnectionAttempt {
                method: String::new(),
                id: "foreign".into(),
                ..attempt.clone()
            },
            2,
            &caller,
        )
        .await
        .is_err());
        assert!(changes.try_recv().is_err());
        attempt.error = Some("Try again".into());
        settle(db, "owner", &attempt, 2).await.unwrap();
        assert_eq!(changes.try_recv().unwrap(), accepted);
        settle(db, "owner", &attempt, 2).await.unwrap();
        assert!(
            changes.try_recv().is_err(),
            "unchanged settlement stays quiet"
        );
        let mut tx = db.write_transaction().await.unwrap();
        attempt.status = "failed".into();
        settle_in(&mut tx, "owner", &attempt, 2).await.unwrap();
        tx.rollback().await.unwrap();
        assert!(
            changes.try_recv().is_err(),
            "rolled-back settlement stays quiet"
        );
        super::super::reserve_account(
            db,
            "owner",
            &crate::providers::accounts::ProviderAccount {
                region: String::new(),
                method: String::new(),
                id: "discovered".into(),
                provider_id: "custom".into(),
                label: "原\r\n".into(),
                enabled: false,
                credential_present: false,
            },
            2,
        )
        .await
        .unwrap();
        assert_eq!(
            revision(db, "owner", "custom", "discovered").await.unwrap(),
            Some(0)
        );
        attempt.account_id = Some("discovered".into());
        attempt.error = None;
        attempt.status = "connected".into();
        settle(db, "owner", &attempt, 3).await.unwrap();
        assert_eq!(changes.try_recv().unwrap(), accepted);
        assert!(changes.try_recv().is_err());
        let stored = super::super::connection_attempt(db, "oauth-owned")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(stored.account_id.as_deref(), Some("discovered"));
        assert_eq!(stored.status, "connected");
        attempt.status = "outcome_unknown".into();
        assert!(settle(db, "owner", &attempt, 4).await.is_err());
        assert!(
            stored.verification_uri.is_none()
                && stored.user_code.is_none()
                && stored.error.is_none()
        );
        assert!(super::super::delete_account(db, "custom", "discovered")
            .await
            .unwrap());
        assert!(super::super::connection_attempt(db, "oauth-owned")
            .await
            .unwrap()
            .is_none());
        assert_eq!(
            super::super::oauth_owner(db, "oauth-owned").await.unwrap(),
            None
        );
        assert!(
            accept(
                db,
                "owner",
                &ConnectionAttempt {
                    method: String::new(),
                    account_id: None,
                    ..attempt
                },
                5,
                &caller,
            )
            .await
            .is_err(),
            "retiring the account removes sign-in custody, but the nonce remains spent"
        );
        std::fs::remove_dir_all(root).unwrap();
    }
}
