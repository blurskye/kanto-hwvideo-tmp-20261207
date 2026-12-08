//! The `kanto://editor` link: a file in a project, as chat messages carry it.
//!
//! `kanto://editor?project=<id>&path=<relative path>` names a file by its project directory and
//! its path inside it, percent-encoded. Without `path` the link names the project's editor only.

use kanto_contracts::projects::editor::FileTarget;
use std::ops::Range;

const PREFIX: &str = "kanto://editor?";

/// What a `kanto://editor` link opens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditorLink {
    pub project: String,
    pub path: Option<String>,
}

impl EditorLink {
    /// The link's target, or `None` for any other address and for a project or path the editor
    /// cannot open. A repeated key is refused rather than guessed at. Unknown keys are ignored.
    pub fn parse(url: &str) -> Option<Self> {
        let url = url.trim();
        let prefix = url.get(..PREFIX.len())?;
        if !prefix.eq_ignore_ascii_case(PREFIX) {
            return None;
        }
        let query = &url[PREFIX.len()..];
        let mut project = None;
        let mut path = None;
        for pair in query.split('&') {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            let slot = match key {
                "project" => &mut project,
                "path" => &mut path,
                _ => continue,
            };
            if slot.is_some() {
                return None;
            }
            *slot = Some(percent_decode(value)?);
        }
        let project = project?;
        let path = path.filter(|path| !path.is_empty());
        FileTarget {
            project_directory_id: project.clone(),
            path: path.clone().unwrap_or_else(|| "a".into()),
        }
        .valid()
        .then_some(Self { project, path })
    }
}

/// Editor links in prose, with byte ranges that leave surrounding punctuation out.
pub fn bare_links(text: &str) -> impl Iterator<Item = (Range<usize>, EditorLink)> + '_ {
    let lower = text.to_ascii_lowercase();
    let mut search = 0;
    std::iter::from_fn(move || {
        while let Some(offset) = lower[search..].find(PREFIX) {
            let start = search + offset;
            search = start + PREFIX.len();
            if text[..start]
                .chars()
                .next_back()
                .is_some_and(char::is_alphanumeric)
            {
                continue;
            }
            let end = text[start..]
                .find(|c: char| {
                    c.is_whitespace()
                        || matches!(
                            c,
                            '<' | '>' | '"' | '\'' | '`' | '[' | ']' | '(' | ')' | '{' | '}'
                        )
                })
                .map_or(text.len(), |offset| start + offset);
            let candidate = text[start..end].trim_end_matches(['.', ',', ';', ':', '!', '?']);
            if let Some(link) = EditorLink::parse(candidate) {
                search = start + candidate.len();
                return Some((start..search, link));
            }
        }
        None
    })
}

/// Decodes %XX escapes as UTF-8. A plus sign is literal.
fn percent_decode(text: &str) -> Option<String> {
    let mut bytes = text.bytes();
    let mut decoded = Vec::with_capacity(text.len());
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            let high = char::from(bytes.next()?).to_digit(16)? as u8;
            let low = char::from(bytes.next()?).to_digit(16)? as u8;
            decoded.push(high << 4 | low);
        } else {
            decoded.push(byte);
        }
    }
    String::from_utf8(decoded).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_link_names_its_project_and_path() {
        let link = EditorLink::parse("kanto://editor?project=proj-1&path=src%2Flib.rs").unwrap();
        assert_eq!(link.project, "proj-1");
        assert_eq!(link.path.as_deref(), Some("src/lib.rs"));
    }

    #[test]
    fn a_link_without_a_path_names_the_project_editor() {
        let link = EditorLink::parse("kanto://editor?project=proj-1").unwrap();
        assert_eq!(link.path, None);
        let empty = EditorLink::parse("kanto://editor?project=proj-1&path=").unwrap();
        assert_eq!(empty.path, None);
    }

    #[test]
    fn escapes_decode_as_utf8_and_plus_is_kept() {
        let link =
            EditorLink::parse("kanto://editor?project=p&path=notes%20%E6%97%A5%E6%9C%AC+x.md")
                .unwrap();
        assert_eq!(link.path.as_deref(), Some("notes 日本+x.md"));
    }

    #[test]
    fn other_addresses_and_hosts_are_not_editor_links() {
        for url in [
            "https://example.com/?project=a",
            "kanto://settings?project=a",
            "kanto://editor/x?project=a",
            "kanto://editor",
            "kanto://editor?path=a.rs",
        ] {
            assert_eq!(EditorLink::parse(url), None, "{url}");
        }
    }

    #[test]
    fn paths_that_leave_the_project_are_refused() {
        for path in ["/etc/passwd", "../x", "a/../x", "./a", "a//x", "a%00b"] {
            let url = format!("kanto://editor?project=p&path={path}");
            assert_eq!(EditorLink::parse(&url), None, "{path}");
        }
    }

    #[test]
    fn repeated_keys_and_broken_escapes_are_refused() {
        assert_eq!(
            EditorLink::parse("kanto://editor?project=a&project=b"),
            None
        );
        assert_eq!(
            EditorLink::parse("kanto://editor?project=a&path=a&path=b"),
            None
        );
        assert_eq!(EditorLink::parse("kanto://editor?project=a%zz"), None);
        assert_eq!(EditorLink::parse("kanto://editor?project=a%FF"), None);
        assert_eq!(EditorLink::parse("kanto://editor?project=%"), None);
    }

    #[test]
    fn unknown_keys_are_ignored() {
        let link = EditorLink::parse(" KANTO://Editor?project=p&line=4 ").unwrap();
        assert_eq!(link.project, "p");
        assert_eq!(link.path, None);
    }
}
