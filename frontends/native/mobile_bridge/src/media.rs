//! Media defaults on the selected machine. Unedited options stay on the machine.
use crate::api::*;
use crate::machines::{self, describe};
use kanto_client::connection::ClientError;
use kanto_client::media_settings::MediaSettingsConnection;
use kanto_contracts::media_settings::*;
use kanto_contracts::providers::pools::ModelSelection;

pub(crate) async fn load(
    machine_id: String,
    include_choices: bool,
) -> Result<MediaPreferences, String> {
    let connection = machines::connection(&machine_id)?;
    let view = connection.load_media_settings().await.map_err(describe)?;
    let choices = if include_choices {
        connection.media_choices().await.map_err(describe)?
    } else {
        MediaChoices {
            choices: vec![],
            partial: false,
        }
    };
    preferences(view, choices)
}

fn preferences(view: MediaSettingsView, choices: MediaChoices) -> Result<MediaPreferences, String> {
    Ok(MediaPreferences {
        revision: view.revision,
        selections: MediaKind::ALL
            .iter()
            .map(|kind| {
                view.settings
                    .selections
                    .get(*kind)
                    .as_ref()
                    .map(serde_json::to_string)
                    .transpose()
                    .map(|s| s.unwrap_or_default())
                    .map_err(|e| e.to_string())
            })
            .collect::<Result<_, _>>()?,
        choices: choices
            .choices
            .into_iter()
            .map(|choice| {
                Ok(MediaModelChoice {
                    kind: MediaKind::ALL
                        .iter()
                        .position(|kind| *kind == choice.kind)
                        .unwrap() as u32,
                    label: choice.label,
                    value: serde_json::to_string(&choice.selection).map_err(|e| e.to_string())?,
                    available: choice.available,
                    reason: choice.reason,
                })
            })
            .collect::<Result<_, String>>()?,
        image: Some(view.settings.image.into()),
        video: Some(view.settings.video.into()),
        transcription: Some(view.settings.transcription.into()),
        speech: Some(view.settings.speech.into()),
        realtime: Some(view.settings.realtime.into()),
        partial: choices.partial,
        allow_provider_upload: view.settings.privacy.allow_provider_upload,
        allow_microphone: view.settings.privacy.allow_microphone,
        capture_limit_seconds: view.settings.privacy.capture_limit_seconds,
        autoplay_speech: view.settings.privacy.autoplay_speech,
    })
}

const TRANSCRIPTION_NOT_STARTED: &str = "transcription_not_started";

#[derive(serde::Serialize, serde::Deserialize)]
struct RecordingAttachment {
    machine_id: String,
    chat_id: i64,
    directory_id: String,
    input: MediaInput,
}

fn media_operation_id(operation_id: &str) -> Result<String, String> {
    if operation_id.len() != 32 || !operation_id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(TRANSCRIPTION_NOT_STARTED.into());
    }
    Ok(format!("media-{operation_id}"))
}

/// Starts a recording, or checks its original operation before any retry.
pub(crate) async fn transcribe(
    machine_id: String,
    chat_id: i64,
    operation_id: String,
    attachment: String,
    resume: bool,
) -> Result<String, String> {
    let operation_id = media_operation_id(&operation_id)?;
    let attachment: RecordingAttachment = serde_json::from_str(&attachment).map_err(describe)?;
    if attachment.machine_id != machine_id || (chat_id != 0 && chat_id != attachment.chat_id) {
        return Err("The recording belongs to another chat.".into());
    }
    let connection = machines::connection(&machine_id).map_err(|error| {
        if resume {
            error
        } else {
            TRANSCRIPTION_NOT_STARTED.to_owned()
        }
    })?;
    let request = MediaOperationRequest {
        operation_id: operation_id.clone(),
    };
    let existing = if resume {
        connection
            .inspect_media_operation(request.clone())
            .await
            .map_err(describe)?
    } else {
        None
    };
    let view = match existing {
        Some(view) => view,
        None => {
            // An earlier start could still be in flight. Retry the same ID:
            // only one request can admit it, and a conflict keeps it pending.
            let (saved, selection) = transcription_settings(&connection).await?;
            connection
                .start_media_operation(MediaIntent {
                    operation_id,
                    project_id: Some(attachment.directory_id),
                    chat_id: Some(attachment.chat_id),
                    settings_revision: saved.revision,
                    selection: Some(selection),
                    body: MediaBody::Transcription {
                        input: attachment.input,
                        options: saved.settings.transcription,
                    },
                })
                .await
                .map_err(|error| {
                    if !resume && (error == ClientError::Conflict || error.definitely_rejected()) {
                        TRANSCRIPTION_NOT_STARTED.to_owned()
                    } else {
                        describe(error)
                    }
                })?
        }
    };
    match view.state {
        MediaState::Completed => Ok(connection
            .media_transcript(request)
            .await
            .map_err(describe)?
            .text),
        MediaState::CancelledBeforeDispatch | MediaState::FailedBeforeDispatch => {
            Err(TRANSCRIPTION_NOT_STARTED.into())
        }
        _ => Err(view
            .explanation
            .unwrap_or_else(|| "Transcription isn't available yet.".into())),
    }
}

async fn transcription_settings(
    connection: &impl MediaSettingsConnection,
) -> Result<(MediaSettingsView, ModelSelection), String> {
    let saved = connection.load_media_settings().await.map_err(describe)?;
    if !saved.settings.privacy.allow_microphone || !saved.settings.privacy.allow_provider_upload {
        return Err("Enable microphone and provider upload in Media & voice first.".into());
    }
    let selection = saved
        .settings
        .selections
        .transcription
        .clone()
        .ok_or("Choose a transcription model in Media & voice first.")?;
    Ok((saved, selection))
}

/// Saves the clip separately so a failed transcription call can reuse it.
pub(crate) async fn upload_recording(
    machine_id: String,
    chat_id: i64,
    operation_id: String,
    bytes: Vec<u8>,
) -> Result<String, String> {
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    use kanto_client::attachments::AttachmentConnection;
    use kanto_contracts::attachments::UploadAttachment;

    let operation_id = media_operation_id(&operation_id)?;
    if bytes.is_empty() || bytes.len() > 25 * 1024 * 1024 {
        return Err("The recording is empty or exceeds 25 MB.".into());
    }
    let connection = machines::connection(&machine_id)?;
    transcription_settings(&connection).await?;
    let (chat_id, directory_id) = crate::attachments::upload_destination(
        &connection,
        chat_id,
        format!("dictation-{operation_id}"),
    )
    .await?;
    let attachment = connection
        .upload_attachment(UploadAttachment {
            project_directory_id: directory_id.clone(),
            chat_id: Some(chat_id),
            name: "dictation.m4a".into(),
            content_type: "audio/mp4".into(),
            data_base64: STANDARD.encode(bytes),
        })
        .await
        .map_err(describe)?;
    serde_json::to_string(&RecordingAttachment {
        machine_id,
        chat_id,
        directory_id,
        input: MediaInput {
            attachment_id: attachment.file.id,
            sha256: attachment.sha256,
        },
    })
    .map_err(describe)
}

pub(crate) async fn save(machine_id: String, request: MediaPreferences) -> Result<i64, String> {
    let connection = machines::connection(&machine_id)?;
    save_on(&connection, request).await
}

async fn save_on(
    connection: &impl MediaSettingsConnection,
    request: MediaPreferences,
) -> Result<i64, String> {
    let view = connection.load_media_settings().await.map_err(describe)?;
    let request = edit(view, request)?;
    connection
        .save_media_settings(request)
        .await
        .map(|view| view.revision)
        .map_err(|error| match error {
            ClientError::Conflict => SETTINGS_CHANGED.into(),
            ClientError::Refused { .. } => "Check your media choices and try again.".into(),
            other => describe(other),
        })
}

const SETTINGS_CHANGED: &str = "media_settings_conflict";

fn edit(view: MediaSettingsView, request: MediaPreferences) -> Result<SaveMediaSettings, String> {
    if view.revision != request.revision {
        return Err(SETTINGS_CHANGED.into());
    }
    if request.selections.len() != MediaKind::ALL.len() {
        return Err("Choose a model for each media type, or Off.".into());
    }
    let mut settings = view.settings;
    let previous_transcription = settings.selections.transcription.clone();
    let had_timestamps = settings.transcription.timestamps;
    for (kind, selection) in MediaKind::ALL.iter().zip(request.selections) {
        settings.selections.set(
            *kind,
            if selection.is_empty() {
                None
            } else {
                Some(serde_json::from_str(&selection).map_err(|_| "Choose a media model again.")?)
            },
        );
    }
    if let Some(options) = request.image {
        settings.image = options.into();
    }
    if let Some(options) = request.video {
        settings.video = options.into();
    }
    if let Some(options) = request.transcription {
        settings.transcription = options.into();
    }
    if let Some(options) = request.speech {
        settings.speech = options.into();
    }
    if let Some(options) = request.realtime {
        settings.realtime = options.into();
    }
    if settings.transcription.timestamps
        && (!had_timestamps || settings.selections.transcription != previous_transcription)
        && matches!(&settings.selections.transcription,
            Some(ModelSelection::Direct { provider_id, model_id, .. })
                if !transcription_timestamps_supported(provider_id, model_id))
    {
        return Err("media_timestamps_unsupported".into());
    }
    settings.privacy.allow_provider_upload = request.allow_provider_upload;
    settings.privacy.allow_microphone = request.allow_microphone;
    settings.privacy.capture_limit_seconds = request.capture_limit_seconds;
    settings.privacy.autoplay_speech = request.autoplay_speech;
    Ok(SaveMediaSettings {
        expected_revision: request.revision,
        settings,
    })
}

impl From<ImageOptions> for MediaImageOptions {
    fn from(value: ImageOptions) -> Self {
        Self {
            size: value.size,
            quality: value.quality,
            format: value.format,
            background: value.background,
        }
    }
}

impl From<MediaImageOptions> for ImageOptions {
    fn from(value: MediaImageOptions) -> Self {
        Self {
            size: value.size,
            quality: value.quality,
            format: value.format,
            background: value.background,
        }
    }
}

impl From<VideoPeople> for MediaVideoPeople {
    fn from(value: VideoPeople) -> Self {
        match value {
            VideoPeople::ProviderDefault => Self::ProviderDefault,
            VideoPeople::AdultsOnly => Self::AdultsOnly,
            VideoPeople::AdultsAndChildren => Self::AdultsAndChildren,
        }
    }
}

impl From<MediaVideoPeople> for VideoPeople {
    fn from(value: MediaVideoPeople) -> Self {
        match value {
            MediaVideoPeople::ProviderDefault => Self::ProviderDefault,
            MediaVideoPeople::AdultsOnly => Self::AdultsOnly,
            MediaVideoPeople::AdultsAndChildren => Self::AdultsAndChildren,
        }
    }
}

impl From<VideoOptions> for MediaVideoOptions {
    fn from(value: VideoOptions) -> Self {
        Self {
            size: value.size,
            seconds: value.seconds,
            people: value.people.into(),
        }
    }
}

impl From<MediaVideoOptions> for VideoOptions {
    fn from(value: MediaVideoOptions) -> Self {
        Self {
            size: value.size,
            seconds: value.seconds,
            people: value.people.into(),
        }
    }
}

impl From<TranscriptionOptions> for MediaTranscriptionOptions {
    fn from(value: TranscriptionOptions) -> Self {
        Self {
            language: value.language,
            timestamps: value.timestamps,
        }
    }
}

impl From<MediaTranscriptionOptions> for TranscriptionOptions {
    fn from(value: MediaTranscriptionOptions) -> Self {
        Self {
            language: value.language,
            timestamps: value.timestamps,
        }
    }
}

impl From<SpeechOptions> for MediaSpeechOptions {
    fn from(value: SpeechOptions) -> Self {
        Self {
            voice: value.voice,
            format: value.format,
            speed_percent: value.speed_percent,
        }
    }
}

impl From<MediaSpeechOptions> for SpeechOptions {
    fn from(value: MediaSpeechOptions) -> Self {
        Self {
            voice: value.voice,
            format: value.format,
            speed_percent: value.speed_percent,
        }
    }
}

impl From<RealtimeOptions> for MediaRealtimeOptions {
    fn from(value: RealtimeOptions) -> Self {
        Self { voice: value.voice }
    }
}

impl From<MediaRealtimeOptions> for RealtimeOptions {
    fn from(value: MediaRealtimeOptions) -> Self {
        Self { voice: value.voice }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_client::in_process::{InProcessBody, InProcessConnection};

    #[tokio::test]
    async fn media_options_round_trip_and_stale_or_unsupported_edits_are_refused() {
        let mut original = MediaSettingsView {
            revision: 5,
            settings: MediaSettings::default(),
        };
        original.settings.image.quality = "high".into();
        original.settings.video.people = VideoPeople::AdultsOnly;
        original.settings.video.seconds = None;
        original.settings.transcription.language = Some("en".into());
        original.settings.speech.speed_percent = 120;
        original.settings.realtime.voice = "cedar".into();
        original.settings.privacy.allow_microphone = true;
        let mut request = preferences(
            original.clone(),
            MediaChoices {
                choices: vec![],
                partial: false,
            },
        )
        .unwrap();
        assert_eq!(
            edit(original.clone(), request.clone()).unwrap().settings,
            original.settings
        );
        let connection = InProcessConnection::from_dispatch(move |path, body, _| {
            let result = match path {
                "/api/settings/media/load" => Ok(serde_json::to_vec(&original).unwrap()),
                "/api/settings/media/save" => {
                    let saved: SaveMediaSettings =
                        serde_json::from_value(body["request"].clone()).unwrap();
                    assert_eq!(saved.expected_revision, original.revision);
                    assert_eq!(saved.settings.video.seconds, Some(12));
                    assert_eq!(saved.settings.image, original.settings.image);
                    assert_eq!(saved.settings.privacy, original.settings.privacy);
                    Err(ClientError::Refused {
                        status: 400,
                        message: "private response".into(),
                    })
                }
                _ => panic!("unexpected route: {path}"),
            };
            Box::pin(async move { result.map(InProcessBody::from_bytes) })
        });
        request.revision -= 1;
        assert!(save_on(&connection, request.clone()).await.is_err());
        request.revision += 1;
        request.image = None;
        request.video.as_mut().unwrap().seconds = Some(12);
        assert_eq!(
            save_on(&connection, request).await.unwrap_err(),
            "Check your media choices and try again."
        );
    }
}
