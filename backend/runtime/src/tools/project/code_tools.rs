//! The lsp tool, and the errors and warnings reported after an edit. Both ask
//! the editor's own language servers; nothing here starts one of its own.
use super::*;
use crate::identity::IdentityService;
use crate::integrations::lsp;
use crate::projects::language::{
    LanguageRequestCancelled, LanguageService, LiveLanguageCaller, RunLanguageProject,
    CHAT_DOCUMENTS,
};
use anyhow::{Context, Result};
use futures_util::{future::BoxFuture, stream, StreamExt};
use kanto_contracts::hooks::HookOriginalOutcome;
use kanto_contracts::projects::language::{
    LanguageDiagnostic, LanguageOperation, LanguageResult, LocateTarget, Place,
};
use kanto_contracts::tools::project::FileChange;
use serde::Deserialize;
use std::{collections::BTreeMap, sync::Arc, time::Duration};
use tokio::time::{timeout_at, Instant};

/// A cold language server may need to index before it answers.
const TOOL_WAIT: Duration = Duration::from_secs(30);
/// One budget for live authorization, cold language-server startup and all edited files.
const DIAGNOSTICS_WAIT: Duration = Duration::from_secs(10);
const MAX_DIAGNOSTICS: usize = 20;
const MAX_PLACES: usize = 100;

pub(crate) const DESCRIPTION: &str = "Ask the project's language server about code. definition and references list where a symbol is defined or used, hover shows its type and documentation, and rename changes a symbol only when all the server's edits are in the given file. Give the file and the position of the symbol: line and column both start at 1 and the column counts characters. Positions are those of the file as it is on disk.";

pub(crate) fn schema() -> Value {
    serde_json::json!({
        "type":"object",
        "additionalProperties":false,
        "properties":{
            "operation":{"type":"string","enum":["definition","references","hover","rename"]},
            "path":{"type":"string","description":"Project-relative file that contains the symbol."},
            "line":{"type":"integer","minimum":1},
            "column":{"type":"integer","minimum":1},
            "new_name":{"type":"string","description":"The new name; only for rename."}
        },
        "required":["operation","path","line","column"]
    })
}

/// The saved Code tools setting, frozen into the run when it was accepted.
fn switched_on(request: &AdmittedRunRequest) -> bool {
    request
        .configuration
        .as_ref()
        .is_some_and(|configuration| configuration.preferences.editor.code_tools)
}

/// Code tools start trusted language servers on the host. Connector senders,
/// isolated worktrees and bots running in non-host engines don't get them.
pub(crate) fn enabled(request: &AdmittedRunRequest) -> bool {
    switched_on(request)
        && request
            .access_scope()
            .is_some_and(kanto_contracts::runs::access::AccessScope::permits_unconfined_tools)
        && request.worktree.is_none()
        && request.connector_delegation.is_none()
        && (request.bot_id().is_none()
            || matches!(
                request.engine(),
                Some(kanto_contracts::bots::EngineConfig::Host)
            ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Arguments {
    operation: Operation,
    path: String,
    line: u32,
    column: u32,
    new_name: Option<String>,
}
#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum Operation {
    Definition,
    References,
    Hover,
    Rename,
}

/// The parsed input path for a rename that failed before publication.
pub(super) fn rename_input(call: &ToolCall) -> Option<String> {
    let arguments: Arguments = serde_json::from_value(call.arguments.clone()).ok()?;
    matches!(arguments.operation, Operation::Rename).then_some(arguments.path)
}

struct Servers {
    service: Arc<LanguageService>,
    caller: LiveLanguageCaller,
    project: String,
    user: String,
}
async fn servers(
    database: &Database,
    handles: &RuntimeHandles,
    request: &AdmittedRunRequest,
    chat_id: i64,
    run_id: &str,
) -> Result<Servers> {
    anyhow::ensure!(
        switched_on(request),
        "Code tools are off. Turn on Code tools in the editor settings to use them."
    );
    anyhow::ensure!(
        enabled(request),
        "Code tools require Full host access and are unavailable in isolated worktrees or connector runs."
    );
    let service = handles
        .language
        .get()
        .cloned()
        .context("No language server is running here.")?;
    let user = authorize(database, request, chat_id).await?;
    let inherited = crate::tools::dispatch::current_effect_authority();
    let (project, directory) = crate::projects::lease::captured_project()?;
    anyhow::ensure!(
        !crate::projects::lease::is_container_home(&project),
        "Choose a project before using code tools."
    );
    let db = database.clone();
    let admitted = Arc::new(request.clone());
    let live_request = Arc::clone(&admitted);
    let run = run_id.to_owned();
    let lifecycle = handles.lifecycle.clone();
    let live: crate::projects::effect::LiveAuthority = Arc::new(move || {
        let db = db.clone();
        let admitted = live_request.clone();
        let run = run.clone();
        let lifecycle = lifecycle.clone();
        let inherited = inherited.clone();
        Box::pin(async move {
            anyhow::ensure!(
                !lifecycle.is_stopping(),
                "Runtime stopped before language request."
            );
            crate::policy::access::require_bound(&db, &admitted, &run, chat_id).await?;
            if let Some(check) = inherited {
                check().await?;
            }
            Ok(())
        })
    });
    let caller = LiveLanguageCaller::for_run(
        service.runtime_id().to_owned(),
        IdentityService::new(database.clone()),
        user,
        request.access_scope(),
        live,
        RunLanguageProject {
            request: admitted,
            id: project.clone(),
            directory,
        },
    )
    .await?;
    Ok(Servers {
        service,
        caller,
        project,
        user: user.to_owned(),
    })
}

pub(super) async fn lsp(
    database: &Database,
    handles: &RuntimeHandles,
    request: &AdmittedRunRequest,
    chat_id: i64,
    run_id: &str,
    call: &ToolCall,
) -> Result<ProjectToolResult> {
    let arguments: Arguments = serde_json::from_value(call.arguments.clone())?;
    let rename_call = matches!(arguments.operation, Operation::Rename);
    let answer = lsp_answer(database, handles, request, chat_id, run_id, &arguments).await;
    let answer = match answer {
        Ok(answer) => answer,
        Err(error) if rename_call => {
            return Ok(rename_failure(
                database,
                handles,
                request,
                run_id,
                call,
                arguments.path,
                error,
            )
            .await);
        }
        Err(error) => return Err(error),
    };
    match answer {
        LanguageResult::Pending { reason } | LanguageResult::Unavailable { reason } => {
            if rename_call {
                gates::after_rename_without_edits(
                    database,
                    handles,
                    request,
                    run_id,
                    call,
                    arguments.path,
                    HookOriginalOutcome::Failed,
                )
                .await;
            }
            Ok(failed(reason))
        }
        LanguageResult::Places(places) if !rename_call => Ok(text(describe_places(&places))),
        LanguageResult::Hover { contents, .. } if !rename_call && contents.is_empty() => {
            Ok(text("The server has nothing on this symbol.".into()))
        }
        LanguageResult::Hover { contents, .. } if !rename_call => Ok(text(contents.join("\n\n"))),
        LanguageResult::Rename(changes) if rename_call && changes.is_empty() => {
            gates::after_rename_without_edits(
                database,
                handles,
                request,
                run_id,
                call,
                arguments.path,
                HookOriginalOutcome::Succeeded,
            )
            .await;
            Ok(text("Nothing to rename here.".into()))
        }
        LanguageResult::Rename(changes) if rename_call => {
            rename(
                database,
                handles,
                request,
                chat_id,
                run_id,
                call,
                arguments.path,
                changes,
            )
            .await
        }
        _ => {
            let error = anyhow::anyhow!("The language server gave an unexpected answer.");
            if rename_call {
                Ok(rename_failure(
                    database,
                    handles,
                    request,
                    run_id,
                    call,
                    arguments.path,
                    error,
                )
                .await)
            } else {
                Err(error)
            }
        }
    }
}

async fn lsp_answer(
    database: &Database,
    handles: &RuntimeHandles,
    request: &AdmittedRunRequest,
    chat_id: i64,
    run_id: &str,
    arguments: &Arguments,
) -> Result<LanguageResult> {
    let servers = servers(database, handles, request, chat_id, run_id).await?;
    let (line, column, operation, new_name) = (
        arguments.line,
        arguments.column,
        arguments.operation,
        arguments.new_name.as_ref(),
    );
    // The saved lsp rules are read once for this call. A location they deny is
    // left out before its file is read; a rule change during the call fails it.
    let revision = request.tool_policy_revision.unwrap_or(0);
    let policies = crate::policy::settings::ToolPolicies::new(database.clone());
    let policy = policies
        .snapshot(&servers.user, Some(servers.project.as_str()), revision)
        .await?;
    let (_, answer) = servers
        .service
        .on_disk(
            &servers.caller,
            &servers.project,
            chat_id,
            &arguments.path,
            |text| {
                let offset = lsp::offset_at(text, line, column)?;
                Ok(match operation {
                    Operation::Definition => LanguageOperation::Locate {
                        target: LocateTarget::Definition,
                        offset,
                    },
                    Operation::References => LanguageOperation::Locate {
                        target: LocateTarget::References,
                        offset,
                    },
                    Operation::Hover => LanguageOperation::Hover { offset },
                    Operation::Rename => LanguageOperation::Rename {
                        offset,
                        new_name: new_name.context("rename needs new_name.")?.clone(),
                    },
                })
            },
            TOOL_WAIT,
            &|path: &str| lsp_location_allowed(&policy, &servers.project, path),
        )
        .await?;
    policies
        .snapshot(&servers.user, Some(servers.project.as_str()), revision)
        .await?;
    Ok(answer)
}

async fn rename_failure(
    database: &Database,
    handles: &RuntimeHandles,
    request: &AdmittedRunRequest,
    run: &str,
    call: &ToolCall,
    path: String,
    error: anyhow::Error,
) -> ProjectToolResult {
    let outcome = if error.is::<crate::runs::cancellation::RunCancelled>()
        || error.is::<LanguageRequestCancelled>()
    {
        HookOriginalOutcome::Cancelled
    } else {
        HookOriginalOutcome::Failed
    };
    // No file publication was attempted. Return the failure as a tool result
    // so the generic project observer doesn't emit a second, uncertain event.
    gates::after_rename_without_edits(database, handles, request, run, call, path, outcome).await;
    failed(format!("{error:#}"))
}

/// Fails unless the person's tool rules let `tool` use this path.
async fn require_path(
    database: &Database,
    request: &AdmittedRunRequest,
    user: &str,
    tool: &str,
    path: &str,
) -> Result<()> {
    let project = crate::projects::lease::selected_id()?;
    crate::policy::settings::ToolPolicies::new(database.clone())
        .require(
            user,
            request.tool_policy_revision.unwrap_or(0),
            tool,
            &crate::policy::settings::MeasuredEffect {
                project: project.as_deref(),
                path: Some(path),
                program: None,
                host: None,
                path_confined: true,
                program_confined: false,
                network_confined: false,
            },
        )
        .await
}

/// Whether the saved lsp rules, as `snapshot` read them, let this call use a
/// location in `path`. A denied location is not an error; the caller leaves it out.
fn lsp_location_allowed(
    policy: &kanto_contracts::tools::policy::ToolPolicy,
    project: &str,
    path: &str,
) -> bool {
    crate::policy::settings::intersect(
        policy,
        "lsp",
        &crate::policy::settings::MeasuredEffect {
            project: Some(project),
            path: Some(path),
            program: None,
            host: None,
            path_confined: true,
            program_confined: false,
            network_confined: false,
        },
    )
    .is_ok()
}

/// A rename is written like `file_patch`: same path rules, hooks and publication.
async fn rename(
    database: &Database,
    handles: &RuntimeHandles,
    request: &AdmittedRunRequest,
    chat_id: i64,
    run_id: &str,
    call: &ToolCall,
    input_path: String,
    changes: Vec<FileChange>,
) -> Result<ProjectToolResult> {
    let paths: Vec<String> = changes.iter().map(|change| change.path.clone()).collect();
    let result = async {
        let user = authorize(database, request, chat_id).await?;
        // Every file it changes must be one the person lets both tools touch.
        for path in &paths {
            for tool in ["file_patch", "lsp"] {
                require_path(database, request, user, tool, path).await?;
            }
        }
        let gate = Box::pin(gates::before_files(
            database, handles, request, run_id, call, paths,
        ))
        .await?
        .map(Arc::new);
        let authority = crate::projects::lease::RunFileAuthority::capture(
            database, handles, request, chat_id, run_id,
        )?;
        publish(authority, gate, move |dir| {
            // Like file_patch, check every file before the first write.
            for change in &changes {
                crate::projects::Directory::writable_parts(&change.path)?;
                anyhow::ensure!(
                    dir.read(&change.path)? == change.before,
                    "{} changed while the rename was prepared. Nothing was renamed; try again.",
                    change.path
                );
            }
            // Publication reports partial effects in EditOutcome, not as Err.
            Ok(dir.publish_edits(changes))
        })
        .await
    }
    .await;
    match result {
        Ok((done, _)) => Ok(done),
        // A lost publication worker may have written before its outcome was lost.
        Err(error) if error.is::<tokio::task::JoinError>() => Err(error),
        Err(error) => {
            Ok(rename_failure(database, handles, request, run_id, call, input_path, error).await)
        }
    }
}

fn text(output: String) -> ProjectToolResult {
    ProjectToolResult {
        ok: true,
        output,
        sources: None,
        project_details: None,
    }
}

fn describe_places(places: &[Place]) -> String {
    if places.is_empty() {
        return "No results.".into();
    }
    let mut lines: Vec<String> = places
        .iter()
        .take(MAX_PLACES)
        .map(|place| {
            format!(
                "{}:{}:{}: {}",
                place.path,
                place.line,
                place
                    .column
                    .map(|column| column.to_string())
                    .unwrap_or_else(|| "?".into()),
                place.text.trim()
            )
        })
        .collect();
    if places.len() > MAX_PLACES {
        lines.push(format!("... and {} more", places.len() - MAX_PLACES));
    }
    lines.join("\n")
}

/// Adds available errors and warnings from the edited files within one short deadline.
pub(super) async fn with_diagnostics(
    database: &Database,
    handles: &RuntimeHandles,
    request: &AdmittedRunRequest,
    chat_id: i64,
    run_id: &str,
    call: &ToolCall,
    paths: Vec<String>,
    mut result: ProjectToolResult,
) -> ProjectToolResult {
    if !enabled(request) {
        return result;
    }
    let lsp_call = ToolCall {
        id: call.id.clone(),
        name: "lsp".into(),
        arguments: serde_json::json!({}),
    };
    if crate::policy::access::require_tool(request, &lsp_call).is_err() {
        return result;
    }
    if paths.is_empty() {
        return result;
    }
    let deadline = Instant::now() + DIAGNOSTICS_WAIT;
    let Ok(Ok((servers, policy))) = timeout_at(deadline, async {
        let servers = servers(database, handles, request, chat_id, run_id).await?;
        let policy = crate::policy::settings::ToolPolicies::new(database.clone())
            .snapshot(
                &servers.user,
                Some(&servers.project),
                request.tool_policy_revision.unwrap_or(0),
            )
            .await?;
        Ok::<_, anyhow::Error>((servers, policy))
    })
    .await
    else {
        return result;
    };
    let allowed: Vec<_> = paths
        .iter()
        .filter(|path| lsp_location_allowed(&policy, &servers.project, path))
        .collect();
    let mut checks: Vec<DiagnosticCheck<'_>> = Vec::with_capacity(allowed.len());
    for (index, &path) in allowed.iter().enumerate() {
        let servers = &servers;
        checks.push(Box::pin(async move {
            (index, check_file(servers, chat_id, path, deadline).await)
        }));
    }
    let (reports, omitted) = collect_diagnostics(deadline, checks).await;
    if reports.is_empty() {
        return result;
    }
    let mut lines = Vec::new();
    for (index, (file, items)) in reports {
        append_diagnostics(allowed[index], &file, &items, &mut lines);
    }
    if omitted > 0 {
        lines.push(format!("... and {omitted} more"));
    }
    result.output = format!(
        "{}\n\nErrors and warnings:\n{}",
        result.output,
        lines.join("\n")
    );
    result
}

type DiagnosticReport = (String, Vec<LanguageDiagnostic>);
type DiagnosticCheck<'a> = BoxFuture<'a, (usize, Option<DiagnosticReport>)>;

async fn collect_diagnostics(
    deadline: Instant,
    checks: Vec<DiagnosticCheck<'_>>,
) -> (BTreeMap<usize, DiagnosticReport>, usize) {
    // Busy documents are pinned by their operations. A completed check frees
    // a slot immediately so a slow file cannot block the next batch.
    let pending = stream::iter(checks).buffer_unordered(CHAT_DOCUMENTS);
    tokio::pin!(pending);
    let mut reports = BTreeMap::new();
    let mut omitted = 0;
    while Instant::now() < deadline {
        let Ok(Some((index, report))) = timeout_at(deadline, pending.next()).await else {
            break;
        };
        if Instant::now() >= deadline {
            break;
        }
        let Some((file, mut items)) = report else {
            continue;
        };
        items.retain(reportable);
        if items.is_empty() {
            continue;
        }
        reports.insert(index, (file, items));
        // Keep only the display allowance, in patch order, even if files
        // complete out of order. Count dropped entries without rendering them.
        let mut remaining = MAX_DIAGNOSTICS;
        reports.retain(|_, (_, items)| {
            omitted += items.len().saturating_sub(remaining);
            items.truncate(remaining);
            remaining -= items.len();
            !items.is_empty()
        });
    }
    (reports, omitted)
}

async fn check_file(
    servers: &Servers,
    chat_id: i64,
    path: &str,
    deadline: Instant,
) -> Option<DiagnosticReport> {
    let answer = servers
        .service
        .on_disk(
            &servers.caller,
            &servers.project,
            chat_id,
            path,
            |_| Ok(LanguageOperation::Diagnostics),
            deadline.saturating_duration_since(Instant::now()),
            // Diagnostics answers carry no locations, so the location filter is never used.
            &|_: &str| false,
        )
        .await;
    match answer {
        Ok((file, LanguageResult::Diagnostics { items, .. })) => Some((file, items)),
        _ => None,
    }
}

fn reportable(item: &LanguageDiagnostic) -> bool {
    // Information and hints are not what an edit needs to hear about.
    matches!(item.severity, None | Some(1 | 2))
}

fn append_diagnostics(
    path: &str,
    file: &str,
    items: &[LanguageDiagnostic],
    lines: &mut Vec<String>,
) -> usize {
    let mut omitted = 0;
    for item in items.iter().filter(|item| reportable(item)) {
        if lines.len() >= MAX_DIAGNOSTICS {
            omitted += 1;
            continue;
        }
        let (line, column) = lsp::line_column(file, item.range.start);
        let kind = if item.severity == Some(2) {
            "warning"
        } else {
            "error"
        };
        let message: String = item.message.trim().chars().take(300).collect();
        let origin = [item.source.as_deref(), item.code.as_deref()]
            .into_iter()
            .flatten()
            .filter(|part| !part.is_empty())
            .map(|part| part.chars().take(60).collect::<String>())
            .collect::<Vec<_>>()
            .join(" ");
        let origin = if origin.is_empty() {
            origin
        } else {
            format!(" [{origin}]")
        };
        lines.push(format!("{path}:{line}:{column} {kind}: {message}{origin}"));
    }
    omitted
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_contracts::projects::language::ByteRange;

    fn diagnostic(start: u32, severity: Option<u8>, message: &str) -> LanguageDiagnostic {
        LanguageDiagnostic {
            range: ByteRange {
                start,
                end: start + 1,
            },
            severity,
            message: message.into(),
            source: Some("rustc".into()),
            code: Some("E0308".into()),
        }
    }

    #[test]
    fn errors_and_warnings_are_listed_with_positions_and_hints_are_not() {
        let mut lines = Vec::new();
        let omitted = append_diagnostics(
            "src/a.rs",
            "fn a() {}\nlet 🙂x = 1;\n",
            &[
                diagnostic(10, Some(1), "mismatched types"),
                diagnostic(18, Some(2), " unused \n"),
                diagnostic(0, Some(3), "info"),
                diagnostic(0, Some(4), "hint"),
                diagnostic(0, None, "no severity"),
            ],
            &mut lines,
        );
        assert_eq!(omitted, 0);
        assert_eq!(
            lines,
            [
                "src/a.rs:2:1 error: mismatched types [rustc E0308]",
                "src/a.rs:2:6 warning: unused [rustc E0308]",
                "src/a.rs:1:1 error: no severity [rustc E0308]",
            ]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn one_slow_diagnostic_does_not_hold_later_files_past_the_shared_deadline() {
        let deadline = Instant::now() + DIAGNOSTICS_WAIT;
        let mut checks: Vec<DiagnosticCheck<'_>> = Vec::new();
        for index in 0..=CHAT_DOCUMENTS {
            checks.push(Box::pin(async move {
                let wait = match index {
                    0 => Duration::from_secs(2),
                    1 => DIAGNOSTICS_WAIT * 2,
                    _ => Duration::from_secs(1),
                };
                tokio::time::sleep(wait).await;
                let report = (
                    "x".into(),
                    vec![diagnostic(0, Some(2), "warning"); MAX_DIAGNOSTICS / 2],
                );
                (index, Some(report))
            }));
        }
        let (reports, omitted) = collect_diagnostics(deadline, checks).await;
        assert!(Instant::now() < deadline + Duration::from_secs(1));
        assert_eq!(reports.keys().copied().collect::<Vec<_>>(), [0, 2]);
        // Includes the file queued behind the initial four occupied slots.
        assert_eq!(omitted, (CHAT_DOCUMENTS - 2) * (MAX_DIAGNOSTICS / 2));
    }

    #[test]
    fn places_read_as_path_line_column_and_cap() {
        let place = |line| Place {
            path: "a.rs".into(),
            line,
            column: Some(2),
            text: "  let x;".into(),
        };
        assert_eq!(describe_places(&[]), "No results.");
        assert_eq!(describe_places(&[place(3)]), "a.rs:3:2: let x;");
        let many: Vec<_> = (1..=101).map(place).collect();
        assert!(describe_places(&many).ends_with("... and 1 more"));
    }
}
