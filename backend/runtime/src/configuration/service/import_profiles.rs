//! Append disabled portable profiles without changing existing configuration
//! values, or swap one in for an existing agent the owner chose to replace.
use super::validate;
use crate::storage::db::{queries::configuration, Transaction};
use crate::storage::maintenance::Failure;
use kanto_contracts::{
    configuration::{Configuration, StoredAgent},
    data_maintenance::PortableAgent,
};
use serde_json::Value;
use std::collections::BTreeSet;

/// The typed view and original payload from the same configuration row.
pub(crate) struct StoredConfiguration {
    pub(crate) config: Configuration,
    payload: String,
}

pub(crate) async fn load_in(tx: &mut Transaction<'_>) -> anyhow::Result<StoredConfiguration> {
    let (revision, payload) = configuration::load_in(tx).await?;
    anyhow::ensure!(
        payload.len() <= 1024 * 1024,
        "Configuration exceeds bounds."
    );
    let mut config: Configuration = serde_json::from_str(&payload)?;
    config.revision = revision;
    Ok(StoredConfiguration { config, payload })
}

pub(crate) fn check_append(
    expected: i64,
    stored: StoredConfiguration,
    agents: &[PortableAgent],
) -> anyhow::Result<()> {
    prepare_append(expected, stored, agents, &BTreeSet::new()).map(|_| ())
}

/// The maintenance owner authorizes the import in this same writer. Agents
/// whose id is in `replaced` take the place of that existing agent; the rest
/// are appended. Either all land in one save or none do.
pub(crate) async fn append_disabled(
    tx: &mut Transaction<'_>,
    expected: i64,
    stored: StoredConfiguration,
    agents: &[PortableAgent],
    replaced: &BTreeSet<String>,
) -> anyhow::Result<Vec<String>> {
    let next = prepare_append(expected, stored, agents, replaced)?;
    anyhow::ensure!(
        configuration::save_in(tx, expected + 1, &next, expected).await? == 1,
        Failure::Conflict
    );
    Ok(agents.iter().map(|a| a.id.clone()).collect())
}

fn prepare_append(
    expected: i64,
    stored: StoredConfiguration,
    agents: &[PortableAgent],
    replaced: &BTreeSet<String>,
) -> anyhow::Result<String> {
    let StoredConfiguration { config, payload } = stored;
    anyhow::ensure!(
        config.revision == expected && expected < i64::MAX,
        Failure::Conflict
    );
    let added = agents
        .iter()
        .filter(|agent| !replaced.contains(&agent.id))
        .count();
    anyhow::ensure!(config.agents.len() + added <= 128, Failure::AgentLimit);
    // A replacement must still find its agent; an addition must find none.
    anyhow::ensure!(
        agents.iter().all(|agent| replaced.contains(&agent.id)
            == config.agents.iter().any(|existing| existing.id == agent.id))
            && replaced
                .iter()
                .all(|id| agents.iter().filter(|agent| &agent.id == id).count() == 1),
        Failure::Conflict
    );
    let value = serde_json::from_str(&payload)?;
    let additions: Vec<StoredAgent> = agents
        .iter()
        .map(|a| StoredAgent {
            tools: None,
            id: a.id.clone(),
            name: a.name.clone(),
            description: a.description.clone(),
            prompt: a.instructions.clone(),
            provider: a.provider.clone(),
            model: a.model.clone(),
            default_thinking_variant: a.thinking_variant.clone(),
            icon: "agent".into(),
            is_main_agent: false,
            is_subagent: false,
            tail: None,
            model_selection: None,
        })
        .collect();
    append_values(value, config, additions, expected + 1)
}

fn append_values(
    mut value: Value,
    mut config: Configuration,
    additions: Vec<StoredAgent>,
    revision: i64,
) -> anyhow::Result<String> {
    // Keep the stored representation so fields unknown to this daemon survive.
    let stored_agents = value
        .get_mut("agents")
        .and_then(Value::as_array_mut)
        .ok_or(Failure::Invalid)?;
    for agent in additions {
        match config
            .agents
            .iter()
            .position(|existing| existing.id == agent.id)
        {
            Some(index) => {
                let slot = stored_agents
                    .iter_mut()
                    .find(|stored| stored.get("id").and_then(Value::as_str) == Some(&agent.id))
                    .ok_or(Failure::Invalid)?;
                *slot = serde_json::to_value(&agent)?;
                config.agents[index] = agent;
            }
            None => {
                stored_agents.push(serde_json::to_value(&agent)?);
                config.agents.push(agent);
            }
        }
    }
    config.revision = revision;
    validate(&config)?;
    value["revision"] = revision.into();
    let next = serde_json::to_string(&value)?;
    anyhow::ensure!(next.len() <= 1024 * 1024, Failure::ConfigurationSize);
    Ok(next)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[test]
    fn append_preserves_unknown_fields_and_exact_text_values() {
        let mut config = serde_json::to_value(Configuration::default()).unwrap();
        config["revision"] = 1.into();
        config["unknown"] = serde_json::json!({"agents":[1], "text":" ] \" 日本語\r\n"});
        let before = config.clone();
        let agent = StoredAgent {
            tools: None,
            id: "new".into(),
            name: "New".into(),
            description: "".into(),
            prompt: "\r\n👩🏽‍💻\n".into(),
            provider: "exact".into(),
            model: "pin".into(),
            default_thinking_variant: "future".into(),
            icon: "agent".into(),
            is_main_agent: false,
            is_subagent: false,
            tail: None,
            model_selection: None,
        };
        let typed = Configuration::deserialize(&config).unwrap();
        let next = append_values(config, typed, vec![agent.clone()], 2).unwrap();
        let after: Value = serde_json::from_str(&next).unwrap();
        for (key, value) in before.as_object().unwrap() {
            if key != "agents" && key != "revision" {
                assert_eq!(&after[key], value);
            }
        }
        assert_eq!(
            after["agents"].as_array().unwrap().last().unwrap(),
            &serde_json::to_value(&agent).unwrap()
        );

        // Replacing swaps that one agent in place and leaves the rest as stored.
        let typed = Configuration::deserialize(&after).unwrap();
        let count = after["agents"].as_array().unwrap().len();
        let replacement = StoredAgent {
            name: "Renewed".into(),
            prompt: "fresh".into(),
            ..agent.clone()
        };
        let next = append_values(after.clone(), typed, vec![replacement.clone()], 3).unwrap();
        let replaced: Value = serde_json::from_str(&next).unwrap();
        assert_eq!(replaced["agents"].as_array().unwrap().len(), count);
        assert_eq!(
            replaced["agents"].as_array().unwrap().last().unwrap(),
            &serde_json::to_value(&replacement).unwrap()
        );
        assert_eq!(replaced["unknown"], after["unknown"]);
    }

    #[test]
    fn a_replacement_needs_its_agent_and_an_addition_must_be_new() {
        let existing = StoredAgent {
            tools: None,
            id: "review".into(),
            name: "Review".into(),
            description: "".into(),
            prompt: "old".into(),
            provider: "".into(),
            model: "".into(),
            default_thinking_variant: "".into(),
            icon: "agent".into(),
            is_main_agent: true,
            is_subagent: false,
            tail: None,
            model_selection: None,
        };
        let mut config = serde_json::to_value(Configuration::default()).unwrap();
        config["revision"] = 1.into();
        config["agents"] = serde_json::json!([existing]);
        let portable = |id: &str| PortableAgent {
            id: id.into(),
            name: "Imported".into(),
            description: String::new(),
            instructions: String::new(),
            provider: String::new(),
            model: String::new(),
            thinking_variant: String::new(),
        };
        let stored = || StoredConfiguration {
            config: Configuration::deserialize(&config).unwrap(),
            payload: config.to_string(),
        };
        let replace = BTreeSet::from([existing.id.clone()]);
        let next: Value = serde_json::from_str(
            &prepare_append(1, stored(), &[portable(&existing.id)], &replace).unwrap(),
        )
        .unwrap();
        let swapped = next["agents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|agent| agent["id"] == existing.id.as_str())
            .unwrap();
        assert_eq!(swapped["name"], "Imported");
        assert_eq!(swapped["is_main_agent"], false);
        assert!(prepare_append(1, stored(), &[portable(&existing.id)], &BTreeSet::new()).is_err());
        assert!(prepare_append(
            1,
            stored(),
            &[portable("missing")],
            &BTreeSet::from(["missing".to_owned()])
        )
        .is_err());
    }
}
