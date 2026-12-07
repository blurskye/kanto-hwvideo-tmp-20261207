//! A rename answer becomes new file text. The agent publishes it through the
//! same edit path as file_patch, so nothing is written here.
use super::{
    places::{relative_uri, Files},
    positions::Lines,
};
use anyhow::{ensure, Context, Result};
use kanto_contracts::{projects::language::LanguageResult, tools::project::FileChange};
use serde_json::Value;
use std::collections::BTreeMap;

const MAX_FILES: usize = 32;
const MAX_FILE: usize = 512 * 1024;

/// `allowed` says whether the saved tool rules let a file be renamed.
pub(super) fn parse(
    files: &Files,
    response: &Value,
    allowed: &(dyn Fn(&str) -> bool + Sync),
) -> Result<LanguageResult> {
    if response.is_null() {
        return Ok(LanguageResult::Rename(vec![]));
    }
    let object = response
        .as_object()
        .context("Invalid rename workspace edit.")?;
    ensure!(
        object.is_empty()
            || ["changes", "documentChanges", "changeAnnotations"]
                .iter()
                .any(|field| object.contains_key(*field)),
        "Invalid rename workspace edit."
    );
    if let Some(annotations) = object.get("changeAnnotations") {
        ensure!(
            annotations.is_object(),
            "Invalid rename change annotations."
        );
    }
    if let Some(changes) = object.get("changes") {
        ensure!(changes.is_object(), "Invalid rename changes.");
    }
    if let Some(changes) = response.get("documentChanges") {
        ensure!(changes.is_array(), "Invalid rename document changes.");
    }
    let mut edits = BTreeMap::new();
    // We advertise documentChanges=false. Prefer changes when both are sent,
    // while accepting a server that supplies only text document edits.
    if let Some(changes) = response.get("changes").and_then(Value::as_object) {
        for (uri, list) in changes {
            collect(files, &mut edits, uri, list)?;
        }
    } else if let Some(changes) = response.get("documentChanges") {
        for change in changes.as_array().context("Invalid rename changes.")? {
            ensure!(
                change.get("kind").is_none(),
                "The rename would create, move or delete files, which is not supported. Nothing was changed."
            );
            let uri = change["textDocument"]["uri"]
                .as_str()
                .context("Invalid rename file URI.")?;
            // A version means the server edited a buffer it holds; it must be the one we sent.
            let version = &change["textDocument"]["version"];
            if !version.is_null() {
                let version = version.as_i64().context(
                    "The server's rename has an invalid document version. Nothing was changed.",
                )?;
                ensure!(
                    relative_uri(files.root, uri).as_deref() == Some(files.path)
                        && version == i64::from(files.version),
                    "The server's rename was made for an older version of the file. Nothing was changed."
                );
            }
            collect(files, &mut edits, uri, &change["edits"])?;
        }
    }
    ensure!(
        edits.len() <= MAX_FILES,
        "The rename would change more than {MAX_FILES} files. Nothing was changed."
    );
    // A rename that reaches a file the saved rules deny is refused before any of
    // its text is read.
    for path in edits.keys() {
        ensure!(
            allowed(path),
            "The rename reaches a file the lsp rules do not allow. Nothing was changed."
        );
    }
    let mut changes = Vec::new();
    for (path, list) in edits {
        // Only the open document is synchronized with this server. A read after
        // its reply cannot establish the revision behind another file's ranges.
        ensure!(
            path == files.path,
            "The rename reaches a file whose source revision is not synchronized with the language server. Nothing was changed."
        );
        let after = apply(files, &list).with_context(|| format!("Cannot rename in {path}"))?;
        if after != files.text {
            changes.push(FileChange {
                kind: kanto_contracts::tools::project::FileChangeKind::Modified,
                path,
                before: files.text.to_owned(),
                after,
            });
        }
    }
    Ok(LanguageResult::Rename(changes))
}

fn collect<'a>(
    files: &Files,
    edits: &mut BTreeMap<String, Vec<&'a Value>>,
    uri: &str,
    list: &'a Value,
) -> Result<()> {
    let path = relative_uri(files.root, uri)
        .context("The rename would change files outside the project. Nothing was changed.")?;
    edits
        .entry(path)
        .or_default()
        .extend(list.as_array().context("Invalid rename edits.")?);
    Ok(())
}

fn apply(files: &Files, edits: &[&Value]) -> Result<String> {
    ensure!(edits.len() <= 4096, "Too many rename edits in one file.");
    let lines = Lines::new(files.text);
    let mut spans = Vec::with_capacity(edits.len());
    for edit in edits {
        let range = lines.range(files.encoding, &edit["range"])?;
        let new_text = edit["newText"]
            .as_str()
            .context("Invalid rename replacement.")?;
        spans.push((range.start as usize, range.end as usize, new_text));
    }
    spans.sort_by_key(|&(start, end, _)| (start, end));
    ensure!(
        spans.windows(2).all(|pair| pair[0].1 <= pair[1].0),
        "The server's rename edits overlap."
    );
    let removed: usize = spans.iter().map(|(start, end, _)| end - start).sum();
    let added: usize = spans.iter().map(|(_, _, text)| text.len()).sum();
    let length = files.text.len() - removed + added;
    ensure!(length <= MAX_FILE, "The renamed file would be too large.");

    let mut after = String::with_capacity(length);
    let mut copied = 0;
    for (start, end, new_text) in spans {
        after.push_str(&files.text[copied..start]);
        after.push_str(new_text);
        copied = end;
    }
    after.push_str(&files.text[copied..]);
    Ok(after)
}

#[cfg(test)]
mod tests {
    use super::super::positions::Encoding;
    use super::*;
    use serde_json::json;
    use std::path::Path;

    #[test]
    fn a_rename_reaching_a_denied_file_is_refused_before_it_is_read() {
        let response = json!({"changes":{"file:///project/src/lib.rs":[edit(0, 0, 3, "new")]}});
        let error = parse(
            &Files {
                encoding: Encoding::Utf16,
                root: Path::new("/project"),
                path: "src/main.rs",
                text: "old();\n",
                version: 1,
            },
            &response,
            &|path: &str| path == "src/main.rs",
        )
        .unwrap_err();
        assert!(error.to_string().contains("lsp rules"), "{error}");
    }

    #[test]
    fn an_unsynchronized_cross_file_rename_is_refused_before_reading_newer_text() {
        let error = parse(
            &Files {
                encoding: Encoding::Utf16,
                root: Path::new("/project"),
                path: "src/main.rs",
                text: "old();\n",
                version: 1,
            },
            &json!({"changes":{"file:///project/src/lib.rs":[edit(0,0,3,"new")]}}),
            &|_| true,
        )
        .unwrap_err();
        assert!(error
            .to_string()
            .contains("source revision is not synchronized"));
    }

    fn edit(line: u64, start: u64, end: u64, text: &str) -> Value {
        json!({"range":{"start":{"line":line,"character":start},"end":{"line":line,"character":end}},"newText":text})
    }
    fn run(response: Value) -> Result<LanguageResult> {
        parse(
            &Files {
                encoding: Encoding::Utf16,
                root: Path::new("/project"),
                path: "src/main.rs",
                text: "old();\n",
                version: 1,
            },
            &response,
            &|_: &str| true,
        )
    }

    #[test]
    fn edits_from_both_wire_shapes_become_file_changes() {
        let LanguageResult::Rename(changes) = run(json!({
            "changes":{
                "file:///project/src/main.rs":[edit(0,0,3,"new")]
            }
        }))
        .unwrap() else {
            panic!("rename required")
        };
        let after: Vec<_> = changes
            .iter()
            .map(|c| (c.path.as_str(), c.after.as_str()))
            .collect();
        assert_eq!(after, [("src/main.rs", "new();\n")]);
        assert_eq!(changes[0].before, "old();\n");

        let LanguageResult::Rename(changes) = run(json!({
            "documentChanges":[{"textDocument":{"uri":"file:///project/src/main.rs","version":1},"edits":[edit(0,0,3,"new")]}]
        }))
        .unwrap() else {
            panic!("rename required")
        };
        assert_eq!(changes[0].after, "new();\n");
        assert_eq!(run(Value::Null).unwrap(), LanguageResult::Rename(vec![]));
    }

    #[test]
    fn changes_take_precedence_without_combining_alternatives() {
        for old_text in ["new", "different"] {
            let LanguageResult::Rename(changes) = run(json!({
                "changes":{"file:///project/src/main.rs":[edit(0,0,3,old_text)]},
                "documentChanges":[{"textDocument":{"uri":"file:///project/src/main.rs","version":1},"edits":[edit(0,0,3,"new")]}]
            })).unwrap() else { panic!("rename required") };
            assert_eq!(changes.len(), 1);
            assert_eq!(changes[0].after, format!("{old_text}();\n"));
        }
    }

    #[test]
    fn a_rename_made_for_another_version_is_refused() {
        for uri_and_version in [
            ("file:///project/src/main.rs", 2),
            ("file:///project/src/lib.rs", 1),
        ] {
            let error = run(json!({
                "documentChanges":[{"textDocument":{"uri":uri_and_version.0,"version":uri_and_version.1},"edits":[edit(0,0,3,"new")]}]
            }))
            .unwrap_err();
            assert!(error.to_string().contains("older version"), "{error}");
        }
    }

    #[test]
    fn malformed_workspace_edits_are_not_successful_noops() {
        for response in [
            json!(false),
            json!(true),
            json!([]),
            json!(42),
            json!({"unexpected": []}),
            json!({"changes": []}),
            json!({"changes": false}),
            json!({"documentChanges": {}}),
            json!({"changes": {}, "documentChanges": false}),
        ] {
            assert!(run(response.clone()).is_err(), "{response}");
        }
        for response in [
            Value::Null,
            json!({}),
            json!({"changes": {}}),
            json!({"documentChanges": []}),
        ] {
            assert_eq!(run(response).unwrap(), LanguageResult::Rename(vec![]));
        }
    }

    #[test]
    fn outside_files_resource_changes_and_bad_edits_refuse_the_whole_rename() {
        for response in [
            json!({"changes":{"file:///etc/passwd":[edit(0,0,1,"x")]}}),
            json!({"changes":{"file:///project/src/main.rs":[edit(0,0,3,"new")],"file:///elsewhere/a.rs":[edit(0,0,1,"x")]}}),
            json!({"documentChanges":[{"kind":"delete","uri":"file:///project/src/lib.rs"}]}),
            json!({"changes":{"file:///project/src/main.rs":[edit(0,0,3,"a"),edit(0,2,4,"b")]}}),
            json!({"changes":{"file:///project/src/main.rs":[edit(99,0,1,"a")]}}),
            json!({"changes":{"file:///project/src/missing.rs":[edit(0,0,1,"a")]}}),
        ] {
            assert!(run(response.clone()).is_err(), "{response}");
        }
    }
}
