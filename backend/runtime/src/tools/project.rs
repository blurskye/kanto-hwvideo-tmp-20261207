//! Native project tool execution: authorized filesystem edits and commands.
#[cfg(any(target_os = "linux", target_os = "macos"))]
use crate::projects::lease::file_operation;
use crate::resources::RuntimeHandles;
use crate::runs::context::AdmittedRunRequest;
use crate::storage::db::Database;
use crate::tools::dispatch::authorize;
use crate::tools::presentation::{failed, failed_with_error};
use kanto_contracts::providers::wire::ToolCall;
use kanto_contracts::tools::project::{EditFiles, ProjectToolDetails};
use kanto_contracts::tools::ProjectToolResult;
use serde_json::Value;
use std::path::Path;
#[cfg(unix)]
pub(crate) mod code_tools;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod format;
#[cfg(unix)]
mod gates;

pub async fn execute(
    database: &Database,
    data_dir: &Path,
    handles: &RuntimeHandles,
    credentials: &crate::credentials::CredentialCustody,
    request: &AdmittedRunRequest,
    chat_id: i64,
    run_id: &str,
    call: &ToolCall,
) -> ProjectToolResult {
    let gate = crate::tools::dispatch::late_effect_authority(
        database, handles, request, run_id, chat_id, call,
    );
    crate::tools::dispatch::scope_effect(
        gate,
        execute_current(
            database,
            data_dir,
            handles,
            credentials,
            request,
            chat_id,
            run_id,
            call,
        ),
    )
    .await
}
async fn execute_current(
    database: &Database,
    data_dir: &Path,
    handles: &RuntimeHandles,
    credentials: &crate::credentials::CredentialCustody,
    request: &AdmittedRunRequest,
    chat_id: i64,
    run_id: &str,
    call: &ToolCall,
) -> ProjectToolResult {
    // This executor is also callable without the orchestrator: retain the same
    // immutable restriction and current-authority gate at this effect boundary.
    if let Err(error) = crate::policy::access::require_tool(request, call) {
        return failed_with_error(error);
    }
    if let Err(error) =
        crate::policy::access::require_bound(database, request, run_id, chat_id).await
    {
        return failed(error.to_string());
    }
    let principal = match authorize(database, request, chat_id).await {
        Ok(principal) => principal,
        Err(error) => return failed(error.to_string()),
    };
    if let Err(error) =
        crate::tools::dispatch::authorize_project(database, Some(data_dir), principal, request)
            .await
    {
        return failed(error.to_string());
    }
    if let Some(gate) = crate::tools::dispatch::current_effect_authority() {
        if let Err(error) = gate().await {
            observe_refusal(database, handles, request, run_id, call, &error).await;
            return failed_with_error(error);
        }
    }
    // These mutually exclusive leaves include their own hook/process futures.
    // Heap-pin the original borrowed leaf so every write does not carry the
    // command/hook dispatch frame through the enclosing native tool scopes.
    let result = match call.name.as_str() {
        #[cfg(unix)]
        "file_patch" | "file_write" => {
            match Box::pin(file_effect(
                database, data_dir, handles, request, chat_id, run_id, call,
            ))
            .await
            {
                Ok((mut done, files)) => {
                    let paths = files.iter().map(|(path, _)| path.clone()).collect();
                    if call.name == "file_write" && done.ok {
                        if let Ok(write) =
                            serde_json::from_value::<WriteFile>(call.arguments.clone())
                        {
                            done.output = format!(
                                "wrote {} lines to {}",
                                write.content.lines().count(),
                                write.path
                            );
                        }
                    }
                    #[cfg(any(target_os = "linux", target_os = "macos"))]
                    let done = Box::pin(format::after_edit(
                        database, data_dir, handles, credentials, request, chat_id, run_id, files,
                        done,
                    ))
                    .await;
                    // Automatic diagnostics may start a language server, which is only allowed on
                    // this computer. Any other engine gets the edit result without diagnostics.
                    let diagnosed =
                        match crate::execution::engine::for_request(request, data_dir, None) {
                            Ok(engine) if engine.unsandboxed_helpers_allowed() => {
                                Box::pin(code_tools::with_diagnostics(
                                    database, handles, request, chat_id, run_id, call, paths, done,
                                ))
                                .await
                            }
                            _ => done,
                        };
                    Ok(diagnosed)
                }
                Err(error) => Err(error),
            }
        }
        #[cfg(unix)]
        "lsp" => match crate::execution::engine::for_request(request, data_dir, None) {
            // Code tools have their own access check. The chat shell engine
            // doesn't change how a local chat reaches its language server.
            Ok(engine) if request.bot_id().is_none() || engine.unsandboxed_helpers_allowed() => {
                Box::pin(code_tools::lsp(
                    database, handles, request, chat_id, run_id, call,
                ))
                .await
            }
            Ok(engine) => Err(anyhow::anyhow!(
                "Language servers run only on this computer, not in {}. No language server started.",
                engine.describe().label
            )),
            Err(error) => Err(error),
        },
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        "command_run" => {
            Box::pin(run_command(
                database,
                data_dir,
                handles,
                credentials,
                request,
                chat_id,
                run_id,
                call,
            ))
            .await
        }
        _ => Err(anyhow::anyhow!(
            "Project operation is unavailable on this platform."
        )),
    };
    #[cfg(unix)]
    if crate::tools::invocation::is_project_effect(call) {
        if let Err(error) = &result {
            Box::pin(gates::after_failure(
                database, handles, request, run_id, call, error,
            ))
            .await;
        }
    }
    result.unwrap_or_else(|error| {
        #[cfg(target_os = "linux")]
        if let Some(missing) = error.downcast_ref::<crate::execution::engine::BwrapMissing>() {
            use kanto_contracts::tools::project::{ProjectToolDetails, ToolRefusal};
            return ProjectToolResult {
                ok: false,
                output: missing.to_string(),
                sources: None,
                project_details: Some(ProjectToolDetails::Refused {
                    refusal: ToolRefusal::BwrapMissing,
                }),
            };
        }
        failed(format!("{error:#}"))
    })
}

/// The original project error observer also handles a measured-argument
/// refusal before a leaf starts. This reports no successful physical effect.
pub(crate) async fn observe_refusal(
    database: &Database,
    handles: &RuntimeHandles,
    request: &AdmittedRunRequest,
    run: &str,
    call: &ToolCall,
    error: &anyhow::Error,
) {
    #[cfg(unix)]
    Box::pin(gates::after_failure(
        database, handles, request, run, call, error,
    ))
    .await;
    #[cfg(not(unix))]
    let _ = (database, handles, request, run, call, error);
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct WriteFile {
    pub path: String,
    pub content: String,
}

#[cfg(unix)]
async fn file_effect(
    database: &Database,
    data_dir: &Path,
    handles: &RuntimeHandles,
    request: &AdmittedRunRequest,
    chat_id: i64,
    run_id: &str,
    call: &ToolCall,
) -> anyhow::Result<(ProjectToolResult, Vec<(String, String)>)> {
    // File edits go through the run's engine; a refused engine changes nothing.
    crate::execution::engine::for_request(request, data_dir, None)?.file_root()?;
    let write = if call.name == "file_write" {
        Some(serde_json::from_value::<WriteFile>(call.arguments.clone())?)
    } else {
        None
    };
    let paths = if let Some(write) = &write {
        vec![write.path.clone()]
    } else {
        let edit: EditFiles = serde_json::from_value(call.arguments.clone())?;
        crate::projects::edits::patch::paths(
            &crate::projects::edits::patch::parse(&edit.patch).map_err(anyhow::Error::msg)?,
        )
    };
    let gate = Box::pin(gates::before_files(
        database, handles, request, run_id, call, paths,
    ))
    .await?
    .map(std::sync::Arc::new);
    let authority = crate::projects::lease::RunFileAuthority::capture(
        database, handles, request, chat_id, run_id,
    )?
    .with_home_data_dir(data_dir);
    if let Some(write) = write {
        publish(authority, gate, move |dir| {
            dir.write_file_locked(&write.path, write.content)
        })
        .await
    } else {
        edit_files(authority, &call.arguments, gate).await
    }
}

#[cfg(unix)]
async fn edit_files(
    authority: crate::projects::lease::RunFileAuthority,
    arguments: &Value,
    gate: Option<std::sync::Arc<gates::FileGate>>,
) -> anyhow::Result<(ProjectToolResult, Vec<(String, String)>)> {
    let request: EditFiles = serde_json::from_value(arguments.clone())?;
    publish(authority, gate, move |dir| dir.edit_files_locked(&request)).await
}

/// Publishes a batch of file changes under the hook gate and run authority
/// shared by `file_patch` and a rename.
#[cfg(unix)]
async fn publish(
    authority: crate::projects::lease::RunFileAuthority,
    gate: Option<std::sync::Arc<gates::FileGate>>,
    write: impl FnOnce(&crate::projects::Directory) -> anyhow::Result<crate::projects::edits::EditOutcome>
        + Send
        + 'static,
) -> anyhow::Result<(ProjectToolResult, Vec<(String, String)>)> {
    let guard = gate.clone();
    if let Some(gate) = &gate {
        gate.recheck().await?;
    }
    let authority = if let Some(gate) = &gate {
        let pre_begin = gate.clone();
        authority.with_pre_begin_check(std::sync::Arc::new(move || {
            let gate = pre_begin.clone();
            Box::pin(async move { gate.recheck().await })
        }))
    } else {
        authority
    };
    let report = authority
        .mutate(move |dir| {
            if let Some(gate) = &guard {
                gate.check_locked(dir)?;
            }
            write(dir)
        })
        .await?;
    if let Some(gate) = &gate {
        gate.after(
            &report.applied,
            if report.ok() {
                kanto_contracts::hooks::HookOriginalOutcome::Succeeded
            } else {
                kanto_contracts::hooks::HookOriginalOutcome::Failed
            },
        )
        .await;
    }
    let output = report.summary();
    let ok = report.ok();
    let applied = report
        .applied
        .iter()
        .filter(|file| !report.deleted.contains(&file.path))
        .map(|file| (file.path.clone(), file.after.clone()))
        .collect();
    // Only complete applied file previews fit; never show a truncated file as an
    // exact diff or a planned/unconfirmed change as an applied one.
    let total = report.applied.len();
    let mut bytes = 0usize;
    let files: Vec<_> = report
        .applied
        .into_iter()
        .filter(|file| {
            let size = serde_json::to_vec(file)
                .map(|json| json.len())
                .unwrap_or(usize::MAX);
            if bytes.saturating_add(size) > 256 * 1024 {
                return false;
            }
            bytes += size;
            true
        })
        .collect();
    let omitted_files = total - files.len();
    Ok((
        ProjectToolResult {
            ok,
            output,
            sources: None,
            project_details: Some(ProjectToolDetails::FileEdits {
                files,
                omitted_files,
            }),
        },
        applied,
    ))
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
async fn run_command(
    database: &Database,
    data_dir: &Path,
    handles: &RuntimeHandles,
    credentials: &crate::credentials::CredentialCustody,
    request: &AdmittedRunRequest,
    chat_id: i64,
    run_id: &str,
    call: &ToolCall,
) -> anyhow::Result<ProjectToolResult> {
    use anyhow::ensure;
    let secret_names = shell_secret_names(&call.arguments)?;
    let checked = parse_run_command(&call.arguments)?;
    let spec = checked.request();
    // The run's engine decides where the command runs. A refused engine starts nothing.
    let engine =
        crate::execution::engine::for_request(request, data_dir, Some(credentials.path()))?;
    engine.health()?;
    // Only personal names use the frozen allowlist. Built-in and granted
    // namespaces are checked live, at discovery and at the point of use.
    let unrestricted = request
        .access_scope()
        .is_some_and(kanto_contracts::runs::access::AccessScope::permits_unconfined_tools);
    let limit_secret_names = request.bot_id().is_none() && !unrestricted;
    if request.access_scope() == Some(kanto_contracts::runs::access::AccessScope::AutoReview)
        && crate::policy::settings::ToolPolicies::new(database.clone())
            .approval(
                request
                    .execution_principal()
                    .ok_or_else(|| anyhow::anyhow!("Missing run principal"))?,
                request.project_directory_id(),
                request.tool_policy_revision.unwrap_or(0),
                "command_run",
            )
            .await?
            != kanto_contracts::tools::policy::ToolApproval::AlwaysAllow
    {
        use crate::policy::review::{needs_review, require_review, RiskKind};
        use kanto_contracts::tools::project::{ProjectToolDetails, ToolRefusal};
        let root = file_operation(|dir| dir.listing_directory(".")).await?;
        let place = crate::execution::command::command_place(&root, &spec.cwd)?;
        let risk = if secret_names.is_empty() {
            needs_review(&spec.command, &place.cwd, &place.granted_roots, data_dir)
        } else {
            Some(RiskKind::Credentials)
        };
        if let Err(ToolRefusal::Reviewer { reason }) = Box::pin(require_review(risk, |risk| {
            super::reviewer::ask(
                database,
                credentials,
                handles,
                request,
                run_id,
                &spec.command,
                &place.cwd,
                risk,
            )
        }))
        .await
        {
            return Ok(ProjectToolResult {
                ok: false,
                output: format!("Blocked by the reviewer: {reason}"),
                sources: None,
                project_details: Some(ProjectToolDetails::Refused {
                    refusal: ToolRefusal::Reviewer { reason },
                }),
            });
        }
    }
    let gate = Box::pin(gates::before_command(
        database, handles, request, run_id, call,
    ))
    .await?;
    // A background command's after-command hooks can run after its run has ended.
    let gate = match gate {
        Some((hooks, permit)) if spec.background => {
            let permit = permit.for_background_command(&hooks).await?;
            Some((hooks.for_background_command(), permit))
        }
        gate => gate,
    };
    #[cfg(target_os = "linux")]
    let native_adapter = gate
        .as_ref()
        .and_then(|(hooks, _)| hooks.native_command_adapter());
    #[cfg(target_os = "macos")]
    let native_adapter: Option<()> = None;
    ensure!(
        secret_names.is_empty() || native_adapter.is_none(),
        "Saved secrets can't be used while command hooks are active for this run. No command started."
    );
    ensure!(
        !gate.as_ref().is_some_and(|(_, permit)| permit.required()) || native_adapter.is_some(),
        "Required command gate needs the existing supervisor's final authorize-before-spawn callback. This runtime has not installed it; no original command started."
    );
    ensure!(
        !handles.lifecycle.is_stopping(),
        "Runtime stopped; no new command started."
    );
    ensure!(
        crate::runs::lifecycle::status(database, run_id).await?
            == Some(kanto_contracts::runs::RunLifecycleState::Running),
        "Run stopped; no new command started."
    );
    let cwd = spec.cwd.clone();
    let background = spec.background;
    let lease = file_operation(move |dir| {
        dir.check_directory(&cwd)?;
        if background {
            // A background command must not hold the project edit lock for its
            // whole lifetime. It keeps the same descriptor pin and path checks.
            dir.listing_directory(".")
        } else {
            dir.mutation_lease()
        }
    })
    .await?;
    // Scope admission may await. Recheck both identity and project immediately
    // before spawn, then monitor revocation while the operation is active.
    let principal = authorize(database, request, chat_id).await?;
    // Resolved only at spawn time, after the same authority checks as the command.
    let secrets: Option<SecretResolver> = (!secret_names.is_empty()).then(|| {
        let store =
            crate::credentials::named::NamedSecrets::new(database.clone(), credentials.clone());
        let principal_id = principal.to_owned();
        let project = request.project_directory_id().map(str::to_owned);
        let allowed = limit_secret_names.then(|| request.secret_names().to_vec());
        let names = secret_names.clone();
        let frozen = request.clone();
        Box::pin(async move {
            store
                .command_environment_for_bot(
                    &principal_id,
                    project.as_deref(),
                    frozen.bot_id(),
                    &names,
                    allowed.as_deref(),
                )
                .await
        }) as SecretResolver
    });
    crate::tools::dispatch::authorize_project(database, Some(data_dir), principal, request).await?;
    crate::policy::access::require_effect(
        crate::policy::access::captured(request)?,
        crate::policy::access::command_effect(request),
    )?;
    crate::policy::access::require_bound(database, request, run_id, chat_id).await?;
    ensure!(
        crate::runs::lifecycle::status(database, run_id).await?
            == Some(kanto_contracts::runs::RunLifecycleState::Running),
        "Run stopped; no new command started."
    );
    if let Some((_, permit)) = &gate {
        permit.recheck().await?;
    }
    #[cfg(target_os = "linux")]
    let (engine, container_mounts) = if let Some(container) = engine.container() {
        // An isolated worker has only its checkout, not the parent projects.
        // Connector delegation likewise cannot broaden its sealed project.
        let mounts = match (
            request.worktree.as_ref(),
            request.connector_delegation.as_ref(),
        ) {
            (None, None) => Some(
                crate::bots::grants::container_mounts(database, data_dir, principal, request, true)
                    .await?,
            ),
            _ => None,
        };
        let container = container.clone().with_mounts(
            mounts.clone().unwrap_or_default(),
            crate::execution::engine::podman::PullStep {
                database: database.clone(),
                run: run_id.to_owned(),
            },
        );
        (
            std::sync::Arc::new(container) as std::sync::Arc<dyn crate::execution::engine::Engine>,
            mounts.map(|mounts| (data_dir.to_owned(), mounts)),
        )
    } else {
        (engine, None)
    };
    let effect_permit = gate.as_ref().map(|(_, permit)| permit.clone());
    let (project, frozen) = crate::projects::lease::captured_project()?;
    let database_owned = database.clone();
    let run_data_dir = data_dir.to_owned();
    let request_owned = request.clone();
    let run_owned = run_id.to_owned();
    let policy = crate::tools::dispatch::current_effect_authority();
    // The check runs on the blocking command thread, which does not inherit
    // task-locals, so the run requirement is passed in explicitly.
    let requirement = if background {
        crate::policy::access::RunStatusRequirement::BackgroundCommand
    } else {
        crate::policy::access::RunStatusRequirement::Running
    };
    let authority: crate::projects::effect::LiveAuthority = std::sync::Arc::new(move || {
        let database = database_owned.clone();
        let run_data_dir = run_data_dir.clone();
        let request = request_owned.clone();
        let run = run_owned.clone();
        let project = project.clone();
        let frozen = frozen.clone();
        let permit = effect_permit.clone();
        let policy = policy.clone();
        #[cfg(target_os = "linux")]
        let container_mounts = container_mounts.clone();
        Box::pin(async move {
            let check = async {
                if let Some(policy) = policy {
                    policy().await?;
                }
                if let Some(permit) = permit {
                    permit.recheck().await?;
                }
                crate::policy::access::require_bound_for(
                    &database,
                    &request,
                    &run,
                    chat_id,
                    requirement,
                )
                .await?;
                let principal = authorize(&database, &request, chat_id).await?;
                let current = crate::tools::dispatch::open_run_directory(
                    &database,
                    Some(&run_data_dir),
                    principal,
                    &project,
                    &request,
                )
                .await?;
                anyhow::ensure!(
                    frozen.same_directory(&current)?,
                    "Command project grant changed before spawn."
                );
                #[cfg(target_os = "linux")]
                if let Some((data_dir, mounts)) = container_mounts {
                    let current = crate::bots::grants::container_mounts(
                        &database, &data_dir, principal, &request, false,
                    )
                    .await?;
                    anyhow::ensure!(
                        mounts == current,
                        "The bot's container project grants changed."
                    );
                }
                crate::policy::access::require_bound_for(
                    &database,
                    &request,
                    &run,
                    chat_id,
                    requirement,
                )
                .await
            };
            check.await
        })
    });
    if background {
        let owned_handles = handles.clone();
        let run = run_id.to_owned();
        let call = call.clone();
        let command_owned = checked.clone();
        let engine_owned = engine.clone();
        let id = crate::execution::command::jobs::start(
            database,
            handles,
            chat_id,
            run_id,
            principal,
            spec,
            move |stopped| async move {
                let stop = async move {
                    let mut stopped = stopped;
                    let _ = stopped.wait_for(|stop| *stop).await;
                };
                let report = run_monitored(
                    &owned_handles,
                    native_adapter,
                    lease,
                    command_owned,
                    authority,
                    engine_owned,
                    stop,
                    secrets,
                )
                .await;
                match &report {
                    Ok(report) => {
                        gates::after_command(&gate, &run, &call, &command_result(report)).await
                    }
                    Err(error) => gates::after_command_failure(&gate, &run, &call, error).await,
                }
                report
            },
        )
        .await?;
        return Ok(ProjectToolResult {
            ok: true,
            output: serde_json::json!({"job_id": id, "status": "running"}).to_string(),
            sources: None,
            project_details: None,
        });
    }
    let report = run_monitored(
        handles,
        native_adapter,
        lease,
        checked,
        authority,
        engine,
        std::future::pending(),
        secrets,
    )
    .await?;
    let result = command_result(&report);
    gates::after_command(&gate, run_id, call, &result).await;
    Ok(result)
}

/// Runs one admitted command through the native hook adapter when a gate
/// installed one, otherwise through the shell runner. Both see the same live
/// authority, runtime shutdown and `stop` signal, so foreground and background
/// commands cannot drift apart.
#[cfg(any(target_os = "linux", target_os = "macos"))]
async fn run_monitored(
    handles: &RuntimeHandles,
    #[cfg(target_os = "linux")] native_adapter: Option<crate::hooks::NativeCommandAdapter>,
    #[cfg(target_os = "macos")] _native_adapter: Option<()>,
    lease: std::fs::File,
    command: crate::execution::command::CheckedCommand,
    authority: crate::projects::effect::LiveAuthority,
    engine: std::sync::Arc<dyn crate::execution::engine::Engine>,
    stop: impl std::future::Future<Output = ()> + Send + 'static,
    secrets: Option<SecretResolver>,
) -> anyhow::Result<crate::execution::command::CommandResult> {
    // The monitor also observes runtime shutdown: a command in flight is
    // requested to stop through its own cleanup path, never dropped with its
    // process scope left until the backstop timeout.
    let lifecycle = handles.lifecycle.clone();
    let monitored = authority.clone();
    let cancelled = Box::pin(async move {
        tokio::pin!(stop);
        loop {
            if lifecycle.is_stopping() {
                return Ok(());
            }
            monitored().await?;
            tokio::select! {
                _ = tokio::time::sleep(std::time::Duration::from_secs(1)) => {},
                _ = stop.as_mut() => return Ok(()),
                _ = lifecycle.wait_for_stop() => return Ok(()),
            }
        }
    });
    #[cfg(target_os = "linux")]
    if let Some(adapter) = native_adapter {
        return adapter(crate::hooks::NativeCommandDispatch {
            owner: handles.lifecycle.clone(),
            lease,
            command,
            authority,
            engine,
            cancelled,
        })
        .await;
    }
    match secrets {
        Some(secrets) => {
            crate::execution::command::run_authorized_with_secrets(
                &handles.lifecycle,
                lease,
                &command,
                secrets,
                authority,
                engine,
                cancelled,
            )
            .await
        }
        None => {
            crate::execution::command::run_authorized(
                &handles.lifecycle,
                lease,
                &command,
                authority,
                engine,
                cancelled,
            )
            .await
        }
    }
}

/// Spawn-time saved-secret resolution for one shell command. It is polled after the
/// command's authority check and before its process starts.
#[cfg(any(target_os = "linux", target_os = "macos"))]
type SecretResolver = std::pin::Pin<
    Box<
        dyn std::future::Future<
                Output = anyhow::Result<crate::credentials::named::SecretEnvironment>,
            > + Send,
    >,
>;

/// The saved secret names a `command_run` call asks for. They are not a `RunCommand`
/// field: they are read here, and removed before the command itself is parsed.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn shell_secret_names(arguments: &Value) -> anyhow::Result<Vec<String>> {
    match arguments.get("secrets") {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(value) => {
            let names: Vec<String> = serde_json::from_value(value.clone())
                .map_err(|_| anyhow::anyhow!("secrets must be a list of saved secret names."))?;
            crate::credentials::named::normalize_secret_names(&names)
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn parse_run_command(
    arguments: &Value,
) -> anyhow::Result<crate::execution::command::CheckedCommand> {
    crate::execution::command::CheckedCommand::new(serde_json::from_value(without_secrets(
        arguments,
    ))?)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn without_secrets(arguments: &Value) -> Value {
    let mut arguments = arguments.clone();
    if let Some(object) = arguments.as_object_mut() {
        object.remove("secrets");
    }
    arguments
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn command_result(report: &crate::execution::command::CommandResult) -> ProjectToolResult {
    ProjectToolResult {
        ok: report.ok(),
        output: report.render(),
        sources: None,
        project_details: Some(ProjectToolDetails::Command(report.outcome.clone())),
    }
}

pub(crate) fn hook_outcome(
    result: &ProjectToolResult,
) -> kanto_contracts::hooks::HookOriginalOutcome {
    use kanto_contracts::{hooks::HookOriginalOutcome as O, tools::project::CommandStatus};
    match &result.project_details {
        Some(ProjectToolDetails::Command(outcome)) if !outcome.cleanup_confirmed => O::Unknown,
        Some(ProjectToolDetails::Command(outcome))
            if outcome.status == CommandStatus::Cancelled =>
        {
            O::Cancelled
        }
        Some(ProjectToolDetails::Command(outcome))
            if matches!(
                outcome.status,
                CommandStatus::Failed | CommandStatus::OutputLimit
            ) =>
        {
            O::Unknown
        }
        _ if result.ok => O::Succeeded,
        _ => O::Failed,
    }
}

#[cfg(all(test, unix))]
mod effect_tests;
