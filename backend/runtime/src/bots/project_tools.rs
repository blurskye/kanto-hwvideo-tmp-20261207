//! Bot-only project tools. `project_list` names the bot's grants, `project_open`
//! confirms the project this run works in, and `project_diff` shows what a copy
//! changed. None of them starts, moves or copies anything by itself.
use super::{copies, grants};
use crate::projects::Projects;
use crate::storage::db::Database;
use anyhow::{bail, Result};
use kanto_contracts::bots::{Bot, BotContext, BotContextProject, BotScope};
use std::path::Path;

/// Longest diff returned to the model; the rest is cut and marked.
const MAX_DIFF_BYTES: usize = 64 * 1024;

pub(crate) enum Selection<'a> {
    Name(&'a str),
    DirectoryId(&'a str),
}

impl<'a> Selection<'a> {
    pub(crate) fn parse(arguments: &'a serde_json::Value) -> Result<Self> {
        let (value, selection): (&serde_json::Value, fn(&'a str) -> Self) =
            match (arguments.get("name"), arguments.get("directory_id")) {
                (Some(name), None) => (name, Self::Name),
                (None, Some(id)) => (id, Self::DirectoryId),
                _ => bail!("Choose either a name or a directory ID from project_list."),
            };
        let value = value.as_str().map(str::trim).filter(|s| !s.is_empty());
        let value = value.ok_or_else(|| anyhow::anyhow!("Choose a project from project_list."))?;
        anyhow::ensure!(
            value.chars().count() <= 256,
            "Project selection is too long."
        );
        Ok(selection(value))
    }
}

/// One granted project by its directory ID or an unambiguous folder name.
async fn selected_grant(
    database: &Database,
    data_dir: &Path,
    user_id: &str,
    bot: &Bot,
    selection: Selection<'_>,
) -> Result<grants::GrantedRoot> {
    let principal = grants::principal_of(database, user_id).await?;
    let roots =
        grants::granted_roots(&Projects::new(database.clone()), &principal, bot, data_dir).await?;
    let wanted = match selection {
        Selection::Name(name) => name,
        Selection::DirectoryId(id) => {
            return roots
                .into_iter()
                .find(|root| root.project_id == id)
                .ok_or_else(|| anyhow::anyhow!("This bot can't use directory {id}."));
        }
    };
    let mut matches = roots.into_iter().filter(|root| root.name == wanted);
    let Some(root) = matches.next() else {
        bail!("This bot can't use {wanted}.");
    };
    anyhow::ensure!(
        matches.next().is_none(),
        "More than one project is named {wanted}. Use its directory ID from project_list."
    );
    Ok(root)
}

pub(crate) async fn capture_context(
    database: &Database,
    principal: &crate::identity::Principal,
    bot: &Bot,
    named: &crate::credentials::named::NamedSecrets,
) -> Result<BotContext> {
    let user = principal.user_id();
    let projects = grants::reachable(&Projects::new(database.clone()), principal, bot)
        .await?
        .into_iter()
        .map(|(project, made)| BotContextProject {
            id: project.id,
            name: project.label,
            made,
        })
        .collect();
    Ok(BotContext {
        id: bot.id.clone(),
        name: bot.name.clone(),
        browser: bot.browser,
        ask_risky: bot.ask_first.contains(&BotScope::Commands),
        secrets: named.bot_secret_names(user, &bot.id).await?,
        projects,
        channels: crate::storage::db::queries::connectors::bot_channel_names(
            database, user, &bot.id,
        )
        .await?,
    })
}

/// The bot’s effective project grants.
pub async fn list(
    database: &Database,
    data_dir: &Path,
    user_id: &str,
    bot: &Bot,
) -> Result<String> {
    let principal = grants::principal_of(database, user_id).await?;
    let mut paths = std::collections::BTreeMap::new();
    let mut projects = Vec::new();
    for root in
        grants::granted_roots(&Projects::new(database.clone()), &principal, bot, data_dir).await?
    {
        paths.insert(root.project_id.clone(), root.path.display().to_string());
        projects.push(BotContextProject {
            id: root.project_id,
            name: root.name,
            made: root.made,
        });
    }
    Ok(serde_json::json!({ "projects": projects, "paths": paths }).to_string())
}

/// Confirm the project this run works in. A run's project is chosen when it
/// starts, so this cannot switch to another one.
pub(crate) async fn open(
    database: &Database,
    data_dir: &Path,
    user_id: &str,
    bot: &Bot,
    selection: Selection<'_>,
    current_project: Option<&str>,
) -> Result<String> {
    let root = selected_grant(database, data_dir, user_id, bot, selection).await?;
    match current_project {
        Some(current) if current == root.project_id => Ok(format!(
            "Working in {}. Files and commands use {}.",
            root.name,
            root.path.display()
        )),
        Some(_) => bail!(
            "This run already works in another project. Start a new run to use {}.",
            root.name
        ),
        None => bail!(
            "This run has no project. Start a run in {} to work there.",
            root.name
        ),
    }
}

/// What a worktree copy changed. Made projects work in their own folder, and plain copies
/// have no history to compare with.
pub(crate) async fn diff(
    database: &Database,
    data_dir: &Path,
    user_id: &str,
    bot: &Bot,
    selection: Selection<'_>,
) -> Result<String> {
    let root = selected_grant(database, data_dir, user_id, bot, selection).await?;
    if root.made {
        return Ok("This bot made the project, so there is no copy to diff.".into());
    }
    // Only the recorded copy, and only while it is still the folder recorded for it.
    let Some(path) = grants::verified_copy(database, &bot.id, &root.project_id).await? else {
        return Ok("This copy has not been made yet. Start a run in it first.".into());
    };
    if !copies::is_worktree(&path) {
        return Ok("Plain copies can't show a diff.".into());
    }
    let (text, truncated) = worktree_diff(database, user_id, &root.project_id, &path).await?;
    if text.trim().is_empty() && !truncated {
        return Ok("No changes.".into());
    }
    Ok(capped(text, truncated))
}

#[cfg(unix)]
async fn worktree_diff(
    database: &Database,
    user_id: &str,
    project_id: &str,
    copy: &Path,
) -> Result<(String, bool)> {
    let project = Projects::new(database.clone())
        .frozen_root(user_id, project_id)
        .await?;
    copies::diff(&project, copy, MAX_DIFF_BYTES).await
}

#[cfg(not(unix))]
async fn worktree_diff(
    _database: &Database,
    _user_id: &str,
    _project_id: &str,
    _copy: &Path,
) -> Result<(String, bool)> {
    bail!("Bot copies are not available on this system yet.")
}

fn capped(mut text: String, truncated: bool) -> String {
    if text.len() > MAX_DIFF_BYTES {
        let mut end = MAX_DIFF_BYTES;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
    }
    if truncated {
        text.push_str("\n(diff cut short)");
    }
    text
}
