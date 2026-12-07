//! Project-scoped stale-while-refresh metadata and bounded thumbnail custody.
use super::*;
use crate::platform::diagnostics::media as log;
use std::{
    collections::{BTreeMap, VecDeque},
    rc::Rc,
};

// Iroh authenticates through the root's immutable connection and may not expose
// an HTTP cookie binding. Never treat that native session as an empty gallery.
#[derive(Clone, PartialEq)]
pub(super) struct Scope {
    owner: Edit,
    binding: Option<kanto_contracts::identity::SessionBinding>,
    principal: Option<String>,
    project: String,
    identity: Option<crate::features::session::OwnerIdentity>,
    authority: Edit,
}
const THUMBNAILS: usize = 32;
#[cfg(test)]
mod tests;
#[derive(Clone, Default, PartialEq)]
pub(crate) struct Cache {
    pub videos: video::Cache,
    pub loaded: bool,
    pub(crate) error: Option<String>,
    thumbnails: VecDeque<(String, Rc<selection::Image>)>,
    slots: Slots,
    thumbnail_reads: BTreeMap<String, Rc<Edit>>,
}

impl Cache {
    fn insert(&mut self, id: String, image: Rc<selection::Image>) {
        self.thumbnails.retain(|(key, _)| key != &id);
        self.thumbnails.push_back((id, image));
        while self.thumbnails.len() > THUMBNAILS {
            self.thumbnails.pop_front();
        }
    }
}

pub(super) fn scope(state: &AppState) -> Option<Scope> {
    Some(Scope {
        owner: state.attachment_state.library_owner.clone(),
        binding: state.auth.binding.clone(),
        principal: state.auth.principal_id.clone(),
        project: workspace::directory_id(state)?,
        identity: state.auth.owner_identity(),
        authority: state.chat_sessions.authority.clone(),
    })
}

fn discard_denied(data: &mut State, error: &ClientError) {
    if matches!(
        error,
        ClientError::Unauthorized | ClientError::Forbidden | ClientError::StaleContext
    ) {
        data.library.clear();
        data.library_more = false;
        data.library_start = None;
        data.cache = Cache::default();
    }
}

pub(super) fn invalidate(state: &mut AppState) {
    let current = scope(state);
    let data = &mut state.attachment_state;
    // The current read will discard its result and start a first-page read.
    // Keep it alive to service that restart after this local change.
    if data.library_restart && data.library_loading && current.is_some() && data.scope == current {
        return;
    }
    // Keep the last snapshot visible; only its in-flight refresh is invalidated.
    data.operation = Edit::default();
    data.library_loading = false;
    data.library_restart = false;
}

pub(super) fn retired(state: &mut AppState, directory: &str, id: &str) {
    if !state
        .attachment_state
        .scope
        .as_ref()
        .is_some_and(|scope| scope.project == directory)
    {
        return;
    }
    invalidate(state);
    let data = &mut state.attachment_state;
    data.library.retain(|attachment| attachment.file.id != id);
    data.cache.thumbnail_reads.remove(id);
    data.cache.thumbnails.retain(|(key, _)| key != id);
    data.cache.videos.remove(id);
}

pub(super) fn upload_needs_refresh(state: &mut AppState, attachment: &Attachment) -> bool {
    let Some(scope) = scope(state) else {
        return false;
    };
    if state.attachment_state.scope.as_ref() != Some(&scope)
        || scope.project != attachment.project_directory_id
    {
        return false;
    }
    // Only the server can place a new ID in the ordered window.
    if state.attachment_state.library_loading {
        state.attachment_state.library_restart = true;
    } else {
        state.attachment_state.library_start = None;
        invalidate(state);
    }
    true
}

pub(crate) fn use_prefetch(app: Signal<AppState>) {
    workspace::use_workspace(app);
    let scope = scope(&app.read());
    use_effect(use_reactive!(|scope| {
        if scope.is_some() {
            load(app, false);
        }
    }));
}

pub(super) fn cached(state: &AppState, id: &str) -> Option<Rc<selection::Image>> {
    if state.attachment_state.scope != scope(state) {
        return None;
    }
    state
        .attachment_state
        .cache
        .thumbnails
        .iter()
        .find(|(key, _)| key == id)
        .map(|(_, image)| image.clone())
}

pub(super) async fn thumbnail(
    mut app: Signal<AppState>,
    source: run_view::Source,
    scope: Option<Scope>,
    file: StoredAttachment,
) -> Option<Rc<selection::Image>> {
    let scope = scope?;
    if !(file.is_image() || file.is_video())
        || !source.authority_current()
        || self::scope(&app.peek()).as_ref() != Some(&scope)
    {
        return None;
    }
    if let Some(image) = cached(&app.peek(), &file.id) {
        return Some(image);
    }
    let (read, slots) = app.with_mut(|state| {
        let cache = &mut state.attachment_state.cache;
        // Only outstanding reads need to be invalidated on retirement.
        cache
            .thumbnail_reads
            .retain(|_, read| Rc::strong_count(read) > 1);
        let read = cache.thumbnail_reads.entry(file.id.clone()).or_default();
        (read.clone(), cache.slots.0.clone())
    });
    let current = || {
        let state = app.peek();
        self::scope(&state).as_ref() == Some(&scope)
            && state.attachment_state.cache.thumbnail_reads.get(&file.id) == Some(&read)
    };
    let _permit = slots.acquire_arc().await;
    if !source.authority_current() || !current() {
        return None;
    }
    if let Some(image) = cached(&app.peek(), &file.id) {
        return Some(image);
    }
    let preview = source
        .connection
        .endpoint
        .as_ref()
        .ok()?
        .attachment_preview(scope.project.clone(), file.id.clone(), false)
        .await
        .ok()?;
    if !source.authority_current() || !current() {
        return None;
    }
    let png = preview.png_base64?;
    let image = selection::Image::data("image/png", &STANDARD.decode(png).ok()?);
    app.with_mut(|state| {
        if state.attachment_state.scope.as_ref() != Some(&scope) {
            return;
        }
        state.attachment_state.cache.insert(file.id, image.clone());
    });
    Some(image)
}

const MAX_ROWS: usize = 1024;

pub(crate) fn snapshot(state: &AppState) -> State {
    if scope(state).is_some() && scope(state) == state.attachment_state.scope {
        state.attachment_state.clone()
    } else {
        State::default()
    }
}

pub(crate) fn restart(mut app: Signal<AppState>) {
    let source = run_view::capture(app);
    let queued = app.with_mut(|state| {
        let current = scope(state);
        let data = &mut state.attachment_state;
        if current.is_some() && data.scope == current && data.library_loading {
            data.library_restart = true;
            true
        } else {
            data.library_start = None;
            false
        }
    });
    if !queued {
        load_from(app, source, false);
    }
}

fn bound_window(data: &mut State) {
    let excess = data.library.len().saturating_sub(MAX_ROWS);
    if excess > 0 {
        data.library_start = Some(data.library[excess - 1].file.id.clone());
        data.library.drain(..excess);
    }
}

pub(crate) fn load(app: Signal<AppState>, append: bool) {
    load_from(app, run_view::capture(app), append);
}

fn load_from(mut app: Signal<AppState>, source: run_view::Source, append: bool) {
    let Some(scope) = scope(&app.peek()) else {
        return;
    };
    {
        let state = app.peek();
        let data = &state.attachment_state;
        if data.scope.as_ref() == Some(&scope) {
            if data.library_loading {
                return;
            }
        }
    }
    let edit = Edit::default();
    let (after, wanted) = app.with_mut(|s| {
        let data = &mut s.attachment_state;
        if data.scope.as_ref() != Some(&scope) {
            data.library.clear();
            data.library_more = false;
            data.library_start = None;
            data.cache = Cache::default();
            data.scope = Some(scope.clone());
        }
        data.operation = edit.clone();
        data.library_loading = true;
        data.library_restart = false;
        data.cache.error = None;
        (
            if append {
                data.library
                    .last()
                    .map(|a| a.file.id.clone())
                    .or_else(|| data.library_start.clone())
            } else {
                data.library_start.clone()
            },
            if append {
                1
            } else {
                data.library.len().clamp(1, MAX_ROWS)
            },
        )
    });
    log(format!(
        "saved list start append={append} cached={}",
        app.peek().attachment_state.library.len()
    ));
    source.clone().spawn(async move {
        // Refresh every already-loaded page before atomically replacing the list.
        // The old list and images stay visible throughout the request.
        let result = async {
            let endpoint = source.connection.endpoint.as_ref().map_err(Clone::clone)?;
            let mut cursor = after;
            let mut rows = Vec::new();
            loop {
                let page = endpoint
                    .attachments_page(scope.project.clone(), cursor.clone())
                    .await?;
                if !source.authority_current() || self::scope(&app.peek()).as_ref() != Some(&scope)
                {
                    return Err(ClientError::StaleContext);
                }
                let more = page.len() == ATTACHMENT_PAGE_ROWS;
                let next = page.last().map(|a| a.file.id.clone());
                rows.extend(page);
                if !more || rows.len() >= wanted {
                    return Ok((rows, more));
                }
                cursor = next;
            }
        }
        .await;
        if !source.authority_current()
            || self::scope(&app.peek()).as_ref() != Some(&scope)
            || app.peek().attachment_state.operation != edit
        {
            log("saved list stale result discarded");
            return;
        }
        if app.peek().attachment_state.library_restart {
            app.with_mut(|s| {
                let data = &mut s.attachment_state;
                data.library_loading = false;
                data.library_start = None;
                if let Err(error) = &result {
                    discard_denied(data, error);
                }
            });
            load_from(app, source, false);
            return;
        }
        let prefetch = app.with_mut(|s| {
            let data = &mut s.attachment_state;
            data.library_loading = false;
            match result {
                Ok((rows, more)) => {
                    log(format!(
                        "saved list complete rows={} videos={}",
                        rows.len(),
                        rows.iter().filter(|a| a.file.is_video()).count()
                    ));
                    data.library_more = more;
                    data.cache.loaded = true;
                    if append {
                        data.library.extend(rows);
                    } else {
                        data.library = rows;
                    }
                    bound_window(data);
                    data.cache
                        .thumbnails
                        .retain(|(id, _)| data.library.iter().any(|a| &a.file.id == id));
                    data.library
                        .iter()
                        .take(12)
                        .filter(|a| a.file.is_image() || a.file.is_video())
                        .map(|a| a.file.clone())
                        .collect::<Vec<_>>()
                }
                Err(error) => {
                    log(format!("saved list failed kind={error:?}"));
                    discard_denied(data, &error);
                    // Show failures in Saved, not as an unrelated composer error.
                    data.cache.error = Some(format!("Could not refresh saved files: {error}"));
                    Vec::new()
                }
            }
        });
        for file in prefetch {
            let source = source.clone();
            let scope = scope.clone();
            source.clone().spawn(async move {
                thumbnail(app, source, Some(scope), file).await;
            });
        }
    });
}
