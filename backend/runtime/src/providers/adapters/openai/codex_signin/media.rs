//! Codex subscription media: image generation and file transcription. Requests
//! use the OAuth bearer, ChatGPT account and Codex identity headers that
//! `authenticate` adds. Each catalog entry carries its request URL as its
//! endpoint, and the backend chooses the underlying model.
//!
//! The image request and response follow openai/codex
//! `codex-rs/codex-api/src/images.rs` and `endpoint/images.rs` at commit
//! 51d66fd (2026-09-24). The transcription request is not in the codex-rs
//! sources that were read. Both requests were checked live against the Codex
//! backend on 2026-10-14. Transcription sends one multipart "file" part and
//! returns {"text", "asset_pointer", "asset_ttl":"30d", "asset_format"}, so the
//! backend keeps the audio for 30 days. The image backend can return a size other
//! than the requested one (a 1024x1024 request gave 1254x1254), so the requested
//! size is a hint here and is not checked.
use crate::configuration::media_settings::validate_image;
use crate::providers::adapter::{MediaCall, MediaFuture, ProviderAdapter};
use crate::providers::multipart;
use crate::providers::operations::media::{
    audio_input_format, authorized_request, decode_generated_image, json_response, reported_usage,
    Failure, OutputFile,
};
use kanto_contracts::media_settings::{
    ImageOptions, MediaKind, MediaUsage, TranscriptionOptions, TranscriptionResult,
};
use serde_json::{json, Value};

const IMAGE_RESPONSE_LIMIT: usize = 48 * 1024 * 1024;
const TRANSCRIPT_RESPONSE_LIMIT: usize = 1024 * 1024;

pub(super) fn generate_image<'a>(
    adapter: &'a dyn ProviderAdapter,
    call: MediaCall<'a>,
    prompt: &'a str,
    options: &'a ImageOptions,
) -> MediaFuture<'a, OutputFile> {
    Box::pin(async move {
        let body = image_body(call.model.id.as_str(), prompt, options)?;
        let request = authorized_request(adapter, call, call.model.endpoint.as_str())
            .await?
            .header("accept", "application/json")
            .json(&body);
        parse_image(&json_response(request, IMAGE_RESPONSE_LIMIT).await?)
    })
}

pub(super) fn transcribe<'a>(
    adapter: &'a dyn ProviderAdapter,
    call: MediaCall<'a>,
    mime: &'a str,
    bytes: &'a [u8],
    options: &'a TranscriptionOptions,
) -> MediaFuture<'a, (TranscriptionResult, MediaUsage)> {
    Box::pin(async move {
        // This endpoint has no timestamp or language fields. Refusing is more
        // honest than silently ignoring what the user asked for.
        if options.timestamps || options.language.is_some() {
            return Err(Failure::Unsupported);
        }
        let boundary = multipart::new_boundary();
        let body = transcription_body(&boundary, mime, bytes)?;
        let request = authorized_request(adapter, call, call.model.endpoint.as_str())
            .await?
            .header("accept", "application/json")
            .header(
                "content-type",
                format!("multipart/form-data; boundary={boundary}"),
            )
            .body(body);
        let raw = json_response(request, TRANSCRIPT_RESPONSE_LIMIT).await?;
        Ok((parse_transcript(&raw)?, MediaUsage::default()))
    })
}

fn image_body(model: &str, prompt: &str, options: &ImageOptions) -> Result<Value, Failure> {
    validate_image(options)?;
    if options.format != "png" {
        // The Codex image request has no output format field, and its image is PNG.
        return Err(Failure::Unsupported);
    }
    let mut body = json!({"prompt": prompt, "model": model, "n": 1});
    for (key, value) in [
        ("size", options.size.as_str()),
        ("quality", options.quality.as_str()),
        ("background", options.background.as_str()),
    ] {
        // "auto" is the backend default, so it is left out of the request.
        if value != "auto" {
            body[key] = json!(value);
        }
    }
    Ok(body)
}

/// One audio file part and no model field: the backend chooses the model.
fn transcription_body(boundary: &str, mime: &str, bytes: &[u8]) -> Result<Vec<u8>, Failure> {
    if bytes.is_empty() {
        return Err(Failure::Invalid);
    }
    let file_name = format!("input.{}", audio_input_format(mime)?);
    multipart::encode(boundary, &[], &[("file", file_name.as_str(), mime, bytes)])
}

fn parse_image(raw: &Value) -> Result<OutputFile, Failure> {
    let (bytes, format) = super::super::images::decode_image_envelope(raw)?;
    if format != image::ImageFormat::Png {
        return Err(Failure::Unknown);
    }
    decode_generated_image(&bytes, format)?;
    Ok(OutputFile {
        name: "generated-image.png".into(),
        content_type: "image/png".into(),
        bytes,
        usage: reported_usage(raw.get("usage"), MediaKind::Image),
    })
}

fn parse_transcript(raw: &Value) -> Result<TranscriptionResult, Failure> {
    let text = raw
        .get("text")
        .and_then(Value::as_str)
        .filter(|text| text.len() <= 512 * 1024)
        .ok_or(Failure::Unknown)?;
    Ok(TranscriptionResult {
        text: text.to_owned(),
        segments: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::operations::media::RefreshLocks;
    use base64::{engine::general_purpose::STANDARD, Engine as _};

    #[test]
    fn image_body_sends_only_options_that_are_not_auto() {
        let options = ImageOptions {
            size: "1536x1024".into(),
            ..Default::default()
        };
        let body = image_body("gpt-image-2", "a crab", &options).unwrap();
        assert_eq!(body["model"], "gpt-image-2");
        assert_eq!(body["prompt"], "a crab");
        assert_eq!(body["n"], 1);
        assert_eq!(body["size"], "1536x1024");
        assert!(body.get("quality").is_none());
        assert!(body.get("background").is_none());
        let jpeg = ImageOptions {
            format: "jpeg".into(),
            ..Default::default()
        };
        assert!(image_body("gpt-image-2", "x", &jpeg).is_err());
    }

    fn size(size: &str) -> ImageOptions {
        ImageOptions {
            size: size.into(),
            ..Default::default()
        }
    }

    #[test]
    fn image_response_must_be_one_png_in_b64_json() {
        let png = png_bytes();
        let encoded = STANDARD.encode(&png);
        let file = parse_image(&json!({"created": 1, "data": [{"b64_json": encoded}]})).unwrap();
        assert_eq!(file.content_type, "image/png");
        assert_eq!(file.bytes, png);
        assert!(parse_image(&json!({"data": [{"url": "https://private.example/x"}]})).is_err());
        assert!(parse_image(&json!({"data": []})).is_err());
        let two = json!({"data": [{"b64_json": encoded}, {"b64_json": encoded}]});
        assert!(parse_image(&two).is_err());
        let jpeg = {
            let mut jpeg = std::io::Cursor::new(Vec::new());
            image::DynamicImage::new_rgb8(1, 1)
                .write_to(&mut jpeg, image::ImageFormat::Jpeg)
                .unwrap();
            jpeg.into_inner()
        };
        let not_png = json!({"data": [{"b64_json": STANDARD.encode(jpeg)}]});
        assert!(parse_image(&not_png).is_err());
    }

    #[test]
    fn image_response_size_is_a_hint() {
        // The backend returns its own size (1254x1254 for a 1024x1024 request),
        // so the response is accepted whatever size was requested.
        let raw = json!({"data": [{"b64_json": STANDARD.encode(png_bytes())}]});
        assert!(parse_image(&raw).is_ok());
    }

    #[test]
    fn transcription_body_is_one_audio_file_without_a_model_field() {
        let body = transcription_body("boundary", "audio/wav", b"RIFF-bytes").unwrap();
        let text = String::from_utf8_lossy(&body);
        assert!(text.contains("name=\"file\"; filename=\"input.wav\""));
        assert!(text.contains("Content-Type: audio/wav"));
        assert!(!text.contains("name=\"model\""));
        assert!(transcription_body("boundary", "audio/wav", b"").is_err());
        assert!(transcription_body("boundary", "application/octet-stream", b"x").is_err());
    }

    #[test]
    fn transcript_response_reads_text_only() {
        let result = parse_transcript(&json!({"text": "hello"})).unwrap();
        assert_eq!(result.text, "hello");
        assert!(result.segments.is_empty());
        assert!(parse_transcript(&json!({"segments": []})).is_err());
    }

    fn png_bytes() -> Vec<u8> {
        let mut png = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgba8(1, 1)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        png.into_inner()
    }

    /// Reads one HTTP request: headers, then the body named by Content-Length.
    async fn read_request(socket: &mut tokio::net::TcpStream) -> String {
        use tokio::io::AsyncReadExt;
        let mut data = Vec::new();
        loop {
            let mut chunk = [0u8; 4096];
            let count = socket.read(&mut chunk).await.unwrap();
            assert!(count > 0, "client closed before sending its request");
            data.extend_from_slice(&chunk[..count]);
            if let Some(end) = data.windows(4).position(|window| window == b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&data[..end]).to_ascii_lowercase();
                let length = head
                    .lines()
                    .find_map(|line| line.strip_prefix("content-length:"))
                    .and_then(|value| value.trim().parse::<usize>().ok())
                    .unwrap_or(0);
                if data.len() >= end + 4 + length {
                    break;
                }
            }
        }
        String::from_utf8_lossy(&data).into_owned()
    }

    #[tokio::test]
    async fn media_requests_reach_the_codex_endpoints_with_codex_headers() {
        use tokio::io::AsyncWriteExt;
        let root = std::env::temp_dir().join(format!("kanto-codex-media-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let database = crate::storage::db::Database::connect("sqlite::memory:")
            .await
            .unwrap();
        crate::storage::db::migrations::canonical::migrate(&database)
            .await
            .unwrap();
        crate::providers::data::AdapterData::migrate(&database)
            .await
            .unwrap();
        crate::storage::db::queries::identity::create_initial_admin(
            &database, "owner", "owner", "fixture", 1,
        )
        .await
        .unwrap();
        let store = crate::storage::installed::DurableStore::from_test_database(
            database.clone(),
            root.clone(),
        );
        let resources = crate::resources::RuntimeResources::from_store(store, &root).unwrap();
        let caller = crate::identity::caller::test_support::caller(&resources, "owner")
            .await
            .unwrap();
        let custody = resources.credentials.clone();
        let settings =
            crate::configuration::network::NetworkSettings::new(database.clone(), custody);
        settings
            .save(
                &caller,
                kanto_contracts::network_settings::SaveNetworkSettingsRequest {
                    expected_revision: 0,
                    configuration: kanto_contracts::network_settings::NetworkConfiguration {
                        default_egress: kanto_contracts::network_settings::EgressBinding::Direct,
                        proxies: vec![],
                        overrides: vec![],
                    },
                },
            )
            .await
            .unwrap();
        let captured = settings
            .http_client(
                "owner",
                None,
                &crate::configuration::network::NetworkTarget::default(),
                1,
            )
            .await
            .unwrap();
        let client = crate::providers::data::AdapterClient::from_captured(
            captured,
            database.clone(),
            &super::super::ADAPTER,
        );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let png = png_bytes();
        let image_reply =
            json!({"created": 1, "data": [{"b64_json": STANDARD.encode(&png)}]}).to_string();
        let transcript_reply = json!({"text": "hello"}).to_string();
        let server = tokio::spawn(async move {
            let mut requests = Vec::new();
            for reply in [image_reply, transcript_reply] {
                let (mut socket, _) = listener.accept().await.unwrap();
                requests.push(read_request(&mut socket).await);
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    reply.len()
                );
                socket.write_all(head.as_bytes()).await.unwrap();
                socket.write_all(reply.as_bytes()).await.unwrap();
            }
            requests
        });

        let models = super::super::parse_models(&json!({"models":[{"slug":"gpt-test"}]})).unwrap();
        let mut image_model = models[1].clone();
        image_model.endpoint = format!("http://{address}/backend-api/codex/images/generations");
        let mut transcribe_model = models[2].clone();
        transcribe_model.endpoint = format!("http://{address}/backend-api/transcribe");
        let credential = json!({
            "kind": "openai_codex_oauth",
            "access_token": "fixture-access",
            "refresh_token": "fixture-refresh",
            "expires_at": 4102444800i64,
            "account_id": "acct-fixture",
            "email": null
        })
        .to_string();

        let locks = RefreshLocks::default();
        let file = super::super::ADAPTER
            .generate_image(
                MediaCall {
                    client: &client,
                    model: &image_model,
                    credential: &credential,
                    locks: &locks,
                },
                "a crab",
                &size("auto"),
            )
            .await
            .unwrap();
        assert_eq!(file.name, "generated-image.png");
        assert_eq!(file.bytes, png);

        let (transcript, _usage) = super::super::ADAPTER
            .transcribe(
                MediaCall {
                    client: &client,
                    model: &transcribe_model,
                    credential: &credential,
                    locks: &locks,
                },
                "audio/wav",
                b"RIFF-fixture",
                &TranscriptionOptions::default(),
            )
            .await
            .unwrap();
        assert_eq!(transcript.text, "hello");

        let requests = server.await.unwrap();
        let image_head = requests[0].to_ascii_lowercase();
        assert!(requests[0].starts_with("POST /backend-api/codex/images/generations HTTP/1.1"));
        assert!(image_head.contains("authorization: bearer fixture-access"));
        assert!(image_head.contains("chatgpt-account-id: acct-fixture"));
        assert!(image_head.contains("originator: codex_cli_rs"));
        assert!(image_head.contains("accept: application/json"));
        assert!(requests[0].contains("\"model\":\"gpt-image-2\""));
        assert!(requests[1].starts_with("POST /backend-api/transcribe HTTP/1.1"));
        assert!(requests[1].contains("name=\"file\"; filename=\"input.wav\""));
        assert!(!requests[1].contains("name=\"model\""));
        assert!(requests[1]
            .to_ascii_lowercase()
            .contains("authorization: bearer fixture-access"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
