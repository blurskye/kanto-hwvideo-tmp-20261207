//! Run caller and resource permissions, checked in the effect transaction.
use crate::{
    identity::caller::{OriginalAuthorityCapture, OriginalAuthorityOrigin},
    runs::context::AdmittedRunRequest,
    storage::db::{Database, Transaction},
};

pub(crate) async fn owner_epoch_in(
    tx: &mut Transaction<'_>,
    principal: &str,
) -> anyhow::Result<Option<i64>> {
    Ok(sqlx::query_scalar("select e.epoch from users u join connector_authority_epochs e on e.kind='owner' and e.id=u.id where u.id=$1 and u.enabled=1 and u.role='admin'")
        .bind(principal).fetch_optional(&mut **tx.transaction_mut()).await?)
}

#[derive(sqlx::FromRow)]
struct Binding {
    source_run_id: String,
    depth: i64,
    principal_id: String,
    project_id: Option<String>,
    project_epoch: Option<i64>,
    bot_id: Option<String>,
    bot_epoch: Option<i64>,
}
#[derive(sqlx::FromRow)]
struct Root {
    principal_id: String,
    owner_epoch: i64,
    origin: String,
    session_hash: Option<String>,
    origin_epoch: Option<i64>,
    device_id: Option<String>,
    endpoint_id: Option<String>,
    device_hash: Option<String>,
}
// Persistence checks the domain's already decided equal/narrower invariant;
// it cannot authorize a wider child based only on a public lineage field.
fn narrower(parent: &AdmittedRunRequest, child: &AdmittedRunRequest) -> bool {
    parent.connector_delegation.is_none()
        && child.connector_delegation.is_none()
        && parent.mode != kanto_contracts::runs::AgentRunMode::Plan
        && parent.bot_id == child.bot_id
        && parent.execution_principal == child.execution_principal
        && parent.project_directory_id == child.project_directory_id
        && parent
            .access_scope
            .zip(child.access_scope)
            .is_some_and(|(p, c)| p.permits_child(c))
}
async fn binding_in(tx: &mut Transaction<'_>, run: &str) -> anyhow::Result<Option<Binding>> {
    Ok(sqlx::query_as("select source_run_id,depth,principal_id,project_id,project_epoch,bot_id,bot_epoch from run_original_authority_bindings where run_id=$1")
        .bind(run).fetch_optional(&mut **tx.transaction_mut()).await?)
}
async fn scope_epochs_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    project: Option<&str>,
    bot: Option<&str>,
) -> anyhow::Result<Option<(Option<i64>, Option<i64>)>> {
    Ok(sqlx::query_as("select ep.epoch,eb.epoch from users u left join workspaces w on w.id=$2 and w.principal_id=u.id left join connector_authority_epochs ep on ep.kind='project' and ep.id=w.id left join bots b on b.id=$3 and b.principal_id=u.id left join connector_authority_epochs eb on eb.kind='bot' and eb.id=b.id where u.id=$1 and u.enabled=1 and u.role='admin' and ($2 is null or ep.epoch is not null) and ($3 is null or eb.epoch is not null)")
        .bind(principal).bind(project).bind(bot).fetch_optional(&mut **tx.transaction_mut()).await?)
}
async fn insert_binding_in(
    tx: &mut Transaction<'_>,
    run: &str,
    source: &str,
    parent: Option<&str>,
    depth: i64,
    request: &AdmittedRunRequest,
) -> anyhow::Result<()> {
    let principal = request
        .execution_principal()
        .ok_or_else(|| anyhow::anyhow!("Original run principal is missing."))?;
    let (project_epoch, bot_epoch) = scope_epochs_in(
        tx,
        principal,
        request.project_directory_id(),
        request.bot_id(),
    )
    .await?
    .ok_or_else(|| anyhow::anyhow!("Original run resources are unavailable."))?;
    let changed = sqlx::query("insert into run_original_authority_bindings(run_id,source_run_id,parent_run_id,depth,principal_id,project_id,project_epoch,bot_id,bot_epoch) select $1,$2,$3,$4,$5,$6,$7,$8,$9 from agent_runs r where r.id=$1 and r.chat_id=$10 and r.lifecycle_status='queued' and r.parent_run_id is $3 and coalesce(r.root_run_id,r.id)=$2 and r.depth=$4 and json_extract(r.request_json,'$.execution_principal')=$5")
        .bind(run).bind(source).bind(parent).bind(depth).bind(principal)
        .bind(request.project_directory_id()).bind(project_epoch).bind(request.bot_id()).bind(bot_epoch).bind(request.chat_id)
        .execute(&mut **tx.transaction_mut()).await?.rows_affected();
    anyhow::ensure!(changed == 1, "Original run lineage changed before capture.");
    Ok(())
}

pub(crate) async fn freeze_root_in(
    tx: &mut Transaction<'_>,
    run: &str,
    request: &AdmittedRunRequest,
    capture: &OriginalAuthorityCapture,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        request.connector_delegation.is_none()
            && request.execution_principal() == Some(capture.principal()),
        "Original caller does not own this accepted run."
    );
    let (origin, session, epoch, device, endpoint, hash) = match capture.origin() {
        OriginalAuthorityOrigin::Session { hash, epoch } => (
            "session",
            Some(hash.as_str()),
            Some(*epoch),
            None,
            None,
            None,
        ),
        OriginalAuthorityOrigin::Device {
            id,
            endpoint,
            hash,
            epoch,
        } => (
            "device",
            None,
            Some(*epoch),
            Some(id.as_str()),
            Some(endpoint.as_str()),
            Some(hash.as_str()),
        ),
    };
    sqlx::query("insert into run_original_authority_roots(run_id,principal_id,owner_epoch,origin,session_hash,origin_epoch,device_id,endpoint_id,device_hash) values($1,$2,$3,$4,$5,$6,$7,$8,$9)")
        .bind(run).bind(capture.principal()).bind(capture.owner_epoch()).bind(origin).bind(session).bind(epoch).bind(device).bind(endpoint).bind(hash)
        .execute(&mut **tx.transaction_mut()).await?;
    insert_binding_in(tx, run, run, None, 0, request).await
}

/// Called ONLY after sealed ScheduledSubmission::freeze in the task writer.
/// Not a Principal-only bypass: an exact occurrence-owned capture is required.
pub(crate) async fn freeze_scheduled_in(
    tx: &mut Transaction<'_>,
    run: &str,
    request: &AdmittedRunRequest,
) -> anyhow::Result<()> {
    let principal = request
        .execution_principal()
        .ok_or_else(|| anyhow::anyhow!("Scheduled principal is missing."))?;
    let epoch: Option<i64> = sqlx::query_scalar("select owner_epoch from schedule_effect_authority_captures where run_id=$1 and principal_id=$2")
        .bind(run).bind(principal).fetch_optional(&mut **tx.transaction_mut()).await?;
    let epoch = epoch
        .ok_or_else(|| anyhow::anyhow!("Original scheduled occurrence capture is missing."))?;
    sqlx::query("insert into run_original_authority_roots(run_id,principal_id,owner_epoch,origin) values($1,$2,$3,'schedule')")
        .bind(run).bind(principal).bind(epoch).execute(&mut **tx.transaction_mut()).await?;
    insert_binding_in(tx, run, run, None, 0, request).await
}

/// A continuation attempt inherits its previous root's ORIGINAL accepted
/// authority (the session, device or schedule that first admitted the work),
/// never an observer's fresh login. Its own lineage binding is captured over
/// the continuation's frozen request. The caller then requires `current_in`, so
/// a revoked, expired or changed origin refuses the continuation.
pub(crate) async fn continue_root_in(
    tx: &mut Transaction<'_>,
    previous: &str,
    run: &str,
    request: &AdmittedRunRequest,
) -> anyhow::Result<()> {
    require_current_local_in(tx, previous).await?;
    let copied = sqlx::query("insert into run_original_authority_roots(run_id,principal_id,owner_epoch,origin,session_hash,origin_epoch,device_id,endpoint_id,device_hash) select $2,principal_id,owner_epoch,origin,session_hash,origin_epoch,device_id,endpoint_id,device_hash from run_original_authority_roots where run_id=$1")
        .bind(previous).bind(run).execute(&mut **tx.transaction_mut()).await?.rows_affected();
    anyhow::ensure!(
        copied == 1,
        "The continued attempt has no original accepted authority to inherit."
    );
    insert_binding_in(tx, run, run, None, 0, request).await
}

/// Existing common child freeze calls this in its existing writer. An arbitrary
/// root_run_id, Principal or manually inserted historical parent is insufficient.
pub(crate) async fn inherit_child_if_present_in(
    tx: &mut Transaction<'_>,
    run: &str,
    request: &AdmittedRunRequest,
) -> anyhow::Result<()> {
    inherit_child_in(tx, run, request, None).await
}

pub(crate) async fn inherit_project_message_in(
    tx: &mut Transaction<'_>,
    run: &str,
    request: &AdmittedRunRequest,
    target: crate::runs::project_agent::ProjectAgentDelegation<'_>,
) -> anyhow::Result<()> {
    inherit_child_in(tx, run, request, Some(target)).await
}

async fn inherit_child_in(
    tx: &mut Transaction<'_>,
    run: &str,
    request: &AdmittedRunRequest,
    target: Option<crate::runs::project_agent::ProjectAgentDelegation<'_>>,
) -> anyhow::Result<()> {
    let lineage: Option<(Option<String>, String, i64)> = sqlx::query_as("select parent_run_id,coalesce(root_run_id,id),depth from agent_runs where id=$1 and lifecycle_status='queued'")
        .bind(run).fetch_optional(&mut **tx.transaction_mut()).await?;
    let (parent, root, depth) = lineage
        .ok_or_else(|| anyhow::anyhow!("Queued run disappeared before original capture."))?;
    let Some(parent) = parent else {
        anyhow::ensure!(
            target.is_none(),
            "A project message requires its accepted bot parent."
        );
        return Ok(());
    }; // Root captured by its original accepting owner.
    let parent_row: Option<(String, String)> =
        sqlx::query_as("select request_json,lifecycle_status from agent_runs where id=$1")
            .bind(&parent)
            .fetch_optional(&mut **tx.transaction_mut())
            .await?;
    let (raw, status) =
        parent_row.ok_or_else(|| anyhow::anyhow!("Original parent disappeared."))?;
    anyhow::ensure!(status == "running", "Original parent is not running.");
    let parent_request = AdmittedRunRequest::decode_stored_snapshot(&raw)?;
    anyhow::ensure!(
        match target {
            Some(target) => target.matches_child(&parent_request, request),
            None => request.project_message_grant.is_none() && narrower(&parent_request, request),
        },
        "Child authority must remain equal or narrower."
    );
    anyhow::ensure!(
        current_in(tx, &parent, &parent_request).await?,
        "Original parent authority was revoked or never accepted."
    );
    let accepted = binding_in(tx, &parent)
        .await?
        .ok_or_else(|| anyhow::anyhow!("Original parent binding is missing."))?;
    anyhow::ensure!(
        accepted.source_run_id == root
            && depth == accepted.depth + 1
            && depth <= crate::runs::children::MAX_SUBAGENT_DEPTH
            && request.bot_id() == parent_request.bot_id(),
        "Child does not retain the accepted original root lineage."
    );
    insert_binding_in(tx, run, &root, Some(&parent), depth, request).await
}

/// ONE current predicate for writer checks, queued start, running effects and
/// recovery. Reads all provenance and epochs from the same SQLite snapshot.
pub(crate) async fn current_in(
    tx: &mut Transaction<'_>,
    run: &str,
    request: &AdmittedRunRequest,
) -> anyhow::Result<bool> {
    let Some(binding) = binding_in(tx, run).await? else {
        return Ok(false);
    };
    let source = &binding.source_run_id;
    let owner = &binding.principal_id;
    if request.execution_principal() != Some(owner.as_str())
        || request.project_directory_id() != binding.project_id.as_deref()
        || request.bot_id() != binding.bot_id.as_deref()
        || request.connector_delegation.is_some()
        || scope_epochs_in(
            tx,
            owner,
            binding.project_id.as_deref(),
            binding.bot_id.as_deref(),
        )
        .await?
            != Some((binding.project_epoch, binding.bot_epoch))
    {
        return Ok(false);
    }
    if let Some(made) = request.project_message_grant {
        let (Some(bot), Some(project)) = (binding.bot_id.as_deref(), binding.project_id.as_deref())
        else {
            return Ok(false);
        };
        let Some(bot) = super::super::bots::by_id_in(tx, owner, bot).await? else {
            return Ok(false);
        };
        if !crate::runs::project_agent::current_grant_in(tx, owner, &bot, project, made).await? {
            return Ok(false);
        }
    }
    // A root's resources were checked above. Only workers need the separate
    // root binding check to retain their originating bot's permission boundary.
    if source != run {
        let Some(root_binding) = binding_in(tx, source).await? else {
            return Ok(false);
        };
        if root_binding.principal_id != *owner
            || scope_epochs_in(
                tx,
                owner,
                root_binding.project_id.as_deref(),
                root_binding.bot_id.as_deref(),
            )
            .await?
                != Some((root_binding.project_epoch, root_binding.bot_epoch))
        {
            return Ok(false);
        }
    }
    let original: Option<Root> = sqlx::query_as("select principal_id,owner_epoch,origin,session_hash,origin_epoch,device_id,endpoint_id,device_hash from run_original_authority_roots where run_id=$1")
        .bind(&source).fetch_optional(&mut **tx.transaction_mut()).await?;
    let Some(original) = original else {
        return Ok(false);
    };
    if original.principal_id != *owner
        || owner_epoch_in(tx, &owner).await? != Some(original.owner_epoch)
    {
        return Ok(false);
    }
    let now = i64::try_from(crate::storage::unix_timestamp()?)?;
    match original.origin.as_str() {
        "session" => Ok(sqlx::query_scalar("select exists(select 1 from auth_sessions s join connector_authority_epochs e on e.kind='session' and e.id=s.token_hash where s.user_id=$1 and s.token_hash=$2 and s.expires_at>$3 and e.epoch=$4)")
            .bind(&owner).bind(original.session_hash).bind(now).bind(original.origin_epoch).fetch_one(&mut **tx.transaction_mut()).await?),
        "device" => Ok(sqlx::query_scalar("select exists(select 1 from iroh_devices d join connector_authority_epochs e on e.kind='device' and e.id=d.id where d.user_id=$1 and d.id=$2 and d.endpoint_id=$3 and d.auth_secret_hash=$4 and d.enabled=1 and d.revoked_at is null and e.epoch=$5)")
            .bind(&owner).bind(original.device_id).bind(original.endpoint_id).bind(original.device_hash).bind(original.origin_epoch).fetch_one(&mut **tx.transaction_mut()).await?),
        "schedule" => {
            let Some(original_run) = super::root_reports::original_run_in(tx, &source).await? else {
                return Ok(false);
            };
            let capture: Option<(String, i64, Option<String>, Option<i64>)> = sqlx::query_as("select principal_id,owner_epoch,bot_id,bot_epoch from schedule_effect_authority_captures where run_id=$1")
                .bind(original_run).fetch_optional(&mut **tx.transaction_mut()).await?;
            let Some((principal, epoch, bot, bot_epoch)) = capture else { return Ok(false); };
            Ok(principal == *owner && epoch == original.owner_epoch
                && super::super::schedules::authority::epochs(tx, &owner, bot.as_deref()).await?
                    == Some(super::super::schedules::authority::Epochs { owner: epoch, bot: bot_epoch }))
        },
        _ => Ok(false),
    }
}

/// Parent calls BEFORE its existing conditional run/chat Auto-project rebind,
/// in that SAME writer. Only a once-only authorized root narrowing is permitted;
/// failed subsequent writes roll this binding back. No new session or budget.
pub(crate) async fn bind_auto_project_in(
    tx: &mut Transaction<'_>,
    run: &str,
    original_json: &str,
    updated_json: &str,
) -> anyhow::Result<()> {
    let original = AdmittedRunRequest::decode_stored_snapshot(original_json)?;
    let updated = AdmittedRunRequest::decode_stored_snapshot(updated_json)?;
    let project = updated
        .project_directory_id()
        .ok_or_else(|| anyhow::anyhow!("Auto project binding is missing."))?;
    let mut retained = updated.clone();
    retained.project_directory_id = None;
    anyhow::ensure!(
        original.project_directory_id().is_none()
            && original == retained
            && original
                .access_scope
                .is_some_and(|s| s != kanto_contracts::runs::access::AccessScope::ReadOnly)
            && current_in(tx, run, &original).await?,
        "Auto project binding cannot replace original authority or intent."
    );
    let principal = original
        .execution_principal()
        .ok_or_else(|| anyhow::anyhow!("Original principal is missing."))?;
    let (epoch, _) = scope_epochs_in(tx, principal, Some(project), original.bot_id())
        .await?
        .ok_or_else(|| anyhow::anyhow!("Auto project grant is unavailable."))?;
    let changed = sqlx::query("update run_original_authority_bindings set project_id=$1,project_epoch=$2 where run_id=$3 and source_run_id=$3 and parent_run_id is null and project_id is null and not exists(select 1 from agent_runs c where c.root_run_id=$3 and c.parent_run_id is not null and c.lifecycle_status in ('queued','running','cancelling'))")
        .bind(project).bind(epoch).bind(run)
        .execute(&mut **tx.transaction_mut()).await?.rows_affected();
    anyhow::ensure!(
        changed == 1,
        "Original Auto project binding changed or has active children."
    );
    Ok(())
}

/// Final effect/operation writers can consume the SAME original predicate after
/// acquiring their reservation, without a nested read transaction. Connector
/// callers remain on their sealed delegated checker, never this local path.
pub(crate) async fn require_current_local_in(
    tx: &mut Transaction<'_>,
    run: &str,
) -> anyhow::Result<()> {
    let raw: Option<String> = sqlx::query_scalar("select request_json from agent_runs where id=$1")
        .bind(run)
        .fetch_optional(&mut **tx.transaction_mut())
        .await?;
    let raw = raw.ok_or_else(|| anyhow::anyhow!("Original accepted run is unavailable."))?;
    let request = AdmittedRunRequest::decode_stored_snapshot(&raw)?;
    require_local_snapshot_in(tx, run, &request).await
}

async fn require_local_snapshot_in(
    tx: &mut Transaction<'_>,
    run: &str,
    request: &AdmittedRunRequest,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        request.connector_delegation.is_none() && Box::pin(current_in(tx, run, request)).await?,
        "Original accepted local authority is missing or revoked; no new effect was authorized."
    );
    Ok(())
}

/// The accepted-run predicate for effects that both run kinds may perform: a
/// local run is checked against its owner's session, a connector run against
/// its sender grant.
pub(crate) async fn require_current_run_in(
    tx: &mut Transaction<'_>,
    run: &str,
) -> anyhow::Result<()> {
    let raw: Option<String> = sqlx::query_scalar("select request_json from agent_runs where id=$1")
        .bind(run)
        .fetch_optional(&mut **tx.transaction_mut())
        .await?;
    let raw = raw.ok_or_else(|| anyhow::anyhow!("Accepted run is unavailable."))?;
    let request = AdmittedRunRequest::decode_stored_snapshot(&raw)?;
    match &request.connector_delegation {
        Some(authority) => {
            crate::policy::connector_delegation::require_current(tx, authority).await
        }
        None => require_local_snapshot_in(tx, run, &request).await,
    }
}

#[cfg(test)]
pub(crate) async fn fixture_revoke_session_in(tx: &mut Transaction<'_>, token: &str) {
    sqlx::query("delete from auth_sessions where token_hash=$1")
        .bind(crate::identity::token_hash(token))
        .execute(&mut **tx.transaction_mut())
        .await
        .unwrap();
}

pub(crate) async fn current(
    database: &Database,
    run: &str,
    request: &AdmittedRunRequest,
) -> anyhow::Result<bool> {
    let mut tx = database.transaction().await?;
    let current = Box::pin(current_in(&mut tx, run, request)).await?;
    tx.rollback().await?;
    Ok(current)
}

#[cfg(test)]
mod tests;

/// The launcher already admitted this queued child for capacity, then created
/// its checkout under the original parent tool effect. Bind ONLY that checkout
/// before execution, in the same writer as its conditional snapshot update.
pub(crate) async fn bind_child_worktree_in(
    tx: &mut Transaction<'_>,
    run: &str,
    original: &AdmittedRunRequest,
    updated: &AdmittedRunRequest,
) -> anyhow::Result<()> {
    let mut retained = updated.clone();
    retained.worktree = original.worktree.clone();
    anyhow::ensure!(
        retained == *original
            && updated
                .worktree
                .as_ref()
                .is_some_and(|tree| tree.owner == run)
            && current_in(tx, run, original).await?,
        "Queued worktree binding cannot replace accepted authority or intent."
    );
    let queued: bool = sqlx::query_scalar("select exists(select 1 from agent_runs where id=$1 and parent_run_id is not null and lifecycle_status='queued' and cancel_requested_at is null)")
        .bind(run).fetch_one(&mut **tx.transaction_mut()).await?;
    anyhow::ensure!(queued, "Queued child changed before worktree binding.");
    Ok(())
}
