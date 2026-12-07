//! Captures and dispatches event hooks through the runtime's existing authority and effect owners.

use super::{configuration, filters, run_capture_id, validation};
use crate::{
    identity::Principal,
    projects::effect::LiveAuthority,
    resources::{OwnedWork, RuntimeResources},
    storage::db::{queries::hooks as q, Database, Transaction},
};
use anyhow::{ensure, Result};
use kanto_contracts::{hooks::*, projects::editor::FileSnapshot};
use std::{future::Future, pin::Pin, sync::Arc};

/// Safe setup failures; never include paths, secrets or raw process output.
#[derive(Debug)]
pub(crate) enum HookSetupError {
    #[cfg(target_os = "linux")]
    WorkingDirectory,
    #[cfg(target_os = "linux")]
    FormatterProtocol,
    #[cfg(target_os = "linux")]
    FormatterStale,
    #[cfg(target_os = "linux")]
    Executable,
    #[cfg(target_os = "linux")]
    CopySecrets,
    #[cfg(target_os = "linux")]
    CopyEngine,
    NoProject,
    ConnectorBinding,
    NamedSecrets,
}

impl std::fmt::Display for HookSetupError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            #[cfg(target_os = "linux")]
            Self::WorkingDirectory => "Hook working directory is missing or unavailable; check the configured directory.",
            #[cfg(target_os = "linux")]
            Self::FormatterProtocol => "Formatter must return schema_version=1 and formatted_content JSON within the output limit. Process output is withheld; no edit published.",
            #[cfg(target_os = "linux")]
            Self::FormatterStale => "File changed before formatting.",
            #[cfg(target_os = "linux")]
            Self::Executable => "Hook executable is missing or not executable; check the configured command.",
            #[cfg(target_os = "linux")]
            Self::CopySecrets => "Hooks with secrets can't run in a bot copy. Remove the secrets or run the hook outside the bot.",
            #[cfg(target_os = "linux")]
            Self::CopyEngine => "This run's command engine is unavailable, so its command hooks can't run.",
            Self::NoProject => "Skipped: this run has no project for the hook to run in.",
            Self::ConnectorBinding => "Original Bot connection is unavailable. No notification was sent.",
            Self::NamedSecrets => "Hook named secrets are unavailable; check their grants and saved revisions.",
        })
    }
}

impl std::error::Error for HookSetupError {}

pub type HookEffectFuture = Pin<Box<dyn Future<Output = Result<HookEffectResult>> + Send>>;
pub type CommandAdapter = Arc<dyn Fn(HookCommandDispatch) -> HookEffectFuture + Send + Sync>;
pub type FormatterAdapter = Arc<dyn Fn(HookFormatterDispatch) -> HookEffectFuture + Send + Sync>;
pub type NotificationAdapter =
    Arc<dyn Fn(HookNotificationDispatch) -> HookEffectFuture + Send + Sync>;
/// Supplied only by daemon composition AFTER wiring every advertised event seam.
/// Default explicitly supports no enforcement path, not fabricated native coverage.
#[derive(Clone, Default)]
pub struct HookInstallation {
    pub events: Vec<HookEventKind>,
    pub command: Option<CommandAdapter>,
    pub formatter: Option<FormatterAdapter>,
    pub notification: Option<NotificationAdapter>,
    /// True only for the installed exact HookEnvironment consumer adapter.
    pub command_secrets: bool,
    #[cfg(target_os = "linux")]
    pub native_command: Option<super::NativeCommandAdapter>,
}
/// Output is classified by the EXISTING effect owner. No raw process output or
/// upstream body is accepted into public logs: malicious scripts can print secrets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HookEffectResult {
    Passed,
    /// A formatter confirmed changed bytes, not merely a successful no-op.
    Formatted,
    Denied,
    TimedOut,
    Cancelled,
    Unknown,
    VersionConflict,
}
/// A run's folder and its own engine: a bot run's copy, or the run's project for a hook
/// not made for one project. Command and formatter hooks then go through that engine,
/// as the run's shell commands do, never on the host or another project.
#[cfg(unix)]
#[derive(Clone)]
pub struct HookSandbox {
    pub directory: Arc<crate::projects::Directory>,
    /// None when the bot's engine cannot be built; its command hooks then fail.
    pub engine: Option<Arc<dyn crate::execution::engine::Engine>>,
}
pub struct HookCommandDispatch {
    pub invocation_id: String,
    pub hook_id: String,
    pub principal: Principal,
    pub command: HookCommand,
    /// The project the command runs in: the hook's own, or else the run's.
    pub project: String,
    pub stdin_metadata: Vec<u8>,
    pub timeout_seconds: u16,
    pub authority: LiveAuthority,
    /// Isolated worker checkout (a path inside the project), or none for the project root.
    pub checkout: Option<String>,
    /// The run's engine and folder; the command then runs there instead of on this computer.
    #[cfg(unix)]
    pub sandbox: Option<HookSandbox>,
}
pub struct HookFormatterDispatch {
    pub invocation_id: String,
    pub hook_id: String,
    pub principal: Principal,
    pub command: HookCommand,
    pub stdin_metadata: Vec<u8>,
    /// Exact immutable input, never a mutable file path for in-place formatting.
    pub input: FileSnapshot,
    pub timeout_seconds: u16,
    pub authority: LiveAuthority,
    /// Isolated worker checkout (a path inside the project), or none for the project root.
    pub checkout: Option<String>,
    /// A bot copy's sandbox; the formatter then runs and publishes there.
    #[cfg(unix)]
    pub sandbox: Option<HookSandbox>,
}
/// Captured from the connector owner at admission, never looked up by current Bot.
pub use crate::integrations::communication::BindingCapture as HookConnectorBinding;
pub struct HookNotificationDispatch {
    pub invocation_id: String,
    pub principal: Principal,
    pub binding: HookConnectorBinding,
    pub run_id: Option<String>,
    pub event: HookEventKind,
    pub outcome: Option<HookOriginalOutcome>,
    pub deadline: tokio::time::Instant,
    pub authority: LiveAuthority,
}
// Backend adapters do not implement Debug: immutable input and commands can be private.
#[derive(Clone)]
pub(crate) struct HookEvent {
    pub id: String,
    pub kind: HookEventKind,
    pub tool_kind: Option<String>,
    /// In-memory filter input only; never added to hook metadata or activity.
    pub command: Option<String>,
    pub file: Option<FileSnapshot>,
    /// Exact target exists even for a new file; absence is not an empty snapshot.
    pub file_target: Option<kanto_contracts::projects::editor::FileTarget>,
    pub intent_fingerprint: Option<String>,
    pub file_targets_observable: bool,
    /// The before-edit read confirmed the target did not exist.
    pub file_absent: bool,
    pub original_outcome: Option<HookOriginalOutcome>,
    /// What a Needs you event is about; `None` for every other event.
    pub needs_you: Option<NeedsYouPayload>,
}
/// This is a reservation into the existing accepted work-tree limits, not a
/// second budget store. Timeout must fit the remaining accepted wall/CPU budget.
pub(crate) type HookBudgetReservation =
    Arc<dyn Fn(u16) -> crate::projects::effect::AuthorityFuture + Send + Sync>;
#[derive(Clone)]
pub(crate) struct HookContext {
    pub(super) resources: RuntimeResources,
    pub(super) principal: Principal,
    pub(super) capture: Arc<q::CaptureRecord>,
    /// Accepted physical file scope, which can be the container home without a project grant.
    pub(super) file_directory_id: Option<String>,
    pub(super) live: LiveAuthority,
    pub(super) reserve: HookBudgetReservation,
    pub(super) tool_policy_revision: i64,
    pub(super) connectors: Vec<HookConnectorBinding>,
    pub(super) expected_event: Option<HookEventKind>,
    pub(super) background_job: bool,
    /// The isolated worker's checkout inside the run's project, when it has one.
    /// File checks and commands act on it instead of the project root.
    pub(super) checkout: Option<String>,
    /// The run's recorded bot copy, never the live source, with the run's engine.
    #[cfg(unix)]
    pub(super) project_copy: Option<HookSandbox>,
    /// The run's project with the run's engine; hooks not made for one project run there.
    #[cfg(unix)]
    pub(super) run_sandbox: Option<HookSandbox>,
}

impl HookContext {
    /// The project a command hook runs in: a project hook's own, any other the run's.
    pub(super) fn command_project<'a>(&'a self, draft: &'a HookDraft) -> Option<&'a str> {
        match &draft.scope {
            HookScope::Project { directory_id } => Some(directory_id),
            HookScope::Machine | HookScope::Bot { .. } => self.capture.directory_id.as_deref(),
        }
    }

    /// Where a command hook runs through an engine: a bot run's copy; for a hook not made
    /// for one project, the run's project (or its worker checkout) with the run's engine.
    /// None runs a project hook in its project on this computer.
    #[cfg(unix)]
    pub(super) fn command_sandbox(&self, draft: &HookDraft) -> Result<Option<HookSandbox>> {
        if let Some(copy) = &self.project_copy {
            return Ok(Some(copy.clone()));
        }
        if matches!(draft.scope, HookScope::Project { .. }) {
            return Ok(None);
        }
        let run = self.run_sandbox.as_ref().ok_or(HookSetupError::NoProject)?;
        let directory = match &self.checkout {
            Some(path) => Arc::new(run.directory.subdirectory(path, false)?),
            None => run.directory.clone(),
        };
        Ok(Some(HookSandbox {
            directory,
            engine: run.engine.clone(),
        }))
    }

    #[cfg(unix)]
    pub(super) async fn file_directory(
        &self,
        project: &str,
    ) -> Result<Arc<crate::projects::Directory>> {
        if let Some(copy) = &self.project_copy {
            ensure!(
                self.capture.directory_id.as_deref() == Some(project),
                "Hook target is outside the admitted project copy."
            );
            return Ok(copy.directory.clone());
        }
        let projects = crate::projects::Projects::new(self.resources.store.database.clone());
        let checkout = self.checkout_for(project);
        Ok(Arc::new(
            effect_directory(
                &projects,
                self.principal.user_id(),
                project,
                checkout.as_deref(),
            )
            .await?,
        ))
    }

    /// An isolated worker's checkout applies only to effects on the run's own project.
    pub(super) fn checkout_for(&self, project: &str) -> Option<String> {
        self.checkout
            .clone()
            .filter(|_| self.capture.directory_id.as_deref() == Some(project))
    }
}

/// The folder a command runs in or a file check reads: the project root, or an
/// isolated worker's checkout inside it.
#[cfg(unix)]
pub(crate) async fn effect_directory(
    projects: &crate::projects::Projects,
    principal: &str,
    project: &str,
    checkout: Option<&str>,
) -> anyhow::Result<crate::projects::Directory> {
    let root = projects.open_frozen(principal, project).await?;
    match checkout {
        Some(path) => root.subdirectory(path, false),
        None => Ok(root),
    }
}

mod authority;
mod capture;
mod effects;
mod invocation;
mod needs_you;
mod notifications;
mod testing;

pub(crate) use capture::{for_run, freeze_delegated, freeze_prepared};
pub(crate) use invocation::dispatch;
pub(super) use invocation::dispatch_with_globs;
pub use invocation::recover;
pub use needs_you::needs_you;
pub use notifications::{require_notification_effect, require_notification_effect_in};
pub use testing::{test, TestRefused};

pub(super) use authority::current;
use authority::effect_authority;
use effects::{execute, metadata};
#[cfg(test)]
use invocation::settlement;

#[cfg(test)]
mod needs_you_tests;
#[cfg(test)]
mod notification_tests;
#[cfg(test)]
pub(crate) mod tests;
