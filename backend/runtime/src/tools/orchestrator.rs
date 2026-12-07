//! The run-loop tool orchestrator: declaration checks, planning-mode policy,
//! authorization and the per-tool dispatch table.
use crate::credentials::store::CredentialStore;
use crate::policy::access::PLAN_TOOLS;
#[cfg(unix)]
use crate::projects::lease::selected_id;
use crate::resources::RuntimeHandles;
use crate::runs::context::AdmittedRunRequest;
use crate::storage::db::Database;
use crate::tools::dispatch::{
    authorize, authorize_project, run_find_files, run_read_page, run_search_files,
};
use crate::tools::presentation::{
    failed, failed_with_error, missing, ok, plan_markdown, string_arg, unit_result, unknown,
};
use kanto_contracts::configuration::Codemode;
use kanto_contracts::providers::wire::{ToolCall, ToolDefinition};
use kanto_contracts::runs::AgentRunMode;
use kanto_contracts::tools::{project::ProjectToolDetails, ProjectToolResult};
use serde_json::Value;
use std::path::Path;
use std::sync::atomic::AtomicUsize;

/// The tool-call entry point used by the run loop and by scripts that call tools.
///
/// Every arm is owned here; the API wrapper only maps the result.
#[allow(clippy::too_many_arguments)]
pub async fn execute(
    database: &Database,
    data_dir: &Path,
    credential_store: &CredentialStore,
    credentials: &crate::credentials::CredentialCustody,
    handles: &RuntimeHandles,
    request: &AdmittedRunRequest,
    chat_id: i64,
    run_id: &str,
    depth: i64,
    call: &ToolCall,
    script_calls: &AtomicUsize,
    declared: &[ToolDefinition],
    web_fetch_addresses: fn(std::net::IpAddr) -> bool,
) -> ProjectToolResult {
    let _ = script_calls;
    if call.name == "exec" {
        if crate::tools::codemode::scripting(request) == Codemode::Off {
            return failed("Tool was not declared for this run.");
        }
        return crate::tools::codemode::execute(
            database,
            data_dir,
            credential_store,
            credentials,
            handles,
            request,
            chat_id,
            run_id,
            depth,
            call,
            script_calls,
            declared,
        )
        .await;
    }
    if crate::tools::codemode::scripting(request) == Codemode::Only
        && !crate::tools::codemode::inner()
    {
        match crate::tools::codemode::available_mode(database, request).await {
            Ok(Codemode::Only) => {
                return failed("Use exec to call tools in this run's scripting mode.");
            }
            Ok(_) => {}
            Err(error) => return failed_with_error(error),
        }
    }
    if request.mode == AgentRunMode::Plan && !PLAN_TOOLS.contains(&call.name.as_str()) {
        return failed(format!(
            "Planning mode cannot run `{}`. Present a plan using only tools permitted by the captured access restriction and wait for approval.",
            call.name
        ));
    }
    if !declared.iter().any(|tool| tool.name == call.name) {
        // A blocked tool is hidden from discovery, but a call that names it
        // still settles with a rule refusal rather than a missing definition.
        if let Ok(principal) = authorize(database, request, chat_id).await {
            if let Err(error) =
                crate::tools::dispatch::require_rule(database, request, principal, call).await
            {
                if error.is::<crate::policy::settings::BlockedByRule>() {
                    return failed_with_error(error);
                }
            }
        }
        match crate::tools::search::load_on_call(
            database,
            credentials,
            handles,
            request,
            chat_id,
            &call.name,
        )
        .await
        {
            Ok(true) => {}
            Ok(false) => return failed("Tool was not declared for this run."),
            Err(error) => return failed(error.to_string()),
        }
    }
    execute_in_store(
        database,
        data_dir,
        credential_store,
        credentials,
        handles,
        request,
        chat_id,
        run_id,
        depth,
        call,
        declared,
        web_fetch_addresses,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn execute_in_store(
    database: &Database,
    data_dir: &Path,
    credential_store: &CredentialStore,
    credentials: &crate::credentials::CredentialCustody,
    handles: &RuntimeHandles,
    request: &AdmittedRunRequest,
    chat_id: i64,
    run_id: &str,
    depth: i64,
    call: &ToolCall,
    declared: &[ToolDefinition],
    web_fetch_addresses: fn(std::net::IpAddr) -> bool,
) -> ProjectToolResult {
    let gate = crate::tools::dispatch::late_effect_authority(
        database, handles, request, run_id, chat_id, call,
    );
    // scope_effect allocates the ORIGINAL borrowed dispatch future before
    // constructing its task-local wrapper. Leaves below are also boxed: boxing
    // only this outer future still constructs their full frames on its poll stack.
    // Erasing this future's type also bounds Send checking for nested exec/MCP calls.
    crate::tools::dispatch::scope_effect(
        gate,
        Box::pin(execute_current(
            database,
            data_dir,
            credential_store,
            credentials,
            handles,
            request,
            chat_id,
            run_id,
            depth,
            call,
            declared,
            web_fetch_addresses,
        )) as futures_util::future::BoxFuture<'_, _>,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn execute_current(
    database: &Database,
    data_dir: &Path,
    credential_store: &CredentialStore,
    credentials: &crate::credentials::CredentialCustody,
    handles: &RuntimeHandles,
    request: &AdmittedRunRequest,
    chat_id: i64,
    run_id: &str,
    depth: i64,
    call: &ToolCall,
    declared: &[ToolDefinition],
    web_fetch_addresses: fn(std::net::IpAddr) -> bool,
) -> ProjectToolResult {
    let principal = match authorize(database, request, chat_id).await {
        Ok(principal) => principal,
        Err(error) => return failed(error.to_string()),
    };
    // Covers direct dispatch and nested exec calls as well as model-declared calls.
    if let Err(error) = crate::policy::access::require_tool(request, call) {
        return failed_with_error(error);
    }
    if let Err(error) =
        crate::policy::access::require_bound(database, request, run_id, chat_id).await
    {
        return failed(error.to_string());
    }
    if handles.lifecycle.is_stopping() {
        return failed("Runtime stopped; no new effect was started.");
    }
    if let Err(error) =
        crate::tools::dispatch::require_rule(database, request, principal, call).await
    {
        return failed_with_error(error);
    }
    if let Err(error) = crate::tasks::limits::reserve_tool(database, run_id).await {
        return failed(error.to_string());
    }
    let skill_file = crate::tools::dispatch::skill_file(request, call);
    // A bot reaching into a project it hasn't been given asks for it first.
    if skill_file.is_none() {
        match Box::pin(crate::bots::requests::before_call(
            database, data_dir, handles, request, run_id, call,
        ))
        .await
        {
            Ok(None) => {}
            Ok(Some(Ok(note))) => return ok(note),
            Ok(Some(Err(refused))) => return failed(refused),
            Err(error) => return failed(error.to_string()),
        }
    }
    if skill_file.is_none()
        && matches!(
            call.name.as_str(),
            "glob" | "grep" | "file_read" | "file_patch" | "file_write" | "command_run" | "lsp"
        )
    {
        if let Err(error) = authorize_project(database, Some(data_dir), principal, request).await {
            return failed(error.to_string());
        }
        // Project tools run through the run's engine. An engine that is not ready refuses them all.
        #[cfg(unix)]
        if let Err(error) = crate::execution::engine::for_request(request, data_dir, None)
            .and_then(|engine| engine.file_root())
        {
            return failed(format!("{error:#}"));
        }
    }
    // Recheck after reservations/project resolution awaits before starting the effect.
    if let Err(error) =
        crate::policy::access::require_bound(database, request, run_id, chat_id).await
    {
        return failed(error.to_string());
    }
    if let Err(error) = Box::pin(crate::runs::bot_asks::before_tool(
        database,
        handles,
        credentials,
        request,
        run_id,
        call,
    ))
    .await
    {
        return failed(error.to_string());
    }
    if let Some(gate) = crate::tools::dispatch::current_effect_authority() {
        if let Err(error) = gate().await {
            if matches!(
                call.name.as_str(),
                "file_patch" | "file_write" | "command_run"
            ) {
                Box::pin(crate::tools::project::observe_refusal(
                    database, handles, request, run_id, call, &error,
                ))
                .await;
            }
            return failed_with_error(error);
        }
    }
    if let Some(binding) = request
        .installed_tools
        .iter()
        .find(|binding| binding.definition().name == call.name)
    {
        return match Box::pin(crate::tools::installed::execute(
            database,
            credentials.clone(),
            handles.mcp_stdio.clone(),
            data_dir,
            run_id,
            chat_id,
            &call.id,
            binding,
            call.arguments.clone(),
            request.tool_policy_revision.unwrap_or(0),
        ))
        .await
        {
            Ok(result) => result,
            // External failure can be ambiguous. No automatic retry/new name
            // parsing. Existing ordinary start/settlement owns the receipt.
            Err(error) if binding.is_external() => failed(format!("{error}. No retry was sent.")),
            Err(_) => {
                failed("Installed tool denied or failed; no successful result was confirmed.")
            }
        };
    }
    match call.name.as_str() {
        crate::tools::schedule_outcome::NAME => {
            match crate::tools::schedule_outcome::report(database, run_id, &call.arguments).await {
                Ok(()) => ok("Nothing changed.".to_owned()),
                Err(error) => failed(error.to_string()),
            }
        }
        "ask_user" => {
            if depth != 0 {
                return failed("Workers cannot ask the user.");
            }
            let (input, handoff) = match crate::tools::ask_user::parse(call.arguments.clone()) {
                Ok(input) => input,
                Err(error) => return failed(error),
            };
            match crate::runs::questions::ask(
                database, handles, run_id, chat_id, &call.id, input, handoff,
            )
            .await
            {
                Ok(output) => ok(output),
                Err(error) => failed(error.to_string()),
            }
        }
        "tool_search" => {
            match crate::tools::search::run(request, &call.arguments, declared).await {
                Ok(output) => ok(output),
                Err(error) => failed(error.to_string()),
            }
        }
        "show" => {
            if depth != 0 {
                return failed("Workers cannot show pieces to the user.");
            }
            crate::tools::show::run(
                database,
                handles,
                run_id,
                chat_id,
                &call.id,
                &call.arguments,
            )
            .await
        }
        "project_list" | "project_open" | "project_diff" => {
            let Some(bot_id) = request.bot_id.as_deref() else {
                return failed("Only a bot has project grants.");
            };
            let mut bot =
                match crate::storage::db::queries::bots::by_id(database, principal, bot_id).await {
                    Ok(Some(bot)) => bot,
                    Ok(None) => return failed("This bot is not available."),
                    Err(error) => return failed(error.to_string()),
                };
            let outcome = if call.name == "project_list" {
                crate::bots::project_tools::list(database, data_dir, principal, &bot).await
            } else {
                let selection = match crate::bots::project_tools::Selection::parse(&call.arguments)
                {
                    Ok(selection) => selection,
                    Err(error) => return failed(error.to_string()),
                };
                // Naming a project the bot hasn't been given asks for it first.
                match Box::pin(crate::bots::requests::before_selection(
                    database, handles, request, run_id, &call.id, &mut bot, &selection,
                ))
                .await
                {
                    Ok(None) => {}
                    Ok(Some(refused)) => return failed(refused),
                    Err(error) => return failed(error.to_string()),
                }
                if call.name == "project_open" {
                    #[cfg(unix)]
                    let current = selected_id().ok().flatten();
                    #[cfg(not(unix))]
                    let current: Option<String> = None;
                    crate::bots::project_tools::open(
                        database,
                        data_dir,
                        principal,
                        &bot,
                        selection,
                        current.as_deref(),
                    )
                    .await
                } else {
                    crate::bots::project_tools::diff(database, data_dir, principal, &bot, selection)
                        .await
                }
            };
            match outcome {
                Ok(text) => ok(text),
                Err(error) => failed(error.to_string()),
            }
        }
        "list_projects" => {
            match crate::projects::selection::choices(database, principal, None).await {
                Ok(projects) if projects.is_empty() => ok(
                    "No existing projects. Ask the user to open a directory with Project; do not use the daemon's working directory.",
                ),
                Ok(projects) => ok(projects
                    .into_iter()
                    .filter_map(|selection| {
                        let project = selection.record?;
                        #[cfg(unix)]
                        let current = selected_id().ok().flatten();
                        #[cfg(not(unix))]
                        let current = request.project_directory_id.clone();
                        let chosen = if selection
                            .directory
                            .as_ref()
                            .is_some_and(|d| Some(&d.id) == current.as_ref())
                        {
                            " [current]"
                        } else {
                            ""
                        };
                        let access = if selection.directory.is_some() {
                            "available"
                        } else {
                            "directory not authorized; user must open it first"
                        };
                        Some(format!(
                            "- ID {}: {}{chosen} ({}) — {access}",
                            project.id,
                            project.title,
                            project.location.unwrap_or_default()
                        ))
                    })
                    .collect::<Vec<_>>()
                    .join("\n")),
                Err(error) => failed(error.to_string()),
            }
        }
        "set_chat_project" => {
            let Some(id) = call
                .arguments
                .get("project_id")
                .and_then(Value::as_i64)
                .filter(|id| *id > 0)
            else {
                return missing("project_id");
            };
            #[cfg(unix)]
            {
                match crate::projects::selection::choose(database, request, run_id, id).await {
                    Ok(selection) => ok(format!(
                        "Project selected and saved to this chat: {}. Filesystem tools now use {}. This run will keep that directory.",
                        selection
                            .record
                            .as_ref()
                            .map(|p| p.title.as_str())
                            .unwrap_or("project"),
                        selection
                            .directory
                            .as_ref()
                            .map(|d| d.path.as_str())
                            .unwrap_or("")
                    )),
                    Err(error) => failed(error.to_string()),
                }
            }
            #[cfg(not(unix))]
            {
                let _ = id;
                failed(crate::projects::FILES_UNAVAILABLE)
            }
        }
        "create_project" => {
            let Some(title) = string_arg(&call.arguments, "title") else {
                return missing("title");
            };
            let Some(directory) = string_arg(&call.arguments, "directory") else {
                return missing("directory");
            };
            // The user's current role, so a non-admin's run can't create projects.
            let role = match crate::identity::IdentityService::new(database.clone())
                .user_role(principal)
                .await
            {
                Ok(Some(role)) => role,
                Ok(None) => return failed("Project creation is not authorized."),
                Err(error) => return failed(format!("{error:#}")),
            };
            let principal = crate::identity::Principal::verified(principal.to_owned(), role);
            match crate::projects::selection::create_for_run(
                database,
                run_id,
                data_dir,
                request.bot_id(),
                &principal,
                &title,
                &directory,
            )
            .await
            {
                Ok(created) => {
                    let (Some(project), Some(directory)) = (created.record, created.directory)
                    else {
                        return failed("Project was not created.");
                    };
                    ok(format!(
                        "Created project {} (ID {}) for {}. This chat still uses its current folder.",
                        project.title, project.id, directory.path
                    ))
                }
                Err(error) => failed(format!("{error:#}")),
            }
        }
        "create_task" => {
            let Some(title) = string_arg(&call.arguments, "title") else {
                return missing("title");
            };
            let location = string_arg(&call.arguments, "location");
            let result = Box::pin(crate::registry::service::create_task_note(
                database,
                &handles.lifecycle,
                request,
                run_id,
                &title,
                location.as_deref(),
            ))
            .await;
            match result {
                Ok((id, title)) => ok(format!(
                    "Created task note #{id}: {title}. No executable task or worker was started."
                )),
                Err(error) => failed(error.to_string()),
            }
        }
        "glob" => {
            match serde_json::from_value::<kanto_contracts::tools::project::FindFiles>(
                call.arguments.clone(),
            ) {
                Ok(request) => project_result(run_find_files(request).await),
                Err(error) => failed(format!("Invalid glob arguments: {error}")),
            }
        }
        "grep" => {
            match serde_json::from_value::<kanto_contracts::tools::project::SearchFiles>(
                call.arguments.clone(),
            ) {
                Ok(request) => project_result(run_search_files(request).await),
                Err(error) => failed(format!("Invalid grep arguments: {error}")),
            }
        }
        "file_read" => {
            match serde_json::from_value::<kanto_contracts::tools::project::ReadFile>(
                call.arguments.clone(),
            ) {
                Ok(request) => match crate::projects::read::PageRange::try_from(&request) {
                    Ok(range) => match skill_file {
                        Some((folder, file)) => project_result(
                            crate::tools::dispatch::read_skill_file(folder, file, range).await,
                        ),
                        None => project_result(run_read_page(request.path, range).await),
                    },
                    Err(error) => failed(format!("Invalid file_read arguments: {error}")),
                },
                Err(error) => failed(format!("Invalid file_read arguments: {error}")),
            }
        }
        "propose_plan" => {
            let Some(plan) = plan_markdown(&call.arguments) else {
                return failed(
                    "Plan must include an objective and at least one nonblank action, and fit within 256 KiB. Shorten oversized plans before presenting them.",
                );
            };
            // A plan too large for the todo bounds is still presented; the list stays as it was.
            let Some(todos) = kanto_contracts::todos::from_plan(&call.arguments) else {
                return ok("Plan presented for review. It could not be recorded as todos, so the todo list is unchanged. Wait for approval; do not begin implementation.".to_owned());
            };
            let steps = todos.len();
            // An unfinished list from earlier work stays; the plan only fills an empty or finished one.
            match Box::pin(crate::todos::save_plan(
                database,
                &handles.lifecycle,
                request,
                run_id,
                &todos,
            ))
            .await
            {
                Ok(true) => ok(format!(
                    "Plan recorded as the todo list ({steps} items, {} plan characters). Wait for approval; do not begin implementation.",
                    plan.chars().count()
                )),
                Ok(false) => ok(format!(
                    "Plan presented for review ({steps} steps). This chat already has unfinished todos, so the plan did not replace them."
                )),
                Err(error) => failed(format!("Could not record the plan as todos: {error:#}")),
            }
        }
        "todo_list" => {
            match crate::storage::db::queries::todos::load_todos(database, chat_id).await {
                Ok(todos) => ok(serde_json::to_string(&todos).unwrap_or_default()),
                Err(error) => failed(error.to_string()),
            }
        }
        "todo_write" => match crate::todos::validated_output(&call.arguments) {
            Ok(output) => ok(output),
            Err(error) => failed(error.to_string()),
        },
        "web_search" => match Box::pin(crate::tools::web_search::execute(
            database,
            credentials,
            &handles.provider_operations,
            request,
            run_id,
            call,
        ))
        .await
        {
            Ok(result) => result,
            Err(error) => failed(error.to_string()),
        },
        "web_fetch" => match Box::pin(crate::tools::web_fetch::execute(
            database,
            credentials,
            request,
            &call.arguments,
            web_fetch_addresses,
        ))
        .await
        {
            Ok(output) => ok(output),
            Err(error) => failed(error.to_string()),
        },
        #[cfg(target_os = "linux")]
        crate::desktops::TOOL => {
            match Box::pin(crate::desktops::call(
                database,
                handles,
                data_dir,
                request,
                run_id,
                call.arguments.clone(),
            ))
            .await
            {
                Ok(result) => result,
                Err(error) => failed(error.to_string()),
            }
        }
        "browser" => {
            Box::pin(crate::browser::tools::execute(
                database, handles, data_dir, principal, request, run_id, call,
            ))
            .await
        }
        "generate_media" => match Box::pin(crate::tools::generate_media::execute(
            database,
            data_dir,
            credentials,
            handles,
            request,
            run_id,
            &call.arguments,
        ))
        .await
        {
            Ok(result) => result,
            Err(error) => failed(error.to_string()),
        },
        "read_attachment" => {
            let Some(id) = string_arg(&call.arguments, "attachment_id") else {
                return missing("attachment_id");
            };
            let offset = match call.arguments.get("offset") {
                None => 0,
                Some(Value::Number(number)) => match number.as_u64() {
                    Some(n) => n,
                    None => return failed("Attachment offset must be a nonnegative integer."),
                },
                Some(_) => return failed("Attachment offset must be a nonnegative integer."),
            };
            let result = match call.arguments.get("encoding") {
                None => {
                    crate::attachments::service::run_text(
                        database,
                        data_dir,
                        &handles.blobs,
                        request,
                        Some(run_id),
                        &id,
                        offset,
                    )
                    .await
                }
                Some(Value::String(encoding)) if encoding == "utf8" => {
                    crate::attachments::service::run_text(
                        database,
                        data_dir,
                        &handles.blobs,
                        request,
                        Some(run_id),
                        &id,
                        offset,
                    )
                    .await
                }
                Some(Value::String(encoding)) if encoding == "base64" => {
                    crate::attachments::service::run_base64(
                        database,
                        data_dir,
                        &handles.blobs,
                        request,
                        Some(run_id),
                        &id,
                        offset,
                    )
                    .await
                }
                _ => return failed("Attachment encoding must be utf8 or base64."),
            };
            match result {
                Ok(content) => ok(content),
                Err(error) => failed(error.to_string()),
            }
        }
        "list_workflows" | "load_workflow" | "save_workflow" | "start_workflow" => {
            let context = match Box::pin(
                crate::runs::coordinator::RunContext::new(
                    database,
                    data_dir,
                    credential_store,
                    credentials,
                    handles.clone(),
                )
                .with_delegating_skills(run_id, request)
                .inherit_active_hooks(request, run_id),
            )
            .await
            {
                Ok(context) => context,
                Err(error) => return failed(error.to_string()),
            };
            crate::workflows::tools::execute(&context, request, run_id, call).await
        }
        "subagent_list" => {
            match crate::runs::workers::list(database, run_id, &call.arguments).await {
                Ok(output) => ok(output),
                Err(error) => failed(error.to_string()),
            }
        }
        "subagent_stop" | "subagent_message" => {
            let Some(worker) = string_arg(&call.arguments, "run_id") else {
                return missing("run_id");
            };
            let context = match Box::pin(
                crate::runs::coordinator::RunContext::new(
                    database,
                    data_dir,
                    credential_store,
                    credentials,
                    handles.clone(),
                )
                .inherit_active_hooks(request, run_id),
            )
            .await
            {
                Ok(context) => context,
                Err(error) => return failed(error.to_string()),
            };
            let result = if call.name == "subagent_stop" {
                crate::runs::workers::stop(&context, run_id, &worker).await
            } else {
                let Some(message) = string_arg(&call.arguments, "message") else {
                    return missing("message");
                };
                let background = match call.arguments.get("background") {
                    None => false,
                    Some(Value::Bool(value)) => *value,
                    Some(_) => return failed("`background` must be a boolean."),
                };
                Box::pin(crate::runs::workers::message(
                    &context, run_id, chat_id, depth, &worker, &message, background,
                ))
                .await
            };
            match result {
                Ok(output) => ok(output),
                Err(error) if error.is::<crate::runs::children::UnconfirmedChild>() => {
                    unknown(error.to_string())
                }
                Err(error) => failed(error.to_string()),
            }
        }
        crate::runs::project_agent::NAME => {
            let context = match Box::pin(
                crate::runs::coordinator::RunContext::new(
                    database,
                    data_dir,
                    credential_store,
                    credentials,
                    handles.clone(),
                )
                .with_delegating_skills(run_id, request)
                .inherit_active_hooks(request, run_id),
            )
            .await
            {
                Ok(context) => context,
                Err(error) => return failed(error.to_string()),
            };
            match Box::pin(crate::runs::project_agent::send(&context, request, run_id, chat_id, depth, call)).await {
                Ok(accepted) => ProjectToolResult {
                    project_details: Some(ProjectToolDetails::StartedWorker { run_id: accepted.run_id.clone() }),
                    ..ok(serde_json::json!({"run_id":accepted.run_id,"chat_id":accepted.chat_id,"status":"started"}).to_string())
                },
                Err(error) => {
                    if let Some(admitted) =
                        error.downcast_ref::<crate::runs::children::AdmittedLaunchFailure>()
                    {
                        ProjectToolResult {
                            project_details: Some(ProjectToolDetails::StartedWorker {
                                run_id: admitted.run_id.clone(),
                            }),
                            ..if admitted.uncertain {
                                unknown(error.to_string())
                            } else {
                                failed(error.to_string())
                            }
                        }
                    } else {
                        failed(error.to_string())
                    }
                }
            }
        }
        "subagent_start" => {
            let Some(agent_id) = string_arg(&call.arguments, "agent_id") else {
                return missing("agent_id");
            };
            let Some(task) = string_arg(&call.arguments, "task") else {
                return missing("task");
            };
            let background = match call.arguments.get("background") {
                None => false,
                Some(Value::Bool(background)) => *background,
                Some(_) => return failed("`background` must be a boolean."),
            };
            let run_context = match Box::pin(
                crate::runs::coordinator::RunContext::new(
                    database,
                    data_dir,
                    credential_store,
                    credentials,
                    handles.clone(),
                )
                .with_delegating_skills(run_id, request)
                .inherit_active_hooks(request, run_id),
            )
            .await
            {
                Ok(context) => context,
                Err(error) => return failed(error.to_string()),
            };
            let isolation = match call.arguments.get("isolation") {
                None => false,
                Some(Value::String(value)) if value == "worktree" => true,
                Some(_) => return failed("`isolation` must be worktree."),
            };
            let delegated = crate::runs::children::delegate_with_tool_call(
                &run_context,
                run_id,
                chat_id,
                depth,
                crate::runs::children::Delegate::Subagent(&agent_id),
                &task,
                background,
                isolation,
                None,
                Some(&call.id),
            )
            .await;
            match delegated {
                Ok(delegated) => ProjectToolResult {
                    project_details: Some(ProjectToolDetails::StartedWorker {
                        run_id: delegated.run_id,
                    }),
                    ..ok(delegated.output)
                },
                Err(error) if error.is::<crate::runs::children::UnconfirmedChild>() => {
                    unknown(error.to_string())
                }
                Err(error) => failed(error.to_string()),
            }
        }
        "memory" => match Box::pin(crate::memory::service::execute_for_run(
            database,
            data_dir,
            credential_store,
            credentials,
            &handles.lifecycle,
            request,
            run_id,
            &call.id,
            &call.arguments,
            request.memory_settings.as_ref(),
        ))
        .await
        {
            Ok(output) => ok(output),
            Err(error) => failed(error.to_string()),
        },
        "ask_memory" => {
            let Some(question) = string_arg(&call.arguments, "question") else {
                return missing("question");
            };
            let run_context = match Box::pin(
                crate::runs::coordinator::RunContext::new(
                    database,
                    data_dir,
                    credential_store,
                    credentials,
                    handles.clone(),
                )
                .inherit_active_hooks(request, run_id),
            )
            .await
            {
                Ok(context) => context,
                Err(error) => return failed(error.to_string()),
            };
            // The memory agent's short answer, which cites memory IDs, is the result.
            match Box::pin(crate::runs::children::delegate(
                &run_context,
                run_id,
                chat_id,
                depth,
                crate::runs::children::Delegate::Memory,
                &question,
                false,
                false,
                None,
            ))
            .await
            {
                Ok(delegated) => ok(delegated.output),
                Err(error) => failed(error.to_string()),
            }
        }
        "tell_memory" => {
            let Some(note) = string_arg(&call.arguments, "note") else {
                return missing("note");
            };
            let run_context = match Box::pin(
                crate::runs::coordinator::RunContext::new(
                    database,
                    data_dir,
                    credential_store,
                    credentials,
                    handles.clone(),
                )
                .inherit_active_hooks(request, run_id),
            )
            .await
            {
                Ok(context) => context,
                Err(error) => return failed(error.to_string()),
            };
            match Box::pin(crate::runs::children::tell_memory(
                &run_context,
                run_id,
                chat_id,
                depth,
                &note,
            ))
            .await
            {
                Ok(()) => {
                    ok("Memory note queued; the memory worker will report its result.".to_owned())
                }
                Err(error) => failed(error.to_string()),
            }
        }
        "secret_list" => {
            let unrestricted = request
                .access_scope()
                .is_some_and(kanto_contracts::runs::access::AccessScope::permits_unconfined_tools);
            let allowed =
                (request.bot_id().is_some() || !unrestricted).then(|| request.secret_names());
            let now = match crate::storage::unix_timestamp() {
                Ok(now) => now as i64,
                Err(error) => return failed(error.to_string()),
            };
            let secrets =
                crate::credentials::named::NamedSecrets::new(database.clone(), credentials.clone());
            match secrets
                .usable_names_for(
                    principal,
                    request.project_directory_id(),
                    request.bot_id(),
                    allowed,
                    now,
                )
                .await
            {
                Ok(names) => ok(serde_json::json!({ "secrets": names }).to_string()),
                Err(error) => failed(error.to_string()),
            }
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        "command_output" | "command_stop" | "command_list" => {
            match Box::pin(crate::tools::jobs::execute(
                database, handles, request, chat_id, run_id, call,
            ))
            .await
            {
                Ok(output) => ok(output),
                Err(error) => failed_with_error(error),
            }
        }
        "file_patch" | "file_write" | "command_run" | "lsp" => {
            Box::pin(crate::tools::project::execute(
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
        _ => match Box::pin(crate::tools::exported::execute(
            database,
            credentials,
            &handles.provider_operations,
            run_id,
            chat_id,
            call,
        ))
        .await
        {
            Some(Ok(result)) => result,
            Some(Err(error)) => failed(error.to_string()),
            None => failed(format!("Unknown backend tool: {}", call.name)),
        },
    }
}

/// Test-only layout probe of the ORIGINAL inner dispatch, not its boxed handle.
/// Never polls authority, reserves a tool, dispatches an effect or proves poll
/// stack depth. Kept here so tests do not widen execute_current's visibility.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(super) fn current_dispatch_layout(
    database: &Database,
    data_dir: &Path,
    credential_store: &CredentialStore,
    credentials: &crate::credentials::CredentialCustody,
    handles: &RuntimeHandles,
    request: &AdmittedRunRequest,
    chat_id: i64,
    run_id: &str,
    depth: i64,
    call: &ToolCall,
) -> usize {
    let future = Box::pin(execute_current(
        database,
        data_dir,
        credential_store,
        credentials,
        handles,
        request,
        chat_id,
        run_id,
        depth,
        call,
        &[],
        crate::tools::web_fetch::public_only,
    ));
    std::mem::size_of_val(future.as_ref().get_ref())
}

fn project_result(result: anyhow::Result<ProjectToolResult>) -> ProjectToolResult {
    result.unwrap_or_else(|error| failed(error.to_string()))
}
