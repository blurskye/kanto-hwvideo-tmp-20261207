/// Validate text incrementally without loading a large document into memory.
pub(super) fn validate_text(file: &std::fs::File) -> anyhow::Result<bool> {
    let mut buffer = [0u8; 64 * 1024 + 4];
    let mut offset = 0;
    let mut carry = 0;
    loop {
        let n = super::blob_store::files::read_at(file, &mut buffer[carry..], offset)?;
        if n == 0 {
            return Ok(carry == 0);
        }
        offset += n as u64;
        let end = carry + n;
        match std::str::from_utf8(&buffer[..end]) {
            Ok(_) => carry = 0,
            Err(error) if error.error_len().is_none() => {
                let start = error.valid_up_to();
                buffer.copy_within(start..end, 0);
                carry = end - start;
            }
            Err(_) => return Ok(false),
        }
    }
}

pub(super) fn clean_metadata(name: &str, content_type: &str) -> (String, String) {
    use std::path::Path;
    let basename = name.rsplit(['/', '\\']).next().unwrap_or_default().trim();
    let basename = if basename.is_empty() {
        "attachment"
    } else {
        basename
    };
    let extension = Path::new(basename)
        .extension()
        .and_then(|value| value.to_str());
    let content_type = media_type(content_type)
        .filter(|value| value != "application/octet-stream")
        .unwrap_or_else(|| infer_content_type(extension.unwrap_or_default()));

    let name = if basename.chars().count() <= 255 {
        basename.to_owned()
    } else if let Some(suffix) = extension.filter(|suffix| suffix.chars().count() <= 16) {
        let stem = &basename[..basename.len() - suffix.len() - 1];
        let mut name: String = stem.chars().take(254 - suffix.chars().count()).collect();
        name.push('.');
        name.push_str(suffix);
        name
    } else {
        basename.chars().take(255).collect()
    };
    (name, content_type)
}

// Store only the MIME essence; validate the supplied parameters before discarding them.
fn media_type(value: &str) -> Option<String> {
    fn token(c: char) -> bool {
        c.is_ascii_alphanumeric() || "!#$%&'*+-.^`_|~".contains(c)
    }

    if value.chars().any(|c| c.is_control() && c != '\t') {
        return None;
    }
    let value = value.trim_matches([' ', '\t']);
    let (essence, mut parameters) = value.split_once(';').unwrap_or((value, ""));
    let essence = essence.trim_end_matches([' ', '\t']);
    let (kind, subtype) = essence.split_once('/')?;
    if kind.is_empty()
        || subtype.is_empty()
        || kind == "*"
        || subtype == "*"
        || !kind.chars().all(token)
        || !subtype.chars().all(token)
        || value.ends_with(';')
    {
        return None;
    }
    while !parameters.is_empty() {
        let parameter = parameters.trim_start_matches([' ', '\t']);
        let name = parameter.trim_start_matches(token);
        if name.len() == parameter.len() {
            return None;
        }
        let value = name.strip_prefix('=')?;
        let end = if let Some(quoted) = value.strip_prefix('"') {
            let mut escaped = false;
            let end = quoted.char_indices().find_map(|(index, c)| {
                if c == '"' && !escaped {
                    return Some(index);
                }
                escaped = c == '\\' && !escaped;
                None
            })?;
            &quoted[end + 1..]
        } else {
            let end = value.trim_start_matches(token);
            if end.len() == value.len() {
                return None;
            }
            end
        };
        let end = end.trim_start_matches([' ', '\t']);
        if end.is_empty() {
            break;
        }
        parameters = end.strip_prefix(';')?;
    }
    Some(essence.to_ascii_lowercase())
}

fn infer_content_type(extension: &str) -> String {
    let extension = extension.to_ascii_lowercase();
    if let Some(kind) = match extension.as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        "pdf" => Some("application/pdf"),
        "mp3" => Some("audio/mpeg"),
        "wav" => Some("audio/wav"),
        "m4a" => Some("audio/mp4"),
        "ogg" | "oga" => Some("audio/ogg"),
        "flac" => Some("audio/flac"),
        "mp4" | "m4v" => Some("video/mp4"),
        "webm" => Some("video/webm"),
        "mov" => Some("video/quicktime"),
        "zip" => Some("application/zip"),
        _ => None,
    } {
        return kind.into();
    }
    if matches!(
        extension.as_str(),
        "txt"
            | "md"
            | "rs"
            | "js"
            | "jsx"
            | "ts"
            | "tsx"
            | "json"
            | "toml"
            | "yaml"
            | "yml"
            | "xml"
            | "html"
            | "css"
            | "py"
            | "go"
            | "c"
            | "cc"
            | "cpp"
            | "h"
            | "sh"
            | "sql"
            | "csv"
            | "log"
            | "srt"
            | "vtt"
    ) {
        "text/plain".to_owned()
    } else {
        "application/octet-stream".to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_client_paths_from_attachment_names() {
        assert_eq!(
            clean_metadata(r"C:\\fakepath\\notes.txt", "").0,
            "notes.txt"
        );
        assert_eq!(clean_metadata("../../notes.txt", "").0, "notes.txt");
    }

    #[test]
    fn infers_text_for_source_files() {
        assert_eq!(
            clean_metadata("main.rs", "application/octet-stream").1,
            "text/plain"
        );
        let (name, kind) = clean_metadata(
            &format!("{}.png", "あ".repeat(255)),
            "application/octet-stream",
        );
        assert_eq!(name.chars().count(), 255);
        assert!(name.ends_with(".png"));
        assert_eq!(kind, "image/png");
        assert_eq!(
            clean_metadata("json", "not a MIME type").1,
            "application/octet-stream"
        );
        assert_eq!(clean_metadata("mp4", "").1, "application/octet-stream");
        assert_eq!(
            clean_metadata("file", "Text/Plain; charset=\"utf-8\"").1,
            "text/plain"
        );
    }
}
