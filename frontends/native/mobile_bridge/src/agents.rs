//! Agent profiles and their exact saved model routes.

use crate::api::{AgentEditor, AgentRow, AgentSaved, AgentTailFile};
use crate::machines::{self, describe};
use kanto_client::{
    configuration::ConfigurationConnection, connection::ClientError,
    providers::pools::PoolsConnection, tasks::TaskControlConnection,
};
use kanto_contracts::{
    configuration::{StoredAgent, TailFile, MAX_AGENT_NAME_BYTES},
    providers::{
        inventory::find_provider,
        pools::{ListPools, ModelSelection, PoolView},
        ThinkingVariant,
    },
};
use kanto_frontend_shared::presentation::agents::new_agent_id;
use std::collections::BTreeMap;

pub(crate) async fn editor(machine_id: String, id: String) -> Result<AgentEditor, String> {
    let connection = machines::connection(&machine_id)?;
    editor_for(&connection, id).await
}

async fn editor_for(
    connection: &impl ConfigurationConnection,
    id: String,
) -> Result<AgentEditor, String> {
    let configuration = connection.load_configuration().await.map_err(describe)?;
    let agent = configuration.agents.iter().find(|agent| agent.id == id);
    if !id.is_empty() && agent.is_none() {
        return Err("This agent no longer exists.".into());
    }
    Ok(AgentEditor {
        revision: configuration.revision,
        id,
        name: agent.map_or_else(String::new, |a| a.name.clone()),
        main: agent.is_some_and(|a| a.is_main_agent),
        subagent: agent.is_none_or(|a| a.is_subagent),
        description: agent.map_or_else(String::new, |a| a.description.clone()),
        provider: agent.map_or_else(String::new, |a| a.provider.clone()),
        model: agent.map_or_else(String::new, |a| a.model.clone()),
        thinking: agent.map_or_else(
            || ThinkingVariant::Default.label().into(),
            |a| a.default_thinking_variant.clone(),
        ),
        instructions: agent.map_or_else(String::new, |a| a.prompt.clone()),
        icon: agent.map_or_else(|| "agent".into(), |a| a.icon.clone()),
        tools: agent.and_then(|a| a.tools.clone()),
        model_selection: agent
            .and_then(|a| a.model_selection.clone())
            .map(Into::into),
        tail: agent.and_then(|a| tail_view(a.tail.as_ref())),
    })
}

fn tail_view(tail: Option<&TailFile>) -> Option<AgentTailFile> {
    tail.map(|tail| AgentTailFile {
        path: tail.path.clone(),
        every_turns: tail.every_turns,
    })
}

pub(crate) async fn save(
    machine_id: String,
    request: AgentEditor,
    delete: bool,
) -> Result<AgentSaved, String> {
    let connection = machines::connection(&machine_id)?;
    save_for(&connection, request, delete).await
}

/// Saves the agent against the revision it was read at and returns the new
/// revision, so a page that saves as you go can save again.
async fn save_for(
    connection: &(impl ConfigurationConnection + TaskControlConnection),
    request: AgentEditor,
    delete: bool,
) -> Result<AgentSaved, String> {
    let mut configuration = connection.load_configuration().await.map_err(describe)?;
    if configuration.revision != request.revision {
        return Err("These settings changed. Reopen the agent to review the saved version.".into());
    }
    let id = if delete {
        if request.id.is_empty() || !configuration.agents.iter().any(|a| a.id == request.id) {
            return Err("This agent no longer exists.".into());
        }
        configuration.agents.retain(|a| a.id != request.id);
        String::new()
    } else {
        if request.name.trim().is_empty() {
            return Err("Enter a name.".into());
        }
        let agent = if request.id.is_empty() {
            let id = new_agent_id(&connection.task_operation_id().await.map_err(describe)?);
            configuration.agents.push(StoredAgent {
                id,
                name: String::new(),
                is_main_agent: false,
                is_subagent: true,
                description: String::new(),
                icon: "agent".into(),
                provider: String::new(),
                model: String::new(),
                default_thinking_variant: ThinkingVariant::Medium.label().into(),
                prompt: String::new(),
                tools: None,
                tail: None,
                model_selection: None,
            });
            configuration.agents.last_mut().unwrap()
        } else {
            configuration
                .agents
                .iter_mut()
                .find(|a| a.id == request.id)
                .ok_or("This agent no longer exists.")?
        };
        agent.name = request.name;
        agent.is_main_agent = request.main;
        agent.is_subagent = request.subagent;
        agent.description = request.description;
        let selection = request.model_selection.map(Into::into);
        let legacy_pin =
            |provider: &str, model: &str| !provider.trim().is_empty() && !model.trim().is_empty();
        let legacy_changed = selection.is_none()
            && (request.provider != agent.provider || request.model != agent.model)
            && (legacy_pin(&request.provider, &request.model)
                || legacy_pin(&agent.provider, &agent.model));
        if request.id.is_empty()
            || request.thinking != agent.default_thinking_variant
            || selection != agent.model_selection
            || legacy_changed
        {
            agent.default_thinking_variant = thinking_label(&request.thinking)?.into();
        }
        let (provider, model) = match &selection {
            Some(ModelSelection::Direct {
                provider_id,
                model_id,
                ..
            }) => (provider_id.clone(), model_id.clone()),
            _ => (request.provider, request.model),
        };
        agent.model_selection = selection;
        agent.provider = provider;
        agent.model = model;
        agent.prompt = request.instructions;
        agent.icon = request.icon;
        agent.tools = request.tools;
        agent.tail = request.tail.map(|tail| TailFile {
            path: tail.path,
            every_turns: tail.every_turns,
        });
        agent.id.clone()
    };
    let expected = configuration.agents.clone();
    let saved = connection
        .save_configuration(configuration)
        .await
        .map_err(describe)?;
    if saved.agents != expected {
        return Err(describe(ClientError::InvalidResponse));
    }
    Ok(AgentSaved {
        id,
        revision: saved.revision,
    })
}

pub(crate) async fn duplicate(machine_id: String, id: String, revision: i64) -> Result<(), String> {
    let connection = machines::connection(&machine_id)?;
    let mut configuration = connection.load_configuration().await.map_err(describe)?;
    if configuration.revision != revision {
        return Err("These settings changed. Reopen the agent to review the saved version.".into());
    }
    let mut agent = configuration
        .agents
        .iter()
        .find(|a| a.id == id)
        .cloned()
        .ok_or("This agent no longer exists.")?;
    agent.id = new_agent_id(&connection.task_operation_id().await.map_err(describe)?);
    let suffix = " copy";
    let end = agent
        .name
        .floor_char_boundary(MAX_AGENT_NAME_BYTES - suffix.len());
    agent.name.truncate(end);
    agent.name.push_str(suffix);
    configuration.agents.push(agent);
    connection
        .save_configuration(configuration)
        .await
        .map_err(describe)?;
    Ok(())
}

/// The agent profiles, including profiles whose roles are both off.
pub(crate) async fn list(machine_id: String) -> Result<Vec<AgentRow>, String> {
    let connection = machines::connection(&machine_id)?;
    let configuration = connection.load_configuration().await.map_err(describe)?;
    let mut pools = BTreeMap::new();
    if configuration.agents.iter().any(|agent| {
        matches!(
            &agent.model_selection,
            Some(ModelSelection::PoolAlias { .. })
        )
    }) {
        let mut request = ListPools {
            after: None,
            limit: 100,
        };
        while let Ok(page) = connection.list_pools(request.clone()).await {
            pools.extend(page.pools.into_iter().map(|pool| (pool.id.clone(), pool)));
            let Some(after) = page.next_after else {
                break;
            };
            request.after = Some(after);
        }
    }
    let mut rows = Vec::with_capacity(configuration.agents.len());
    for agent in configuration.agents {
        let model_line = model_line(&agent, &pools);
        rows.push(AgentRow {
            id: agent.id,
            name: agent.name,
            icon: agent.icon,
            role: match (agent.is_main_agent, agent.is_subagent) {
                (true, true) => "Chats · Subagent",
                (true, false) => "Chats",
                (false, true) => "Subagent",
                (false, false) => "Not in use",
            }
            .to_owned(),
            description: agent.description,
            model_line,
            model_selection: agent.model_selection.map(Into::into),
            tail: tail_view(agent.tail.as_ref()),
            tools: agent.tools,
        });
    }
    Ok(rows)
}

fn model_line(agent: &StoredAgent, pools: &BTreeMap<String, PoolView>) -> String {
    let direct_label = |provider: &str, model: &str| {
        let provider = find_provider(provider).map_or(provider, |entry| entry.label);
        format!("{provider} · {model}")
    };
    match &agent.model_selection {
        Some(ModelSelection::Direct {
            provider_id,
            model_id,
            ..
        }) => direct_label(provider_id, model_id),
        Some(ModelSelection::PoolAlias {
            pool_id, alias_id, ..
        }) => {
            let Some(pool) = pools.get(pool_id) else {
                return alias_id.clone();
            };
            let label = &pool.configuration.label;
            pool.configuration
                .aliases
                .iter()
                .find(|alias| alias.id.as_ref() == Some(alias_id))
                .map_or_else(
                    || label.clone(),
                    |alias| format!("{label} · {}", alias.label),
                )
        }
        None if agent.provider.is_empty() && agent.model.is_empty() => String::new(),
        None => direct_label(&agent.provider, &agent.model),
    }
}

fn thinking_label(choice: &str) -> Result<&'static str, String> {
    let variant = ThinkingVariant::from_label(choice);
    if variant.label() == choice {
        return Ok(variant.label());
    }
    Err("Choose a thinking level.".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{PhoneModelProtocol, PhoneModelSelection};
    use kanto_client::in_process::{InProcessBody, InProcessConnection};
    use kanto_contracts::configuration::Configuration;

    #[test]
    fn phone_effort_choices_store_the_labels_agent_launch_expects() {
        assert_eq!(thinking_label("Default").unwrap(), "Default");
        assert_eq!(thinking_label("Low").unwrap(), "Low");
        assert_eq!(thinking_label("XHigh").unwrap(), "XHigh");
        assert!(thinking_label("").is_err());
        assert!(thinking_label("low").is_err());
    }

    #[tokio::test]
    async fn exact_route_tools_and_tail_survive_revisioned_agent_saves() {
        let stored = std::sync::Mutex::new(Configuration {
            revision: 1,
            machine_name: None,
            preferences: Default::default(),
            agents: vec![],
            default_runtime: None,
        });
        let connection = InProcessConnection::from_dispatch(move |path, body, _| {
            let reply = {
                let mut stored = stored.lock().unwrap();
                match path {
                    "/api/app/configuration/load" => serde_json::to_value(&*stored).unwrap(),
                    "/api/app/configuration/save" => {
                        let mut next: Configuration =
                            serde_json::from_value(body["configuration"].clone()).unwrap();
                        assert_eq!(next.revision, stored.revision);
                        assert_eq!(next.agents[0].default_thinking_variant, "High");
                        next.revision += 1;
                        *stored = next;
                        serde_json::to_value(&*stored).unwrap()
                    }
                    "/api/tasks/operation" => {
                        serde_json::json!("0123456789abcdef0123456789abcdef")
                    }
                    _ => panic!("unexpected request {path}"),
                }
            };
            let bytes = serde_json::to_vec(&reply).unwrap();
            Box::pin(async move { Ok(InProcessBody::from_bytes(bytes)) })
        });
        let mut edit = editor_for(&connection, String::new()).await.unwrap();
        assert_eq!(edit.thinking, "Default");
        edit.name = "Review".into();
        edit.thinking = "High".into();
        edit.subagent = false;
        edit.tail = Some(AgentTailFile {
            path: "notes/tail.md".into(),
            every_turns: 3,
        });
        let tail = edit.tail.clone();
        for (selection, tools) in [
            (
                PhoneModelSelection::PoolAlias {
                    pool_id: "pool".into(),
                    alias_id: "alias".into(),
                    revision: 4,
                },
                None,
            ),
            (
                PhoneModelSelection::Direct {
                    provider_id: "openai".into(),
                    account_id: "chosen".into(),
                    model_id: "same".into(),
                    protocol: PhoneModelProtocol::OpenAiResponses,
                },
                Some(vec![]),
            ),
        ] {
            edit.model_selection = Some(selection.clone());
            edit.tools = tools.clone();
            let revision = edit.revision;
            let saved = save_for(&connection, edit, false).await.unwrap();
            edit = editor_for(&connection, "agent-0123456789abcdef0123456789abcdef".into())
                .await
                .unwrap();
            assert_eq!(edit.revision, revision + 1);
            assert_eq!(saved.revision, edit.revision);
            assert_eq!(saved.id, "agent-0123456789abcdef0123456789abcdef");
            assert_eq!(edit.model_selection, Some(selection));
            assert_eq!(edit.thinking, "High");
            assert_eq!(edit.tools, tools);
            assert_eq!(edit.tail, tail);
            assert!(!edit.main && !edit.subagent);
        }
    }
}
