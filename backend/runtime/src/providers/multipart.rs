//! multipart/form-data framing for provider upload requests. Each adapter names
//! its own fields and files; this module frames the bytes and refuses any name,
//! type or value that could inject a header or end the body early.
use crate::configuration::media_settings::Failure;

/// A boundary for one request body. It only has to be unique within that body.
pub(crate) fn new_boundary() -> String {
    format!("kanto-{:032x}", rand::random::<u128>())
}

/// Text fields, then file parts, in the order given. A file part is
/// `(field name, file name, content type, bytes)`.
pub(crate) fn encode(
    boundary: &str,
    fields: &[(&str, &str)],
    files: &[(&str, &str, &str, &[u8])],
) -> Result<Vec<u8>, Failure> {
    if boundary.is_empty()
        || boundary.len() > 80
        || !boundary
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return Err(Failure::Invalid);
    }
    let mut body = Vec::new();
    for (name, value) in fields {
        if !plain_token(name) || value.len() > 128 * 1024 || value.contains(boundary) {
            return Err(Failure::Invalid);
        }
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
            )
            .as_bytes(),
        );
    }
    for (name, file_name, content_type, bytes) in files {
        if !plain_token(name)
            || !plain_token(file_name)
            || !plain_token(content_type)
            || contains(bytes, boundary.as_bytes())
        {
            return Err(Failure::Invalid);
        }
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"; filename=\"{file_name}\"\r\nContent-Type: {content_type}\r\n\r\n"
            )
            .as_bytes(),
        );
        body.extend_from_slice(bytes);
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    Ok(body)
}

/// Names and types use letters, digits and a few separators. Quotes, spaces and
/// line breaks are never allowed.
fn plain_token(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 255
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_./[]+".contains(&b))
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_bytes_stay_exact_and_names_cannot_inject_headers() {
        let bytes: &[u8] = b"\x00\xff\r\n\xf0\x9f\xa6\x80";
        let body = encode(
            "boundary",
            &[("model", "whisper-1")],
            &[("file", "input.wav", "audio/wav", bytes)],
        )
        .unwrap();
        assert!(contains(&body, bytes));
        assert!(String::from_utf8_lossy(&body).contains("name=\"model\"\r\n\r\nwhisper-1\r\n"));
        assert!(encode("boundary", &[], &[("file", "a\"b", "audio/wav", bytes)]).is_err());
        assert!(encode(
            "boundary",
            &[],
            &[("file", "input.wav", "audio/wav\r\nX: 1", bytes)]
        )
        .is_err());
        assert!(encode("boundary", &[("prompt", "a plain prompt")], &[]).is_ok());
        assert!(encode("boundary", &[("prompt", "x boundary y")], &[]).is_err());
    }
}
