//! The `---` header of a markdown file, as used by `SKILL.md` and agent files.
//! Only the shapes those files use are understood: `key: value`, quoted values,
//! folded or literal blocks (`>` and `|`) and `- item` lists.

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Document {
    fields: Vec<(String, Vec<String>)>,
    pub body: String,
}

impl Document {
    /// The value of a key, with list items joined by commas.
    pub fn text(&self, key: &str) -> Option<String> {
        self.fields
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, values)| values.join(", "))
            .filter(|value| !value.is_empty())
    }

    /// The items of a key written as `a, b`, `[a, b]` or as a `- a` list.
    pub fn list(&self, key: &str) -> Option<Vec<String>> {
        let (_, values) = self.fields.iter().find(|(name, _)| name == key)?;
        Some(
            values
                .iter()
                .map(|value| value.trim().trim_start_matches('[').trim_end_matches(']'))
                .flat_map(|value| value.split(','))
                .map(|item| unquote(item.trim()))
                .filter(|item| !item.is_empty())
                .collect(),
        )
    }
}

/// None when the text has no complete, valid `---` header.
pub fn parse(text: &str) -> Option<Document> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text.split_inclusive('\n');
    let first = lines.next()?;
    if first.trim_end() != "---" {
        return None;
    }
    let mut header = Vec::new();
    let mut body = None;
    let mut consumed = first.len();
    for line in lines {
        consumed += line.len();
        if line.trim_end() == "---" {
            body = Some(text.get(consumed..).unwrap_or("").to_owned());
            break;
        }
        header.push(line.trim_end_matches(['\r', '\n']));
    }
    let body = body?;
    let mut fields: Vec<(String, Vec<String>)> = Vec::new();
    let mut keys = std::collections::BTreeSet::new();
    let mut block: Option<(bool, Vec<String>)> = None;
    let mut dash_list = false;
    let mut plain_description = false;
    for line in header {
        if line.trim().is_empty() {
            if let Some((_, lines)) = block.as_mut() {
                lines.push(String::new());
            }
            continue;
        }
        let indented = line.starts_with([' ', '\t']);
        let item = line.trim();
        if item.starts_with('#') && !(indented && block.is_some()) {
            continue;
        }
        if indented || item.starts_with("- ") {
            let (key, values) = fields.last_mut()?;
            if let Some((_, lines)) = block.as_mut() {
                if !indented {
                    return None;
                }
                lines.push(item.to_owned());
            } else if dash_list && item.starts_with("- ") {
                let item = item.strip_prefix("- ")?.trim();
                let item = if key == "tools" {
                    let item = strip_comment(item);
                    if !valid_tool_item(item) {
                        return None;
                    }
                    item
                } else {
                    item
                };
                values.push(unquote(item));
            } else if indented && plain_description {
                let item = strip_comment(item);
                // A leading dash is text in an indented plain continuation.
                if item.match_indices(':').any(|(index, _)| {
                    item[index + 1..]
                        .chars()
                        .next()
                        .is_none_or(char::is_whitespace)
                }) {
                    return None;
                }
                let description = values.last_mut()?;
                description.push(' ');
                description.push_str(item);
            } else if matches!(key.as_str(), "tools" | "model" | "name" | "description") {
                return None;
            }
            continue;
        }
        if let Some((folded, lines)) = block.take() {
            if let Some((_, values)) = fields.last_mut() {
                *values = vec![lines.join(if folded { " " } else { "\n" })];
            }
        }
        let (key, value) = line.split_once(':')?;
        let key = unquote(key.trim());
        if key.is_empty()
            || !key
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
            || !keys.insert(key.clone())
        {
            return None;
        }
        let value = value.trim();
        let value = if matches!(key.as_str(), "tools" | "description") {
            strip_comment(value)
        } else {
            value
        };
        let scalar = unquote(value);
        let block_marker = matches!(value, ">" | ">-" | ">+" | "|" | "|-" | "|+");
        plain_description = key == "description"
            && !value.is_empty()
            && !block_marker
            && !value.starts_with(['"', '\'', '[', '{']);
        if key == "tools" && !valid_tool_list(&scalar) {
            return None;
        }
        if key == "model"
            && (scalar.trim().is_empty()
                || block_marker
                || value.starts_with(['[', '{'])
                || (value.starts_with(['"', '\'']) && scalar == value))
        {
            return None;
        }
        dash_list = value.is_empty() && !matches!(key.as_str(), "name" | "description" | "model");
        if block_marker {
            block = Some((value.starts_with('>'), Vec::new()));
            fields.push((key, Vec::new()));
        } else if value.is_empty() {
            fields.push((key, Vec::new()));
        } else {
            fields.push((key, vec![scalar]));
        }
    }
    if let Some((folded, lines)) = block {
        if let Some((_, values)) = fields.last_mut() {
            *values = vec![lines.join(if folded { " " } else { "\n" })];
        }
    }
    Some(Document { fields, body })
}

fn valid_tool_list(value: &str) -> bool {
    let items = if let Some(inner) = value.strip_prefix('[') {
        let Some(inner) = inner.strip_suffix(']') else {
            return false;
        };
        let inner = inner.trim();
        inner.strip_suffix(',').unwrap_or(inner).trim_end()
    } else {
        value
    };
    items.is_empty() || items.split(',').all(|item| valid_tool_item(item.trim()))
}

fn valid_tool_item(item: &str) -> bool {
    crate::providers::validate_tool_name(&unquote(item)).is_ok()
}

fn strip_comment(value: &str) -> &str {
    let mut quote = None;
    let mut escaped = false;
    let mut previous = None;
    for (index, ch) in value.char_indices() {
        match quote {
            Some('"') if escaped => escaped = false,
            Some('"') if ch == '\\' => escaped = true,
            Some(delimiter) if ch == delimiter => quote = None,
            None if ch == '#' && previous.is_none_or(char::is_whitespace) => {
                return value[..index].trim_end();
            }
            None if matches!(ch, '"' | '\'')
                && previous.is_none_or(|c: char| c.is_whitespace() || matches!(c, '[' | ',')) =>
            {
                quote = Some(ch);
            }
            _ => {}
        }
        previous = Some(ch);
    }
    value
}

fn unquote(value: &str) -> String {
    for quote in ['"', '\''] {
        if let Some(inner) = value
            .strip_prefix(quote)
            .and_then(|rest| rest.strip_suffix(quote))
        {
            return inner.to_owned();
        }
    }
    value.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_plain_quoted_folded_and_list_fields() {
        let doc = parse(
            "---\nname: reviewer\ndescription: \"Reviews code: carefully\"\ntools: Read, Grep, Bash\nnotes: >\n  one\n  two\nmodel: sonnet\n---\nBody text\n",
        )
        .unwrap();
        assert_eq!(doc.text("name").as_deref(), Some("reviewer"));
        assert_eq!(
            doc.text("description").as_deref(),
            Some("Reviews code: carefully")
        );
        assert_eq!(doc.list("tools").unwrap(), ["Read", "Grep", "Bash"]);
        assert_eq!(doc.text("notes").as_deref(), Some("one two"));
        assert_eq!(doc.text("model").as_deref(), Some("sonnet"));
        assert_eq!(doc.body, "Body text\n");
    }

    #[test]
    fn block_paragraphs_survive_unindented_blank_lines() {
        for (marker, expected) in [
            ("|", "First paragraph\n\nSecond paragraph"),
            (">", "First paragraph  Second paragraph"),
        ] {
            let doc = parse(&format!(
                "---\ndescription: {marker}\n  First paragraph\n\n  Second paragraph\nname: example\n---\n"
            ))
            .unwrap();
            assert_eq!(doc.text("description").as_deref(), Some(expected));
            assert_eq!(doc.text("name").as_deref(), Some("example"));
        }
    }

    #[test]
    fn reads_inline_lists() {
        let doc = parse("---\ntools: [Read, \"Grep\"] # search tools\n---\n").unwrap();
        assert_eq!(doc.list("tools").unwrap(), ["Read", "Grep"]);
    }

    #[test]
    fn reads_dash_lists_and_crlf_files() {
        let doc = parse(
            "---\r\nname: a\r\ndescription: Reviews code\r\n  and suggests fixes\r\n  - especially for migrations.\r\ntools: # allowed tools\r\n  - Read # inspect\r\n  - \"Edit\" # fix\r\n---\r\nBody\r\n",
        )
        .unwrap();
        assert_eq!(
            doc.text("description").as_deref(),
            Some("Reviews code and suggests fixes - especially for migrations.")
        );
        assert_eq!(doc.list("tools").unwrap(), ["Read", "Edit"]);
        assert_eq!(doc.body, "Body\r\n");
    }

    #[test]
    fn text_without_a_header_or_closing_line_is_not_a_document() {
        assert!(parse("# Just markdown\n").is_none());
        assert!(parse("---\nname: a\nno end").is_none());
    }
}
