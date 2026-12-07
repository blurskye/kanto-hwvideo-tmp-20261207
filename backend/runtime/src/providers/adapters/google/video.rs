//! Google Veo video jobs over the Generative Language REST API. `POST
//! models/{model}:predictLongRunning` starts a job and returns its operation `name`;
//! `GET {name}` polls it until `done`; a finished sample's `video.uri` is downloaded
//! with the same API key. The model's origin, the job name and every download location
//! are checked before a request uses them, and the key is sent only to the provider's
//! own origin.
use super::{omni, GeminiAdapter};
use crate::providers::{
    adapter::{MediaCall, MediaFuture},
    operations::media::{
        authorized_request, authorized_request_with, json_response,
        video::{VideoFile, VideoJob, VideoPoll},
        Failure, OutputFile,
    },
};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use kanto_contracts::{
    media_settings::{MediaUsage, VideoOptions, VideoPeople},
    providers::metadata::Model,
};
use serde_json::{json, Value};
use std::time::Duration;

/// Operation documents are small. A video is bounded like a stored blob.
const JSON_LIMIT: usize = 256 * 1024;
const VIDEO_LIMIT: usize = 64 * 1024 * 1024;
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(300);
const MAX_REDIRECTS: usize = 3;

pub(super) fn submit<'a>(
    adapter: &'a GeminiAdapter,
    call: MediaCall<'a>,
    prompt: &'a str,
    options: &'a VideoOptions,
    reference: Option<(&'a str, &'a [u8])>,
) -> MediaFuture<'a, VideoJob> {
    if omni::is_model(call.model) {
        return omni::submit(adapter, call, prompt, options, reference);
    }
    Box::pin(async move {
        let base = api_base(call.model)?;
        let body = submit_body(prompt, options, reference)?;
        let url = format!("{base}/models/{}:predictLongRunning", call.model.id);
        let request = authorized_request(adapter, call, &url).await?.json(&body);
        let raw = json_response(request, JSON_LIMIT).await?;
        let name = raw
            .get("name")
            .and_then(Value::as_str)
            .ok_or(Failure::Unknown)?;
        check_job_name(call.model, name)?;
        Ok(VideoJob {
            name: name.to_owned(),
            usage: MediaUsage::default(),
        })
    })
}

pub(super) fn poll<'a>(
    adapter: &'a GeminiAdapter,
    call: MediaCall<'a>,
    job: &'a VideoJob,
) -> MediaFuture<'a, VideoPoll> {
    if omni::is_model(call.model) {
        return omni::poll(adapter, call, job);
    }
    Box::pin(async move {
        let base = api_base(call.model)?;
        check_job_name(call.model, &job.name)?;
        let url = format!("{base}/{}", job.name);
        let request = authorized_request_with(adapter, call, reqwest::Method::GET, &url).await?;
        let raw = json_response(request, JSON_LIMIT).await?;
        Ok(parse_poll(&raw))
    })
}

/// Downloads the finished video. A redirect is followed only while it stays on the
/// provider's file endpoint, and the key is sent to each hop only after that check.
pub(super) fn download<'a>(
    adapter: &'a GeminiAdapter,
    call: MediaCall<'a>,
    file: &'a VideoFile,
) -> MediaFuture<'a, OutputFile> {
    Box::pin(async move {
        let base = api_base(call.model)?;
        let mut url = reqwest::Url::parse(&file.uri).map_err(|_| Failure::Unknown)?;
        check_download(base, &url)?;
        for _ in 0..=MAX_REDIRECTS {
            let request =
                authorized_request_with(adapter, call, reqwest::Method::GET, url.as_str()).await?;
            let response = request
                .timeout(DOWNLOAD_TIMEOUT)
                .send()
                .await
                .map_err(|_| Failure::Unknown)?;
            if response.status().is_redirection() {
                let location = response
                    .headers()
                    .get(reqwest::header::LOCATION)
                    .and_then(|value| value.to_str().ok())
                    .ok_or(Failure::Unknown)?;
                let next = url.join(location).map_err(|_| Failure::Unknown)?;
                check_download(base, &next)?;
                url = next;
                continue;
            }
            if !response.status().is_success() {
                return Err(Failure::Unknown);
            }
            let bytes = read_video(response).await?;
            return Ok(OutputFile {
                name: "video.mp4".into(),
                content_type: "video/mp4".into(),
                bytes,
                usage: MediaUsage::default(),
            });
        }
        Err(Failure::Unknown)
    })
}

/// The API base, `{origin}/v1beta`, taken from the endpoint discovery recorded for this
/// model. A Veo endpoint names it before `/models/`; the Omni endpoint is
/// `{origin}/v1beta/interactions`. Every request address is built from it, so the API key
/// only ever goes to the origin the model was discovered at. Embedded credentials are refused.
pub(super) fn api_base(model: &Model) -> Result<&str, Failure> {
    let base = match model.endpoint.split_once("/models/") {
        Some((base, _)) => base,
        None => model
            .endpoint
            .strip_suffix("/interactions")
            .ok_or(Failure::Unsupported)?,
    };
    let url = reqwest::Url::parse(base).map_err(|_| Failure::Unsupported)?;
    let plain = matches!(url.scheme(), "https" | "http")
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none();
    if plain {
        Ok(base)
    } else {
        Err(Failure::Unsupported)
    }
}

/// A job name is `models/{model}/operations/{id}` for this model only, so a poll can
/// never reach another model's job or leave the operations collection.
fn check_job_name(model: &Model, name: &str) -> Result<(), Failure> {
    let id = name
        .strip_prefix(format!("models/{}/operations/", model.id).as_str())
        .ok_or(Failure::Unknown)?;
    if id.is_empty()
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    {
        return Err(Failure::Unknown);
    }
    Ok(())
}

/// The body Veo takes for the saved size, length and people choice. It follows the
/// Gemini Developer API request python-genai 2.31.0 builds (googleapis/python-genai at
/// 339a9292, `google/genai/models.py`: `_GenerateVideosParameters_to_mldev`,
/// `_GenerateVideosConfig_to_mldev`, `_Image_to_mldev`). That SDK sends `durationSeconds`
/// as a number, `sampleCount` for the number of videos, and the image as
/// `bytesBase64Encoded` with `mimeType`. Its `GenerateVideosConfig.person_generation` is an
/// optional string copied unchanged (`google/genai/types.py`), and its video test sends
/// `allow_adult` (`google/genai/tests/models/test_generate_videos.py`). The REST guide's
/// image field is `inlineData` and its count is `numberOfVideos`; this follows the SDK.
/// No live request has verified the body. The sizes Kanto offers map to 720p at 16:9 or
/// 9:16. An image input is the first frame, which Veo allows for adults only.
fn submit_body(
    prompt: &str,
    options: &VideoOptions,
    reference: Option<(&str, &[u8])>,
) -> Result<Value, Failure> {
    let (aspect_ratio, resolution) = match options.size.as_str() {
        "1280x720" => ("16:9", "720p"),
        "720x1280" => ("9:16", "720p"),
        _ => return Err(Failure::Unsupported),
    };
    // Unset means no personGeneration field, so the provider applies its own rule.
    let people = match (reference.is_some(), options.people) {
        // Refused at admission already; the adapter never sends it either.
        (true, VideoPeople::AdultsAndChildren) => return Err(Failure::Invalid),
        (true, _) | (false, VideoPeople::AdultsOnly) => Some("allow_adult"),
        (false, VideoPeople::AdultsAndChildren) => Some("allow_all"),
        (false, VideoPeople::ProviderDefault) => None,
    };
    let mut instance = json!({ "prompt": prompt });
    if let Some((mime, bytes)) = reference {
        instance["image"] = json!({
            "bytesBase64Encoded": STANDARD.encode(bytes),
            "mimeType": mime,
        });
    }
    // Veo takes a fixed length. Automatic is refused here, never replaced with a length.
    let seconds = match options.seconds {
        Some(seconds @ (4 | 6 | 8)) => seconds,
        _ => return Err(Failure::Unsupported),
    };
    let mut parameters = json!({
        "aspectRatio": aspect_ratio,
        "resolution": resolution,
        "durationSeconds": seconds,
        "sampleCount": 1,
    });
    if let Some(people) = people {
        parameters["personGeneration"] = json!(people);
    }
    Ok(json!({ "instances": [instance], "parameters": parameters }))
}

/// The Veo models whose request and poll shape this module is written for, from the
/// Gemini API's Veo guide and deprecations page. Any other `veo-` model is not offered,
/// since its duration, people and image rules are not documented here. The 3.1 previews
/// have an earliest shutdown date of 2026-10-22. Pins never move automatically.
pub(super) fn is_verified_model(id: &str) -> bool {
    matches!(
        id,
        "veo-3.1-generate-preview" | "veo-3.1-fast-generate-preview" | "veo-3.1-lite-generate-preview"
    )
}

/// A poll that is not `done` is still running. A finished job yields its video's location.
/// A finished job without one is a failure, reported in Kanto's own words, never the
/// provider's message.
pub(crate) fn parse_poll(raw: &Value) -> VideoPoll {
    if raw.get("error").is_some_and(|error| !error.is_null()) {
        return VideoPoll::Failed("The provider could not generate this video.".into());
    }
    if raw.get("done").and_then(Value::as_bool) != Some(true) {
        return VideoPoll::Running;
    }
    let Some(response) = raw.get("response") else {
        return VideoPoll::Failed("The provider finished without a result.".into());
    };
    let uri = response
        .pointer("/generateVideoResponse/generatedSamples/0/video")
        .or_else(|| response.pointer("/generatedVideos/0/video"))
        .and_then(|video| video.get("uri"))
        .and_then(Value::as_str);
    match uri {
        Some(uri) => VideoPoll::Done(VideoFile {
            uri: uri.to_owned(),
        }),
        None if response
            .get("generateVideoResponse")
            .unwrap_or(response)
            .get("raiMediaFilteredCount")
            .and_then(Value::as_u64)
            .is_some_and(|count| count > 0) =>
        {
            VideoPoll::Failed("The provider's safety filter blocked this video.".into())
        }
        None => VideoPoll::Failed("The provider finished without a video.".into()),
    }
}

/// The download must be the provider's own file endpoint on the API origin, with no
/// credentials, port or fragment, and the media query only.
fn check_download(base: &str, url: &reqwest::Url) -> Result<(), Failure> {
    let origin = reqwest::Url::parse(base).map_err(|_| Failure::Unsupported)?;
    let same_origin = url.scheme() == origin.scheme()
        && url.host_str() == origin.host_str()
        && url.port_or_known_default() == origin.port_or_known_default()
        && url.username().is_empty()
        && url.password().is_none();
    let file = url.path().starts_with("/v1beta/files/") && url.path().ends_with(":download");
    let media = url.query() == Some("alt=media") && url.fragment().is_none();
    if same_origin && file && media {
        Ok(())
    } else {
        Err(Failure::Unknown)
    }
}

/// The body, bounded and checked to be an MP4 before it is kept.
async fn read_video(response: reqwest::Response) -> Result<Vec<u8>, Failure> {
    let bytes = crate::providers::inference::network::read_bounded_bytes(response, VIDEO_LIMIT, None)
        .await
        .map_err(|_| Failure::Unknown)?;
    if !has_mp4_video(&bytes) {
        return Err(Failure::Unknown);
    }
    Ok(bytes)
}

// Probe the container, not the codec. A video sample in the movie's sample
// table must point to bytes inside a media data payload, not just inside the file.
fn has_mp4_video(mut bytes: &[u8]) -> bool {
    let total = bytes.len();
    let mut budget = 4096;
    let mut file_type = false;
    let mut media_data = Vec::new();
    let mut movies = Vec::new();
    while !bytes.is_empty() {
        let Some((kind, payload)) = take_mp4_box(&mut bytes, &mut budget) else {
            return false;
        };
        match kind {
            b"ftyp" => file_type |= payload.len() >= 8 && payload.len() % 4 == 0,
            b"mdat" if !payload.is_empty() => {
                let end = total - bytes.len();
                media_data.push(end - payload.len()..end);
            }
            b"moov" => movies.push(payload),
            _ => {}
        }
    }
    file_type
        && !media_data.is_empty()
        && movies
            .into_iter()
            .any(|movie| has_video_sample(movie, &media_data, &mut budget))
}

fn has_video_sample(
    mut movie: &[u8],
    media_data: &[std::ops::Range<usize>],
    budget: &mut usize,
) -> bool {
    while let Some((kind, track)) = take_mp4_box(&mut movie, budget) {
        if kind != b"trak" {
            continue;
        }
        let Some(media) = mp4_child(track, b"mdia", budget) else {
            continue;
        };
        let is_video = mp4_child(media, b"hdlr", budget)
            .and_then(|handler| handler.get(8..12))
            .is_some_and(|kind| kind == b"vide");
        if !is_video {
            continue;
        }
        let sample = mp4_child(media, b"minf", budget)
            .and_then(|info| mp4_child(info, b"stbl", budget))
            .and_then(|table| first_video_sample(table, budget));
        if let Some(sample) = sample {
            let index = media_data.partition_point(|range| range.end <= sample.start);
            if media_data
                .get(index)
                .is_some_and(|range| range.start <= sample.start && sample.end <= range.end)
            {
                return true;
            }
        }
    }
    false
}

fn first_video_sample(table: &[u8], budget: &mut usize) -> Option<std::ops::Range<usize>> {
    let chunks = mp4_child(table, b"stsc", budget)?;
    // The first run must describe chunk 1, with at least one sample.
    if mp4_u32(chunks, 4)? == 0 || mp4_u32(chunks, 8)? != 1 || mp4_u32(chunks, 12)? == 0 {
        return None;
    }
    let description_index = mp4_u32(chunks, 16)?;
    let descriptions = mp4_child(table, b"stsd", budget)?;
    if description_index == 0 || description_index > mp4_u32(descriptions, 4)? {
        return None;
    }
    let mut entries = descriptions.get(8..)?;
    for _ in 1..description_index {
        take_mp4_box(&mut entries, budget)?;
    }
    // A visual sample entry includes a fixed 78-byte header.
    if take_mp4_box(&mut entries, budget)?.1.len() < 78 {
        return None;
    }

    let size = if let Some(sizes) = mp4_child(table, b"stsz", budget) {
        if mp4_u32(sizes, 8)? == 0 {
            return None;
        }
        match mp4_u32(sizes, 4)? {
            0 => mp4_u32(sizes, 12)?,
            uniform => uniform,
        }
    } else {
        let sizes = mp4_child(table, b"stz2", budget)?;
        if mp4_u32(sizes, 8)? == 0 {
            return None;
        }
        match *sizes.get(7)? {
            4 => u32::from(*sizes.get(12)? >> 4),
            8 => u32::from(*sizes.get(12)?),
            16 => u32::from(u16::from_be_bytes(sizes.get(12..14)?.try_into().ok()?)),
            _ => return None,
        }
    };
    if size == 0 {
        return None;
    }

    // The first sample starts at the first chunk's absolute file offset.
    let offset = if let Some(offsets) = mp4_child(table, b"stco", budget) {
        if mp4_u32(offsets, 4)? == 0 {
            return None;
        }
        usize::try_from(mp4_u32(offsets, 8)?).ok()?
    } else {
        let offsets = mp4_child(table, b"co64", budget)?;
        if mp4_u32(offsets, 4)? == 0 {
            return None;
        }
        let offset = u64::from_be_bytes(offsets.get(8..16)?.try_into().ok()?);
        usize::try_from(offset).ok()?
    };
    Some(offset..offset.checked_add(usize::try_from(size).ok()?)?)
}

fn mp4_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_be_bytes(bytes.get(offset..offset + 4)?.try_into().ok()?))
}

fn mp4_child<'a>(mut bytes: &'a [u8], kind: &[u8; 4], budget: &mut usize) -> Option<&'a [u8]> {
    while let Some((name, payload)) = take_mp4_box(&mut bytes, budget) {
        if name == kind {
            return Some(payload);
        }
    }
    None
}

fn take_mp4_box<'a>(bytes: &mut &'a [u8], budget: &mut usize) -> Option<(&'a [u8; 4], &'a [u8])> {
    let input = *bytes;
    let size = u32::from_be_bytes(input.get(..4)?.try_into().ok()?);
    let kind = input.get(4..8)?.try_into().ok()?;
    let (size, header) = match size {
        0 => (input.len(), 8),
        1 => (
            usize::try_from(u64::from_be_bytes(input.get(8..16)?.try_into().ok()?)).ok()?,
            16,
        ),
        size => (size as usize, 8),
    };
    let payload = input.get(header..size)?;
    *budget = budget.checked_sub(1)?;
    *bytes = input.get(size..)?;
    Some((kind, payload))
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_contracts::providers::{catalog::ModelProtocol, operations::ProviderOperation};

    fn veo() -> Model {
        Model {
            name: "Veo".into(),
            id: "veo-3.1-generate-preview".into(),
            endpoint: "https://generativelanguage.googleapis.com/v1beta/models/veo-3.1-generate-preview:predictLongRunning".into(),
            protocol: ModelProtocol::OpenAiCompatible,
            thinking_variants: vec![],
            supports_forced_tool_choice: false,
            operations: vec![ProviderOperation::VideoGeneration],
            capabilities: Default::default(),
            metadata: json!({}),
        }
    }

    #[test]
    fn text_video_sends_the_sdk_parameters_and_people_only_when_chosen() {
        let options = VideoOptions {
            size: "720x1280".into(),
            seconds: Some(6),
            people: VideoPeople::ProviderDefault,
        };
        let body = submit_body("a crab on a beach", &options, None).unwrap();
        assert_eq!(body["instances"][0]["prompt"], "a crab on a beach");
        assert!(body["instances"][0].get("image").is_none());
        assert_eq!(body["parameters"]["aspectRatio"], "9:16");
        assert_eq!(body["parameters"]["resolution"], "720p");
        assert_eq!(body["parameters"]["durationSeconds"], 6);
        assert_eq!(body["parameters"]["sampleCount"], 1);
        assert!(body["parameters"].get("numberOfVideos").is_none());
        assert!(body["parameters"].get("personGeneration").is_none());
        let all = VideoOptions {
            people: VideoPeople::AdultsAndChildren,
            ..options.clone()
        };
        let body = submit_body("a crab", &all, None).unwrap();
        assert_eq!(body["parameters"]["personGeneration"], "allow_all");
        let adults = VideoOptions {
            people: VideoPeople::AdultsOnly,
            ..options
        };
        let body = submit_body("a crab", &adults, None).unwrap();
        assert_eq!(body["parameters"]["personGeneration"], "allow_adult");
    }

    #[test]
    fn image_input_is_the_sdk_first_frame_and_stays_adults_only() {
        let options = VideoOptions::default();
        let body = submit_body("move", &options, Some(("image/png", b"png-bytes"))).unwrap();
        let image = &body["instances"][0]["image"];
        assert_eq!(
            image["bytesBase64Encoded"].as_str(),
            Some(STANDARD.encode(b"png-bytes").as_str())
        );
        assert_eq!(image["mimeType"], "image/png");
        assert!(image.get("inlineData").is_none());
        assert_eq!(body["parameters"]["aspectRatio"], "16:9");
        assert_eq!(body["parameters"]["personGeneration"], "allow_adult");
        let children = VideoOptions {
            people: VideoPeople::AdultsAndChildren,
            ..VideoOptions::default()
        };
        assert!(submit_body("move", &children, Some(("image/png", b"png-bytes"))).is_err());
        let unsupported = VideoOptions {
            size: "1920x1080".into(),
            seconds: Some(8),
            people: VideoPeople::ProviderDefault,
        };
        assert!(submit_body("move", &unsupported, None).is_err());
    }

    #[test]
    fn veo_takes_only_a_fixed_4_6_or_8_second_length() {
        let with = |seconds| VideoOptions {
            seconds,
            ..VideoOptions::default()
        };
        for fixed in [4, 6, 8] {
            assert!(submit_body("a crab", &with(Some(fixed)), None).is_ok());
        }
        assert!(submit_body("a crab", &with(None), None).is_err());
        assert!(submit_body("a crab", &with(Some(5)), None).is_err());
    }

    #[test]
    fn only_the_verified_veo_models_are_offered() {
        for verified in [
            "veo-3.1-generate-preview",
            "veo-3.1-fast-generate-preview",
            "veo-3.1-lite-generate-preview",
        ] {
            assert!(is_verified_model(verified), "{verified}");
        }
        for unverified in [
            "veo-3.0-generate-001",
            "veo-2.0-generate-001",
            "veo-3.1-generate-001",
            "veo-future-generate",
        ] {
            assert!(!is_verified_model(unverified), "{unverified}");
        }
    }

    #[test]
    fn job_names_are_bound_to_their_model_and_operations_collection() {
        let model = veo();
        assert!(check_job_name(&model, "models/veo-3.1-generate-preview/operations/abc-123").is_ok());
        assert!(check_job_name(&model, "models/veo-other/operations/abc").is_err());
        assert!(check_job_name(&model, "models/veo-3.1-generate-preview/operations/../../files/x").is_err());
        assert!(check_job_name(&model, "models/veo-3.1-generate-preview/operations/").is_err());
        assert!(check_job_name(&model, "https://evil.example/x").is_err());
    }

    #[test]
    fn requests_use_the_origin_discovery_recorded_and_never_embedded_credentials() {
        assert_eq!(
            api_base(&veo()).unwrap(),
            "https://generativelanguage.googleapis.com/v1beta"
        );
        let mut with_credentials = veo();
        with_credentials.endpoint =
            "https://user:secret@example.test/v1beta/models/veo:predictLongRunning".into();
        assert!(api_base(&with_credentials).is_err());
    }

    #[test]
    fn downloads_stay_on_the_provider_file_endpoint() {
        let base = "https://generativelanguage.googleapis.com/v1beta";
        let ok = reqwest::Url::parse(
            "https://generativelanguage.googleapis.com/v1beta/files/f1:download?alt=media",
        )
        .unwrap();
        assert!(check_download(base, &ok).is_ok());
        for refused in [
            "https://storage.example.test/v1beta/files/f1:download?alt=media",
            "http://generativelanguage.googleapis.com/v1beta/files/f1:download?alt=media",
            "https://user@generativelanguage.googleapis.com/v1beta/files/f1:download?alt=media",
            "https://generativelanguage.googleapis.com/v1beta/files/f1:download?alt=media&x=1",
            "https://generativelanguage.googleapis.com/v1beta/models/f1:download?alt=media",
        ] {
            let url = reqwest::Url::parse(refused).unwrap();
            assert!(check_download(base, &url).is_err(), "{refused}");
        }
    }

    #[test]
    fn veo_poll_and_download_require_a_real_video() {
        let video = include_bytes!("../../operations/media/service_tests/fixture-video.mp4");
        assert!(has_mp4_video(video));

        // Leave the description and mdat intact but remove the track's samples.
        let mut empty_track = video.to_vec();
        let stsz = video.windows(4).position(|kind| kind == b"stsz").unwrap();
        empty_track[stsz + 12..stsz + 16].fill(0);
        assert!(!has_mp4_video(&empty_track));

        // An offset into the file header, rather than the mdat payload, is invalid.
        let mut wrong_offset = video.to_vec();
        let stco = video.windows(4).position(|kind| kind == b"stco").unwrap();
        wrong_offset[stco + 12..stco + 16].fill(0);
        assert!(!has_mp4_video(&wrong_offset));

        assert!(matches!(parse_poll(&json!({"name": "x"})), VideoPoll::Running));
        assert!(matches!(
            parse_poll(&json!({"done": false})),
            VideoPoll::Running
        ));
        match parse_poll(&json!({
            "done": true,
            "response": {"generateVideoResponse": {"generatedSamples": [{"video": {"uri": "https://generativelanguage.googleapis.com/v1beta/files/f1:download?alt=media"}}]}}
        })) {
            VideoPoll::Done(file) => assert!(file.uri.ends_with("alt=media")),
            _ => panic!("a finished sample is done"),
        }
        match parse_poll(&json!({"done": true, "response": {"generateVideoResponse": {"raiMediaFilteredCount": 1}}})) {
            VideoPoll::Failed(reason) => assert!(reason.contains("safety filter")),
            _ => panic!("a filtered video fails"),
        }
        match parse_poll(&json!({"done": true, "error": {"code": 500, "message": "secret-detail"}})) {
            VideoPoll::Failed(reason) => assert!(!reason.contains("secret-detail")),
            _ => panic!("an operation error fails"),
        }
    }
}
