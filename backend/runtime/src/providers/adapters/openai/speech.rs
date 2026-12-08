//! OpenAI speech generation with bounded output. No automatic playback or chat
//! fallback. Wire source: openai-python v1.109.1 audio/speech_create_params.py.
use crate::configuration::media_settings::validate_speech;
use crate::providers::adapter::{MediaCall, MediaFuture};
use crate::providers::api_key::ApiKeyProtocolAdapter;
use crate::providers::operations::media::{authorized_request, bounded_response, Failure, OutputFile};
use kanto_contracts::media_settings::SpeechOptions;
use serde_json::{json, Value};

const SPEECH_ENDPOINT: &str = "https://api.openai.com/v1/audio/speech";

pub(crate) fn speak<'a>(
    adapter: &'a ApiKeyProtocolAdapter,
    call: MediaCall<'a>,
    text: &'a str,
    options: &'a SpeechOptions,
) -> MediaFuture<'a, OutputFile> {
    Box::pin(async move {
        let body = body(call.model.id.as_str(), text, options)?;
        let request = authorized_request(adapter, call, SPEECH_ENDPOINT)
            .await?
            .json(&body);
        let (reported_type, bytes) = bounded_response(request, 32 * 1024 * 1024).await?;
        let reported_type = reported_type
            .as_ref()
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.split(';').next())
            .map(str::trim)
            .ok_or(Failure::Unknown)?;
        let content_type = audio_content_type(&options.format, reported_type, &bytes)?;
        Ok(OutputFile {
            name: format!("generated-speech.{}", options.format),
            content_type: content_type.into(),
            bytes,
            usage: Default::default(),
        })
    })
}

fn audio_content_type(
    format: &str,
    reported_type: &str,
    bytes: &[u8],
) -> Result<&'static str, Failure> {
    let (content_type, aliases, valid): (&str, &[&str], bool) = match format {
        "wav" => (
            "audio/wav",
            &["audio/x-wav", "audio/wave"],
            bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WAVE"),
        ),
        "mp3" => ("audio/mpeg", &["audio/mp3"], mp3_frame_header(bytes)),
        "opus" => (
            "audio/ogg",
            &["application/ogg", "audio/opus"],
            bytes.starts_with(b"OggS\0")
                && bytes.get(26).is_some_and(|segments| {
                    let start = 27 + usize::from(*segments);
                    bytes.get(start..start + 8) == Some(b"OpusHead")
                }),
        ),
        "aac" => (
            "audio/aac",
            &["audio/aacp", "audio/x-aac"],
            bytes.len() >= 7 && bytes[0] == 0xff && bytes[1] & 0xf6 == 0xf0,
        ),
        "flac" => ("audio/flac", &["audio/x-flac"], bytes.starts_with(b"fLaC")),
        // PCM is headerless, signed 16-bit little endian.
        "pcm" => (
            "application/octet-stream",
            &["audio/pcm"],
            !bytes.is_empty() && bytes.len().is_multiple_of(2),
        ),
        _ => return Err(Failure::Invalid),
    };
    if valid
        && (reported_type.eq_ignore_ascii_case(content_type)
            || reported_type.eq_ignore_ascii_case("application/octet-stream")
            || aliases
                .iter()
                .any(|alias| reported_type.eq_ignore_ascii_case(alias)))
    {
        Ok(content_type)
    } else {
        Err(Failure::Unknown)
    }
}

fn mp3_frame_header(bytes: &[u8]) -> bool {
    let offset = if bytes.starts_with(b"ID3") {
        let Some(size) = bytes.get(6..10).filter(|size| size.iter().all(|b| *b < 128)) else {
            return false;
        };
        let size = size
            .iter()
            .fold(0_usize, |size, byte| (size << 7) | usize::from(*byte));
        let footer = if bytes[3] == 4 && bytes[5] & 0x10 != 0 {
            10
        } else {
            0
        };
        10 + size + footer
    } else {
        0
    };
    bytes.get(offset..offset + 4).is_some_and(|header| {
        header[0] == 0xff
            && header[1] & 0xe0 == 0xe0
            && header[1] & 0x18 != 0x08
            && header[1] & 0x06 == 0x02
            && !matches!(header[2] >> 4, 0 | 15)
            && header[2] & 0x0c != 0x0c
    })
}

fn body(model: &str, text: &str, options: &SpeechOptions) -> Result<Value, Failure> {
    validate_speech(options)?;
    Ok(
        json!({"model":model,"input":text,"voice":options.voice,"response_format":options.format,"speed":f64::from(options.speed_percent)/100.0}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voice_format_speed_and_unicode_are_real_wire_options() {
        let options = SpeechOptions {
            voice: "echo".into(),
            format: "wav".into(),
            speed_percent: 125,
        };
        let value = body("tts-1", "سلام\r\n\n", &options).unwrap();
        assert_eq!(value["input"], "سلام\r\n\n");
        assert_eq!(value["speed"], 1.25);
        assert_eq!(value["voice"], "echo");
        assert_eq!(value["model"], "tts-1");
    }

    #[test]
    fn unsupported_voice_is_rejected_before_request() {
        let options = SpeechOptions {
            voice: "custom-unknown".into(),
            ..Default::default()
        };
        assert!(body("tts-1", "x", &options).is_err());
    }
}
