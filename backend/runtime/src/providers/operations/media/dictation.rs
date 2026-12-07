//! Dictation: a short clip from the composer's microphone turned into text, with no
//! chat. It runs as a foreground transcription with the saved transcription model, so
//! consent, reservations, cancellation and usage work as for any media operation. The
//! clip waits in the person's own hidden dictation folder only until the operation
//! settles, and is then retired.
use super::{audio_input_format, foreground, Failure, MediaEffects};
use crate::{
    attachments::service as attachments,
    configuration::media_settings,
    identity::caller::AuthenticatedCaller,
    resources::{OwnedWork, RuntimeResources},
    storage::db::queries::attachments::retire_scoped_attachment_in,
};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use kanto_contracts::{
    attachments::UploadStart,
    media_settings::{
        Dictation, DictationResult, MediaBody, MediaInput, MediaIntent, MediaState,
        TranscriptionOptions, DICTATION_MAX_BYTES,
    },
};

/// Runs as a task the runtime owns, like `foreground::start_owned`, so a dropped
/// request cannot strand a send mid-flight.
pub async fn dictate_owned(
    resources: &RuntimeResources,
    caller: AuthenticatedCaller,
    request: Dictation,
) -> Result<DictationResult, Failure> {
    let owned = resources.clone();
    let task = resources
        .handles
        .lifecycle
        .spawn(OwnedWork::Effect, None, async move {
            dictate(&owned, &caller, request).await
        });
    let Some(task) = task else {
        return Err(Failure::Unavailable);
    };
    task.await.unwrap_or(Err(Failure::Unknown))
}

pub async fn dictate(
    resources: &RuntimeResources,
    caller: &AuthenticatedCaller,
    request: Dictation,
) -> Result<DictationResult, Failure> {
    let Dictation {
        operation_id,
        settings_revision,
        content_type,
        audio_base64,
        language,
    } = request;
    if !operation_id.starts_with("media-")
        || !media_settings::valid_id(&operation_id)
        || audio_base64.len() > DICTATION_MAX_BYTES.div_ceil(3) * 4
    {
        return Err(Failure::Invalid);
    }
    let audio = STANDARD
        .decode(audio_base64.as_bytes())
        .map_err(|_| Failure::Invalid)?;
    if audio.is_empty() || audio.len() > DICTATION_MAX_BYTES {
        return Err(Failure::Invalid);
    }
    let extension = audio_input_format(&content_type)?;
    let database = &resources.store.database;
    let principal = caller.principal();
    caller
        .require_resources(database, principal.user_id(), &resources.credentials)
        .map_err(|_| Failure::Forbidden)?;
    // The dictation folder is a scratch folder, which only an administrator makes.
    if !principal.is_admin() {
        return Err(Failure::Forbidden);
    }
    let saved = media_settings::load(database, principal).await?;
    if saved.revision != settings_revision {
        return Err(Failure::Conflict);
    }
    // Both choices are checked before the clip is stored anywhere.
    let privacy = &saved.settings.privacy;
    if !privacy.allow_microphone || !privacy.allow_provider_upload {
        return Err(Failure::Forbidden);
    }
    let folder =
        crate::projects::scratch::dictation_folder(database, &resources.data_dir, principal)
            .await
            .map_err(|_| Failure::Unavailable)?;
    let size = audio.len() as u64;
    let staged = attachments::stage_bytes(
        database,
        &resources.data_dir,
        &resources.handles.blobs,
        principal,
        UploadStart {
            project_directory_id: folder.clone(),
            chat_id: None,
            name: format!("dictation.{extension}"),
            content_type,
            size,
        },
        move || Ok(audio),
    )
    .await
    .map_err(|_| Failure::Unavailable)?;
    let clip = staged.attachment.file.id.clone();
    let input = MediaInput {
        attachment_id: clip.clone(),
        sha256: staged.attachment.sha256.clone(),
    };
    let mut tx = database
        .write_transaction()
        .await
        .map_err(|_| Failure::Unavailable)?;
    attachments::insert_prepared_in(&mut tx, principal.user_id(), &staged, None)
        .await
        .map_err(|_| Failure::Unavailable)?;
    tx.commit().await.map_err(|_| Failure::Unavailable)?;
    let intent = MediaIntent {
        operation_id: operation_id.clone(),
        project_id: Some(folder.clone()),
        chat_id: None,
        settings_revision,
        selection: None,
        body: MediaBody::Transcription {
            input,
            options: TranscriptionOptions {
                language,
                timestamps: false,
            },
        },
    };
    let started = foreground::start(resources, caller, intent).await;
    retire_clip(resources, principal.user_id(), &folder, &clip).await;
    let operation = started?;
    let text = if operation.state == MediaState::Completed {
        let media = MediaEffects::new(
            database.clone(),
            resources.credentials.clone(),
            resources.handles.blobs.clone(),
            resources.data_dir.clone(),
        );
        Some(media.transcript(principal, &operation_id).await?.text)
    } else {
        None
    };
    Ok(DictationResult { operation, text })
}

/// The clip is kept only while it is sent. A clip that cannot be retired now stays
/// in the hidden folder, which no chat or project lists.
async fn retire_clip(resources: &RuntimeResources, principal: &str, folder: &str, clip: &str) {
    let retired = async {
        let mut tx = resources.store.database.write_transaction().await?;
        retire_scoped_attachment_in(&mut tx, principal, folder, clip).await?;
        tx.commit().await
    }
    .await;
    if retired.is_err() {
        tracing::warn!("A dictation clip could not be retired.");
    }
}
