//! Validate and save pool configuration, aliases and explicit default memberships.

use super::*;
use crate::identity::caller::AuthenticatedCaller;

fn slug(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 80
        && value
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-' || c == b'_')
}
fn validate(draft: &PoolDraft) -> anyhow::Result<()> {
    if !slug(&draft.slug)
        || draft.label.trim().is_empty()
        || draft.label.len() > 256
        || draft.description.len() > 8192
        || draft.members.len() > 128
        || draft.aliases.len() > 64
        || draft.max_alternates > 2
        || !(1..=256).contains(&draft.limits.concurrent_operations)
        || draft
            .limits
            .physical_attempts
            .is_some_and(|n| n == 0 || n > i64::MAX as u64)
        || draft
            .limits
            .reserved_tokens
            .is_some_and(|n| n == 0 || n > i64::MAX as u64)
    {
        return Err(Failure::Invalid(
            "Use a unique lowercase slug, a name and bounded routing/limits.",
        )
        .into());
    }
    let mut members = BTreeSet::new();
    for member in &draft.members {
        if !valid_id(&member.account_id)
            || !valid_id(&member.provider_id)
            || !(1..=1000).contains(&member.weight)
            || !members.insert((&member.provider_id, &member.account_id))
        {
            return Err(Failure::Invalid(
                "Members must be distinct owned accounts with weight 1–1000.",
            )
            .into());
        }
    }
    let mut aliases = BTreeSet::new();
    let mut alias_ids = BTreeSet::new();
    let mut target_ids = BTreeSet::new();
    for alias in &draft.aliases {
        if !slug(&alias.slug)
            || !aliases.insert(&alias.slug)
            || alias.label.trim().is_empty()
            || alias.label.len() > 256
            || alias.declared_identity.trim().is_empty()
            || alias.declared_identity.len() > 512
            || alias.targets.len() > 128
            || alias
                .id
                .as_ref()
                .is_some_and(|v| !valid_id(v) || !alias_ids.insert(v))
        {
            return Err(Failure::Invalid("Each alias needs a unique slug and an explicit same-model identity/version declaration.").into());
        }
        capabilities::validate_requirements(&alias.requirements)?;
        let mut routes = BTreeSet::new();
        for target in &alias.targets {
            if !members.contains(&(&target.provider_id, &target.account_id))
                || !valid_id(&target.model_id)
                || target.weight.is_some_and(|n| !(1..=1000).contains(&n))
                || target
                    .id
                    .as_ref()
                    .is_some_and(|v| !valid_id(v) || !target_ids.insert(v))
                || !routes.insert((&target.account_id, &target.model_id))
            {
                return Err(Failure::Invalid(
                    "Targets must reference distinct member/model routes, not other aliases.",
                )
                .into());
            }
        }
    }
    Ok(())
}
fn assign_ids(draft: &mut PoolDraft, prior: Option<&PoolDraft>) -> anyhow::Result<()> {
    for alias in &mut draft.aliases {
        let previous = match &alias.id {
            Some(id) => Some(
                prior
                    .and_then(|p| p.aliases.iter().find(|a| a.id.as_ref() == Some(id)))
                    .ok_or(Failure::Conflict)?,
            ),
            None => None,
        };
        if alias.id.is_none() {
            alias.id = Some(id());
        }
        for target in &mut alias.targets {
            if let Some(id) = &target.id {
                if previous.is_none_or(|a| !a.targets.iter().any(|t| t.id.as_ref() == Some(id))) {
                    return Err(Failure::Conflict.into());
                }
            } else {
                target.id = Some(id());
            }
        }
    }
    Ok(())
}

pub async fn list(
    database: &Database,
    principal: &str,
    request: ListPools,
) -> anyhow::Result<PoolPage> {
    if !(1..=100).contains(&request.limit) || request.after.as_ref().is_some_and(|s| !valid_id(s)) {
        return Err(Failure::Invalid("Pool page is out of bounds.").into());
    }
    crate::providers::accounts::scoped::provider_principal(database, principal)
        .await
        .map_err(|_| Failure::Denied)?;
    queries::list(database, principal, request.after.as_deref(), request.limit).await
}
pub async fn load(database: &Database, principal: &str, pool_id: &str) -> anyhow::Result<PoolView> {
    if !valid_id(pool_id) {
        return Err(Failure::Denied.into());
    }
    let mut tx = database.transaction().await?;
    authorize(&mut tx, principal).await?;
    queries::load(&mut tx, principal, pool_id)
        .await?
        .ok_or_else(|| Failure::Denied.into())
}
pub async fn activity(
    database: &Database,
    principal: &str,
    request: PoolActivityRequest,
) -> anyhow::Result<PoolActivityPage> {
    if !valid_id(&request.pool_id)
        || !(1..=100).contains(&request.limit)
        || request.after_sequence > i64::MAX as u64
    {
        return Err(Failure::Invalid("Activity page is out of bounds.").into());
    }
    let mut tx = database.transaction().await?;
    authorize(&mut tx, principal).await?;
    if queries::load(&mut tx, principal, &request.pool_id)
        .await?
        .is_none()
    {
        return Err(Failure::Denied.into());
    }
    queries::activity(&mut tx, principal, &request).await
}
pub async fn save(caller: &AuthenticatedCaller, request: SavePool) -> anyhow::Result<PoolView> {
    save_at(caller, request, crate::storage::unix_timestamp()? as i64).await
}
async fn save_at(
    caller: &AuthenticatedCaller,
    request: SavePool,
    now: i64,
) -> anyhow::Result<PoolView> {
    let database = &caller.resources().store.database;
    let principal = caller.principal().user_id();
    validate(&request.draft)?;
    let mut tx = database.write_transaction().await?;
    caller
        .verify_in_transaction(&mut tx)
        .await
        .map_err(|_| Failure::Denied)?;
    let previous = match &request.pool_id {
        Some(id) => queries::load(&mut tx, principal, id).await?,
        None => None,
    };
    if request.expected_revision < 0
        || request.expected_revision == i64::MAX
        || previous.as_ref().map_or(0, |p| p.revision) != request.expected_revision
        || (request.pool_id.is_some() && previous.is_none())
        || previous.as_ref().is_some_and(|p| p.retired)
    {
        return Err(Failure::Conflict.into());
    }
    for member in &request.draft.members {
        if !queries::account_exists(&mut tx, principal, &member.account_id, &member.provider_id)
            .await?
        {
            return Err(Failure::Denied.into());
        }
    }
    let default_provider = previous.as_ref().and_then(|p| p.default_provider.clone());
    if default_provider.as_ref().is_some_and(|provider| {
        request
            .draft
            .members
            .iter()
            .any(|m| &m.provider_id != provider)
    }) {
        return Err(Failure::Invalid("A provider default pool contains only that provider's accounts; use a custom pool for cross-provider aliases.").into());
    }
    let mut draft = request.draft;
    assign_ids(&mut draft, previous.as_ref().map(|p| &p.configuration))?;
    let view = PoolView {
        id: request.pool_id.unwrap_or_else(id),
        revision: request.expected_revision + 1,
        retired: false,
        default_provider,
        configuration: draft,
    };
    if !queries::save(
        &mut tx,
        principal,
        &view,
        request.expected_revision,
        now,
        "save",
    )
    .await?
    {
        return Err(Failure::Conflict.into());
    }
    tx.commit().await?;
    Ok(view)
}
pub async fn retire(
    caller: &AuthenticatedCaller,
    request: PoolRevision,
) -> anyhow::Result<PoolView> {
    let database = &caller.resources().store.database;
    let principal = caller.principal().user_id();
    let mut tx = database.write_transaction().await?;
    caller
        .verify_in_transaction(&mut tx)
        .await
        .map_err(|_| Failure::Denied)?;
    let mut view = queries::load(&mut tx, principal, &request.pool_id)
        .await?
        .ok_or(Failure::Denied)?;
    if view.revision != request.expected_revision || view.retired || view.revision == i64::MAX {
        return Err(Failure::Conflict.into());
    }
    // Retirement retains historical IDs and references. No silent replacement/deletion.
    view.revision += 1;
    view.retired = true;
    if !queries::save(
        &mut tx,
        principal,
        &view,
        request.expected_revision,
        crate::storage::unix_timestamp()? as i64,
        "retire",
    )
    .await?
    {
        return Err(Failure::Conflict.into());
    }
    tx.commit().await?;
    Ok(view)
}
pub async fn duplicate(
    caller: &AuthenticatedCaller,
    request: DuplicatePool,
) -> anyhow::Result<PoolView> {
    let database = &caller.resources().store.database;
    let principal = caller.principal().user_id();
    let source = load(database, principal, &request.source.pool_id).await?;
    if source.revision != request.source.expected_revision || source.retired {
        return Err(Failure::Conflict.into());
    }
    let draft = source.configuration.duplicate(request.slug, request.label);
    // Only nonsecret configuration and references are copied; no default designation.
    save(
        caller,
        SavePool {
            pool_id: None,
            expected_revision: 0,
            draft,
        },
    )
    .await
}
