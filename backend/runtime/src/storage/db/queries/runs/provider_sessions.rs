//! Private provider IDs and replay locations never enter public run DTOs.
use crate::storage::db::Database;
use anyhow::{ensure, Result};

pub(crate) struct Binding<'a> {
    pub chat: i64,
    pub principal: &'a str,
    pub provider: &'a str,
    pub account: &'a str,
    pub model: &'a str,
    pub compatibility: &'a str,
}
pub(crate) struct Claim {
    pub session: String,
    pub resume: bool,
    pub last_message: i64,
    pub previous_run: Option<String>,
}
const RECOVERY: &str = "Claude SDK session binding changed or the previous attempt did not finish cleanly. Resume requires the original principal, API-key account, exact model, directory, instructions, tool configuration and SDK runtime. Restore that binding or start a new chat for an explicit portable-context handoff; no fresh session or account substitution was attempted.";

pub(crate) async fn for_chat_in(
    tx: &mut crate::storage::db::Transaction<'_>,
    chat: i64,
) -> Result<Vec<String>> {
    Ok(
        sqlx::query_scalar("select session_id from provider_sessions where chat_id=$1 union all select session_id from retired_provider_sessions where chat_id=$1")
            .bind(chat)
            .fetch_all(&mut **tx.transaction_mut())
            .await?,
    )
}

pub(crate) async fn all_sessions(database: &Database) -> Result<Vec<String>> {
    Ok(
        sqlx::query_scalar("select session_id from provider_sessions union all select session_id from retired_provider_sessions")
            .fetch_all(database.pool())
            .await?,
    )
}

#[derive(Debug)]
pub(crate) struct IncompatibleSelection;

impl std::fmt::Display for IncompatibleSelection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(RECOVERY)
    }
}

impl std::error::Error for IncompatibleSelection {}

pub(crate) async fn require_selection(
    database: &Database,
    chat: i64,
    principal: &str,
    provider: &str,
    account: &str,
    model: &str,
) -> Result<()> {
    let old: Option<(String, String, String, String)> = sqlx::query_as("select principal_id,provider_id,account_id,model_id from provider_sessions where chat_id=$1")
        .bind(chat).fetch_optional(database.pool()).await?;
    ensure!(
        old.is_none_or(|(p, id, a, m)| p == principal
            && id == provider
            && a == account
            && m == model),
        IncompatibleSelection
    );
    Ok(())
}
const EXACT_RETRY: &str = "select exists(select 1 from run_retry_receipts where run_id=$1 and chat_id=$2 and source_run_id=$3)";

/// Read only the retained input boundary; validation must precede claiming it.
pub(crate) async fn input_boundary(
    database: &Database,
    run: &str,
    request: &crate::runs::context::AdmittedRunRequest,
) -> Result<Option<i64>> {
    let mut tx = database.transaction().await?;
    if is_exact_retry_in(&mut tx, run, request).await? {
        return Ok(None);
    }
    Ok(
        sqlx::query_scalar("select last_message from provider_sessions where chat_id=$1")
            .bind(request.chat_id)
            .fetch_optional(&mut **tx.transaction_mut())
            .await?,
    )
}

async fn is_exact_retry_in(
    tx: &mut crate::storage::db::Transaction<'_>,
    run: &str,
    request: &crate::runs::context::AdmittedRunRequest,
) -> Result<bool> {
    let Some(retry) = &request.fresh_retry else {
        return Ok(false);
    };
    Ok(sqlx::query_scalar(EXACT_RETRY)
        .bind(run)
        .bind(request.chat_id)
        .bind(&retry.source_run_id)
        .fetch_one(&mut **tx.transaction_mut())
        .await?)
}

pub(crate) async fn claim(database: &Database, binding: Binding<'_>, run: &str) -> Result<Claim> {
    let admitted = crate::runs::service::load_execution(database, run)
        .await?
        .ok_or_else(|| anyhow::anyhow!("Admitted session run unavailable."))?
        .1;
    ensure!(
        admitted.chat_id == binding.chat
            && admitted.execution_principal.as_deref() == Some(binding.principal)
            && admitted.preferred_provider_id.as_deref() == Some(binding.provider)
            && admitted.preferred_account_id.as_deref() == Some(binding.account)
            && admitted.preferred_model_id.as_deref() == Some(binding.model),
        "Protected session differs from the admitted exact selection."
    );
    let mut tx = database.write_transaction().await?;
    ensure!(
        super::original_authority::current_in(&mut tx, run, &admitted).await?,
        "Provider session admission authority changed."
    );
    let old: Option<(String,String,String,String,String,String,String,i64,String)> = sqlx::query_as("select principal_id,provider_id,account_id,model_id,compatibility,session_id,state,last_message,run_id from provider_sessions where chat_id=$1")
        .bind(binding.chat).fetch_optional(&mut **tx.transaction_mut()).await?;
    let old = if is_exact_retry_in(&mut tx, run, &admitted).await? {
        if let Some((principal, _, _, _, _, session, state, _, previous_run)) = &old {
            let terminal_owner = if state == "active" {
                sqlx::query_scalar::<_, bool>("select exists(select 1 from agent_runs where id=$1 and lifecycle_status in ('completed','failed','cancelled','interrupted'))")
                    .bind(previous_run)
                    .fetch_one(&mut **tx.transaction_mut())
                    .await?
            } else {
                false
            };
            // Retain custody of the old files, but never let the new claim read
            // their context. An active or already claimed generation can't rotate.
            ensure!(
                principal == binding.principal
                    && (state != "active" || terminal_owner)
                    && previous_run != run,
                "{RECOVERY}"
            );
            sqlx::query("insert into retired_provider_sessions(session_id,chat_id) values($1,$2)")
                .bind(session)
                .bind(binding.chat)
                .execute(&mut **tx.transaction_mut())
                .await?;
            sqlx::query("delete from provider_sessions where chat_id=$1")
                .bind(binding.chat)
                .execute(&mut **tx.transaction_mut())
                .await?;
        }
        None
    } else {
        old
    };
    let result = if let Some((
        principal,
        provider,
        account,
        model,
        compatibility,
        session,
        state,
        last_message,
        previous_run,
    )) = old
    {
        ensure!(
            principal == binding.principal
                && provider == binding.provider
                && account == binding.account
                && model == binding.model
                && compatibility == binding.compatibility
                && state == "ready"
                && previous_run != run,
            "{RECOVERY}"
        );
        sqlx::query("update provider_sessions set state='active',run_id=$2 where chat_id=$1")
            .bind(binding.chat)
            .bind(run)
            .execute(&mut **tx.transaction_mut())
            .await?;
        Claim {
            session,
            resume: true,
            last_message,
            previous_run: Some(previous_run),
        }
    } else {
        let session = uuid::Uuid::new_v4().to_string();
        sqlx::query("insert into provider_sessions(chat_id,principal_id,provider_id,account_id,model_id,compatibility,session_id,run_id,state) values($1,$2,$3,$4,$5,$6,$7,$8,'active')")
            .bind(binding.chat).bind(binding.principal).bind(binding.provider).bind(binding.account).bind(binding.model).bind(binding.compatibility).bind(&session).bind(run)
            .execute(&mut **tx.transaction_mut()).await?;
        Claim {
            session,
            resume: false,
            last_message: 0,
            previous_run: None,
        }
    };
    tx.commit().await?;
    Ok(result)
}
pub(crate) enum Finish<'a> {
    Ready(i64),
    Interrupted,
    Unsent(Option<&'a str>),
    /// A new session that never passed its init check: retired, so the next turn
    /// starts a new one instead of being refused.
    NeverStarted,
}

pub(crate) async fn finish(
    database: &Database,
    chat: i64,
    run: &str,
    outcome: Finish<'_>,
) -> Result<()> {
    let pool = database.pool();
    let changed = match outcome {
        Finish::Ready(boundary) => {
            sqlx::query("update provider_sessions set state='ready',last_message=$3 where chat_id=$1 and run_id=$2 and state='active'")
                .bind(chat).bind(run).bind(boundary).execute(pool).await?
        }
        Finish::Interrupted => {
            sqlx::query("update provider_sessions set state='interrupted' where chat_id=$1 and run_id=$2 and state='active'")
                .bind(chat).bind(run).execute(pool).await?
        }
        Finish::Unsent(Some(previous_run)) => {
            sqlx::query("update provider_sessions set state='ready',run_id=$3 where chat_id=$1 and run_id=$2 and state='active'")
                .bind(chat).bind(run).bind(previous_run).execute(pool).await?
        }
        Finish::Unsent(None) => {
            sqlx::query("delete from provider_sessions where chat_id=$1 and run_id=$2 and state='active'")
                .bind(chat).bind(run).execute(pool).await?
        }
        Finish::NeverStarted => {
            // Retired, not dropped: the chat keeps custody of whatever the engine
            // wrote, so deleting the chat still removes it.
            let mut tx = database.write_transaction().await?;
            sqlx::query("insert into retired_provider_sessions(session_id,chat_id) select session_id,chat_id from provider_sessions where chat_id=$1 and run_id=$2 and state='active'")
                .bind(chat).bind(run).execute(&mut **tx.transaction_mut()).await?;
            let changed = sqlx::query("delete from provider_sessions where chat_id=$1 and run_id=$2 and state='active'")
                .bind(chat).bind(run).execute(&mut **tx.transaction_mut()).await?;
            tx.commit().await?;
            changed
        }
    };
    ensure!(
        changed.rows_affected() == 1,
        "Protected provider session owner changed during settlement."
    );
    Ok(())
}
/// Interrupt only the binding owned by the abandoned run.
pub(crate) async fn interrupt_abandoned_in(
    tx: &mut crate::storage::db::Transaction<'_>,
    run: &str,
) -> Result<()> {
    sqlx::query("update provider_sessions set state='interrupted' where chat_id=(select chat_id from agent_runs where id=$1) and run_id=$1 and state='active'")
        .bind(run)
        .execute(&mut **tx.transaction_mut())
        .await?;
    Ok(())
}

pub(crate) async fn interrupt_abandoned(database: &Database, run: &str) -> Result<()> {
    let mut tx = database.write_transaction().await?;
    interrupt_abandoned_in(&mut tx, run).await?;
    tx.commit().await
}

pub(crate) async fn has_active_binding(database: &Database, run: &str) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "select exists(select 1 from provider_sessions where chat_id=(select chat_id from agent_runs where id=$1) and run_id=$1 and state='active')",
    )
    .bind(run)
    .fetch_one(database.pool())
    .await?)
}

/// Refuse a wait only when ancestors alone occupy the constrained capacity.
pub(crate) async fn ancestor_blocks_account(
    database: &Database,
    run: &str,
    account: &str,
) -> Result<bool> {
    Ok(sqlx::query_scalar("with recursive ancestors(id) as (select parent_run_id from agent_runs where id=$1 and parent_run_id is not null union select r.parent_run_id from agent_runs r join ancestors a on r.id=a.id where r.parent_run_id is not null), held as (select r.account_id,r.subject_key from provider_route_reservations r join ancestors a on r.run_id=a.id join provider_sessions s on s.run_id=a.id where s.state='active' and r.state in ('reserved','dispatching')) select (select count(*) from held where account_id=$2)>=coalesce((select max_concurrent from provider_route_capacity where capacity_key='account:' || $2),1) or exists(select 1 from provider_route_capacity c where c.capacity_key=(select subject_key from provider_route_subject_bindings where account_id=$2) and (select count(*) from held where subject_key=c.capacity_key)>=c.max_concurrent)")
        .bind(run).bind(account).fetch_one(database.pool()).await?)
}
/// Read only portable input, rejecting oversized tails before building the SDK
/// frame. The transcript boundary includes skipped roles from the same snapshot.
pub(crate) async fn portable_since(
    database: &Database,
    chat: i64,
    after: i64,
    resume: bool,
    byte_limit: usize,
) -> Result<(Vec<(String, String)>, i64)> {
    use futures_util::TryStreamExt as _;

    let mut tx = database.transaction().await?;
    let boundary: i64 =
        sqlx::query_scalar("select coalesce(max(id),$2) from messages where chat_id=$1 and id>$2")
            .bind(chat)
            .bind(after)
            .fetch_one(&mut **tx.transaction_mut())
            .await?;

    let mut input = Vec::new();
    let mut bytes = 0usize;
    let mut rows = sqlx::query_as::<_, (String, Option<String>)>(
        "select m.role,case when length(cast(m.content as blob))<$5 then m.content end
         from messages m where m.chat_id=$1 and m.id>$2 and m.id<=$3
         and (not $4 and m.role in ('user','assistant','tool')
              or $4 and m.role='user'
                 and not exists(select 1 from task_steering s where s.applied_message_id=m.id)
                 and not exists(select 1 from worker_steering s where s.applied_message_id=m.id))
         and not exists(select 1 from unsent_messages u where u.message_id=m.id)
         order by m.id",
    )
    .bind(chat)
    .bind(after)
    .bind(boundary)
    .bind(resume)
    .bind(i64::try_from(byte_limit)?)
    .fetch(&mut **tx.transaction_mut());
    while let Some((role, text)) = rows.try_next().await? {
        let text = text
            .ok_or_else(|| anyhow::anyhow!("Engine frame exceeds its bound; nothing was sent."))?;
        // Count a lower bound, including the per-message wrapper, even for
        // empty transcript rows. The caller checks exact escaping and extras.
        bytes += "Kanto user message:\nKanto conversation ():\n".len() + role.len() + text.len();
        ensure!(
            bytes < byte_limit,
            "Engine frame exceeds its bound; nothing was sent."
        );
        input.push((role, text));
    }
    Ok((input, boundary))
}

/// Save the cumulative SDK observation and its reportable turn delta together.
/// These rows are explicitly SDK sessions, never HTTP attempts or pool charges.
pub(crate) async fn observe(
    database: &Database,
    run: &str,
    metadata: &serde_json::Value,
) -> Result<()> {
    let mut tx = database.write_transaction().await?;
    use kanto_contracts::providers::usage::reporting::*;
    let prompt = metadata["prompt"]
        .as_u64()
        .filter(|p| *p > 0)
        .ok_or_else(|| anyhow::anyhow!("SDK observation has no session turn."))?;
    let id = format!("sdk:{run}:{prompt}");
    let (chat, session, principal, provider, account, model, account_label, request, origin):
        (i64, String, String, String, String, String, String, String, String) = sqlx::query_as("select s.chat_id,s.session_id,s.principal_id,s.provider_id,s.account_id,s.model_id,coalesce(a.label,s.account_id),r.request_json,case when r.parent_run_id is not null then 'worker' when exists(select 1 from prompt_schedule_occurrences o join task_executions t on t.principal_id=o.principal_id and t.operation_id=o.operation_id and t.intent_hash=o.intent_hash where t.run_id=r.id and t.principal_id=s.principal_id) then 'schedule' when exists(select 1 from task_executions t where t.run_id=r.id and t.principal_id=s.principal_id) then 'other' else 'chat' end from provider_sessions s join agent_runs r on r.id=s.run_id left join provider_accounts a on a.id=s.account_id where s.run_id=$1")
        .bind(run).fetch_one(&mut **tx.transaction_mut()).await?;
    let queries =
        super::super::providers::usage_reporting::attempt_in(&mut tx, &principal, &id).await?;
    if queries.is_some() {
        return tx.commit().await;
    }
    let mut observation = metadata.clone();
    observation["session_id"] = serde_json::Value::String(session.clone());
    let payload = serde_json::to_string(&observation)?;
    ensure!(
        payload.len() <= 64 * 1024,
        "SDK aggregate metadata exceeds its bound."
    );
    // An older untagged sample is ambiguous after rotation. Never subtract it
    // from a new session or charge an already resumed session from zero.
    let previous: Option<String> = sqlx::query_scalar("select o.payload_json from provider_session_observations o join agent_runs r on r.id=o.run_id where r.chat_id=$1 and o.session_id=$2 order by o.rowid desc limit 1")
        .bind(chat).bind(&session).fetch_optional(&mut **tx.transaction_mut()).await?;
    let request: serde_json::Value = serde_json::from_str(&request)?;
    let mut previous: Option<serde_json::Value> = previous
        .map(|value| serde_json::from_str(&value))
        .transpose()?;
    if previous.is_none() && request["fresh_retry"].is_null() {
        let unscoped: bool = sqlx::query_scalar("select exists(select 1 from provider_session_observations o join agent_runs r on r.id=o.run_id where r.chat_id=$1 and o.session_id is null)")
            .bind(chat).fetch_one(&mut **tx.transaction_mut()).await?;
        if unscoped {
            previous = Some(serde_json::Value::Null);
        }
    }
    let now = crate::providers::usage_reporting::now();
    let (tokens, costs) = crate::providers::adapters::claude::agent_sdk::input::usage_delta(
        metadata,
        previous.as_ref(),
        now,
    )?;
    let row = AttemptView {
        logical_id: id.clone(),
        attempt_id: id,
        revision: 0,
        logical_started_at: now,
        started_at: now,
        observed_at: now,
        run_id: Some(run.into()),
        project_id: request["project_id"].as_str().map(str::to_owned),
        agent_id: request["agent_id"].as_str().map(str::to_owned),
        operation: "sdk_session".into(),
        origin: serde_json::from_value(serde_json::Value::String(origin))?,
        route: Route {
            provider_id: provider,
            account_id: account,
            account_label,
            model_id: model,
            protocol: "claude_agent_sdk".into(),
            pool_id: None,
            alias_id: None,
            pool_revision: None,
            requested_tier: None,
            observed_tier: None,
        },
        outcome: if metadata["success"] == true {
            Outcome::Succeeded
        } else {
            Outcome::Failed
        },
        duration_ms: None,
        first_token_ms: None,
        generation_ms: None,
        tokens,
        costs,
        cost_parts: None,
        failover_reason: None,
    };
    crate::providers::usage_reporting::validate_attempt(&row)?;
    // The retained session supplies the accepted account/principal binding even
    // if access was revoked while the SDK was returning its final measurement.
    sqlx::query("insert into provider_usage_attempts(attempt_id,logical_id,principal_id,logical_started_at,started_at,observed_at,revision,provider_id,account_id,model_id,project_id,agent_id,operation,origin,outcome,account_label,payload) values($1,$1,$2,$3,$3,$3,0,$4,$5,$6,$7,$8,'sdk_session',$9,$10,$11,$12)")
        .bind(&row.attempt_id).bind(&principal).bind(now).bind(&row.route.provider_id)
        .bind(&row.route.account_id).bind(&row.route.model_id).bind(&row.project_id).bind(&row.agent_id)
        .bind(serde_json::to_value(row.origin)?.as_str().unwrap())
        .bind(serde_json::to_value(row.outcome)?.as_str().unwrap())
        .bind(&row.route.account_label).bind(serde_json::to_string(&row)?)
        .execute(&mut **tx.transaction_mut()).await?;
    sqlx::query("insert into provider_session_observations(run_id,sequence,payload_json,session_id) select $1,coalesce(max(sequence),0)+1,$2,$3 from provider_session_observations where run_id=$1")
        .bind(run).bind(payload).bind(&session).execute(&mut **tx.transaction_mut()).await?;
    tx.commit().await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runs::{admission::original_authority::tests as original, lifecycle};
    #[tokio::test]
    async fn sdk_ancestor_only_blocks_its_own_capacity() {
        let f = original::fixture().await;
        let parent = f.queue("sdk-parent").await;
        let child = f.queue("native-child").await;
        let db = &f.resources.store.database;
        lifecycle::mark_running(db, &parent.run_id).await.unwrap();
        let chat = crate::runs::service::load_execution(db, &parent.run_id)
            .await
            .unwrap()
            .unwrap()
            .1
            .chat_id;
        claim(db, binding(chat, "fixture"), &parent.run_id)
            .await
            .unwrap();
        let pool = db.sqlite_pool().unwrap();
        sqlx::query("update agent_runs set parent_run_id=$1 where id=$2")
            .bind(&parent.run_id)
            .bind(&child.run_id)
            .execute(pool)
            .await
            .unwrap();
        sqlx::query("insert into provider_route_reservations(id,principal_id,run_id,logical_id,ordinal,account_id,tokens,state,route_json,created_at) values('held','owner',$1,'held',1,'original-account',0,'dispatching','{}',0)")
            .bind(&parent.run_id).execute(pool).await.unwrap();
        assert!(
            ancestor_blocks_account(db, &child.run_id, "original-account")
                .await
                .unwrap()
        );
        assert!(
            !ancestor_blocks_account(db, &child.run_id, "independent-account")
                .await
                .unwrap()
        );
        f.close().await;
    }

    fn binding(chat: i64, compatibility: &str) -> Binding<'_> {
        Binding {
            chat,
            principal: "owner",
            provider: "custom",
            account: "original-account",
            model: "original-model",
            compatibility,
        }
    }
    #[tokio::test]
    async fn private_resume_keeps_exact_admitted_binding_and_refuses_uncertain_or_changed_sessions()
    {
        let f = original::fixture().await;
        let first = f.queue("private-session-first").await;
        lifecycle::mark_running(&f.resources.store.database, &first.run_id)
            .await
            .unwrap();
        let database = &f.resources.store.database;
        let chat = crate::runs::service::load_execution(database, &first.run_id)
            .await
            .unwrap()
            .unwrap()
            .1
            .chat_id;
        let initial = claim(database, binding(chat, "captured-config"), &first.run_id)
            .await
            .unwrap();
        assert!(!initial.resume);
        assert!(
            claim(database, binding(chat, "captured-config"), &first.run_id)
                .await
                .is_err(),
            "An active owner cannot reopen its own session."
        );
        let (_, boundary) = portable_since(database, chat, 0, false, 16 * 1024)
            .await
            .unwrap();
        finish(database, chat, &first.run_id, Finish::Ready(boundary))
            .await
            .unwrap();
        assert!(require_selection(
            database,
            chat,
            "owner",
            "custom",
            "different-account",
            "original-model"
        )
        .await
        .is_err());
        assert!(require_selection(
            database,
            chat,
            "owner",
            "claude",
            "original-account",
            "original-model"
        )
        .await
        .is_err());
        lifecycle::settle(
            database,
            &first.run_id,
            lifecycle::TerminalStatus::Completed,
            None,
        )
        .await
        .unwrap();
        let mut intent = original::intent();
        intent.chat_id = chat;
        let second = crate::configuration::chat_budget::queue_saved_chat_fixture(
            &f.context(),
            intent.clone(),
            "private-session-second",
        )
        .await
        .unwrap();
        lifecycle::mark_running(database, &second.run_id)
            .await
            .unwrap();
        assert!(
            claim(database, binding(chat, "different-config"), &second.run_id)
                .await
                .is_err(),
            "A changed configuration never replaces the retained session."
        );
        let resumed = claim(database, binding(chat, "captured-config"), &second.run_id)
            .await
            .unwrap();
        assert!(resumed.resume);
        assert_eq!(resumed.session, initial.session);
        assert_eq!(resumed.last_message, boundary);
        let (new_input, _) = portable_since(database, chat, boundary, true, 16 * 1024)
            .await
            .unwrap();
        assert_eq!(
            new_input.len(),
            1,
            "Only the new public user prompt is imported on resume."
        );
        finish(database, chat, &second.run_id, Finish::Interrupted)
            .await
            .unwrap();
        lifecycle::settle(
            database,
            &second.run_id,
            lifecycle::TerminalStatus::Interrupted,
            Some("Disposable private-session fixture interrupted"),
        )
        .await
        .unwrap();
        let third = crate::configuration::chat_budget::queue_saved_chat_fixture(
            &f.context(),
            intent,
            "private-session-third",
        )
        .await
        .unwrap();
        lifecycle::mark_running(database, &third.run_id)
            .await
            .unwrap();
        assert!(
            claim(database, binding(chat, "captured-config"), &third.run_id)
                .await
                .is_err(),
            "An uncertain session never becomes a silent fresh session."
        );
        lifecycle::settle(
            database,
            &third.run_id,
            lifecycle::TerminalStatus::Interrupted,
            Some("Disposable private-session fixture ended"),
        )
        .await
        .unwrap();
        assert_eq!(f.calls.load(std::sync::atomic::Ordering::SeqCst), 0);
        f.close().await;
    }
}

#[cfg(test)]
mod incremental_tests {
    use super::*;
    #[tokio::test]
    async fn portable_input_loads_only_the_tail_without_decoding_old_payloads() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        crate::storage::db::migrations::canonical::migrate(&db)
            .await
            .unwrap();
        crate::storage::db::test_support::seed_chat(&db, 1).await;
        sqlx::query("with recursive n(i) as (select 1 union all select i+1 from n where i<1000) insert into messages(chat_id,role,content,attachments_json,provider_payload_json) select 1,'user','Old history','invalid old attachments','private replay' from n").execute(db.pool()).await.unwrap();
        let after: i64 = sqlx::query_scalar("select max(id) from messages")
            .fetch_one(db.pool())
            .await
            .unwrap();
        sqlx::query("insert into messages(chat_id,role,content) values(1,'user','New tail'),(1,'runtime_injection','New context')").execute(db.pool()).await.unwrap();
        let (rows, boundary) = portable_since(&db, 1, after, true, 1024).await.unwrap();
        assert_eq!(rows, [(String::from("user"), String::from("New tail"))]);
        assert_eq!(boundary, after + 2);
        let (empty, unchanged) = portable_since(&db, 1, boundary, true, 1024).await.unwrap();
        assert!(empty.is_empty());
        assert_eq!(unchanged, boundary);
    }
}
