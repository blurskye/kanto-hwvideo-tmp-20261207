//! Concrete durable admission/settlement queries. No Git or authorization effects.
use super::Database;
use anyhow::{ensure, Context, Result};
use kanto_contracts::projects::git::*;

pub(crate) enum Admission {
    Inserted(GitOperationRecord),
    Existing(GitOperationRecord),
}
#[derive(sqlx::FromRow)]
struct Row {
    sequence: i64,
    runtime_id: String,
    principal_id: String,
    request_id: String,
    project_directory_id: String,
    chat_id: Option<i64>,
    intent_json: String,
    preview_summary: String,
    state_json: String,
    message: String,
    admitted_at: i64,
    updated_at: i64,
}
#[derive(serde::Deserialize)]
struct StoredIntent {
    request_id: String,
    scope: GitScope,
    operation: serde_json::Value,
    expected_state: String,
}
impl StoredIntent {
    fn into_operation(operation: serde_json::Value) -> Result<Option<GitOperation>> {
        let kind = match &operation {
            serde_json::Value::String(kind) => Some(kind),
            serde_json::Value::Object(fields) if fields.len() == 1 => fields.keys().next(),
            _ => None,
        }
        .context("Stored Git operation is malformed; no replay")?;
        match kind.as_str() {
            "SwitchBranch" | "AddWorktree" => Ok(Some(serde_json::from_value(operation)?)),
            _ => Ok(None),
        }
    }
}
impl Row {
    fn record(self) -> Result<GitOperationRecord> {
        let intent: StoredIntent = serde_json::from_str(&self.intent_json)
            .context("Stored Git intent is unreadable; no replay")?;
        let scope = GitScope {
            runtime_id: self.runtime_id,
            project_directory_id: self.project_directory_id,
            chat_id: self.chat_id,
        };
        ensure!(
            intent.scope == scope && intent.request_id == self.request_id,
            "Stored Git intent binding is inconsistent; no replay"
        );
        let operation = StoredIntent::into_operation(intent.operation)?;
        Ok(GitOperationRecord {
            sequence: self.sequence,
            request_id: self.request_id,
            scope,
            principal_id: self.principal_id,
            operation,
            preview_fingerprint: intent.expected_state,
            summary: self.preview_summary,
            state: serde_json::from_str(&self.state_json)?,
            message: self.message,
            admitted_at: self.admitted_at,
            updated_at: self.updated_at,
        })
    }
}
fn identical(stored: &GitOperationRecord, request: &GitApplyRequest) -> Result<()> {
    ensure!(
        stored.request_id == request.request_id
            && stored.scope == request.scope
            && stored.preview_fingerprint == request.expected_state
            && stored.operation.as_ref() == Some(&request.operation),
        "Git request ID was already used with different scope, intent or preview; no effect started."
    );
    Ok(())
}
fn now() -> Result<i64> {
    Ok(crate::storage::unix_timestamp()? as i64)
}
fn state(state: &GitOperationState) -> Result<String> {
    Ok(serde_json::to_string(state)?)
}

/// Called only by installed startup under the physical DB owner lease.
/// Never claims rollback or schedules a replay of an old process.
pub(crate) async fn recover_interrupted(db: &Database) -> Result<()> {
    let mut tx = db.write_transaction().await?;
    sqlx::query("update git_operation_journal set state_json=$1, message=$2, updated_at=$3
        where state_json=$4 and owner_token<>$5")
        .bind(state(&GitOperationState::Unknown)?)
        .bind("Previous execution owner ended without a durable settlement. Git effects may remain; inspect, never replay automatically.")
        .bind(now()?).bind(state(&GitOperationState::EffectInFlight)?).bind(&db.git_owner_token)
        .execute(&mut **tx.transaction_mut()).await?;
    tx.commit().await?;
    Ok(())
}
/// Match before any new repository read/preview: success may have changed it.
/// ID uniqueness includes principal/runtime, but scope mismatch is still rejected.
pub(crate) async fn reconcile(
    db: &Database,
    principal: &str,
    request: &GitApplyRequest,
) -> Result<Option<GitOperationRecord>> {
    let row = sqlx::query_as::<_, Row>("select * from git_operation_journal where runtime_id=$1 and principal_id=$2 and request_id=$3")
        .bind(&request.scope.runtime_id).bind(principal).bind(&request.request_id).fetch_optional(db.pool()).await?;
    row.map(|row| {
        let record = row.record()?;
        identical(&record, request)?;
        Ok(record)
    })
    .transpose()
}
pub(crate) async fn admit(
    db: &Database,
    principal: &str,
    request: &GitApplyRequest,
    summary: &str,
) -> Result<Admission> {
    let timestamp = now()?;
    let mut tx = db.write_transaction().await?;
    // This statement commits before effects. A transaction cannot make Git and
    // SQLite atomic; an unrecorded settlement is deliberately conservative.
    let inserted = sqlx::query_as::<_, Row>("insert into git_operation_journal
        (runtime_id,principal_id,request_id,project_directory_id,chat_id,intent_json,preview_summary,owner_token,state_json,message,admitted_at,updated_at)
        values($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$11)
        on conflict(runtime_id,principal_id,request_id) do nothing returning *")
        .bind(&request.scope.runtime_id).bind(principal).bind(&request.request_id)
        .bind(&request.scope.project_directory_id).bind(request.scope.chat_id)
        .bind(serde_json::to_string(request)?).bind(summary).bind(&db.git_owner_token)
        .bind(state(&GitOperationState::EffectInFlight)?)
        .bind("Admitted before effects. Settlement not recorded; the effect may be in progress or its owner may have been lost. No replay.")
        .bind(timestamp).fetch_optional(&mut **tx.transaction_mut()).await?;
    let admission = if let Some(row) = inserted {
        Admission::Inserted(row.record()?)
    } else {
        let row = sqlx::query_as::<_, Row>("select * from git_operation_journal where runtime_id=$1 and principal_id=$2 and request_id=$3")
            .bind(&request.scope.runtime_id).bind(principal).bind(&request.request_id)
            .fetch_one(&mut **tx.transaction_mut()).await?;
        let record = row.record()?;
        identical(&record, request)?;
        Admission::Existing(record)
    };
    tx.commit().await?;
    Ok(admission)
}
/// Settlement makes the observed effect state immutable. It may be written despite
/// revocation: recording what happened does not authorize another effect.
pub(crate) async fn settle(
    db: &Database,
    principal: &str,
    request: &GitApplyRequest,
    outcome: &GitOperationState,
    message: &str,
) -> Result<GitOperationRecord> {
    ensure!(
        *outcome != GitOperationState::EffectInFlight,
        "Settlement must record an actual outcome"
    );
    let existing = reconcile(db, principal, request)
        .await?
        .context("Git admission missing")?;
    if existing.state != GitOperationState::EffectInFlight {
        return Ok(existing);
    }
    let mut tx = db.write_transaction().await?;
    sqlx::query("update git_operation_journal set state_json=$1,message=$2,updated_at=$3
        where runtime_id=$4 and principal_id=$5 and request_id=$6 and owner_token=$7 and state_json=$8")
        .bind(state(outcome)?).bind(message).bind(now()?)
        .bind(&request.scope.runtime_id).bind(principal).bind(&request.request_id).bind(&db.git_owner_token)
        .bind(state(&GitOperationState::EffectInFlight)?).execute(&mut **tx.transaction_mut()).await?;
    tx.commit().await?;
    reconcile(db, principal, request)
        .await?
        .context("Git settlement unavailable")
}
/// Add an observed checkout mismatch without erasing the confirmed Git exit.
pub(crate) async fn note_switch_mismatch(
    db: &Database,
    principal: &str,
    request: &GitApplyRequest,
    message: &str,
) -> Result<GitOperationRecord> {
    let mut tx = db.write_transaction().await?;
    let row = sqlx::query_as::<_, Row>(
        "update git_operation_journal set message=$1,updated_at=$2
        where runtime_id=$3 and principal_id=$4 and request_id=$5 and owner_token=$6
        and state_json=$7 returning *",
    )
    .bind(message)
    .bind(now()?)
    .bind(&request.scope.runtime_id)
    .bind(principal)
    .bind(&request.request_id)
    .bind(&db.git_owner_token)
    .bind(state(&GitOperationState::Succeeded)?)
    .fetch_one(&mut **tx.transaction_mut())
    .await?;
    let record = row.record()?;
    identical(&record, request)?;
    tx.commit().await?;
    Ok(record)
}

pub(crate) async fn get(
    db: &Database,
    principal: &str,
    scope: &GitScope,
    request_id: &str,
) -> Result<Option<GitOperationRecord>> {
    sqlx::query_as::<_, Row>(
        "select * from git_operation_journal where runtime_id=$1 and principal_id=$2
        and project_directory_id=$3 and chat_id is $4 and request_id=$5",
    )
    .bind(&scope.runtime_id)
    .bind(principal)
    .bind(&scope.project_directory_id)
    .bind(scope.chat_id)
    .bind(request_id)
    .fetch_optional(db.pool())
    .await?
    .map(Row::record)
    .transpose()
}
pub(crate) async fn list(
    db: &Database,
    principal: &str,
    scope: &GitScope,
    before: Option<i64>,
    limit: u16,
) -> Result<(Vec<GitOperationRecord>, Option<i64>)> {
    ensure!(
        (1..=100).contains(&limit) && before.is_none_or(|n| n > 0),
        "Invalid Git operation page"
    );
    let rows = sqlx::query_as::<_, Row>(
        "select * from git_operation_journal where runtime_id=$1 and principal_id=$2
        and project_directory_id=$3 and chat_id is $4 and ($5 is null or sequence<$5)
        order by sequence desc limit $6",
    )
    .bind(&scope.runtime_id)
    .bind(principal)
    .bind(&scope.project_directory_id)
    .bind(scope.chat_id)
    .bind(before)
    .bind(i64::from(limit) + 1)
    .fetch_all(db.pool())
    .await?;
    let more = rows.len() > usize::from(limit);
    let records: Vec<_> = rows
        .into_iter()
        .take(usize::from(limit))
        .map(Row::record)
        .collect::<Result<_>>()?;
    let next = if more {
        records.last().map(|r| r.sequence)
    } else {
        None
    };
    Ok((records, next))
}

#[cfg(test)]
mod tests;
