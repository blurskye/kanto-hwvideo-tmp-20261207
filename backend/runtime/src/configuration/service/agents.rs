//! Agent defaults and atomic reassignment of mutable references.
use super::{ensure_admin, stage_verified, Failure};
use crate::identity::{caller::AuthenticatedCaller, Principal};
use crate::resources::RuntimeResources;
use crate::storage::db::{queries, Database, Transaction};
use anyhow::ensure;
use kanto_contracts::{
    configuration::{
        AgentDeletion, AgentSuccessor, Configuration, DeleteAgent, DeletedAgent, StoredAgent,
    },
    providers::{pools::ModelSelection, ThinkingVariant},
};
use std::collections::BTreeSet;

fn successor(configuration: &Configuration, removed: &str) -> Option<AgentSuccessor> {
    let agents = configuration
        .agents
        .iter()
        .filter(|a| a.id != removed && a.is_main_agent);
    let preferred = configuration
        .default_runtime
        .as_ref()
        .map(|v| v.agent_id.as_str());
    let fallback = kanto_contracts::configuration::default_main_agent_id(
        agents.clone().map(|agent| (agent.id.as_str(), true)),
    );
    let agent = agents
        .clone()
        .find(|a| Some(a.id.as_str()) == preferred)
        .or_else(|| agents.clone().find(|a| Some(a.id.as_str()) == fallback))?;
    Some(AgentSuccessor {
        id: agent.id.clone(),
        name: agent.name.clone(),
    })
}

async fn plan(
    tx: &mut Transaction<'_>,
    configuration: &Configuration,
    id: &str,
) -> anyhow::Result<AgentDeletion> {
    ensure!(
        configuration.agents.iter().any(|a| a.id == id),
        Failure::AgentMissing
    );
    Ok(AgentDeletion {
        revision: configuration.revision,
        successor: successor(configuration, id),
        bot_count: queries::bots::count_agent_bots_in(tx, id).await?,
    })
}

/// Preview against one consistent configuration and bot roster.
pub async fn preview_agent_deletion(
    database: &Database,
    principal: &Principal,
    id: &str,
) -> anyhow::Result<AgentDeletion> {
    ensure_admin(principal)?;
    let mut tx = database.transaction().await?;
    let configuration = queries::configuration::load_configuration_in(&mut tx).await?;
    plan(&mut tx, &configuration, id).await
}

/// Delete and move references in the same writer as the revision check.
pub async fn delete_agent(
    resources: &RuntimeResources,
    caller: &AuthenticatedCaller,
    request: DeleteAgent,
) -> anyhow::Result<DeletedAgent> {
    ensure_admin(caller.principal())?;
    ensure!(caller.runtime_matches(resources), Failure::Invalid);
    let database = &resources.store.database;
    let _admission = caller
        .admit_for(
            database,
            caller.principal().user_id(),
            &resources.credentials,
        )
        .await?;
    let mut tx = database.write_transaction().await?;
    caller.verify_in_transaction(&mut tx).await?;
    let mut configuration = queries::configuration::load_configuration_in(&mut tx).await?;
    ensure!(
        configuration.revision == request.expected_revision,
        Failure::Conflict
    );
    let deletion = plan(&mut tx, &configuration, &request.id).await?;
    configuration.agents.retain(|agent| agent.id != request.id);
    stage_verified(&mut tx, caller, &mut configuration).await?;
    caller.verify_in_transaction(&mut tx).await?;
    tx.commit().await?;
    Ok(DeletedAgent {
        configuration,
        deletion,
    })
}

// The same handover applies to whole-document saves so older callers cannot
// leave references dangling by removing an agent through that writer.
pub(super) async fn handover(
    tx: &mut Transaction<'_>,
    current: &Configuration,
    next: &Configuration,
) -> anyhow::Result<()> {
    for removed in current
        .agents
        .iter()
        .filter(|old| !next.agents.iter().any(|a| a.id == old.id))
    {
        let replacement = successor(next, &removed.id);
        let id = replacement.as_ref().map(|agent| agent.id.as_str());
        queries::bots::move_agent_bots_in(tx, &removed.id, id).await?;
        queries::schedules::move_agent_schedules_in(tx, &removed.id, id).await?;
    }
    Ok(())
}

pub(super) fn repair_default(current: &Configuration, next: &mut Configuration) {
    let Some(default) = &next.default_runtime else {
        return;
    };
    let id = &default.agent_id;
    if current.agents.iter().any(|a| &a.id == id) && !next.agents.iter().any(|a| &a.id == id) {
        if let Some(replacement) = successor(next, id) {
            next.default_runtime
                .as_mut()
                .expect("default exists")
                .agent_id = replacement.id;
        } else {
            next.default_runtime = None;
        }
    }
}

fn model_effort(model: &crate::providers::Model) -> ThinkingVariant {
    let variants = &model.thinking_variants;
    if variants.contains(&ThinkingVariant::Medium) {
        ThinkingVariant::Medium
    } else {
        variants
            .iter()
            .copied()
            .find(|v| *v != ThinkingVariant::Default)
            .unwrap_or(ThinkingVariant::None)
    }
}

/// Resolve a missing effort from a published catalog without contacting a provider.
pub(crate) async fn base_effort(
    tx: &mut Transaction<'_>,
    principal: Option<&str>,
    selection: Option<&ModelSelection>,
    provider: &str,
    model: &str,
) -> anyhow::Result<ThinkingVariant> {
    use queries::providers::pools;
    let Some(principal) = principal else {
        return Ok(ThinkingVariant::None);
    };
    let choices = match selection {
        Some(ModelSelection::Direct {
            account_id,
            provider_id,
            model_id,
            ..
        }) => {
            vec![(account_id.clone(), provider_id.clone(), model_id.clone())]
        }
        Some(ModelSelection::PoolAlias {
            pool_id, alias_id, ..
        }) => pools::load(tx, principal, pool_id)
            .await?
            .and_then(|pool| {
                pool.configuration
                    .aliases
                    .into_iter()
                    .find(|alias| alias.id.as_ref() == Some(alias_id))
            })
            .map(|alias| {
                alias
                    .targets
                    .into_iter()
                    .filter(|target| target.enabled)
                    .map(|target| (target.account_id, target.provider_id, target.model_id))
                    .collect()
            })
            .unwrap_or_default(),
        None if !provider.is_empty() && !model.is_empty() => {
            pools::accounts_for_effort_in(tx, principal, provider)
                .await?
                .into_iter()
                .map(|account| (account, provider.to_owned(), model.to_owned()))
                .collect()
        }
        None => Vec::new(),
    };
    for (account, provider, model) in choices {
        if let Some(snapshot) = pools::account_snapshot(tx, principal, &account, true)
            .await?
            .filter(|snapshot| snapshot.provider_id == provider)
        {
            if let Some(found) = snapshot
                .observation
                .as_deref()
                .and_then(|payload| {
                    serde_json::from_str::<crate::providers::accounts::observation::Observation>(
                        payload,
                    )
                    .ok()
                })
                .and_then(|observation| {
                    observation
                        .models
                        .into_iter()
                        .find(|candidate| candidate.id == model)
                })
            {
                return Ok(model_effort(&found));
            }
        }
    }
    // Without an observed catalog, an explicit provider reasoning parameter
    // is not justified. "None" remains a concrete saved effort.
    Ok(ThinkingVariant::None)
}

pub(super) async fn normalize_agents(
    tx: &mut Transaction<'_>,
    owner: Option<&str>,
    agents: &mut [StoredAgent],
) -> anyhow::Result<bool> {
    let mut changed = false;
    for agent in agents {
        if agent.name != agent.name.trim() {
            agent.name = agent.name.trim().to_owned();
            changed = true;
        }
        // Main agents do not use this hint, but a role toggle or upgrade must not erase it.
        if agent.default_thinking_variant.trim().is_empty()
            || agent
                .default_thinking_variant
                .trim()
                .eq_ignore_ascii_case("default")
        {
            agent.default_thinking_variant = base_effort(
                tx,
                owner,
                agent.model_selection.as_ref(),
                &agent.provider,
                &agent.model,
            )
            .await?
            .label()
            .to_owned();
            changed = true;
        }
    }
    Ok(changed)
}

// Older configurations allowed duplicate names. Keep all references by ID and
// choose unused suffixes without renaming an unrelated, already unique name.
pub(super) async fn upgrade_agents(
    tx: &mut Transaction<'_>,
    owner: Option<&str>,
    agents: &mut [StoredAgent],
) -> anyhow::Result<bool> {
    let mut changed = normalize_agents(tx, owner, agents).await?;
    let mut taken: BTreeSet<_> = agents
        .iter()
        .map(|agent| agent.name.to_lowercase())
        .collect();
    let mut seen = BTreeSet::new();
    for agent in agents {
        if seen.insert(agent.name.to_lowercase()) {
            continue;
        }
        for number in 2.. {
            let suffix = format!(" ({number})");
            let mut prefix = agent.name.as_str();
            while prefix.len() + suffix.len() > kanto_contracts::configuration::MAX_AGENT_NAME_BYTES
            {
                let end = prefix.char_indices().next_back().map_or(0, |(i, _)| i);
                prefix = &prefix[..end];
            }
            let candidate = format!("{prefix}{suffix}");
            if taken.insert(candidate.to_lowercase()) {
                agent.name = candidate;
                changed = true;
                break;
            }
        }
    }
    Ok(changed)
}
