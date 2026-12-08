//! A provider-driven session inside Kanto's common run lifecycle. The provider
//! owns its inference/context loop; the existing MCP lease is the only tool writer.
use super::{RunContext, RuntimeCandidate};
#[cfg(target_os = "linux")]
use crate::providers::adapters::claude::agent_sdk::input::{
    content, private_directory, sdk_environment,
};
use crate::providers::adapters::claude::{self as claude, AccessToken};
use crate::providers::{
    pools,
    session::{SessionCompletion, SessionEvent, SessionOpen},
};
use crate::runs::context::AdmittedRunRequest;
use crate::storage::db::queries::runs::provider_sessions as sessions;
use anyhow::{ensure, Context, Result};
use kanto_contracts::providers::{
    pools::ModelSelection,
    wire::{ChatContentPart, ChatMessage, ChatRole},
};
use kanto_contracts::runs::AgentEvent;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::time::Duration;
use tokio::sync::oneshot;

pub(super) async fn run_session(
    context: &RunContext<'_>,
    request: &AdmittedRunRequest,
    runtime: &RuntimeCandidate,
    runtime_context: String,
    run: &str,
    depth: i64,
) -> Result<super::RunOutput> {
    #[cfg(target_os = "linux")]
    {
        let capture = context.capture_provider_context();
        let request = request.clone();
        let runtime = runtime.clone();
        let run = run.to_owned();
        let project = crate::projects::lease::captured_slot()?;
        let hooks =
            crate::hooks::native::captured(context.database, &context.handles, &request, &run)
                .await?;
        // An abandoned API/execution waiter requests cleanup; it never owns the
        // provider pump or releases the physical run-owner while it persists output.
        let (_waiter, abandoned) = oneshot::channel::<()>();
        let task = context
            .handles
            .lifecycle
            .spawn(
                crate::resources::OwnedWork::ProviderStream,
                Some(run.clone()),
                async move {
                    let context = capture.borrowed();
                    crate::projects::lease::scope_run_owner(
                        context.run_owner(),
                        crate::projects::lease::scope_retained(
                            project,
                            crate::hooks::native::scope(
                                hooks,
                                run_inner(
                                    &context,
                                    &request,
                                    &runtime,
                                    runtime_context,
                                    &run,
                                    depth,
                                    abandoned,
                                ),
                            ),
                        ),
                    )
                    .await
                },
            )
            .context("Runtime stopped before provider session ownership registered.")?;
        task.await
            .context("Provider session owner did not join; its outcome is unconfirmed.")?
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (context, request, runtime, runtime_context, run, depth);
        anyhow::bail!("Claude SDK sessions require the supported Linux runtime.")
    }
}

#[cfg(target_os = "linux")]
async fn run_inner(
    context: &RunContext<'_>,
    request: &AdmittedRunRequest,
    runtime: &RuntimeCandidate,
    runtime_context: String,
    run: &str,
    depth: i64,
    mut abandoned: oneshot::Receiver<()>,
) -> Result<super::RunOutput> {
    use crate::providers::adapters::claude::agent_sdk::packaging;
    let account = runtime
        .accounts
        .first()
        .context("Choose an account for this connection.")?;
    let adapter = crate::providers::adapters::find_adapter(&runtime.provider_id, &account.method)
        .context("Session adapter disappeared.")?;
    let model_id = runtime
        .model_ids
        .first()
        .context("Session exact model is missing.")?;
    let model = runtime
        .models
        .iter()
        .find(|m| &m.id == model_id)
        .context("Session catalog model is missing.")?;
    let provider = crate::providers::session::capability(adapter, model)?
        .context("Session capability disappeared.")?;
    let account = runtime
        .accounts
        .first()
        .context("Session API-key account is missing.")?;
    crate::storage::db::queries::tasks::require_session_budget(context.database, run).await?;
    // Claude Code applies the run's effort with --effort; the SDK has no such control.
    let cli = account.method == "claude_code";
    let effort = if cli {
        crate::providers::adapters::claude::claude_code::effort(request.thinking_variant)?
    } else {
        ensure!(
            request
                .thinking_variant
                .is_none_or(|v| v == crate::providers::ThinkingVariant::Default),
            "SDK reasoning overrides are unavailable; choose the model default explicitly."
        );
        None
    };
    ensure!(
        request.speed_variant.is_none_or(|v| matches!(
            v,
            crate::providers::SpeedVariant::Default | crate::providers::SpeedVariant::Normal
        )),
        "SDK speed overrides are unavailable; choose the model default explicitly."
    );
    if cli {
        crate::providers::adapters::claude::claude_code::readiness().await?;
    } else {
        packaging::readiness(&context.data_dir).await?;
    }
    let authority = context.provider_effect_authority(request, run);
    (authority)().await?;
    let network = crate::providers::inference::network::capture(
        context.database,
        &context.credentials,
        &context.handles.provider_operations,
        &runtime.principal_id,
        &runtime.provider_id,
        Some(&account.id),
    )
    .await?;
    let environment = sdk_environment(&network)?;
    // Kanto tools own project access. Claude Code starts in the run's project
    // folder, so its environment note names that project. Auto has no project
    // until a turn selects one, so it keeps the chat's stable private folder,
    // the same one the SDK path uses, and a session never changes folder.
    let (cwd, checkout) = if let Some(project) = request.project_directory_id().filter(|_| cli) {
        let (selected, directory) = crate::projects::lease::captured_project()?;
        ensure!(
            selected == project,
            "Session project differs from the physical run project."
        );
        let current = Box::pin(crate::bots::grants::current_checkout(
            context.database,
            &runtime.principal_id,
            project,
            request,
        ))
        .await?;
        ensure!(
            directory.same_directory(&current.directory)?,
            "The bound session checkout is no longer at its original path."
        );
        (current.path, Some(directory))
    } else {
        let private = context
            .data_dir
            .join("provider-session-workspaces")
            .join(request.chat_id.to_string());
        private_directory(&private)?;
        (private, None)
    };

    // Every session method signs in through Kanto. The sign-in rotates first when it
    // is close to expiry, so the process starts with a token that lasts the launch margin.
    let sign_in = launch_sign_in(context, &account.id, adapter, &network, &authority).await?;
    let _sign_in_pin = context
        .database
        .pinned_secrets
        .pin("", sign_in.token.clone());
    let tools = SessionTools::open(context, request, run).await?;
    let system = request
        .instructions
        .as_deref()
        .context("Captured Kanto instructions are missing.")?
        .to_owned();
    let selected = if let Some(selected) = &request.selected_pool {
        selected.clone()
    } else {
        let give_up =
            std::time::Instant::now() + crate::runs::execution::stream::operation::CAPACITY_WAIT;
        loop {
            (authority)().await?;
            match pools::admit_selection(
                context.database,
                &runtime.principal_id,
                ModelSelection::Direct {
                    provider_id: runtime.provider_id.clone(),
                    account_id: account.id.clone(),
                    model_id: model.id.clone(),
                    protocol: model.protocol,
                },
                pools::EngineRouting::ExactOnly,
            )
            .await
            {
                Ok(selected) => break selected,
                Err(error) => {
                    crate::runs::execution::stream::operation::report_model_gone(
                        context, run, &error,
                    )
                    .await?;
                    crate::runs::execution::stream::operation::wait_or_fail(
                        context, run, give_up, error,
                    )
                    .await?
                }
            }
        }
    };
    selected.require_session_limits()?;
    let exact = pools::ExactRoute {
        provider_id: runtime.provider_id.clone(),
        account_id: account.id.clone(),
        model_id: model.id.clone(),
        protocol: model.protocol,
    };
    let mut required = selected.requirements();
    required.tools = true;
    let compatibility = data_hash(&json!({
        "principal":runtime.principal_id,"provider":runtime.provider_id,"account":account.id,"model":model.id,
        "cwd":cwd,"cwd_identity":crate::projects::Directory::identity(cwd.to_str().context("Session directory is not UTF-8.")?)?,
        "system":system,"runtime":provider.runtime_compatibility(),"key":data_hash(&account.id),
        "mode":request.mode,"access":request.access_scope,"agent":request.agent_id,
        "instructions":request.project_context,"bundles":request.instruction_bundles,
        "tools":tools.tools.captured_tools(),"allowed":request.allowed_tools,
        "tool_accounts":request.tool_accounts,"installed_tools":request.installed_tools,
        "tool_policy_revision":request.tool_policy_revision,"scripting":crate::tools::codemode::scripting(request),
    }));
    // Validate the exact encoded prompt before changing a retained session.
    let retained_boundary = sessions::input_boundary(context.database, run, request).await?;
    let resume = retained_boundary.is_some();
    let (rows, input_boundary) = sessions::portable_since(
        context.database,
        request.chat_id,
        retained_boundary.unwrap_or_else(|| {
            request
                .fresh_retry
                .as_ref()
                .map_or(0, |retry| retry.user_message_id - 1)
        }),
        resume,
        crate::execution::json_process::FRAME_LIMIT,
    )
    .await?;
    let mut input = portable_input(rows);
    let context_message =
        crate::runs::context::session_context(context.database, request, runtime_context).await?;
    input.push(context_message);
    input.extend(crate::extensions::bindings::instruction_message(
        &request.instruction_bundles,
    ));
    if request.mode == kanto_contracts::runs::AgentRunMode::Plan {
        input.push(ChatMessage::text(
            ChatRole::SystemUpdate,
            super::mode_instructions(request.mode),
        ));
    }
    let attachments = super::prompt::attachment_message(request);
    let mut images = ChatMessage::text(
        ChatRole::User,
        "Authorized conversation images supplied by Kanto:",
    );
    images.content_parts =
        image_parts(context.database, request, resume, attachments.as_ref()).await?;
    if !images.content_parts.is_empty() {
        super::hydrate_attachment_parts(
            context.database,
            &context.data_dir,
            &context.handles.blobs,
            request,
            &mut images,
        )
        .await?;
    }
    if !images.content_parts.is_empty() {
        if !required.input_modalities.iter().any(|m| m == "image") {
            required.input_modalities.push("image".into());
        }
        input.push(images);
    }
    if let Some(attachments) = attachments.as_ref() {
        input.push(ChatMessage::text(
            ChatRole::User,
            attachments.content.clone(),
        ));
    }
    validate_input(&input)?;
    if let Some(attachments) = attachments.as_ref() {
        super::persist_message(
            context.database,
            request.chat_id,
            "provider_context",
            "",
            Some(attachments),
        )
        .await?;
    }
    let prepare_reports = || {
        crate::runs::root_reports::prepare_for_run(
            context.database,
            Some(&context.credentials),
            request.chat_id,
            request.fresh_retry.as_ref().map(|_| run),
        )
    };
    let mut reports = prepare_reports().await?;
    input.extend(reports.iter().map(|report| report.message.clone()));
    input.extend(crate::tasks::steering::apply(context.database, run, false).await?);
    let reminder_turns =
        crate::runs::prompt_reminders::completed(context.database, request).await?;
    let mut tail = crate::runs::tail::Tail::load(context.database, request).await?;
    tail.inject(context, run, request, request.chat_id, 0, &mut input)
        .await?;
    validate_input(&input)?;
    let logical = uuid::Uuid::new_v4().to_string();
    let give_up =
        std::time::Instant::now() + crate::runs::execution::stream::operation::CAPACITY_WAIT;
    let continuity = pools::Continuity::Opaque(exact);
    let reservation = loop {
        (authority)().await?;
        match pools::reserve_operation(
            context.database,
            &selected,
            run,
            &logical,
            &required,
            &continuity,
            crate::providers::usage_reporting::now(),
        )
        .await
        {
            Ok(reservation) => break reservation,
            Err(error) => {
                crate::runs::execution::stream::operation::report_model_gone(context, run, &error)
                    .await?;
                crate::runs::execution::stream::operation::wait_or_fail(
                    context, run, give_up, error,
                )
                .await?
            }
        }
    };
    // No later operation may swap from this protected session to another shape,
    // account or model. No tokens or hidden HTTP attempts are fabricated here.
    let claim = match sessions::claim(
        context.database,
        sessions::Binding {
            chat: request.chat_id,
            principal: &runtime.principal_id,
            provider: &runtime.provider_id,
            account: &account.id,
            model: &model.id,
            compatibility: &compatibility,
        },
        run,
    )
    .await
    {
        Ok(claim) => claim,
        Err(error) => {
            let settled = pools::settle_operation(
                context.database,
                &selected,
                &reservation,
                pools::AttemptOutcome::NotSent,
                crate::providers::usage_reporting::now(),
            )
            .await;
            let finished = tools.finish().await;
            ensure!(
                settled?,
                "SDK account reservation changed before setup cleanup."
            );
            finished?;
            return Err(error);
        }
    };
    let mut dispatched = false;
    let mut prompt_attempted = false;
    // Claude Code reports its init only after the first prompt arrives.
    let mut initialized = false;
    let outcome = async {
        // Claude Code keeps its session files in the account's own folder. The SDK keeps
        // a private folder per session, because its system prompt file is written there.
        let config_dir = if cli {
            claude::claude_code::config_dir(&context.data_dir, &account.id)?
        } else {
            context
                .data_dir
                .join("provider-session-data")
                .join(&claim.session)
        };
        ensure!(claim.resume == resume && claim.last_message == retained_boundary.unwrap_or(0), "SDK input boundary changed before session claim.");
        private_directory(&config_dir)?;
        (authority)().await?;
        network.for_dispatch(crate::providers::usage_reporting::now()).await.map_err(|_| anyhow::anyhow!("Captured SDK egress/account authority changed before open."))?;
        let scrub = crate::credentials::scrub::Scrubber::load(context.database).await?;
        let system = scrub.redact_output(&system);
        let offered = tools.tools.offered_names();
        ensure!(!offered.iter().any(|name| scrub.contains(name)) && !scrub.contains(&model.id),
            "SDK model or tool identity contains a saved secret.");
        // Each process this run starts is built here; only the sign-in and the resume flag change.
        let open = |credential: String, resume: bool| -> Result<SessionOpen> {
            if let Some(directory) = &checkout {
                ensure!(
                    directory.same_directory(&crate::projects::Directory::at(&cwd)?)?,
                    "The bound session checkout changed before launch."
                );
            }
            Ok(SessionOpen {
                model: model.id.clone(), cwd: cwd.clone(), config_dir: config_dir.clone(),
                system_prompt: system.clone(), session_id: claim.session.clone(), resume,
                credential, max_turns: None, endpoint: tools.endpoint.clone(),
                token: tools.tools.token().into(), tools: offered.clone(), effort: effort.clone(),
                environment: environment.clone(), helper_root: packaging::helper_root(&context.data_dir),
                physical_owner: context.run_owner().context("SDK physical owner is unavailable.")?,
                lifecycle: context.handles.lifecycle.clone(), run_id: run.into(),
            })
        };
        if checkout.is_some() {
            crate::tools::dispatch::authorize_project(
                context.database,
                Some(&context.data_dir),
                &runtime.principal_id,
                request,
            )
            .await?;
            (authority)().await?;
        }
        let opening = provider.open(open(sign_in.token.clone(), claim.resume)?);
        let mut session = tokio::select! {
            result = opening => result?,
            _ = &mut abandoned => anyhow::bail!("Provider session waiter ended before open; no prompt was sent."),
        };
        let mut prompts = 0_usize;
        let mut received = Received::default();
        let run_result = async {
            pools::begin_dispatch(context.database, &selected, &reservation, run).await?;
            dispatched = true;
            (authority)().await?;
            crate::runs::events::append_event(context.database, run, &AgentEvent::RuntimeSelected {
                provider_id:runtime.provider_id.clone(), model_id:model.id.clone(),
            }).await?;
            loop {
                if let Some(note) = super::goal::stop_at_turn_limit(context, request, run, depth, prompts).await? { return Ok(note.into()); }
                (authority)().await?;
                current(context, request, run, &selected, &reservation, &network).await?;
                ensure!(!input.is_empty(), "SDK continuation has no admitted portable input; no empty query was sent.");
                crate::runs::lifecycle::update_phase(context.database, run, crate::runs::lifecycle::RunPhase::Provider, 1).await?;
                if let Some(reminder) = crate::runs::prompt_reminders::prepare(
                    context.database, request, run, reminder_turns, prompts,
                ).await? {
                    input.push(reminder);
                }
                let scrub = crate::credentials::scrub::Scrubber::load(context.database).await?;
                scrub.messages(&mut input)?;
                let input_content = content(&input)?;
                received.begin_stream(&scrub);
                ensure!(
                    matches!(abandoned.try_recv(), Err(oneshot::error::TryRecvError::Empty)),
                    "Provider session waiter ended before the next prompt."
                );
                // A send failure may happen after the process receives the prompt.
                prompt_attempted = true;
                session.control.send(input_content).await?;
                prompts += 1;
                received.output_bytes = 0;
                // Opening or preparing a prompt must not consume a queued report.
                crate::runs::root_reports::record_delivery(
                    context.database,
                    std::mem::take(&mut reports),
                )
                .await?;
                input.clear();
                received.last_answer.clear();
                let mut poll = tokio::time::interval(Duration::from_millis(250));
                poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                let result = loop {
                    tokio::select! {
                        biased;
                        _ = &mut abandoned => anyhow::bail!("Provider session waiter ended; execution interrupted without replay."),
                        _ = poll.tick() => {
                            current(context, request, run, &selected, &reservation, &network).await?;
                            // Steering is applied at the next SDK result boundary;
                            // never queue a prompt into a running SDK cycle.
                        },
                        event = session.next_event() => {
                            match event.context("SDK event stream ended without an explicit result; EOF is not success.")?? {
                                SessionEvent::Completed(result) => break result,
                                event => {
                                    initialized |= matches!(event, SessionEvent::Initialized);
                                    received.record(context, request, run, event).await?
                                }
                            }
                        },
                    }
                };
                received.flush(context, run).await?;
                let mut result = result;
                result.code = scrub.redact_output(&result.code);
                // A failed SDK result may leave a tool waiting for approval. Let
                // finish close intake before joining owners on that path.
                if result.success {
                    tools.tools.drained().await?;
                }
                record_result(context, request, run, prompts, &result).await?;
                ensure!(result.success, "Claude SDK stopped with {}. Reported SDK turns: {}. No hidden request count or automatic retry was inferred.", result.code, result.turns);
                crate::runs::events::append_event(context.database, run, &AgentEvent::TurnCompleted { turn:prompts }).await?;
                ensure!(!received.last_answer.trim().is_empty(), "SDK reported completion without received public answer text.");
                reports = prepare_reports().await?;
                let updates = reports.iter().map(|report| report.message.clone()).collect();
                match super::closing::after_answer(
                    context,
                    request,
                    run,
                    depth,
                    &received.last_answer,
                    tools.tools.todos_written(),
                    updates,
                )
                .await?
                {
                    super::closing::AfterAnswer::Finish(completed_goal) => {
                        super::learning::learn(context, request, run, depth, &received.last_answer).await;
                        return Ok(super::RunOutput { answer: received.last_answer.clone(), completed_goal });
                    }
                    super::closing::AfterAnswer::Continue(updates) => input = updates,
                }
                tail.inject(context, run, request, request.chat_id, prompts, &mut input).await?;
            }
        }.await;
        // Interrupt while the independent reader continues. On stop/error all
        // already queued public frames are persisted before physical cleanup.
        if run_result.is_err() { let _ = session.control.interrupt().await; }
        let control = session.control.clone();
        let closing = control.close();
        tokio::pin!(closing);
        let mut cleanup_error = None;
        let close_result = loop {
            tokio::select! {
                result = &mut closing => break result,
                event = session.next_event() => match event {
                    Some(Ok(event)) => {
                        if let Err(error) = received.cleanup(context, request, run, prompts, event).await { cleanup_error.get_or_insert(error); }
                    },
                    Some(Err(error)) => { cleanup_error.get_or_insert(error); },
                    None => break closing.await,
                },
            }
        };
        while let Some(event) = session.next_event().await {
            let recorded = match event {
                Ok(event) => received.cleanup(context, request, run, prompts, event).await,
                Err(error) => Err(error),
            };
            if let Err(error) = recorded { cleanup_error.get_or_insert(error); }
        }
        // A failed DB append must not abandon process cleanup or release its
        // capacity early. All physical owners have joined before returning it.
        if let Err(error) = received.flush_streams(context, run).await {
            cleanup_error.get_or_insert(error);
        }
        let materialized =
            crate::runs::events::materialize_received_text(context.database, run, true).await;
        let output = run_result?;
        if let Some(error) = cleanup_error {
            return Err(error);
        }
        materialized?;
        close_result?;
        Ok(output)
    }.await;
    // Tool owners retain the same physical lease until their receipts join.
    // This does not release provider capacity at arbitrary MCP boundaries.
    let tool_result = tools.finish().await;
    let success = outcome.is_ok() && tool_result.is_ok();
    let binding_outcome = binding_outcome(
        &claim,
        input_boundary,
        prompt_attempted,
        initialized,
        success,
    );
    let binding_result =
        sessions::finish(context.database, request.chat_id, run, binding_outcome).await;
    let settled = pools::settle_operation(
        context.database,
        &selected,
        &reservation,
        if !dispatched {
            pools::AttemptOutcome::NotSent
        } else if success {
            pools::AttemptOutcome::Completed {
                reported_tokens: None,
            }
        } else {
            pools::AttemptOutcome::Unknown
        },
        crate::providers::usage_reporting::now(),
    )
    .await?;
    ensure!(
        settled,
        "SDK account reservation changed before it could be released."
    );
    binding_result?;
    if !cli && !prompt_attempted && !claim.resume {
        let cleanup = async {
            let id = uuid::Uuid::parse_str(&claim.session)?;
            crate::providers::session::remove_private_data(&context.data_dir, id).await
        };
        if let Err(error) = cleanup.await {
            tracing::warn!(%error, "Could not remove unused provider session data");
        }
    }
    tool_result?;
    outcome
}

/// How the chat's session binding settles after a run. Claude Code checks its
/// surface only once the first prompt has arrived, so a prompt can be attempted
/// on a session that then fails init. A new session like that never started:
/// it is retired and the next turn starts a new one. A resumed session that
/// fails init may already hold the prompt, so it stays interrupted.
#[cfg(target_os = "linux")]
fn binding_outcome(
    claim: &sessions::Claim,
    input_boundary: i64,
    prompt_attempted: bool,
    initialized: bool,
    success: bool,
) -> sessions::Finish<'_> {
    if !prompt_attempted {
        sessions::Finish::Unsent(claim.previous_run.as_deref())
    } else if success {
        sessions::Finish::Ready(input_boundary)
    } else if !initialized && !claim.resume {
        sessions::Finish::NeverStarted
    } else {
        sessions::Finish::Interrupted
    }
}

/// A subscription sign-in ready for a launch. The stored sign-in rotates first when
/// it is close to expiry, under the account's own locks, and the rotated sign-in is
/// stored before any other network I/O.
#[cfg(target_os = "linux")]
async fn launch_sign_in(
    context: &RunContext<'_>,
    account: &str,
    adapter: &dyn crate::providers::ProviderAdapter,
    network: &crate::configuration::network::CapturedHttpClient,
    authority: &crate::projects::effect::LiveAuthority,
) -> Result<AccessToken> {
    ensure!(
        std::sync::Arc::ptr_eq(
            context.credentials.operations(),
            &context.handles.provider_operations
        ),
        "Session credential custody differs from the installed runtime."
    );
    let _operations = context.credentials.operations().lock().await;
    let _account = context.credentials.try_lock_account(account)?;
    let stored = crate::credentials::service::credential(
        context.database,
        context.credentials.store(),
        account,
    )
    .await?
    .unwrap_or_default();
    let client = crate::providers::data::AdapterClient::from_captured(
        network.clone(),
        context.database.clone(),
        adapter,
    )
    .with_dispatch_guard(std::sync::Arc::new(LaunchDispatch {
        authority: authority.clone(),
    }))
    .with_token_received(crate::credentials::service::rotation_callback(
        context.database,
        context.credentials.store(),
        Some(account),
    ));
    claude::access_token(&client, &stored, claude::LAUNCH_MARGIN_SECONDS).await
}

/// Sign-in refresh requests check the run's current authority, and nothing else.
#[cfg(target_os = "linux")]
struct LaunchDispatch {
    authority: crate::projects::effect::LiveAuthority,
}
#[cfg(target_os = "linux")]
impl crate::configuration::network::HttpDispatchGuard for LaunchDispatch {
    fn authorize(
        &self,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<()>> + Send + '_>> {
        Box::pin(async move { (self.authority)().await })
    }
    fn authorize_effect(
        &self,
        effect: crate::configuration::network::HttpDispatchEffect,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<()>> + Send + '_>> {
        Box::pin(async move {
            ensure!(
                effect == crate::configuration::network::HttpDispatchEffect::Current,
                "A sign-in refresh cannot authorize that request; no request was sent."
            );
            (self.authority)().await
        })
    }
}

#[cfg(target_os = "linux")]
struct SessionTools {
    _lease: crate::harness_mcp::http::Lease,
    tools: crate::harness_mcp::http::ToolLease,
    endpoint: String,
}
#[cfg(target_os = "linux")]
impl SessionTools {
    async fn open(
        context: &RunContext<'_>,
        request: &AdmittedRunRequest,
        run: &str,
    ) -> Result<Self> {
        let endpoint = context.handles.engine_endpoint.get().context("Claude SDK requires the runtime-owned loopback Kanto MCP endpoint; start the daemon with its tool route installed.")?.clone();
        let owner = context
            .run_owner()
            .context("SDK requires the original physical RunOwner.")?;
        let mut lease = if let Some(caller) = &context.engine_caller {
            let resources = caller.resources();
            resources
                .handles
                .engine_plugins
                .register(
                    resources,
                    caller,
                    run,
                    request,
                    owner,
                    "kanto-provider-tools",
                )
                .await?
        } else {
            ensure!(
                context.dispatched,
                "SDK MCP has no original caller or dispatched-run authority."
            );
            let (resources, _) = context
                .hook_dependencies()
                .context("Dispatched SDK MCP requires this runtime's retained resources.")?;
            resources
                .handles
                .engine_plugins
                .register_dispatched(&resources, run, request, owner, "kanto-provider-tools")
                .await?
        };
        let tools = lease.enable_session_tools().await?;
        Ok(Self {
            _lease: lease,
            tools,
            endpoint,
        })
    }
    async fn finish(self) -> Result<()> {
        self.tools.finish().await
    }
}

#[cfg(target_os = "linux")]
fn validate_input(input: &[ChatMessage]) -> Result<()> {
    crate::execution::json_process::validate_frame(
        &json!({"type":"send", "content":content(input)?}),
    )
}

#[cfg(target_os = "linux")]
async fn image_parts(
    database: &crate::storage::db::Database,
    request: &AdmittedRunRequest,
    resume: bool,
    attachments: Option<&ChatMessage>,
) -> Result<Vec<ChatContentPart>> {
    use crate::execution::json_process::FRAME_LIMIT;

    // A resumed session already owns its old images; a retry starts at its own turn.
    let mut images = if resume || request.fresh_retry.is_some() {
        Vec::new()
    } else {
        crate::storage::db::queries::conversations::session_images(
            database,
            request.chat_id,
            crate::runs::context::mode(request)
                == kanto_contracts::configuration::CompactionMode::Provider,
            request.bot_id.as_deref(),
            FRAME_LIMIT,
        )
        .await?
    };
    if let Some(attachments) = attachments {
        images.extend(attachments.content_parts.iter().cloned());
    }
    // Bound aggregate image bytes before hydrating historical blobs. The exact
    // frame check then includes text, escaping and the transport envelope.
    let mut bytes = 0_u64;
    for image in &images {
        let size = match image {
            ChatContentPart::Image { data, .. } => data.len() as u64,
            ChatContentPart::ImageUrl { url } => url
                .strip_prefix("attachment://")
                .and_then(|id| request.attachments.iter().find(|a| a.file.id == id))
                .map_or(0, |attachment| {
                    attachment.file.size.div_ceil(3).saturating_mul(4)
                }),
            _ => 0,
        };
        bytes = bytes.saturating_add(size);
        ensure!(
            bytes < FRAME_LIMIT as u64,
            "Engine frame exceeds its bound; nothing was sent."
        );
    }
    Ok(images)
}

fn data_hash(value: &impl serde::Serialize) -> String {
    // Only called with known serializable backend data; no secret Debug path.
    data_encoding::HEXLOWER.encode(&Sha256::digest(
        serde_json::to_vec(value).expect("session compatibility serialization"),
    ))
}
#[cfg(target_os = "linux")]
async fn current(
    context: &RunContext<'_>,
    request: &AdmittedRunRequest,
    run: &str,
    selected: &pools::AcceptedSelection,
    reservation: &pools::ReservedOperation,
    network: &crate::configuration::network::CapturedHttpClient,
) -> Result<()> {
    (context.provider_effect_authority(request, run))().await?;
    ensure!(
        crate::storage::db::queries::tasks::budget_eligible(
            context.database,
            run,
            false,
            crate::providers::usage_reporting::now()
        )
        .await?,
        "Accepted SDK tool/time limits expired or authority was revoked."
    );
    crate::storage::db::queries::tasks::require_session_budget(context.database, run).await?;
    pools::require_current_session(context.database, selected, reservation, run).await?;
    network
        .for_dispatch(crate::providers::usage_reporting::now())
        .await
        .map_err(|_| {
            anyhow::anyhow!(
                "SDK egress/account policy changed; session interrupted before further Kanto work."
            )
        })?;
    Ok(())
}
// Bound all decoded answer and reasoning bytes across a single SDK prompt.
const MAX_PROMPT_OUTPUT_BYTES: usize = 16 * 1024 * 1024;

#[derive(Default)]
struct Received {
    output_bytes: usize,
    text: String,
    reasoning: String,
    last_answer: String,
    answer_scrub: Option<crate::credentials::scrub::ScrubStream>,
    reasoning_scrub: Option<crate::credentials::scrub::ScrubStream>,
}
impl Received {
    fn begin_stream(&mut self, scrub: &crate::credentials::scrub::Scrubber) {
        self.answer_scrub = Some(scrub.stream());
        self.reasoning_scrub = Some(scrub.stream());
    }

    async fn delta(
        &mut self,
        context: &RunContext<'_>,
        run: &str,
        text: &str,
        reasoning: bool,
        eof: bool,
    ) -> Result<()> {
        let stream = if reasoning {
            &mut self.reasoning_scrub
        } else {
            &mut self.answer_scrub
        };
        let text = match stream {
            Some(stream) => stream.push_text(text, eof),
            None if text.is_empty() => return Ok(()),
            None => {
                let scrub = crate::credentials::scrub::Scrubber::load(context.database).await?;
                let stream = stream.insert(scrub.stream());
                stream.push_text(text, eof)
            }
        };
        if text.is_empty() {
            return Ok(());
        }
        let (segment, event) = if reasoning {
            (
                &mut self.reasoning,
                AgentEvent::ThinkingDelta { text: text.clone() },
            )
        } else {
            (
                &mut self.text,
                AgentEvent::AssistantDelta { text: text.clone() },
            )
        };
        crate::runs::events::append_event(context.database, run, &event).await?;
        segment.push_str(&text);
        Ok(())
    }

    fn count_output(&mut self, event: &SessionEvent) -> Result<()> {
        if let SessionEvent::Text(text) | SessionEvent::Reasoning(text) = event {
            self.output_bytes = self.output_bytes.saturating_add(text.len());
            ensure!(
                self.output_bytes <= MAX_PROMPT_OUTPUT_BYTES,
                "Claude SDK output exceeded the limit; the prompt did not complete."
            );
        }
        Ok(())
    }

    async fn record(
        &mut self,
        context: &RunContext<'_>,
        request: &AdmittedRunRequest,
        run: &str,
        event: SessionEvent,
    ) -> Result<()> {
        self.count_output(&event)?;
        match event {
            SessionEvent::Text(text) => self.delta(context, run, &text, false, false).await?,
            SessionEvent::Reasoning(text) => self.delta(context, run, &text, true, false).await?,
            SessionEvent::MessageStarted => {
                self.flush(context, run).await?;
                self.last_answer.clear();
            }
            SessionEvent::MessageCompleted => self.flush(context, run).await?,
            SessionEvent::Compaction { input_tokens } => {
                record_compaction(context, request, run, input_tokens).await?
            }
            SessionEvent::Initialized => {}
            SessionEvent::Completed(_) => {}
        }
        Ok(())
    }
    async fn flush(&mut self, context: &RunContext<'_>, run: &str) -> Result<()> {
        self.flush_streams(context, run).await?;
        if !self.reasoning.is_empty() {
            crate::storage::db::queries::runs::reasoning::persist_thinking_segment(
                context.database,
                run,
                &self.reasoning,
            )
            .await?;
            self.reasoning.clear();
        }
        if !self.text.is_empty() {
            let message = ChatMessage::text(ChatRole::Assistant, self.text.clone());
            crate::storage::db::queries::runs::reasoning::persist_answer_segment(
                context.database,
                run,
                &self.text,
                Some(&serde_json::to_string(&message)?),
            )
            .await?;
            self.last_answer.push_str(&std::mem::take(&mut self.text));
        }
        Ok(())
    }

    async fn flush_streams(&mut self, context: &RunContext<'_>, run: &str) -> Result<()> {
        self.delta(context, run, "", false, true).await?;
        self.delta(context, run, "", true, true).await
    }

    async fn cleanup(
        &mut self,
        context: &RunContext<'_>,
        request: &AdmittedRunRequest,
        run: &str,
        prompt: usize,
        event: SessionEvent,
    ) -> Result<()> {
        self.count_output(&event)?;
        match event {
            SessionEvent::Text(text) => self.delta(context, run, &text, false, false).await?,
            SessionEvent::Reasoning(text) => self.delta(context, run, &text, true, false).await?,
            SessionEvent::Compaction { input_tokens } => {
                record_compaction(context, request, run, input_tokens).await?
            }
            SessionEvent::Completed(result) => {
                record_result(context, request, run, prompt, &result).await?
            }
            _ => {}
        }
        Ok(())
    }
}
async fn record_compaction(
    context: &RunContext<'_>,
    request: &AdmittedRunRequest,
    run: &str,
    input_tokens: Option<u64>,
) -> Result<()> {
    crate::runs::events::append_event(
        context.database,
        run,
        &AgentEvent::ContextCompaction { completed: true },
    )
    .await?;
    crate::conversations::inspection::record(context.database, request.chat_id, "Claude Agent SDK compaction", "provider session metadata", &format!("SDK compacted its private context. Reported pre-compaction tokens: {input_tokens:?}. Private replay remains with the bound official runtime.")).await
}
async fn record_result(
    context: &RunContext<'_>,
    request: &AdmittedRunRequest,
    run: &str,
    prompt: usize,
    result: &SessionCompletion,
) -> Result<()> {
    let metadata =
        crate::providers::adapters::claude::agent_sdk::input::result_metadata(prompt, result);
    sessions::observe(context.database, run, &metadata).await?;
    crate::conversations::inspection::record(
        context.database,
        request.chat_id,
        "Claude Agent SDK usage and terminal",
        "provider session metadata",
        &serde_json::to_string_pretty(&metadata)?,
    )
    .await?;
    Ok(())
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    #[tokio::test]
    async fn fresh_retry_claim_never_reuses_the_chat_session() {
        use crate::runs::{
            admission::{self, original_authority::tests as original},
            lifecycle,
        };
        for ready in [None, Some(false), Some(true)] {
            let f = original::fixture().await;
            let ctx = f.context();
            let first = f.queue("first-session").await;
            let binding = || sessions::Binding {
                chat: first.chat_id,
                principal: "owner",
                provider: "custom",
                account: "original-account",
                model: "original-model",
                compatibility: "fixture",
            };
            lifecycle::mark_running(ctx.database, &first.run_id)
                .await
                .unwrap();
            let old = sessions::claim(ctx.database, binding(), &first.run_id)
                .await
                .unwrap();
            if let Some(ready) = ready {
                let outcome = if ready {
                    sessions::Finish::Ready(1)
                } else {
                    sessions::Finish::Interrupted
                };
                sessions::finish(ctx.database, first.chat_id, &first.run_id, outcome)
                    .await
                    .unwrap();
            }
            lifecycle::settle(
                ctx.database,
                &first.run_id,
                lifecycle::TerminalStatus::Failed,
                None,
            )
            .await
            .unwrap();
            let mut intent = original::intent();
            intent.chat_id = first.chat_id;
            let mut prepared = admission::prepare_agent_chat(
                ctx.database,
                &ctx.data_dir,
                &ctx.credential_store,
                &ctx.credentials,
                &ctx.handles,
                f.caller.principal(),
                intent,
                admission::AdmissionScope::Conversation,
            )
            .await
            .unwrap();
            prepared.request.fresh_retry = Some(crate::runs::context::FreshRetry {
                source_run_id: first.run_id.clone(),
                user_message_id: 2,
            });
            let retry = admission::persist_queued_chat_fixture(
                &ctx,
                f.caller.principal(),
                prepared,
                "retry-session",
            )
            .await
            .unwrap();
            let retry_request = kanto_contracts::runs::submissions::RetryRequest {
                runtime_id: "fixture-runtime".into(),
                operation_id: "fixture-retry".into(),
                source_run_id: first.run_id.clone(),
                chat_id: first.chat_id,
            };
            let mut tx = ctx.database.write_transaction().await.unwrap();
            crate::storage::db::queries::runs::retry::record(
                &mut tx,
                "owner",
                &retry_request,
                &kanto_contracts::runs::StartedAgentRun {
                    run_id: retry.run_id.clone(),
                    chat_id: retry.chat_id,
                    title: retry.title.clone(),
                },
            )
            .await
            .unwrap();
            tx.commit().await.unwrap();
            let admitted = crate::runs::service::load_execution(ctx.database, &retry.run_id)
                .await
                .unwrap()
                .unwrap()
                .1;
            assert_eq!(
                sessions::input_boundary(ctx.database, &retry.run_id, &admitted)
                    .await
                    .unwrap(),
                None
            );
            lifecycle::mark_running(ctx.database, &retry.run_id)
                .await
                .unwrap();
            let next = sessions::claim(ctx.database, binding(), &retry.run_id)
                .await
                .unwrap();
            assert!(!next.resume);
            assert_eq!(next.last_message, 0);
            assert_ne!(next.session, old.session);
            assert!(sessions::all_sessions(ctx.database)
                .await
                .unwrap()
                .contains(&old.session));
            assert!(sessions::claim(ctx.database, binding(), &retry.run_id)
                .await
                .is_err());
            f.close().await;
        }
    }

    #[tokio::test]
    async fn a_new_session_refused_at_init_does_not_block_the_next_turn() {
        use crate::runs::{
            admission::{self, original_authority::tests as original},
            lifecycle,
        };
        let f = original::fixture().await;
        let ctx = f.context();
        let first = f.queue("refused-at-init").await;
        let binding = || sessions::Binding {
            chat: first.chat_id,
            principal: "owner",
            provider: "custom",
            account: "original-account",
            model: "original-model",
            compatibility: "fixture",
        };
        lifecycle::mark_running(ctx.database, &first.run_id)
            .await
            .unwrap();
        let refused = sessions::claim(ctx.database, binding(), &first.run_id)
            .await
            .unwrap();
        // The prompt went out, then Claude Code's init was refused.
        let outcome = binding_outcome(&refused, 1, true, false, false);
        assert!(matches!(outcome, sessions::Finish::NeverStarted));
        sessions::finish(ctx.database, first.chat_id, &first.run_id, outcome)
            .await
            .unwrap();
        lifecycle::settle(
            ctx.database,
            &first.run_id,
            lifecycle::TerminalStatus::Failed,
            None,
        )
        .await
        .unwrap();
        // The next turn in the chat is a new message, not an exact retry.
        let mut intent = original::intent();
        intent.chat_id = first.chat_id;
        let prepared = admission::prepare_agent_chat(
            ctx.database,
            &ctx.data_dir,
            &ctx.credential_store,
            &ctx.credentials,
            &ctx.handles,
            f.caller.principal(),
            intent,
            admission::AdmissionScope::Conversation,
        )
        .await
        .unwrap();
        let next = admission::persist_queued_chat_fixture(
            &ctx,
            f.caller.principal(),
            prepared,
            "next-turn",
        )
        .await
        .unwrap();
        lifecycle::mark_running(ctx.database, &next.run_id)
            .await
            .unwrap();
        let claim = sessions::claim(ctx.database, binding(), &next.run_id)
            .await
            .unwrap();
        assert!(!claim.resume);
        assert_eq!(claim.last_message, 0);
        assert_ne!(claim.session, refused.session);
        assert!(
            sessions::all_sessions(ctx.database)
                .await
                .unwrap()
                .contains(&refused.session),
            "the chat keeps custody of the refused session"
        );
        f.close().await;
    }

    #[test]
    fn only_a_new_session_that_failed_init_is_retired() {
        let claim = |resume: bool| sessions::Claim {
            session: "session".into(),
            resume,
            last_message: 4,
            previous_run: resume.then(|| "previous".to_owned()),
        };
        let (fresh, resumed) = (claim(false), claim(true));
        assert!(matches!(
            binding_outcome(&fresh, 9, false, false, false),
            sessions::Finish::Unsent(None)
        ));
        assert!(matches!(
            binding_outcome(&resumed, 9, false, false, false),
            sessions::Finish::Unsent(Some("previous"))
        ));
        assert!(matches!(
            binding_outcome(&fresh, 9, true, true, true),
            sessions::Finish::Ready(9)
        ));
        assert!(matches!(
            binding_outcome(&fresh, 9, true, false, false),
            sessions::Finish::NeverStarted
        ));
        // A resumed session may already hold the prompt, and a session past
        // init failed mid-turn: both stay interrupted.
        assert!(matches!(
            binding_outcome(&resumed, 9, true, false, false),
            sessions::Finish::Interrupted
        ));
        assert!(matches!(
            binding_outcome(&fresh, 9, true, true, false),
            sessions::Finish::Interrupted
        ));
    }

    #[tokio::test]
    async fn sdk_session_turns_reach_account_report_once_with_cumulative_deltas() {
        use crate::providers::usage_reporting::{now, UsageReporting};
        use crate::runs::{admission::original_authority::tests as original, lifecycle};
        for resume in [false, true] {
            let f = original::fixture().await;
            let database = &f.resources.store.database;
            let first = f.queue("sdk-usage-first").await;
            let mut run = first.run_id;
            lifecycle::mark_running(database, &run).await.unwrap();
            let mut request = crate::runs::service::load_execution(database, &run)
                .await
                .unwrap()
                .unwrap()
                .1;
            let chat = request.chat_id;
            let binding = || sessions::Binding {
                chat,
                principal: "owner",
                provider: "custom",
                account: "original-account",
                model: "original-model",
                compatibility: "sdk-usage-fixture",
            };
            sessions::claim(database, binding(), &run).await.unwrap();
            let context = f.context();
            let first_result = SessionCompletion {
                success: true,
                code: "completed".into(),
                turns: 4,
                input_tokens: Some(100),
                output_tokens: Some(20),
                cache_read_tokens: Some(30),
                cache_write_tokens: Some(40),
                estimated_cost_usd: Some(0.10),
            };
            record_result(&context, &request, &run, 1, &first_result)
                .await
                .unwrap();
            // A repeated save of the same terminal cannot charge it again.
            record_result(&context, &request, &run, 1, &first_result)
                .await
                .unwrap();
            if resume {
                sessions::finish(database, chat, &run, sessions::Finish::Ready(0))
                    .await
                    .unwrap();
                lifecycle::settle(database, &run, lifecycle::TerminalStatus::Completed, None)
                    .await
                    .unwrap();
                let mut intent = original::intent();
                intent.chat_id = chat;
                let second = crate::configuration::chat_budget::queue_saved_chat_fixture(
                    &context,
                    intent,
                    "sdk-usage-second",
                )
                .await
                .unwrap();
                run = second.run_id;
                lifecycle::mark_running(database, &run).await.unwrap();
                request = crate::runs::service::load_execution(database, &run)
                    .await
                    .unwrap()
                    .unwrap()
                    .1;
                assert!(
                    sessions::claim(database, binding(), &run)
                        .await
                        .unwrap()
                        .resume
                );
            }
            let second_result = SessionCompletion {
                success: false,
                code: "sdk_terminal_error".into(),
                turns: 7,
                input_tokens: Some(160),
                output_tokens: Some(50),
                cache_read_tokens: Some(50),
                cache_write_tokens: Some(50),
                estimated_cost_usd: Some(0.16),
            };
            let prompt = if resume { 1 } else { 2 };
            record_result(&context, &request, &run, prompt, &second_result)
                .await
                .unwrap();
            // Cleanup uses the sent prompt's identity too, not a new turn.
            Received::default()
                .cleanup(
                    &context,
                    &request,
                    &run,
                    prompt,
                    SessionEvent::Completed(second_result),
                )
                .await
                .unwrap();
            let mut query = crate::storage::db::queries::providers::usage_reporting::tests::query();
            query.from = now() - 60;
            query.until = now() + 60;
            query.account_id = Some("original-account".into());
            query.page_size = 10;
            let reporting = UsageReporting::new(database.clone());
            let report = reporting.report("owner", query.clone()).await.unwrap();
            assert_eq!(report.scanned_attempts, 2);
            assert_eq!(report.summary.logical_requests, 0);
            assert_eq!(report.summary.physical_attempts, 0);
            assert_eq!(report.summary.succeeded + report.summary.failed, 0);
            assert_eq!(report.summary.input.value, Some(160));
            assert_eq!(report.summary.output.value, Some(50));
            assert_eq!(report.summary.cached_input.value, Some(50));
            assert_eq!(report.summary.cache_write.value, Some(50));
            assert_eq!(report.summary.total_tokens.value, Some(310));
            assert_eq!(report.summary.costs[0].millionths, 160_000);
            assert_eq!(
                report.summary.costs[0].basis,
                kanto_contracts::providers::usage::reporting::CostBasis::EstimatedApi
            );
            assert_eq!(report.summary.input.reported, 2);
            let history = reporting.requests("owner", query.clone()).await.unwrap();
            assert_eq!(history.requests.len(), 2);
            let mut turns: Vec<_> = history
                .requests
                .iter()
                .map(|request| {
                    assert_eq!(request.attempts.len(), 1);
                    let row = &request.attempts[0];
                    assert!(row.is_sdk_session());
                    assert!(row.tokens.source.starts_with("claude-agent-sdk/"));
                    (
                        row.tokens.input,
                        row.tokens.output,
                        row.tokens.cached_input,
                        row.tokens.cache_write,
                        row.costs[0].millionths,
                    )
                })
                .collect();
            turns.sort();
            assert_eq!(
                turns,
                vec![
                    (Some(60), Some(30), Some(20), Some(10), 60_000),
                    (Some(100), Some(20), Some(30), Some(40), 100_000),
                ]
            );
            if resume {
                let invalid_usage = SessionCompletion {
                    success: true,
                    code: "completed".into(),
                    turns: 8,
                    input_tokens: Some(170),
                    output_tokens: Some(u64::MAX),
                    cache_read_tokens: None,
                    cache_write_tokens: None,
                    estimated_cost_usd: None,
                };
                record_result(&context, &request, &run, prompt + 1, &invalid_usage)
                    .await
                    .unwrap();
                sessions::finish(database, chat, &run, sessions::Finish::Ready(0))
                    .await
                    .unwrap();
                let history = reporting.requests("owner", query.clone()).await.unwrap();
                let observation = history
                    .requests
                    .iter()
                    .flat_map(|request| &request.attempts)
                    .find(|row| row.attempt_id == format!("sdk:{run}:{}", prompt + 1))
                    .unwrap();
                assert_eq!(
                    observation.outcome,
                    kanto_contracts::providers::usage::reporting::Outcome::Succeeded
                );
                assert_eq!(observation.tokens.input, Some(10));
                assert_eq!(observation.tokens.output, None);
            }
            query.account_id = Some("another-account".into());
            assert!(reporting
                .requests("owner", query)
                .await
                .unwrap()
                .requests
                .is_empty());
            let status = if resume {
                // The successful third turn already released its active session.
                lifecycle::TerminalStatus::Completed
            } else {
                sessions::finish(database, chat, &run, sessions::Finish::Interrupted)
                    .await
                    .unwrap();
                lifecycle::TerminalStatus::Interrupted
            };
            lifecycle::settle(database, &run, status, None)
                .await
                .unwrap();
            assert_eq!(f.calls.load(std::sync::atomic::Ordering::SeqCst), 0);
            f.close().await;
        }
    }

    #[tokio::test]
    async fn resume_supplies_only_images_selected_for_this_request() {
        let fixture = crate::storage::db::test_support::Fixture::sqlite().await;
        let db = &fixture.database;
        crate::storage::db::test_support::seed_chat(db, 1).await;
        let request: AdmittedRunRequest =
            serde_json::from_value(json!({"prompt":"follow-up","chat_id":1})).unwrap();
        let image = |name: &str| {
            let mut message = ChatMessage::text(ChatRole::User, "Uploaded files:\n");
            message.content_parts.push(ChatContentPart::Image {
                media_type: "image/png".into(),
                data: name.into(),
            });
            message
        };
        super::super::persist_message(db, 1, "provider_context", "", Some(&image("old")))
            .await
            .unwrap();
        assert!(image_parts(db, &request, true, None)
            .await
            .unwrap()
            .is_empty());
        let new = image("new");
        assert_eq!(
            image_parts(db, &request, true, Some(&new)).await.unwrap(),
            new.content_parts
        );
        assert_eq!(
            image_parts(db, &request, false, Some(&new)).await.unwrap(),
            [image("old").content_parts, new.content_parts].concat()
        );
    }

    #[test]
    fn oversized_encoded_images_are_refused_before_session_claim() {
        let mut message = ChatMessage::text(ChatRole::User, "images");
        message.content_parts = (0..4)
            .map(|_| ChatContentPart::Image {
                media_type: "image/png".into(),
                data: "A".repeat(6 * 1024 * 1024),
            })
            .collect();
        assert!(validate_input(&[message])
            .unwrap_err()
            .to_string()
            .contains("nothing was sent"));
        assert!(validate_input(&[ChatMessage::text(ChatRole::User, "follow-up")]).is_ok());
    }

    #[tokio::test]
    async fn sdk_multiple_text_blocks_keep_the_complete_final_answer_and_exact_transcript_segments()
    {
        let f = crate::storage::db::test_support::Fixture::sqlite().await;
        let credential_store =
            crate::credentials::store::CredentialStore::open_in(&f.root).unwrap();
        let store = crate::storage::installed::DurableStore::from_test_database(
            f.database.clone(),
            f.root.clone(),
        );
        let resources = crate::resources::RuntimeResources::from_store_and_credential_store(
            store,
            credential_store.clone(),
            &f.root,
        )
        .unwrap();
        let context = RunContext::new(
            &f.database,
            &f.root,
            &credential_store,
            &resources.credentials,
            resources.handles.clone(),
        );
        crate::storage::db::queries::runs::submissions::fixture::insert_agent_run(
            &f.database,
            "sdk-public-blocks",
            1,
            "{}",
        )
        .await
        .unwrap();
        crate::runs::lifecycle::mark_running(&f.database, "sdk-public-blocks")
            .await
            .unwrap();
        let intent = serde_json::from_value::<kanto_contracts::runs::AgentChatIntent>(
            serde_json::json!({"chat_id":1,"prompt":"fixture","access_scope":"read_only"}),
        )
        .unwrap();
        let request = AdmittedRunRequest::from_intent(intent);
        let mut received = Received::default();
        for event in [
            SessionEvent::MessageStarted,
            SessionEvent::Text("First block 原文\r\n".into()),
            SessionEvent::MessageCompleted,
            SessionEvent::Text("Second block e\u{301} 👩‍💻".into()),
            SessionEvent::MessageCompleted,
        ] {
            received
                .record(&context, &request, "sdk-public-blocks", event)
                .await
                .unwrap();
        }
        assert_eq!(
            received.last_answer,
            "First block 原文\r\nSecond block e\u{301} 👩‍💻"
        );
        // A subsequent actual SDK message, rather than a content-block snapshot,
        // starts the next answer. Worker settlement receives all of that answer.
        received
            .record(
                &context,
                &request,
                "sdk-public-blocks",
                SessionEvent::MessageStarted,
            )
            .await
            .unwrap();
        received
            .record(
                &context,
                &request,
                "sdk-public-blocks",
                SessionEvent::Text("Final answer".into()),
            )
            .await
            .unwrap();
        received.flush(&context, "sdk-public-blocks").await.unwrap();
        assert_eq!(received.last_answer, "Final answer");
        let rows = crate::storage::db::queries::conversations::load_chat(&f.database, 1)
            .await
            .unwrap();
        let text: String = rows
            .iter()
            .filter(|row| row.role == "assistant")
            .map(|row| row.content.as_str())
            .collect();
        assert_eq!(
            text,
            "First block 原文\r\nSecond block e\u{301} 👩‍💻Final answer"
        );
    }
}

fn portable_input(rows: Vec<(String, String)>) -> Vec<ChatMessage> {
    rows.into_iter()
        .map(|(role, content)| {
            ChatMessage::text(
                ChatRole::User,
                format!("Kanto conversation ({role}):\n{content}"),
            )
        })
        .collect()
}

#[cfg(test)]
mod portable_tests {
    use super::*;

    #[tokio::test]
    async fn resume_does_not_replay_steering_or_provider_output() {
        use crate::storage::db::{queries::runs::fixture, test_support};
        let fixture = test_support::Fixture::sqlite().await;
        let db = &fixture.database;
        let pool = db.sqlite_pool().unwrap();
        test_support::seed_user(db, "owner").await;
        fixture::insert_agent_run(db, "worker", 1, "{}")
            .await
            .unwrap();
        sqlx::query(
            "insert into messages(id,chat_id,role,content) values
            (1,1,'user','New prompt'),(2,1,'user','Applied steering'),
            (3,1,'assistant','Prior answer'),(4,1,'tool','Result')",
        )
        .execute(pool)
        .await
        .unwrap();
        sqlx::query("insert into worker_steering(run_id,sequence,operation_id,message,principal_id,received_at,applied_message_id)
            values('worker',1,'steer','Applied steering','owner',1,2)")
            .execute(pool)
            .await
            .unwrap();
        let (rows, _) = sessions::portable_since(db, 1, 0, true, 1024)
            .await
            .unwrap();
        let resumed = portable_input(rows);
        assert_eq!(resumed.len(), 1);
        assert_eq!(resumed[0].content, "Kanto conversation (user):\nNew prompt");
        assert_eq!(resumed[0].role, ChatRole::User);
        let (rows, _) = sessions::portable_since(db, 1, 0, false, 1024)
            .await
            .unwrap();
        assert_eq!(portable_input(rows).len(), 4);
    }
}
