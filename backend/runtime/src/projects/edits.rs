//! `file_patch`: one Codex-format patch that adds, updates, moves and deletes
//! files. The whole patch is checked before the first write; matching forgives
//! whitespace, indentation, quote styles and copied line numbers.
#[cfg(unix)]
use super::Directory;
use anyhow::{bail, ensure, Context, Result};
use kanto_contracts::tools::project::{EditFiles, FileChange, FileChangeKind};
use patch::PatchOp;
use serde_json::{json, Value};
#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::PathBuf;

#[cfg(unix)]
mod matching;
pub(crate) mod patch;

pub const DESCRIPTION: &str = r#"Edit files with a patch. One patch can change many files and many places in each file, create files (including replacing a whole file) and delete or move them. Put all decided changes in one call.

*** Begin Patch
*** Update File: src/app.py
@@ def greet(name):
-    print("hi " + name)
+    print(f"hello {name}")
*** Add File: docs/notes.md
+# Notes
+first line
*** Update File: old_name.py
*** Move to: new_name.py
@@
-import os
+import sys
*** Delete File: unused.py
*** End Patch

In an update, each @@ section lists lines to find and their replacement: lines starting with a space are unchanged context, '-' lines are removed and '+' lines are added. Text after @@ is an optional line (such as a function header) to search from. Give about 3 lines of context so the place is unambiguous. Paths are relative to the project. An Add File replaces the file if it exists. The result shows the changed lines with their new line numbers."#;

pub fn schema() -> Value {
    json!({"type":"object","additionalProperties":false,"properties":{
        "patch":{"type":"string","minLength":1,"description":"The patch, from *** Begin Patch to *** End Patch."}
    },"required":["patch"]})
}

/// One file's planned change. `None` means the file does not exist (before) or
/// is deleted (after).
#[derive(Debug)]
pub(crate) struct Planned {
    path: String,
    before: Option<String>,
    after: Option<String>,
    ranges: Vec<(usize, usize)>,
    notes: Vec<&'static str>,
    moved_from: Option<String>,
    permissions: Option<u32>,
}

#[derive(Debug, Default)]
pub struct EditOutcome {
    /// Published changes; a created file has an empty `before`, a deleted one an empty `after`.
    pub applied: Vec<FileChange>,
    /// Deleted paths stay distinct from surviving files with empty contents.
    pub deleted: Vec<String>,
    pub unchanged: Vec<String>,
    pub failed_path: Option<String>,
    pub error: Option<String>,
    pub skipped: Vec<String>,
    report: Vec<String>,
}
impl EditOutcome {
    pub fn ok(&self) -> bool {
        self.error.is_none()
    }
    /// What the model reads: each file's changed lines, then any failure.
    pub fn summary(&self) -> String {
        let mut parts = self.report.clone();
        if !self.unchanged.is_empty() {
            parts.push(format!("Unchanged: {}", self.unchanged.join(", ")));
        }
        if let (Some(path), Some(error)) = (&self.failed_path, &self.error) {
            parts.push(format!("Failed at {path}: {error}"));
            if !self.skipped.is_empty() {
                parts.push(format!("Not changed: {}", self.skipped.join(", ")));
            }
        }
        if parts.is_empty() {
            parts.push("No changes.".into());
        }
        parts.join("\n\n")
    }
}

pub(super) const MAX_EDIT_BYTES: usize = 512 * 1024;

#[cfg(unix)]
impl Directory {
    pub fn edit_files(&self, request: &EditFiles) -> Result<EditOutcome> {
        let _lease = self.mutation_lease()?;
        self.edit_files_locked(request)
    }

    /// Physical dispatch has acquired the directory lease and live authority.
    pub(crate) fn edit_files_locked(&self, request: &EditFiles) -> Result<EditOutcome> {
        let prepared = self.prepare_patch(request).context("Nothing was changed")?;
        Ok(self.publish(prepared))
    }

    /// Whole-file writes use the same path checks, expected contents and publisher as patches.
    pub(crate) fn write_file_locked(&self, path: &str, content: String) -> Result<EditOutcome> {
        ensure!(
            content.len() <= MAX_EDIT_BYTES,
            "File exceeds the 512 KiB limit."
        );
        let mut files = Vec::new();
        let i = self.planned(&mut files, path)?;
        files[i].ranges = vec![(1, content.lines().count().max(1))];
        files[i].after = Some(content);
        Ok(self.publish(files))
    }

    fn prepare_patch(&self, request: &EditFiles) -> Result<Vec<Planned>> {
        let ops = patch::parse(&request.patch).map_err(anyhow::Error::msg)?;
        // Each path's text as the patch goes; later sections see earlier ones.
        let mut files: Vec<Planned> = Vec::new();
        let mut move_sources = Vec::new();
        for op in &ops {
            let i = self.planned(&mut files, op.path())?;
            match op {
                PatchOp::Add { content, .. } => {
                    let file = &mut files[i];
                    file.ranges = vec![(1, content.lines().count().max(1))];
                    file.after = Some(content.clone());
                }
                PatchOp::Delete { path } => {
                    let file = &mut files[i];
                    ensure!(
                        file.after.is_some(),
                        "{path} does not exist, so it cannot be deleted."
                    );
                    file.after = None;
                }
                PatchOp::Update {
                    path,
                    move_to,
                    chunks,
                } => {
                    let Some(text) = files[i].after.clone() else {
                        bail!("{path} does not exist. Use '*** Add File: {path}' to create it.");
                    };
                    let done = matching::apply(&text, chunks, path)?;
                    let target = match move_to {
                        Some(to) => {
                            move_sources.push(i);
                            let source = files[i].path.clone();
                            files[i].after = None;
                            let t = self.planned(&mut files, to)?;
                            let source_mode = if files[i].before.is_some() {
                                let meta = self.open_file(&source)?.metadata()?;
                                Some(meta.permissions().mode() & 0o777)
                            } else {
                                None
                            };
                            files[t].permissions = files[i].permissions.or(source_mode);
                            files[t].moved_from = Some(source);
                            t
                        }
                        None => i,
                    };
                    let file = &mut files[target];
                    file.after = Some(done.text);
                    file.ranges.extend(done.ranges);
                    file.notes.extend(done.notes);
                }
            }
        }
        // Writes can fail partway through. A move source must stay intact until
        // all destination writes succeed, so it cannot also be a final write.
        for &i in &move_sources {
            ensure!(
                files[i].after.is_none(),
                "{} is both a move source and a write target.",
                files[i].path
            );
        }
        if !move_sources.is_empty() {
            self.check_move_entries(&files, &move_sources)?;
        }
        // `a` and `a/b` cannot both be files; refuse before anything is written.
        let written: Vec<&str> = files
            .iter()
            .filter(|f| f.after.is_some())
            .map(|f| f.path.as_str())
            .collect();
        for file in &written {
            if let Some(inside) = written.iter().find(|other| {
                other
                    .strip_prefix(*file)
                    .is_some_and(|rest| rest.starts_with('/'))
            }) {
                bail!("{inside} cannot be inside {file}, which this patch writes as a file.");
            }
        }
        let mut bytes = 0usize;
        for file in &files {
            let size = file.after.as_ref().map_or(0, String::len);
            bytes = bytes
                .saturating_add(file.before.as_ref().map_or(0, String::len))
                .saturating_add(size);
            ensure!(
                size <= MAX_EDIT_BYTES && bytes <= 2 * 1024 * 1024,
                "Edit exceeds the 512 KiB file or 2 MiB total limit."
            );
        }
        Ok(files)
    }

    fn check_move_entries(&self, files: &[Planned], move_sources: &[usize]) -> Result<()> {
        // Two plans for the same physical entry may both pass the byte check
        // if the first is a no-op. Check move sources and destinations against
        // the other plans before any publication can change or delete them.
        let existing = files
            .iter()
            .enumerate()
            .filter(|(_, file)| file.before.is_some())
            .map(|(i, file)| {
                let meta = self.open_file(&file.path)?.metadata()?;
                let is_move = file.moved_from.is_some() || move_sources.contains(&i);
                Ok((file.path.as_str(), meta, is_move))
            })
            .collect::<Result<Vec<_>>>()?;
        for (i, (path, meta, is_move)) in existing.iter().enumerate() {
            for (other, other_meta, other_is_move) in &existing[i + 1..] {
                if (*is_move || *other_is_move)
                    && (meta.dev(), meta.ino()) == (other_meta.dev(), other_meta.ino())
                {
                    self.ensure_distinct_file_entries(path, other, meta.nlink())?;
                }
            }
        }
        Ok(())
    }

    /// The same canonical path is used by publication and its hook events.
    pub(crate) fn writable_path(path: &str) -> Result<String> {
        let normalized: PathBuf = Self::writable_parts(path)?.into_iter().collect();
        ensure!(!normalized.as_os_str().is_empty(), "Choose a file.");
        Ok(normalized.to_string_lossy().into_owned())
    }

    /// The index of `path`'s entry, reading the file the first time it appears.
    fn planned(&self, files: &mut Vec<Planned>, path: &str) -> Result<usize> {
        let normalized = Self::writable_path(path)?;
        if let Some(i) = files.iter().position(|f| f.path == normalized) {
            return Ok(i);
        }
        ensure!(files.len() < 32, "Use at most 32 files per patch.");
        let before = self
            .read_optional(&normalized)
            .with_context(|| format!("Cannot edit {path}"))?;
        files.push(Planned {
            path: normalized,
            after: before.clone(),
            before,
            ranges: Vec::new(),
            notes: Vec::new(),
            moved_from: None,
            permissions: None,
        });
        Ok(files.len() - 1)
    }

    /// Writes already-checked changes in order, as a rename does too.
    pub(crate) fn publish_edits(&self, prepared: Vec<FileChange>) -> EditOutcome {
        self.publish(
            prepared
                .into_iter()
                .map(|file| Planned {
                    path: file.path,
                    before: (file.kind != FileChangeKind::Created).then_some(file.before),
                    after: (file.kind != FileChangeKind::Deleted).then_some(file.after),
                    ranges: Vec::new(),
                    notes: Vec::new(),
                    moved_from: None,
                    permissions: None,
                })
                .collect(),
        )
    }

    fn publish(&self, prepared: Vec<Planned>) -> EditOutcome {
        let mut outcome = EditOutcome::default();
        // Write new and changed files before deleting moved-away sources.
        let (deletes, writes): (Vec<_>, Vec<_>) =
            prepared.into_iter().partition(|file| file.after.is_none());
        let mut files = writes.into_iter().chain(deletes);
        while let Some(file) = files.next() {
            let move_destination = file.after.is_some() && file.moved_from.is_some();
            if file.before == file.after && !move_destination {
                if file.before.is_some() {
                    outcome.unchanged.push(file.path);
                }
                continue;
            }
            let written = match (&file.after, &file.before) {
                (Some(after), Some(before)) if after == before => {
                    self.validate_file_locked(&file.path, before)
                }
                (Some(after), before) => self.write_locked_with_permissions(
                    &file.path,
                    after,
                    before.as_deref().map_or(
                        super::files::ExpectedFile::Absent,
                        super::files::ExpectedFile::Content,
                    ),
                    file.permissions,
                ),
                (None, Some(before)) => self.remove_locked(&file.path, before),
                (None, None) => Ok(()),
            };
            match written {
                Ok(()) => {
                    outcome.report.push(describe(&file));
                    if file.after.is_none() {
                        outcome.deleted.push(file.path.clone());
                    }
                    outcome.applied.push(FileChange {
                        kind: match (&file.before, &file.after) {
                            (None, Some(_)) => FileChangeKind::Created,
                            (Some(_), None) => FileChangeKind::Deleted,
                            _ => FileChangeKind::Modified,
                        },
                        path: file.path,
                        before: file.before.unwrap_or_default(),
                        after: file.after.unwrap_or_default(),
                    });
                }
                Err(error) => {
                    outcome.failed_path = Some(file.path);
                    outcome.error = Some(format!(
                        "{error:#}. Read this file again before retrying; the files listed above were changed."
                    ));
                    outcome.skipped = files.map(|f| f.path).collect();
                    break;
                }
            }
        }
        outcome
    }
}

/// One line saying what happened to the file, then its changed lines numbered.
fn describe(file: &Planned) -> String {
    let Some(after) = &file.after else {
        return format!("Deleted {}", file.path);
    };
    let mut head = match (&file.before, &file.moved_from) {
        (_, Some(from)) => format!("Moved {from} to {}", file.path),
        (None, None) => format!("Created {}", file.path),
        (Some(_), None) => format!("Updated {}", file.path),
    };
    if !file.notes.is_empty() {
        head.push_str(&format!(" ({})", file.notes.join("; ")));
    }
    let lines: Vec<&str> = after.lines().collect();
    let mut shown = Vec::new();
    let mut last = 0;
    for &(first, end) in &file.ranges {
        let from = first.saturating_sub(2).max(last + 1).max(1);
        let to = (end + 2).min(lines.len());
        if from > to {
            continue;
        }
        if last != 0 && from > last + 1 {
            shown.push("...".to_owned());
        }
        shown.extend((from..=to).map(|n| format!("{n}: {}", lines[n - 1].trim_end_matches('\r'))));
        last = to;
        if shown.len() > 60 {
            shown.truncate(60);
            shown.push("...".to_owned());
            break;
        }
    }
    if shown.is_empty() {
        head
    } else {
        format!("{head}:\n{}", shown.join("\n"))
    }
}

#[cfg(all(test, unix))]
mod tests;
