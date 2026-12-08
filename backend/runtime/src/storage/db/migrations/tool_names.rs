//! Upgrade saved tool identities without rewriting other settings.
use crate::storage::db::{queries, Database, Transaction};
use anyhow::{ensure, Context};
use kanto_contracts::{
    hooks::HookDefinition,
    tools::policy::{ToolApproval, ToolPolicy, ToolRule},
};

const VERSION: i64 = 71107203;
const NAME: &str = "saved_tool_names";

const RENAMED: &[(&str, &str)] = &[
    ("read_file", "file_read"),
    ("edit_files", "file_patch"),
    ("write_file", "file_patch"),
    ("run_command", "command_run"),
    ("job_output", "command_output"),
    ("stop_job", "command_stop"),
    ("delegate_to_subagent", "subagent_start"),
    ("list_workers", "subagent_list"),
    ("message_worker", "subagent_message"),
    ("stop_worker", "subagent_stop"),
];

pub(super) async fn migrate(database: &Database) -> anyhow::Result<()> {
    if super::applied(database, VERSION).await? {
        return Ok(());
    }
    let mut tx = database.write_transaction().await?;
    let policies: Vec<(String, i64, String)> =
        sqlx::query_as("select principal_id,revision,policy from tool_policy_settings")
            .fetch_all(&mut **tx.transaction_mut())
            .await?;
    for (principal, revision, payload) in policies {
        let Ok(mut policy) = serde_json::from_str::<ToolPolicy>(&payload) else {
            // The runtime also refuses policies it cannot decode.
            continue;
        };
        if rename_rules(&mut policy) {
            let next = revision
                .checked_add(1)
                .context("Tool policy revision exhausted")?;
            sqlx::query(
                "update tool_policy_settings set policy=$1,revision=$2 where principal_id=$3",
            )
            .bind(serde_json::to_string(&policy)?)
            .bind(next)
            .bind(principal)
            .execute(&mut **tx.transaction_mut())
            .await?;
        }
    }

    let hooks: Vec<(String, String)> = sqlx::query_as("select id,payload from hook_definitions")
        .fetch_all(&mut **tx.transaction_mut())
        .await?;
    for (id, payload) in hooks {
        let Ok(mut hook) = serde_json::from_str::<HookDefinition>(&payload) else {
            continue;
        };
        if rename_list(&mut hook.draft.filter.tool_kinds) {
            sqlx::query("update hook_definitions set payload=$1 where id=$2")
                .bind(serde_json::to_string(&hook)?)
                .bind(id)
                .execute(&mut **tx.transaction_mut())
                .await?;
        }
    }

    let agents: Vec<(String, String)> =
        sqlx::query_as("select agent_id,tools_json from agent_tools")
            .fetch_all(&mut **tx.transaction_mut())
            .await?;
    for (id, payload) in agents {
        let Ok(mut tools) = serde_json::from_str::<Vec<String>>(&payload) else {
            continue;
        };
        if rename_list(&mut tools) {
            sqlx::query("update agent_tools set tools_json=$1 where agent_id=$2")
                .bind(serde_json::to_string(&tools)?)
                .bind(id)
                .execute(&mut **tx.transaction_mut())
                .await?;
        }
    }
    rename_configuration_tools(&mut tx).await?;
    // The retired identity was only ever loaded through tool_search.
    sqlx::query("delete from chat_loaded_tools where tool_name='write_file'")
        .execute(&mut **tx.transaction_mut())
        .await?;
    super::record_in(&mut tx, VERSION, NAME).await?;
    tx.commit().await
}

async fn rename_configuration_tools(tx: &mut Transaction<'_>) -> anyhow::Result<()> {
    let (revision, payload) = queries::configuration::load_in(tx).await?;
    let mut configuration: serde_json::Value = serde_json::from_str(&payload)?;
    let mut changed = false;
    if let Some(agents) = configuration["agents"].as_array_mut() {
        for tools in agents.iter_mut().filter_map(|agent| agent.get_mut("tools")) {
            if tools.is_null() {
                continue;
            }
            let mut list: Vec<String> = serde_json::from_value(tools.clone())?;
            if rename_list(&mut list) {
                *tools = serde_json::to_value(list)?;
                changed = true;
            }
        }
    }
    if changed {
        let next = revision
            .checked_add(1)
            .context("Configuration revision exhausted")?;
        configuration["revision"] = next.into();
        let payload = serde_json::to_string(&configuration)?;
        ensure!(
            payload.len() <= 1024 * 1024,
            "Configuration exceeds bounds."
        );
        ensure!(
            queries::configuration::save_in(tx, next, &payload, revision).await? == 1,
            "Configuration changed during startup"
        );
    }
    Ok(())
}

fn renamed(name: &str) -> Option<&'static str> {
    RENAMED
        .iter()
        .find_map(|&(old, new)| (old == name).then_some(new))
}

fn rename_list(tools: &mut Vec<String>) -> bool {
    let replacements: std::collections::BTreeSet<_> =
        tools.iter().filter_map(|tool| renamed(tool)).collect();
    if replacements.is_empty() {
        return false;
    }
    let mut seen = std::collections::BTreeSet::new();
    tools.retain_mut(|tool| {
        if let Some(new) = renamed(tool) {
            *tool = new.into();
        }
        !replacements.contains(tool.as_str()) || seen.insert(tool.clone())
    });
    true
}

fn rename_rules(policy: &mut ToolPolicy) -> bool {
    if !policy
        .rules
        .iter()
        .any(|rule| renamed(&rule.tool).is_some())
    {
        return false;
    }
    let mut rules = Vec::with_capacity(policy.rules.len());
    for mut rule in std::mem::take(&mut policy.rules) {
        if rule.tool == "write_file" {
            let mut whole_file = rule.clone();
            whole_file.tool = "file_write".into();
            merge_rule(&mut rules, whole_file);
        }
        if let Some(new) = renamed(&rule.tool) {
            rule.tool = new.into();
        }
        merge_rule(&mut rules, rule);
    }
    policy.rules = rules;
    true
}

fn merge_rule(rules: &mut Vec<ToolRule>, incoming: ToolRule) {
    let Some(rule) = rules.iter_mut().find(|rule| rule.tool == incoming.tool) else {
        rules.push(incoming);
        return;
    };
    if !incoming.approval.is_on() || !rule.approval.is_on() {
        rule.set_approval(ToolApproval::Off);
    } else if incoming.approval == ToolApproval::Default {
        rule.set_approval(ToolApproval::Default);
    }
    intersect(&mut rule.projects, incoming.projects, false);
    intersect(&mut rule.paths, incoming.paths, true);
    intersect(&mut rule.programs, incoming.programs, false);
    intersect(&mut rule.hosts, incoming.hosts, false);
}

fn intersect(current: &mut Option<Vec<String>>, incoming: Option<Vec<String>>, paths: bool) {
    let Some(incoming) = incoming else {
        return;
    };
    let Some(current) = current.as_mut() else {
        *current = Some(incoming);
        return;
    };
    let mut retained = Vec::new();
    for left in current.iter() {
        for right in &incoming {
            let prefix = |path: &str, base: &str| {
                path.strip_prefix(base)
                    .is_some_and(|rest| rest.starts_with('/'))
            };
            let narrower = if left == right || (paths && prefix(left, right)) {
                left
            } else if paths && prefix(right, left) {
                right
            } else {
                continue;
            };
            if !retained.contains(narrower) {
                retained.push(narrower.clone());
            }
        }
    }
    // The policy accepts at most 128 targets per dimension.
    if retained.len() > 128 {
        retained.clear();
    }
    *current = retained;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_write_block_survives_rename_for_both_writers() {
        let mut tools = vec![
            "read_file".into(),
            "write_file".into(),
            "edit_files".into(),
            "glob".into(),
        ];
        assert!(rename_list(&mut tools));
        assert_eq!(tools, ["file_read", "file_patch", "glob"]);
        let allow = ToolRule {
            tool: "edit_files".into(),
            approval: ToolApproval::Default,
            previous_approval: None,
            projects: None,
            paths: Some(vec!["src".into()]),
            programs: None,
            hosts: None,
        };
        for mut rules in [
            vec![allow.clone()],
            (0..255)
                .map(|index| ToolRule {
                    tool: format!("other_{index}"),
                    ..allow.clone()
                })
                .collect(),
        ] {
            let expected = if rules.len() == 255 { 257 } else { 2 };
            rules.push(ToolRule {
                tool: "write_file".into(),
                approval: ToolApproval::Off,
                paths: Some(vec!["src/narrow".into()]),
                ..allow.clone()
            });
            let mut policy = ToolPolicy {
                rules,
                internet: false,
            };
            crate::policy::settings::validate(&policy).unwrap();
            assert!(rename_rules(&mut policy));
            crate::policy::settings::validate(&policy).unwrap();
            assert_eq!(policy.rules.len(), expected);
            for name in ["file_patch", "file_write"] {
                let rule = policy.rules.iter().find(|rule| rule.tool == name).unwrap();
                assert_eq!(rule.approval, ToolApproval::Off);
                assert_eq!(rule.paths.as_deref().unwrap(), ["src/narrow"]);
            }
            assert!(!rename_rules(&mut policy));
        }
    }

    #[tokio::test]
    async fn installed_and_newly_seeded_agent_lists_are_upgraded_once() {
        for already_seeded in [true, false] {
            let database = Database::connect("sqlite::memory:").await.unwrap();
            super::super::canonical::migrate(&database).await.unwrap();
            sqlx::query("delete from canonical_schema_migrations where version=$1")
                .bind(VERSION)
                .execute(database.pool())
                .await
                .unwrap();
            sqlx::query("insert into agents(id,name,description,icon,provider,model,default_thinking_variant) values('a','A','','','p','m','')")
                .execute(database.pool())
                .await
                .unwrap();
            sqlx::query(r#"insert into agent_tools(agent_id,tools_json) values('a','["run_command","job_output"]')"#)
                .execute(database.pool())
                .await
                .unwrap();
            sqlx::query("delete from machine_configuration")
                .execute(database.pool())
                .await
                .unwrap();
            if already_seeded {
                crate::configuration::service::migrate(&database)
                    .await
                    .unwrap();
            }
            super::super::canonical::migrate(&database).await.unwrap();
            super::super::canonical::migrate(&database).await.unwrap();
            let saved = queries::configuration::load_configuration(&database)
                .await
                .unwrap();
            assert_eq!(saved.revision, 2);
            assert_eq!(
                saved
                    .agents
                    .iter()
                    .find(|agent| agent.id == "a")
                    .unwrap()
                    .tools
                    .as_deref()
                    .unwrap(),
                ["command_run", "command_output"]
            );
            let legacy: String =
                sqlx::query_scalar("select tools_json from agent_tools where agent_id='a'")
                    .fetch_one(database.pool())
                    .await
                    .unwrap();
            assert_eq!(legacy, r#"["command_run","command_output"]"#);
        }
    }
}
