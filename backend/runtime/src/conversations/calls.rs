//! Voice calls use the conversation's ordinary runs, which outlive hang-up.
use crate::{
    identity::caller::AuthenticatedCaller,
    providers::operations::realtime::{
        self,
        session::{Session, Sessions},
    },
    resources::RuntimeResources,
    runs::admission::{self, AdmissionScope},
    storage::db::{
        queries::{
            conversations::calls as queries, runs::provider_sessions::IncompatibleSelection,
        },
        Database,
    },
};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use kanto_contracts::{
    conversations::calls::*,
    providers::{pools::ModelSelection, wire::*},
    runs::{AgentChatIntent, AgentRunMode},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{sync::Arc, time::Duration};

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct VoiceInput {
    pub turn: u32,
    pub duration_ms: u32,
    pub sha256: String,
}

impl VoiceInput {
    pub(crate) fn label(duration_ms: u32) -> String {
        format!(
            "Voice message ({:.1} s) · not transcribed",
            f64::from(duration_ms) / 1000.0
        )
    }
}

fn sessions(resources: &RuntimeResources) -> &Sessions {
    &resources.handles.provider_sessions.1
}
fn now() -> anyhow::Result<i64> {
    Ok(i64::try_from(crate::storage::unix_timestamp()?)?)
}

pub async fn start(
    resources: &RuntimeResources,
    caller: AuthenticatedCaller,
    intent: StartCall,
) -> anyhow::Result<CallStart> {
    validate_id(&intent.operation_id)?;
    anyhow::ensure!(
        caller.runtime_matches(resources),
        "Call runtime does not match its authenticated caller."
    );
    let admission = caller
        .admit_for(
            &resources.store.database,
            caller.principal().user_id(),
            &resources.credentials,
        )
        .await?;
    let owned = resources.clone();
    let task = resources
        .handles
        .lifecycle
        .spawn(crate::resources::OwnedWork::Effect, None, async move {
            let _admission = admission;
            start_owned(&owned, caller, intent).await
        })
        .ok_or_else(|| anyhow::anyhow!("Runtime stopped before call admission."))?;
    task.await.map_err(|_| {
        anyhow::anyhow!(
            "Call start outcome is unknown; inspect the retained operation ID before retrying."
        )
    })?
}
const REFUSAL_MESSAGE: &str = "The call did not start. Try again with a new call.";

#[derive(Debug)]
struct CallRefusal(String);
impl std::fmt::Display for CallRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for CallRefusal {}
fn refusal(message: impl Into<String>) -> anyhow::Error {
    CallRefusal(message.into()).into()
}
const REALTIME_PIN: &str = "Check the realtime account and model in Media settings.";
const TRANSCRIPTION_PIN: &str = "Check the transcription account and model in Media settings.";

fn media_preflight(error: anyhow::Error, correction: &str) -> anyhow::Error {
    use crate::providers::{
        accounts::scoped::{AccountUnavailable, ScopeDenied},
        inference::client::ModelUnavailable,
    };
    if error.is::<AccountUnavailable>()
        || error.is::<ScopeDenied>()
        || error.is::<ModelUnavailable>()
    {
        refusal(correction)
    } else {
        error
    }
}

async fn call_model(
    resources: &RuntimeResources,
    caller: &AuthenticatedCaller,
    provider: &str,
    account: &str,
    model: &str,
    correction: &str,
) -> anyhow::Result<kanto_contracts::providers::metadata::Model> {
    crate::providers::inference::client::selected_model(
        &resources.store.database,
        &ChatRequest {
            operation_output_budget: None,
            cache_key: None,
            realtime_text_only: false,
            realtime_call: None,
            provider_id: provider.to_owned(),
            model_id: model.to_owned(),
            account_id: Some(account.to_owned()),
            api_key: String::new(),
            messages: vec![],
            thinking_variant: None,
            speed_variant: None,
            tools: vec![],
            tool_choice: Default::default(),
        },
        caller.principal().user_id(),
        None,
    )
    .await
    .map_err(|error| media_preflight(error, correction))
}

fn require(condition: bool, message: &str) -> anyhow::Result<()> {
    if !condition {
        return Err(refusal(message));
    }
    Ok(())
}
fn validate_id(id: &str) -> anyhow::Result<()> {
    anyhow::ensure!(
        valid_call_id(id),
        "Choose a stable call operation ID containing 1–128 letters, digits, hyphens or underscores."
    );
    Ok(())
}
fn reconcile(
    record: queries::StartRecord,
    origin: &str,
    intent: Option<&str>,
) -> anyhow::Result<CallStart> {
    anyhow::ensure!(
        record.origin_hash == origin,
        "Call belongs to its original session or device."
    );
    if let (Some(wanted), Some(accepted)) = (intent, record.intent_hash.as_deref()) {
        anyhow::ensure!(
            wanted == accepted,
            "Call operation ID already belongs to different intent."
        );
    }
    Ok(record.result)
}
async fn start_owned(
    resources: &RuntimeResources,
    caller: AuthenticatedCaller,
    intent: StartCall,
) -> anyhow::Result<CallStart> {
    let intent_hash = data_encoding::HEXLOWER.encode(&Sha256::digest(serde_json::to_vec(&intent)?));
    let mut tx = resources.store.database.write_transaction().await?;
    caller.verify_in_transaction(&mut tx).await?;
    let origin_hash = caller.origin_fingerprint_in(&mut tx).await?;
    if let Some(old) =
        queries::start_record(&mut tx, caller.principal().user_id(), &intent.operation_id).await?
    {
        let result = reconcile(old, &origin_hash, Some(&intent_hash))?;
        caller.verify_in_transaction(&mut tx).await?;
        tx.commit().await?;
        return Ok(result);
    }
    tx.rollback().await?;
    match accept_and_open(
        resources,
        caller.clone(),
        intent.clone(),
        &intent_hash,
        &origin_hash,
    )
    .await
    {
        Ok(result) => Ok(result),
        Err(error) => {
            let message = error.downcast_ref::<CallRefusal>().map_or_else(
                || {
                    tracing::warn!(call_id = %intent.operation_id, "Call preparation failed unexpectedly");
                    REFUSAL_MESSAGE.to_owned()
                },
                |reason| format!("{reason} After correcting this, start a new call."),
            );
            // A failed ACK/commit may already belong to an acceptance winner.
            // Observe both tables before recording a refusal; never settle or
            // reopen somebody else's accepted media owner here.
            let mut tx = resources.store.database.write_transaction().await?;
            caller.verify_in_transaction(&mut tx).await?;
            anyhow::ensure!(
                caller.origin_fingerprint_in(&mut tx).await? == origin_hash,
                "Original call authority changed."
            );
            let result = match queries::start_record(
                &mut tx,
                caller.principal().user_id(),
                &intent.operation_id,
            )
            .await?
            {
                Some(old) => reconcile(old, &origin_hash, Some(&intent_hash))?,
                None => {
                    queries::refuse_in(
                        &mut tx,
                        caller.principal().user_id(),
                        &intent.operation_id,
                        &origin_hash,
                        Some(&intent_hash),
                        &message,
                    )
                    .await?;
                    CallStart::Refused {
                        call_id: intent.operation_id,
                        message,
                    }
                }
            };
            caller.verify_in_transaction(&mut tx).await?;
            tx.commit().await?;
            Ok(result)
        }
    }
}
async fn accept_and_open(
    resources: &RuntimeResources,
    caller: AuthenticatedCaller,
    mut intent: StartCall,
    intent_hash: &str,
    origin_hash: &str,
) -> anyhow::Result<CallStart> {
    let public_intent = intent.clone();
    anyhow::ensure!(
        intent.chat_id >= 0,
        "Call conversation ID must be zero or an existing conversation."
    );
    let settings =
        crate::configuration::media_settings::load(&resources.store.database, caller.principal())
            .await?
            .settings;
    #[cfg(test)]
    sessions(resources).pause_call_start().await;
    require(
        settings.privacy.allow_microphone && settings.privacy.allow_provider_upload,
        "Enable microphone capture and provider audio upload in Media settings before calling.",
    )?;
    anyhow::ensure!(
        (1..=300).contains(&settings.privacy.capture_limit_seconds),
        "Microphone capture bound is unavailable."
    );
    let selection = settings
        .selections
        .realtime
        .clone()
        .ok_or_else(|| refusal("Choose a realtime model in Media settings."))?;
    let (provider, account, model) = match &selection {
        ModelSelection::Direct {
            provider_id,
            account_id,
            model_id,
            ..
        } => (provider_id.clone(), account_id.clone(), model_id.clone()),
        _ => {
            return Err(refusal(
                "Realtime calls require one exact account/model; pools are unavailable.",
            ));
        }
    };
    require(
        provider == "openai" && realtime::supported(&model),
        "Choose gpt-realtime or gpt-realtime-2025-08-28 on an OpenAI API-key account.",
    )?;
    let selected = call_model(
        resources,
        &caller,
        &provider,
        &account,
        &model,
        REALTIME_PIN,
    )
    .await?;
    let transcription = if intent.transcribe {
        let (p, a, m) = match settings.selections.transcription.as_ref() {
            Some(ModelSelection::Direct { provider_id, account_id, model_id, .. }) => (provider_id, account_id, model_id),
            _ => return Err(refusal("Choose an explicit transcription model on this realtime account; transcription is separately billed.")),
        };
        require(
            p == &provider && a == &account,
            "Input transcription must use the same exact account.",
        )?;
        let asr = call_model(resources, &caller, p, a, m, TRANSCRIPTION_PIN).await?;
        require(
            asr.supports(crate::providers::ProviderOperation::Transcription),
            "This model can't transcribe calls. Choose another in Media & voice settings.",
        )?;
        Some(m.clone())
    } else {
        None
    };
    realtime::configuration(&model, &settings.realtime.voice, transcription.as_deref())
        .map_err(|error| refusal(error.to_string()))?;
    let prepared = admission::prepare_agent_chat(
        &resources.store.database,
        &resources.data_dir,
        &resources.credential_store,
        &resources.credentials,
        &resources.handles,
        caller.principal(),
        make_intent(&intent, selection.clone(), "Voice call".into()),
        AdmissionScope::Conversation,
    )
    .await
    .map_err(|error| {
        if error.is::<admission::AgentUnavailable>() || error.is::<admission::ModelUnavailable>() {
            refusal(error.to_string())
        } else if error.is::<IncompatibleSelection>() {
            refusal(
                "This chat's protected history can't be used in a call. Start a new chat to call.",
            )
        } else {
            media_preflight(error, REALTIME_PIN)
        }
    })?;
    let unused = (intent.chat_id == 0 && intent.project_directory_id.is_none())
        .then(|| prepared.request.project_directory_id.clone())
        .flatten();
    let result = async {
        let context = resources
            .run_context()
            .with_authenticated_admission(caller.clone());
        let request = &prepared.request;
        require_call_selection(request, &selection)?;
        intent.project_directory_id = request.project_directory_id.clone();
        let tool_set =
            crate::runs::coordinator::native::base_tool_catalog(&context, request, 0).await?;
        let mode = crate::tools::codemode::available_mode(context.database, request).await?;
        // The call's runs carry its ID; check the same tool list they send.
        let mut voice = request.clone();
        voice.voice_call = Some(intent.operation_id.clone());
        let (_, tools) = crate::runs::coordinator::native::fixed_tools(&voice, mode, tool_set);
        let messages = crate::runs::context::preview(
            &resources.store.database,
            &resources.data_dir,
            &resources.handles.blobs,
            request,
        )
        .await?;
        let preflight = ChatRequest {
            operation_output_budget: None,
            cache_key: None,
            realtime_text_only: false,
            realtime_call: None,
            provider_id: provider.clone(),
            model_id: model.clone(),
            account_id: Some(account.clone()),
            api_key: String::new(),
            messages,
            thinking_variant: None,
            speed_variant: None,
            tools,
            tool_choice: Default::default(),
        };
        // Full available native context/tools must fit before opening a paid channel.
        realtime::check_response(&preflight, true, |_, _| {
            anyhow::bail!("Audio is unavailable in a new call.")
        })
        .map_err(|error| refusal(error.to_string()))?;
        let mut view = CallView {
            id: intent.operation_id.clone(),
            chat_id: intent.chat_id,
            state: CallState::Active,
            provider_id: provider,
            account_id: account,
            model,
            voice: settings.realtime.voice,
            transcription_model: transcription,
            capture_limit_seconds: settings
                .privacy
                .capture_limit_seconds
                .min(realtime::MAX_CAPTURE_SECONDS),
            ends_at: now()?
                .checked_add(3600)
                .ok_or_else(|| anyhow::anyhow!("Call deadline overflow."))?,
            end_reason: None,
        };
        let mut tx = resources.store.database.write_transaction().await?;
        caller.verify_in_transaction(&mut tx).await?;
        if let Some(old) =
            queries::start_record(&mut tx, caller.principal().user_id(), &intent.operation_id)
                .await?
        {
            let result = reconcile(old, origin_hash, Some(intent_hash))?;
            caller.verify_in_transaction(&mut tx).await?;
            tx.commit().await?;
            return Ok(result);
        }
        // Identity reconciliation precedes every materialization write. Keep the
        // public chat_id=0 in the hash/row; only the media intent uses the real ID.
        use crate::storage::db::queries::{conversations::chat_tools, runs::chat_admission};
        if let Some(directory) = request.project_directory_id.as_deref() {
            anyhow::ensure!(
                chat_admission::project_available(
                    &mut tx,
                    caller.principal().user_id(),
                    directory,
                    prepared.project_record
                )
                .await?,
                "You no longer have access to this project."
            );
        }
        let snapshot = crate::storage::db::queries::providers::pools::account_snapshot(
            &mut tx,
            caller.principal().user_id(),
            &view.account_id,
            true,
        )
        .await?
        .filter(|account| {
            account.provider_id == view.provider_id && account.enabled && account.valid
        })
        .ok_or_else(|| refusal(REALTIME_PIN))?;
        let observed = crate::providers::accounts::observation::Observation::from_persisted(
            snapshot
                .observation
                .as_deref()
                .ok_or_else(|| refusal(REALTIME_PIN))?,
        )?;
        require(
            observed.models.iter().any(|model| model == &selected),
            REALTIME_PIN,
        )?;
        if intent.chat_id == 0 {
            view.chat_id =
                chat_admission::insert_chat(&mut tx, "Voice call", prepared.project_record).await?;
            chat_admission::save_runtime_selection(
                &mut tx,
                view.chat_id,
                request.agent_id.as_deref().unwrap_or(""),
                &view.provider_id,
                &view.model,
                request
                    .thinking_variant
                    .unwrap_or(crate::providers::ThinkingVariant::Default)
                    .label(),
                request.model_selection.as_ref(),
            )
            .await?;
            chat_admission::save_access_scope(&mut tx, view.chat_id, intent.access_scope).await?;
        } else {
            admission::lock_local_chat(&mut tx, caller.principal(), intent.chat_id).await?;
        }
        require(
            !chat_admission::active_root_run_exists(&mut tx, view.chat_id).await?,
            "This chat is busy with a typed run. Use Stop before starting voice.",
        )?;
        if let Some(directory) = request.project_directory_id.as_deref() {
            anyhow::ensure!(
            chat_tools::attach_scratch(&mut tx, directory, view.chat_id).await? == directory,
            "This chat's scratch folder changed while the call was starting. Start the call again."
        );
        }
        intent.chat_id = view.chat_id;
        require(
            queries::insert(
                &mut tx,
                caller.principal().user_id(),
                &view,
                &public_intent,
                intent_hash,
                origin_hash,
            )
            .await?,
            "A call is already active. End it before starting another.",
        )?;
        caller.verify_in_transaction(&mut tx).await?;
        tx.commit().await?;
        match sessions(resources)
            .open(resources, caller.clone(), view.clone(), intent)
            .await
        {
            Ok(_) => Ok(CallStart::Accepted(view)),
            Err(error) => {
                let mut ended = view;
                ended.state = CallState::Unknown;
                ended.end_reason = Some(CallEndReason::TransportUnknown);
                queries::end(&resources.store.database, &ended).await?;
                Err(error)
            }
        }
    }
    .await;
    if let Some(directory) = unused {
        if let Err(_error) = crate::projects::scratch::remove_unused(
            &resources.store.database,
            caller.principal(),
            &directory,
        )
        .await
        {
            tracing::warn!(directory_id = %directory, "Could not remove unused call scratch folder");
        }
    }
    result
}
fn require_call_selection(
    request: &crate::runs::context::AdmittedRunRequest,
    selection: &ModelSelection,
) -> anyhow::Result<()> {
    require(
        request.model_selection.as_ref() == Some(selection),
        "This chat's model doesn't match the call model. Choose a matching model in Media settings or use another chat.",
    )
}

fn make_intent(call: &StartCall, selection: ModelSelection, prompt: String) -> AgentChatIntent {
    AgentChatIntent {
        codemode: None,
        chat_id: call.chat_id,
        agent_id: call.agent_id.clone(),
        access_scope: call.access_scope,
        project_directory_id: call.project_directory_id.clone(),
        model_selection: Some(selection),
        preferred_provider_id: None,
        preferred_model_id: None,
        preferred_account_id: None,
        bot_id: None,
        mode: AgentRunMode::default(),
        prompt,
        thinking_variant: None,
        speed_variant: None,
        attachment_ids: vec![],
        worktree: None,
    }
}
async fn authorized(
    resources: &RuntimeResources,
    caller: &AuthenticatedCaller,
    id: &str,
) -> anyhow::Result<Arc<Session>> {
    anyhow::ensure!(
        caller.runtime_matches(resources),
        "Call belongs to another runtime."
    );
    validate_id(id)?;
    let session = sessions(resources).get(id, caller.principal().user_id())?;
    session.authorize(caller).await?;
    Ok(session)
}
pub async fn view(
    resources: &RuntimeResources,
    caller: &AuthenticatedCaller,
    id: &str,
) -> anyhow::Result<CallStart> {
    validate_id(id)?;
    anyhow::ensure!(
        caller.runtime_matches(resources),
        "Call belongs to another runtime."
    );
    let mut tx = resources.store.database.write_transaction().await?;
    caller.verify_in_transaction(&mut tx).await?;
    let origin = caller.origin_fingerprint_in(&mut tx).await?;
    let result = match queries::start_record(&mut tx, caller.principal().user_id(), id).await? {
        Some(record) => reconcile(record, &origin, None)?,
        None => {
            // This writer fences a start still preparing. No view/chat is
            // fabricated, and a later start must use a fresh identity.
            queries::refuse_in(
                &mut tx,
                caller.principal().user_id(),
                id,
                &origin,
                None,
                REFUSAL_MESSAGE,
            )
            .await?;
            CallStart::Refused {
                call_id: id.into(),
                message: REFUSAL_MESSAGE.into(),
            }
        }
    };
    caller.verify_in_transaction(&mut tx).await?;
    tx.commit().await?;
    Ok(result)
}
pub async fn turn(
    resources: &RuntimeResources,
    caller: AuthenticatedCaller,
    upload: VoiceTurnUpload,
) -> anyhow::Result<VoiceTurnReceipt> {
    let session = authorized(resources, &caller, &upload.call_id).await?;
    let admission = caller
        .admit_for(
            &resources.store.database,
            caller.principal().user_id(),
            &resources.credentials,
        )
        .await?;
    let gate = session.admission.clone().lock_owned().await;
    let owned = resources.clone();
    let task = resources
        .handles
        .lifecycle
        .spawn(crate::resources::OwnedWork::Effect, None, async move {
            let _admission = admission;
            let _gate = gate;
            // Once preparation owns the upload, dropping the HTTP waiter must
            // not skip its acceptance check or leave unaccepted audio behind.
            turn_owned(&owned, caller, session, upload).await
        })
        .ok_or_else(|| anyhow::anyhow!("Runtime stopped before voice input was admitted."))?;
    task.await.map_err(|_| {
        anyhow::anyhow!("Voice input outcome is unknown; check the call before retrying.")
    })?
}

async fn turn_owned(
    resources: &RuntimeResources,
    caller: AuthenticatedCaller,
    session: Arc<Session>,
    upload: VoiceTurnUpload,
) -> anyhow::Result<VoiceTurnReceipt> {
    let view = session.snapshot()?;
    let capture_limit = usize::from(
        view.capture_limit_seconds
            .min(realtime::MAX_CAPTURE_SECONDS),
    );
    anyhow::ensure!(
        upload.turn > 0 && upload.pcm16_b64.len() <= capture_limit * 64_000,
        "Voice upload exceeds capture bounds."
    );
    let pcm = STANDARD
        .decode(&upload.pcm16_b64)
        .map_err(|_| anyhow::anyhow!("Voice PCM encoding is invalid."))?;
    anyhow::ensure!(
        pcm.len() >= kanto_contracts::conversations::calls::MIN_TURN_BYTES
            && pcm.len() % 2 == 0
            && pcm.len() <= capture_limit * 48_000,
        "Voice input must be PCM16 mono 24kHz within the capture limit."
    );
    let hash = data_encoding::HEXLOWER.encode(&Sha256::digest(&pcm));
    if let Some(receipt) = queries::receipt(
        &resources.store.database,
        caller.principal().user_id(),
        &upload.call_id,
        upload.turn,
        &hash,
    )
    .await?
    {
        if !receipt.steering {
            let context = resources
                .run_context()
                .with_authenticated_admission(caller.clone());
            crate::runs::coordinator::ensure_run_started(&context, &receipt.run_id).await?;
        }
        return Ok(receipt);
    }
    anyhow::ensure!(
        session.is_live() && now()? < view.ends_at,
        "Call has ended; voice input was not admitted."
    );
    crate::configuration::media_settings::require_audio_upload(
        &resources.store.database,
        caller.principal().user_id(),
    )
    .await?;
    let input = VoiceInput {
        turn: upload.turn,
        duration_ms: u32::try_from(pcm.len() / 48)?,
        sha256: hash,
    };
    sessions(resources).add_pcm(&session, input.turn, Arc::from(pcm))?;
    let result = async {
        if let Some((run, binding, status)) =
            queries::active_run(&resources.store.database, view.chat_id).await?
        {
            anyhow::ensure!(status != "cancelling", "This chat is stopping. Try again.");
            anyhow::ensure!(
                binding.as_deref() == Some(view.id.as_str()),
                "This chat is busy with a typed run. Use Stop before sending voice."
            );
            crate::tasks::steering::submit_voice(
                &resources.store.database,
                &caller,
                &run,
                &view.id,
                &input,
            )
            .await?;
            // Release only after the steering writer commits. The cancelled native
            // response waits on this hold before reaching its closing boundary.
            session.release(input.turn);
            return Ok(VoiceTurnReceipt {
                turn: input.turn,
                run_id: run,
                steering: true,
            });
        }
        let selected = crate::providers::inference::client::selected_model(
            &resources.store.database,
            &ChatRequest {
                operation_output_budget: None,
                cache_key: None,
                realtime_text_only: false,
                realtime_call: Some(view.id.clone()),
                provider_id: view.provider_id.clone(),
                model_id: view.model.clone(),
                account_id: Some(view.account_id.clone()),
                api_key: String::new(),
                messages: vec![],
                thinking_variant: None,
                speed_variant: None,
                tools: vec![],
                tool_choice: Default::default(),
            },
            caller.principal().user_id(),
            None,
        )
        .await?;
        let selection = ModelSelection::Direct {
            provider_id: view.provider_id.clone(),
            account_id: view.account_id.clone(),
            model_id: view.model.clone(),
            protocol: selected.protocol,
        };
        let context = resources
            .run_context()
            .with_authenticated_admission(caller.clone());
        let mut prepared = admission::prepare_agent_chat(
            &resources.store.database,
            &resources.data_dir,
            &resources.credential_store,
            &resources.credentials,
            &resources.handles,
            caller.principal(),
            make_intent(
                &session.intent,
                selection.clone(),
                VoiceInput::label(input.duration_ms),
            ),
            AdmissionScope::Conversation,
        )
        .await?;
        require_call_selection(&prepared.request, &selection)?;
        prepared.request.voice_call = Some(view.id.clone());
        prepared.request.voice_input = Some(input.clone());
        session.release(input.turn);
        let admitted = admission::voice::admit(&context, caller.principal(), prepared).await?;
        Ok(VoiceTurnReceipt {
            turn: input.turn,
            run_id: admitted.run_id,
            steering: false,
        })
    }
    .await;
    if result.is_err() {
        session.release(input.turn);
        if !queries::turn_accepted(
            &resources.store.database,
            caller.principal().user_id(),
            &view.id,
            input.turn,
        )
        .await?
        {
            session
                .turns
                .lock()
                .map_err(|_| anyhow::anyhow!("Voice audio unavailable."))?
                .remove(&input.turn);
        }
    }
    result
}
pub async fn interrupt(
    resources: &RuntimeResources,
    caller: &AuthenticatedCaller,
    id: &str,
    turn: u32,
) -> anyhow::Result<CallView> {
    anyhow::ensure!(turn > 0, "Voice press must name its turn.");
    let session = authorized(resources, caller, id).await?;
    anyhow::ensure!(session.is_live(), "Call ended.");
    session.interrupt(turn);
    session.snapshot()
}
pub async fn release(
    resources: &RuntimeResources,
    caller: &AuthenticatedCaller,
    id: &str,
    turn: u32,
) -> anyhow::Result<CallView> {
    anyhow::ensure!(turn > 0, "Voice press must name its turn.");
    validate_id(id)?;
    anyhow::ensure!(
        caller.runtime_matches(resources),
        "Call belongs to another runtime."
    );
    match sessions(resources).get(id, caller.principal().user_id()) {
        Ok(session) => {
            session.authorize(caller).await?;
            let _gate = session.admission.lock().await;
            if !queries::turn_accepted(
                &resources.store.database,
                caller.principal().user_id(),
                id,
                turn,
            )
            .await?
            {
                session
                    .turns
                    .lock()
                    .map_err(|_| anyhow::anyhow!("Voice audio unavailable."))?
                    .remove(&turn);
            }
            session.release(turn);
            session.snapshot()
        }
        Err(_) => {
            let mut tx = resources.store.database.write_transaction().await?;
            caller.verify_in_transaction(&mut tx).await?;
            let origin = caller.origin_fingerprint_in(&mut tx).await?;
            let record = queries::start_record(&mut tx, caller.principal().user_id(), id)
                .await?
                .ok_or_else(|| anyhow::anyhow!("Call was not accepted under this identity."))?;
            let view = match reconcile(record, &origin, None)? {
                CallStart::Accepted(view) => view,
                CallStart::Refused { message, .. } => anyhow::bail!(message),
            };
            caller.verify_in_transaction(&mut tx).await?;
            tx.commit().await?;
            Ok(view)
        }
    }
}
pub async fn end(
    resources: &RuntimeResources,
    caller: &AuthenticatedCaller,
    id: &str,
) -> anyhow::Result<CallView> {
    validate_id(id)?;
    anyhow::ensure!(
        caller.runtime_matches(resources),
        "Call belongs to another runtime."
    );
    let retained = sessions(resources)
        .get(id, caller.principal().user_id())
        .ok();
    if let Some(session) = &retained {
        session.authorize(caller).await?;
        session.close_all();
        // A stopped session, such as one whose open failed, is settled from its stored row below.
        if session.is_live() {
            session.finish(CallEndReason::HangUp).await?;
            return session.snapshot();
        }
    }
    // The original client can settle an accepted start whose media owner was
    // lost or never opened. This local write never reconnects or replays audio after restart.
    let mut tx = resources.store.database.write_transaction().await?;
    caller.verify_in_transaction(&mut tx).await?;
    let origin = caller.origin_fingerprint_in(&mut tx).await?;
    let record = queries::start_record(&mut tx, caller.principal().user_id(), id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("Call was not accepted under this identity."))?;
    anyhow::ensure!(
        record.origin_hash == origin,
        "Call belongs to its original session or device."
    );
    let mut view = match record.result {
        CallStart::Accepted(view) => view,
        CallStart::Refused { message, .. } => anyhow::bail!(message),
    };
    if matches!(view.state, CallState::Active | CallState::Unknown) {
        view.state = CallState::Ended;
        view.end_reason = Some(CallEndReason::HangUp);
        queries::hang_up_in(&mut tx, &view).await?;
    }
    caller.verify_in_transaction(&mut tx).await?;
    tx.commit().await?;
    if let Some(session) = &retained {
        session.settle(view.clone());
    }
    Ok(view)
}
pub struct Subscription {
    session: Arc<Session>,
    rx: tokio::sync::mpsc::Receiver<CallStreamEvent>,
    ended: bool,
}
impl Subscription {
    pub async fn next(&mut self) -> Option<CallStreamEvent> {
        loop {
            if self.ended {
                return None;
            }
            if self.session.caller.verify().await.is_err() {
                return Some(self.revoke().await);
            }
            match tokio::time::timeout(Duration::from_secs(1), self.rx.recv()).await {
                Ok(event) => {
                    // Revocation can commit while the receiver is waiting.
                    if matches!(event, Some(CallStreamEvent::Audio { .. }))
                        && self.session.caller.verify().await.is_err()
                    {
                        return Some(self.revoke().await);
                    }
                    if matches!(event, Some(CallStreamEvent::Ended { .. })) {
                        self.ended = true;
                    }
                    return event;
                }
                Err(_) if !self.session.is_live() => return None,
                Err(_) => {}
            }
        }
    }

    async fn revoke(&mut self) -> CallStreamEvent {
        let _ = self.session.finish(CallEndReason::AuthorityRevoked).await;
        self.ended = true;
        CallStreamEvent::Ended {
            reason: CallEndReason::AuthorityRevoked,
        }
    }
}
pub async fn subscribe(
    resources: &RuntimeResources,
    caller: &AuthenticatedCaller,
    id: &str,
) -> anyhow::Result<Subscription> {
    let session = authorized(resources, caller, id).await?;
    let rx = session.subscribe()?;
    Ok(Subscription {
        session,
        rx,
        ended: false,
    })
}
pub async fn recover(database: &Database) -> anyhow::Result<()> {
    queries::recover(database).await?;
    let mut tx = database.write_transaction().await?;
    for (call, turn, principal) in queries::pending_transcriptions(&mut tx).await? {
        let operation = format!("voice-asr-{}-{}", call, turn);
        let turn = u32::try_from(turn)?;
        let attempt =
            crate::storage::db::queries::providers::usage_reporting::recoverable_attempt_in(
                &mut tx, &principal, &operation,
            )
            .await?
            .and_then(|mut attempt| {
                let revision = attempt.revision;
                attempt.revision += 1;
                attempt.observed_at =
                    crate::providers::usage_reporting::now().max(attempt.observed_at);
                attempt.outcome = kanto_contracts::providers::usage::reporting::Outcome::Unknown;
                crate::providers::usage_reporting::validate_attempt(&attempt)
                    .ok()
                    .map(|()| (attempt, revision))
            });
        if let Some((attempt, revision)) = attempt {
            crate::providers::usage_reporting::UsageReporting::settle_attempt_in(
                &mut tx,
                &crate::providers::usage_reporting::AttemptObservation {
                    principal_id: principal,
                    attempt,
                },
                revision,
            )
            .await?;
        } else {
            tracing::warn!(call_id = %call, turn, "Closed a transcription without a usable usage attempt");
        }
        queries::settle_transcription(&mut tx, &call, turn, queries::TranscriptionOutcome::Unknown)
            .await?;
    }
    tx.commit().await
}

#[cfg(test)]
mod tests;
