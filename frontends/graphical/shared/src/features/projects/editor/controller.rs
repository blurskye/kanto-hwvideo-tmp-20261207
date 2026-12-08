use super::{
    buffer::{Buffer, BufferError, Selection},
    store::{Document, EditorScope, EditorStore},
};
use crate::{
    features::{draft::Edit, notice, run_view},
    models::AppState,
};
use dioxus::prelude::*;
use kanto_client::{connection::ClientError, project_editor::EditorConnection};
use kanto_contracts::projects::editor::{FileTarget, SaveOutcome};

pub(super) fn edit(
    app: Signal<AppState>,
    mut store: Signal<EditorStore>,
    scope: &EditorScope,
    index: usize,
    operation: impl FnOnce(&mut Buffer) -> Result<(), BufferError>,
) {
    if !app.try_peek().is_ok_and(|s| scope.current(&s)) {
        return;
    }
    let Ok(mut state) = store.try_write() else {
        return;
    };
    if !state.accepts(scope, index) {
        return;
    }
    let document = &mut state.documents[index];
    if document.custody.is_some() {
        drop(state);
        notice::show(
            app,
            "Saving is not finished. Your text and Undo are kept until it is.",
        );
        return;
    }
    if let Err(error) = operation(&mut document.buffer) {
        drop(state);
        notice::show(app, error.to_string());
    }
}

/// Opens a project file in this view, or focuses its tab when it is already
/// open. Returns false when the request was refused, so a caller may retry.
pub(super) fn open_path(
    app: Signal<AppState>,
    store: Signal<EditorStore>,
    scope: EditorScope,
    path: String,
) -> bool {
    open_file(app, store, scope, path, None, None)
}

pub(super) fn open_from_tree(
    app: Signal<AppState>,
    store: Signal<EditorStore>,
    scope: EditorScope,
    path: String,
    close_explorer: Option<Signal<bool>>,
) {
    open_file(app, store, scope, path, None, close_explorer);
}

/// Opens a project file, or shows it when it is already open. `at` is a 1-based line and column
/// for the caret, placed as soon as the file is shown.
pub(super) fn open_at(
    app: Signal<AppState>,
    store: Signal<EditorStore>,
    scope: EditorScope,
    path: String,
    at: Option<(u32, u32)>,
) -> bool {
    open_file(app, store, scope, path, at, None)
}

fn open_file(
    app: Signal<AppState>,
    mut store: Signal<EditorStore>,
    scope: EditorScope,
    path: String,
    at: Option<(u32, u32)>,
    mut close_explorer: Option<Signal<bool>>,
) -> bool {
    if !scope.current(&app.peek()) {
        return false;
    }
    let blocked = {
        let state = store.peek();
        if state.view(&scope).is_some_and(|w| w.pending_open.is_some()) {
            Some("Wait for the file to finish opening.")
        } else if state
            .selected(&scope)
            .is_some_and(|i| state.documents[i].buffer.composing())
        {
            Some("Finish composing before opening a file.")
        } else {
            None
        }
    };
    if let Some(reason) = blocked {
        notice::show(app, reason);
        return false;
    }
    let target = FileTarget {
        project_directory_id: scope.project_directory_id.clone(),
        path,
    };
    if !target.valid() {
        notice::show(app, "Choose a relative file path in this project.");
        return false;
    }
    // The Explorer shows the open file: its folders expand, so it can be seen.
    store
        .write()
        .workspace(&scope)
        .explorer
        .reveal(&target.path);
    let existing = store.peek().index_of(&scope, &target);
    if let Some(index) = existing {
        // Opening an already retained model never reloads or discards its Undo.
        store.write().reopen(&scope, index);
        if let Some(at) = at {
            place_caret(&mut store.write().documents[index].buffer, at);
        }
        select(app, store, &scope, index);
        if let Some(ref mut open) = close_explorer {
            let _ = open.try_write().map(|mut open| *open = false);
        }
        return true;
    }
    let ticket = Edit::default();
    let selection_epoch = {
        let mut state = store.write();
        let workspace = state.workspace(&scope);
        workspace.pending_open = Some(ticket.clone());
        workspace.selection_epoch.clone()
    };
    let source = run_view::capture(app);
    source.clone().spawn(async move {
        let result = async {
            source.revalidate().await?;
            if !app.try_peek().is_ok_and(|s| scope.current(&s)) {
                return Ok(None);
            }
            let file = source.endpoint()?.open_file(target).await?;
            source.revalidate().await?;
            Ok::<_, ClientError>(Some(file))
        }
        .await;
        let Ok(mut state) = store.try_write() else {
            return;
        };
        // The tab may have closed while the file was loading.
        let Some(workspace) = state.view_mut(&scope) else {
            return;
        };
        if workspace.pending_open.as_ref() != Some(&ticket) {
            return;
        }
        workspace.pending_open = None;
        if !source.current() || !app.try_peek().is_ok_and(|s| scope.current(&s)) {
            return;
        }
        let result = match result {
            Ok(None) => return,
            Ok(Some(file)) => Buffer::open(file).map_err(|_| ClientError::ResponseTooLarge),
            Err(error) => Err(error),
        };
        match result {
            Ok(mut buffer) => {
                // A model may have appeared during the read. Keep its text and Undo.
                let index = match state.index_of(&scope, &buffer.target) {
                    Some(index) => index,
                    None => {
                        if let Some(at) = at {
                            place_caret(&mut buffer, at);
                        }
                        let index = state.documents.len();
                        state.documents.push(Document {
                            resource: scope.resource(),
                            buffer,
                            language: Default::default(),
                            pending_save: None,
                            pending_inspect: None,
                            observed: None,
                            save_conflict: false,
                            custody: None,
                            closed: false,
                        });
                        index
                    }
                };
                state.reopen(&scope, index);
                let workspace = state.workspace(&scope);
                if workspace.selection_epoch == selection_epoch {
                    workspace.selected = Some(index);
                    if let Some(ref mut open) = close_explorer {
                        let _ = open.try_write().map(|mut open| *open = false);
                    }
                }
            }
            Err(error) => {
                drop(state);
                notice::show(app, format!("File was not opened: {error}"));
            }
        }
    });
    true
}

pub(super) fn select(
    app: Signal<AppState>,
    mut store: Signal<EditorStore>,
    scope: &EditorScope,
    index: usize,
) {
    if !scope.current(&app.peek()) {
        return;
    }
    let mut state = store.write();
    if !state.accepts(scope, index) {
        return;
    }
    if state
        .selected(scope)
        .is_some_and(|i| state.documents[i].buffer.composing())
    {
        return;
    }
    let workspace = state.workspace(scope);
    workspace.selected = Some(index);
    workspace.selection_epoch = Edit::default();
}

/// Shown independently of errors from checking or saving the file again.
pub(super) const SAVE_CONFLICT: &str =
    "The file changed on disk. Your text was kept; compare before saving again.";

/// A conflict inspection is detached from the editable model and its history.
pub(super) fn inspect(
    app: Signal<AppState>,
    mut store: Signal<EditorStore>,
    scope: EditorScope,
    index: usize,
) {
    if !scope.current(&app.peek()) {
        return;
    }
    let ticket = Edit::default();
    let target = {
        let mut state = store.write();
        if !state.accepts(&scope, index) {
            return;
        }
        let document = &mut state.documents[index];
        if document.custody.is_some()
            || document.pending_inspect.is_some()
            || document.buffer.composing()
        {
            return;
        }
        document.pending_inspect = Some(ticket.clone());
        document.buffer.target.clone()
    };
    let source = run_view::capture(app);
    source.clone().spawn(async move {
        let result = async {
            source.revalidate().await?;
            if !app.try_peek().is_ok_and(|s| scope.current(&s)) {
                return Ok(None);
            }
            let file = source.endpoint()?.open_file(target).await?;
            source.revalidate().await?;
            Ok::<_, ClientError>(Some(file))
        }
        .await;
        let Ok(mut state) = store.try_write() else {
            return;
        };
        if !state.accepts(&scope, index) {
            return;
        }
        let document = &mut state.documents[index];
        if document.pending_inspect.as_ref() != Some(&ticket) {
            return;
        }
        document.pending_inspect = None;
        if !source.current() || !app.try_peek().is_ok_and(|s| scope.current(&s)) {
            return;
        }
        match result {
            Ok(None) => {}
            Ok(Some(file)) => document.observed = Some(file),
            Err(error) => {
                drop(state);
                notice::show(
                    app,
                    format!("Couldn't check the file: {error}. Your text was kept."),
                );
            }
        }
    });
}

pub(super) fn adopt_checkpoint(
    app: Signal<AppState>,
    mut store: Signal<EditorStore>,
    scope: &EditorScope,
    index: usize,
    revision: u64,
    file: &kanto_contracts::projects::editor::FileSnapshot,
) {
    if !app.try_peek().is_ok_and(|s| scope.current(&s)) {
        return;
    }
    let Ok(mut state) = store.try_write() else {
        return;
    };
    if !state.accepts(scope, index) {
        return;
    }
    let document = &mut state.documents[index];
    if document.custody.is_some()
        || document.pending_save.is_some()
        || document.pending_inspect.is_some()
        || document.observed.as_ref() != Some(file)
    {
        return;
    }
    match document.buffer.adopt_checkpoint(revision, file) {
        Ok(()) => {
            document.observed = None;
            document.save_conflict = false;
        }
        Err(error) => {
            drop(state);
            notice::show(app, error.to_string());
        }
    }
}

pub(super) fn request_discard(
    app: Signal<AppState>,
    mut store: Signal<EditorStore>,
    scope: EditorScope,
    index: usize,
) {
    if !app.try_peek().is_ok_and(|s| scope.current(&s)) {
        return;
    }
    let Ok(mut state) = store.try_write() else {
        return;
    };
    if !state.accepts(&scope, index) {
        return;
    }
    let d = &state.documents[index];
    if d.custody.is_some()
        || !d.buffer.dirty()
        || d.buffer.composing()
        || d.pending_save.is_some()
        || d.pending_inspect.is_some()
    {
        return;
    }
    let form = super::store::Discard {
        scope,
        index,
        revision: d.buffer.revision(),
        path: d.buffer.target.path.clone(),
        close: false,
    };
    state.discard = Some(form);
}

/// Closes a file tab. Unsaved edits are confirmed and discarded before the tab closes.
pub(super) fn request_close(
    app: Signal<AppState>,
    mut store: Signal<EditorStore>,
    scope: EditorScope,
    index: usize,
) {
    if !app.try_peek().is_ok_and(|s| scope.current(&s)) {
        return;
    }
    let Ok(mut state) = store.try_write() else {
        return;
    };
    if !state.accepts(&scope, index) {
        return;
    }
    let (dirty, revision, path) = {
        let document = &state.documents[index];
        if document.custody.is_some()
            || document.pending_save.is_some()
            || document.pending_inspect.is_some()
            || document.buffer.composing()
        {
            return;
        }
        (
            document.buffer.dirty(),
            document.buffer.revision(),
            document.buffer.target.path.clone(),
        )
    };
    if dirty {
        state.discard = Some(super::store::Discard {
            scope,
            index,
            revision,
            path,
            close: true,
        });
    } else {
        let retired = state.close_document(&scope, index);
        drop(state);
        if let Some(version) = retired {
            super::language::close_server_copy(app, version);
        }
    }
}

pub(super) fn save(
    app: Signal<AppState>,
    mut store: Signal<EditorStore>,
    scope: EditorScope,
    index: usize,
) {
    if !scope.current(&app.peek()) {
        return;
    }
    let ticket = Edit::default();
    let submitted = {
        let mut state = store.write();
        if !state.accepts(&scope, index) {
            return;
        }
        let document = &mut state.documents[index];
        if document.custody.is_some() || document.pending_save.is_some() || !document.buffer.dirty()
        {
            return;
        }
        let submitted = match document.buffer.save_ticket() {
            Ok(ticket) => ticket,
            Err(error) => {
                drop(state);
                notice::show(app, error.to_string());
                return;
            }
        };
        document.pending_save = Some(ticket.clone());
        submitted
    };
    let source = run_view::capture(app);
    source.clone().spawn(async move {
        let result = async {
            source.revalidate().await?;
            if !app.try_peek().is_ok_and(|s| scope.current(&s)) {
                return Ok(None);
            }
            let outcome = source
                .endpoint()?
                .save_file(submitted.request.clone())
                .await?;
            source.revalidate_runtime().await?;
            Ok::<_, ClientError>(Some(outcome))
        }
        .await;
        let Ok(mut state) = store.try_write() else {
            return;
        };
        if !state.accepts(&scope, index) {
            return;
        }
        let document = &mut state.documents[index];
        if document.pending_save.as_ref() != Some(&ticket) {
            return;
        }
        document.pending_save = None;
        let result = match result {
            Ok(None) => return,
            Ok(Some(outcome)) => Ok(outcome),
            Err(error) => Err(error),
        };
        // Settle the original model even if the reader changed chat/file. A
        // changed authenticated session cannot adopt the old outcome. Never
        // redirect a captured save or retry an uncertain network mutation.
        if !source.runtime_current() {
            drop(state);
            notice::show(
                app,
                "This save reply is from an earlier session. Check the file before saving again.",
            );
            return;
        }
        let mut saved = false;
        let mut failure = None;
        match result {
            Ok(SaveOutcome::Saved { file }) if document.buffer.acknowledge(&submitted, &file) => {
                document.save_conflict = false;
                document.observed = None;
                saved = true;
            }
            Ok(SaveOutcome::Conflict { .. }) | Err(ClientError::Conflict) => {
                document.save_conflict = true;
                document.observed = None;
            }
            Ok(_) => failure = Some("Couldn't confirm the save. Your edits were kept.".to_owned()),
            Err(error) => {
                failure = Some(format!(
                    "Couldn't confirm the save: {error} Your text was kept."
                ))
            }
        }
        drop(state);
        if let Some(message) = failure {
            notice::show(app, message);
        }
        if saved {
            super::language::request_diagnostics(app, store, &scope, index);
        }
    });
}

/// The byte at a 1-based line and column, counted the way the language server counts them. A
/// column counts characters, and a column past its line's end stops at that line's end.
pub(super) fn offset_at(buffer: &Buffer, line: u32, column: u32) -> usize {
    let index = (line.max(1) as usize - 1).min(buffer.line_count().saturating_sub(1));
    let span = buffer.line_range(index);
    let text = buffer.slice(span.clone());
    let within = text
        .char_indices()
        .nth(column.saturating_sub(1) as usize)
        .map_or(text.len(), |(at, _)| at);
    span.start + within
}

fn place_caret(buffer: &mut Buffer, (line, column): (u32, u32)) {
    let at = offset_at(buffer, line, column);
    if buffer.select(vec![Selection::caret(at)]).is_ok() {
        buffer.reveal_primary();
    }
}
