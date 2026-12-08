//! Reads and writes behind the attention feed that no other domain owns: seen
//! marks, failed root runs across chats and accounts waiting to be claimed.
use super::runs::observation::VISIBLE_RUN_WHERE;
use crate::storage::db::{Database, Transaction};
use std::collections::BTreeSet;

const SETTLED_AT: &str = "case when instr(r.updated_at,'-')=0 then cast(r.updated_at as integer) else cast(strftime('%s',r.updated_at) as integer) end";
const REQUEST: &str = "case when json_valid(r.request_json) then r.request_json end";
const FAILED_ROOTS: &str =
    "join chats c on c.id=r.chat_id join users u on u.id=$1 and u.enabled=true and u.role='admin'
    where r.lifecycle_status='failed' and r.parent_run_id is null and
    json_type(case when json_valid(r.request_json) then r.request_json end,'$.execution_principal')='text'
    and coalesce(json_type(case when json_valid(r.request_json) then r.request_json end,'$.bot_id'),'null') in ('text','null')
    and coalesce(json_type(case when json_valid(r.request_json) then r.request_json end,'$.workspace_id'),'null') in ('text','null')
    and not exists(select 1 from agent_runs later where later.previous_run_id=r.id)
    and not exists(select 1 from run_retry_receipts receipt where receipt.source_run_id=r.id) and ";

/// A root run that failed, with what the feed shows about it.
pub(crate) struct FailedRun {
    pub run_id: String,
    pub chat_id: i64,
    pub title: String,
    pub message: Option<String>,
    pub settled_at: i64,
    pub bot_id: Option<String>,
    pub project_id: Option<String>,
}

/// Failed root runs the principal may see, settled at or after `since`, that no
/// later attempt replaced, excluding failures already seen. Oldest first.
pub(crate) async fn failed_roots(
    database: &Database,
    principal: &str,
    since: i64,
    limit: i64,
) -> anyhow::Result<Vec<FailedRun>> {
    let mut sql = sqlx::QueryBuilder::new("select r.id,r.chat_id,c.title,r.error,");
    sql.push(SETTLED_AT).push(" as settled,coalesce(json_extract(").push(REQUEST).push(",'$.bot_id'),(select cb.bot_id from chat_bots cb where cb.chat_id=c.id order by cb.position,cb.bot_id limit 1)),json_extract(").push(REQUEST).push(",'$.workspace_id') from agent_runs r ");
    sql.push(FAILED_ROOTS)
        .push(VISIBLE_RUN_WHERE)
        .push(" and ")
        .push(SETTLED_AT)
        .push(">=$2")
        .push(" and not exists(select 1 from attention_seen s where s.principal_id=$1 and s.event_id='run-failed:'||r.id) order by settled,r.id limit $3");
    let rows: Vec<(
        String,
        i64,
        String,
        Option<String>,
        i64,
        Option<String>,
        Option<String>,
    )> = sql
        .build_query_as()
        .bind(principal)
        .bind(since)
        .bind(limit)
        .fetch_all(database.pool())
        .await?;
    Ok(rows
        .into_iter()
        .map(
            |(run_id, chat_id, title, message, settled_at, bot_id, project_id)| FailedRun {
                run_id,
                chat_id,
                title,
                message,
                settled_at,
                bot_id,
                project_id,
            },
        )
        .collect())
}

pub(crate) async fn failed_root_is_current(
    tx: &mut Transaction<'_>,
    principal: &str,
    since: i64,
    run: &str,
) -> anyhow::Result<bool> {
    let mut sql = sqlx::QueryBuilder::new("select exists(select 1 from agent_runs r ");
    sql.push(FAILED_ROOTS)
        .push(VISIBLE_RUN_WHERE)
        .push(" and ")
        .push(SETTLED_AT)
        .push(">=$2 and r.id=$3)");
    Ok(sql
        .build_query_scalar()
        .bind(principal)
        .bind(since)
        .bind(run)
        .fetch_one(&mut **tx.transaction_mut())
        .await?)
}

/// Enabled accounts nobody has claimed yet: id, provider and label.
pub(crate) async fn unclaimed_accounts(
    database: &Database,
    limit: i64,
) -> anyhow::Result<Vec<(String, String, String, i64)>> {
    Ok(sqlx::query_as("select a.id,a.provider_id,a.label,a.created_at from provider_accounts a left join provider_account_scopes s on s.account_id=a.id where s.account_id is null and a.enabled=true order by a.label,a.id limit $1")
        .bind(limit)
        .fetch_all(database.pool())
        .await?)
}

/// Every administrator who can have something that needs them.
pub(crate) async fn administrators(database: &Database) -> anyhow::Result<Vec<String>> {
    Ok(
        sqlx::query_scalar("select id from users where role='admin' and enabled=true order by id")
            .fetch_all(database.pool())
            .await?,
    )
}

/// The events among `events` this principal has marked seen.
pub(crate) async fn seen_among(
    database: &Database,
    principal: &str,
    events: &[String],
) -> anyhow::Result<BTreeSet<String>> {
    if events.is_empty() {
        return Ok(BTreeSet::new());
    }
    let rows: Vec<String> = sqlx::query_scalar("select event_id from attention_seen where principal_id=$1 and event_id in (select value from json_each($2))")
        .bind(principal)
        .bind(serde_json::to_string(events)?)
        .fetch_all(database.pool())
        .await?;
    Ok(rows.into_iter().collect())
}

pub(crate) async fn seen_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    event: &str,
) -> anyhow::Result<bool> {
    Ok(sqlx::query_scalar(
        "select exists(select 1 from attention_seen s join users u on u.id=s.principal_id
            where s.principal_id=$1 and s.event_id=$2 and u.enabled=true)",
    )
    .bind(principal)
    .bind(event)
    .fetch_one(&mut **tx.transaction_mut())
    .await?)
}

/// Marks an eligible event seen. Marking it again keeps the first time.
pub(crate) async fn mark_seen(
    tx: &mut Transaction<'_>,
    principal: &str,
    event: &str,
    now: i64,
) -> anyhow::Result<bool> {
    let changed = sqlx::query("insert into attention_seen(principal_id,event_id,seen_at) select $1,$2,$3 where exists(select 1 from users where id=$1 and enabled=true) on conflict(principal_id,event_id) do nothing")
        .bind(principal)
        .bind(event)
        .bind(now)
        .execute(&mut **tx.transaction_mut())
        .await?
        .rows_affected();
    Ok(changed == 1)
}

// A missing run cannot return. Other persistent problems can.
fn seen_expiries() -> sqlx::QueryBuilder<sqlx::Sqlite> {
    let mut query = sqlx::QueryBuilder::new(
        "with expiries as (select s.event_id,case
            when r.id is not null then (",
    );
    query.push(SETTLED_AT).push(
        ")+$2+1
            when s.event_id glob 'run-failed:*' then 0
            when s.event_id glob 'reset:[0-9]*:*' then cast(substr(s.event_id,7) as integer)
            end as expires_at
        from attention_seen s
        left join agent_runs r on s.event_id glob 'run-failed:*' and r.id=substr(s.event_id,12)
        where s.principal_id=$1) ",
    );
    query
}

/// Prune marks that can no longer hide a row, and return the next expiry.
pub(crate) async fn prune_seen(
    database: &Database,
    principal: &str,
    now: i64,
    recent: i64,
) -> anyhow::Result<Option<i64>> {
    let (expired, next): (bool, Option<i64>) = seen_expiries()
        .push("select coalesce(min(expires_at)<=$3,false),min(case when expires_at>$3 then expires_at end) from expiries")
        .build_query_as()
        .bind(principal)
        .bind(recent)
        .bind(now)
        .fetch_one(database.pool())
        .await?;
    if expired {
        let mut tx = database.write_transaction().await?;
        seen_expiries()
            .push("delete from attention_seen where principal_id=$1 and event_id in (select event_id from expiries where expires_at<=$3)")
            .build()
            .bind(principal)
            .bind(recent)
            .bind(now)
            .execute(&mut **tx.transaction_mut())
            .await?;
        tx.commit().await?;
    }
    Ok(next)
}

/// Literal fixture statements for the attention tests, kept beside the owner so
/// no SQL leaves the storage layer.
#[cfg(test)]
pub(crate) mod fixture {
    use crate::storage::db::Database;

    /// A root run in `state` ("running" or "failed"), settled at `updated_at`
    /// (unix seconds), with its chat created on first use.
    pub(crate) async fn run(
        db: &Database,
        id: &str,
        chat: i64,
        owner: &str,
        state: &str,
        error: Option<&str>,
        updated_at: i64,
    ) {
        sqlx::query("insert into chats(id,title) values($1,$2) on conflict(id) do nothing")
            .bind(chat)
            .bind(format!("Chat {chat}"))
            .execute(db.pool())
            .await
            .unwrap();
        sqlx::query("insert into agent_runs(id,chat_id,request_json,status,lifecycle_status,error,updated_at) values($1,$2,$3,$4,$5,$6,$7)")
            .bind(id)
            .bind(chat)
            .bind(serde_json::json!({ "execution_principal": owner }).to_string())
            .bind(if state == "failed" { "failed" } else { "running" })
            .bind(state)
            .bind(error)
            .bind(updated_at.to_string())
            .execute(db.pool())
            .await
            .unwrap();
    }

    /// The run works in `project`, as its request names it.
    pub(crate) async fn in_project(db: &Database, run: &str, project: &str) {
        sqlx::query(
            "update agent_runs set request_json=json_set(request_json,'$.workspace_id',$2) where id=$1",
        )
        .bind(run)
        .bind(project)
        .execute(db.pool())
        .await
        .unwrap();
    }

    pub(crate) async fn retry_of(db: &Database, run: &str, previous: &str) {
        sqlx::query("update agent_runs set previous_run_id=$2 where id=$1")
            .bind(run)
            .bind(previous)
            .execute(db.pool())
            .await
            .unwrap();
    }

    pub(crate) async fn question(
        db: &Database,
        id: &str,
        run: &str,
        chat: i64,
        created_at: i64,
        questions_json: &str,
    ) {
        sqlx::query("insert into pending_questions(id,chat_id,run_id,tool_call_id,questions_json,created_at,status) values($1,$2,$3,'call',$4,$5,'pending')")
            .bind(id)
            .bind(chat)
            .bind(run)
            .bind(questions_json)
            .bind(created_at)
            .execute(db.pool())
            .await
            .unwrap();
    }

    pub(crate) async fn edit_question(db: &Database, id: &str, questions_json: &str) {
        sqlx::query("update pending_questions set questions_json=$2 where id=$1")
            .bind(id)
            .bind(questions_json)
            .execute(db.pool())
            .await
            .unwrap();
    }

    /// The person answered it.
    pub(crate) async fn answer(db: &Database, id: &str) {
        sqlx::query("update pending_questions set status='answered',answered_at=1 where id=$1")
            .bind(id)
            .execute(db.pool())
            .await
            .unwrap();
    }

    /// The run finished and committed a report that reaches `message`.
    pub(crate) async fn report(
        db: &Database,
        run: &str,
        task: i64,
        chat: i64,
        message: i64,
        at: i64,
    ) {
        sqlx::query(
            "update agent_runs set lifecycle_status='completed',status='completed' where id=$1",
        )
        .bind(run)
        .execute(db.pool())
        .await
        .unwrap();
        sqlx::query("insert into task_results(task_id,run_id,chat_id,status,through_message_id,committed_at) values($1,$2,$3,'completed',$4,$5)")
            .bind(task)
            .bind(run)
            .bind(chat)
            .bind(message)
            .bind(at)
            .execute(db.pool())
            .await
            .unwrap();
    }

    pub(crate) async fn account(db: &Database, id: &str, label: &str, claimed_by: Option<&str>) {
        sqlx::query("insert into provider_accounts(id,provider_id,label,enabled,created_at,updated_at) values($1,'p',$2,true,0,0)")
            .bind(id)
            .bind(label)
            .execute(db.pool())
            .await
            .unwrap();
        if let Some(principal) = claimed_by {
            sqlx::query("insert into provider_account_scopes(account_id,principal_id,revision,valid) values($1,$2,1,true)")
                .bind(id)
                .bind(principal)
                .execute(db.pool())
                .await
                .unwrap();
        }
    }

    pub(crate) async fn seen_at(db: &Database, principal: &str, event: &str) -> Option<i64> {
        sqlx::query_scalar(
            "select seen_at from attention_seen where principal_id=$1 and event_id=$2",
        )
        .bind(principal)
        .bind(event)
        .fetch_optional(db.pool())
        .await
        .unwrap()
    }

    pub(crate) async fn seen_count(db: &Database) -> i64 {
        sqlx::query_scalar("select count(*) from attention_seen")
            .fetch_one(db.pool())
            .await
            .unwrap()
    }

    pub(crate) async fn notification_kinds(
        db: &Database,
        principal: &str,
        event: &str,
    ) -> Vec<String> {
        sqlx::query_scalar("select kind_json from device_committed_notifications where principal_id=$1 and event_id=$2")
            .bind(principal)
            .bind(event)
            .fetch_all(db.pool())
            .await
            .unwrap()
    }
}
