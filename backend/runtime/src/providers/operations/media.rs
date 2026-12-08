//! Runtime media effect boundary. No scheduler, chat account fallback or replay.
//! Provider adapters own the requests; this module owns admission, settings,
//! inputs, outcomes and the saved operation record.
pub mod dictation;
pub(crate) mod dispatch;
pub mod foreground;
mod reporting;
pub(crate) mod video;
pub use crate::configuration::media_settings::Failure;
use crate::{
    attachments::{blob_store::BlobStore, service as attachments},
    configuration::network::{HttpDispatchEffect, HttpDispatchGuard},
    credentials::CredentialCustody,
    identity::caller::AuthenticatedCaller,
    identity::Principal,
    providers::{
        adapter::{MediaCall, PreparedRequest, ProviderAdapter},
        data::{AdapterClient, AdapterRequest},
        inference::{attempt::AttemptControl, network::AttemptDispatch},
    },
    storage::db::{
        queries::{media_remote_jobs as remote_queries, media_settings as queries},
        Database,
    },
};
use kanto_contracts::{
    media_settings::*,
    providers::{metadata::Model, operations::ProviderOperation, pools::ModelSelection},
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{future::Future, path::PathBuf, pin::Pin, sync::Arc, time::Duration};
use tokio::sync::OwnedMutexGuard;

/// A media request runs only on a discovered model that declares its operation.
pub fn capability(model: &Model, operation: ProviderOperation) -> Result<(), Failure> {
    if model.supports(operation) {
        Ok(())
    } else {
        Err(Failure::Unsupported)
    }
}

/// Media choices for every model that the user's accounts discovered with a media
/// operation, from any provider. Nothing is probed and no credential is read. Pool
/// aliases are not offered: a media run needs one concrete account and model.
pub async fn choices(database: &Database, principal: &Principal) -> Result<MediaChoices, Failure> {
    let mut partial = false;
    let mut choices = Vec::new();
    for provider in kanto_contracts::providers::inventory::all_providers() {
        let accounts = crate::providers::accounts::observation::owned_accounts(
            database,
            principal.user_id(),
            provider.id,
        )
        .await
        .map_err(|_| Failure::Forbidden)?;
        partial |= accounts.len() > 100;
        for account in accounts.into_iter().take(100) {
            // A paused account has no readable observation, so its models are listed
            // again after it is enabled.
            let Ok((_, observation)) = crate::providers::accounts::scoped::account_observation(
                database,
                principal.user_id(),
                provider.id,
                &account.id,
            )
            .await
            else {
                continue;
            };
            let listed = account_choices(
                provider.id,
                &account.method,
                &account.id,
                &account.label,
                account.credential_present,
                &observation.models,
            );
            if choices.len() + listed.len() > 1000 {
                partial = true;
                choices.extend(listed.into_iter().take(1000 - choices.len()));
                break;
            }
            choices.extend(listed);
        }
    }
    Ok(MediaChoices { choices, partial })
}

/// The media choices one account offers: each discovered model for each media kind it declares.
fn account_choices(
    provider_id: &str,
    method: &str,
    account_id: &str,
    account_label: &str,
    credential_present: bool,
    models: &[Model],
) -> Vec<MediaChoice> {
    let mut choices = Vec::new();
    for model in models {
        for kind in MediaKind::ALL {
            if !model.supports(kind.operation()) {
                continue;
            }
            choices.push(MediaChoice {
                kind,
                label: format!("{} / {account_label}", model.name),
                model_name: model.name.clone(),
                selection: ModelSelection::Direct {
                    provider_id: provider_id.into(),
                    account_id: account_id.into(),
                    model_id: model.id.clone(),
                    protocol: model.protocol,
                },
                supports_image_edit: kind == MediaKind::Image
                    && crate::providers::adapters::find_adapter(provider_id, method)
                        .is_some_and(|adapter| adapter.supports_image_edit()),
                available: credential_present,
                reason: (!credential_present).then(|| "Reconnect this account.".into()),
            });
        }
    }
    choices
}

/// Installation startup settles supervisor-loss states without dispatch/replay.
pub async fn recover_incomplete(database: &Database) -> anyhow::Result<()> {
    queries::recover(database).await
}

pub struct OutputFile {
    pub name: String,
    pub content_type: String,
    pub bytes: Vec<u8>,
    pub usage: MediaUsage,
}
pub(crate) fn reported_usage(raw: Option<&serde_json::Value>, kind: MediaKind) -> MediaUsage {
    let Some(raw) = raw.filter(|raw| raw.is_object()) else {
        return MediaUsage::default();
    };
    let number = |path: &str| {
        raw.pointer(path)
            .and_then(Value::as_u64)
            .filter(|n| *n <= crate::providers::usage_reporting::MAX_USAGE_TOKENS)
    };
    let details = if kind == MediaKind::Image {
        "/input_tokens_details"
    } else {
        "/input_token_details"
    };
    MediaUsage {
        input_tokens: number("/input_tokens"),
        output_tokens: number("/output_tokens"),
        total_tokens: number("/total_tokens"),
        input_text_tokens: number(&format!("{details}/text_tokens")),
        input_image_tokens: number(&format!("{details}/image_tokens")),
        input_audio_tokens: number(&format!("{details}/audio_tokens")),
        cached_input_tokens: number(&format!("{details}/cached_tokens")),
        cached_input_text_tokens: number(&format!("{details}/cached_tokens_details/text_tokens")),
        cached_input_image_tokens: number(&format!("{details}/cached_tokens_details/image_tokens")),
        cached_input_audio_tokens: number(&format!("{details}/cached_tokens_details/audio_tokens")),
        output_text_tokens: number("/output_token_details/text_tokens"),
        output_audio_tokens: number("/output_token_details/audio_tokens"),
        audio_duration_ms: None,
    }
}

/// The credential operation lock and the account's refresh lock, held from before
/// the credential is read until authentication and any saved rotation are done.
/// They are released before the request itself is sent, as for chat, so a long
/// provider request never blocks other credential operations.
#[derive(Default)]
pub struct RefreshLocks(std::sync::Mutex<Option<(OwnedMutexGuard<()>, OwnedMutexGuard<()>)>>);
impl RefreshLocks {
    pub(crate) fn held(operation: OwnedMutexGuard<()>, refresh: OwnedMutexGuard<()>) -> Self {
        Self(std::sync::Mutex::new(Some((operation, refresh))))
    }
    pub(crate) fn release(&self) {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
    }
}

/// Reads the saved upload consent at every send, after any wait for the locks, so
/// consent withdrawn while the call was queued still stops it. The caller's own
/// guard runs only once the consent is there. Only operations that send media the
/// user supplied need it; a prompt typed into a request is not user media.
struct UploadConsent {
    database: Database,
    principal: Principal,
    next: Arc<dyn HttpDispatchGuard>,
}
impl UploadConsent {
    async fn check(&self) -> anyhow::Result<()> {
        let saved = crate::configuration::media_settings::load(&self.database, &self.principal)
            .await
            .map_err(|error| anyhow::anyhow!("Media settings could not be read: {error}"))?;
        anyhow::ensure!(
            saved.settings.privacy.allow_provider_upload,
            "Sending your media to providers was turned off. Nothing was sent."
        );
        Ok(())
    }
}
impl HttpDispatchGuard for UploadConsent {
    fn authorize(&self) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + '_>> {
        Box::pin(async move {
            self.check().await?;
            self.next.authorize().await
        })
    }
    fn authorize_effect(
        &self,
        effect: HttpDispatchEffect,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + '_>> {
        Box::pin(async move {
            self.check().await?;
            self.next.authorize_effect(effect).await
        })
    }
    /// Read-only. Consent withdrawn during the wait for transport still stops the send.
    fn authorize_after_transport(
        &self,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + '_>> {
        Box::pin(async move {
            self.check().await?;
            self.next.authorize_after_transport().await
        })
    }
}

/// Authenticates a media request through the adapter's own `authenticate`, which
/// refreshes OAuth material when it has expired. Rotated material is saved by the
/// client's token callback. The caller adds the body and sends it.
pub(crate) async fn authorized_request(
    adapter: &dyn ProviderAdapter,
    call: MediaCall<'_>,
    endpoint: &str,
) -> Result<AdapterRequest, Failure> {
    authorized_request_with(adapter, call, reqwest::Method::POST, endpoint).await
}

/// `authorized_request` for any method. Polls and downloads are GETs and carry the
/// same credential headers.
pub(crate) async fn authorized_request_with(
    adapter: &dyn ProviderAdapter,
    call: MediaCall<'_>,
    method: reqwest::Method,
    endpoint: &str,
) -> Result<AdapterRequest, Failure> {
    // A token request has no timeout of its own, so authentication is bounded the
    // way chat bounds it. It is not cancelled otherwise: a refresh that already
    // ran must save its rotated credential.
    let authenticated = tokio::time::timeout(
        Duration::from_secs(15),
        adapter.authenticate(
            call.client,
            call.model,
            PreparedRequest {
                endpoint: endpoint.to_owned(),
                body: Value::Null,
            },
            call.credential,
        ),
    )
    .await;
    call.locks.release();
    let authenticated = authenticated
        .map_err(|_| Failure::Unavailable)?
        .map_err(|_| Failure::Unavailable)?;
    // The caller sets the content type and accept of its own request. Chat
    // streaming headers from the adapter must not leak into media requests.
    Ok(authenticated
        .headers
        .iter()
        .filter(|header| {
            !header.name.eq_ignore_ascii_case("content-type")
                && !header.name.eq_ignore_ascii_case("accept")
        })
        .fold(
            call.client
                .effect_request(method, authenticated.endpoint.as_str()),
            |request, header| request.header(&header.name, &header.value),
        ))
}
pub(crate) async fn bounded_response(
    request: AdapterRequest,
    limit: usize,
) -> Result<(Option<reqwest::header::HeaderValue>, Vec<u8>), Failure> {
    bounded_response_within(request, limit, Duration::from_secs(300)).await
}
/// `bounded_response` with the caller's own timeout, for a call a provider may take minutes
/// to answer. It is still one request: nothing is retried on a timeout or an error.
async fn bounded_response_within(
    request: AdapterRequest,
    limit: usize,
    timeout: Duration,
) -> Result<(Option<reqwest::header::HeaderValue>, Vec<u8>), Failure> {
    // Supplied transport must be configured by network owner with no automatic
    // effect retries/unsafe redirects. Never expose reqwest/remote-body errors.
    let response = request
        .timeout(timeout)
        .send()
        .await
        .map_err(|_| Failure::Unknown)?;
    let status = response.status();
    if !status.is_success() {
        return Err(match status.as_u16() {
            401 | 403 => Failure::Authentication,
            429 => Failure::RateLimited,
            400..=499 if status.as_u16() != 408 => Failure::Invalid,
            _ => Failure::Unknown,
        });
    }
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .cloned();
    let bytes = crate::providers::inference::network::read_bounded_bytes(response, limit, None)
        .await
        .map_err(|_| Failure::Unknown)?;
    Ok((content_type, bytes))
}
pub(crate) async fn json_response(
    request: AdapterRequest,
    limit: usize,
) -> Result<serde_json::Value, Failure> {
    let (_, bytes) = bounded_response(request, limit).await?;
    serde_json::from_slice(&bytes).map_err(|_| Failure::Unknown)
}
pub(crate) async fn json_response_within(
    request: AdapterRequest,
    limit: usize,
    timeout: Duration,
) -> Result<serde_json::Value, Failure> {
    let (_, bytes) = bounded_response_within(request, limit, timeout).await?;
    serde_json::from_slice(&bytes).map_err(|_| Failure::Unknown)
}

/// Image inputs are PNG, JPEG or WebP whose bytes match the declared type, within
/// Kanto's input bounds. Filenames and markup never establish the type.
pub(crate) fn image_input_dimensions(mime: &str, bytes: &[u8]) -> Result<(u32, u32), Failure> {
    let expected = match mime {
        "image/png" => image::ImageFormat::Png,
        "image/jpeg" => image::ImageFormat::Jpeg,
        "image/webp" => image::ImageFormat::WebP,
        _ => return Err(Failure::Unsupported),
    };
    if bytes.len() >= 50 * 1024 * 1024
        || image::guess_format(bytes).map_err(|_| Failure::Invalid)? != expected
    {
        return Err(Failure::Invalid);
    }
    let reader = image::ImageReader::with_format(std::io::Cursor::new(bytes), expected);
    let dimensions = reader.into_dimensions().map_err(|_| Failure::Invalid)?;
    if dimensions.0 == 0 || dimensions.1 == 0 || dimensions.0 > 4096 || dimensions.1 > 4096 {
        return Err(Failure::Unsupported);
    }
    Ok(dimensions)
}

/// A generated image is decoded once within Kanto's bounds.
pub(crate) fn decode_generated_image(
    bytes: &[u8],
    format: image::ImageFormat,
) -> Result<image::DynamicImage, Failure> {
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(bytes), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    reader.decode().map_err(|_| Failure::Unknown)
}

/// The OpenAI API path: a generated image must decode, and an explicit size must
/// be the size that was decoded.
pub(crate) fn check_generated_image(
    bytes: &[u8],
    format: image::ImageFormat,
    size: &str,
) -> Result<(), Failure> {
    let decoded = decode_generated_image(bytes, format)?;
    if size != "auto" && size != format!("{}x{}", decoded.width(), decoded.height()) {
        return Err(Failure::Unknown);
    }
    Ok(())
}

/// Audio inputs Kanto accepts for transcription, mapped to the file extension a
/// provider expects.
pub(crate) fn audio_input_format(mime: &str) -> Result<&'static str, Failure> {
    match mime {
        "audio/wav" | "audio/x-wav" => Ok("wav"),
        "audio/mpeg" => Ok("mp3"),
        "audio/mp4" => Ok("m4a"),
        "video/mp4" => Ok("mp4"),
        "audio/ogg" => Ok("ogg"),
        "audio/flac" => Ok("flac"),
        "audio/webm" | "video/webm" => Ok("webm"),
        _ => Err(Failure::Unsupported),
    }
}

#[derive(Clone)]
pub struct MediaEffects {
    database: Database,
    custody: CredentialCustody,
    blobs: BlobStore,
    data_dir: PathBuf,
}
impl MediaEffects {
    pub fn new(
        database: Database,
        custody: CredentialCustody,
        blobs: BlobStore,
        data_dir: PathBuf,
    ) -> Self {
        Self {
            database,
            custody,
            blobs,
            data_dir,
        }
    }
    pub async fn inspect(
        &self,
        principal: &Principal,
        id: &str,
    ) -> Result<MediaOperationView, Failure> {
        let operation = self.find_record(principal, id).await?.ok_or_else(|| {
            if id.starts_with("media-") {
                Failure::NotAccepted
            } else {
                Failure::Forbidden
            }
        })?;
        Ok(operation.view)
    }
    /// Asks a foreground operation to stop before its next provider send. The lookup
    /// authorizes only the caller's own operation. A cancel that arrives before the
    /// operation is journaled is kept for its admission, which cancels it before any
    /// send. The caller is told it was not accepted yet. A request already sent keeps
    /// its real outcome, and a remote job is not stopped by this call.
    pub async fn cancel(
        &self,
        caller: &AuthenticatedCaller,
        id: &str,
    ) -> Result<MediaOperationView, Failure> {
        if !id.starts_with("media-") || !crate::configuration::media_settings::valid_id(id) {
            return Err(Failure::Invalid);
        }
        let principal = caller.principal();
        caller
            .require_resources(&self.database, principal.user_id(), &self.custody)
            .map_err(|_| Failure::Forbidden)?;
        let mut tx = self
            .database
            .write_transaction()
            .await
            .map_err(|_| Failure::Unavailable)?;
        caller
            .verify_in_transaction(&mut tx)
            .await
            .map_err(|_| Failure::Forbidden)?;
        queries::authorize(&mut tx, principal.user_id(), None)
            .await
            .map_err(|_| Failure::Forbidden)?;
        caller
            .verify_in_transaction(&mut tx)
            .await
            .map_err(|_| Failure::Forbidden)?;
        match queries::operation(&mut tx, principal.user_id(), id)
            .await
            .map_err(|_| Failure::Unavailable)?
        {
            Some(operation) => {
                queries::authorize(&mut tx, principal.user_id(), Some(&operation.project))
                    .await
                    .map_err(|_| Failure::Forbidden)?;
                queries::request_cancel(&mut tx, principal.user_id(), id, now()?)
                    .await
                    .map_err(|_| Failure::Unavailable)?;
            }
            None => {
                if !queries::record_pending_cancel(&mut tx, principal.user_id(), id, now()?)
                    .await
                    .map_err(|_| Failure::Unavailable)?
                {
                    return Err(Failure::Unavailable);
                }
                tx.commit().await.map_err(|_| Failure::Unavailable)?;
                return Err(Failure::NotAccepted);
            }
        }
        tx.commit().await.map_err(|_| Failure::Unavailable)?;
        self.inspect(principal, id).await
    }
    pub async fn transcript(
        &self,
        principal: &Principal,
        id: &str,
    ) -> Result<TranscriptionResult, Failure> {
        self.record(principal, id)
            .await?
            .transcript
            .ok_or(Failure::Unavailable)
    }
    async fn record(&self, principal: &Principal, id: &str) -> Result<queries::Operation, Failure> {
        self.find_record(principal, id)
            .await?
            .ok_or(Failure::Forbidden)
    }
    async fn find_record(
        &self,
        principal: &Principal,
        id: &str,
    ) -> Result<Option<queries::Operation>, Failure> {
        if !crate::configuration::media_settings::valid_id(id) {
            return Err(Failure::Invalid);
        }
        let mut tx = self
            .database
            .transaction()
            .await
            .map_err(|_| Failure::Unavailable)?;
        queries::authorize(&mut tx, principal.user_id(), None)
            .await
            .map_err(|_| Failure::Forbidden)?;
        let operation = queries::operation(&mut tx, principal.user_id(), id)
            .await
            .map_err(|_| Failure::Unavailable)?;
        if let Some(operation) = &operation {
            queries::authorize(&mut tx, principal.user_id(), Some(&operation.project))
                .await
                .map_err(|_| Failure::Forbidden)?;
        }
        Ok(operation)
    }
    /// Existing run/tool admission invokes AFTER reserving its accepted budgets.
    /// `concrete` is selected by the existing pool owner, not accepted from ingress.
    /// Public selection, revision, exact account/model and input custody are checked
    /// here again, then journaled before credentials or network are touched.
    /// `source_run` is the run whose tool call asked for this operation, captured by the
    /// runtime. It never comes from the intent. Only a run admits without a caller: a
    /// foreground request must use `admit_foreground`, which captures its proof.
    pub(crate) async fn admit(
        &self,
        principal: &Principal,
        intent: MediaIntent,
        concrete: ModelSelection,
        source_run: Option<String>,
    ) -> Result<AdmittedMedia, Failure> {
        let Some(run) = source_run.as_deref() else {
            return Err(Failure::Forbidden);
        };
        self.admit_with(principal, intent, concrete, Proof::Run(run))
            .await
    }
    /// Foreground admission. The caller's original proof is captured in the acceptance
    /// writer, then checked again before every send, poll and import.
    pub(crate) async fn admit_foreground(
        &self,
        caller: &AuthenticatedCaller,
        intent: MediaIntent,
        concrete: ModelSelection,
    ) -> Result<AdmittedMedia, Failure> {
        self.admit_with(
            caller.principal(),
            intent,
            concrete,
            Proof::Foreground(caller),
        )
        .await
    }
    async fn admit_with(
        &self,
        principal: &Principal,
        intent: MediaIntent,
        concrete: ModelSelection,
        proof: Proof<'_>,
    ) -> Result<AdmittedMedia, Failure> {
        if !crate::configuration::media_settings::valid_id(&intent.operation_id)
            || !valid_target(&intent)
        {
            return Err(Failure::Invalid);
        }
        let saved = crate::configuration::media_settings::load(&self.database, principal).await?;
        if saved.revision != intent.settings_revision {
            return Err(Failure::Conflict);
        }
        if sends_user_media(&intent.body) && !saved.settings.privacy.allow_provider_upload {
            return Err(Failure::Forbidden);
        }
        let selection = intent
            .selection
            .clone()
            .or_else(|| saved.settings.selections.get(intent.body.kind()).clone())
            .ok_or(Failure::Invalid)?;
        let ModelSelection::Direct {
            provider_id,
            account_id,
            model_id,
            protocol,
        } = &concrete
        else {
            return Err(Failure::Invalid);
        };
        if matches!(&selection, ModelSelection::Direct { .. }) && selection != concrete {
            return Err(Failure::Conflict);
        }
        if let ModelSelection::PoolAlias {
            pool_id,
            alias_id,
            revision,
        } = &selection
        {
            let pool = crate::providers::pools::load(&self.database, principal.user_id(), pool_id)
                .await
                .map_err(|_| Failure::Forbidden)?;
            if pool.revision != *revision || pool.retired || pool.configuration.paused {
                return Err(Failure::Conflict);
            }
            let alias = pool
                .configuration
                .aliases
                .iter()
                .find(|a| a.id.as_ref() == Some(alias_id))
                .ok_or(Failure::Conflict)?;
            if alias.requirements.operation != intent.body.kind().operation()
                || !pool.configuration.members.iter().any(|m| {
                    m.enabled && m.provider_id == *provider_id && m.account_id == *account_id
                })
                || !alias.targets.iter().any(|t| {
                    t.enabled
                        && t.provider_id == *provider_id
                        && t.account_id == *account_id
                        && t.model_id == *model_id
                        && t.protocol == *protocol
                })
            {
                return Err(Failure::Forbidden);
            }
        }
        self.authorize_account(principal, provider_id, account_id)
            .await?;
        let (_, observation) = crate::providers::accounts::scoped::account_observation(
            &self.database,
            principal.user_id(),
            provider_id,
            account_id,
        )
        .await
        .map_err(|_| Failure::Unavailable)?;
        let model = observation
            .models
            .iter()
            .find(|m| m.id == *model_id && m.protocol == *protocol)
            .ok_or(Failure::Unsupported)?;
        capability(model, intent.body.kind().operation())?;
        if let MediaBody::Transcription { options, .. } = &intent.body {
            crate::configuration::media_settings::validate_transcription_model(
                provider_id,
                model_id,
                options,
            )?;
        }
        if matches!(&intent.body, MediaBody::ImageEdit { .. })
            && !crate::providers::adapters::account_adapter(
                &self.database,
                provider_id,
                Some(account_id),
            )
            .await
            .is_ok_and(|adapter| adapter.supports_image_edit())
        {
            return Err(Failure::Unsupported);
        }
        validate_body(&intent.body)?;
        let model_revision = observation.model_revision;
        // A repeated operation id is refused before a folder is prepared for it. The writer
        // below checks it again, since that check is the one that decides.
        let mut read = self
            .database
            .transaction()
            .await
            .map_err(|_| Failure::Unavailable)?;
        let repeated = queries::operation(&mut read, principal.user_id(), &intent.operation_id)
            .await
            .map_err(|_| Failure::Unavailable)?
            .is_some();
        read.rollback().await.map_err(|_| Failure::Unavailable)?;
        if repeated {
            return Err(Failure::Conflict);
        }
        // The folder is resolved before any writer, and the inputs are checked in it.
        let (project_id, new_scratch) = self.prepared_project(principal, &intent).await?;
        let result = self
            .accept_in_project(
                principal,
                intent,
                selection,
                concrete,
                model_revision,
                proof,
                &project_id,
            )
            .await;
        if new_scratch && result.is_err() {
            if crate::projects::scratch::remove_unused(&self.database, principal, &project_id)
                .await
                .is_err()
            {
                tracing::warn!("Could not remove the unused media workspace.");
            }
        }
        result
    }

    #[allow(clippy::too_many_arguments)]
    async fn accept_in_project(
        &self,
        principal: &Principal,
        intent: MediaIntent,
        selection: ModelSelection,
        concrete: ModelSelection,
        model_revision: i64,
        proof: Proof<'_>,
        project_id: &str,
    ) -> Result<AdmittedMedia, Failure> {
        let ModelSelection::Direct {
            provider_id,
            account_id,
            model_id,
            ..
        } = &concrete
        else {
            return Err(Failure::Invalid);
        };
        attachments::authorize(&self.database, principal, project_id)
            .await
            .map_err(|_| Failure::Forbidden)?;
        for input in body_inputs(&intent.body) {
            let attachment =
                attachments::scoped(&self.database, principal, project_id, &input.attachment_id)
                    .await
                    .map_err(|_| Failure::Forbidden)?;
            if attachment.retired
                || attachment.sha256 != input.sha256
                || attachment.file.size > input_limit(&intent.body) as u64
            {
                return Err(Failure::Conflict);
            }
            if matches!(&intent.body, MediaBody::Transcription { .. }) {
                audio_input_format(&attachment.file.content_type)?;
            } else if !["image/png", "image/jpeg", "image/webp"]
                .contains(&attachment.file.content_type.as_str())
            {
                return Err(Failure::Unsupported);
            }
        }
        let kind = intent.body.kind();
        let mut tx = self
            .database
            .write_transaction()
            .await
            .map_err(|_| Failure::Unavailable)?;
        // The operation id is reconciled first, so a repeated request materializes nothing:
        // no chat, no folder tie and no proof.
        if queries::operation(&mut tx, principal.user_id(), &intent.operation_id)
            .await
            .map_err(|_| Failure::Unavailable)?
            .is_some()
        {
            return Err(Failure::Conflict);
        }
        queries::authorize(&mut tx, principal.user_id(), Some(project_id))
            .await
            .map_err(|_| Failure::Forbidden)?;
        // Writer-bound revision check prevents A-B-A settings edits from being admitted.
        if queries::load(&mut tx, principal.user_id())
            .await
            .map_err(|_| Failure::Unavailable)?
            .revision
            != intent.settings_revision
        {
            return Err(Failure::Conflict);
        }
        let chat_id =
            resolve_chat(&mut tx, principal.user_id(), &intent, project_id, proof).await?;
        // A scratch folder is tied to its chat in this writer. If another folder is already
        // tied, another admission won, so this one is refused and must be sent again.
        if intent.project_id.is_none() {
            let chat = chat_id.ok_or(Failure::Invalid)?;
            let tied = crate::storage::db::queries::conversations::chat_tools::attach_scratch(
                &mut tx, project_id, chat,
            )
            .await
            .map_err(|_| Failure::Unavailable)?;
            if tied != project_id {
                return Err(Failure::Conflict);
            }
        }
        let view = MediaOperationView {
            operation_id: intent.operation_id.clone(),
            revision: 1,
            kind,
            state: MediaState::Accepted,
            attachments: vec![],
            explanation: None,
            usage: Default::default(),
            selection,
            provider_id: provider_id.clone(),
            account_id: account_id.clone(),
            model_id: model_id.clone(),
            project_id: project_id.to_owned(),
            chat_id,
        };
        if !queries::accept(&mut tx, principal.user_id(), project_id, &view, now()?)
            .await
            .map_err(|_| Failure::Unavailable)?
        {
            return Err(Failure::Conflict);
        }
        reporting::admit(
            &mut tx,
            principal.user_id(),
            &view,
            &concrete,
            match proof {
                Proof::Run(run) => Some(run),
                Proof::Foreground(_) => None,
            },
        )
        .await
        .map_err(|_| Failure::Unavailable)?;
        // The proof is written with the acceptance it belongs to. A run's proof is the
        // run's own accepted authority; a foreground proof is the caller's exact epochs.
        match proof {
            Proof::Run(run) => {
                crate::storage::db::queries::runs::original_authority::require_current_run_in(
                    &mut tx, run,
                )
                .await
                .map_err(|_| Failure::Forbidden)?;
                remote_queries::insert_run_proof(
                    &mut tx,
                    &intent.operation_id,
                    principal.user_id(),
                    run,
                    chat_id,
                )
                .await
                .map_err(|_| Failure::Unavailable)?;
            }
            Proof::Foreground(caller) => {
                caller
                    .require_resources(&self.database, principal.user_id(), &self.custody)
                    .map_err(|_| Failure::Forbidden)?;
                let capture = caller
                    .capture_original_in(&mut tx)
                    .await
                    .map_err(|_| Failure::Forbidden)?;
                remote_queries::insert_foreground_proof(
                    &mut tx,
                    &intent.operation_id,
                    chat_id,
                    &capture,
                )
                .await
                .map_err(|_| Failure::Unavailable)?;
            }
        }
        // A cancel that arrived before this admission is applied in the same writer, so
        // the operation is journaled as cancelled and nothing is sent for it.
        if queries::take_pending_cancel(&mut tx, principal.user_id(), &intent.operation_id)
            .await
            .map_err(|_| Failure::Unavailable)?
        {
            queries::request_cancel(&mut tx, principal.user_id(), &intent.operation_id, now()?)
                .await
                .map_err(|_| Failure::Unavailable)?;
        }
        tx.commit().await.map_err(|_| Failure::Unavailable)?;
        Ok(AdmittedMedia {
            intent,
            view,
            concrete,
            model_revision,
            principal: principal.user_id().into(),
            source_run: match proof {
                Proof::Run(run) => Some(run.to_owned()),
                Proof::Foreground(_) => None,
            },
        })
    }
    /// The folder that holds this operation's inputs and output. An explicit project is
    /// used as given. Without one, the chat's scratch folder is used. It is made here,
    /// outside every writer, and tied to the chat when the acceptance commits.
    async fn prepared_project(
        &self,
        principal: &Principal,
        intent: &MediaIntent,
    ) -> Result<(String, bool), Failure> {
        if let Some(project) = &intent.project_id {
            return Ok((project.clone(), false));
        }
        if !principal.is_admin() {
            return Err(Failure::Forbidden);
        }
        let chat = intent.chat_id.ok_or(Failure::Invalid)?;
        if chat > 0 {
            // A chat that cannot take a scratch folder is refused before one is made.
            let mut tx = self
                .database
                .transaction()
                .await
                .map_err(|_| Failure::Unavailable)?;
            let unbound =
                crate::storage::db::queries::conversations::chat_tools::unbound_chat(&mut tx, chat)
                    .await
                    .map_err(|_| Failure::Unavailable)?;
            tx.rollback().await.map_err(|_| Failure::Unavailable)?;
            if !unbound {
                return Err(Failure::Forbidden);
            }
            if let Some(project) =
                crate::storage::db::queries::conversations::chat_tools::scratch_workspace(
                    &self.database,
                    chat,
                )
                .await
                .map_err(|_| Failure::Unavailable)?
            {
                return Ok((project, false));
            }
        }
        let project =
            crate::projects::scratch::chat_folder(&self.database, &self.data_dir, principal, 0)
                .await
                .map_err(|_| Failure::Unavailable)?;
        Ok((project, true))
    }
    async fn authorize_account(
        &self,
        principal: &Principal,
        provider: &str,
        account: &str,
    ) -> Result<(), Failure> {
        let account = crate::providers::accounts::scoped::own_account(
            &self.database,
            principal.user_id(),
            provider,
            account,
        )
        .await
        .map_err(|_| Failure::Forbidden)?;
        if !account.enabled || !account.credential_present {
            return Err(Failure::Forbidden);
        }
        Ok(())
    }
    async fn settle(
        &self,
        principal: &Principal,
        view: &mut MediaOperationView,
        state: MediaState,
        transcript: Option<&TranscriptionResult>,
    ) -> Result<(), Failure> {
        // Settlement preserves actual outcome even after revocation; visibility/effects
        // still recheck authority. Only the captured principal + revision can settle.
        write_state(
            &self.database,
            principal.user_id(),
            view,
            state,
            transcript,
            false,
        )
        .await
    }
    /// Close an interrupted operation without requiring permission for a new effect.
    pub(crate) async fn close_open(
        &self,
        principal: &Principal,
        operation_id: &str,
    ) -> Result<MediaOperationView, Failure> {
        let mut tx = self
            .database
            .transaction()
            .await
            .map_err(|_| Failure::Unavailable)?;
        let mut current = queries::operation(&mut tx, principal.user_id(), operation_id)
            .await
            .map_err(|_| Failure::Unavailable)?
            .ok_or(Failure::NotAccepted)?
            .view;
        tx.rollback().await.map_err(|_| Failure::Unavailable)?;
        let (state, reason) = match current.state {
            MediaState::Accepted => (
                MediaState::FailedBeforeDispatch,
                "The operation stopped before it was sent. Nothing was sent.",
            ),
            MediaState::Dispatching | MediaState::Importing => (
                MediaState::OutcomeUnknown,
                "The operation stopped before its outcome was confirmed. It was not retried.",
            ),
            _ => return Ok(current),
        };
        current.explanation = Some(reason.into());
        self.settle(principal, &mut current, state, None).await?;
        Ok(current)
    }

    /// A transition that sends, polls or saves a result. The original proof is checked
    /// in the same writer, so a revoked sign-in or removed account stops the next effect.
    async fn advance(
        &self,
        principal: &Principal,
        view: &mut MediaOperationView,
        state: MediaState,
    ) -> Result<(), Failure> {
        write_state(&self.database, principal.user_id(), view, state, None, true).await
    }
    /// Supplied configured transport; SAME AttemptControl as normal provider effects.
    /// Parent rechecks existing grants/work cancellation/pool reservations immediately
    /// before this call, and settles usage/reservation from the actual returned state.
    /// `effect_guard` is the caller's own effect authority. It is checked again before
    /// every provider send, token refreshes included, together with the cancel state
    /// and the upload consent saved at that moment.
    pub(crate) async fn execute(
        &self,
        principal: &Principal,
        admitted: AdmittedMedia,
        transport: &crate::configuration::network::CapturedHttpClient,
        control: Arc<AttemptControl>,
        effect_guard: Arc<dyn HttpDispatchGuard>,
        reservation: Option<&dispatch::Reservation>,
    ) -> Result<MediaOperationView, Failure> {
        if admitted.principal != principal.user_id() {
            return Err(Failure::Forbidden);
        }
        let mut view = admitted.view;
        // The folder and chat that admission resolved, not what the request named.
        let project_id = view.project_id.clone();
        let chat_id = view.chat_id;
        let current_settings =
            crate::configuration::media_settings::load(&self.database, principal).await?;
        if sends_user_media(&admitted.intent.body)
            && !current_settings.settings.privacy.allow_provider_upload
        {
            self.settle(
                principal,
                &mut view,
                MediaState::CancelledBeforeDispatch,
                None,
            )
            .await?;
            return Ok(view);
        }
        let record = self.record(principal, &view.operation_id).await?;
        if record.view != view {
            return Err(Failure::Conflict);
        }
        if control.is_cancelled() {
            self.settle(
                principal,
                &mut view,
                MediaState::CancelledBeforeDispatch,
                None,
            )
            .await?;
            return Ok(view);
        }
        self.authorize_account(principal, &view.provider_id, &view.account_id)
            .await?;
        // Verify exact media access separately from input/output vision metadata.
        let (_, observation) = crate::providers::accounts::scoped::account_observation(
            &self.database,
            principal.user_id(),
            &view.provider_id,
            &view.account_id,
        )
        .await
        .map_err(|_| Failure::Unavailable)?;
        let ModelSelection::Direct { protocol, .. } = &admitted.concrete else {
            return Err(Failure::Invalid);
        };
        if observation.model_revision != admitted.model_revision {
            return Err(Failure::Conflict);
        }
        let model = observation
            .models
            .iter()
            .find(|m| m.id == view.model_id && m.protocol == *protocol)
            .ok_or(Failure::Conflict)?;
        capability(model, admitted.intent.body.kind().operation())?;
        if let ModelSelection::PoolAlias {
            pool_id, revision, ..
        } = &view.selection
        {
            let pool = crate::providers::pools::load(&self.database, principal.user_id(), pool_id)
                .await
                .map_err(|_| Failure::Forbidden)?;
            if pool.revision != *revision || pool.retired || pool.configuration.paused {
                return Err(Failure::Conflict);
            }
        }
        let mut input_bytes = Vec::new();
        for input in body_inputs(&admitted.intent.body) {
            input_bytes.push(
                self.read_input(
                    principal,
                    &project_id,
                    input,
                    input_limit(&admitted.intent.body),
                )
                .await?,
            );
        }
        if matches!(&admitted.intent.body, MediaBody::Video { .. }) {
            for (mime, bytes) in &input_bytes {
                image_input_dimensions(mime, bytes)?;
            }
        }
        // Existing custody file/operation lock, never a new credential store. The
        // account's refresh lock is taken with it, as for chat, because
        // authentication may refresh and save this account's credential.
        let Some(locks) = self.lock_refresh(principal, &mut view, &control).await? else {
            return Ok(view);
        };
        let credential = crate::credentials::service::credential(
            &self.database,
            self.custody.store(),
            &view.account_id,
        )
        .await
        .map_err(|_| Failure::Unavailable)?
        .ok_or(Failure::Forbidden)?;
        self.authorize_account(principal, &view.provider_id, &view.account_id)
            .await?;
        // Early refusal before dispatch state is recorded. Every send rechecks the
        // captured authority at its own last boundary, after the transition wait.
        transport
            .for_dispatch(now()?)
            .await
            .map_err(|_| Failure::Forbidden)?;
        self.advance(principal, &mut view, MediaState::Dispatching)
            .await?;
        let adapter = crate::providers::adapters::account_adapter(
            &self.database,
            &view.provider_id,
            Some(&view.account_id),
        )
        .await
        .map_err(|_| Failure::Unsupported)?;
        // Every send first passes the saved upload consent, the caller's effect
        // authority and the cancel state, as for chat, and only then counts as
        // started. Token rotation during an OAuth refresh is saved by the callback
        // before the media request continues.
        let effect: Arc<dyn HttpDispatchGuard> = if sends_user_media(&admitted.intent.body) {
            Arc::new(UploadConsent {
                database: self.database.clone(),
                principal: principal.clone(),
                next: effect_guard,
            })
        } else {
            effect_guard
        };
        let dispatch: Arc<dyn HttpDispatchGuard> = Arc::new(AttemptDispatch {
            control: control.clone(),
            effect,
        });
        let client =
            AdapterClient::from_captured(transport.clone(), self.database.clone(), adapter)
                .with_dispatch_guard(dispatch)
                .with_token_received(crate::credentials::service::rotation_callback(
                    &self.database,
                    self.custody.store(),
                    Some(view.account_id.as_str()),
                ));
        let call = MediaCall {
            client: &client,
            model,
            credential: &credential,
            locks: &locks,
        };
        enum Received {
            File(OutputFile),
            Transcript((TranscriptionResult, MediaUsage)),
            /// A video job the provider acknowledged. It is followed, not settled here.
            Remote(video::VideoJob),
        }
        let effect = async {
            match &admitted.intent.body {
                MediaBody::Image { prompt, options } => adapter
                    .generate_image(call, prompt, options)
                    .await
                    .map(Received::File),
                MediaBody::ImageEdit {
                    prompt,
                    mask,
                    options,
                    ..
                } => {
                    let (mime, bytes) = input_bytes.first().ok_or(Failure::Invalid)?;
                    let mask = if mask.is_some() {
                        let (mime, bytes) = input_bytes.get(1).ok_or(Failure::Invalid)?;
                        Some((mime.as_str(), bytes.as_slice()))
                    } else {
                        None
                    };
                    adapter
                        .edit_image(
                            call,
                            prompt,
                            (mime.as_str(), bytes.as_slice()),
                            mask,
                            options,
                        )
                        .await
                        .map(Received::File)
                }
                MediaBody::Speech { text, options } => {
                    adapter.speak(call, text, options).await.map(Received::File)
                }
                MediaBody::Transcription { options, .. } => {
                    let (mime, bytes) = input_bytes.first().ok_or(Failure::Invalid)?;
                    adapter
                        .transcribe(call, mime, bytes, options)
                        .await
                        .map(Received::Transcript)
                }
                MediaBody::Video {
                    prompt,
                    reference,
                    options,
                } => {
                    let reference = match reference {
                        Some(_) => {
                            let (mime, bytes) = input_bytes.first().ok_or(Failure::Invalid)?;
                            Some((mime.as_str(), bytes.as_slice()))
                        }
                        None => None,
                    };
                    adapter
                        .submit_video(call, prompt, options, reference)
                        .await
                        .map(Received::Remote)
                }
            }
        };
        // Nothing races the adapter: a refresh that ran must save its rotated
        // credential, and a request that was sent settles from its real outcome.
        // A cancel is honoured at the next send, which is refused. Authentication and
        // the request each have a timeout.
        let result = effect.await;
        locks.release();
        match result {
            Ok(Received::File(file)) => {
                self.import(
                    principal,
                    &project_id,
                    chat_id,
                    admitted.source_run.as_deref(),
                    &mut view,
                    file,
                )
                .await?
            }
            Ok(Received::Transcript((result, usage))) => {
                view.usage = usage;
                self.settle(principal, &mut view, MediaState::Completed, Some(&result))
                    .await?;
            }
            Ok(Received::Remote(job)) => {
                self.acknowledge_remote(principal, &mut view, job, reservation)
                    .await?;
            }
            Err(error) => {
                // A send counts as started only after it passed its dispatch check, so
                // an error before any send means nothing left the process.
                let state = if matches!(
                    error,
                    Failure::Invalid
                        | Failure::Unsupported
                        | Failure::Authentication
                        | Failure::RateLimited
                ) {
                    MediaState::Failed
                } else if control.send_started() {
                    MediaState::OutcomeUnknown
                } else {
                    MediaState::CancelledBeforeDispatch
                };
                if state != MediaState::CancelledBeforeDispatch {
                    view.explanation = Some(error.to_string());
                }
                self.settle(principal, &mut view, state, None).await?;
            }
        }
        Ok(view)
    }
    /// Chat's locks in chat's order: the credential operation lock, waited for until
    /// the attempt is cancelled, then the account's refresh lock, which is refused
    /// instead of waited for. When either is not obtained nothing is sent: the
    /// operation is settled here and `None` is returned.
    async fn lock_refresh(
        &self,
        principal: &Principal,
        view: &mut MediaOperationView,
        control: &AttemptControl,
    ) -> Result<Option<RefreshLocks>, Failure> {
        let operation = tokio::select! {
            biased;
            _ = control.cancelled() => None,
            guard = Arc::clone(self.custody.operations()).lock_owned() => Some(guard),
        };
        let Some(operation) = operation.filter(|_| !control.is_cancelled()) else {
            self.settle(principal, view, MediaState::CancelledBeforeDispatch, None)
                .await?;
            return Ok(None);
        };
        let Ok(refresh) = self.custody.try_lock_account(&view.account_id) else {
            view.explanation = Some(
                "Another credential operation on this account is in progress. Nothing was sent."
                    .into(),
            );
            self.settle(principal, view, MediaState::FailedBeforeDispatch, None)
                .await?;
            return Ok(None);
        };
        Ok(Some(RefreshLocks(std::sync::Mutex::new(Some((
            operation, refresh,
        ))))))
    }
    async fn read_input(
        &self,
        principal: &Principal,
        project: &str,
        input: &MediaInput,
        limit: usize,
    ) -> Result<(String, Vec<u8>), Failure> {
        let _permit = attachments::WORKERS
            .acquire()
            .await
            .map_err(|_| Failure::Unavailable)?;
        let attachment =
            attachments::scoped(&self.database, principal, project, &input.attachment_id)
                .await
                .map_err(|_| Failure::Forbidden)?;
        if attachment.sha256 != input.sha256
            || attachment.retired
            || attachment.file.size > limit as u64
        {
            return Err(Failure::Conflict);
        }
        let bytes = attachments::read_payload(
            &self.database,
            &self.data_dir,
            &self.blobs,
            &attachment,
            limit,
        )
        .await
        .map_err(|_| Failure::Unavailable)?;
        if bytes.len() as u64 != attachment.file.size
            || data_encoding::HEXLOWER.encode(&Sha256::digest(&bytes)) != input.sha256
        {
            return Err(Failure::Conflict);
        }
        Ok((attachment.file.content_type, bytes))
    }
    async fn import(
        &self,
        principal: &Principal,
        project: &str,
        chat: Option<i64>,
        source_run: Option<&str>,
        view: &mut MediaOperationView,
        file: OutputFile,
    ) -> Result<(), Failure> {
        // A video's usage is journaled when it is acknowledged, and its download reports
        // none. Only usage the output itself reports replaces what the operation holds.
        if file.usage != MediaUsage::default() {
            view.usage = file.usage.clone();
        }
        self.advance(principal, view, MediaState::Importing).await?;
        // Validation, compression and blob storage wait outside every writer. Only
        // `publish_output` makes the output visible, and it reads the original proof itself.
        let staged = attachments::stage_bytes(
            &self.database,
            &self.data_dir,
            &self.blobs,
            principal,
            kanto_contracts::attachments::UploadStart {
                project_directory_id: project.into(),
                chat_id: chat,
                name: file.name,
                content_type: file.content_type,
                size: file.bytes.len() as u64,
            },
            move || Ok(file.bytes),
        )
        .await;
        let outcome = match staged {
            Ok(staged) => {
                self.publish_output(principal, project, source_run, view, staged)
                    .await
            }
            Err(_) => Err(Failure::Unavailable),
        };
        match outcome {
            Ok(()) => Ok(()),
            Err(Failure::Forbidden) => {
                view.explanation = Some(
                    "Your access changed before the result was saved. It was not saved.".into(),
                );
                self.settle(principal, view, MediaState::OutcomeUnknown, None)
                    .await
            }
            Err(_) => {
                view.explanation=Some("The result arrived, but we couldn't confirm it was saved. Check Saved before trying again. The request wasn't repeated.".into());
                self.settle(principal, view, MediaState::OutcomeUnknown, None)
                    .await
            }
        }
    }
    /// Makes the staged output visible and settles the operation Completed in one writer.
    /// The original proof and the project grant are read there, so a revoked origin
    /// publishes nothing and the operation is not completed.
    async fn publish_output(
        &self,
        principal: &Principal,
        project: &str,
        source_run: Option<&str>,
        view: &mut MediaOperationView,
        staged: attachments::Prepared,
    ) -> Result<(), Failure> {
        let expected = view.revision;
        let mut next = view.clone();
        next.revision = expected.checked_add(1).ok_or(Failure::Conflict)?;
        next.state = MediaState::Completed;
        next.attachments.push(staged.attachment.file.clone());
        let at = now()?;
        let mut tx = self
            .database
            .write_transaction()
            .await
            .map_err(|_| Failure::Unavailable)?;
        let held =
            remote_queries::proof_for_result(&mut tx, principal.user_id(), &next.operation_id)
                .await
                .map_err(|_| Failure::Unavailable)?
                && queries::authorize(&mut tx, principal.user_id(), Some(project))
                    .await
                    .is_ok();
        if !held {
            return Err(Failure::Forbidden);
        }
        attachments::insert_prepared_in(&mut tx, principal.user_id(), &staged, source_run)
            .await
            .map_err(|_| Failure::Unavailable)?;
        if !queries::transition(&mut tx, principal.user_id(), &next, expected, None, at)
            .await
            .map_err(|_| Failure::Unavailable)?
        {
            return Err(Failure::Conflict);
        }
        reporting::settle(&mut tx, principal.user_id(), &next, MediaState::Completed)
            .await
            .map_err(|_| Failure::Unavailable)?;
        tx.commit().await.map_err(|_| Failure::Unavailable)?;
        *view = next;
        Ok(())
    }
}
/// An explicit project must be a valid id and may name only an existing chat (n > 0), since
/// a new chat starts with no project. Without a project the chat is named: 0 for a new one,
/// or an existing chat that is checked in the writer.
fn valid_target(intent: &MediaIntent) -> bool {
    match (&intent.project_id, intent.chat_id) {
        (Some(project), chat) => {
            crate::configuration::media_settings::valid_id(project) && chat.is_none_or(|n| n > 0)
        }
        (None, chat) => chat.is_some_and(|n| n >= 0),
    }
}

/// The chat this acceptance joins, decided in its writer. An explicit project keeps the chat
/// it names, and a foreground request must pass that chat's output check. Without a project,
/// chat 0 becomes a new chat, and an existing chat must still be unbound.
async fn resolve_chat(
    tx: &mut crate::storage::db::Transaction<'_>,
    principal: &str,
    intent: &MediaIntent,
    project: &str,
    proof: Proof<'_>,
) -> Result<Option<i64>, Failure> {
    use crate::storage::db::queries::{
        attachments as attachment_queries, conversations::chat_tools, runs::chat_admission,
    };
    match (&intent.project_id, intent.chat_id) {
        (Some(_), chat) => {
            if let (Some(chat), Proof::Foreground(_)) = (chat, proof) {
                let allowed = attachment_queries::chat_output_allowed(tx, principal, chat, project)
                    .await
                    .map_err(|_| Failure::Unavailable)?;
                if !allowed {
                    return Err(Failure::Forbidden);
                }
            }
            Ok(chat)
        }
        (None, Some(0)) => chat_admission::insert_chat(tx, chat_title(intent.body.kind()), None)
            .await
            .map(Some)
            .map_err(|_| Failure::Unavailable),
        (None, Some(chat)) => {
            let locked = chat_admission::lock_chat(tx, chat)
                .await
                .map_err(|_| Failure::Unavailable)?;
            let unbound = chat_tools::unbound_chat(tx, chat)
                .await
                .map_err(|_| Failure::Unavailable)?;
            if locked && unbound {
                Ok(Some(chat))
            } else {
                Err(Failure::Forbidden)
            }
        }
        (None, None) => Err(Failure::Invalid),
    }
}

/// The title of a chat that a media request creates, named for the output it makes.
fn chat_title(kind: MediaKind) -> &'static str {
    match kind {
        MediaKind::Image => "Image",
        MediaKind::Video => "Video",
        MediaKind::Transcription => "Transcription",
        MediaKind::Speech => "Speech",
        MediaKind::Realtime => "Voice call",
    }
}

/// The proof a media operation is admitted with: a run's tool call, or the original
/// caller of a foreground request. Neither is persisted as a credential.
#[derive(Clone, Copy)]
enum Proof<'a> {
    Run(&'a str),
    Foreground(&'a AuthenticatedCaller),
}

/// Moves an operation to `state` at its current revision. A gated move also needs the
/// operation's original proof to hold in the same writer. Ungated moves are terminal
/// facts, so they are kept even when the proof has since been lost.
pub(crate) async fn write_state(
    database: &Database,
    principal: &str,
    view: &mut MediaOperationView,
    state: MediaState,
    transcript: Option<&TranscriptionResult>,
    gated: bool,
) -> Result<(), Failure> {
    let expected = view.revision;
    let mut next = view.clone();
    next.revision = expected.checked_add(1).ok_or(Failure::Conflict)?;
    next.state = state;
    let mut tx = database
        .write_transaction()
        .await
        .map_err(|_| Failure::Unavailable)?;
    if gated {
        let held = if state == MediaState::Importing {
            remote_queries::proof_for_result(&mut tx, principal, &next.operation_id).await
        } else {
            remote_queries::proof_current(&mut tx, principal, &next.operation_id).await
        }
        .map_err(|_| Failure::Unavailable)?;
        if !held {
            return Err(Failure::Forbidden);
        }
    }
    let transcript = if transcript.is_some()
        && !(remote_queries::proof_for_result(&mut tx, principal, &next.operation_id)
            .await
            .map_err(|_| Failure::Unavailable)?
            && queries::authorize(&mut tx, principal, Some(&next.project_id))
                .await
                .is_ok())
    {
        next.state = MediaState::Failed;
        next.explanation =
            Some("Your access changed before the transcript was saved. It was not saved.".into());
        None
    } else {
        transcript
    };
    if !queries::transition(&mut tx, principal, &next, expected, transcript, now()?)
        .await
        .map_err(|_| Failure::Unavailable)?
    {
        return Err(Failure::Conflict);
    }
    // Withholding the result does not turn a successful provider request into a failure.
    reporting::settle(&mut tx, principal, &next, state)
        .await
        .map_err(|_| Failure::Unavailable)?;
    tx.commit().await.map_err(|_| Failure::Unavailable)?;
    *view = next;
    Ok(())
}

/// Runtime-only admitted intent; private construction + no serialization/Debug.
pub(crate) struct AdmittedMedia {
    intent: MediaIntent,
    view: MediaOperationView,
    concrete: ModelSelection,
    model_revision: i64,
    principal: String,
    source_run: Option<String>,
}
fn now() -> Result<i64, Failure> {
    crate::storage::unix_timestamp()
        .ok()
        .and_then(|v| i64::try_from(v).ok())
        .ok_or(Failure::Unavailable)
}
pub(crate) fn validate_body(body: &MediaBody) -> Result<(), Failure> {
    match body {
        MediaBody::Image { prompt, options }
        | MediaBody::ImageEdit {
            prompt, options, ..
        } => {
            crate::configuration::media_settings::validate_image(options)?;
            prompt_within(prompt, 32000)?;
        }
        MediaBody::Speech { text, options } => {
            crate::configuration::media_settings::validate_speech(options)?;
            prompt_within(text, 4096)?;
        }
        MediaBody::Video {
            prompt,
            reference,
            options,
        } => {
            crate::configuration::media_settings::validate_video(options)?;
            // An image input is the first frame, which Veo takes for adults only. Refused
            // here, before any reservation or request, rather than sent as another choice.
            if reference.is_some() && options.people == VideoPeople::AdultsAndChildren {
                return Err(Failure::Invalid);
            }
            if prompt.is_empty() || prompt.len() > 128 * 1024 {
                return Err(Failure::Invalid);
            }
        }
        MediaBody::Transcription { options, .. } => {
            crate::configuration::media_settings::validate_transcription(options)?;
        }
    }
    for input in body_inputs(body) {
        if !crate::configuration::media_settings::valid_id(&input.attachment_id)
            || input.sha256.len() != 64
            || !input.sha256.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(Failure::Invalid);
        }
    }
    Ok(())
}
fn prompt_within(text: &str, max_chars: usize) -> Result<(), Failure> {
    if text.is_empty() || text.chars().count() > max_chars {
        return Err(Failure::Invalid);
    }
    Ok(())
}
/// Whether the request carries media the user supplied (a recording, an image to
/// edit, a reference), which the saved upload consent covers.
fn sends_user_media(body: &MediaBody) -> bool {
    !body_inputs(body).is_empty()
}
fn body_inputs(body: &MediaBody) -> Vec<&MediaInput> {
    match body {
        MediaBody::Transcription { input, .. } => vec![input],
        MediaBody::ImageEdit { input, mask, .. } => {
            let mut inputs = vec![input];
            if let Some(mask) = mask {
                inputs.push(mask)
            }
            inputs
        }
        MediaBody::Video { reference, .. } => reference.iter().collect(),
        _ => vec![],
    }
}
fn input_limit(body: &MediaBody) -> usize {
    if matches!(body, MediaBody::Transcription { .. }) {
        TRANSCRIPTION_INPUT_LIMIT
    } else {
        50 * 1024 * 1024 - 1
    }
}
/// Transcription uploads are bounded here for every provider that accepts them.
const TRANSCRIPTION_INPUT_LIMIT: usize = 25 * 1024 * 1024;
#[cfg(test)]
pub(crate) mod service_tests;

#[cfg(test)]
mod tests {
    use super::*;
    fn model(id: &str, operations: Vec<ProviderOperation>) -> Model {
        Model {
            name: id.into(),
            id: id.into(),
            endpoint: "https://provider.test/v1".into(),
            protocol: kanto_contracts::providers::catalog::ModelProtocol::OpenAiCompatible,
            thinking_variants: vec![],
            supports_forced_tool_choice: false,
            operations,
            capabilities: Default::default(),
            metadata: serde_json::json!({}),
        }
    }
    #[test]
    fn capability_refuses_an_operation_the_model_does_not_declare() {
        let chat = model("chat", vec![ProviderOperation::Conversation]);
        assert!(capability(&chat, ProviderOperation::ImageGeneration).is_err());
        assert!(capability(&chat, ProviderOperation::Conversation).is_ok());
        let image = model("gpt-image-2", vec![ProviderOperation::ImageGeneration]);
        assert!(capability(&image, ProviderOperation::ImageGeneration).is_ok());
        assert!(capability(&image, ProviderOperation::Conversation).is_err());
    }
    #[test]
    fn choices_list_only_models_that_declare_the_kind() {
        let models = [
            model("chat", vec![ProviderOperation::Conversation]),
            model("gpt-image-2", vec![ProviderOperation::ImageGeneration]),
            model("whisper-1", vec![ProviderOperation::Transcription]),
        ];
        let listed = account_choices("openai", "", "acct", "Work", true, &models);
        assert_eq!(listed.len(), 2, "one image and one transcription choice");
        let image: Vec<_> = listed
            .iter()
            .filter(|choice| choice.kind == MediaKind::Image)
            .collect();
        assert_eq!(image.len(), 1);
        assert_eq!(image[0].kind, MediaKind::Image);
        assert!(image[0].available);
        let reconnect = account_choices("openai", "", "acct", "Work", false, &models);
        assert!(reconnect.iter().all(|choice| !choice.available));
        assert_eq!(
            image[0].selection,
            ModelSelection::Direct {
                provider_id: "openai".into(),
                account_id: "acct".into(),
                model_id: "gpt-image-2".into(),
                protocol: kanto_contracts::providers::catalog::ModelProtocol::OpenAiCompatible,
            }
        );
    }
    #[test]
    fn reported_usage_keeps_unknown_and_subset_semantics() {
        let raw = serde_json::json!({"input_tokens":12,"output_tokens":4,"input_tokens_details":{"text_tokens":5,"image_tokens":7}});
        let usage = reported_usage(Some(&raw), MediaKind::Image);
        assert_eq!(usage.input_tokens, Some(12));
        assert_eq!(usage.input_text_tokens, Some(5));
        assert_eq!(reported_usage(None, MediaKind::Image).input_tokens, None);
        let invalid = serde_json::json!({
            "input_tokens": -1,
            "output_tokens": u64::MAX,
            "total_tokens": "unknown",
            "input_tokens_details": {"image_tokens": 7},
        });
        let usage = reported_usage(Some(&invalid), MediaKind::Image);
        assert_eq!(usage.input_tokens, None);
        assert_eq!(usage.output_tokens, None);
        assert_eq!(usage.total_tokens, None);
        assert_eq!(usage.input_image_tokens, Some(7));
        let raw = serde_json::json!({
            "input_tokens": -1,
            "output_tokens": 1_000_000_000_000_u64,
            "total_tokens": 1_000_000_000_001_u64,
        });
        let usage = reported_usage(Some(&raw), MediaKind::Image);
        assert_eq!(usage.input_tokens, None);
        assert_eq!(usage.output_tokens, Some(1_000_000_000_000));
        assert_eq!(usage.total_tokens, None);
        let raw = serde_json::json!({"input_token_details":{"audio_tokens":8,"cached_tokens":3},"output_tokens":null});
        let usage = reported_usage(Some(&raw), MediaKind::Realtime);
        assert_eq!(usage.input_audio_tokens, Some(8));
        assert_eq!(usage.cached_input_tokens, Some(3));
        assert_eq!(usage.output_tokens, None);
    }
    #[tokio::test]
    async fn existing_cancel_owner_refuses_media_effect_without_a_new_loop() {
        let control = AttemptControl::new();
        control.cancel();
        assert!(!control.begin_send());
        assert!(!control.send_started());
    }
}
