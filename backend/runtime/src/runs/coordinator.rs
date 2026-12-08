//! Run dispatch, runtime resolution, hook coordination and transcript settlement.
//! Prompt, output, native-loop, ownership and startup behavior live in child modules.

use crate::credentials::store::CredentialStore;
use crate::runs::context::AdmittedRunRequest;
use crate::storage::db::Database;
use kanto_contracts::providers::wire::ChatMessage;
use kanto_contracts::runs::RunLifecycleState;
use std::sync::Arc;
use std::{future::Future, pin::Pin};

#[cfg(test)]
use crate::runs::cancellation::RunCancelled;
#[cfg(test)]
use kanto_contracts::providers::wire::ChatRole;
#[cfg(test)]
use kanto_contracts::runs::{AgentEvent, AgentRunMode};
#[cfg(test)]
use std::path::{Path, PathBuf};

mod closing;
mod goal;
mod learning;
pub(crate) mod native;
mod output;
mod ownership;
mod prompt;
mod provider_context;
mod session;
mod startup;
pub(crate) mod tuning;

use native::run_native;
pub(crate) use output::MAX_TOOL_CONTEXT_CHARS;
pub use output::{
    batch_fingerprint, bounded, bounded_error, bounded_summary, loop_recovery_prompt,
    promote_orphaned_thinking, repeated_tool_cycle, utf8_prefix,
};
#[cfg(test)]
use ownership::run_has_external_owner;
pub(crate) use ownership::{try_acquire_run_owner, RunOwnedElsewhere, RunOwner, RunRegistration};
pub(crate) use prompt::SECRET_RULE;
pub use prompt::{
    cache_identity, hydrate_attachment_parts, mode_instructions, restrict_to_selected_model,
    secret_prompt_line,
};
pub(super) use startup::run_in_project_scope;
pub(crate) use startup::terminal_for_run_error;
pub use startup::{ensure_run_started, start_accepted_connector};

/// Append one transcript row that is not a tool result. Tool results are written
/// with their event by `events::record_tool_result`, never on their own.
pub async fn persist_message(
    database: &Database,
    chat_id: i64,
    role: &str,
    content: &str,
    provider_message: Option<&ChatMessage>,
) -> anyhow::Result<()> {
    crate::storage::db::queries::conversations::save_message(
        database,
        &crate::conversations::StoredMessage {
            steered: false,
            bot_id: None,
            attachments: Vec::new(),
            id: 0,
            chat_id,
            role: role.into(),
            content: content.into(),
            tool_name: None,
            tool_title: None,
            tool_target: None,
            tool_success: None,
            provider_payload_json: provider_message.map(serde_json::to_string).transpose()?,
            tool_presentation_json: None,
        },
    )
    .await?;
    Ok(())
}

/// Restore received output and release abandoned capacity under the run's physical owner.
pub(super) async fn recover_received(database: &Database, run: &str) -> anyhow::Result<()> {
    crate::runs::events::materialize_received_text(database, run, true).await?;
    crate::storage::db::queries::providers::pools::end_run_abandoned(
        database,
        run,
        crate::storage::unix_timestamp()? as i64,
    )
    .await
}

/// Settle a run that is ending without finishing its work. Descendants and
/// open tool calls are closed out first; any failure propagates and leaves the
/// run nonterminal so the next recovery retries the whole sequence.
pub(crate) async fn close_out(
    database: &Database,
    data_dir: &std::path::Path,
    run_id: &str,
    chat_id: i64,
    status: crate::runs::lifecycle::TerminalStatus,
    message: &str,
) -> anyhow::Result<bool> {
    crate::runs::cancellation::interrupt_descendants(database, data_dir, run_id, chat_id, message)
        .await?;
    crate::runs::events::persist_unfinished_tools(database, chat_id, run_id, status, message)
        .await?;
    crate::runs::lifecycle::settle(database, run_id, status, Some(message)).await
}

/// The handles one run loop needs: the durable database, the process data dir,
/// the configuration credential store and the provider-credential custody, plus
/// the runtime-owned mutable resources (blob store, provider sessions and
/// admission guard).
pub struct RunContext<'a> {
    pub database: &'a Database,
    pub data_dir: std::path::PathBuf,
    /// Configuration/effective settings store captured by the composition root.
    /// Owned so detached background tasks never reach back into a process global.
    pub credential_store: CredentialStore,
    /// Provider-credential custody captured by the composition root: the same
    /// handle and file lock the request scope uses, never a per-operation reopen.
    pub credentials: crate::credentials::CredentialCustody,
    /// Per-instance operational resources captured by the composition root.
    pub handles: crate::resources::RuntimeHandles,
    /// The physical run-owner authority this context executes under, when the
    /// caller already holds it. Provider cleanup clones this handle into its own
    /// owned task so an aborted attempt's file lock cannot be released while
    /// already-received evidence is still being made durable.
    run_owner: Option<Arc<RunOwner>>,
    /// Runtime policy resolver, not caller-supplied limits or a recovery default.
    chat_budget_policy: Option<crate::runs::admission::ChatBudgetPolicy>,
    /// Request-scoped live session/device proof. Never persisted or used as
    /// continuation authority; accepted execution keeps its existing owner.
    pub(crate) admission_caller: Option<crate::identity::caller::AuthenticatedCaller>,
    /// The live caller a provider session's MCP route registers under. A run keeps
    /// it only for that, and hands it to the workers its tools start; it admits nothing.
    pub(crate) engine_caller: Option<crate::identity::caller::AuthenticatedCaller>,
    /// True when `ensure_run_started` starts this run without a live caller, such as
    /// the dispatcher or the scheduler. Connector work never counts as dispatched.
    pub(crate) dispatched: bool,
    /// The delegating run's live skill descriptors, tied to its saved capture.
    pub(crate) delegating_skills: Option<(String, crate::instructions::ProjectContext)>,
    /// Accepted connector custody survives the existing claim/spawn boundary.
    /// Its protected Directory must never be replaced by an ordinary reopen.
    accepted_connector:
        Option<Arc<crate::runs::admission::delegated_connectors::AcceptedConnectorRun>>,
    /// Explicit daemon-supplied event/effect installation, never a lazy singleton.
    hook_runtime: Option<(
        crate::resources::RuntimeResources,
        crate::hooks::HookInstallation,
    )>,
    /// Per-context accepted attempt scopes, not a scheduler. Keep the original
    /// physical directory/run claim through terminal observations; never reopen
    /// a replacement directory as a finalization hook's authority.
    hook_attempts:
        Arc<std::sync::Mutex<std::collections::HashMap<String, crate::hooks::native::NativeHooks>>>,
    /// Address policy for web_fetch. Composition supplies `public_only`; a test
    /// may supply another to reach a loopback fixture through the real loop.
    pub(crate) web_fetch_addresses: fn(std::net::IpAddr) -> bool,
}

/// One authorized provider runtime candidate: the account, its catalog revision
/// and the models the run may use.
#[derive(Clone)]
pub struct RuntimeCandidate {
    pub principal_id: String,
    pub catalog_revision: i64,
    pub models: Vec<crate::providers::Model>,
    pub provider_id: String,
    pub model_ids: Vec<String>,
    pub accounts: Vec<crate::providers::accounts::ProviderAccount>,
}

pub struct AgentTurn {
    pub response: kanto_contracts::providers::wire::ChatResponse,
    /// When redaction is needed, this copy is for display and replay only.
    pub(crate) public_tool_calls: Option<Vec<kanto_contracts::providers::wire::ToolCall>>,
    pub replay: Option<crate::providers::NativeReplay>,
    pub context_tokens: Option<u64>,
    pub thinking: String,
    pub finish_reason: Option<kanto_contracts::providers::wire::FinishReason>,
}

pub struct RunOutput {
    pub answer: String,
    pub completed_goal: Option<kanto_contracts::conversations::ChatGoal>,
}
impl From<String> for RunOutput {
    fn from(answer: String) -> Self {
        Self {
            answer,
            completed_goal: None,
        }
    }
}

pub fn run<'run, 'db: 'run>(
    context: &'run RunContext<'db>,
    request: AdmittedRunRequest,
    run_id: &'run str,
    depth: i64,
) -> Pin<Box<dyn Future<Output = anyhow::Result<RunOutput>> + Send + 'run>> {
    Box::pin(async move {
        if request.connector_delegation.is_some() {
            context
                .accepted_connector
                .as_ref()
                .ok_or_else(|| {
                    anyhow::anyhow!(
                        "Connector execution requires its original accepted protected custody."
                    )
                })?
                .require_context(context, &request, run_id)?;
        }
        let hooks = Box::pin(hooks_for_run(context, &request, run_id)).await?;
        if let Some(hooks) = &hooks {
            context.remember_hook_attempt(&request, run_id, hooks.clone())?;
        }
        #[cfg(unix)]
        let request_for_agent = request.clone();
        let work =
            crate::hooks::native::scope(hooks.clone(), async move {
                if let Some(hooks) = &hooks {
                    if hooks.observes_event(kanto_contracts::hooks::HookEventKind::BeforeRun) {
                        Box::pin(hooks.gate(hooks.lifecycle_event(
                            kanto_contracts::hooks::HookEventKind::BeforeRun,
                            None,
                        )))
                        .await?;
                    }
                }
                // Heap-store the SAME native future at its existing boundary. Hook/tool
                // integration must not inline its large debug frame into caller stacks.
                let result = if request.workflow.is_some() {
                    let context = context
                        .with_owner_ref(context.run_owner())
                        .with_delegating_skills(run_id, &request);
                    RunOutput::from(
                        Box::pin(crate::workflows::run(&context, &request, run_id, depth)).await?,
                    )
                } else {
                    if let Err(error) = Box::pin(crate::providers::pools::refresh_resumed_usage(
                        context, &request, run_id,
                    ))
                    .await
                    {
                        tracing::debug!(%error, "Reset allowance refresh could not be confirmed");
                    }
                    Box::pin(run_native(context, request, run_id, depth)).await?
                };
                // Real pending/running check receipts are durable before an action. No
                // Completed status or owed success report exists until every gate passed.
                if let Some(hooks) = &hooks {
                    if hooks.observes_event(kanto_contracts::hooks::HookEventKind::BeforeSuccess) {
                        crate::runs::lifecycle::update_phase(
                            context.database,
                            run_id,
                            crate::runs::lifecycle::RunPhase::Checks,
                            0,
                        )
                        .await?;
                        Box::pin(hooks.gate(hooks.lifecycle_event(
                            kanto_contracts::hooks::HookEventKind::BeforeSuccess,
                            None,
                        )))
                        .await?;
                    }
                }
                Ok(result)
            });
        #[cfg(unix)]
        return crate::execution::engine::ssh_agent::scope(
            context,
            &request_for_agent,
            run_id,
            work,
        )
        .await;
        #[cfg(not(unix))]
        work.await
    })
}

pub(crate) async fn hooks_for_run(
    context: &RunContext<'_>,
    request: &AdmittedRunRequest,
    run_id: &str,
) -> anyhow::Result<Option<crate::hooks::native::NativeHooks>> {
    context.admission_hook_installation()?;
    match &context.hook_runtime {
        Some((resources, installation)) => {
            anyhow::ensure!(
                Arc::ptr_eq(&resources.handles.lifecycle, &context.handles.lifecycle),
                "Hook installation belongs to another runtime."
            );
            #[cfg(unix)]
            let hooks = if request.connector_delegation.is_some() {
                let accepted = context.accepted_connector.as_ref().ok_or_else(|| {
                    anyhow::anyhow!(
                        "Connector hooks require the accepted protected project custody."
                    )
                })?;
                accepted.require_context(context, request, run_id)?;
                crate::hooks::native::load_with_project(
                    resources,
                    request,
                    run_id,
                    installation,
                    accepted.guarded_project(),
                )
                .await?
            } else {
                crate::hooks::native::load(resources, request, run_id, installation).await?
            };
            #[cfg(not(unix))]
            let hooks =
                crate::hooks::native::load(resources, request, run_id, installation).await?;
            Ok(Some(hooks.retain_owner(context.run_owner())))
        }
        None => {
            crate::hooks::native::absent(context.database, request, run_id).await?;
            Ok(None)
        }
    }
}

/// Called only after the authoritative lifecycle settlement; cancellation and
/// interruption have no Failed notification. Warning failures never rewrite it.
pub(crate) async fn notify_committed(
    context: &RunContext<'_>,
    request: &AdmittedRunRequest,
    run_id: &str,
) -> anyhow::Result<()> {
    use kanto_contracts::hooks::{HookEventKind, HookOriginalOutcome};
    let kind = match crate::runs::lifecycle::status(context.database, run_id).await? {
        Some(RunLifecycleState::Completed) => HookEventKind::Finished,
        Some(RunLifecycleState::Failed) => HookEventKind::Failed,
        Some(RunLifecycleState::Cancelled | RunLifecycleState::Interrupted) => {
            context
                .hook_attempts
                .lock()
                .map_err(|_| anyhow::anyhow!("Hook attempt custody unavailable."))?
                .remove(run_id);
            return Ok(());
        }
        _ => return Ok(()),
    };
    let hooks = context
        .hook_attempts
        .lock()
        .map_err(|_| anyhow::anyhow!("Hook attempt custody unavailable."))?
        .remove(run_id);
    if let Some(hooks) = hooks {
        anyhow::ensure!(
            hooks.belongs_to(&context.handles, request, run_id),
            "Committed hook observation differs from captured attempt provenance."
        );
        let outcome = if kind == HookEventKind::Finished {
            HookOriginalOutcome::Succeeded
        } else {
            HookOriginalOutcome::Failed
        };
        hooks
            .observe(hooks.lifecycle_event(kind, Some(outcome)))
            .await?;
    } else if context.hook_runtime.is_some() {
        anyhow::bail!("Original native hook attempt scope is unavailable. No terminal effect may recapture today's project authority.");
    }
    Ok(())
}

pub(super) fn sign_in_required(
    account: &crate::providers::accounts::ProviderAccount,
) -> Option<kanto_contracts::runs::submissions::ProviderSignInRequired> {
    let adapter = crate::providers::adapters::find_adapter(&account.provider_id, &account.method)?;
    (account.enabled && !account.credential_present && adapter.requires_credential()).then(|| {
        kanto_contracts::runs::submissions::ProviderSignInRequired {
            provider_id: account.provider_id.clone(),
            account_id: account.id.clone(),
            provider_label: adapter.spec().label.to_owned(),
            saved: None,
        }
    })
}

pub async fn resolve_runtimes(
    context: &RunContext<'_>,
    principal: &str,
    preferred_provider: Option<&str>,
    preferred_model: Option<&str>,
    preferred_account: Option<&str>,
) -> anyhow::Result<Vec<RuntimeCandidate>> {
    let provider_ids =
        if let Some(preferred) = preferred_provider.filter(|value| !value.trim().is_empty()) {
            vec![preferred.to_owned()]
        } else {
            kanto_contracts::providers::inventory::all_providers()
                .into_iter()
                .map(|provider| provider.id.to_owned())
                .collect::<Vec<_>>()
        };
    let mut candidates = Vec::new();
    let mut eligible_accounts = 0usize;
    for provider_id in provider_ids {
        // Registered test adapters have no inventory entry, so ask the adapters.
        if crate::providers::adapters::find_adapter(&provider_id, "").is_none() {
            continue;
        }
        let accounts = crate::providers::accounts::observation::owned_accounts(
            context.database,
            principal,
            &provider_id,
        )
        .await?;
        let mut selected = accounts.iter().filter(|account| {
            account.enabled && preferred_account.is_none_or(|id| account.id == id)
        });
        // Never send a reconnect action for another owner's account or guess
        // which account to reconnect when the selection is ambiguous.
        let refusal = preferred_provider.and_then(|_| {
            selected
                .next()
                .filter(|_| selected.next().is_none())
                .and_then(sign_in_required)
        });
        if let Some(refusal) = refusal {
            return Err(refusal.into());
        }
        let accounts: Vec<_> = accounts
            .into_iter()
            .filter(|account| {
                account.enabled
                    && preferred_account.is_none_or(|id| account.id == id)
                    && crate::providers::adapters::find_adapter(&provider_id, &account.method)
                        .is_some_and(|adapter| {
                            account.credential_present || !adapter.requires_credential()
                        })
            })
            .collect();
        eligible_accounts += accounts.len();
        if accounts.is_empty() {
            continue;
        }
        for account in accounts {
            let (_, observation) =
                match crate::providers::accounts::observation::account_observation(
                    context.database,
                    principal,
                    &provider_id,
                    &account.id,
                )
                .await
                {
                    Ok(snapshot) => snapshot,
                    Err(error) if preferred_account.is_some() => return Err(error),
                    Err(_) => continue,
                };
            // Only models that declare conversation can become chat candidates.
            let mut model_ids = observation
                .models
                .iter()
                .filter(|m| m.supports(crate::providers::ProviderOperation::Conversation))
                .map(|m| m.id.clone())
                .collect::<Vec<_>>();
            if let Err(error) = restrict_to_selected_model(
                &provider_id,
                &mut model_ids,
                preferred_provider,
                preferred_model,
            ) {
                if preferred_account.is_some() {
                    return Err(error);
                } else {
                    continue;
                }
            }
            if !model_ids.is_empty() {
                candidates.push(RuntimeCandidate {
                    principal_id: principal.into(),
                    catalog_revision: observation.model_revision,
                    models: observation.models,
                    provider_id: provider_id.clone(),
                    model_ids,
                    accounts: vec![account],
                });
            }
        }
    }
    if candidates.is_empty() {
        if eligible_accounts == 0 && preferred_provider.is_none() && preferred_account.is_none() {
            anyhow::bail!("No AI provider is connected. Connect one in Settings → Providers & accounts or with `kanto provider ...`.");
        }
        anyhow::bail!(
            "No owned enabled account with an authenticated catalog is available. Claim legacy accounts and refresh explicitly."
        );
    }
    if preferred_account.is_none() && eligible_accounts != 1 {
        anyhow::bail!("Select an explicit account; multiple accounts are available.");
    }
    Ok(candidates)
}

#[cfg(test)]
mod cleanup_failure_tests;
#[cfg(test)]
mod harness_loop_tests;
#[cfg(test)]
mod http_fixture;
#[cfg(test)]
mod parent_loss_tests;
#[cfg(test)]
mod recovery_hooks;
#[cfg(test)]
mod recovery_tests;
#[cfg(test)]
mod settings_tests;
#[cfg(test)]
mod tests;
