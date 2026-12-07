//! Actual chat file context. Selected projects and private scratch remain distinct.
use super::*;
use kanto_client::projects::ProjectConnection;
use kanto_contracts::projects::{ChatWorkspace, PrepareChatWorkspace};

#[derive(Clone, PartialEq)]
pub(super) struct Binding {
    pub(super) target: Target,
    pub(super) view: ChatWorkspace,
}
#[derive(Clone, PartialEq)]
pub(super) struct Acquisition {
    target: Target,
    request: PrepareChatWorkspace,
    accepted_chat: Option<i64>,
}

pub(crate) fn directory_id(state: &AppState) -> Option<String> {
    state
        .projects
        .selected_id
        .clone()
        .filter(|id| !id.is_empty())
        .or_else(|| {
            state
                .attachment_state
                .workspace
                .as_ref()
                .filter(|binding| binding.target.current(state))
                .map(|binding| binding.view.directory_id.clone())
        })
}
pub(crate) fn location(state: &AppState) -> Option<String> {
    if let Some(id) = &state.projects.selected_id {
        return state
            .projects
            .registered
            .iter()
            .find(|row| &row.id == id)
            .map(|row| row.path.clone());
    }
    state
        .attachment_state
        .workspace
        .as_ref()
        .filter(|binding| binding.target.current(state) && !binding.view.path.is_empty())
        .map(|binding| binding.view.path.clone())
}

/// The chat's own temp folder once the runtime made it (a chat with no project).
pub(crate) fn scratch_path(state: &AppState) -> Option<String> {
    if state.projects.selected_id.is_some() {
        return None;
    }
    state
        .attachment_state
        .workspace
        .as_ref()
        .filter(|binding| binding.target.current(state) && !binding.view.path.is_empty())
        .map(|binding| binding.view.path.clone())
}

/// Reads the chat's folder once, for the place panel's Temp row.
pub(crate) fn read(app: Signal<AppState>) {
    load(app);
}

/// Allocate correlation synchronously before opening a picker/capturing bytes.
/// All files from that same unsent chat share one stable workspace acceptance.
pub(crate) fn request(state: &mut AppState) -> Option<PrepareChatWorkspace> {
    if state.projects.selected_id.is_some() {
        return None;
    }
    let target = Target::capture(state);
    if let Some(old) = &state.attachment_state.workspace_request {
        let mut admitted_target = old.target.clone();
        if let Some(chat) = old.accepted_chat {
            admitted_target.chat = chat as usize;
        }
        if old.target == target || admitted_target == target {
            return Some(old.request.clone());
        }
    }
    let request = PrepareChatWorkspace {
        operation_id: format!("files-{}", crate::features::secrets::new_id()),
        chat_id: state.chat.selected_chat as i64,
    };
    state.attachment_state.workspace_request = Some(Acquisition {
        target,
        request: request.clone(),
        accepted_chat: None,
    });
    Some(request)
}

/// Adopt only a matching first-use response, retaining original authority. A
/// sibling file may observe the same acceptance; it never recaptures epochs.
pub(crate) fn accept(
    source: &run_view::Source,
    request: &PrepareChatWorkspace,
    view: &ChatWorkspace,
) -> Result<run_view::Source, ClientError> {
    if view.chat_id <= 0
        || view.directory_id.is_empty()
        || (request.chat_id > 0 && request.chat_id != view.chat_id)
    {
        return Err(ClientError::InvalidResponse);
    }
    let mut app = source.app;
    let matching = app
        .peek()
        .attachment_state
        .workspace_request
        .as_ref()
        .is_some_and(|old| old.request == *request);
    if !matching {
        return Err(ClientError::StaleContext);
    }
    let admitted = if source.file_current() {
        if source.chat_id == 0 {
            crate::features::conversations::materialize_pending(source, view.chat_id, "Files")
                .ok_or(ClientError::StaleContext)?
        } else {
            source.clone()
        }
    } else {
        let accepted = app
            .peek()
            .attachment_state
            .workspace_request
            .as_ref()
            .and_then(|old| old.accepted_chat);
        if accepted != Some(view.chat_id) || source.chat_id != 0 {
            return Err(ClientError::StaleContext);
        }
        let admitted = source.materialized_chat(view.chat_id);
        // Same old epoch, root, runtime, principal and project; only the chat
        // named by this exact acceptance advances.
        if !admitted.file_current() {
            return Err(ClientError::StaleContext);
        }
        admitted
    };
    app.with_mut(|state| {
        if let Some(old) = &mut state.attachment_state.workspace_request {
            old.accepted_chat = Some(view.chat_id);
        }
        state.attachment_state.workspace = Some(Binding {
            target: Target::capture(state),
            view: view.clone(),
        });
        state.attachment_state.workspace_error = None;
        state.attachment_state.workspace_read = None;
    });
    Ok(admitted)
}

pub(crate) async fn prepare(
    source: run_view::Source,
    request: Option<PrepareChatWorkspace>,
) -> Result<run_view::Source, ClientError> {
    let Some(request) = request else {
        source.revalidate_retained().await?;
        return Ok(source);
    };
    // Already accepted siblings continue under the original epoch, without
    // issuing a new admission from a stale chat-zero source.
    if source.file_current() {
        source.revalidate_retained().await?;
    }
    if !source.file_current() {
        let view = source
            .app
            .peek()
            .attachment_state
            .workspace
            .as_ref()
            .map(|binding| binding.view.clone())
            .ok_or(ClientError::StaleContext)?;
        return accept(&source, &request, &view);
    }
    let view = source
        .retained_endpoint()?
        .prepare_chat_workspace(request.clone())
        .await?;
    accept(&source, &request, &view)
}

pub(crate) fn use_workspace(app: Signal<AppState>) {
    let target = Target::capture(&app.read());
    let requested = app.read().attachment_state.workspace_read.clone();
    use_effect(use_reactive!(|target, requested| {
        load(app);
    }));
}
fn load(mut app: Signal<AppState>) {
    let source = run_view::capture(app);
    let target = Target::capture(&app.peek());
    if source.chat_id <= 0
        || source.project_directory_id().is_some()
        || !source.file_current()
        || app
            .peek()
            .attachment_state
            .workspace_read
            .as_ref()
            .is_some_and(|(old, _)| old == &target)
    {
        return;
    }
    let token = Edit::default();
    app.write().attachment_state.workspace_read = Some((target.clone(), token.clone()));
    source.clone().spawn(async move {
        let result = async {
            source.revalidate_retained().await?;
            source
                .retained_endpoint()?
                .chat_workspace(source.chat_id)
                .await
        }
        .await;
        if !source.file_current()
            || app.peek().attachment_state.workspace_read.as_ref() != Some(&(target.clone(), token))
        {
            return;
        }
        app.with_mut(|state| match result {
            Ok(view) => {
                state.attachment_state.workspace = view.map(|view| Binding { target, view });
                state.attachment_state.workspace_error = None;
            }
            Err(error) => {
                state.attachment_state.workspace = None;
                state.attachment_state.workspace_error =
                    Some(format!("Could not open chat files: {error}"));
            }
        });
    });
}

pub(crate) fn error(state: &AppState) -> Option<String> {
    state
        .attachment_state
        .workspace_read
        .as_ref()
        .filter(|(target, _)| target.current(state))
        .and(state.attachment_state.workspace_error.clone())
}
pub(crate) fn reload(mut app: Signal<AppState>) {
    app.write().attachment_state.workspace_read = None;
    load(app);
}
