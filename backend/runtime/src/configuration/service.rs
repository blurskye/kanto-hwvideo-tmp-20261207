//! Machine configuration policy: the validated, revision-checked CAS document
//! and its legacy assembly. The SQL row and schema stay in
//! `storage::db::queries::configuration`; this owner decides what is valid, who
//! may publish it and how legacy sources become one document.

mod agents;
pub(crate) mod import_profiles;
pub(crate) use agents::base_effort;
pub use agents::{delete_agent, preview_agent_deletion};
pub mod original;

use crate::identity::caller::AuthenticatedCaller;
use crate::identity::Principal;
use crate::resources::RuntimeResources;
use crate::storage::db::{queries, Database};
use anyhow::{ensure, Context};
#[cfg(test)]
use kanto_contracts::configuration::StoredAgent;
use kanto_contracts::configuration::{
    application_language, AppPreferences, Configuration, MAX_CONFIGURATION_BYTES,
};
#[cfg(test)]
use kanto_contracts::conversations::sessions::DefaultRuntimeSelection;
use std::collections::BTreeSet;

#[derive(Debug)]
pub enum Failure {
    Conflict,
    Invalid,
    AgentMissing,
    NoAgentSuccessor,
}
impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Conflict => "configuration conflict",
            Self::Invalid => "invalid configuration",
            Self::AgentMissing => "agent not found",
            Self::NoAgentSuccessor => "no other main agent can take over",
        })
    }
}
impl std::error::Error for Failure {}

fn ensure_admin(principal: &Principal) -> anyhow::Result<()> {
    ensure!(
        principal.is_admin(),
        "Machine configuration requires an enabled administrator."
    );
    Ok(())
}

fn valid_profile_icon(value: &str) -> bool {
    if value.starts_with("data:") {
        kanto_platform::avatar::validate_saved(value).is_ok()
    } else {
        value.len() <= 256
    }
}

fn validate(value: &Configuration) -> anyhow::Result<()> {
    let mut ids = BTreeSet::new();
    let mut names = BTreeSet::new();
    if value.revision < 1
        || value.revision == i64::MAX
        || value
            .machine_name
            .as_deref()
            .is_some_and(|name| !kanto_contracts::configuration::valid_machine_name(name))
        || value.agents.len() > 128
        || value.preferences.display_name.len() > 512
        || !super::prompts::valid(&value.preferences.prompts)
        || !value.preferences.model_rules.valid()
        || !value.preferences.context.valid()
        || !value.preferences.editor.valid()
        || !value.preferences.search.valid()
        || value
            .preferences
            .chat_budget
            .is_some_and(|limits| !limits.valid())
        || !kanto_contracts::configuration::valid_instruction_selection(
            &value.preferences.instruction_bundles,
        )
        || value.agents.iter().any(|a| {
            a.id.is_empty()
                || a.id.len() > 256
                || a.id.chars().any(char::is_control)
                || !ids.insert(&a.id)
                || a.name.trim().is_empty()
                || !names.insert(a.name.trim().to_lowercase())
                || a.name.len() > kanto_contracts::configuration::MAX_AGENT_NAME_BYTES
                || a.prompt.len() > 256 * 1024
                || a.tail.as_ref().is_some_and(|tail| !tail.valid())
                || a.tools.as_ref().is_some_and(|tools| {
                    tools.len() > 512
                        || tools.iter().any(|name| {
                            !kanto_contracts::configuration::AGENT_TOOL_GROUPS
                                .iter()
                                .any(|(id, _)| id == name)
                                && crate::providers::validate_tool_name(name).is_err()
                        })
                })
                || a.description.len() > 8192
                || a.provider.len() > 256
                || a.model.len() > 512
                || !valid_profile_icon(&a.icon)
                || a.default_thinking_variant.len() > 64
        })
        || value.default_runtime.as_ref().is_some_and(|v| {
            v.agent_id.len() > 256 || v.provider_id.len() > 256 || v.model_id.len() > 512
        })
        || serde_json::to_vec(value)?.len() > MAX_CONFIGURATION_BYTES
    {
        return Err(Failure::Invalid.into());
    }
    // Unavailable model/agent pins are preserved: saving an unrelated field cannot
    // silently replace them. Their execution eligibility is checked at admission.
    Ok(())
}

/// Read the canonical document for a verified administrator.
pub async fn load(database: &Database, principal: &Principal) -> anyhow::Result<Configuration> {
    ensure_admin(principal)?;
    queries::configuration::load_configuration(database).await
}

/// Display metadata is optional, even if the rest of the configuration cannot be read.
pub async fn machine_name(database: &Database) -> String {
    #[derive(serde::Deserialize)]
    struct Name {
        machine_name: Option<String>,
    }

    let name = async {
        let (_, payload) = queries::configuration::load(database).await?;
        anyhow::ensure!(
            payload.len() <= MAX_CONFIGURATION_BYTES,
            "Configuration exceeds bounds."
        );
        Ok::<_, anyhow::Error>(serde_json::from_str::<Name>(&payload)?.machine_name)
    }
    .await;
    name.ok()
        .flatten()
        .filter(|name| kanto_contracts::configuration::valid_machine_name(name))
        .unwrap_or_else(crate::configuration::default_machine_name)
}

/// Read the canonical document for internal callers that establish their own access.
pub async fn current(database: &Database) -> anyhow::Result<Configuration> {
    queries::configuration::load_configuration(database).await
}

/// Publish using the ORIGINAL session/device proof from this installation.
/// A Principal snapshot is sufficient for display, never for this write.
pub async fn save_verified(
    resources: &RuntimeResources,
    caller: &AuthenticatedCaller,
    mut value: Configuration,
) -> anyhow::Result<Configuration> {
    ensure!(
        caller.runtime_matches(resources),
        "Configuration caller belongs to another runtime or credential custody."
    );
    // Includes current authentication and the original captured epochs BEFORE
    // waiting. Admission belongs to the existing lifecycle, not another task owner.
    let _admission = caller
        .admit_for(
            &resources.store.database,
            caller.principal().user_id(),
            &resources.credentials,
        )
        .await?;
    let mut tx = resources.store.database.write_transaction().await?;
    // BEGIN IMMEDIATE may wait behind a revocation/configuration writer. Read
    // original authority only after owning that SAME writer; no read upgrade.
    stage_verified(&mut tx, caller, &mut value).await?;
    // A failed check drops/rolls back even an already staged CAS. No provider
    // request, credentials mutation or notifications occur in this transaction.
    caller.verify_in_transaction(&mut tx).await?;
    tx.commit().await?;
    Ok(value)
}

/// The ONE configuration publication path used by both original journaled
/// submissions and the retained authorized internal/test save entry. Caller
/// owns the existing writer and commits any participating journal atomically.
pub(crate) async fn stage_verified(
    tx: &mut crate::storage::db::Transaction<'_>,
    caller: &AuthenticatedCaller,
    value: &mut Configuration,
) -> anyhow::Result<()> {
    caller.verify_in_transaction(tx).await?;
    // Malformed intent is rejected before conflict or grant checks, even
    // when its revision is stale or cannot identify an observation.
    validate(value)?;
    let mut current = queries::configuration::load_configuration_in(tx).await?;
    ensure!(current.revision == value.revision, Failure::Conflict);
    if value.machine_name.is_none() {
        value.machine_name = current.machine_name.clone();
    }
    agents::normalize_agents(tx, Some(caller.principal().user_id()), &mut value.agents).await?;
    agents::repair_default(&current, value);
    validate_changed_default(tx, caller.principal().user_id(), &current, value).await?;
    // Use the prompt routes for the library and bot stacks; they own reference
    // cleanup and bot scope checks. Agent text edits can travel with profiles.
    value.preferences.prompts.library = std::mem::take(&mut current.preferences.prompts.library);
    value.preferences.prompts.bots = std::mem::take(&mut current.preferences.prompts.bots);
    value.preferences.prompts.agents.retain(|id, _| {
        !current.agents.iter().any(|agent| &agent.id == id)
            || value.agents.iter().any(|agent| &agent.id == id)
    });
    {
        let added: Vec<_> = value
            .preferences
            .instruction_bundles
            .iter()
            .filter(|reference| !current.preferences.instruction_bundles.contains(reference))
            .collect();
        // Only new selections require a current grant. Old references can
        // still be removed without resolving them.
        if !added.is_empty() {
            ensure!(
                queries::extension_settings::instruction_selection_current(
                    tx,
                    caller.principal().user_id(),
                    &added,
                )
                .await?,
                Failure::Conflict
            );
        }
    }
    validate_model_windows(
        tx,
        caller.principal().user_id(),
        &current.preferences.model_rules,
        &value.preferences.model_rules,
    )
    .await?;
    caller.verify_in_transaction(tx).await?;
    agents::handover(tx, &current, value).await?;
    stage_prompt_edit(tx, caller, value).await
}

/// Publish a validated edit in the same writer that checked its observed revision.
pub(crate) async fn stage_prompt_edit(
    tx: &mut crate::storage::db::Transaction<'_>,
    caller: &AuthenticatedCaller,
    value: &mut Configuration,
) -> anyhow::Result<()> {
    let (expected, payload) = prepare_payload(value)?;
    caller.verify_in_transaction(tx).await?;
    if queries::configuration::save_in(tx, value.revision, &payload, expected).await? != 1 {
        return Err(Failure::Conflict.into());
    }
    tx.publish(
        caller.principal().user_id(),
        kanto_contracts::events::AppEvent::DataChanged {
            domain: kanto_contracts::events::ChangeDomain::Configuration,
        },
    );
    Ok(())
}

async fn validate_changed_default(
    tx: &mut crate::storage::db::Transaction<'_>,
    principal: &str,
    before: &Configuration,
    after: &Configuration,
) -> anyhow::Result<()> {
    use kanto_contracts::providers::pools::ModelSelection;

    let Some(next) = &after.default_runtime else {
        return Ok(());
    };
    if before.default_runtime.as_ref().is_some_and(|old| {
        old.provider_id == next.provider_id
            && old.model_id == next.model_id
            && old.model_selection == next.model_selection
    }) || after
        .agents
        .iter()
        .any(|agent| agent.id == next.agent_id && !agent.is_main_agent)
    {
        // Keep existing exact pins, and pins on deliberately disabled roles.
        return Ok(());
    }
    match &next.model_selection {
        Some(ModelSelection::Direct {
            provider_id,
            account_id,
            ..
        }) => {
            ensure!(
                next.provider_id.is_empty() || next.provider_id == *provider_id,
                Failure::Invalid
            );
            let account =
                queries::providers::pools::account_snapshot(tx, principal, account_id, false)
                    .await?;
            ensure!(
                account.is_some_and(|account| {
                    account.provider_id == *provider_id
                        && account.enabled
                        && account.valid
                        && crate::providers::adapters::find_adapter(provider_id, &account.method)
                            .is_some_and(|adapter| {
                                account.credential_present || !adapter.requires_credential()
                            })
                }),
                Failure::Invalid
            );
        }
        Some(ModelSelection::PoolAlias { .. }) => {}
        None => ensure!(
            next.provider_id.is_empty()
                || crate::providers::adapters::find_adapter(&next.provider_id, "").is_some(),
            Failure::Invalid
        ),
    }
    Ok(())
}

async fn validate_model_windows(
    tx: &mut crate::storage::db::Transaction<'_>,
    principal: &str,
    before: &kanto_contracts::providers::model_rules::ModelRules,
    after: &kanto_contracts::providers::model_rules::ModelRules,
) -> anyhow::Result<()> {
    let scopes = std::iter::once((None, None, &after.all, Some(&before.all)))
        .chain(
            after
                .providers
                .iter()
                .map(|(id, rule)| (Some(id.as_str()), None, rule, before.providers.get(id))),
        )
        .chain(
            after
                .models
                .iter()
                .map(|(id, rule)| (None, Some(id.as_str()), rule, before.models.get(id))),
        );
    for (provider, model, rule, previous) in scopes {
        let Some(limit) = rule.context_limit else {
            continue;
        };
        if previous.and_then(|rule| rule.context_limit) == Some(limit) {
            continue;
        }
        let window =
            queries::providers::model_rule_window_in(tx, principal, provider, model).await?;
        ensure!(
            window.is_none_or(|window| limit <= window as u64),
            Failure::Invalid
        );
    }
    Ok(())
}

fn prepare_payload(value: &mut Configuration) -> anyhow::Result<(i64, String)> {
    validate(value)?;
    value.preferences.editor.canonicalize_languages();
    value.machine_name = value.machine_name.take().map(|name| name.trim().to_owned());
    let expected = value.revision;
    value.revision += 1;
    let payload = serde_json::to_string(value)?;
    // The increment can add a byte; bound the actual persisted payload too.
    if payload.len() > MAX_CONFIGURATION_BYTES {
        return Err(Failure::Invalid.into());
    }
    Ok((expected, payload))
}

/// Crate-local low-level fixture setup only; absent from production, including
/// test-support builds. Public/internal runtime composition uses save_verified.
#[cfg(test)]
pub(crate) async fn save_unchecked(
    database: &Database,
    mut value: Configuration,
) -> anyhow::Result<Configuration> {
    let mut tx = database.write_transaction().await?;
    let (expected, payload) = prepare_payload(&mut value)?;
    if queries::configuration::save_in(&mut tx, value.revision, &payload, expected).await? != 1 {
        return Err(Failure::Conflict.into());
    }
    tx.commit().await?;
    Ok(value)
}

fn upgrade_saved_preferences(preferences: &mut AppPreferences) -> bool {
    let editor = &mut preferences.editor;
    let old_count = editor.language_servers.len();
    let had_aliases = editor
        .language_servers
        .iter()
        .any(|choice| application_language(&choice.language) != choice.language.as_str());
    editor.canonicalize_languages();
    let mut languages = BTreeSet::new();
    editor
        .language_servers
        .retain(|choice| languages.insert(choice.language.clone()));

    let search = &mut preferences.search;
    let old_search = search.clone();
    let canonical_providers: BTreeSet<_> = old_search
        .providers
        .iter()
        .filter(|id| id.as_str() == id.trim())
        .map(String::as_str)
        .collect();
    let mut providers = BTreeSet::new();
    search.providers.retain_mut(|id| {
        let trimmed = id.trim();
        if id.as_str() != trimmed {
            if canonical_providers.contains(trimmed) {
                return false;
            }
            *id = trimmed.to_owned();
        }
        providers.insert(id.clone())
    });

    let mut padded = Vec::new();
    for (model, provider) in std::mem::take(&mut search.model_overrides) {
        let provider = provider.trim().to_owned();
        if model.as_str() == model.trim() {
            search.model_overrides.insert(model, provider);
        } else {
            padded.push((model.trim().to_owned(), provider));
        }
    }
    for (model, provider) in padded {
        search.model_overrides.entry(model).or_insert(provider);
    }
    if let Some(model) = &mut search.combine_model {
        model.provider_id = model.provider_id.trim().to_owned();
        model.model_id = model.model_id.trim().to_owned();
    }

    had_aliases || editor.language_servers.len() != old_count || *search != old_search
}

/// Create the CAS table and seed it from legacy normalized tables once.
/// Retained profiles keep their IDs; built-in profiles are seeded only once.
pub async fn migrate(database: &Database) -> anyhow::Result<()> {
    queries::configuration::create_table(database).await?;
    if queries::configuration::exists(database).await? {
        let mut tx = database.write_transaction().await?;
        let upgraded = queries::configuration::upgrade_document_in(&mut tx).await?;
        let rules_changed = queries::configuration::upgrade_model_rules_in(
            &mut tx,
            queries::configuration::ModelRuleDocument::Machine,
        )
        .await?
            != 0;
        let prompts_upgraded = crate::storage::db::migrations::prompts::upgrade_in(&mut tx).await?;
        let mut current = queries::configuration::load_configuration_in(&mut tx).await?;
        let preferences_changed = upgrade_saved_preferences(&mut current.preferences);
        let reviewer_added = seed_reviewer(&mut current.agents);
        let owner = queries::configuration::migration_owner_in(&mut tx).await?;
        let agents_changed =
            agents::upgrade_agents(&mut tx, owner.as_deref(), &mut current.agents).await?;
        if !preferences_changed && !agents_changed && !reviewer_added && !rules_changed {
            return if upgraded || prompts_upgraded {
                tx.commit().await
            } else {
                tx.rollback().await
            };
        }
        let expected = current.revision;
        current.revision = expected
            .checked_add(1)
            .context("Configuration revision exhausted")?;
        let payload = serde_json::to_string(&current)?;
        ensure!(
            payload.len() <= MAX_CONFIGURATION_BYTES,
            "Existing configuration exceeds bounds; no data was removed."
        );
        ensure!(
            queries::configuration::save_in(&mut tx, current.revision, &payload, expected).await?
                == 1,
            "Configuration changed during startup"
        );
        return tx.commit().await;
    }
    let (preferences, previous) =
        queries::configuration::load_bootstrap_preferences(database).await?;
    let mut value = Configuration {
        revision: 1,
        machine_name: Some(crate::configuration::default_machine_name()),
        preferences,
        agents: queries::registry::list_agents(database).await?,
        default_runtime: queries::conversations::legacy_load_default_runtime(database).await?,
    };
    seed_reviewer(&mut value.agents);
    let mut tx = database.transaction().await?;
    let owner = queries::configuration::migration_owner_in(&mut tx).await?;
    agents::upgrade_agents(&mut tx, owner.as_deref(), &mut value.agents).await?;
    tx.commit().await?;
    upgrade_saved_preferences(&mut value.preferences);
    if !previous.is_empty() {
        value.set_primary_agent_prompt_text(previous);
    }
    crate::storage::db::migrations::prompts::seed(
        &mut value,
        i64::try_from(crate::storage::unix_timestamp()?)?,
    );
    // Migration preserves even historically unavailable values. New writes validate.
    let payload = serde_json::to_string(&value)?;
    ensure!(
        payload.len() <= MAX_CONFIGURATION_BYTES,
        "Existing configuration exceeds bounds; migration requires review, no data was removed."
    );
    queries::configuration::insert_if_absent(database, &payload).await?;
    let mut tx = database.write_transaction().await?;
    crate::storage::db::migrations::prompts::upgrade_in(&mut tx).await?;
    tx.commit().await
}

#[cfg(test)]
#[test]
fn reviewer_seed_only_adds_the_missing_agent() {
    let mut agents = Vec::new();
    assert!(seed_reviewer(&mut agents));
    assert!(!agents[0].is_main_agent && !agents[0].is_subagent && agents[0].model.is_empty());
    agents[0].model = "my-model".into();
    assert!(!seed_reviewer(&mut agents));
    assert_eq!(agents[0].model, "my-model");
}

fn seed_reviewer(agents: &mut Vec<kanto_contracts::configuration::StoredAgent>) -> bool {
    if agents
        .iter()
        .any(|agent| agent.id == kanto_contracts::configuration::REVIEWER_AGENT_ID)
    {
        return false;
    }
    agents.push(queries::registry::reviewer_agent());
    true
}

/// Crate-local fixture setup; not a production/bootstrap authority shortcut.
#[cfg(test)]
pub(crate) async fn save_agent(database: &Database, agent: &StoredAgent) -> anyhow::Result<()> {
    let mut value = queries::configuration::load_configuration(database).await?;
    if let Some(current) = value.agents.iter_mut().find(|a| a.id == agent.id) {
        *current = agent.clone();
    } else {
        value.agents.push(agent.clone());
    }
    save_unchecked(database, value).await?;
    Ok(())
}

/// Crate-local fixture setup; production saves require the original caller.
#[cfg(test)]
pub(crate) async fn save_app_preferences(
    database: &Database,
    preferences: &AppPreferences,
) -> anyhow::Result<()> {
    let mut value = queries::configuration::load_configuration(database).await?;
    value.preferences = AppPreferences {
        display_name: preferences.display_name.trim().to_owned(),
        ..preferences.clone()
    };
    save_unchecked(database, value).await?;
    Ok(())
}

/// Crate-local fixture setup; production saves require the original caller.
#[cfg(test)]
pub(crate) async fn save_default_runtime(
    database: &Database,
    selection: &DefaultRuntimeSelection,
) -> anyhow::Result<()> {
    let mut value = queries::configuration::load_configuration(database).await?;
    value.default_runtime = Some(selection.clone());
    save_unchecked(database, value).await?;
    Ok(())
}

#[cfg(test)]
mod tests;
