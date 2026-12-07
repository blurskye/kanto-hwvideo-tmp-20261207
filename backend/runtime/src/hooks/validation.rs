use super::HookInstallation;
use anyhow::{ensure, Result};
use kanto_contracts::hooks::*;

pub(crate) fn id(value: &str) -> Result<()> {
    ensure!(
        !value.is_empty()
            && value.len() <= 128
            && value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-.:".contains(&b)),
        "Invalid hook/operation identity."
    );
    Ok(())
}
fn relative(value: &str, allow_dot: bool) -> Result<()> {
    ensure!(
        !value.is_empty()
            && value.len() <= 4096
            && !value.contains('\0')
            && !value.starts_with('/')
            && !value.contains('\\')
            && (allow_dot && value == "."
                || value
                    .split('/')
                    .all(|p| !p.is_empty() && p != "." && p != "..")),
        "Choose a normalized project-relative path."
    );
    Ok(())
}
fn command(command: &HookCommand) -> Result<()> {
    ensure!(
        command.executable.starts_with('/')
            && command.executable.len() <= 4096
            && !command.executable.contains('\0')
            && !command.executable.split('/').any(|p| p == ".."),
        "Choose an exact absolute executable path."
    );
    ensure!(
        command.arguments.len() <= 64
            && command
                .arguments
                .iter()
                .all(|a| a.len() <= 4096 && !a.contains('\0'))
            && command.arguments.iter().map(String::len).sum::<usize>() <= 16 * 1024,
        "Command arguments exceed bounds."
    );
    relative(&command.cwd, true)?;
    ensure!(command.secrets.len() <= 16, "Too many secret bindings.");
    let mut names = std::collections::HashSet::new();
    for binding in &command.secrets {
        id(&binding.secret_id)?;
        ensure!(
            binding.expected_revision > 0,
            "Secret reference requires its exact positive revision."
        );
        ensure!(
            !binding.environment_name.is_empty()
                && binding.environment_name.len() <= 64
                && binding
                    .environment_name
                    .bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
                && !binding.environment_name.as_bytes()[0].is_ascii_digit()
                && names.insert(&binding.environment_name),
            "Invalid or duplicate secret environment name."
        );
    }
    Ok(())
}
pub(crate) fn validate(draft: &HookDraft) -> Result<()> {
    ensure!(
        draft.schema_version == HOOK_SCHEMA_VERSION,
        "Unsupported hook configuration version."
    );
    ensure!(
        !draft.name.trim().is_empty()
            && draft.name.len() <= 256
            && !draft.name.chars().any(char::is_control),
        "Choose a hook name of at most 256 bytes."
    );
    ensure!(
        draft.timeout_seconds > 0
            && draft.timeout_seconds
                <= if matches!(draft.action, HookAction::Check { .. }) {
                    300
                } else {
                    30
                },
        "Ordinary hooks allow 1–30 seconds; checks explicitly allow up to five minutes."
    );
    ensure!(
        draft.event.is_gate() || draft.failure_policy == HookFailurePolicy::Warn,
        "After-effect/terminal hooks are warning-only; original outcomes cannot be rolled back."
    );
    if let HookScope::Project { directory_id } = &draft.scope {
        id(directory_id)?;
    }
    if let HookScope::Bot { bot_id } = &draft.scope {
        id(bot_id)?;
    }
    ensure!(
        draft.filter.tool_kinds.len() <= 32
            && draft.filter.file_globs.len() <= 32
            && draft.filter.outcomes.len() <= 4
            && draft.filter.command_patterns.len() <= 32,
        "Hook filter exceeds bounds."
    );
    for tool in &draft.filter.tool_kinds {
        id(tool)?;
    }
    validate_filters(draft)?;
    for glob in &draft.filter.file_globs {
        relative(glob, false)?;
    }
    super::filters::compile(&draft.filter.file_globs)?;
    for pattern in &draft.filter.command_patterns {
        ensure!(
            !pattern.trim().is_empty()
                && pattern.len() <= 1024
                && !pattern.chars().any(char::is_control),
            "Choose a nonempty command pattern of at most 1024 bytes."
        );
    }
    super::filters::compile_commands(&draft.filter.command_patterns)?;
    if let HookScope::Project { directory_id } = &draft.scope {
        ensure!(
            draft
                .action
                .directory_id()
                .is_none_or(|action| action == directory_id.as_str()),
            "Choose the same project for the hook scope and its action."
        );
    }
    // A command not made for one project runs through the run's engine, which takes
    // no secrets with the hook's input.
    if draft
        .action
        .command()
        .is_some_and(|command| !command.secrets.is_empty())
    {
        ensure!(
            matches!(draft.scope, HookScope::Project { .. }),
            "A hook that uses secrets must be for one project: choose that project, or remove the secrets."
        );
    }
    if draft.event == HookEventKind::NeedsYou {
        ensure!(
            matches!(draft.action, HookAction::Command { .. }),
            "A Needs you hook runs a command."
        );
        // No run is going when something needs you, so there is no run's project to use.
        ensure!(
            matches!(draft.scope, HookScope::Project { .. }),
            "A Needs you hook runs its command in one project: choose that project."
        );
        ensure!(
            draft.failure_policy == HookFailurePolicy::Warn,
            "A Needs you hook never blocks anything."
        );
        ensure!(
            draft.filter == HookFilter::default(),
            "A Needs you hook takes no filters."
        );
    }
    match &draft.action {
        HookAction::Command { command: c }
        | HookAction::ManagedFormatter { command: c }
        | HookAction::Check {
            check: HookCheck::Command { command: c },
        } => command(c)?,
        HookAction::Check {
            check: HookCheck::FileExists { directory_id, path },
        } => {
            id(directory_id)?;
            relative(path, false)?;
        }
        HookAction::Check {
            check: HookCheck::FileRevisionUnchanged,
        } => ensure!(
            draft.event == HookEventKind::AfterFileEdit
                || (draft.event == HookEventKind::AfterTool && matches_committed_edit(draft))
                || (draft.event == HookEventKind::BeforeTool && before_edit_tools(draft)),
            "Revision checks need filters that allow a committed file edit, or Before tool limited to file writes and patches."
        ),
        HookAction::ConnectorNotification {
            bot_id,
            destination,
        } => {
            id(bot_id)?;
            ensure!(
                !matches!(&draft.scope, HookScope::Bot { bot_id: scoped } if scoped != bot_id),
                "Choose the same Bot for the scope and notification."
            );
            id(&destination.source_id)?;
            id(&destination.conversation_id)?;
            if let Some(thread) = &destination.thread_id {
                id(thread)?;
            }
            ensure!(
                !draft.event.is_gate(),
                "Connector notifications cannot grant or gate an effect."
            );
        }
    }
    if matches!(draft.action, HookAction::ManagedFormatter { .. }) {
        ensure!(
            draft.event == HookEventKind::AfterFileEdit,
            "Managed formatter requires a committed file edit."
        );
    }
    Ok(())
}
fn before_edit_tools(draft: &HookDraft) -> bool {
    !draft.filter.tool_kinds.is_empty()
        && draft
            .filter
            .tool_kinds
            .iter()
            .all(|kind| matches!(kind.as_str(), "file_write" | "file_patch"))
}

fn matches_committed_edit(draft: &HookDraft) -> bool {
    let filter = &draft.filter;
    (filter.tool_kinds.is_empty()
        || filter
            .tool_kinds
            .iter()
            .any(|kind| matches!(kind.as_str(), "file_write" | "file_patch" | "lsp")))
        && (filter.outcomes.is_empty() || filter.outcomes.contains(&HookOriginalOutcome::Succeeded))
}

fn validate_filters(draft: &HookDraft) -> Result<()> {
    let tool_event = draft.event.has_tool_filters();
    if !draft.filter.command_patterns.is_empty() {
        ensure!(
            draft.event == HookEventKind::BeforeTool,
            "Command patterns require a Before tool event."
        );
        ensure!(
            draft.filter.tool_kinds.is_empty()
                || draft
                    .filter
                    .tool_kinds
                    .iter()
                    .any(|kind| kind == "command_run"),
            "A command pattern requires the command tool."
        );
        ensure!(
            draft.filter.file_globs.is_empty(),
            "Choose a command pattern or a file filter, not both."
        );
    }
    ensure!(
        tool_event || draft.filter.tool_kinds.is_empty(),
        "This event does not have a tool filter."
    );
    if !draft.filter.file_globs.is_empty() {
        ensure!(
            tool_event,
            "File filters require an observable exact file target."
        );
        ensure!(
            draft.event != HookEventKind::BeforeTool || before_edit_tools(draft),
            "Before tool file filters need a tool list limited to file writes and patches."
        );
        ensure!(
            !draft.filter.tool_kinds.iter().any(|kind| kind == "file_read"),
            "File-filtered read hooks are not supported yet. Remove the file filter or choose file-edit tools."
        );
    }
    if !draft.filter.outcomes.is_empty() {
        let fixed_outcome = match draft.event {
            HookEventKind::AfterFileEdit | HookEventKind::Finished => {
                HookOriginalOutcome::Succeeded
            }
            HookEventKind::Failed => HookOriginalOutcome::Failed,
            HookEventKind::AfterTool => return Ok(()),
            _ => anyhow::bail!("This event does not have an outcome filter."),
        };
        ensure!(
            draft.filter.outcomes.contains(&fixed_outcome),
            "The outcome filter excludes every outcome for this event."
        );
    }
    Ok(())
}

pub(super) fn require_installation(
    draft: &HookDraft,
    installation: &HookInstallation,
) -> Result<()> {
    let supported = installed_support(draft, installation);
    ensure!(
        supported.available,
        "Required hook cannot be admitted: {}",
        supported.reason
    );
    Ok(())
}
pub(super) fn require_attempt(
    draft: &HookDraft,
    request: &crate::runs::context::AdmittedRunRequest,
) -> Result<()> {
    if let Some(directory) = draft.action.directory_id() {
        ensure!(request.project_directory_id.as_deref() == Some(directory), "Required hook needs its exact admitted project binding; select that project or change the policy. No implicit scope expansion.");
    }
    // A command not made for one project runs in the run's own project.
    ensure!(
        draft.action.command().is_none() || request.project_directory_id.is_some(),
        "Required hook “{}” runs in the run's project, and this run has none: pick a project or make the hook optional.",
        draft.name
    );
    Ok(())
}
pub fn support(draft: &HookDraft, installation: &HookInstallation) -> HookSupport {
    if let Err(error) = validate(draft) {
        return unavailable(&error.to_string());
    }
    installed_support(draft, installation)
}

pub(super) fn installed_support(draft: &HookDraft, installation: &HookInstallation) -> HookSupport {
    if !installation.events.contains(&draft.event) {
        return unavailable("This event can't run on this install yet.");
    }
    // Keep checking filter compatibility on captures made before draft validation
    // was tightened, without compiling their globs again for each event.
    if let Err(error) = validate_filters(draft) {
        return unavailable(&error.to_string());
    }
    #[cfg(target_os = "linux")]
    if draft.failure_policy == HookFailurePolicy::Required
        && draft.event == HookEventKind::BeforeTool
        && (draft.filter.tool_kinds.is_empty()
            || draft
                .filter
                .tool_kinds
                .iter()
                .any(|kind| kind == "command_run"))
        && installation.native_command.is_none()
    {
        return unavailable("A required hook can't run shell commands on this install. Make it optional, or limit it to other tools.");
    }
    match &draft.action {
        HookAction::ManagedFormatter { command } if !command.secrets.is_empty() => unavailable("A formatter that uses secrets can't return edits. Remove its secrets to use it."),
        HookAction::Check { check: HookCheck::FileExists { .. } | HookCheck::FileRevisionUnchanged } => {
            if cfg!(unix) { HookSupport { available: true, reason: "Checks a file's state. It does not run linters or tests.".into() } }
            else { unavailable("File checks only work on Unix systems.") }
        }
        HookAction::Command { command } | HookAction::Check { check: HookCheck::Command { command } } | HookAction::ManagedFormatter { command } if !command.secrets.is_empty() && !installation.command_secrets => unavailable("Hooks can't use named secrets yet."),
        HookAction::Command { .. } | HookAction::Check { check: HookCheck::Command { .. } } if installation.command.is_some() => HookSupport { available: true, reason: runs_where(draft).into() },
        HookAction::Command { .. } | HookAction::Check { check: HookCheck::Command { .. } } => unavailable("Hook commands can't run on this install."),
        HookAction::ManagedFormatter { .. } if installation.formatter.is_some() => HookSupport { available: true, reason: format!("{} The first formatter that changes the file wins. Newer file edits and unsaved editor changes are kept. Output is limited to 256 KiB.", if matches!(draft.scope, HookScope::Project { .. }) { "Formats the file without a sandbox. Files an agent can edit can affect what the command runs." } else { "Formats the file in the run's project, with that run's access." }) },
        HookAction::ManagedFormatter { .. } => unavailable("Formatter hooks can't run yet."),
        HookAction::ConnectorNotification { .. } if installation.notification.is_some() => HookSupport { available: true, reason: "Sends a short message through this bot's connector. Unconfirmed messages are not sent again.".into() },
        HookAction::ConnectorNotification { .. } => unavailable("This hook can't send messages to a connector yet."),
    }
}
pub(super) fn test_support(draft: &HookDraft, installation: &HookInstallation) -> HookSupport {
    let supported = support(draft, installation);
    if supported.available
        && matches!(
            draft.action,
            HookAction::ManagedFormatter { .. }
                | HookAction::ConnectorNotification { .. }
                | HookAction::Check {
                    check: HookCheck::FileRevisionUnchanged
                }
        )
    {
        return unavailable("This hook can't be tested from Settings.");
    }
    if supported.available
        && draft.action.command().is_some()
        && !matches!(draft.scope, HookScope::Project { .. })
    {
        return unavailable(
            "This hook runs in each run's project, so it can only be tried in a run.",
        );
    }
    supported
}

/// Where a command runs, as the hook editor says it.
fn runs_where(draft: &HookDraft) -> &'static str {
    if matches!(draft.scope, HookScope::Project { .. }) {
        "Runs without a sandbox, using the machine's permissions. Files an agent can edit can affect what the command runs."
    } else {
        "Runs in the project of each run, with that run's access. A run without a project skips it, or doesn't start if it is required."
    }
}

fn unavailable(reason: &str) -> HookSupport {
    HookSupport {
        available: false,
        reason: reason.into(),
    }
}
