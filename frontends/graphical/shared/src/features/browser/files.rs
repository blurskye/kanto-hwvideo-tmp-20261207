//! Browser files stay separate from the conversation's attachment selection.
//! Every request captures its original runtime, profile and project before await.
mod upload;

use super::{
    state::{SavedUpload, State},
    viewer::{self, Handles, Job},
};
use crate::{
    features::{run_view, workspace::Scope},
    models::AppState,
};
use dioxus::prelude::*;
use kanto_client::{
    attachments::AttachmentConnection, browser_sessions::BrowserSessionConnection,
    connection::ClientError,
};
use kanto_contracts::{attachments::Attachment, browser::*};

#[derive(Clone)]
struct Owner {
    source: run_view::Source,
    handles: Handles,
    generation: u64,
    profile: String,
    project: Option<String>,
    scope: Option<Scope>,
    chat: Option<i64>,
}

impl Owner {
    fn capture(app: Signal<AppState>, handles: Handles) -> Self {
        let state = app.peek();
        Self {
            source: run_view::capture(app),
            handles,
            generation: *handles.generation.peek(),
            profile: handles.state.peek().profile.clone(),
            project: state.projects.selected_id.clone(),
            scope: Scope::capture(&state),
            chat: (state.chat.selected_chat > 0).then_some(state.chat.selected_chat as i64),
        }
    }
    fn current(&self) -> bool {
        self.source.current()
            && viewer::is_current(self.handles, self.generation)
            && self
                .handles
                .state
                .try_peek()
                .is_ok_and(|state| state.profile == self.profile)
    }
    async fn endpoint(&self) -> Result<&crate::features::session::Endpoint, ClientError> {
        if !self.current() {
            return Err(ClientError::StaleContext);
        }
        self.source.revalidate().await?;
        if !self.current() {
            return Err(ClientError::StaleContext);
        }
        self.source.endpoint()
    }
}

#[derive(Clone, Default)]
struct Files {
    downloads: Vec<BrowserDownload>,
    loading: bool,
    busy: bool,
    error: Option<String>,
    picker: Option<Picker>,
}

#[derive(Clone)]
struct Picker {
    chooser: BrowserFileChooser,
    rows: Vec<Attachment>,
    selected: Vec<String>,
    cursor: Option<String>,
    more: bool,
}

fn flatten<T>(reply: Result<BrowserResult<T>, ClientError>) -> Result<T, String> {
    reply
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())
}

fn refresh(owner: Owner, mut files: Signal<Files>) {
    if !owner.current() || files.peek().loading || files.peek().busy {
        return;
    }
    files.write().loading = true;
    spawn(async move {
        let result = async {
            let endpoint = owner.endpoint().await.map_err(|error| error.to_string())?;
            flatten(endpoint.list_browser_downloads(owner.profile.clone()).await)
        }
        .await;
        if !owner.current() {
            return;
        }
        let mut shown = files.write();
        shown.loading = false;
        match result {
            Ok(rows) => {
                shown.downloads = rows;
                shown.error = None;
            }
            Err(error) => {
                shown.downloads.clear();
                shown.error = Some(error);
            }
        }
    });
}

fn change_download(
    app: Signal<AppState>,
    owner: Owner,
    mut files: Signal<Files>,
    download: BrowserDownloadRef,
    save: bool,
) {
    if !owner.current() || files.peek().busy {
        return;
    }
    files.write().busy = true;
    spawn(async move {
        let result = async {
            let endpoint = owner.endpoint().await.map_err(|error| error.to_string())?;
            if save {
                let project_directory_id = owner
                    .project
                    .clone()
                    .ok_or("Choose a project to save into.")?;
                endpoint
                    .save_browser_download(BrowserDownloadSaveRequest {
                        profile: download.profile,
                        id: download.id,
                        project_directory_id,
                        chat_id: owner.chat,
                    })
                    .await
                    .map_err(|error| error.to_string())?
                    .map_err(|error| error.message_with_details())
                    .map(|_| ())
            } else {
                flatten(endpoint.discard_browser_download(download).await)
            }
        }
        .await;
        if !owner.current() {
            return;
        }
        files.write().busy = false;
        match result {
            Ok(()) => refresh(owner, files),
            Err(error) => crate::features::notice::show(app, error),
        }
    });
}

fn choose_context(
    state: &State,
    project: &Option<String>,
) -> Option<(BrowserInputLease, BrowserFileChooser)> {
    project.as_ref()?;
    Some((
        state.input_lease()?,
        state.view.as_ref()?.file_chooser.clone()?,
    ))
}

fn load_saved(owner: Owner, mut files: Signal<Files>, more: bool) {
    if !owner.current() || files.peek().busy {
        return;
    }
    let Some((_, chooser)) = choose_context(&owner.handles.state.peek(), &owner.project) else {
        return;
    };
    let project = owner.project.clone().expect("checked project");
    let after = if more {
        files
            .peek()
            .picker
            .as_ref()
            .and_then(|picker| picker.cursor.clone())
    } else {
        None
    };
    if !more {
        files.write().picker = Some(Picker {
            chooser: chooser.clone(),
            rows: vec![],
            selected: vec![],
            cursor: None,
            more: false,
        });
    }
    files.write().busy = true;
    spawn(async move {
        let result = async {
            owner
                .endpoint()
                .await?
                .attachments_page(project, after)
                .await
        }
        .await;
        if !owner.current() {
            return;
        }
        let mut shown = files.write();
        shown.busy = false;
        let Some(picker) = shown
            .picker
            .as_mut()
            .filter(|picker| picker.chooser == chooser)
        else {
            return;
        };
        match result {
            Ok(rows) => {
                picker.more = !rows.is_empty();
                picker.cursor = rows.last().map(|row| row.file.id.clone());
                picker
                    .rows
                    .extend(rows.into_iter().filter(|row| !row.retired));
                shown.error = None;
            }
            Err(error) => shown.error = Some(error.to_string()),
        }
    });
}

fn toggle(picker: &mut Picker, id: String) {
    if picker.selected.contains(&id) {
        picker.selected.retain(|known| known != &id);
    } else if !picker.chooser.multiple {
        picker.selected = vec![id];
    } else if picker.selected.len() < MAX_CHOSEN_FILES {
        picker.selected.push(id);
    }
}

fn send_saved(owner: &Owner, mut files: Signal<Files>) {
    if !owner.current() || files.peek().busy {
        return;
    }
    let Some((lease, chooser)) = choose_context(&owner.handles.state.peek(), &owner.project) else {
        return;
    };
    let selected = files
        .peek()
        .picker
        .as_ref()
        .filter(|picker| picker.chooser == chooser)
        .map(|picker| picker.selected.clone())
        .unwrap_or_default();
    if selected.is_empty() {
        return;
    }
    send_files(owner, lease, chooser.id, selected);
}

fn send_files(
    owner: &Owner,
    lease: BrowserInputLease,
    chooser: String,
    attachment_ids: Vec<String>,
) -> bool {
    let Some(project_directory_id) = owner.project.clone() else {
        return false;
    };
    owner.current()
        && viewer::send(
            owner.handles,
            Job::Input {
                lease,
                command: BrowserCommand::ChooseFiles {
                    project_directory_id,
                    attachment_ids,
                    chooser,
                },
            },
        )
}

#[component]
pub(super) fn BrowserFiles(
    app: Signal<AppState>,
    scope: Scope,
    handles: Handles,
    connected: bool,
) -> Element {
    let generation = *handles.generation.read();
    let profile = handles.state.read().profile.clone();
    rsx! {
        if connected && scope.current(&app.read()) {
            FilePanel { key: "{generation}-{profile}", app, handles }
        }
    }
}

#[component]
fn FilePanel(app: Signal<AppState>, handles: Handles) -> Element {
    let mut open = use_signal(|| false);
    let mut files = use_signal(Files::default);
    let owner = Owner::capture(app, handles);
    let poll_owner = owner.clone();
    use_future(move || {
        let owner = poll_owner.clone();
        async move {
            loop {
                refresh(owner.clone(), files);
                futures_timer::Delay::new(std::time::Duration::from_secs(2)).await;
            }
        }
    });
    let chooser = handles
        .state
        .read()
        .view
        .as_ref()
        .and_then(|view| view.file_chooser.clone());
    let upload_saved = handles
        .state
        .read()
        .uploaded_files
        .as_ref()
        .is_some_and(|saved| {
            let app = app.read();
            saved.scope.current(&app)
                && app.auth.owner_identity().as_ref() == Some(&saved.owner)
                && owner.profile == saved.profile
        });
    let effect_chooser = chooser.clone();
    use_effect(use_reactive!(|effect_chooser| {
        let changed = files
            .peek()
            .picker
            .as_ref()
            .is_some_and(|picker| Some(&picker.chooser) != effect_chooser.as_ref());
        if changed {
            files.write().picker = None;
        }
    }));
    let shown = files.read().clone();
    let project = owner.project.is_some();
    let ask_for_project = needs_project(project, &shown.downloads);
    let can_choose = choose_context(&handles.state.read(), &owner.project).is_some();
    let refresh_owner = owner.clone();
    let picker_owner = owner.clone();
    let send_owner = owner.clone();
    rsx! {
        div { class: "kanto-browser-files",
            div { class: "kanto-browser-file-bar",
                if !shown.downloads.is_empty() {
                    button { class: "kanto-browser-icon", r#type: "button", title: "Downloads", aria_label: "Downloads", aria_expanded: open().to_string(), onclick: move |_| open.toggle(),
                        svg { view_box: "0 0 24 24", width: "16", height: "16", style: crate::components::shared::icons::OUTLINE_ICON_STYLE, "aria-hidden": "true",
                            path { d: "M12 3v12m-5-5 5 5 5-5M4 16v5h16v-5" }
                        }
                    }
                }
                if open() {
                    button { r#type: "button", disabled: shown.loading || shown.busy,
                        onclick: move |_| refresh(refresh_owner.clone(), files), "Refresh downloads" }
                }
                if chooser.is_some() {
                    button { r#type: "button", disabled: !can_choose || shown.busy,
                        onclick: move |_| load_saved(picker_owner.clone(), files, false), "Choose saved files for page" }
                    upload::UploadFiles { app, handles, disabled: !can_choose || shown.busy }
                    if !can_choose { span { "Take control and choose a project to send files to this page." } }
                }
            }
            if upload_saved { p { role: "status", "Uploaded files are in Saved files." } }
            if let Some(error) = shown.error { p { role: "alert", "{error}" } }
            if open() {
                div { class: "kanto-browser-file-list", aria_label: "Browser downloads",
                    if !shown.loading && shown.downloads.is_empty() { p { "No downloads." } }
                    for download in shown.downloads {
                        {
                            let save_owner = owner.clone(); let discard_owner = owner.clone();
                            let save_download = BrowserDownloadRef {
                                profile: download.profile.clone(),
                                id: download.id.clone(),
                            };
                            let discard_download = save_download.clone();
                            rsx! {
                                div { class: "kanto-browser-file-row", key: "{download.id}",
                                    span { "{download.name}" }
                                    span { "{download.state.as_str()}" }
                                    if let Some(size) = download.size { span { "{size} bytes" } }
                                    if let Some(detail) = download.detail { span { "{detail}" } }
                                    if download.state == BrowserDownloadState::Ready {
                                        button { r#type: "button", disabled: !project || shown.busy,
                                            onclick: move |_| change_download(app, save_owner.clone(), files, save_download.clone(), true), "Save to project" }
                                    }
                                    if download.state != BrowserDownloadState::Saved {
                                        button { r#type: "button", disabled: shown.busy,
                                            onclick: move |_| change_download(app, discard_owner.clone(), files, discard_download.clone(), false), "Discard download" }
                                    }
                                }
                            }
                        }
                    }
                    if ask_for_project { p { "Choose a project to save a download." } }
                }
            }
            if let Some(picker) = shown.picker {
                div { class: "kanto-browser-file-list", role: "group", aria_label: "Saved files for page",
                    p { "Choose files to send to the page." }
                    for row in picker.rows {
                        {
                            let id = row.file.id.clone(); let selected = picker.selected.contains(&id);
                            rsx! {
                                button { class: "kanto-browser-file-row", r#type: "button", key: "{id}",
                                    aria_pressed: selected.to_string(), disabled: shown.busy || !can_choose,
                                    onclick: move |_| { if let Some(picker) = files.write().picker.as_mut() { toggle(picker, id.clone()); } },
                                    "{row.file.name} · {row.file.size} bytes"
                                }
                            }
                        }
                    }
                    if picker.more {
                        button { r#type: "button", disabled: shown.busy,
                            onclick: move |_| load_saved(owner.clone(), files, true), "More saved files" }
                    }
                    button { r#type: "button", disabled: shown.busy || !can_choose || picker.selected.is_empty(),
                        onclick: move |_| { send_saved(&send_owner, files); }, "Send selected files to page" }
                    button { r#type: "button", onclick: move |_| files.write().picker = None, "Close file selection" }
                }
            }
        }
    }
}

/// Only a ready download can be saved, so only then does a missing project matter.
fn needs_project(project: bool, downloads: &[BrowserDownload]) -> bool {
    !project
        && downloads
            .iter()
            .any(|download| download.state == BrowserDownloadState::Ready)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn download(state: BrowserDownloadState) -> BrowserDownload {
        BrowserDownload {
            id: "dl_0123456789abcdef0123456789abcdef".into(),
            profile: "sandbox".into(),
            name: "report.csv".into(),
            state,
            size: Some(24),
            detail: None,
            attachment_id: None,
        }
    }

    #[test]
    fn asks_for_a_project_only_when_a_download_can_be_saved() {
        let saved = [download(BrowserDownloadState::Saved)];
        let ready = [download(BrowserDownloadState::Ready)];
        assert!(!needs_project(false, &saved));
        assert!(needs_project(false, &ready));
        assert!(!needs_project(true, &ready));
        assert!(!needs_project(false, &[]));
    }
}
