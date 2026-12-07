//! Gemini Omni video through the Interactions API. `POST {origin}/v1beta/interactions`
//! creates the video, and a completed response names its file in the video content `uri`,
//! which is that file's download address. The file is polled at `GET {origin}/v1beta/files/{id}`
//! until it is ACTIVE, then downloaded like a Veo sample. The interaction is never read
//! again, since its uri is guaranteed only by the create response. Anything Kanto cannot
//! confirm stays unknown, and nothing is requested again to find out.
use super::{video::api_base, GeminiAdapter};
use crate::providers::{
    adapter::{MediaCall, MediaFuture},
    operations::media::{
        authorized_request, authorized_request_with, json_response, json_response_within,
        video::{VideoFile, VideoJob, VideoPoll},
        Failure,
    },
};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use kanto_contracts::{
    media_settings::{MediaUsage, VideoOptions, VideoPeople},
    providers::metadata::Model,
};
use serde_json::{json, Value};
use std::time::Duration;

/// The one Omni model Kanto offers: the stable model the Gemini API names as the successor
/// to the Veo 3.1 previews.
pub(super) const MODEL_ID: &str = "gemini-omni-1.1-flash";
/// The interactions endpoint discovery records for the model. Its origin is the API origin.
pub(super) const ENDPOINT: &str = "https://generativelanguage.googleapis.com/v1beta/interactions";

/// A create response is a document, which may echo the reference image, so it is bounded.
const JSON_LIMIT: usize = 256 * 1024;
/// A video takes minutes to create. The one create request waits this long. A timeout is an
/// unknown outcome, never a reason to create the video again.
const CREATE_TIMEOUT: Duration = Duration::from_secs(600);

const FAILED: &str = "The provider could not generate this video.";
const UNKNOWN_STATE: &str = "The provider reported a video state Kanto does not recognise. Kanto stopped checking, and the outcome is unknown.";

pub(super) fn is_model(model: &Model) -> bool {
    model.id == MODEL_ID
}

pub(super) fn submit<'a>(
    adapter: &'a GeminiAdapter,
    call: MediaCall<'a>,
    prompt: &'a str,
    options: &'a VideoOptions,
    reference: Option<(&'a str, &'a [u8])>,
) -> MediaFuture<'a, VideoJob> {
    Box::pin(async move {
        let base = api_base(call.model)?;
        let body = request_body(&call.model.id, prompt, options, reference)?;
        let url = format!("{base}/interactions");
        let request = authorized_request(adapter, call, &url).await?.json(&body);
        let raw = json_response_within(request, create_limit(reference), CREATE_TIMEOUT).await?;
        let (name, usage) = acknowledged(&raw, base)?;
        Ok(VideoJob { name, usage })
    })
}

pub(super) fn poll<'a>(
    adapter: &'a GeminiAdapter,
    call: MediaCall<'a>,
    job: &'a VideoJob,
) -> MediaFuture<'a, VideoPoll> {
    Box::pin(async move {
        let base = api_base(call.model)?;
        check_file_name(&job.name)?;
        let url = format!("{base}/{}", job.name);
        let request = authorized_request_with(adapter, call, reqwest::Method::GET, &url).await?;
        let raw = json_response(request, JSON_LIMIT).await?;
        Ok(parse_file(&raw, base, &job.name))
    })
}

/// The create body. Omni chooses the length itself and takes no people setting, so a fixed
/// length or a people choice is refused rather than quietly dropped. A reference image comes
/// first in the input, with the prompt after it.
fn request_body(
    model: &str,
    prompt: &str,
    options: &VideoOptions,
    reference: Option<(&str, &[u8])>,
) -> Result<Value, Failure> {
    let aspect_ratio = match options.size.as_str() {
        "1280x720" => "16:9",
        "720x1280" => "9:16",
        _ => return Err(Failure::Unsupported),
    };
    if options.seconds.is_some() || options.people != VideoPeople::ProviderDefault {
        return Err(Failure::Unsupported);
    }
    let (input, task) = match reference {
        None => (json!(prompt), "text_to_video"),
        Some((mime, bytes)) => {
            if !matches!(mime, "image/png" | "image/jpeg") {
                return Err(Failure::Unsupported);
            }
            (
                json!([
                    {"type": "image", "data": STANDARD.encode(bytes), "mime_type": mime},
                    {"type": "text", "text": prompt},
                ]),
                "image_to_video",
            )
        }
    };
    Ok(json!({
        "model": model,
        "input": input,
        "response_format": {
            "type": "video",
            "aspect_ratio": aspect_ratio,
            "resolution": "720p",
            "delivery": "uri",
        },
        "generation_config": {"video_config": {"task": task}},
        "background": false,
        "store": false,
        "stream": false,
    }))
}

/// The create response may echo the reference image. Base64 is a third larger than the
/// bytes, so a bounded echo of about 1.4 times the image fits beside the document bound.
fn create_limit(reference: Option<(&str, &[u8])>) -> usize {
    JSON_LIMIT + reference.map_or(0, |(_, bytes)| bytes.len().saturating_mul(7) / 5)
}

/// Only a completed create response that names a file is acknowledged. A status other than
/// completed, or a video without a file uri, is neither fetched nor created again: it may
/// already have been charged, so the outcome stays unknown.
fn acknowledged(raw: &Value, base: &str) -> Result<(String, MediaUsage), Failure> {
    if raw.get("status").and_then(Value::as_str) != Some("completed") {
        return Err(Failure::Unknown);
    }
    let uri = raw
        .get("steps")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|step| step.get("type").and_then(Value::as_str) == Some("model_output"))
        .flat_map(|step| step.get("content").and_then(Value::as_array).into_iter().flatten())
        .find(|content| {
            content.get("type").and_then(Value::as_str) == Some("video")
                && content.get("mime_type").and_then(Value::as_str) == Some("video/mp4")
        })
        .and_then(|content| content.get("uri"))
        .and_then(Value::as_str)
        .ok_or(Failure::Unknown)?;
    Ok((file_name_from_uri(base, uri)?, reported_usage(raw)))
}

/// The file a video uri names, `files/{id}`. The uri must be the provider's own file download
/// on this origin, with the media query only. Any other address is never followed.
fn file_name_from_uri(base: &str, uri: &str) -> Result<String, Failure> {
    let url = reqwest::Url::parse(uri).map_err(|_| Failure::Unknown)?;
    let origin = reqwest::Url::parse(base).map_err(|_| Failure::Unknown)?;
    let same_origin = url.scheme() == origin.scheme()
        && url.host_str() == origin.host_str()
        && url.port_or_known_default() == origin.port_or_known_default()
        && url.username().is_empty()
        && url.password().is_none();
    let id = url
        .path()
        .strip_prefix(&format!("{}/files/", origin.path()))
        .and_then(|rest| rest.strip_suffix(":download"))
        .ok_or(Failure::Unknown)?;
    if !same_origin || url.query() != Some("alt=media") || url.fragment().is_some() {
        return Err(Failure::Unknown);
    }
    let name = format!("files/{id}");
    check_file_name(&name)?;
    Ok(name)
}

/// A job name is `files/{id}` with a plain id, so a poll reaches one file and nothing else.
fn check_file_name(name: &str) -> Result<(), Failure> {
    let id = name.strip_prefix("files/").ok_or(Failure::Unknown)?;
    if id.is_empty()
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    {
        return Err(Failure::Unknown);
    }
    Ok(())
}

/// Optional usage cannot invalidate a completed video. Keep independent reported counters;
/// missing, malformed or ambiguous values stay unknown without losing the file identity.
fn reported_usage(raw: &Value) -> MediaUsage {
    let Some(usage) = raw.get("usage").filter(|usage| usage.is_object()) else {
        return MediaUsage::default();
    };
    let mut recorded = MediaUsage {
        input_tokens: count(usage, "total_input_tokens"),
        output_tokens: count(usage, "total_output_tokens"),
        total_tokens: count(usage, "total_tokens"),
        cached_input_tokens: count(usage, "total_cached_tokens"),
        ..MediaUsage::default()
    };
    for (modality, tokens) in modality_counts(usage, "input_tokens_by_modality") {
        match modality {
            "text" => recorded.input_text_tokens = Some(tokens),
            "image" => recorded.input_image_tokens = Some(tokens),
            "audio" => recorded.input_audio_tokens = Some(tokens),
            _ => {}
        }
    }
    for (modality, tokens) in modality_counts(usage, "output_tokens_by_modality") {
        match modality {
            "text" => recorded.output_text_tokens = Some(tokens),
            "audio" => recorded.output_audio_tokens = Some(tokens),
            _ => {}
        }
    }
    for (modality, tokens) in modality_counts(usage, "cached_tokens_by_modality") {
        match modality {
            "text" => recorded.cached_input_text_tokens = Some(tokens),
            "image" => recorded.cached_input_image_tokens = Some(tokens),
            "audio" => recorded.cached_input_audio_tokens = Some(tokens),
            _ => {}
        }
    }
    recorded
}

fn count(object: &Value, key: &str) -> Option<u64> {
    object
        .get(key)?
        .as_u64()
        .filter(|count| *count <= crate::providers::usage_reporting::MAX_USAGE_TOKENS)
}

/// The provider does not promise unique modalities. Repeated entries leave that
/// modality unknown; do not sum them, choose one, or discard unrelated counts.
fn modality_counts<'a>(object: &'a Value, key: &str) -> Vec<(&'a str, u64)> {
    let Some(items) = object.get(key).and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut counts = std::collections::BTreeMap::new();
    for item in items {
        let Some(modality) = item.get("modality").and_then(Value::as_str) else {
            continue;
        };
        match counts.entry(modality) {
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(count(item, "tokens"));
            }
            std::collections::btree_map::Entry::Occupied(mut entry) => {
                entry.insert(None);
            }
        }
    }
    counts.into_iter().filter_map(|(modality, tokens)| tokens.map(|tokens| (modality, tokens))).collect()
}

/// The file's state decides the poll. A state that is left out has its default value,
/// STATE_UNSPECIFIED, which is still processing. Any other value is unknown.
fn parse_file(raw: &Value, base: &str, name: &str) -> VideoPoll {
    let Some(file) = raw.as_object() else {
        return VideoPoll::Unknown(UNKNOWN_STATE);
    };
    let state = match file.get("state") {
        None => "STATE_UNSPECIFIED",
        Some(state) => state.as_str().unwrap_or_default(),
    };
    match state {
        "PROCESSING" | "STATE_UNSPECIFIED" => VideoPoll::Running,
        "ACTIVE" => VideoPoll::Done(VideoFile {
            uri: format!("{base}/{name}:download?alt=media"),
        }),
        "FAILED" => VideoPoll::Failed(FAILED.into()),
        _ => VideoPoll::Unknown(UNKNOWN_STATE),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "https://generativelanguage.googleapis.com/v1beta";

    fn options(size: &str, seconds: Option<u8>) -> VideoOptions {
        VideoOptions {
            size: size.into(),
            seconds,
            people: VideoPeople::ProviderDefault,
        }
    }

    #[test]
    fn text_and_image_requests_carry_the_documented_flags_and_options() {
        let text = request_body(MODEL_ID, "a marble", &options("1280x720", None), None).unwrap();
        assert_eq!(text["model"], MODEL_ID);
        assert_eq!(text["input"], "a marble");
        assert_eq!(
            text["response_format"],
            json!({"type": "video", "aspect_ratio": "16:9", "resolution": "720p", "delivery": "uri"})
        );
        assert_eq!(
            text["generation_config"]["video_config"]["task"],
            "text_to_video"
        );
        assert_eq!(text["background"], false);
        assert_eq!(text["store"], false);
        assert_eq!(text["stream"], false);
        let image = request_body(
            MODEL_ID,
            "move",
            &options("720x1280", None),
            Some(("image/png", b"png-bytes")),
        )
        .unwrap();
        assert_eq!(image["response_format"]["aspect_ratio"], "9:16");
        assert_eq!(
            image["generation_config"]["video_config"]["task"],
            "image_to_video"
        );
        assert_eq!(
            image["input"][0],
            json!({"type": "image", "data": STANDARD.encode(b"png-bytes"), "mime_type": "image/png"})
        );
        assert_eq!(image["input"][1], json!({"type": "text", "text": "move"}));
        assert_eq!(create_limit(None), JSON_LIMIT);
    }

    #[test]
    fn a_fixed_length_a_people_choice_or_another_format_is_refused_before_any_request() {
        assert!(request_body(MODEL_ID, "a", &options("1280x720", Some(4)), None).is_err());
        let adults = VideoOptions {
            people: VideoPeople::AdultsOnly,
            ..options("1280x720", None)
        };
        assert!(request_body(MODEL_ID, "a", &adults, None).is_err());
        assert!(request_body(MODEL_ID, "a", &options("1920x1080", None), None).is_err());
        assert!(request_body(
            MODEL_ID,
            "a",
            &options("1280x720", None),
            Some(("image/webp", b"x"))
        )
        .is_err());
    }

    #[test]
    fn only_a_completed_response_naming_a_same_origin_file_is_acknowledged() {
        let uri = format!("{BASE}/files/abc123:download?alt=media");
        let completed = json!({
            "status": "completed",
            "steps": [
                {"type": "user_input", "content": [{"type": "text", "text": "a"}]},
                {"type": "model_output", "content": [{"type": "video", "mime_type": "video/mp4", "uri": uri}]},
            ],
            "usage": {"total_input_tokens": 12, "total_output_tokens": 340, "total_tokens": 352},
        });
        let (name, usage) = acknowledged(&completed, BASE).unwrap();
        assert_eq!(name, "files/abc123");
        assert_eq!(
            (usage.input_tokens, usage.output_tokens, usage.total_tokens),
            (Some(12), Some(340), Some(352))
        );
        let video_step = |content: Value| {
            json!({"status": "completed", "steps": [{"type": "model_output", "content": [content]}]})
        };
        let video = |uri: &str| json!({"type": "video", "mime_type": "video/mp4", "uri": uri});
        let refused = [
            json!({"status": "in_progress", "steps": completed["steps"]}),
            json!({"status": "failed", "steps": completed["steps"]}),
            video_step(json!({"type": "video", "mime_type": "video/mp4", "data": "AAAA"})),
            video_step(video(
                "https://example.test/v1beta/files/abc123:download?alt=media",
            )),
            video_step(video(&format!("{BASE}/models/abc123:download?alt=media"))),
            video_step(video(&format!("{BASE}/files/abc123:download"))),
        ];
        for response in refused {
            assert!(acknowledged(&response, BASE).is_err(), "{response}");
        }
    }

    /// A completed create response that names a valid file and carries the given usage value.
    fn completed_with(usage: Value) -> Value {
        json!({
            "status": "completed",
            "steps": [{"type": "model_output", "content": [{
                "type": "video",
                "mime_type": "video/mp4",
                "uri": format!("{BASE}/files/abc123:download?alt=media"),
            }]}],
            "usage": usage,
        })
    }

    #[test]
    fn reported_usage_records_only_what_media_usage_can_hold_and_keeps_totals_as_reported() {
        // The total is deliberately not the sum of its parts: each total is kept as reported.
        let report = json!({
            "total_input_tokens": 12,
            "total_output_tokens": 340,
            "total_tokens": 999,
            "total_cached_tokens": 5,
            "total_thought_tokens": 7,
            "total_tool_use_tokens": 3,
            "input_tokens_by_modality": [
                {"modality": "text", "tokens": 9},
                {"modality": "image", "tokens": 3},
                {"modality": "video", "tokens": 4},
            ],
            "output_tokens_by_modality": [
                {"modality": "text", "tokens": 2},
                {"modality": "video", "tokens": 338},
            ],
            "cached_tokens_by_modality": [{"modality": "text", "tokens": 5}],
            "tool_use_tokens_by_modality": [{"modality": "text", "tokens": 3}],
            "grounding_tool_count": [{"type": "google_search", "count": 1}],
        });
        let (_, usage) = acknowledged(&completed_with(report), BASE).unwrap();
        assert_eq!(
            (
                usage.input_tokens,
                usage.output_tokens,
                usage.total_tokens,
                usage.cached_input_tokens,
            ),
            (Some(12), Some(340), Some(999), Some(5)),
        );
        assert_eq!(
            (
                usage.input_text_tokens,
                usage.input_image_tokens,
                usage.input_audio_tokens,
            ),
            (Some(9), Some(3), None),
        );
        assert_eq!(usage.cached_input_text_tokens, Some(5));
        assert_eq!(usage.cached_input_image_tokens, None);
        assert_eq!(
            (usage.output_text_tokens, usage.output_audio_tokens),
            (Some(2), None),
        );
        assert_eq!(usage.audio_duration_ms, None);
    }

    #[test]
    fn malformed_usage_keeps_the_acknowledged_file_and_independent_valid_counts() {
        let malformed = [
            json!({"total_input_tokens": "12"}),
            json!({"total_output_tokens": -1}),
            json!({"total_tokens": 1.5}),
            json!({"total_cached_tokens": true}),
            json!({"total_thought_tokens": "7"}),
            json!({"input_tokens_by_modality": {"text": 9}}),
            json!({"input_tokens_by_modality": [{"modality": "text", "tokens": "9"}]}),
            json!({"input_tokens_by_modality": [{"tokens": 9}]}),
            json!({"input_tokens_by_modality": [
                {"modality": "text", "tokens": 1},
                {"modality": "text", "tokens": 2},
            ]}),
            json!({"output_tokens_by_modality": [{"modality": 3, "tokens": 1}]}),
            json!({"cached_tokens_by_modality": ["text"]}),
            json!({"grounding_tool_count": [{"type": "google_search", "count": -1}]}),
            json!(12),
        ];
        for usage in malformed {
            let (name, _) = acknowledged(&completed_with(usage), BASE).unwrap();
            assert_eq!(name, "files/abc123");
        }
        let (_, partial) = acknowledged(&completed_with(json!({
            "total_input_tokens": "12", "total_output_tokens": 340,
            "input_tokens_by_modality": [
                {"modality": "text", "tokens": 1},
                {"modality": "text", "tokens": 2},
                {"modality": "image", "tokens": 3},
            ],
            "grounding_tool_count": "unsupported metadata",
        })), BASE).unwrap();
        assert_eq!(partial.input_tokens, None);
        assert_eq!(partial.output_tokens, Some(340));
        assert_eq!(partial.input_text_tokens, None);
        assert_eq!(partial.input_image_tokens, Some(3));
    }

    #[test]
    fn absent_counts_stay_unknown_and_a_breakdown_never_implies_its_total() {
        for usage in [
            json!(null),
            json!({}),
            json!({"total_input_tokens": null, "input_tokens_by_modality": [{"modality": "text"}]}),
        ] {
            let (_, reported) = acknowledged(&completed_with(usage), BASE).unwrap();
            assert_eq!(reported, MediaUsage::default());
        }
        let (_, partial) = acknowledged(
            &completed_with(json!({"input_tokens_by_modality": [{"modality": "text", "tokens": 4}]})),
            BASE,
        )
        .unwrap();
        assert_eq!(
            (partial.input_tokens, partial.input_text_tokens),
            (None, Some(4)),
        );
    }

    #[test]
    fn file_states_decide_running_done_failed_or_unknown() {
        let poll = |state: Option<Value>| {
            let mut file = json!({"name": "files/abc123"});
            if let Some(state) = state {
                file["state"] = state;
            }
            parse_file(&file, BASE, "files/abc123")
        };
        assert!(matches!(poll(None), VideoPoll::Running));
        assert!(matches!(poll(Some(json!("PROCESSING"))), VideoPoll::Running));
        assert!(matches!(
            poll(Some(json!("STATE_UNSPECIFIED"))),
            VideoPoll::Running
        ));
        match poll(Some(json!("ACTIVE"))) {
            VideoPoll::Done(file) => {
                assert_eq!(file.uri, format!("{BASE}/files/abc123:download?alt=media"))
            }
            _ => panic!("an active file is downloaded"),
        }
        assert!(matches!(poll(Some(json!("FAILED"))), VideoPoll::Failed(_)));
        assert!(matches!(
            poll(Some(json!("SOMETHING_NEW"))),
            VideoPoll::Unknown(_)
        ));
        assert!(matches!(poll(Some(json!(7))), VideoPoll::Unknown(_)));
    }
}
