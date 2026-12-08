//! The `generate_media` tool: lists the media models the user can use and
//! generates an image or speech with one of them. Settings, admission, the
//! provider request and attachment storage belong to `providers::operations::media`;
//! this module turns a tool call into one media operation and holds the account's
//! shared provider capacity for it, the same reservation chat takes.
use crate::credentials::CredentialCustody;
use crate::identity::Principal;
use crate::providers::inference::attempt::AttemptControl;
use crate::providers::operations::media::{
    choices,
    dispatch::{Reservation, ReservedDispatch},
    validate_body, Failure, MediaEffects,
};
use crate::providers::pools;
use crate::resources::RuntimeHandles;
use crate::runs::context::AdmittedRunRequest;
use crate::storage::db::Database;
use anyhow::Context;
use kanto_contracts::media_settings::{
    ImageOptions, MediaBody, MediaChoice, MediaIntent, MediaKind, MediaOperationView,
    MediaSettings, MediaSettingsView, MediaState, SpeechOptions,
};
use kanto_contracts::providers::{pools::ModelSelection, wire::ToolDefinition};
use kanto_contracts::tools::{project::ProjectToolDetails, ProjectToolResult};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::{path::Path, sync::Arc};

#[cfg(test)]
mod tests;

const DESCRIPTION: &str = "Generate images or speech with the media models this user has connected. Call it with action list first. It returns the models you can use now, each with a model id, a name and a kind, plus the default model for each kind when the user has set one. Then call it with action generate, a kind and a prompt, and a model id from list if you do not want the default. Without a model id the user's default for the kind is used, or the first model listed for that kind when there is no default. For speech the prompt is the text to speak. A video takes several minutes, and the call returns once the video is saved or its outcome is known. Options are optional, and anything you leave out uses the user's saved media settings. The prompt is sent to the model's provider and can cost money, so generate once and check the result before trying again. A generation that fails or cannot be confirmed is not retried for you. On success the result is the id of a new attachment in the current project, not the file itself. A project must be chosen first.";
const NO_MODEL: &str = "No model is available for this kind. Call generate_media with action list, then pass one of its model ids.";
const UNKNOWN_MODEL: &str = "That model id is not available for this kind. Call generate_media with action list, then pass one of its model ids.";
const INVALID_INPUT: &str = "The prompt or options are invalid. The prompt cannot be empty and is limited to 32000 characters for images and 4096 for speech. Options must use the values in the tool schema. Nothing was sent.";

pub fn definition() -> ToolDefinition {
    crate::tools::registry::tool(
        "generate_media",
        DESCRIPTION,
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "action": {"type": "string", "enum": ["list", "generate"], "description": "list shows the models you can use. generate makes one image or one piece of speech."},
                "kind": {"type": "string", "enum": ["image", "speech", "video"], "description": "What to list or generate. Required for generate."},
                "prompt": {"type": "string", "minLength": 1, "description": "Required for generate. The picture to make, or for speech the text to speak (up to 4096 characters)."},
                "model": {"type": "string", "description": "A model id from list. Leave it out to use the default model for the kind."},
                "options": {
                    "type": "object",
                    "additionalProperties": false,
                    "description": "Optional. Anything left out uses the user's saved media settings.",
                    "properties": {
                        "size": {"type": "string", "enum": ["auto", "1024x1024", "1536x1024", "1024x1536"], "description": "Image size."},
                        "quality": {"type": "string", "enum": ["auto", "low", "medium", "high"], "description": "Image quality."},
                        "format": {"type": "string", "description": "File format. Images: png, jpeg or webp. Speech: wav, mp3, opus, aac, flac or pcm."},
                        "background": {"type": "string", "enum": ["auto", "opaque", "transparent"], "description": "Image background. Transparent cannot be jpeg."},
                        "voice": {"type": "string", "enum": ["alloy", "echo", "fable", "onyx", "nova", "shimmer"], "description": "Speech voice."},
                        "speed_percent": {"type": "integer", "minimum": 25, "maximum": 400, "description": "Speech speed. 100 is normal."}
                    }
                }
            },
            "required": ["action"]
        }),
    )
}

pub(crate) fn list_definition() -> ToolDefinition {
    crate::tools::registry::tool(
        "generate_media",
        "List available media models and the saved defaults. Generation needs Internet access.",
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "action": {"type": "string", "enum": ["list"]},
                "kind": {"type": "string", "enum": ["image", "speech", "video"]}
            },
            "required": ["action"]
        }),
    )
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Arguments {
    List { kind: Option<Kind> },
    Generate(Generate),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Generate {
    kind: Kind,
    prompt: String,
    model: Option<String>,
    options: Option<Map<String, Value>>,
}

/// Transcription, editing and realtime are not offered by this tool.
#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Image,
    Speech,
    Video,
}
impl Kind {
    fn media(self) -> MediaKind {
        match self {
            Self::Image => MediaKind::Image,
            Self::Speech => MediaKind::Speech,
            Self::Video => MediaKind::Video,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ImageChoices {
    size: Option<String>,
    quality: Option<String>,
    format: Option<String>,
    background: Option<String>,
}
impl ImageChoices {
    fn over(self, saved: &ImageOptions) -> ImageOptions {
        ImageOptions {
            size: self.size.unwrap_or_else(|| saved.size.clone()),
            quality: self.quality.unwrap_or_else(|| saved.quality.clone()),
            format: self.format.unwrap_or_else(|| saved.format.clone()),
            background: self.background.unwrap_or_else(|| saved.background.clone()),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SpeechChoices {
    voice: Option<String>,
    format: Option<String>,
    speed_percent: Option<u16>,
}
impl SpeechChoices {
    fn over(self, saved: &SpeechOptions) -> SpeechOptions {
        SpeechOptions {
            voice: self.voice.unwrap_or_else(|| saved.voice.clone()),
            format: self.format.unwrap_or_else(|| saved.format.clone()),
            speed_percent: self.speed_percent.unwrap_or(saved.speed_percent),
        }
    }
}

/// Whether a call only lists models. Anything else, including arguments that do
/// not parse, is treated as generation by the access and cancellation rules.
pub(crate) fn only_lists(arguments: &Value) -> bool {
    arguments.get("action").and_then(Value::as_str) == Some("list")
}

/// Offer the tool only when the user has an image or speech model to send the
/// prompt to. A typed prompt is not user media, so no upload consent is needed.
pub(crate) async fn offered(database: &Database, request: &AdmittedRunRequest) -> bool {
    let Ok(principal) = principal(request) else {
        return false;
    };
    usable(database, &principal).await.is_ok_and(|models| {
        models.iter().any(|model| {
            matches!(
                model.kind,
                MediaKind::Image | MediaKind::Speech | MediaKind::Video
            )
        })
    })
}

pub(crate) async fn execute(
    database: &Database,
    data_dir: &Path,
    credentials: &CredentialCustody,
    handles: &RuntimeHandles,
    request: &AdmittedRunRequest,
    run_id: &str,
    arguments: &Value,
) -> anyhow::Result<ProjectToolResult> {
    let arguments: Arguments = serde_json::from_value(arguments.clone())
        .map_err(|error| anyhow::anyhow!("Invalid generate_media arguments: {error}"))?;
    match arguments {
        Arguments::List { kind } => list(database, &principal(request)?, kind)
            .await
            .map(crate::tools::presentation::ok),
        Arguments::Generate(wanted) => {
            generate(
                database,
                data_dir,
                credentials,
                handles,
                request,
                run_id,
                wanted,
            )
            .await
        }
    }
}

async fn list(
    database: &Database,
    principal: &Principal,
    kind: Option<Kind>,
) -> anyhow::Result<String> {
    let saved = settings(database, principal).await?;
    let models = usable(database, principal).await?;
    let wanted = kind.map(Kind::media);
    let shown = |model: &MediaChoice| wanted.is_none_or(|kind| model.kind == kind);
    let entry = |model: &MediaChoice| json!({"model": model_id(&model.selection), "name": model.model_name, "kind": model.kind});
    let mut default = Map::new();
    for model in models.iter().filter(|model| shown(model)) {
        if saved.settings.selections.get(model.kind).as_ref() == Some(&model.selection) {
            default.insert(kind_name(model.kind), entry(model));
        }
    }
    let listed = models
        .iter()
        .filter(|model| shown(model))
        .map(entry)
        .collect::<Vec<_>>();
    Ok(json!({"models": listed, "default": default}).to_string())
}

async fn generate(
    database: &Database,
    data_dir: &Path,
    credentials: &CredentialCustody,
    handles: &RuntimeHandles,
    request: &AdmittedRunRequest,
    run_id: &str,
    wanted: Generate,
) -> anyhow::Result<ProjectToolResult> {
    crate::policy::access::require_run_effect(request, crate::policy::access::Effect::Network)?;
    let principal = principal(request)?;
    let saved = settings(database, &principal).await?;
    let models = usable(database, &principal).await?;
    let model = pick(
        &models,
        &saved.settings,
        wanted.kind.media(),
        wanted.model.as_deref(),
    )?;
    let ModelSelection::Direct {
        provider_id,
        account_id,
        ..
    } = &model.selection
    else {
        anyhow::bail!("Only models on a connected account can be used by generate_media.");
    };
    let body = body(wanted.kind, wanted.prompt, wanted.options, &saved.settings)?;
    let project_id = project_id(request)?;
    let transport = crate::providers::inference::network::capture(
        database,
        credentials,
        &handles.provider_operations,
        principal.user_id(),
        provider_id.as_str(),
        Some(account_id.as_str()),
    )
    .await?;
    // The account's shared capacity comes first, as for chat. A busy, exhausted or
    // cooling-down account is refused here, before a model attempt is spent.
    let operation_id = format!("media-{}", uuid::Uuid::new_v4().simple());
    let reservation = Arc::new(
        Reservation::take(
            database,
            &principal,
            pools::Owner::Run(run_id.to_owned()),
            &operation_id,
            &model.selection,
            wanted.kind.media(),
        )
        .await?,
    );
    let media = MediaEffects::new(
        database.clone(),
        credentials.clone(),
        handles.blobs.clone(),
        data_dir.to_path_buf(),
    );
    let mut admitted_operation = false;
    let generated = async {
        // Dispatch already took this call's tool-call slot. A provider request also
        // takes a model-attempt slot, the same as compaction does, before admission.
        crate::tasks::limits::reserve_model(database, run_id).await?;
        let intent = MediaIntent {
            operation_id: operation_id.clone(),
            project_id: Some(project_id),
            chat_id: Some(request.chat_id),
            settings_revision: saved.revision,
            selection: Some(model.selection.clone()),
            body,
        };
        let admitted = media
            .admit(
                &principal,
                intent,
                model.selection.clone(),
                Some(run_id.to_owned()),
            )
            .await
            .map_err(|error| anyhow::anyhow!("Media generation was not started: {error}"))?;
        admitted_operation = true;
        // The run's authority is checked here and again before every provider send.
        let gate = crate::tools::dispatch::current_effect_authority()
            .context("generate_media requires the run's effect authority")?;
        gate().await?;
        let control = AttemptControl::new();
        let effect = Arc::new(ReservedDispatch::new(Some(gate), reservation.clone()));
        let sent = tokio::select! {
            result = media.execute(
                &principal,
                admitted,
                &transport,
                control.clone(),
                effect,
                Some(reservation.as_ref()),
            ) => result,
            result = stop_when_cancelled(database, run_id, handles, &control) => result,
        };
        // An acknowledged video job is followed to its end. Its send is counted now, so
        // the account slot is released while the job runs.
        let finished = match sent {
            Ok(acknowledged) if acknowledged.state == MediaState::Dispatching => {
                tokio::select! {
                    result = media.follow_remote_job(
                        &principal,
                        acknowledged,
                        &transport,
                        control.clone(),
                        &handles.lifecycle,
                    ) => result,
                    result = stop_when_cancelled(database, run_id, handles, &control) => result,
                }
            }
            other => other,
        };
        finished.map_err(|error| anyhow::anyhow!("Media generation did not finish: {error}"))
    }
    .await;
    let generated = match generated {
        Err(error) if admitted_operation => match media.close_open(&principal, &operation_id).await
        {
            Ok(view)
                if matches!(
                    view.state,
                    MediaState::OutcomeUnknown | MediaState::Completed
                ) =>
            {
                Ok(view)
            }
            Ok(_) => Err(error),
            Err(close_error) => Err(close_error.into()),
        },
        other => other,
    };
    reservation
        .settle(
            generated.as_ref().ok().map(|view| view.state),
            generated
                .as_ref()
                .ok()
                .and_then(|view| view.usage.total_tokens),
        )
        .await;
    let view = generated?;
    match (view.state, view.attachments.first()) {
        (MediaState::Completed, Some(attachment)) => {
            // The model gets a small reference. The attachment's own details go to
            // the transcript, which shows the file.
            let mut result = crate::tools::presentation::ok(
                json!({
                    "attachment_id": attachment.id,
                    "kind": view.kind,
                    "model": model_id(&model.selection),
                })
                .to_string(),
            );
            result.project_details = Some(ProjectToolDetails::Attachments {
                files: vec![attachment.clone()],
            });
            Ok(result)
        }
        (MediaState::OutcomeUnknown, _) => Ok(crate::tools::presentation::unknown(failure(&view))),
        _ => anyhow::bail!("{}", failure(&view)),
    }
}

/// A stopped run cancels the attempt's control. A send that has not started is then
/// refused, while one that was sent settles with its own outcome.
async fn stop_when_cancelled(
    database: &Database,
    run_id: &str,
    handles: &RuntimeHandles,
    control: &AttemptControl,
) -> Result<MediaOperationView, Failure> {
    let _ = crate::runs::cancellation::wait_for_cancellation(database, run_id, &handles.lifecycle)
        .await;
    control.cancel();
    std::future::pending().await
}

/// The model to use: the one asked for, or the saved default for the kind, or
/// with no default saved the first model of that kind. A chosen model must be in
/// the list the user can use now; the id is only compared with those.
fn pick<'a>(
    models: &'a [MediaChoice],
    settings: &MediaSettings,
    kind: MediaKind,
    id: Option<&str>,
) -> anyhow::Result<&'a MediaChoice> {
    let mut of_kind = models.iter().filter(|model| model.kind == kind);
    match id {
        Some(id) => of_kind.find(|model| model_id(&model.selection) == id),
        None => match settings.selections.get(kind).as_ref() {
            Some(saved) => of_kind.find(|model| &model.selection == saved),
            None => of_kind.next(),
        },
    }
    .ok_or_else(|| {
        anyhow::anyhow!(if id.is_some() {
            UNKNOWN_MODEL
        } else {
            NO_MODEL
        })
    })
}

/// The request body. Options left out come from the saved media settings.
fn body(
    kind: Kind,
    prompt: String,
    options: Option<Map<String, Value>>,
    settings: &MediaSettings,
) -> anyhow::Result<MediaBody> {
    let options = Value::Object(options.unwrap_or_default());
    let body = match kind {
        Kind::Image => MediaBody::Image {
            prompt,
            options: serde_json::from_value::<ImageChoices>(options)
                .map_err(|error| anyhow::anyhow!("Invalid image options: {error}"))?
                .over(&settings.image),
        },
        Kind::Speech => MediaBody::Speech {
            text: prompt,
            options: serde_json::from_value::<SpeechChoices>(options)
                .map_err(|error| anyhow::anyhow!("Invalid speech options: {error}"))?
                .over(&settings.speech),
        },
        Kind::Video => {
            anyhow::ensure!(
                options.as_object().is_some_and(Map::is_empty),
                "Video generation takes no options."
            );
            MediaBody::Video {
                prompt,
                reference: None,
                options: settings.video.clone(),
            }
        }
    };
    validate_body(&body).map_err(|_| anyhow::anyhow!(INVALID_INPUT))?;
    Ok(body)
}

/// Generated files are attachments of the project the chat works in.
fn project_id(request: &AdmittedRunRequest) -> anyhow::Result<String> {
    #[cfg(unix)]
    let chosen = crate::projects::lease::selected_id()
        .ok()
        .flatten()
        .or_else(|| request.project_directory_id.clone());
    #[cfg(not(unix))]
    let chosen = request.project_directory_id.clone();
    chosen.context("Generated media is saved in a project folder, and this run has none.")
}

fn failure(view: &MediaOperationView) -> String {
    let outcome = match view.state {
        MediaState::Failed | MediaState::FailedBeforeDispatch => "Media generation failed.",
        MediaState::CancelledBeforeDispatch => "Media generation was cancelled before it was sent.",
        MediaState::OutcomeUnknown => {
            "Media generation may have been sent, but its result is not confirmed."
        }
        _ => "Media generation did not finish.",
    };
    match &view.explanation {
        Some(explanation) => format!("{outcome} {explanation} It was not retried."),
        None => format!("{outcome} It was not retried."),
    }
}

/// The models the user can use now. Pool aliases are left out: this tool sends
/// one request to one account's model and has no router to pick an account.
async fn usable(database: &Database, principal: &Principal) -> anyhow::Result<Vec<MediaChoice>> {
    let all = choices(database, principal)
        .await
        .map_err(|error| anyhow::anyhow!("Media models could not be listed: {error}"))?;
    Ok(all
        .choices
        .into_iter()
        .filter(|choice| {
            choice.available
                && matches!(choice.selection, ModelSelection::Direct { .. })
                && matches!(
                    choice.kind,
                    MediaKind::Image | MediaKind::Speech | MediaKind::Video
                )
        })
        .collect())
}

async fn settings(database: &Database, principal: &Principal) -> anyhow::Result<MediaSettingsView> {
    crate::configuration::media_settings::load(database, principal)
        .await
        .map_err(|error| anyhow::anyhow!("Media settings could not be read: {error}"))
}

/// The run's own user. A sender behind a connector never acts as the owner.
fn principal(request: &AdmittedRunRequest) -> anyhow::Result<Principal> {
    anyhow::ensure!(
        request.connector_delegation.is_none(),
        "Media generation is not available to connector senders."
    );
    let user = request
        .execution_principal
        .as_deref()
        .context("Run has no principal")?;
    Ok(Principal::verified(user.to_owned(), "admin".into()))
}

/// The id a model sees: a digest of the selection, so account ids stay out of
/// it. It is never decoded, only compared with the ids of the current list.
fn model_id(selection: &ModelSelection) -> String {
    let json = serde_json::to_vec(selection).expect("a model selection serializes");
    data_encoding::HEXLOWER.encode(&Sha256::digest(json)[..16])
}

fn kind_name(kind: MediaKind) -> String {
    serde_json::to_value(kind)
        .ok()
        .and_then(|name| name.as_str().map(str::to_owned))
        .unwrap_or_default()
}
