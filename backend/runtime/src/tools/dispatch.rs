//! Tool dispatch: authorized execution of project and provider tools.
//! The API keeps the HTTP handlers and the run-loop orchestrator; the executors
//! and their authorization live here.
use crate::projects::effect::LiveAuthority;
#[cfg(unix)]
use crate::projects::lease::file_operation;
use crate::storage::db::Database;
use anyhow::Context as _;
use kanto_contracts::providers::wire::ToolCall;
use kanto_contracts::tools::project::{FindFiles, SearchFiles};
use kanto_contracts::tools::ProjectToolResult;
use std::sync::Arc;

type StopCheck = Arc<dyn Fn() -> anyhow::Result<()> + Send + Sync>;
tokio::task_local! {
    static TOOL_EFFECT: LiveAuthority;
    static STOP_CHECK: StopCheck;
}

/// Keep in-memory stop checks callable under the database writer, without
/// running authority callbacks that open their own transactions.
pub(crate) fn scope_stop_check<T>(
    check: impl Fn() -> anyhow::Result<()> + Send + Sync + 'static,
    future: impl std::future::Future<Output = T>,
) -> impl std::future::Future<Output = T> {
    let outer = STOP_CHECK.try_with(Arc::clone).ok();
    let check: StopCheck = Arc::new(move || {
        if let Some(outer) = &outer {
            outer()?;
        }
        check()
    });
    STOP_CHECK.scope(check, Box::pin(future))
}
/// Allocate before constructing the task-local wrapper. An async wrapper would
/// retain its unboxed input in the initial state even if it boxed it when polled.
/// This keeps the SAME borrowed future and authority on the SAME polling task.
pub(crate) fn scope_effect<T>(
    authority: LiveAuthority,
    future: impl std::future::Future<Output = T>,
) -> impl std::future::Future<Output = T> {
    TOOL_EFFECT.scope(authority, Box::pin(future))
}
/// Detached owners must capture this callback, not resolve today's context.
pub(crate) fn current_effect_authority() -> Option<LiveAuthority> {
    TOOL_EFFECT
        .try_with(Clone::clone)
        .ok()
        .or_else(crate::hooks::native::current_effect_authority)
}
/// Only a background `command_run` may keep acting after its run has ended.
fn background_command(call: &ToolCall) -> bool {
    call.name == "command_run"
        && call
            .arguments
            .get("background")
            .and_then(serde_json::Value::as_bool)
            == Some(true)
}
pub(crate) async fn require_rule(
    database: &Database,
    request: &crate::runs::context::AdmittedRunRequest,
    principal: &str,
    call: &ToolCall,
) -> anyhow::Result<()> {
    crate::policy::settings::ToolPolicies::new(database.clone())
        .require_rule(
            principal,
            request.project_directory_id(),
            request.tool_policy_revision.unwrap_or(0),
            policy_key(request, call),
        )
        .await
}

fn policy_key<'a>(
    request: &'a crate::runs::context::AdmittedRunRequest,
    call: &'a ToolCall,
) -> &'a str {
    request
        .installed_tools
        .iter()
        .find(|binding| binding.definition().name == call.name)
        .map(|binding| binding.policy_key())
        .unwrap_or(&call.name)
}

/// Actual native dispatch measurement, never a client approval/confinement claim.
/// This intersects existing authority; it does not replace physical-owner checks.
pub(crate) fn late_effect_authority(
    database: &Database,
    handles: &crate::resources::RuntimeHandles,
    request: &crate::runs::context::AdmittedRunRequest,
    run: &str,
    chat: i64,
    call: &ToolCall,
) -> LiveAuthority {
    let database = database.clone();
    // The admitted snapshot is immutable. Share it across repeated live checks
    // instead of copying configuration and attachment metadata on every poll.
    let request = Arc::new(request.clone());
    let run = run.to_owned();
    let call = call.clone();
    let lifecycle = handles.lifecycle.clone();
    // A background command outlives the engine turn, exec program and run that started
    // it. Those turn-bound gates (MCP input, native hook, outer scope) would stop it,
    // so it keeps only the durable checks below: every grant check, not run status.
    let background = background_command(&call);
    let hook = if background {
        None
    } else {
        crate::hooks::native::current_effect_authority()
    };
    // An engine or outer exec scope narrows the SAME effect. Preserve it when this
    // dispatcher installs its own measured tool guard; never replace it.
    let inherited = if background {
        None
    } else {
        TOOL_EFFECT.try_with(Clone::clone).ok()
    };
    let status = if background {
        crate::policy::access::RunStatusRequirement::BackgroundCommand
    } else {
        crate::policy::access::RunStatusRequirement::Running
    };
    Arc::new(move || {
        let database = database.clone();
        let request = request.clone();
        let run = run.clone();
        let call = call.clone();
        let lifecycle = lifecycle.clone();
        let hook = hook.clone();
        let inherited = inherited.clone();
        Box::pin(async move {
            if let Some(authority) = &inherited {
                authority().await?;
            }
            anyhow::ensure!(
                !lifecycle.is_stopping(),
                "Runtime stopped before tool effect."
            );
            crate::policy::access::require_tool(&request, &call)?;
            crate::policy::access::require_bound_for(&database, &request, &run, chat, status)
                .await?;
            if let Some(hook) = hook {
                hook().await?;
            }
            let (_, stored, _, _, _) = crate::runs::service::load_execution(&database, &run)
                .await?
                .ok_or_else(|| anyhow::anyhow!("Tool attempt unavailable."))?;
            anyhow::ensure!(
                stored.tool_policy_revision == request.tool_policy_revision
                    && stored.installed_tools == request.installed_tools,
                "Tool captures differ from accepted intent."
            );
            let principal = authorize(&database, &request, chat).await?;
            let policy = crate::policy::settings::ToolPolicies::new(database.clone());
            let key = policy_key(&request, &call);
            require_rule(&database, &stored, principal, &call).await?;
            crate::runs::bot_asks::require_bot(&database, &run, &stored, &call).await?;
            // Skill files have no project-relative path; explicit target
            // restrictions still apply at this final read gate.
            if skill_file(&request, &call).is_some() {
                policy
                    .require_skill_read(
                        principal,
                        request.tool_policy_revision.unwrap_or(0),
                        key,
                        stored.project_directory_id.as_deref(),
                    )
                    .await?;
            } else {
                let paths = measured_paths(&call)?;
                let checks: Vec<Option<&str>> = if paths.is_empty() {
                    vec![None]
                } else {
                    paths.iter().map(|p| Some(p.as_str())).collect()
                };
                for path in checks {
                    policy
                        .require(
                            principal,
                            request.tool_policy_revision.unwrap_or(0),
                            key,
                            &crate::policy::settings::MeasuredEffect {
                                project: stored.project_directory_id.as_deref(),
                                path,
                                program: if call.name == "command_run" {
                                    Some("/bin/sh")
                                } else {
                                    None
                                },
                                host: None,
                                path_confined: path.is_some(),
                                program_confined: false,
                                network_confined: false,
                            },
                        )
                        .await?;
                }
            }
            crate::policy::access::require_bound_for(&database, &request, &run, chat, status)
                .await?;
            if let Some(authority) = &inherited {
                authority().await?;
            }
            Ok(())
        })
    })
}
/// Recheck the initiating tool after acquiring the writer for a local change.
pub(crate) async fn require_app_write(
    tx: &mut crate::storage::db::Transaction<'_>,
    lifecycle: &crate::resources::RuntimeLifecycle,
    request: &crate::runs::context::AdmittedRunRequest,
    run: &str,
) -> anyhow::Result<()> {
    use crate::storage::db::queries::runs;

    let stored = runs::admission::running_request_in(tx, run, request.chat_id()).await?;
    anyhow::ensure!(
        stored.execution_principal() == request.execution_principal()
            && stored.project_directory_id() == request.project_directory_id()
            && stored.tool_policy_revision == request.tool_policy_revision,
        "The saved run changed before this tool could write."
    );
    require_app_write_current(tx, &stored, run).await?;
    anyhow::ensure!(
        !lifecycle.is_stopping(),
        "Runtime stopped before tool effect."
    );
    Ok(())
}

pub(crate) async fn require_app_write_current(
    tx: &mut crate::storage::db::Transaction<'_>,
    stored: &crate::runs::context::AdmittedRunRequest,
    run: &str,
) -> anyhow::Result<()> {
    use crate::storage::db::queries::{runs, tool_policy_settings};

    runs::original_authority::require_current_run_in(tx, run).await?;
    let principal = stored
        .execution_principal()
        .ok_or_else(|| anyhow::anyhow!("Run has no verified principal."))?;
    anyhow::ensure!(
        tool_policy_settings::load(tx, principal).await?.revision
            == stored.tool_policy_revision.unwrap_or(0),
        "Tool policy changed before this tool could write."
    );
    crate::hooks::native::require_active_effect_in(tx).await?;
    STOP_CHECK.try_with(|check| check()).unwrap_or(Ok(()))
}

/// The skill folder and the path inside it that a `file_read` call reads, when
/// it lies inside a skill folder that was listed to this run. This is the one
/// place reads outside the project are authorized.
pub(crate) fn skill_file(
    request: &crate::runs::context::AdmittedRunRequest,
    call: &ToolCall,
) -> Option<(crate::skills::files::Root, std::path::PathBuf)> {
    if call.name != "file_read" {
        return None;
    }
    let path = call.arguments.get("path")?.as_str()?;
    crate::skills::readable_skill_file(request.project_context.skill_folders(), path)
}

/// Reads a page of a skill file. The live authority is checked inside the
/// blocking task, immediately before the file is opened, and the open itself
/// follows no links.
pub(crate) async fn read_skill_file(
    folder: crate::skills::files::Root,
    file: std::path::PathBuf,
    range: crate::projects::read::PageRange,
) -> anyhow::Result<ProjectToolResult> {
    let gate = current_effect_authority();
    let executor = tokio::runtime::Handle::current();
    let output = tokio::task::spawn_blocking(move || {
        let file = folder.open_after(&file, || match gate {
            Some(gate) => executor.block_on(gate()),
            None => Ok(()),
        })?;
        anyhow::Ok(crate::projects::read::page(file, range)?.render())
    })
    .await??;
    Ok(ok_result(output))
}

fn measured_paths(call: &ToolCall) -> anyhow::Result<Vec<String>> {
    let paths = match call.name.as_str() {
        "file_patch" => {
            let edit: kanto_contracts::tools::project::EditFiles =
                serde_json::from_value(call.arguments.clone())?;
            crate::projects::edits::patch::paths(
                &crate::projects::edits::patch::parse(&edit.patch).map_err(anyhow::Error::msg)?,
            )
        }
        "glob" | "grep" => vec![call
            .arguments
            .get("path")
            .and_then(serde_json::Value::as_str)
            .unwrap_or(".")
            .to_owned()],
        "file_read" | "file_write" | "lsp" => vec![call
            .arguments
            .get("path")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| anyhow::anyhow!("File tool requires exact path."))?
            .to_owned()],
        _ => vec![],
    };
    #[cfg(unix)]
    for path in &paths {
        crate::projects::Directory::parts(path)?;
    }
    Ok(paths)
}
/// Runs at the LAST read boundary inside the existing owned blocking file task.
#[cfg(unix)]
async fn guarded_read<T: Send + 'static>(
    read: impl FnOnce(&crate::projects::Directory) -> anyhow::Result<T> + Send + 'static,
) -> anyhow::Result<T> {
    let gate = current_effect_authority();
    let executor = tokio::runtime::Handle::current();
    file_operation(move |directory| {
        if let Some(gate) = gate {
            executor.block_on(gate())?;
        }
        read(directory)
    })
    .await
}

/// The run's frozen principal must still be an enabled administrator, and the
/// tool conversation must match the frozen run.
pub async fn authorize<'a>(
    database: &Database,
    request: &'a crate::runs::context::AdmittedRunRequest,
    chat_id: i64,
) -> anyhow::Result<&'a str> {
    if request.connector_delegation.is_some() {
        // Current sealed event/thread/tool scope, never an owner-admin Principal.
        return crate::policy::connector_delegation::authorize_context(database, request, chat_id)
            .await;
    }
    let principal = request
        .execution_principal
        .as_deref()
        .ok_or_else(|| anyhow::anyhow!("This run has no authenticated tool authority."))?;
    let role = crate::identity::IdentityService::new(database.clone())
        .user_role(principal)
        .await
        .context("Tool authority could not be verified. No action was taken.")?;
    anyhow::ensure!(
        role.as_deref() == Some("admin"),
        "Tool access is no longer authorized for this run."
    );
    anyhow::ensure!(
        chat_id > 0 && request.chat_id == chat_id,
        "Tool conversation does not match the frozen run."
    );
    Ok(principal)
}

/// Reopens the physical scope of project tools: live folder, checked worktree,
/// recorded bot copy or private container home.
#[cfg(unix)]
pub(crate) async fn open_run_directory(
    database: &Database,
    data_dir: Option<&std::path::Path>,
    principal: &str,
    id: &str,
    request: &crate::runs::context::AdmittedRunRequest,
) -> anyhow::Result<crate::projects::Directory> {
    #[cfg(target_os = "linux")]
    if id == crate::execution::engine::podman::HOME_PROJECT {
        let data_dir =
            data_dir.ok_or_else(|| anyhow::anyhow!("This run's bot home is unavailable."))?;
        return crate::execution::engine::podman::home_directory(data_dir, request);
    }
    #[cfg(not(target_os = "linux"))]
    let _ = data_dir;
    Ok(Box::pin(crate::bots::grants::current_checkout(
        database, principal, id, request,
    ))
    .await?
    .directory)
}

/// The chosen project must still match the run's frozen directory grant.
#[cfg(unix)]
pub async fn authorize_project(
    database: &Database,
    data_dir: Option<&std::path::Path>,
    principal: &str,
    request: &crate::runs::context::AdmittedRunRequest,
) -> anyhow::Result<()> {
    let id = crate::projects::lease::selected_id()?.ok_or_else(|| {
        anyhow::anyhow!("This run has no project folder, so project tools are unavailable.")
    })?;
    let current = open_run_directory(database, data_dir, principal, &id, request).await?;
    anyhow::ensure!(
        crate::projects::lease::with_project(|frozen| frozen.same_directory(&current))?,
        "The project folder changed since this run started."
    );
    Ok(())
}

/// No project folder opens here, so every project tool refuses.
#[cfg(not(unix))]
pub async fn authorize_project(
    _database: &Database,
    _data_dir: Option<&std::path::Path>,
    _principal: &str,
    _request: &crate::runs::context::AdmittedRunRequest,
) -> anyhow::Result<()> {
    anyhow::bail!(crate::projects::FILES_UNAVAILABLE)
}

#[cfg(not(unix))]
pub async fn run_find_files(_request: FindFiles) -> anyhow::Result<ProjectToolResult> {
    anyhow::bail!(crate::projects::FILES_UNAVAILABLE)
}

#[cfg(not(unix))]
pub async fn run_search_files(_request: SearchFiles) -> anyhow::Result<ProjectToolResult> {
    anyhow::bail!(crate::projects::FILES_UNAVAILABLE)
}

#[cfg(not(unix))]
pub async fn run_read_page(
    _path: String,
    _range: crate::projects::read::PageRange,
) -> anyhow::Result<ProjectToolResult> {
    anyhow::bail!(crate::projects::FILES_UNAVAILABLE)
}

#[cfg(unix)]
pub async fn run_find_files(request: FindFiles) -> anyhow::Result<ProjectToolResult> {
    let output = guarded_read(move |dir| dir.find_files(&request)).await?;
    Ok(ok_result(output))
}

#[cfg(unix)]
pub async fn run_search_files(request: SearchFiles) -> anyhow::Result<ProjectToolResult> {
    let output = guarded_read(move |dir| dir.search_files(&request)).await?;
    Ok(ok_result(output))
}

#[cfg(unix)]
pub async fn run_read_page(
    path: String,
    range: crate::projects::read::PageRange,
) -> anyhow::Result<ProjectToolResult> {
    let output = guarded_read(move |dir| Ok(dir.read_page(&path, range)?.render())).await?;
    Ok(ok_result(output))
}

fn ok_result(output: String) -> ProjectToolResult {
    ProjectToolResult {
        ok: true,
        output,
        sources: None,
        project_details: None,
    }
}
