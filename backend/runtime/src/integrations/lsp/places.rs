//! Definition and reference answers for the agent. Unlike the editor's
//! definitions, targets may be in any project file: those files are read from
//! disk, since the server only has this one document open.
use super::positions::{wire_index, Encoding, Lines};
use anyhow::{ensure, Context, Result};
use kanto_contracts::projects::language::{ByteRange, LanguageResult, Place};
use serde_json::Value;
use std::{
    collections::HashMap,
    path::{Component, Path},
    sync::Arc,
};

const MAX_PLACES: usize = 512;
const MAX_LINE: usize = 300;
// Directory reads at most 512 KiB per attempt: 8 MiB total across these files.
const MAX_SNIPPET_FILES: usize = 16;

/// Reads another project file; shared across await points, so it must be Sync.
pub(crate) type ReadFile = Arc<dyn Fn(&str) -> Result<String> + Send + Sync>;

/// What the document and the rest of the project look like to a result parser.
pub(super) struct Files<'a> {
    pub encoding: Encoding,
    pub root: &'a Path,
    pub path: &'a str,
    pub text: &'a str,
    /// The version of `text` the server was last given.
    pub version: i32,
}

/// `allowed` says whether the saved tool rules let a location's path be used.
pub(super) async fn parse(
    files: &Files<'_>,
    response: &Value,
    allowed: &(dyn Fn(&str) -> bool + Sync),
    read: &ReadFile,
) -> Result<LanguageResult> {
    let values: &[Value] = if response.is_null() {
        &[]
    } else if let Some(values) = response.as_array() {
        values
    } else {
        ensure!(
            response.is_object(),
            "Invalid definition or reference response."
        );
        std::slice::from_ref(response)
    };
    ensure!(
        values.len() <= MAX_PLACES,
        "Location result limit exceeded."
    );
    let mut places = Vec::new();
    let mut groups = HashMap::<String, Vec<(usize, &Value)>>::new();
    let synchronized = Lines::new(files.text);
    for value in values {
        let (uri, range) = if let Some(uri) = value.get("targetUri") {
            (uri, &value["targetSelectionRange"])
        } else {
            (&value["uri"], &value["range"])
        };
        let uri = uri.as_str().context("Invalid location URI.")?;
        let Some(file) = file_path(uri) else {
            continue;
        };
        let relative = relative(files.root, &file);
        let inside_project = relative.is_some();
        let path = relative.unwrap_or_else(|| file.display().to_string());
        if !allowed(&path) {
            continue;
        }
        let mut place = place_from_wire(path, range)?;
        if place.path == files.path {
            let selection = synchronized.range(files.encoding, range)?;
            if value.get("targetUri").is_some() {
                let target = synchronized.range(files.encoding, &value["targetRange"])?;
                ensure!(
                    target.start <= selection.start && selection.end <= target.end,
                    "Location selection is outside its target range."
                );
            }
            locate(&mut place, &synchronized, selection)?;
        } else if inside_project {
            if let Some(group) = groups.get_mut(&place.path) {
                group.push((places.len(), range));
            } else if groups.len() < MAX_SNIPPET_FILES {
                groups.insert(place.path.clone(), vec![(places.len(), range)]);
            }
        }
        places.push(place);
    }
    // Read only a few bounded project files. Keep one file at a time, and
    // await each read so a cancelled request cannot queue the remaining work.
    for (path, group) in groups {
        let read = Arc::clone(read);
        let Ok(text) = tokio::task::spawn_blocking(move || read(&path)).await? else {
            continue;
        };
        let lines = Lines::new(&text);
        for (index, range) in group {
            // Disk text is not synchronized and may have changed.
            if let Ok(bytes) = lines.range(files.encoding, range) {
                locate(&mut places[index], &lines, bytes)?;
            }
        }
    }
    Ok(LanguageResult::Places(places))
}

/// The project-relative path of a `file:` URI, or None for another file or scheme.
pub(super) fn relative_uri(root: &Path, uri: &str) -> Option<String> {
    relative(root, &file_path(uri)?)
}
fn file_path(uri: &str) -> Option<std::path::PathBuf> {
    url::Url::parse(uri).ok()?.to_file_path().ok()
}
fn relative(root: &Path, file: &Path) -> Option<String> {
    let parts = file
        .strip_prefix(root)
        .ok()?
        .components()
        .map(|part| match part {
            Component::Normal(name) => name.to_str().map(str::to_owned),
            _ => None,
        })
        .collect::<Option<Vec<_>>>()?;
    (!parts.is_empty()).then(|| parts.join("/"))
}

fn locate(place: &mut Place, lines: &Lines<'_>, bytes: ByteRange) -> Result<()> {
    let line = (place.line - 1) as usize;
    let (start, content) = lines.line(line).context("LSP line exceeds buffer.")?;
    place.column = Some(content[..bytes.start as usize - start].chars().count() as u32 + 1);
    place.text = content.chars().take(MAX_LINE).collect();
    Ok(())
}

fn place_from_wire(path: String, range: &Value) -> Result<Place> {
    let position = |key: &str| -> Result<(u32, u32)> {
        let position = &range[key];
        Ok((
            wire_index(position, "line")?,
            wire_index(position, "character")?,
        ))
    };
    let start = position("start")?;
    let end = position("end")?;
    ensure!(start.0 <= end.0, "Reversed LSP location lines.");
    Ok(Place {
        path,
        line: start.0.checked_add(1).context("Invalid location line.")?,
        column: None,
        text: String::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn files() -> Files<'static> {
        Files {
            encoding: Encoding::Utf16,
            root: Path::new("/project"),
            path: "src/main.rs",
            text: "fn main() {}\n",
            version: 1,
        }
    }
    fn range(line: u64, start: u64) -> Value {
        json!({"start":{"line":line,"character":start},"end":{"line":line,"character":start+1}})
    }

    #[tokio::test]
    async fn places_in_the_document_other_project_files_and_outside_it() {
        let read: ReadFile = Arc::new(|path: &str| -> Result<String> {
            match path {
                "src/lib.rs" => Ok("// x\nlet 🙂a = 1;\n".into()),
                _ => anyhow::bail!("missing"),
            }
        });
        let response = json!([
            {"uri":"file:///project/src/main.rs","range":range(0,3)},
            {"targetUri":"file:///project/src/lib.rs","targetRange":range(1,0),"targetSelectionRange":range(1,6)},
            {"uri":"file:///project/src/gone.rs","range":range(4,2)},
            {"uri":"file:///home/me/.cargo/dep/lib.rs","range":range(9,0)},
            {"uri":"untitled:scratch","range":range(0,0)},
        ]);
        let LanguageResult::Places(places) = parse(&files(), &response, &|_: &str| true, &read)
            .await
            .unwrap()
        else {
            panic!("places required")
        };
        let summary: Vec<_> = places
            .iter()
            .map(|p| (p.path.as_str(), p.line, p.column, p.text.as_str()))
            .collect();
        assert_eq!(
            summary,
            [
                ("src/main.rs", 1, Some(4), "fn main() {}"),
                ("src/lib.rs", 2, Some(6), "let 🙂a = 1;"),
                ("src/gone.rs", 5, None, ""),
                ("/home/me/.cargo/dep/lib.rs", 10, None, ""),
            ]
        );
    }

    #[tokio::test]
    async fn a_location_the_rules_deny_is_left_out_before_its_file_is_read() {
        let read: ReadFile = Arc::new(|path: &str| panic!("the denied file {path} was read"));
        let LanguageResult::Places(places) = parse(
            &files(),
            &json!([{"uri":"file:///project/src/private.rs","range":range(0,0)}]),
            &|path: &str| path != "src/private.rs",
            &read,
        )
        .await
        .unwrap() else {
            panic!("places required")
        };
        assert!(places.is_empty());
    }

    #[tokio::test]
    async fn nothing_and_malformed_answers() {
        let read: ReadFile = Arc::new(|_: &str| anyhow::bail!("unused"));
        for empty in [Value::Null, json!([])] {
            assert_eq!(
                parse(&files(), &empty, &|_: &str| true, &read)
                    .await
                    .unwrap(),
                LanguageResult::Places(vec![])
            );
        }
        for bad in [
            json!(false),
            json!([{}]),
            json!([{"uri":"file:///project/src/main.rs"}]),
        ] {
            assert!(parse(&files(), &bad, &|_: &str| true, &read).await.is_err());
        }
        // LSP character offsets beyond the line are clamped to its end.
        let LanguageResult::Places(places) = parse(
            &files(),
            &json!([{"uri":"file:///project/src/main.rs","range":range(0,99)}]),
            &|_: &str| true,
            &read,
        )
        .await
        .unwrap() else {
            panic!("places required")
        };
        assert_eq!((places[0].line, places[0].column), (1, Some(13)));
    }

    #[tokio::test]
    async fn snippets_and_coordinates_use_the_same_logical_lines() {
        let read: ReadFile = Arc::new(|_: &str| anyhow::bail!("unused"));
        for text in [
            "first\rtarget\rthird",
            "first\rtarget\nthird",
            "first\r\ntarget\rthird",
        ] {
            let mut files = files();
            files.text = text;
            let response = json!((0..3)
                .map(|line| json!({"uri":"file:///project/src/main.rs","range":range(line, 0)}))
                .collect::<Vec<_>>());
            let LanguageResult::Places(places) =
                parse(&files, &response, &|_| true, &read).await.unwrap()
            else {
                panic!("places required")
            };
            for (i, (place, expected)) in
                places.iter().zip(["first", "target", "third"]).enumerate()
            {
                assert_eq!(
                    (
                        place.path.as_str(),
                        place.line,
                        place.column,
                        place.text.as_str()
                    ),
                    ("src/main.rs", i as u32 + 1, Some(1), expected)
                );
            }
        }
    }

    #[tokio::test]
    async fn unreadable_and_external_targets_have_no_character_column() {
        let read: ReadFile = Arc::new(|_: &str| anyhow::bail!("must not read dependencies"));
        // Equivalent positions after é🙂 in the three negotiated encodings.
        for (encoding, units) in [
            (Encoding::Utf8, 6),
            (Encoding::Utf16, 3),
            (Encoding::Utf32, 2),
        ] {
            let mut files = files();
            files.encoding = encoding;
            let response = json!([
                {"uri":"file:///project/unreadable.rs","range":range(0,units)},
                {"uri":"file:///dependency/lib.rs","range":range(0,units)}
            ]);
            let LanguageResult::Places(places) =
                parse(&files, &response, &|_| true, &read).await.unwrap()
            else {
                panic!("places required")
            };
            assert_eq!(places.len(), 2);
            assert!(places
                .iter()
                .all(|p| p.line == 1 && p.column.is_none() && p.text.is_empty()));
        }
    }

    #[test]
    fn uris_resolve_only_inside_the_project_root() {
        let root = Path::new("/project");
        assert_eq!(
            relative_uri(root, "file:///project/a/b.rs").as_deref(),
            Some("a/b.rs")
        );
        for uri in [
            "file:///project",
            "file:///projectx/a.rs",
            "file:///other/a.rs",
            "file:///project/../etc/passwd",
            "https://example.com/project/a.rs",
        ] {
            assert_eq!(relative_uri(root, uri), None, "{uri}");
        }
    }
}
