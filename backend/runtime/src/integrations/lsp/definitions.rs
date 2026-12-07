//! Only this process's synchronized retained document has a grounded revision.
//! Even another retained file was not synchronized to this per-document server;
//! do not turn its disk-derived locations into guessed unsaved-buffer offsets.
use super::positions::{Encoding, Lines};
use anyhow::{ensure, Context, Result};
use kanto_contracts::projects::language::*;
use serde_json::Value;

pub(super) fn parse(
    encoding: Encoding,
    document: &DocumentVersion,
    path: &str,
    uri: &str,
    text: &str,
    response: &Value,
) -> Result<LanguageResult> {
    let values: &[Value] = if response.is_null() {
        &[]
    } else if let Some(values) = response.as_array() {
        values
    } else {
        ensure!(
            response.is_object() && response.get("uri").is_some(),
            "Invalid definition response."
        );
        std::slice::from_ref(response)
    };
    ensure!(values.len() <= 512, "Definition result limit exceeded.");
    let lines = Lines::new(text);
    let mut result = Vec::new();
    for value in values {
        let link = value.get("targetUri").is_some();
        let target = value
            .get(if link { "targetUri" } else { "uri" })
            .and_then(Value::as_str)
            .context("Invalid definition target URI.")?;
        if target != uri {
            return Ok(LanguageResult::Unavailable { reason: "Definition target is not synchronized to this exact retained document revision; cross-document targets are unavailable.".into() });
        }
        let range = if link {
            let target_range = lines.range(encoding, &value["targetRange"])?;
            let selection = lines.range(encoding, &value["targetSelectionRange"])?;
            ensure!(
                selection.start >= target_range.start && selection.end <= target_range.end,
                "Definition selection is outside its target range."
            );
            if let Some(origin) = value.get("originSelectionRange") {
                lines.range(encoding, origin)?;
            }
            selection
        } else {
            lines.range(encoding, &value["range"])?
        };
        result.push(DefinitionLocation {
            document: document.clone(),
            path: path.into(),
            range,
        });
    }
    Ok(LanguageResult::Definitions(result))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn document() -> DocumentVersion {
        DocumentVersion {
            scope: LanguageScope {
                runtime_id: "r".into(),
                project_directory_id: "p".into(),
                client_epoch: "e".into(),
                chat_id: Some(1),
            },
            document_id: "retained".into(),
            revision: 7,
        }
    }
    #[test]
    fn locations_links_null_and_all_encodings_are_revision_bound() {
        for (encoding, end) in [
            (Encoding::Utf8, 6),
            (Encoding::Utf16, 3),
            (Encoding::Utf32, 2),
        ] {
            let range = json!({"start":{"line":0,"character":0},"end":{"line":0,"character":end}});
            for response in [
                json!({"uri":"file:///root/a","range":range}),
                json!([{"uri":"file:///root/a","range":range}]),
                json!([{"targetUri":"file:///root/a","targetRange":range,"targetSelectionRange":range,"originSelectionRange":range}]),
            ] {
                assert_eq!(
                    parse(
                        encoding,
                        &document(),
                        "a",
                        "file:///root/a",
                        "é🙂",
                        &response
                    )
                    .unwrap(),
                    LanguageResult::Definitions(vec![DefinitionLocation {
                        document: document(),
                        path: "a".into(),
                        range: ByteRange { start: 0, end: 6 }
                    }])
                );
            }
        }
        for value in [Value::Null, json!([])] {
            assert_eq!(
                parse(
                    Encoding::Utf16,
                    &document(),
                    "a",
                    "file:///root/a",
                    "",
                    &value
                )
                .unwrap(),
                LanguageResult::Definitions(vec![])
            );
        }
    }
    #[test]
    fn foreign_uris_and_malformed_ranges_never_become_empty_success() {
        for uri in [
            "file:///secret",
            "https://outside/",
            "file:///root/b",
            "file:///root/../a",
        ] {
            assert!(matches!(
                parse(
                    Encoding::Utf16,
                    &document(),
                    "a",
                    "file:///root/a",
                    "x",
                    &json!({"uri":uri,"range":{}})
                )
                .unwrap(),
                LanguageResult::Unavailable { .. }
            ));
        }
        for value in [
            json!(false),
            json!({}),
            json!([{}]),
            json!({"uri":"file:///root/a","range":{"start":{"line":0,"character":0},"end":{"line":2,"character":0}}}),
        ] {
            assert!(parse(
                Encoding::Utf16,
                &document(),
                "a",
                "file:///root/a",
                "x",
                &value
            )
            .is_err());
        }
    }
}
