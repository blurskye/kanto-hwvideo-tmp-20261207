//! Current provider usage schema and upgrades for existing databases.
use crate::storage::db::Database;

pub async fn migrate(database: &Database) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    sqlx::query("create table if not exists canonical_schema_migrations(version integer primary key,name text not null,applied_at integer not null)").execute(&mut **tx.transaction_mut()).await?;
    // Retain the existing version records, including partially upgraded databases.
    let versions = [(710048_i64, "settings_reset_shared_authority")];
    for (version, expected) in versions {
        let old: Option<String> =
            sqlx::query_scalar("select name from canonical_schema_migrations where version=$1")
                .bind(version)
                .fetch_optional(&mut **tx.transaction_mut())
                .await?;
        anyhow::ensure!(
            old.as_deref().is_none_or(|name| name == expected),
            "Migration version belongs to another owner."
        );
    }
    for statement in [
        "create table if not exists provider_usage_attempts (attempt_id text primary key, logical_id text not null, principal_id text not null, logical_started_at bigint not null, started_at bigint not null, observed_at bigint not null, revision bigint not null check(revision >= 0), provider_id text not null, account_id text not null, pool_id text, alias_id text, model_id text not null, project_id text, agent_id text, operation text not null, origin text not null, outcome text not null, account_label text not null, payload text not null)",
        "create table if not exists provider_quota_samples (account_id text primary key, provider_id text not null, principal_id text not null, subject_key text not null, revision bigint not null, observed_at bigint not null, fresh_until bigint not null, payload text not null)",
        "create table if not exists provider_passive_quota (account_id text primary key references provider_accounts(id) on delete cascade, principal_id text not null, revision bigint not null, observed_at bigint not null, fresh_until bigint not null, payload text not null)",
        "create table if not exists provider_quota_refresh_attempts (account_id text primary key references provider_accounts(id) on delete cascade, principal_id text not null, revision bigint not null, attempted_at bigint not null)",
        "create table if not exists provider_reset_policies (account_id text primary key, principal_id text not null, revision bigint not null, policy text not null default 'manual_only', reserve_count bigint not null default 0, daily_limit bigint, work_limit bigint)",
        "create table if not exists provider_reset_operations (operation_id text primary key, principal_id text not null, provider_id text not null, account_id text not null, subject_key text not null, quota_revision bigint not null, benefit_id text not null, work_id text, state text not null, revision bigint not null default 0, updated_at bigint not null,authority_json text,claimed_at integer,effect_at integer)",
    ] {
        sqlx::query(statement).execute(&mut **tx.transaction_mut()).await?;
    }
    super::bookkeeping::add_column(
        &mut tx,
        "provider_reset_operations",
        "authority_json",
        "alter table provider_reset_operations add column authority_json text",
    )
    .await?;
    super::bookkeeping::add_column(
        &mut tx,
        "provider_reset_operations",
        "claimed_at",
        "alter table provider_reset_operations add column claimed_at integer",
    )
    .await?;
    super::bookkeeping::add_column(
        &mut tx,
        "provider_reset_operations",
        "affected_windows",
        "alter table provider_reset_operations add column affected_windows text",
    )
    .await?;
    if !super::bookkeeping::has_column(&mut tx, "provider_reset_operations", "effect_at").await? {
        // Old dispatches may already have reached the provider. Never infer
        // that a missing guard timestamp means their benefit was unspent.
        sqlx::query("update provider_reset_operations set state='checking_outcome' where state='dispatching'")
            .execute(&mut **tx.transaction_mut()).await?;
        sqlx::query("alter table provider_reset_operations add column effect_at integer")
            .execute(&mut **tx.transaction_mut())
            .await?;
    }
    for statement in [
        "create index if not exists provider_usage_principal_time on provider_usage_attempts(principal_id,logical_started_at,logical_id)",
        "create index if not exists provider_usage_account_time on provider_usage_attempts(principal_id,account_id,started_at)",
        "create index if not exists provider_quota_subject on provider_quota_samples(provider_id,subject_key)",
        "create unique index if not exists provider_reset_subject_flight on provider_reset_operations(provider_id,subject_key) where state in ('claimed','dispatching','checking_outcome','confirmed')",
        "create unique index if not exists provider_reset_benefit_spend on provider_reset_operations(provider_id,subject_key,benefit_id) where state<>'not_consumed'",
        "create unique index if not exists provider_reset_account_flight on provider_reset_operations(account_id) where state in ('claimed','dispatching','checking_outcome','confirmed')",
        "create index if not exists provider_reset_principal on provider_reset_operations(principal_id,account_id,updated_at)",
        "drop trigger if exists settings97_reset_claim_authority",
        "create trigger settings97_reset_claim_authority after insert on provider_reset_operations when new.authority_json is null begin update provider_reset_operations set claimed_at=new.updated_at,authority_json=(select json_group_array(json_object('account',account_id,'scope',scope_revision,'policy',policy_revision)) from (select q.account_id,s.revision as scope_revision,coalesce(p.revision,0) as policy_revision from provider_quota_samples q join provider_accounts a on a.id=q.account_id join provider_account_scopes s on s.account_id=q.account_id left join provider_reset_policies p on p.account_id=q.account_id where q.provider_id=new.provider_id and q.subject_key=new.subject_key order by q.account_id)) where operation_id=new.operation_id; end",
    ] {
        sqlx::query(statement).execute(&mut **tx.transaction_mut()).await?;
    }
    let breakdown_version = 71148101;
    let breakdown_name = "provider_usage_cost_parts";
    if !super::bookkeeping::applied_in(&mut tx, breakdown_version, breakdown_name).await? {
        // Historical attempts have no retained rate card. Don't reprice them at current rates.
        sqlx::query(
            "update provider_usage_attempts set payload=json_set(payload,'$.cost_parts',null)
            where case when json_valid(payload) then json_type(payload)='object'
                and json_type(payload,'$.cost_parts') is null else false end",
        )
        .execute(&mut **tx.transaction_mut())
        .await?;
        super::bookkeeping::record_in(&mut tx, breakdown_version, breakdown_name).await?;
    }
    for (version, name) in versions {
        sqlx::query("insert into canonical_schema_migrations(version,name,applied_at) values($1,$2,$3) on conflict(version) do nothing").bind(version).bind(name).bind(crate::storage::unix_timestamp()? as i64).execute(&mut **tx.transaction_mut()).await?;
    }
    tx.commit().await
}

/// Move persisted native credits out of the money balance list.
pub(super) async fn migrate_codex_credits(database: &Database) -> anyhow::Result<()> {
    sqlx::query(
        "with observations as (
            select s.account_id, case when json_valid(s.observation) then s.observation end as payload
            from provider_account_scopes s join provider_accounts a on a.id=s.account_id
            where a.provider_id='openai' and s.observation is not null
        ), legacy as (
            select account_id, payload,
                (select json_extract(value,'$.available')
                 from json_each(payload,'$.usage.payg.data.balances')
                 where case when type='object' then json_extract(value,'$.id') end='codex-credits'
                 order by key limit 1) as quantity,
                (select json_group_array(json(balance)) from (
                     select value as balance from json_each(payload,'$.usage.payg.data.balances')
                     where case when type='object' then json_extract(value,'$.id') is not 'codex-credits' end
                     order by key
                 )) as balances
            from observations
            where json_extract(payload,'$.usage.payg.status')='available'
              and json_type(payload,'$.usage.payg.data.balances')='array'
              and exists(select 1 from json_each(payload,'$.usage.payg.data.balances')
                         where case when type='object' then json_extract(value,'$.id') end='codex-credits')
        )
        update provider_account_scopes as s
        set observation=json_set(
            case when json_extract(legacy.payload,'$.usage.payg.data.unpriced_credit_quantity') is null
                   and typeof(legacy.quantity) in ('integer','real') and legacy.quantity >= 0
                 then json_set(legacy.payload,'$.usage.payg.data.unpriced_credit_quantity',legacy.quantity)
                 else legacy.payload end,
            '$.usage.payg.data.balances',json(legacy.balances)
        )
        from legacy where legacy.account_id=s.account_id",
    )
    .execute(database.pool())
    .await?;
    Ok(())
}

#[cfg(test)]
mod settings_reset_shared_authority_97_tests {
    use super::*;

    #[tokio::test]
    async fn old_usage_keeps_its_total_without_inventing_a_breakdown() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        crate::storage::db::queries::providers::create_provider_tables(&db)
            .await
            .unwrap();
        migrate(&db).await.unwrap();
        sqlx::query(
            "delete from canonical_schema_migrations where name='provider_usage_cost_parts'",
        )
        .execute(db.pool())
        .await
        .unwrap();
        sqlx::query("insert into provider_usage_attempts(attempt_id,logical_id,principal_id,logical_started_at,started_at,observed_at,revision,provider_id,account_id,model_id,operation,origin,outcome,account_label,payload)
            values('old','old','owner',1,1,2,1,'p','a','m','conversation','chat','succeeded','account',$1)")
            .bind(r#"{"costs":[{"millionths":100}]}"#).execute(db.pool()).await.unwrap();
        migrate(&db).await.unwrap();
        migrate(&db).await.unwrap();
        let raw: String = sqlx::query_scalar(
            "select payload from provider_usage_attempts where attempt_id='old'",
        )
        .fetch_one(db.pool())
        .await
        .unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&raw).unwrap(),
            serde_json::json!({"costs":[{"millionths":100}],"cost_parts":null})
        );
    }

    #[tokio::test]
    async fn rerunnable_addition_preserves_all_prior_custody_and_disabled_seed_bytes() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        crate::storage::db::queries::providers::create_provider_tables(&db)
            .await
            .unwrap();
        sqlx::query("create table if not exists provider_reset_operations (operation_id text primary key, principal_id text not null, provider_id text not null, account_id text not null, subject_key text not null, quota_revision bigint not null, benefit_id text not null, work_id text, state text not null, revision bigint not null default 0, updated_at bigint not null)").execute(db.pool()).await.unwrap();
        sqlx::query("insert into provider_reset_operations(operation_id,principal_id,provider_id,account_id,subject_key,quota_revision,benefit_id,state,revision,updated_at) values('historical','owner','provider','account','subject',1,'benefit','dispatching',1,1)").execute(db.pool()).await.unwrap();
        sqlx::query("create table retained(id text primary key,body blob,enabled boolean)")
            .execute(db.pool())
            .await
            .unwrap();
        let bytes = "\r\n日本 é 👩‍💻\n\n".as_bytes();
        sqlx::query("insert into retained values('memory',$1,false)")
            .bind(bytes)
            .execute(db.pool())
            .await
            .unwrap();
        migrate(&db).await.unwrap();
        migrate(&db).await.unwrap();
        let old:(String,i64,Option<String>,Option<i64>,Option<i64>,Option<String>)=sqlx::query_as("select state,revision,authority_json,claimed_at,effect_at,affected_windows from provider_reset_operations where operation_id='historical'").fetch_one(db.pool()).await.unwrap();
        assert_eq!(old, ("checking_outcome".into(), 1, None, None, None, None));
        let kept: (Vec<u8>, bool) =
            sqlx::query_as("select body,enabled from retained where id='memory'")
                .fetch_one(db.pool())
                .await
                .unwrap();
        assert_eq!(kept, (bytes.to_vec(), false));
    }
}
