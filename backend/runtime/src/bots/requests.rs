//! A bot asking for a project it hasn't been given. The run waits on the
//! answer, as the request card does: Allow saves a copy grant (the same row as
//! one chosen on the bot's page) and the call goes on; Deny reaches the model as
//! this call's result and the run carries on without the project. A request
//! names the project only, never paths or file contents.
use super::grants;
use super::project_tools::Selection;
use crate::projects::Projects;
use crate::resources::RuntimeHandles;
use crate::runs::{bot_asks, context::AdmittedRunRequest};
use crate::storage::db::{queries, Database};
use anyhow::{Context, Result};
use kanto_contracts::bots::{Bot, BotAskAnswer, BotScope};
use kanto_contracts::projects::ProjectDirectory;
use kanto_contracts::providers::wire::ToolCall;
use std::path::{Component, Path};

/// The request line people see: "Wants to use this project".
pub(crate) const ACTION: &str = "use this project";

/// Ask the owner for one project and wait. `Ok(())` once the copy grant is
/// saved, otherwise the line the model is told.
pub(crate) async fn ask(
    database: &Database,
    handles: &RuntimeHandles,
    request: &AdmittedRunRequest,
    run: &str,
    call: &str,
    project: &ProjectDirectory,
) -> Result<std::result::Result<(), String>> {
    let answer = bot_asks::ask(
        database,
        handles,
        request,
        run,
        Some(call),
        BotScope::Project(project.id.clone()),
        ACTION.into(),
        None,
    )
    .await?;
    Ok(match answer {
        BotAskAnswer::Allowed => Ok(()),
        BotAskAnswer::DeniedByYou => Err(format!(
            "The user didn't let this bot use {}. Carry on without it.",
            project.label
        )),
        BotAskAnswer::Stopped => Err(format!(
            "No answer came, so this bot can't use {} yet.",
            project.label
        )),
    })
}

/// Every project the owner has, with whether this bot reaches it now.
async fn visible(
    database: &Database,
    user: &str,
    bot: &Bot,
) -> Result<Vec<(ProjectDirectory, bool)>> {
    let principal = grants::principal_of(database, user).await?;
    let projects = Projects::new(database.clone());
    let made = projects.bot_made_directories(&principal, &bot.id).await?;
    Ok(projects
        .list(&principal)
        .await?
        .into_iter()
        .map(|project| {
            let reached =
                bot.projects.reaches(&project.id) || made.binary_search(&project.id).is_ok();
            (project, reached)
        })
        .collect())
}

/// The one project a selection names, when the bot can't reach it yet. A name
/// several projects share names none of them, and the usual refusal stands.
pub(crate) async fn named(
    database: &Database,
    user: &str,
    bot: &Bot,
    selection: &Selection<'_>,
) -> Result<Option<ProjectDirectory>> {
    let mut matches = visible(database, user, bot)
        .await?
        .into_iter()
        .filter(|(project, _)| match selection {
            Selection::Name(name) => project.label.as_str() == *name,
            Selection::DirectoryId(id) => project.id.as_str() == *id,
        });
    let Some((project, reached)) = matches.next() else {
        return Ok(None);
    };
    Ok((matches.next().is_none() && !reached).then_some(project))
}

/// Before project_open or project_diff. `None` means go on, with `bot` read
/// again when a grant was just saved; `Some` is what the model is told instead.
pub(crate) async fn before_selection(
    database: &Database,
    handles: &RuntimeHandles,
    request: &AdmittedRunRequest,
    run: &str,
    call: &str,
    bot: &mut Bot,
    selection: &Selection<'_>,
) -> Result<Option<String>> {
    // A delegated connector run is sealed to its own project and never asks.
    if request.connector_delegation.is_some() {
        return Ok(None);
    }
    let user = request
        .execution_principal()
        .context("Missing run principal.")?;
    let Some(project) = named(database, user, bot, selection).await? else {
        return Ok(None);
    };
    if let Err(refused) = ask(database, handles, request, run, call, &project).await? {
        return Ok(Some(refused));
    }
    *bot = queries::bots::by_id(database, user, &bot.id)
        .await?
        .context("This bot is not available.")?;
    Ok(None)
}

/// The paths a file call names, as written.
fn call_paths(call: &ToolCall) -> Vec<String> {
    use crate::projects::edits::patch;
    match call.name.as_str() {
        "file_read" | "file_write" | "glob" | "grep" => call
            .arguments
            .get("path")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
            .into_iter()
            .collect(),
        "file_patch" => call
            .arguments
            .get("patch")
            .and_then(serde_json::Value::as_str)
            .and_then(|text| patch::parse(text).ok())
            .map(|ops| patch::paths(&ops))
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

/// The project whose folder holds this absolute path, the deepest one when
/// project folders nest. Relative paths stay inside the run's own folders.
fn holder<'a>(
    projects: &'a [(ProjectDirectory, bool)],
    path: &str,
) -> Option<&'a (ProjectDirectory, bool)> {
    let path = Path::new(path);
    if !path.is_absolute() || path.components().any(|part| part == Component::ParentDir) {
        return None;
    }
    projects
        .iter()
        .filter(|(project, _)| path.starts_with(&project.path))
        .max_by_key(|(project, _)| Path::new(&project.path).components().count())
}

/// Before a file call: a path inside a project the bot hasn't been given asks
/// for that project. The call itself doesn't run. After Allow the model is
/// pointed at its copy (`Ok`); after Deny it is told plainly (`Err`). Paths
/// in the runtime's own folder, where copies live, never ask, even when a
/// registered project holds that folder.
pub(crate) async fn before_call(
    database: &Database,
    data_dir: &Path,
    handles: &RuntimeHandles,
    request: &AdmittedRunRequest,
    run: &str,
    call: &ToolCall,
) -> Result<Option<std::result::Result<String, String>>> {
    let paths: Vec<String> = call_paths(call)
        .into_iter()
        .filter(|path| Path::new(path).is_absolute() && !Path::new(path).starts_with(data_dir))
        .collect();
    if paths.is_empty() {
        return Ok(None);
    }
    let Some(bot) = bot_asks::current_bot(database, request).await? else {
        return Ok(None);
    };
    let user = request
        .execution_principal()
        .context("Missing run principal.")?;
    let projects = visible(database, user, &bot).await?;
    let Some(project) = paths
        .iter()
        .filter_map(|path| holder(&projects, path))
        .find(|(_, reached)| !reached)
        .map(|(project, _)| project.clone())
    else {
        return Ok(None);
    };
    Ok(Some(
        match ask(database, handles, request, run, &call.id, &project).await? {
            Ok(()) => Ok(format!(
                "This bot can use {} now, as its own copy. Find the copy's folder with project_list and use that path.",
                project.label
            )),
            Err(refused) => Err(refused),
        },
    ))
}

#[cfg(test)]
#[test]
fn only_absolute_paths_inside_a_project_folder_name_it() {
    let project = |id: &str, path: &str| ProjectDirectory {
        id: id.into(),
        label: id.into(),
        path: path.into(),
        record_id: None,
    };
    let projects = [
        (project("outer", "/srv/work"), false),
        (project("inner", "/srv/work/inner"), true),
    ];
    let id = |path: &str| holder(&projects, path).map(|(project, _)| project.id.as_str());
    assert_eq!(id("/srv/work/notes.md"), Some("outer"));
    assert_eq!(id("/srv/work/inner/src/main.rs"), Some("inner"));
    assert_eq!(id("/srv/workshop/a"), None);
    assert_eq!(id("/srv/work/../etc/passwd"), None);
    assert_eq!(id("work/notes.md"), None);
    let patch = ToolCall {
        id: "patch".into(),
        name: "file_patch".into(),
        arguments: serde_json::json!({"patch": "*** Begin Patch\n*** Delete File: /srv/work/a\n*** End Patch"}),
    };
    assert_eq!(call_paths(&patch), vec!["/srv/work/a".to_owned()]);
}
