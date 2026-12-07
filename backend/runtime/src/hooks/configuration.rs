use super::{validation, HookInstallation};
use crate::{
    identity::{caller::AuthenticatedCaller, Principal},
    storage::db::{queries::hooks as q, Database, Transaction},
};
use anyhow::{ensure, Result};
use kanto_contracts::hooks::*;
use sha2::{Digest, Sha256};

pub(crate) async fn authority(
    tx: &mut Transaction<'_>,
    principal: &Principal,
    draft: &HookDraft,
) -> Result<()> {
    ensure!(
        principal.is_admin() && q::scope_authorized(tx, principal.user_id(), &draft.scope).await?,
        HookWriteError::Invalid("Hook scope is no longer authorized.")
    );
    if let Some(directory) = draft.action.directory_id() {
        ensure!(
            q::scope_authorized(
                tx,
                principal.user_id(),
                &HookScope::Project {
                    directory_id: directory.to_owned()
                }
            )
            .await?,
            HookWriteError::Invalid("Hook action project is no longer authorized.")
        );
    }
    if let HookAction::ConnectorNotification { bot_id, .. } = &draft.action {
        ensure!(
            q::scope_authorized(
                tx,
                principal.user_id(),
                &HookScope::Bot {
                    bot_id: bot_id.clone()
                }
            )
            .await?,
            HookWriteError::Invalid("Notification Bot is no longer authorized.")
        );
    }
    Ok(())
}
fn revision(value: i64) -> Result<()> {
    ensure!(
        (0..i64::MAX - 1).contains(&value),
        "Invalid expected hook revision."
    );
    Ok(())
}
fn hash<T: serde::Serialize>(value: &T) -> Result<String> {
    Ok(data_encoding::HEXLOWER.encode(&Sha256::digest(serde_json::to_vec(value)?)))
}
pub async fn require_admin(database: &Database, principal: &Principal) -> Result<()> {
    ensure!(
        principal.is_admin() && q::authorized(database, principal.user_id()).await?,
        "Hooks require current administrator authority."
    );
    Ok(())
}
pub async fn list(
    database: &Database,
    principal: &Principal,
    after: Option<&str>,
) -> Result<Vec<HookDefinition>> {
    require_admin(database, principal).await?;
    if let Some(after) = after {
        validation::id(after)?;
    }
    // Keep definitions visible even after their project/Bot is unavailable; they
    // remain disabled/unusable, never rebound to another identically named scope.
    q::list(database, principal.user_id(), after.unwrap_or_default()).await
}
fn require_support(draft: &HookDraft, installation: &HookInstallation) -> Result<()> {
    let support = validation::support(draft, installation);
    ensure!(support.available, "{}", support.reason);
    Ok(())
}

async fn save_in(
    tx: &mut Transaction<'_>,
    principal: &Principal,
    request: &HookSaveRequest,
    installation: &HookInstallation,
) -> Result<HookDefinition> {
    validation::id(&request.id)
        .and_then(|()| validation::id(&request.mutation_id))
        .and_then(|()| revision(request.expected_revision))
        .and_then(|()| validation::validate(&request.draft))
        .map_err(|_| HookWriteError::Invalid("Check the hook configuration."))?;
    let fingerprint = hash(&("save", request))?;
    if let Some(result) =
        q::mutation(tx, principal.user_id(), &request.mutation_id, &fingerprint).await?
    {
        // Losing scope access can prevent returning a previous result, but it
        // does not mean the original write was rejected.
        authority(tx, principal, &request.draft)
            .await
            .map_err(|_| anyhow::anyhow!("Hook mutation result is unavailable."))?;
        return result
            .into_iter()
            .next()
            .ok_or_else(|| anyhow::anyhow!("Invalid mutation result."));
    }
    authority(tx, principal, &request.draft).await?;
    let existing = q::load(tx, principal.user_id(), &request.id).await?;
    ensure!(
        existing.as_ref().map_or(0, |v| v.definition.revision) == request.expected_revision,
        HookWriteError::Conflict
    );
    let enabled = existing.is_some_and(|v| v.definition.enabled);
    if enabled {
        require_support(&request.draft, installation)?;
    }
    let definition = HookDefinition {
        id: request.id.clone(),
        revision: request.expected_revision + 1,
        enabled,
        draft: request.draft.clone(),
    };
    ensure!(
        q::save(
            tx,
            principal.user_id(),
            &definition,
            request.expected_revision
        )
        .await?,
        HookWriteError::Invalid("Hook save was refused or the hook limit was reached.")
    );
    q::record_mutation(
        tx,
        principal.user_id(),
        &request.mutation_id,
        &fingerprint,
        std::slice::from_ref(&definition),
    )
    .await?;
    Ok(definition)
}
/// A confirmed rejection of a hook configuration write.
#[derive(Debug)]
pub enum HookWriteError {
    Conflict,
    Invalid(&'static str),
}

impl std::fmt::Display for HookWriteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Conflict => "Hook changed or the mutation ID was used for a different change.",
            Self::Invalid(message) => message,
        })
    }
}

impl std::error::Error for HookWriteError {}

pub async fn save(
    caller: &AuthenticatedCaller,
    request: HookSaveRequest,
    installation: &HookInstallation,
) -> Result<HookDefinition> {
    let principal = caller.principal();
    let mut tx = caller
        .resources()
        .store
        .database
        .write_transaction()
        .await?;
    caller.verify_in_transaction(&mut tx).await?;
    let result = save_in(&mut tx, principal, &request, installation).await?;
    tx.commit().await?;
    Ok(result)
}
/// A hook write reached commit, but the caller cannot assume its result.
pub async fn import(
    caller: &AuthenticatedCaller,
    request: HookImportRequest,
) -> Result<Vec<HookDefinition>> {
    let principal = caller.principal();
    ensure!(
        !request.definitions.is_empty() && request.definitions.len() <= 32,
        HookWriteError::Invalid("Import 1–32 reviewed hook definitions.")
    );
    let mut ids = std::collections::HashSet::new();
    let mut mutations = std::collections::HashSet::new();
    ensure!(
        request.definitions.iter().all(|d| {
            d.expected_revision == 0 && ids.insert(&d.id) && mutations.insert(&d.mutation_id)
        }),
        HookWriteError::Invalid("Import needs fresh hook and mutation IDs.")
    );
    let mut tx = caller
        .resources()
        .store
        .database
        .write_transaction()
        .await?;
    caller.verify_in_transaction(&mut tx).await?;
    let mut definitions = Vec::new();
    // Import only accepts fresh definitions, which always start disabled.
    let installation = HookInstallation::default();
    for request in request.definitions {
        definitions.push(save_in(&mut tx, principal, &request, &installation).await?);
    }
    tx.commit().await?;
    Ok(definitions)
}
pub async fn enable(
    caller: &AuthenticatedCaller,
    request: HookEnableRequest,
    installation: &HookInstallation,
) -> Result<HookDefinition> {
    let principal = caller.principal();
    validation::id(&request.id)?;
    validation::id(&request.mutation_id)?;
    revision(request.expected_revision)?;
    let mut tx = caller
        .resources()
        .store
        .database
        .write_transaction()
        .await?;
    caller.verify_in_transaction(&mut tx).await?;
    let fingerprint = hash(&("enable", &request))?;
    if let Some(result) = q::mutation(
        &mut tx,
        principal.user_id(),
        &request.mutation_id,
        &fingerprint,
    )
    .await?
    {
        return result
            .into_iter()
            .next()
            .ok_or_else(|| anyhow::anyhow!("Invalid mutation result."));
    }
    let mut stored = q::load(&mut tx, principal.user_id(), &request.id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("Hook unavailable."))?;
    ensure!(
        stored.definition.revision == request.expected_revision,
        "Hook changed; enable state was not saved."
    );
    // A lost scope may still be disabled; it cannot be enabled under lost grants.
    if request.enabled {
        authority(&mut tx, principal, &stored.definition.draft).await?;
        validation::validate(&stored.definition.draft)?;
        require_support(&stored.definition.draft, installation)?;
    }
    ensure!(
        q::enable(
            &mut tx,
            principal.user_id(),
            &request.id,
            request.expected_revision,
            request.enabled
        )
        .await?,
        "Hook changed; enable state was not saved."
    );
    stored.definition.revision += 1;
    stored.definition.enabled = request.enabled;
    q::record_mutation(
        &mut tx,
        principal.user_id(),
        &request.mutation_id,
        &fingerprint,
        std::slice::from_ref(&stored.definition),
    )
    .await?;
    tx.commit().await?;
    Ok(stored.definition)
}
pub async fn delete(caller: &AuthenticatedCaller, request: HookDeleteRequest) -> Result<()> {
    let principal = caller.principal();
    validation::id(&request.id)?;
    validation::id(&request.mutation_id)?;
    revision(request.expected_revision)?;
    ensure!(
        request.confirmed,
        "Confirm removal on this machine; existing invocation history is retained."
    );
    let mut tx = caller
        .resources()
        .store
        .database
        .write_transaction()
        .await?;
    caller.verify_in_transaction(&mut tx).await?;
    let fingerprint = hash(&("delete", &request))?;
    if q::mutation(
        &mut tx,
        principal.user_id(),
        &request.mutation_id,
        &fingerprint,
    )
    .await?
    .is_some()
    {
        return Ok(());
    }
    ensure!(
        q::retire(
            &mut tx,
            principal.user_id(),
            &request.id,
            request.expected_revision
        )
        .await?,
        "Hook changed or unavailable; removal was not applied."
    );
    q::record_mutation(
        &mut tx,
        principal.user_id(),
        &request.mutation_id,
        &fingerprint,
        &[],
    )
    .await?;
    tx.commit().await
}
/// A hook duplicate request was rejected before writing a new definition.
pub async fn duplicate(
    caller: &AuthenticatedCaller,
    request: HookDuplicateRequest,
) -> Result<HookDefinition> {
    let principal = caller.principal();
    validation::id(&request.source_id)?;
    validation::id(&request.new_id)?;
    validation::id(&request.mutation_id)?;
    let mut tx = caller
        .resources()
        .store
        .database
        .write_transaction()
        .await?;
    caller.verify_in_transaction(&mut tx).await?;
    let fingerprint = hash(&("duplicate", &request))?;
    if let Some(result) = q::mutation(
        &mut tx,
        principal.user_id(),
        &request.mutation_id,
        &fingerprint,
    )
    .await?
    {
        return result
            .into_iter()
            .next()
            .ok_or_else(|| anyhow::anyhow!("Invalid mutation result."));
    }
    let stored = q::load(&mut tx, principal.user_id(), &request.source_id)
        .await?
        .ok_or(HookWriteError::Invalid("Hook unavailable."))?;
    ensure!(
        stored.definition.revision == request.expected_revision,
        HookWriteError::Invalid("Source hook changed; duplication was not applied.")
    );
    let mut draft = stored.definition.draft;
    match &mut draft.action {
        HookAction::Command { command }
        | HookAction::ManagedFormatter { command }
        | HookAction::Check {
            check: HookCheck::Command { command },
        } => command.secrets.clear(),
        _ => {}
    }
    authority(&mut tx, principal, &draft)
        .await
        .map_err(|error| {
            if matches!(
                error.downcast_ref::<HookWriteError>(),
                Some(HookWriteError::Invalid(_))
            ) {
                error.context(HookWriteError::Invalid(
                    "Hook scope is no longer authorized.",
                ))
            } else {
                error
            }
        })?;
    let definition = HookDefinition {
        id: request.new_id,
        revision: 1,
        enabled: false,
        draft,
    };
    ensure!(
        q::save(&mut tx, principal.user_id(), &definition, 0).await?,
        HookWriteError::Invalid("Duplicate identity already exists or hook limit reached.")
    );
    q::record_mutation(
        &mut tx,
        principal.user_id(),
        &request.mutation_id,
        &fingerprint,
        std::slice::from_ref(&definition),
    )
    .await?;
    tx.commit().await?;
    Ok(definition)
}
pub async fn activity(
    database: &Database,
    principal: &Principal,
    request: HookActivityRequest,
) -> Result<HookActivityPage> {
    require_admin(database, principal).await?;
    ensure!(
        (1..=100).contains(&request.limit) && request.before_sequence.is_none_or(|n| n > 0),
        "Invalid hook activity page."
    );
    if let Some(id) = &request.hook_id {
        validation::id(id)?;
    }
    q::activity(database, principal.user_id(), &request).await
}
pub async fn preview_test(
    database: &Database,
    principal: &Principal,
    id: String,
    expected_revision: i64,
    installation: &HookInstallation,
) -> Result<HookTestPreview> {
    require_admin(database, principal).await?;
    validation::id(&id)?;
    let mut tx = database.transaction().await?;
    let stored = q::load(&mut tx, principal.user_id(), &id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("Hook unavailable."))?;
    ensure!(
        stored.definition.revision == expected_revision,
        "Hook changed; inspect the latest test preview."
    );
    authority(&mut tx, principal, &stored.definition.draft).await?;
    let draft = &stored.definition.draft;
    let support = validation::test_support(draft, installation);
    let consequence = if !support.available {
        ""
    } else if matches!(
        draft.action,
        HookAction::Check {
            check: HookCheck::FileExists { .. }
        }
    ) {
        "Checks whether the saved project file exists."
    } else {
        "Runs the saved command without a sandbox. It may change files or use the network."
    };
    Ok(HookTestPreview {
        definition: stored.definition,
        support,
        consequence: consequence.into(),
    })
}
