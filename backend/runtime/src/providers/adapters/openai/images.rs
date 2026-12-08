//! OpenAI image generation and editing for gpt-image models. Image input to chat
//! is unrelated. Wire source: openai-python v1.109.1 image_generate_params.py.
use crate::configuration::media_settings::validate_image;
use crate::providers::adapter::{MediaCall, MediaFuture};
use crate::providers::api_key::ApiKeyProtocolAdapter;
use crate::providers::multipart;
use crate::providers::operations::media::{
    authorized_request, check_generated_image, decode_generated_image, image_input_dimensions,
    json_response, reported_usage, Failure, OutputFile,
};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use kanto_contracts::media_settings::{ImageOptions, MediaKind};
use serde_json::{json, Value};

const GENERATIONS_ENDPOINT: &str = "https://api.openai.com/v1/images/generations";
const EDITS_ENDPOINT: &str = "https://api.openai.com/v1/images/edits";
const RESPONSE_LIMIT: usize = 48 * 1024 * 1024;

pub(crate) fn generate<'a>(
    adapter: &'a ApiKeyProtocolAdapter,
    call: MediaCall<'a>,
    prompt: &'a str,
    options: &'a ImageOptions,
) -> MediaFuture<'a, OutputFile> {
    Box::pin(async move {
        let body = body(call.model.id.as_str(), prompt, options)?;
        let request = authorized_request(adapter, call, GENERATIONS_ENDPOINT)
            .await?
            .json(&body);
        parse(&json_response(request, RESPONSE_LIMIT).await?, options)
    })
}

pub(crate) fn edit<'a>(
    adapter: &'a ApiKeyProtocolAdapter,
    call: MediaCall<'a>,
    prompt: &'a str,
    input: (&'a str, &'a [u8]),
    mask: Option<(&'a str, &'a [u8])>,
    options: &'a ImageOptions,
) -> MediaFuture<'a, OutputFile> {
    Box::pin(async move {
        body(call.model.id.as_str(), prompt, options)?;
        let dimensions = image_input_dimensions(input.0, input.1)?;
        let image_name = format!("input.{}", image_extension(input.0));
        let mut files = vec![("image", image_name.as_str(), input.0, input.1)];
        if let Some(mask) = mask {
            if mask.0 != "image/png" || mask.1.len() >= 4 * 1024 * 1024 {
                return Err(Failure::Invalid);
            }
            let decoded = decode_generated_image(mask.1, image::ImageFormat::Png)
                .map_err(|_| Failure::Invalid)?;
            if (decoded.width(), decoded.height()) != dimensions || !decoded.color().has_alpha() {
                return Err(Failure::Invalid);
            }
            files.push(("mask", "input.png", mask.0, mask.1));
        }
        let boundary = multipart::new_boundary();
        let fields = [
            ("model", call.model.id.as_str()),
            ("prompt", prompt),
            ("n", "1"),
            ("size", options.size.as_str()),
            ("quality", options.quality.as_str()),
            ("output_format", options.format.as_str()),
            ("background", options.background.as_str()),
        ];
        let body = multipart::encode(&boundary, &fields, &files)?;
        let request = authorized_request(adapter, call, EDITS_ENDPOINT)
            .await?
            .header(
                "content-type",
                format!("multipart/form-data; boundary={boundary}"),
            )
            .body(body);
        parse(&json_response(request, RESPONSE_LIMIT).await?, options)
    })
}

fn image_extension(mime: &str) -> &'static str {
    match mime {
        "image/png" => "png",
        "image/jpeg" => "jpeg",
        _ => "webp",
    }
}

fn body(model: &str, prompt: &str, options: &ImageOptions) -> Result<Value, Failure> {
    validate_image(options)?;
    Ok(json!({"model":model,"prompt":prompt,"n":1,"size":options.size,"quality":options.quality,"output_format":options.format,"background":options.background}))
}

pub(super) fn decode_image_envelope(raw: &Value) -> Result<(Vec<u8>, image::ImageFormat), Failure> {
    let data = raw
        .get("data")
        .and_then(Value::as_array)
        .filter(|a| a.len() == 1)
        .ok_or(Failure::Unknown)?;
    let encoded = data[0]
        .get("b64_json")
        .and_then(Value::as_str)
        .filter(|s| s.len() <= 44 * 1024 * 1024)
        .ok_or(Failure::Unknown)?;
    let bytes = STANDARD.decode(encoded).map_err(|_| Failure::Unknown)?;
    let format = image::guess_format(&bytes).map_err(|_| Failure::Unknown)?;
    Ok((bytes, format))
}

fn parse(raw: &Value, options: &ImageOptions) -> Result<OutputFile, Failure> {
    let (bytes, format) = decode_image_envelope(raw)?;
    let (expected, content_type) = match options.format.as_str() {
        "png" => (image::ImageFormat::Png, "image/png"),
        "jpeg" => (image::ImageFormat::Jpeg, "image/jpeg"),
        "webp" => (image::ImageFormat::WebP, "image/webp"),
        _ => return Err(Failure::Invalid),
    };
    if format != expected {
        return Err(Failure::Unknown);
    }
    check_generated_image(&bytes, format, &options.size)?;
    Ok(OutputFile {
        name: format!("generated-image.{}", options.format),
        content_type: content_type.into(),
        bytes,
        usage: reported_usage(raw.get("usage"), MediaKind::Image),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generation_has_explicit_model_and_exact_prompt_not_chat_envelope() {
        let value = body("gpt-image-2", "字🦀\r\nfinal\n", &Default::default()).unwrap();
        assert_eq!(value["model"], "gpt-image-2");
        assert_eq!(value["prompt"], "字🦀\r\nfinal\n");
        assert_eq!(value["n"], 1);
        assert!(value.get("messages").is_none());
    }

    #[test]
    fn image_input_cannot_be_markup_or_inferred_from_a_filename() {
        assert!(image_input_dimensions("image/png", b"<svg><script/></svg>").is_err());
        assert!(image_input_dimensions("image/unknown", b"fake").is_err());
    }

    #[test]
    fn url_or_empty_response_is_not_a_durable_artifact() {
        assert!(parse(
            &json!({"data":[{"url":"https://private.example/x"}]}),
            &Default::default()
        )
        .is_err());
        assert!(parse(&json!({"data":[]}), &Default::default()).is_err());
    }

    #[test]
    fn bounded_valid_image_decodes_into_custody_bytes() {
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgba8(1, 1)
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        let raw = json!({"data":[{"b64_json":STANDARD.encode(bytes.get_ref())}]});
        assert!(parse(&raw, &Default::default()).is_err());
        let options = ImageOptions {
            size: "auto".into(),
            ..Default::default()
        };
        let file = parse(&raw, &options).unwrap();
        assert_eq!(file.bytes, bytes.into_inner());
        assert_eq!(file.content_type, "image/png");
    }
}
