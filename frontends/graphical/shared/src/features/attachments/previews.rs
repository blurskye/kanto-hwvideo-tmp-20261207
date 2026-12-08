//! One compact attachment surface for both composers. Previews belong to the
//! draft, not the currently selected model; removing a tile cancels its upload.
use super::*;
use std::{rc::Rc, sync::Arc};
#[cfg(test)]
mod tests;

#[derive(Clone)]
pub(super) struct Slots(pub Arc<async_lock::Semaphore>);
impl Default for Slots {
    fn default() -> Self {
        Self(Arc::new(async_lock::Semaphore::new(4)))
    }
}
impl PartialEq for Slots {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

#[derive(Clone, PartialEq)]
pub(super) struct Target {
    pub(super) binding: Option<kanto_contracts::identity::SessionBinding>,
    pub(super) project: Option<String>,
    owner: Option<crate::features::session::OwnerIdentity>,
    pub(super) chat: usize,
    epoch: u64,
    authority: Edit,
}
impl Target {
    pub(super) fn capture(state: &AppState) -> Self {
        Self {
            binding: state.auth.binding.clone(),
            project: state.projects.selected_id.clone(),
            owner: state.auth.owner_identity(),
            chat: state.chat.selected_chat,
            epoch: state.chat.attachment_epoch,
            authority: state.chat_sessions.authority.clone(),
        }
    }
    pub(super) fn directory(&self, state: &AppState) -> Option<String> {
        self.current(state)
            .then(|| workspace::directory_id(state))
            .flatten()
    }
    pub(super) fn current(&self, state: &AppState) -> bool {
        *self == Self::capture(state)
    }
}

#[derive(Clone, PartialEq)]
pub(super) struct Preview {
    pub key: u64,
    pub target: Target,
    pub file: StoredAttachment,
    pub stored_id: Option<String>,
    pub image: Option<Rc<selection::Image>>,
    pub video: Option<super::video::Local>,
    // A picker request is not an attachment. Publish its tile only once the
    // selection (including its local thumbnail) has actually returned.
    pub selected: bool,
    pub busy: bool,
    pub progress: Option<(u64, u64)>,
    pub error: Option<String>,
}

pub(super) fn dismiss(mut app: Signal<AppState>, key: u64) {
    app.with_mut(|s| {
        if let Some(row) = s.attachment_state.previews.iter().find(|p| p.key == key) {
            if let Some(id) = &row.stored_id {
                s.chat.attachments.retain(|file| &file.id != id);
            }
        }
        s.attachment_state.previews.retain(|p| p.key != key);
        sync_uploads(s);
        s.chat.draft_activity.edited();
    });
}

pub(super) fn sync_uploads(state: &mut AppState) {
    state.chat.attachment_uploads = state
        .attachment_state
        .previews
        .iter()
        .filter(|p| p.busy && p.target.current(state))
        .count();
}

#[component]
pub(crate) fn AttachmentStrip(
    app: Signal<AppState>,
    attachments: Vec<StoredAttachment>,
) -> Element {
    let state = app.read();
    let rows = state
        .attachment_state
        .previews
        .iter()
        .filter(|p| p.selected && p.target.current(&state) && p.stored_id.is_none())
        .cloned()
        .collect::<Vec<_>>();
    let mut saved = attachments
        .into_iter()
        .map(|file| {
            let preview = state
                .attachment_state
                .previews
                .iter()
                .find(|p| {
                    p.stored_id.as_ref() == Some(&file.id)
                        && p.target.binding == state.auth.binding
                        && p.target.project == state.projects.selected_id
                })
                .cloned();
            (file, preview)
        })
        .collect::<Vec<_>>();
    saved.extend(rows.into_iter().map(|p| (p.file.clone(), Some(p))));
    saved.sort_by_key(|(_, preview)| preview.as_ref().map(|p| p.key).unwrap_or(0));
    let target = Target::capture(&state);
    drop(state);
    let rows: Vec<_> = saved
        .into_iter()
        .map(|(file, preview)| {
            let key = preview
                .as_ref()
                .map(|p| format!("upload-{}", p.key))
                .unwrap_or_else(|| file.id.clone());
            (key, file, preview)
        })
        .collect();
    // Scope changes dispose decoders immediately, including retained resources
    // whose previous result would otherwise survive while a new request loads.
    let epoch = use_hook(|| Rc::new(std::cell::RefCell::new((target.clone(), 0u64))));
    let generation = {
        let mut e = epoch.borrow_mut();
        if e.0 != target {
            e.0 = target.clone();
            e.1 += 1;
        }
        e.1
    };
    let mut retained = use_signal(|| (target.clone(), rows.clone()));
    let keys: Vec<_> = rows.iter().map(|r| r.0.clone()).collect();
    let mut displayed = if retained.read().0 == target {
        retained.read().1.clone()
    } else {
        Vec::new()
    };
    for row in &rows {
        if let Some(old) = displayed.iter_mut().find(|r| r.0 == row.0) {
            *old = row.clone();
        } else {
            displayed.push(row.clone());
        }
    }
    let next = displayed.clone();
    use_effect(use_reactive!(|next, target| {
        retained.set((target, next));
    }));
    let open = !rows.is_empty();
    rsx! {
        Div {class:"composer-attachment-height", "data-open":open.to_string(),
            inert:if open {None}else{Some("")},aria_hidden:(!open).to_string(),
            Div {class:"composer-attachment-clip",
                Div { class: "composer-attachment-strip", role: "group", aria_label: "Attachments", tabindex: "0",
                    onpointerdown: move |event: PointerEvent| event.stop_propagation(),
                    onwheel: move |event: WheelEvent| event.stop_propagation(),
                    for (key, file, preview) in displayed {
                        AttachmentPresence {key:"{generation}:{key}", app,file,preview,live:keys.contains(&key),
                            on_exit:{let key=key.clone();let target=target.clone();move |_| {
                                if retained.peek().0==target {retained.write().1.retain(|r|r.0!=key);}
                            }}
                        }
                    }
                }
            }
        }
    }
}

/// Sent files reuse the composer's tiles and preview path, without draft controls.
#[component]
pub(crate) fn MessageAttachments(
    app: Signal<AppState>,
    message_id: usize,
    attachments: Vec<StoredAttachment>,
) -> Element {
    attachment_tiles(
        app,
        format!("message-{message_id}"),
        "Sent attachments",
        attachments,
    )
}

#[component]
pub(crate) fn ResultAttachments(
    app: Signal<AppState>,
    attachments: Vec<StoredAttachment>,
) -> Element {
    attachment_tiles(app, "media-result".into(), "Generated files", attachments)
}

fn attachment_tiles(
    app: Signal<AppState>,
    prefix: String,
    label: &'static str,
    attachments: Vec<StoredAttachment>,
) -> Element {
    let state = app.read();
    rsx! {
        Div { class: "composer-attachment-strip message-attachment-strip", role: "group", aria_label: label, tabindex: "0",
            onpointerdown: move |event: PointerEvent| event.stop_propagation(),
            onwheel: move |event: WheelEvent| event.stop_propagation(),
            for file in attachments {
                AttachmentTile {
                    key: "{state.chat.attachment_epoch}:{prefix}:{file.id}",
                    app, removable: false, prefix: prefix.clone(),
                    preview: state.attachment_state.previews.iter().find(|p| p.stored_id.as_ref() == Some(&file.id)
                        && p.target.binding == state.auth.binding && p.target.project == state.projects.selected_id).cloned(),
                    file,
                }
            }
        }
    }
}

#[component]
fn AttachmentPresence(
    app: Signal<AppState>,
    file: StoredAttachment,
    preview: Option<Preview>,
    live: bool,
    on_exit: EventHandler<()>,
) -> Element {
    let reduced = try_consume_context::<crate::features::appearance::Appearance>()
        .is_some_and(|a| a.value().reduce_motion(*a.system.read()));
    // Each departing row owns its deadline: later additions cannot keep old
    // decoded images alive indefinitely by restarting a strip-wide timer.
    use_resource(use_reactive!(|live, reduced| async move {
        if !live {
            if !reduced {
                futures_timer::Delay::new(std::time::Duration::from_millis(240)).await;
            }
            on_exit.call(());
        }
    }));
    let mut width = use_signal(|| {
        if file.is_image() || file.is_video() || preview.as_ref().is_some_and(|p| p.image.is_some())
        {
            104.0
        } else {
            196.0
        }
    });
    rsx! { Div {class:"attachment-presence",style:format!("--attachment-width:{}px;",width()+8.0),"data-live":live.to_string(),
        inert:if live{None}else{Some("")},aria_hidden:(!live).to_string(),
        Div {class:"attachment-presence-body",onresize:move |e:ResizeEvent| {
            if let Ok(size)=e.data().get_border_box_size(){if size.width>0.0 && (*width.peek()-size.width).abs()>0.5 {width.set(size.width);}}
        },AttachmentTile {app,file,preview}}
    }}
}

#[component]
fn AttachmentTile(
    mut app: Signal<AppState>,
    file: StoredAttachment,
    preview: Option<Preview>,
    #[props(default = true)] removable: bool,
    #[props(default)] prefix: String,
) -> Element {
    let busy = preview.as_ref().is_some_and(|p| p.busy);
    let error = preview.as_ref().and_then(|p| p.error.clone());
    let progress = preview.as_ref().and_then(|p| p.progress);
    let local = preview.as_ref().and_then(|p| p.image.clone());
    let mut broken = use_signal(|| false);
    let source = run_view::capture(app);
    let target = Target::capture(&app.peek());
    let image_file = file.clone();
    let has_local = local.is_some();
    let image_scope = library::scope(&app.peek());
    // Restored/Saved files get bytes from their captured authorized connection,
    // never an unauthenticated URL or a device filesystem path.
    let loaded = use_resource(use_reactive!(|image_file, has_local, busy, image_scope| {
        let source = source.clone();
        let file = image_file;
        async move {
            if has_local || busy || !(file.is_image() || file.is_video()) || file.id.is_empty() {
                return None;
            }
            library::thumbnail(app, source, image_scope, file).await
        }
    }));
    let preview_failed = !has_local && !busy && loaded.read().as_ref().is_some_and(Option::is_none);
    let image = local
        .or_else(|| library::cached(&app.read(), &file.id))
        .or_else(|| loaded.read().as_ref().and_then(Clone::clone));
    let video = preview.as_ref().and_then(|p| p.video.clone());
    let is_video = file.is_video();
    let is_image =
        is_video || ((file.is_image() || image.is_some()) && !broken() && !preview_failed);
    let removing = file.id.clone();
    let key = preview.as_ref().map(|p| p.key);
    let prefix = if prefix.is_empty() {
        prefix
    } else {
        format!("{prefix}-")
    };
    let trigger_id = format!(
        "attachment-preview-{prefix}{}",
        key.map(|k| format!("upload-{k}"))
            .unwrap_or_else(|| file.id.clone())
    );
    let percent = progress
        .filter(|(_, total)| *total > 0)
        .map(|(done, total)| (done as u128 * 100 / total as u128).min(99) as u32);
    let status = if error.is_some() {
        "Upload failed".to_string()
    } else if progress.is_some_and(|(done, total)| total > 0 && done == total) {
        "Saving file".to_string()
    } else if let Some(percent) = percent {
        format!("Uploading {percent}%")
    } else if let Some((done, _)) = progress {
        format!(
            "Uploading · {}",
            kanto_frontend_shared::presentation::saved_files::size_label(done)
        )
    } else {
        "Preparing file".to_string()
    };
    rsx! {
        Div { class: if is_image { "composer-attachment-card attachment-image" } else { "composer-attachment-card attachment-document" },
            role: "group", aria_label: "{file.name}", aria_busy: busy, title: "{file.name}",
            if is_image {
                if is_video || image.is_some() {
                    Button { id: "{trigger_id}", class: "attachment-preview-open", r#type: "button", aria_label: "Preview {file.name}",
                        onclick: {
                            let image = image.clone(); let video = video.clone();
                            let file = file.clone();
                            move |_| {
                                let target = Target::capture(&app.peek());
                                app.with_mut(|state| {
                                    state.attachment_state.view_closing = false;
                                    state.attachment_state.viewing = Some(super::viewer::Request { target, file: file.clone(), image: image.clone(), video: video.clone(), upload_key: key, return_to: trigger_id.clone() });
                                });
                            }
                        },
                        if let Some(image) = image {
                            img { class: "attachment-thumbnail", src: "{image}", alt: "{file.name}", draggable: "false", loading: "lazy", onerror: move |_| broken.set(true) }
                        } else if is_video {
                            super::video::Poster {}
                        }
                        if is_video { span { class: "attachment-video-badge", aria_hidden: "true", "▶" } }
                    }
                } else {
                    span { class: "attachment-preview-placeholder", aria_label: "Loading image preview", "Image" }
                }
            } else {
                crate::components::shared::icons::MatchIcon { name: "file" }
                Div { class: "attachment-document-label",
                    span { class: "composer-attachment-name", "{file.name}" }
                    span { class: "composer-attachment-meta",
                        {kanto_frontend_shared::presentation::saved_files::size_label(file.size)}
                    }
                }
            }
            if busy || error.is_some() {
                Div { class: "attachment-progress", role: "status", aria_label: "{status}",
                    if error.is_some() { span { class: "attachment-failed", "!" } }
                    else {
                        svg { class: if percent.is_some() { "attachment-progress-ring" } else { "attachment-progress-ring attachment-progress-indeterminate" }, view_box: "0 0 32 32", "aria-hidden": "true",
                            circle { class: "attachment-progress-track", cx: "16", cy: "16", r: "12" }
                            circle { class: "attachment-progress-value", cx: "16", cy: "16", r: "12", path_length: "100", stroke_dasharray: "100", stroke_dashoffset: if let Some(p) = percent { (100-p).to_string() } else { "72".into() } }
                        }
                    }
                    span { class: "sr-only", "{status}" }
                }
            }
            if removable {
                Button { class: "composer-attachment-remove", r#type: "button", aria_label: "Remove {file.name}",
                    onclick: move |_| if let Some(key) = key { dismiss(app, key); } else { remove(app, &removing); },
                    crate::components::shared::icons::LineIcon { size: 14, stroke: 1.8, path { d: "M18 6 6 18" } path { d: "m6 6 12 12" } }
                }
            }
            if let Some(error) = error { span { class: "attachment-error-detail", role: "alert", "{error}" } }
        }
    }
}
