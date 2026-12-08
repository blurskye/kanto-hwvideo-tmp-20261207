//! The native model/tool loop and its run-context construction and captured dependencies.

use super::output::{
    batch_fingerprint, bounded, loop_recovery_prompt, promote_orphaned_thinking,
    repeated_tool_cycle,
};
use super::ownership::RunOwner;
use super::{persist_message, resolve_runtimes, RunContext};
use crate::credentials::store::CredentialStore;
use crate::hooks::native::NativeHooks;
use crate::runs::cancellation::RunCancelled;
use crate::runs::context::AdmittedRunRequest;
use crate::runs::execution::send_turn;
use crate::storage::db::Database;
use crate::tools::invocation;
use futures_util::StreamExt;
use kanto_contracts::providers::wire::{ChatMessage, ChatRole, ToolCall, ToolDefinition};
use kanto_contracts::runs::{AgentEvent, ToolOutcome};
use kanto_contracts::tools::{ProjectToolResult, ToolPresentation};
use std::collections::HashSet;
use std::sync::atomic::AtomicUsize;
use std::sync::Arc;
use std::time::Instant;

/// Most independent tool calls one model turn runs at once.

impl<'a> RunContext<'a> {
    pub fn new(
        database: &'a Database,
        data_dir: &std::path::Path,
        credential_store: &CredentialStore,
        credentials: &crate::credentials::CredentialCustody,
        handles: crate::resources::RuntimeHandles,
    ) -> Self {
        Self {
            database,
            data_dir: data_dir.to_path_buf(),
            credential_store: credential_store.clone(),
            credentials: credentials.clone(),
            handles,
            run_owner: None,
            chat_budget_policy: None,
            admission_caller: None,
            engine_caller: None,
            dispatched: false,
            delegating_skills: None,
            accepted_connector: None,
            hook_runtime: None,
            hook_attempts: Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
            web_fetch_addresses: crate::tools::web_fetch::public_only,
        }
    }

    pub fn with_hooks(
        mut self,
        resources: crate::resources::RuntimeResources,
        installation: crate::hooks::HookInstallation,
    ) -> Self {
        self.hook_runtime = Some((resources, installation));
        self
    }

    /// Installed by the actual chat product-policy owner. Missing policy is an
    /// explained admission refusal, never an implicit unlimited/default budget.
    pub fn with_chat_budget_policy(
        mut self,
        policy: crate::runs::admission::ChatBudgetPolicy,
    ) -> Self {
        self.chat_budget_policy = Some(policy);
        self
    }

    pub fn with_authenticated_admission(
        mut self,
        caller: crate::identity::caller::AuthenticatedCaller,
    ) -> Self {
        self.admission_caller = Some(caller);
        self
    }

    pub(crate) fn with_accepted_connector(
        mut self,
        accepted: Arc<crate::runs::admission::delegated_connectors::AcceptedConnectorRun>,
    ) -> Self {
        self.accepted_connector = Some(accepted);
        self
    }

    pub(crate) fn chat_budget_policy(
        &self,
    ) -> anyhow::Result<&crate::runs::admission::ChatBudgetPolicy> {
        self.chat_budget_policy.as_ref().ok_or_else(|| anyhow::anyhow!(
            "Ordinary chat budget policy is not installed. Configure the runtime's model/tool/elapsed limits before accepting work; no implicit unlimited budget was granted."
        ))
    }

    /// Retains this exact installed dependency set for the single occurrence
    /// timer's common acceptance callback. No provider loop or lazy root lookup.
    pub fn schedule_admission(
        &self,
    ) -> anyhow::Result<crate::schedules::admission::ScheduleAdmission> {
        self.admission_hook_installation()?;
        let database = self.database.clone();
        let data_dir = self.data_dir.clone();
        let credential_store = self.credential_store.clone();
        let credentials = self.credentials.clone();
        let handles = self.handles.clone();
        let hooks = self.hook_dependencies();
        Ok(Arc::new(move |principal, submission| {
            let database = database.clone();
            let data_dir = data_dir.clone();
            let credential_store = credential_store.clone();
            let credentials = credentials.clone();
            let handles = handles.clone();
            let hooks = hooks.clone();
            Box::pin(async move {
                let _admission = handles.lifecycle.try_admit().ok_or_else(|| {
                    anyhow::anyhow!("Runtime stopped before scheduled preparation.")
                })?;
                let context = RunContext::new(
                    &database,
                    &data_dir,
                    &credential_store,
                    &credentials,
                    handles,
                )
                .with_hook_dependencies(hooks);
                let prepared = match submission.scheduled_workflow() {
                    Some(pin) => {
                        crate::workflows::prepare_scheduled(
                            &context,
                            &principal,
                            submission.intent(),
                            pin,
                        )
                        .await?
                    }
                    None => {
                        crate::runs::admission::prepare_agent_chat(
                            &database,
                            &data_dir,
                            &credential_store,
                            &credentials,
                            &context.handles,
                            &principal,
                            submission.intent().request.clone(),
                            if submission.target_chat().is_some() {
                                crate::runs::admission::AdmissionScope::ScheduledChat
                            } else {
                                crate::runs::admission::AdmissionScope::Independent
                            },
                        )
                        .await?
                        .request
                    }
                };
                crate::tasks::admit_scheduled(&context, &principal, &submission, prepared).await
            })
        }))
    }

    /// Admission freezes only this installation, never another store's policy.
    pub(crate) fn admission_hook_installation(
        &self,
    ) -> anyhow::Result<Option<&crate::hooks::HookInstallation>> {
        match &self.hook_runtime {
            Some((resources, installation)) => {
                anyhow::ensure!(
                    Arc::ptr_eq(&resources.handles.lifecycle, &self.handles.lifecycle)
                        && crate::storage::db::queries::tasks::same_database(
                            &resources.store.database,
                            self.database
                        )
                        && resources.data_dir == self.data_dir,
                    "Hook installation belongs to another runtime/store."
                );
                Ok(Some(installation))
            }
            None => Ok(None),
        }
    }
    /// Capture before child task spawn. Installation is not parent run authority.
    pub(crate) fn hook_dependencies(
        &self,
    ) -> Option<(
        crate::resources::RuntimeResources,
        crate::hooks::HookInstallation,
    )> {
        self.hook_runtime.clone()
    }
    pub(crate) fn with_hook_dependencies(
        mut self,
        dependencies: Option<(
            crate::resources::RuntimeResources,
            crate::hooks::HookInstallation,
        )>,
    ) -> Self {
        self.hook_runtime = dependencies;
        self
    }
    pub(crate) async fn inherit_active_hooks(
        mut self,
        request: &AdmittedRunRequest,
        run: &str,
    ) -> anyhow::Result<Self> {
        if let Some(hooks) =
            crate::hooks::native::captured(self.database, &self.handles, request, run).await?
        {
            self.hook_runtime = Some(hooks.dependencies());
        }
        self.admission_hook_installation()?;
        // A run started by a tool call keeps the engine caller and the dispatch state of
        // the run that called. Outside a tool call neither is known, so both stay unset.
        if let Some(calling) = invocation::current_tool_run() {
            if self.engine_caller.is_none() {
                self.engine_caller = calling.caller;
            }
            self.dispatched = calling.dispatched;
        }
        Ok(self)
    }

    pub(crate) fn with_delegating_skills(
        mut self,
        run: &str,
        request: &AdmittedRunRequest,
    ) -> Self {
        self.delegating_skills = Some((run.to_owned(), request.project_context.clone()));
        self
    }

    /// Capture before preparation/credential waits or detached provider work.
    /// Actual provider owners consume this at EVERY physical request; model
    /// reservations remain with the existing effect owner, never this callback.
    pub(crate) fn provider_effect_authority(
        &self,
        request: &AdmittedRunRequest,
        run: &str,
    ) -> crate::projects::effect::LiveAuthority {
        let database = self.database.clone();
        let lifecycle = self.handles.lifecycle.clone();
        let request = request.clone();
        let run = run.to_owned();
        Arc::new(move || {
            let database = database.clone();
            let lifecycle = lifecycle.clone();
            let request = request.clone();
            let run = run.clone();
            Box::pin(async move {
                crate::runs::cancellation::ensure_not_cancelled(&database, &run, &lifecycle)
                    .await?;
                crate::policy::access::require_bound(&database, &request, &run, request.chat_id)
                    .await?;
                crate::extensions::bindings::require_captured_instructions(
                    &database, &request, &run,
                )
                .await?;
                // Recheck after instruction/authority reads: neither a revoked
                // run nor a fresh same-ID resource revives the captured effect.
                crate::policy::access::require_bound(&database, &request, &run, request.chat_id)
                    .await?;
                crate::runs::cancellation::ensure_not_cancelled(&database, &run, &lifecycle).await
            })
        })
    }

    pub(crate) fn remember_hook_attempt(
        &self,
        request: &AdmittedRunRequest,
        run: &str,
        hooks: crate::hooks::native::NativeHooks,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            hooks.belongs_to(&self.handles, request, run),
            "Hook attempt belongs to another runtime/principal/request."
        );
        let mut attempts = self
            .hook_attempts
            .lock()
            .map_err(|_| anyhow::anyhow!("Hook attempt custody unavailable."))?;
        anyhow::ensure!(
            !attempts.contains_key(run),
            "Native hook attempt is already retained; no replacement scope or automatic replay."
        );
        attempts.insert(run.to_owned(), hooks);
        Ok(())
    }

    /// Attach the run-owner authority the caller already acquired. The same
    /// `Arc` may be cloned into provider cleanup; the physical file lock stays
    /// held until the last clone drops.
    pub(crate) fn with_run_owner(mut self, owner: Option<Arc<RunOwner>>) -> Self {
        self.run_owner = owner;
        self
    }

    /// A borrowed view of this context that shares provider cleanup's physical
    /// owner. Used where the caller received the context by reference.
    pub(crate) fn with_owner_ref(&self, owner: Option<Arc<RunOwner>>) -> RunContext<'_> {
        RunContext {
            database: self.database,
            data_dir: self.data_dir.clone(),
            credential_store: self.credential_store.clone(),
            credentials: self.credentials.clone(),
            handles: self.handles.clone(),
            run_owner: owner,
            chat_budget_policy: self.chat_budget_policy.clone(),
            admission_caller: self.admission_caller.clone(),
            engine_caller: self.engine_caller.clone(),
            dispatched: self.dispatched,
            delegating_skills: self.delegating_skills.clone(),
            accepted_connector: self.accepted_connector.clone(),
            hook_runtime: self.hook_runtime.clone(),
            hook_attempts: self.hook_attempts.clone(),
            web_fetch_addresses: self.web_fetch_addresses,
        }
    }

    /// The physical owner handle this context may share with provider cleanup.
    pub(crate) fn run_owner(&self) -> Option<Arc<RunOwner>> {
        self.run_owner.clone()
    }
}

pub(super) async fn run_native<'run, 'db: 'run>(
    context: &'run RunContext<'db>,
    request: AdmittedRunRequest,
    run_id: &'run str,
    depth: i64,
) -> anyhow::Result<super::RunOutput> {
    // A stored snapshot without frozen pins/instructions/catalog/configuration
    // is not admitted authority. Fail closed here as well as at recovery so a
    // direct loop entry can never resolve today's defaults for a stored run.
    anyhow::ensure!(
        crate::runs::service::incomplete_snapshot_reason(&request).is_none(),
        "This run's saved settings are incomplete. Send a new message."
    );
    let forward = crate::runs::service::load_execution(context.database, run_id)
        .await?
        .and_then(|(_, _, parent, _, _)| parent)
        .zip(request.agent_id.clone());
    anyhow::ensure!(
        request
            .attachment_ids
            .iter()
            .all(|id| request.attachments.iter().any(|a| &a.file.id == id)),
        "Run has no authorized attachment manifest; submit a new explicit run."
    );
    let chat_id = request.chat_id;
    let access_scope = crate::policy::access::captured(&request)?;
    let mut context_parts = vec![if request.project_directory_id.is_none() {
        if request.bot_id.is_some() {
            "This run has no project folder yet. For file or command work, use list_projects and choose one with set_chat_project. The choice binds this run and is saved for later messages. Ask the user only if no suitable project exists.".to_owned()
        } else {
            "This run has no project folder, so file and command tools are unavailable. Ask the user to open a project if you need one.".to_owned()
        }
    } else if crate::storage::db::queries::conversations::chat_tools::scratch_workspace(
        context.database,
        chat_id,
    )
    .await?
    .as_deref()
        == request.project_directory_id.as_deref()
    {
        "This chat has no project, so file and command tools work in a private scratch folder for this chat. Paths are relative to it.".to_owned()
    } else {
        "This run has a selected project. Filesystem paths are relative to that directory. Keep that project; do not switch directories during this run.".to_owned()
    }];
    if let Some(goal) = request.goal.as_ref().filter(|goal| goal.value.is_some()) {
        context_parts.push(format!(
            "Current user goal (revision {}):\n{}\nKeep a todo list for this goal with todo_write. If you stop while todos are still pending or in progress, you are sent back to work; mark an item blocked, with a reason, only when you need the user.",
            goal.revision,
            goal.value.as_deref().unwrap_or_default()
        ));
    }
    context_parts.push(crate::policy::access::context(access_scope, &request).to_owned());
    // Context owner keeps disabled memory disabled and refuses delegated recall
    // without sealed memory grants. No synthetic sender Principal or downloads.
    if let Some(memory) =
        crate::memory::service::for_run(context, &request, run_id, request.memory_settings.as_ref())
            .await?
    {
        context_parts.push(memory);
    }

    let runtimes = resolve_runtimes(
        context,
        request
            .execution_principal
            .as_deref()
            .ok_or_else(|| anyhow::anyhow!("Run has no authenticated provider authority."))?,
        request.preferred_provider_id.as_deref(),
        request.preferred_model_id.as_deref(),
        request.preferred_account_id.as_deref(),
    )
    .await?;
    anyhow::ensure!(
        runtimes
            .iter()
            .all(|r| Some(r.catalog_revision) == request.catalog_revision),
        "Account catalog changed after submission; choose the current model explicitly."
    );
    let selected = runtimes
        .first()
        .ok_or_else(|| anyhow::anyhow!("Provider runtime unavailable."))?;
    if request.fresh_retry.is_none() {
        crate::storage::db::queries::runs::provider_sessions::require_selection(
            context.database,
            chat_id,
            &selected.principal_id,
            &selected.provider_id,
            &selected
                .accounts
                .first()
                .ok_or_else(|| anyhow::anyhow!("The selected account isn't available."))?
                .id,
            selected
                .model_ids
                .first()
                .ok_or_else(|| anyhow::anyhow!("The selected model isn't available."))?,
        )
        .await?;
    }
    let adapter = crate::providers::adapters::find_adapter(
        &selected.provider_id,
        &selected
            .accounts
            .first()
            .map(|a| a.method.as_str())
            .unwrap_or_default(),
    )
    .ok_or_else(|| anyhow::anyhow!("Selected provider is unavailable."))?;
    let model = selected
        .models
        .iter()
        .find(|m| selected.model_ids.first() == Some(&m.id))
        .ok_or_else(|| anyhow::anyhow!("The selected model isn't available."))?;
    let runtime_context = context_parts.join("\n\n");
    if crate::providers::session::capability(adapter, model)?.is_some() {
        // The session lane isn't polled by a native turn, but it would still
        // determine the size of that turn's frame if kept inline.
        return Box::pin(super::session::run_session(
            context,
            &request,
            selected,
            runtime_context,
            run_id,
            depth,
        ))
        .await;
    }
    let uploads = super::prompt::attachment_message(&request);
    let (mut messages, mut restored_native) = crate::runs::context::transcript_with_uploads(
        context.database,
        &context.data_dir,
        &context.handles.blobs,
        &request,
        runtime_context,
        uploads.clone(),
    )
    .await?;
    if let Some(stored) = &uploads {
        persist_message(
            context.database,
            chat_id,
            "provider_context",
            "",
            Some(stored),
        )
        .await?;
    }
    let tool_set = base_tool_catalog(context, &request, depth).await?;
    let mode = crate::tools::codemode::available_mode(context.database, &request).await?;
    let (declared_tools, tools) = fixed_tools(&request, mode, tool_set);
    if messages
        .iter()
        .any(|m| m.native.as_ref().is_some_and(|n| n.checkpoint.is_some()))
        && !crate::runs::compaction::replay_supported(
            context,
            &request,
            runtimes
                .first()
                .ok_or_else(|| anyhow::anyhow!("Compaction runtime unavailable."))?,
            &messages,
            &tools,
        )?
    {
        (messages, restored_native) = crate::runs::context::harness_transcript(
            context.database,
            &context.data_dir,
            &context.handles.blobs,
            &request,
        )
        .await?;
    }
    let mut tool_batch_history = Vec::new();
    // Approvals are keyed by run and call ID, including across compaction.
    let mut accepted_call_ids = HashSet::new();
    let mut batches_since_loop_warning = 0usize;
    let runtime = runtimes
        .first()
        .ok_or_else(|| anyhow::anyhow!("Runtime unavailable."))?;
    let model_id = runtime
        .model_ids
        .first()
        .ok_or_else(|| anyhow::anyhow!("Model unavailable."))?;
    let model = runtime
        .models
        .iter()
        .find(|model| &model.id == model_id)
        .ok_or_else(|| anyhow::anyhow!("Model unavailable."))?;
    let context_window =
        crate::runs::compaction::prompt_budget(model, request.pool_output_budget());
    let instruction_tokens = crate::runs::compaction::instruction_tokens(&request);
    // Saved usage has no exact pending-prefix anchor (history/model/instructions
    // may have changed). Start with an estimate; anchor only this run's replies.
    let mut measured_context = None;
    let mut last_compaction = None;
    let mut tail = crate::runs::tail::Tail::load(context.database, &request).await?;
    let reminder_turns =
        crate::runs::prompt_reminders::completed(context.database, &request).await?;
    let script_calls = std::sync::atomic::AtomicUsize::new(0);

    let provider_authority = context.provider_effect_authority(&request, run_id);
    let mut turn_number = 0usize;
    let mut todos_written = false;
    loop {
        crate::runs::cancellation::ensure_not_cancelled(
            context.database,
            run_id,
            &context.handles.lifecycle,
        )
        .await?;
        if let Some(note) =
            super::goal::stop_at_turn_limit(context, &request, run_id, depth, turn_number).await?
        {
            return Ok(note.into());
        }
        messages.extend(crate::tasks::steering::apply(context.database, run_id, false).await?);
        messages.extend(pending_reports(context, &request, run_id).await?);
        turn_number = turn_number.saturating_add(1);
        let turn_index = turn_number - 1;
        // Reading the tail file is an effect: the run's admitted grants, including its
        // project directory, must still hold before the file is read or saved to the chat.
        crate::runs::service::require_current_authority(context.database, run_id).await?;
        tail.inject(
            context,
            run_id,
            &request,
            chat_id,
            turn_index,
            &mut messages,
        )
        .await?;
        provider_authority().await?;
        // Fresh tool output may exceed the estimate right after compaction.
        // Let that turn reach the provider; definite rejection still has bounded recovery.
        if restored_native
            || last_compaction != Some(turn_index.saturating_sub(1))
                && crate::runs::compaction::needed_at_threshold(
                    Some(crate::runs::compaction::pending_tokens(
                        &messages,
                        &tools,
                        measured_context.as_ref(),
                        instruction_tokens,
                    )),
                    Some(context_window),
                    request
                        .configuration
                        .as_ref()
                        .ok_or_else(|| anyhow::anyhow!("Captured configuration unavailable."))?
                        .preferences
                        .model_rules
                        .all
                        .compact_at(),
                )
                && crate::runs::compaction::can_fit_compacted(
                    &messages,
                    &tools,
                    context_window.saturating_sub(instruction_tokens),
                )
        {
            messages = Box::pin(crate::runs::compaction::compact(
                context, &request, runtime, &tools, &messages, run_id,
            ))
            .await?;
            restored_native = false;
            last_compaction = Some(turn_index);
        }
        // The reminder joins the history like any other message, so the next
        // request still starts with this one.
        if let Some(reminder) = crate::runs::prompt_reminders::prepare(
            context.database,
            &request,
            run_id,
            reminder_turns,
            turn_index,
        )
        .await?
        {
            messages.push(reminder);
        }
        let mut overflow_retried = false;
        let mut turn = loop {
            provider_authority().await?;
            let result = Box::pin(send_turn(
                context,
                &runtimes,
                &messages,
                &tools,
                request.thinking_variant,
                request.speed_variant,
                run_id,
                chat_id,
                turn_number,
                &accepted_call_ids,
                forward
                    .as_ref()
                    .map(|(parent, agent)| (parent.as_str(), agent.as_str())),
            ))
            .await;
            match result {
                Err(error)
                    if !overflow_retried
                        && error
                            .downcast_ref::<crate::providers::inference::ProviderHttpError>()
                            .is_some_and(|e| e.context_too_long) =>
                {
                    overflow_retried = true;
                    messages = Box::pin(crate::runs::compaction::compact(
                        context, &request, runtime, &tools, &messages, run_id,
                    ))
                    .await?;
                    last_compaction = Some(turn_index);
                }
                result => break result?,
            }
        };
        let promoted = promote_orphaned_thinking(&mut turn);
        let context_tokens = turn.context_tokens;
        let response = turn.response;
        require_new_tool_calls(&mut accepted_call_ids, &response.tool_calls)?;

        if promoted {
            // The promotion decision alone is not proof that the received
            // reasoning was stored. The assistant row and completion markers commit
            // together, so a crash leaves either no marker (recovery reads the
            // durable deltas) or the text and its marker.
            let assistant_message = ChatMessage {
                injected: false,
                role: ChatRole::Assistant,
                content: response.text.clone(),
                content_parts: Vec::new(),
                tool_calls: Vec::new(),
                tool_call_id: None,
                tool_name: None,
                tool_result_is_error: None,
                native: None,
            };
            messages.push(assistant_message.clone());
            crate::storage::db::queries::runs::reasoning::persist_promoted_answer(
                context.database,
                run_id,
                &response.text,
                &serde_json::to_string(&assistant_message)?,
            )
            .await?;
        } else {
            // The reasoning row and its segment receipt commit atomically; an
            // empty turn still records the boundary marker.
            crate::storage::db::queries::runs::reasoning::persist_thinking_segment(
                context.database,
                run_id,
                &turn.thinking,
            )
            .await?;
            if !response.text.trim().is_empty() || !response.tool_calls.is_empty() {
                let assistant_message = ChatMessage {
                    injected: false,
                    role: ChatRole::Assistant,
                    content: response.text.clone(),
                    content_parts: Vec::new(),
                    tool_calls: turn
                        .public_tool_calls
                        .clone()
                        .unwrap_or_else(|| response.tool_calls.clone()),
                    tool_call_id: None,
                    tool_name: None,
                    tool_result_is_error: None,
                    native: turn.replay,
                };
                messages.push(assistant_message.clone());
                crate::storage::db::queries::runs::reasoning::persist_answer_segment(
                    context.database,
                    run_id,
                    &response.text,
                    Some(&serde_json::to_string(&assistant_message)?),
                )
                .await?;
            } else {
                crate::storage::db::queries::runs::reasoning::persist_answer_segment(
                    context.database,
                    run_id,
                    "",
                    None,
                )
                .await?;
            }
        }
        measured_context = context_tokens
            .filter(|tokens| *tokens > 0)
            .map(|tokens| (tokens, messages.len(), tools.clone()));
        crate::runs::events::append_event(
            context.database,
            run_id,
            &AgentEvent::TurnCompleted { turn: turn_number },
        )
        .await?;
        if response.text.trim().is_empty() && response.tool_calls.is_empty() {
            if request.voice_call.is_some() {
                // A press can cancel audio before any answer arrives. The media
                // owner waits for release's steering commit before ending that
                // response; consume it here before rejecting the empty answer.
                // The next native turn still passes every stop/budget/effect gate.
                let steering =
                    crate::tasks::steering::apply(context.database, run_id, false).await?;
                if !steering.is_empty() {
                    messages.extend(steering);
                    continue;
                }
            }
            anyhow::bail!("Provider stopped before producing a final answer.");
        }
        if response.tool_calls.is_empty() {
            let reports = pending_reports(context, &request, run_id).await?;
            match super::closing::after_answer(
                context,
                &request,
                run_id,
                depth,
                &response.text,
                todos_written,
                reports,
            )
            .await?
            {
                super::closing::AfterAnswer::Finish(completed_goal) => {
                    super::learning::learn(context, &request, run_id, depth, &response.text).await;
                    return Ok(super::RunOutput {
                        answer: response.text,
                        completed_goal,
                    });
                }
                super::closing::AfterAnswer::Continue(updates) => {
                    messages.extend(updates);
                    continue;
                }
            }
        }

        tool_batch_history.push(batch_fingerprint(&response.tool_calls));
        if tool_batch_history.len() > 9 {
            tool_batch_history.remove(0);
        }
        batches_since_loop_warning = batches_since_loop_warning.saturating_add(1);
        let repeated_cycle = repeated_tool_cycle(&tool_batch_history);

        let public_calls = turn.public_tool_calls.as_deref().unwrap_or_default();
        let turn = ToolTurn {
            context,
            request: &request,
            run_id,
            depth,
            turn: turn_number,
            script_calls: &script_calls,
            declared_tools: &declared_tools,
        };
        let mut calls = response.tool_calls.into_iter().enumerate().peekable();
        while let Some(first) = calls.next() {
            let mut batch = vec![first];
            if crate::policy::access::parallel_safe(&batch[0].1) {
                while batch.len() < crate::policy::access::MAX_PARALLEL_TOOL_CALLS
                    && calls
                        .peek()
                        .is_some_and(|(_, call)| crate::policy::access::parallel_safe(call))
                {
                    batch.push(calls.next().expect("peeked tool call"));
                }
            }
            // Polled in this task to keep the task-local hook and effect scopes.
            // Each result is recorded once every earlier call in the batch is
            // recorded, so a finished call can wait for a slower earlier sibling.
            // Every call settles before an error or stop propagates.
            // The calls keep running while a result is recorded. A call can hold a
            // SQLite transaction across its own awaits, and the record's commit
            // waits for that transaction. If the calls stopped being polled here,
            // the record would wait out the busy timeout and fail.
            let mut settling: futures_util::stream::FuturesOrdered<_> = batch
                .into_iter()
                .map(|(index, call)| turn.run_call(call, public_calls.get(index)))
                .collect();
            let (finished_tx, mut finished_rx) =
                tokio::sync::mpsc::unbounded_channel::<anyhow::Result<FinishedToolCall>>();
            let mut batch_error = None;
            let settle = async move {
                while let Some(finished) = settling.next().await {
                    if finished_tx.send(finished).is_err() {
                        break;
                    }
                }
            };
            // Boxed: joined inline, the record step's transaction and hook futures
            // make the batch future too large for a debug test thread's stack.
            let record = Box::pin(async {
                while let Some(finished) = finished_rx.recv().await {
                    let FinishedToolCall {
                        call,
                        result,
                        tool_message,
                        presentation,
                        outcome,
                        duration_ms,
                        project_effect,
                        hooks,
                    } = match finished {
                        Ok(finished) => finished,
                        Err(error) => {
                            batch_error.get_or_insert(error);
                            continue;
                        }
                    };
                    // The transcript row, its provider replay and the ToolResult event
                    // commit together, in model call order: a failed event write must
                    // not leave a result row that recovery would then answer a second time.
                    // A failed write must not drop the batch's other calls while they are
                    // still settling: keep recording them and return the first error after.
                    if let Err(error) = crate::runs::events::record_tool_result(
                        context.database,
                        run_id,
                        chat_id,
                        &call,
                        &result,
                        &tool_message.content,
                        &presentation,
                        outcome,
                        duration_ms,
                    )
                    .await
                    {
                        batch_error.get_or_insert(error);
                        continue;
                    }
                    messages.push(tool_message);
                    todos_written |=
                        crate::tools::codemode::saved_todos(&call.name, &result.output, outcome);
                    if !project_effect {
                        if let Some(hooks) = &hooks {
                            // Original result is durable first. An after-event error
                            // cannot turn an accepted tool effect into a rollback.
                            if hooks
                                .observe(crate::hooks::native::after_tool_event(
                                    run_id, &call, outcome,
                                ))
                                .await
                                .is_err()
                            {
                                tracing::warn!(
                                    run_id,
                                    "After-tool observation is unconfirmed; original tool result remains committed."
                                );
                            }
                        }
                    }
                }
            });
            tokio::join!(settle, record);
            // A cancelled sibling must not discard results that already settled.
            if let Some(error) = batch_error {
                return Err(error);
            }
            crate::runs::cancellation::ensure_not_cancelled(
                context.database,
                run_id,
                &context.handles.lifecycle,
            )
            .await?;
        }
        if let Some(period) = repeated_cycle.filter(|period| batches_since_loop_warning >= *period)
        {
            let warning = ChatMessage::text(ChatRole::SystemUpdate, loop_recovery_prompt(period));
            crate::runs::context::record_update(context.database, &request, &warning).await?;
            messages.push(warning);
            batches_since_loop_warning = 0;
        }
    }
}

/// Base tools for native execution. They never depend on the kind of run:
/// scheduled and owner runs in one chat send the same list, and the question
/// and schedule tools answer plainly when they don't apply to this run.
pub(crate) async fn base_tool_catalog(
    context: &RunContext<'_>,
    request: &AdmittedRunRequest,
    depth: i64,
) -> anyhow::Result<crate::tools::registry::ToolSet> {
    let mut tools = crate::tools::registry::declared_tools(
        context.database,
        &context.credentials,
        &context.handles.provider_operations,
        request,
    )
    .await?;
    // A worker at the depth limit cannot start a memory agent.
    if depth >= crate::runs::children::MAX_SUBAGENT_DEPTH {
        tools
            .direct
            .retain(|tool| !matches!(tool.name.as_str(), "ask_memory" | "tell_memory"));
    }
    tools
        .direct
        .retain(|tool| crate::tools::registry::available_at_depth(tool, depth));
    tools
        .deferred
        .retain(|tool| crate::tools::registry::available_at_depth(tool, depth));
    // Workers never ask; a root that nobody can answer is refused at the call.
    // Only a root reports a schedule outcome, and planning can't call it.
    if depth == 0 {
        if request.mode != kanto_contracts::runs::AgentRunMode::Plan
            && crate::policy::access::permits_agent_tool(
                request,
                crate::tools::schedule_outcome::NAME,
            )
        {
            tools
                .direct
                .push(crate::tools::schedule_outcome::definition());
        }
        if crate::policy::access::permits_agent_tool(request, "ask_user") {
            tools.direct.push(crate::tools::ask_user::definition());
        }
        if crate::policy::access::permits_agent_tool(request, "show") {
            tools.direct.push(crate::tools::show::definition());
        }
    }
    Ok(tools)
}

/// The tools the run can call and the list sent to the model. Both are fixed
/// for the whole run, so every request keeps the cached prefix: a tool the
/// model finds later reaches it through a result in the history, never by
/// changing this list. Off declares every eligible tool from the first request
/// (there is no exec to search with); On and Only reach the other tools
/// through exec's tools.search. Job tools are always declared and answer
/// plainly when the chat has no job. A voice call's runs (and their workers)
/// keep the direct tools in Off: every realtime request, tools included, must
/// fit the realtime model's small window, and the call's own runs still share
/// one list. A realtime model never shares a cached prefix with a text run.
pub(crate) fn fixed_tools(
    request: &AdmittedRunRequest,
    mode: kanto_contracts::configuration::Codemode,
    set: crate::tools::registry::ToolSet,
) -> (Vec<ToolDefinition>, Vec<ToolDefinition>) {
    let mut declared = set.direct;
    declared.retain(|tool| tool.name != "tool_search");
    if mode == kanto_contracts::configuration::Codemode::Off && request.voice_call.is_none() {
        declared.extend(set.deferred);
    }
    for tool in crate::tools::registry::job_tools(request) {
        if !declared.iter().any(|existing| existing.name == tool.name) {
            declared.push(tool);
        }
    }
    let mut sent = crate::tools::codemode::expose(request, mode, declared.clone());
    sent.sort_by(|a, b| a.name.cmp(&b.name));
    (declared, sent)
}

/// Leave pending owner reports for the owner's own turn in a shared chat.
async fn pending_reports(
    context: &RunContext<'_>,
    request: &AdmittedRunRequest,
    run: &str,
) -> anyhow::Result<Vec<ChatMessage>> {
    crate::runs::root_reports::apply_for_run(
        context.database,
        Some(&context.credentials),
        request.chat_id,
        request.fresh_retry.as_ref().map(|_| run),
    )
    .await
}

/// Borrowed values shared by one model turn's tool calls. Calls in a parallel
/// batch copy this; each still runs its own dispatch path.
#[derive(Clone, Copy)]
struct ToolTurn<'run, 'db> {
    context: &'run RunContext<'db>,
    request: &'run AdmittedRunRequest,
    run_id: &'run str,
    depth: i64,
    turn: usize,
    script_calls: &'run AtomicUsize,
    declared_tools: &'run [ToolDefinition],
}

/// A call whose dispatch has settled. The caller writes its transcript row and
/// events in model order, as soon as every earlier call in the batch is written.
struct FinishedToolCall {
    call: ToolCall,
    result: ProjectToolResult,
    tool_message: ChatMessage,
    presentation: ToolPresentation,
    outcome: ToolOutcome,
    duration_ms: u64,
    project_effect: bool,
    hooks: Option<NativeHooks>,
}

impl ToolTurn<'_, '_> {
    /// Runs one call through the normal validation, hook, event, budget and
    /// cancellation path. It returns the result without recording it.
    async fn run_call(
        self,
        call: ToolCall,
        public_call: Option<&ToolCall>,
    ) -> anyhow::Result<FinishedToolCall> {
        let ToolTurn {
            context,
            request,
            run_id,
            depth,
            turn,
            script_calls,
            declared_tools,
        } = self;

        // Effect-time revocation gate: the tool run may have lost its
        // principal, task, project or bot grant while the previous turn was
        // in flight. Nothing runs for a denied call; the loop returns an
        // error so lifecycle settles the attempt honestly.
        crate::runs::service::require_current_authority(context.database, run_id).await?;
        let (mut presentation, _) = invocation::start_presentation(
            context.database,
            &context.credentials,
            request,
            public_call.unwrap_or(&call),
        )
        .await?;
        let target = presentation.target.clone();
        let started_presentation_json = serde_json::to_string(&presentation).ok();
        crate::runs::events::append_event(
            context.database,
            run_id,
            &AgentEvent::ToolStarted {
                call_id: call.id.clone(),
                name: call.name.clone(),
                target: target.clone(),
                presentation_json: started_presentation_json,
            },
        )
        .await?;
        crate::runs::lifecycle::update_phase(
            context.database,
            run_id,
            crate::runs::lifecycle::RunPhase::Tool,
            turn as i64,
        )
        .await?;
        crate::runs::cancellation::ensure_not_cancelled(
            context.database,
            run_id,
            &context.handles.lifecycle,
        )
        .await?;
        let started_at = Instant::now();
        let project_effect = invocation::is_project_effect(&call);
        let hooks =
            crate::hooks::native::captured(context.database, &context.handles, request, run_id)
                .await?;
        // Project effects gate inside their exact-target owner, before its
        // lease. Other native tools are conservatively unobservable files.
        let permit = Box::pin(invocation::before_tool_permit(
            hooks.as_ref(),
            run_id,
            &call,
        ))
        .await?;
        let site = invocation::ToolSite {
            database: context.database,
            data_dir: &context.data_dir,
            credential_store: &context.credential_store,
            credentials: &context.credentials,
            handles: &context.handles,
            request,
            run_id,
            depth,
            script_calls,
            declared: declared_tools,
            web_fetch_addresses: context.web_fetch_addresses,
            tool_run: invocation::ToolRun {
                model_turn: Some(self.turn),
                caller: context.engine_caller.clone(),
                dispatched: context.dispatched,
            },
        };
        let result = match invocation::run_settled(&site, &call, permit).await? {
            crate::execution::ToolCompletion::Settled(result) => result,
            crate::execution::ToolCompletion::Cancelled => {
                return Err(RunCancelled.into());
            }
        };
        let duration_ms = invocation::elapsed_ms(started_at);
        invocation::finish_presentation(
            context.database,
            &context.credentials,
            request,
            run_id,
            &call,
            &mut presentation,
            &result,
            duration_ms,
        )
        .await?;
        let tool_message = ChatMessage {
            injected: false,
            role: ChatRole::Tool,
            content: if matches!(
                call.name.as_str(),
                "exec"
                    | "web_fetch"
                    | "file_read"
                    | "command_output"
                    | "ask_user"
                    | "show"
                    | "subagent_list"
            ) {
                // These tools already page or bound their output (file_read pages at
                // 50 KiB and gives the next offset); keep their JSON and every user
                // answer whole instead of cutting it mid-way.
                crate::tools::presentation::inference_output(&call, &result).into_owned()
            } else {
                bounded(&crate::tools::presentation::inference_output(
                    &call, &result,
                ))
            },
            content_parts: Vec::new(),
            tool_calls: Vec::new(),
            tool_call_id: Some(call.id.clone()),
            tool_name: Some(call.name.clone()),
            tool_result_is_error: None,
            native: None,
        };
        let outcome = invocation::outcome(request, &call, &result);
        Ok(FinishedToolCall {
            call,
            result,
            tool_message,
            presentation,
            outcome,
            duration_ms,
            project_effect,
            hooks,
        })
    }
}

fn require_new_tool_calls(seen: &mut HashSet<String>, calls: &[ToolCall]) -> anyhow::Result<()> {
    for call in calls {
        anyhow::ensure!(
            seen.insert(call.id.clone()),
            "The provider repeated a tool call ID. No tool in this turn was run."
        );
    }
    Ok(())
}

#[cfg(test)]
mod todo_tests {
    use super::*;
    use crate::tools::codemode::saved_todos;

    #[test]
    fn tool_ids_cannot_be_reused_across_turns() {
        let mut seen = HashSet::new();
        let call = ToolCall {
            id: "first".into(),
            name: "file_write".into(),
            arguments: serde_json::json!({}),
        };
        require_new_tool_calls(&mut seen, std::slice::from_ref(&call)).unwrap();
        let other = ToolCall {
            name: "command_run".into(),
            ..call
        };
        assert!(require_new_tool_calls(&mut seen, &[other]).is_err());
    }

    #[test]
    fn a_todo_write_inside_a_program_counts_only_when_it_succeeded() {
        let ran = r#"{"version":1,"code":"","timeout_seconds":1,"model":{},"calls":[],"omitted_calls":2,"todos_written":true}"#;
        let rejected = r#"{"version":1,"code":"","timeout_seconds":1,"model":{},"calls":[],"omitted_calls":1,"todos_written":false}"#;
        assert!(saved_todos("exec", ran, ToolOutcome::Success));
        assert!(!saved_todos("exec", rejected, ToolOutcome::Success));
        assert!(!saved_todos("file_read", ran, ToolOutcome::Success));
        assert!(saved_todos("todo_write", "", ToolOutcome::Success));
        assert!(!saved_todos("todo_write", "", ToolOutcome::Failure));
    }
}
