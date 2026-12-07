//! Decode protocol insertion semantics on the backend, never by guessing from
//! dollar characters in frontend source. Unsupported items remain inspectable.
use super::{
    positions::{wire_index, Encoding, Lines},
    session::{optional_string, string},
};
use anyhow::{ensure, Context, Result};
use kanto_contracts::projects::language::{CompletionItem, TextEdit};
use serde_json::Value;

pub(super) fn item(
    encoding: Encoding,
    lines: &Lines<'_>,
    offset: u32,
    value: &Value,
) -> Result<CompletionItem> {
    let label = string(value, "label")?;
    let detail = optional_string(value, "detail")?;
    let format = integer(value, "insertTextFormat")?;
    let mode = integer(value, "insertTextMode")?;
    ensure!(
        matches!(format, 1 | 2) && matches!(mode, 1 | 2),
        "Invalid completion insertion format or mode."
    );
    let additional = match value.get("additionalTextEdits") {
        None => false,
        Some(edits) => !edits
            .as_array()
            .context("Invalid additional completion edits.")?
            .is_empty(),
    };
    if format != 1
        || mode != 1
        || additional
        || value.get("command").is_some()
        || value.get("textEditText").is_some()
        || value
            .get("textEdit")
            .is_some_and(|edit| edit.get("insert").is_some() || edit.get("replace").is_some())
    {
        return Ok(read_only(
            label,
            detail,
            "Unavailable: completion requires unsupported snippets, commands, indentation or additional edits.",
        ));
    }
    let edit = if let Some(edit) = value.get("textEdit") {
        let wire = &edit["range"];
        let range = lines.range(encoding, wire)?;
        if wire_index(&wire["start"], "line")? != wire_index(&wire["end"], "line")?
            || offset < range.start
            || offset > range.end
        {
            return Ok(read_only(
                label,
                detail,
                "Unavailable: completion edit must be on one line and include the cursor.",
            ));
        }
        Some(TextEdit {
            range,
            text: string(edit, "newText")?,
        })
    } else {
        None
    };
    // LSP's explicit default: absent insertText uses label. Dollar characters
    // in PlainText are literal source, not a request to expand a snippet.
    let insert_text = Some(optional_string(value, "insertText")?.unwrap_or_else(|| label.clone()));
    Ok(CompletionItem {
        label,
        detail,
        insert_text,
        edit,
    })
}

fn read_only(label: String, detail: Option<String>, reason: &str) -> CompletionItem {
    CompletionItem {
        label,
        detail: Some(detail.map_or_else(|| reason.into(), |detail| format!("{detail}\n{reason}"))),
        insert_text: None,
        edit: None,
    }
}

fn integer(value: &Value, key: &str) -> Result<u64> {
    match value.get(key) {
        None => Ok(1),
        Some(value) => value
            .as_u64()
            .context("Invalid completion insertion option."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn plain_text_and_label_defaults_preserve_literal_template_source() {
        for text in ["console", "${name}", "$0", "é🙂"] {
            let value = item(Encoding::Utf16, &Lines::new(""), 0, &json!({"label":text})).unwrap();
            assert_eq!(value.insert_text.as_deref(), Some(text));
        }
        let value = item(Encoding::Utf16, &Lines::new("é"), 2, &json!({"label":"template", "insertTextFormat":1,
            "additionalTextEdits":[], "textEdit":{"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":1}},"newText":"${name}"}})).unwrap();
        assert_eq!(value.edit.unwrap().text, "${name}");
    }
    #[test]
    fn unsupported_items_are_read_only_without_hiding_supported_siblings() {
        for extra in [
            json!({"insertTextFormat":2}),
            json!({"insertTextMode":2}),
            json!({"command":{}}),
            json!({"additionalTextEdits":[{}]}),
            json!({"textEdit":{"insert":{},"replace":{}}}),
        ] {
            let mut value =
                json!({"label":"kept label","detail":"kept detail","insertText":"${1:snippet}"});
            for (key, data) in extra.as_object().unwrap() {
                value[key] = data.clone();
            }
            let decoded = item(Encoding::Utf16, &Lines::new(""), 0, &value).unwrap();
            assert_eq!(decoded.label, "kept label");
            assert!(decoded
                .detail
                .unwrap()
                .starts_with("kept detail\nUnavailable:"));
            assert!(decoded.edit.is_none() && decoded.insert_text.is_none());
        }
        for bad in [json!("2"), json!(null), json!(99)] {
            assert!(item(
                Encoding::Utf16,
                &Lines::new(""),
                0,
                &json!({"label":"x","insertTextFormat":bad})
            )
            .is_err());
        }
    }
}
