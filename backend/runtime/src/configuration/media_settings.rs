//! Saved per-operation media intent. Does not rewrite chat/agents/memory/defaults.
use crate::{
    identity::{caller::AuthenticatedCaller, Principal},
    storage::db::{queries::media_settings as queries, Database},
};
use kanto_contracts::{media_settings::*, providers::pools::ModelSelection};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    Invalid,
    Authentication,
    RateLimited,
    Forbidden,
    Conflict,
    NotAccepted,
    Unavailable,
    Unsupported,
    Unknown,
    PoolAlias,
    TimestampsUnsupported,
}
impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
    Self::Authentication => "The provider refused authentication. Reconnect this account.",
    Self::RateLimited => "The provider's rate or quota limit was reached. Wait or check this account's allowance.",
    Self::Invalid => "Media settings or input are invalid.", Self::Forbidden => "Media resources are not authorized.",
    Self::Conflict => "Media settings changed. Reload and try again.", Self::NotAccepted => "Cancelled before it started.", Self::Unavailable => "Couldn't load media settings.",
    Self::Unsupported => "This model doesn't support that.", Self::Unknown => "Couldn't confirm the result. Check it before trying again.",
    Self::PoolAlias => "A media default must be one account's model. Pool aliases cannot be used for media; choose a model instead.",
    Self::TimestampsUnsupported => "Segment timestamps require OpenAI whisper-1. Turn off timestamps or select Whisper.",
})
    }
}
impl std::error::Error for Failure {}
pub async fn load(
    database: &Database,
    principal: &Principal,
) -> Result<MediaSettingsView, Failure> {
    let mut tx = database
        .transaction()
        .await
        .map_err(|_| Failure::Unavailable)?;
    queries::authorize(&mut tx, principal.user_id(), None)
        .await
        .map_err(|_| Failure::Forbidden)?;
    queries::load(&mut tx, principal.user_id())
        .await
        .map_err(|_| Failure::Unavailable)
}
pub(crate) async fn audio_upload_allowed(
    database: &Database,
    principal: &str,
) -> anyhow::Result<bool> {
    let mut tx = database.transaction().await?;
    queries::authorize(&mut tx, principal, None).await?;
    let privacy = queries::load(&mut tx, principal).await?.settings.privacy;
    Ok(privacy.allow_microphone && privacy.allow_provider_upload)
}

pub(crate) async fn require_audio_upload(
    database: &Database,
    principal: &str,
) -> anyhow::Result<()> {
    let mut tx = database.transaction().await?;
    require_audio_upload_in(&mut tx, principal).await
}

pub(crate) async fn require_audio_upload_in(
    tx: &mut crate::storage::db::Transaction<'_>,
    principal: &str,
) -> anyhow::Result<()> {
    queries::authorize(tx, principal, None).await?;
    let settings = queries::load(tx, principal).await?.settings;
    anyhow::ensure!(settings.privacy.allow_microphone && settings.privacy.allow_provider_upload,
        "Enable microphone capture and provider audio upload in Media settings before sending voice.");
    Ok(())
}

pub async fn save(
    caller: &AuthenticatedCaller,
    request: SaveMediaSettings,
) -> Result<MediaSettingsView, Failure> {
    if request.expected_revision < 0 || request.expected_revision == i64::MAX {
        return Err(Failure::Invalid);
    }
    validate(&request.settings)?;
    let database = &caller.resources().store.database;
    let principal = caller.principal();
    // A saved unavailable selection is retained intent, not fabricated support.
    // Runtime operation admission rechecks actual adapter/account/capability.
    let principal = caller.principal();
    let mut tx = caller
        .resources()
        .store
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
    let view = queries::save(&mut tx, principal.user_id(), &request)
        .await
        .map_err(|_| Failure::Unavailable)?
        .ok_or(Failure::Conflict)?;
    tx.publish(
        principal.user_id(),
        kanto_contracts::events::AppEvent::DataChanged {
            domain: kanto_contracts::events::ChangeDomain::Configuration,
        },
    );
    tx.commit().await.map_err(|_| Failure::Unavailable)?;
    Ok(view)
}
pub fn validate(settings: &MediaSettings) -> Result<(), Failure> {
    for kind in MediaKind::ALL {
        if let Some(selection) = settings.selections.get(kind) {
            validate_selection(selection)?;
        }
    }
    validate_image(&settings.image)?;
    validate_video(&settings.video)?;
    validate_transcription(&settings.transcription)?;
    validate_speech(&settings.speech)?;
    if !CALL_VOICES.contains(&settings.realtime.voice.as_str()) {
        return Err(Failure::Invalid);
    }
    if !CAPTURE_LIMIT_SECONDS.contains(&settings.privacy.capture_limit_seconds) {
        return Err(Failure::Invalid);
    }
    Ok(())
}
pub fn valid_id(value: &str) -> bool {
    !value.is_empty() && value.len() <= 256 && !value.chars().any(char::is_control)
}
fn validate_selection(selection: &ModelSelection) -> Result<(), Failure> {
    // A pool alias can route to several accounts, but a media run needs one concrete account and model.
    let ModelSelection::Direct {
        provider_id,
        account_id,
        model_id,
        ..
    } = selection
    else {
        return Err(Failure::PoolAlias);
    };
    if valid_id(provider_id) && valid_id(account_id) && valid_id(model_id) {
        Ok(())
    } else {
        Err(Failure::Invalid)
    }
}
pub fn validate_image(options: &ImageOptions) -> Result<(), Failure> {
    if !IMAGE_SIZES.contains(&options.size.as_str())
        || !IMAGE_QUALITIES.contains(&options.quality.as_str())
        || !IMAGE_FORMATS.contains(&options.format.as_str())
        || !IMAGE_BACKGROUNDS.contains(&options.background.as_str())
        || options.background == "transparent" && options.format == "jpeg"
    {
        return Err(Failure::Invalid);
    }
    Ok(())
}
pub fn validate_video(options: &VideoOptions) -> Result<(), Failure> {
    // Automatic is valid here. Each model decides whether it takes a fixed length.
    if !VIDEO_SIZES.contains(&options.size.as_str())
        || options
            .seconds
            .is_some_and(|seconds| !VIDEO_SECONDS.contains(&seconds))
    {
        return Err(Failure::Invalid);
    }
    Ok(())
}
pub fn validate_transcription(options: &TranscriptionOptions) -> Result<(), Failure> {
    if options.language.as_ref().is_some_and(|language| {
        language.len() != 2 || !language.bytes().all(|b| b.is_ascii_lowercase())
    }) {
        return Err(Failure::Invalid);
    }
    Ok(())
}
pub(crate) fn validate_transcription_model(
    provider_id: &str,
    model_id: &str,
    options: &TranscriptionOptions,
) -> Result<(), Failure> {
    validate_transcription(options)?;
    if options.timestamps && !transcription_timestamps_supported(provider_id, model_id) {
        return Err(Failure::TimestampsUnsupported);
    }
    Ok(())
}

pub fn validate_speech(options: &SpeechOptions) -> Result<(), Failure> {
    if !SPEECH_VOICES.contains(&options.voice.as_str())
        || !SPEECH_FORMATS.contains(&options.format.as_str())
        || !SPEECH_SPEED_PERCENT.contains(&options.speed_percent)
    {
        return Err(Failure::Invalid);
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn gpt_transcription_refuses_timestamps_but_whisper_accepts_them() {
        let mut options = TranscriptionOptions {
            timestamps: true,
            language: None,
        };
        for model in ["gpt-4o-transcribe", "gpt-4o-mini-transcribe"] {
            assert_eq!(
                validate_transcription_model("openai", model, &options),
                Err(Failure::TimestampsUnsupported)
            );
            options.timestamps = false;
            assert!(validate_transcription_model("openai", model, &options).is_ok());
            options.timestamps = true;
        }
        assert!(validate_transcription_model("openai", "whisper-1", &options).is_ok());
    }

    #[test]
    fn video_length_is_fixed_4_6_or_8_or_automatic_and_never_another_number() {
        let with = |seconds| VideoOptions {
            seconds,
            ..VideoOptions::default()
        };
        for valid in [None, Some(4), Some(6), Some(8)] {
            assert!(validate_video(&with(valid)).is_ok(), "{valid:?}");
        }
        assert!(validate_video(&with(Some(5))).is_err());
        assert!(validate_video(&with(Some(12))).is_err());
    }

    #[test]
    fn privacy_does_not_imply_permission_or_chat_fallback() {
        let settings = MediaSettings::default();
        validate(&settings).unwrap();
        assert!(MediaKind::ALL
            .iter()
            .all(|kind| settings.selections.get(*kind).is_none()));
    }
    #[test]
    fn pool_alias_is_refused_as_a_media_default() {
        let mut settings = MediaSettings::default();
        settings.selections.set(
            MediaKind::Speech,
            Some(ModelSelection::PoolAlias {
                pool_id: "pool".into(),
                alias_id: "alias".into(),
                revision: 1,
            }),
        );
        assert_eq!(validate(&settings), Err(Failure::PoolAlias));
        settings.selections.set(
            MediaKind::Speech,
            Some(ModelSelection::Direct {
                provider_id: "openai".into(),
                account_id: "acct".into(),
                model_id: "tts-1".into(),
                protocol: kanto_contracts::providers::catalog::ModelProtocol::OpenAiCompatible,
            }),
        );
        validate(&settings).unwrap();
    }
    #[test]
    fn format_language_and_capture_bounds_are_enforced() {
        let mut settings = MediaSettings::default();
        settings.image.background = "transparent".into();
        settings.image.format = "jpeg".into();
        assert_eq!(validate(&settings), Err(Failure::Invalid));
        settings.image = Default::default();
        settings.transcription.language = Some("EN\r\nheader".into());
        assert!(validate(&settings).is_err());
        settings.transcription.language = Some("ja".into());
        settings.privacy.capture_limit_seconds = 300;
        validate(&settings).unwrap();
        settings.privacy.capture_limit_seconds = 301;
        assert!(validate(&settings).is_err());
    }
}
