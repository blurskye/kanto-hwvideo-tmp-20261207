//! Validation of typed backend byte coordinates, not language parsing.
use super::*;
use kanto_contracts::projects::editor::{FileTarget, MAX_FILE_BYTES};
const MAX_RESULT_BYTES: usize = 1024 * 1024;

pub(super) fn range(buffer: &Buffer, range: ByteRange) -> bool {
    range.start <= range.end
        && range.end as usize <= buffer.len()
        && buffer.boundary(range.start as usize)
        && buffer.boundary(range.end as usize)
}
pub(super) fn syntax(view: &SyntaxView, buffer: &Buffer) -> bool {
    range(buffer, view.queried_range)
        && view.highlights.len() <= 4096
        && view.folds.len() <= 4096
        && view
            .highlights
            .iter()
            .all(|s| range(buffer, s.range) && s.capture.len() <= 128)
        && view.folds.iter().all(|r| range(buffer, *r))
        && (view.support != SyntaxSupport::PlainText
            || (view.highlights.is_empty() && view.folds.is_empty()))
}
pub(super) fn proposal(proposal: &BufferEditProposal, buffer: &Buffer) -> bool {
    if proposal.path != buffer.target.path
        || proposal.document.scope.project_directory_id != buffer.target.project_directory_id
        || proposal.document.revision != buffer.revision() + 1
        || proposal.edits.len() > 128
    {
        return false;
    }
    let mut edits: Vec<_> = proposal.edits.iter().collect();
    edits.sort_by_key(|e| (e.range.start, e.range.end));
    if edits
        .iter()
        .any(|e| !range(buffer, e.range) || e.text.len() > MAX_FILE_BYTES)
        || edits
            .windows(2)
            .any(|p| p[0].range.end > p[1].range.start || p[0].range.start == p[1].range.start)
    {
        return false;
    }
    let removed: usize = edits
        .iter()
        .map(|e| (e.range.end - e.range.start) as usize)
        .sum();
    let inserted: usize = edits.iter().map(|e| e.text.len()).sum();
    buffer.len() - removed + inserted <= MAX_FILE_BYTES
}
pub(super) fn result(request: &OperationRequest, result: &LanguageResult, buffer: &Buffer) -> bool {
    let shape = matches!(
        (&request.operation, result),
        (
            _,
            LanguageResult::Pending { .. } | LanguageResult::Unavailable { .. }
        ) | (
            LanguageOperation::Hover { .. },
            LanguageResult::Hover { .. }
        ) | (
            LanguageOperation::Completion { .. },
            LanguageResult::Completion { .. }
        ) | (
            LanguageOperation::Definitions { .. },
            LanguageResult::Definitions(_)
        ) | (LanguageOperation::Symbols, LanguageResult::Symbols(_))
            | (
                LanguageOperation::Diagnostics,
                LanguageResult::Diagnostics { .. }
            )
            | (
                LanguageOperation::Formatting { .. },
                LanguageResult::EditProposal(_)
            )
    );
    if !shape {
        return false;
    }
    // Bounded DTO text, no JSON parsing or rendering of arbitrary protocol data.
    let mut bytes = 0usize;
    let mut text = |s: &str| {
        bytes = bytes.saturating_add(s.len());
        bytes <= MAX_RESULT_BYTES
    };
    match result {
        LanguageResult::Pending { reason } | LanguageResult::Unavailable { reason } => text(reason),
        LanguageResult::Hover { contents, range: r } => {
            contents.len() <= 64
                && r.is_none_or(|r| range(buffer, r))
                && contents.iter().all(|s| text(s))
        }
        LanguageResult::Completion { items, .. } => {
            items.len() <= 512
                && items.iter().all(|i| {
                    text(&i.label)
                        && i.detail.as_ref().is_none_or(|s| text(s))
                        && i.insert_text.as_ref().is_none_or(|s| text(s))
                        && i.edit
                            .as_ref()
                            .is_none_or(|e| range(buffer, e.range) && text(&e.text))
                })
        }
        LanguageResult::Symbols(items) => {
            items.len() <= 1024
                && items
                    .iter()
                    .all(|i| range(buffer, i.range) && text(&i.name))
        }
        LanguageResult::Diagnostics { items, .. } => {
            items.len() <= 1024
                && items.iter().all(|i| {
                    range(buffer, i.range)
                        && i.severity.is_none_or(|s| (1..=4).contains(&s))
                        && text(&i.message)
                        && i.source.as_ref().is_none_or(|s| text(s))
                        && i.code.as_ref().is_none_or(|s| text(s))
                })
        }
        LanguageResult::Definitions(items) => {
            items.len() <= 256
                && items.iter().all(|i| {
                    i.document.scope == request.document.scope
                        && !i.document.document_id.is_empty()
                        && i.document.revision > 0
                        && (FileTarget {
                            project_directory_id: i.document.scope.project_directory_id.clone(),
                            path: i.path.clone(),
                        })
                        .valid()
                        && text(&i.path)
                        && text(&i.document.document_id)
                        && i.range.start <= i.range.end
                        && i.range.end as usize <= MAX_FILE_BYTES
                        && if i.document.document_id == request.document.document_id
                            || i.path == buffer.target.path
                        {
                            i.document == request.document
                                && i.path == buffer.target.path
                                && range(buffer, i.range)
                        } else {
                            true
                        }
                })
        } // Other retained documents: preview only, never guessed navigation.
        // Only the agent asks for these; the editor never accepts them.
        LanguageResult::Places(_) | LanguageResult::Rename(_) => false,
        LanguageResult::EditProposal(proposals) => {
            proposals.len() <= 1
                && proposals.iter().all(|p| {
                    p.document == request.document
                        && proposal(p, buffer)
                        && p.edits.iter().all(|e| text(&e.text))
                })
        }
    }
}

pub(super) fn completion(
    item: &CompletionItem,
    document: &DocumentVersion,
    buffer: &Buffer,
    offset: usize,
) -> Result<BufferEditProposal, &'static str> {
    let edit = match (&item.edit, &item.insert_text) {
        (Some(edit), _) => edit.clone(),
        (None, Some(text)) => TextEdit {
            range: ByteRange {
                start: offset as u32,
                end: offset as u32,
            },
            text: text.clone(),
        },
        _ => return Err("This completion can't be applied here."),
    };
    // Backend decoding has already distinguished PlainText from Snippet.
    // Literal ${name} / $0 source must not be reinterpreted by the frontend.
    let output = BufferEditProposal {
        document: document.clone(),
        path: buffer.target.path.clone(),
        edits: vec![edit],
    };
    if !proposal(&output, buffer) {
        return Err("The file changed. Request completions again.");
    }
    Ok(output)
}

pub(super) fn apply(proposal: &BufferEditProposal, buffer: &mut Buffer) -> Result<bool, String> {
    if !self::proposal(proposal, buffer) {
        return Err("This edit is out of date. Request it again.".into());
    }
    if buffer.composing() {
        return Err("Finish typing before applying the edit.".into());
    }
    let before = buffer.source();
    let mut after = before.clone();
    let mut edits: Vec<_> = proposal.edits.iter().collect();
    edits.sort_by_key(|e| (e.range.start, e.range.end));
    for edit in edits.into_iter().rev() {
        after.replace_range(
            edit.range.start as usize..edit.range.end as usize,
            &edit.text,
        );
    }
    if before == after {
        return Ok(false);
    }
    // The shared engine exposes one replacement transaction. Coalesce validated
    // same-revision edits to one exact replacement, retaining this Buffer/Undo.
    let edit = incremental_edit(&before, &after);
    let selections = buffer.selections().to_vec();
    buffer
        .select(vec![Selection {
            anchor: edit.range.start as usize,
            head: edit.range.end as usize,
        }])
        .map_err(|e| e.to_string())?;
    if let Err(error) = buffer.insert(buffer.revision(), &edit.text) {
        let _ = buffer.select(selections);
        return Err(error.to_string());
    }
    Ok(true)
}
