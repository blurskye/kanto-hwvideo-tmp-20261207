//! OpenAI file transcription. File transcription, not a live voice loop. Exact
//! authorized bytes. Wire source: openai-python v1.109.1 transcription_create_params.py.
use crate::configuration::media_settings::validate_transcription_model;
use crate::providers::adapter::{MediaCall, MediaFuture};
use crate::providers::api_key::ApiKeyProtocolAdapter;
use crate::providers::multipart;
use crate::providers::operations::media::{
    audio_input_format, authorized_request, json_response, reported_usage, Failure,
};
use kanto_contracts::media_settings::{
    MediaKind, MediaUsage, TranscriptSegment, TranscriptionOptions, TranscriptionResult,
};
use serde_json::Value;

const TRANSCRIPTION_ENDPOINT: &str = "https://api.openai.com/v1/audio/transcriptions";

pub(crate) fn transcribe<'a>(
    adapter: &'a ApiKeyProtocolAdapter,
    call: MediaCall<'a>,
    mime: &'a str,
    bytes: &'a [u8],
    options: &'a TranscriptionOptions,
) -> MediaFuture<'a, (TranscriptionResult, MediaUsage)> {
    Box::pin(async move {
        validate_transcription_model("openai", &call.model.id, options)?;
        if bytes.is_empty() {
            return Err(Failure::Invalid);
        }
        let file_name = format!("input.{}", audio_input_format(mime)?);
        let boundary = multipart::new_boundary();
        let model = call.model.id.as_str();
        let response_format = if options.timestamps {
            "verbose_json"
        } else {
            "json"
        };
        let mut fields = vec![("model", model), ("response_format", response_format)];
        if let Some(language) = &options.language {
            fields.push(("language", language.as_str()));
        }
        if options.timestamps {
            fields.push(("timestamp_granularities[]", "segment"));
        }
        let body = multipart::encode(
            &boundary,
            &fields,
            &[("file", file_name.as_str(), mime, bytes)],
        )?;
        let request = authorized_request(adapter, call, TRANSCRIPTION_ENDPOINT)
            .await?
            .header(
                "content-type",
                format!("multipart/form-data; boundary={boundary}"),
            )
            .body(body);
        let raw = json_response(request, 1024 * 1024).await?;
        Ok((parse(&raw, options.timestamps)?, transcription_usage(&raw)))
    })
}

fn transcription_usage(raw: &Value) -> MediaUsage {
    let mut usage = reported_usage(raw.get("usage"), MediaKind::Transcription);
    usage.audio_duration_ms = milliseconds(raw.get("duration")).or_else(|| {
        if raw.pointer("/usage/type").and_then(Value::as_str) == Some("duration") {
            milliseconds(raw.pointer("/usage/seconds"))
        } else {
            None
        }
    });
    usage
}

fn milliseconds(value: Option<&Value>) -> Option<u64> {
    let seconds = value
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite() && *v >= 0.0 && *v <= 86400.0)?;
    Some((seconds * 1000.0).round() as u64)
}

fn parse(raw: &Value, timestamps: bool) -> Result<TranscriptionResult, Failure> {
    let text = raw
        .get("text")
        .and_then(Value::as_str)
        .filter(|s| s.len() <= 512 * 1024)
        .ok_or(Failure::Unknown)?
        .to_owned();
    let mut segments = Vec::new();
    if timestamps {
        let rows = raw
            .get("segments")
            .and_then(Value::as_array)
            .filter(|s| s.len() <= 10000)
            .ok_or(Failure::Unknown)?;
        for row in rows {
            let start_ms = milliseconds(row.get("start")).ok_or(Failure::Unknown)?;
            let end_ms = milliseconds(row.get("end")).ok_or(Failure::Unknown)?;
            if end_ms < start_ms
                || segments
                    .last()
                    .is_some_and(|last: &TranscriptSegment| last.start_ms > start_ms)
            {
                return Err(Failure::Unknown);
            }
            segments.push(TranscriptSegment {
                start_ms,
                end_ms,
                text: row
                    .get("text")
                    .and_then(Value::as_str)
                    .ok_or(Failure::Unknown)?
                    .into(),
            });
        }
    }
    let result = TranscriptionResult { text, segments };
    if serde_json::to_vec(&result).map_err(|_| Failure::Unknown)?.len()
        > kanto_contracts::media_settings::MAX_TRANSCRIPT_BYTES {
        return Err(Failure::Unknown);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamps_are_required_when_requested_and_transcript_newlines_survive() {
        let raw = serde_json::json!({"text":"字\r\nlast\n","segments":[{"start":0.25,"end":1.5,"text":" 字\r\n"}]});
        let result = parse(&raw, true).unwrap();
        assert_eq!(result.text, "字\r\nlast\n");
        assert_eq!(result.segments[0].start_ms, 250);
        assert_eq!(result.segments[0].end_ms, 1500);
        assert!(parse(&serde_json::json!({"text":"x"}), true).is_err());
    }

    #[test]
    fn duration_metered_usage_survives_serialization_without_inventing_tokens() {
        let usage = transcription_usage(
            &serde_json::json!({"text":"hello","usage":{"type":"duration","seconds":12}}),
        );
        let restored: MediaUsage =
            serde_json::from_str(&serde_json::to_string(&usage).unwrap()).unwrap();
        assert_eq!(restored.audio_duration_ms, Some(12000));
        assert_eq!(restored.input_tokens, None);
        assert_eq!(restored.output_tokens, None);
        assert_eq!(
            transcription_usage(&serde_json::json!({"text":"hello"})).audio_duration_ms,
            None
        );
    }

    #[test]
    fn negative_unknown_and_reversed_times_are_not_zero() {
        for raw in [
            serde_json::json!({"text":"x","segments":[{"end":1,"text":"x"}]}),
            serde_json::json!({"text":"x","segments":[{"start":2,"end":1,"text":"x"}]}),
        ] {
            assert!(parse(&raw, true).is_err());
        }
    }
}
