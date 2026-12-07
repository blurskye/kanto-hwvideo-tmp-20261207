//! Saved media is a gallery, not an administration table.
use super::*;
use std::{cell::RefCell, collections::BTreeSet, rc::Rc, time::Duration};

fn close_library(mut app: Signal<AppState>) {
    app.write().attachment_state.library_open = false;
    crate::primitives::focus::current().request("desktop-add-files");
}

/// A root-layer gallery cannot be clipped by the desktop composer or its motion.
#[component]
pub(crate) fn SavedFilesHost(app: Signal<AppState>) -> Element {
    rsx! { if app.read().attachment_state.library_open { LibraryDialog { app } } }
}

#[component]
fn LibraryDialog(app: Signal<AppState>) -> Element {
    let context = use_hook(|| {
        let state = app.peek();
        (state.auth.binding.clone(), state.chat.selected_chat)
    });
    use_effect(move || {
        // The gallery's guarded project picker may change its own file scope.
        // Stay open for that explicit choice; never follow a different chat/user.
        let stale = {
            let state = app.read();
            context != (state.auth.binding.clone(), state.chat.selected_chat)
                || state.chat.loading_chat
        };
        if stale {
            close_library(app);
        }
    });
    crate::features::back::use_back_handler(move || {
        close_library(app);
        true
    });
    rsx! {
        Div { class: "saved-files-overlay",
            onclick: move |_| close_library(app),
            onkeydown: move |event: KeyboardEvent| if event.key() == Key::Escape {
                event.prevent_default(); event.stop_propagation(); close_library(app);
            },
            Div { class: "saved-files-dialog", role: "dialog", aria_modal: "true", aria_label: "Saved files",
                onclick: move |event: MouseEvent| event.stop_propagation(),
                SavedFilesLibrary { app, on_attach: move |_| close_library(app), on_close: Some(EventHandler::new(move |_| close_library(app))) }
            }
        }
    }
}

#[component]
pub(crate) fn SavedFilesLibrary(
    mut app: Signal<AppState>,
    #[props(default)] on_attach: EventHandler<()>,
    #[props(default)] on_close: Option<EventHandler<()>>,
) -> Element {
    workspace::use_workspace(app);
    let directory = workspace::directory_id(&app.read());
    let mut selecting = use_signal(|| false);
    let mut selected = use_signal(BTreeSet::<String>::new);
    let mut confirming = use_signal(|| false);
    let mut deleting = use_signal(|| false);
    use_hook(|| crate::platform::diagnostics::media("saved gallery mount"));
    use_drop(|| crate::platform::diagnostics::media("saved gallery unmount"));
    let mut operation = use_signal(Edit::default);
    let target = Target::capture(&app.read());
    use_effect(use_reactive!(|target, directory| {
        operation.set(Edit::default());
        selected.write().clear();
        selecting.set(false);
        confirming.set(false);
        deleting.set(false);
        load_library(app, false);
    }));
    let (rows, advanced, loading, more) = {
        let state = app.read();
        let library = &state.attachment_state;
        if library.scope == library::scope(&state) {
            (
                library.library.clone(),
                library.library_start.is_some(),
                library.library_loading,
                library.library_more,
            )
        } else {
            (Vec::new(), false, false, false)
        }
    };
    let visible = rows
        .iter()
        .map(|row| row.file.id.clone())
        .collect::<BTreeSet<_>>();
    let count = selected.read().intersection(&visible).count();
    use_effect(use_reactive!(|visible| {
        if !selected.peek().is_subset(&visible) {
            selected.write().retain(|id| visible.contains(id));
            confirming.set(false);
        }
    }));
    let attach_target = target.clone();
    let delete_target = target.clone();
    let delete_source = run_view::capture(app);
    let attach_source = delete_source.clone();
    rsx! {
        Div { class: "saved-gallery",
            onkeydown: move |event: KeyboardEvent| if event.key() == Key::Escape && confirming() {
                event.prevent_default(); event.stop_propagation();
                if !deleting() { confirming.set(false); }
            },
            Div { class: "saved-gallery-toolbar",
            if !confirming() {
                h2 { if selecting() { "{count} selected" } else { "Saved" } }
            if selecting() {
                Div { class: "saved-gallery-actions",
                    Button { r#type: "button", disabled: count == 0 || deleting(),
                        onclick: move |_| {
                            if !attach_source.authority_current() { return; }
                            let ids = selected.peek().clone();
                            let mut state = app.write();
                            if state.attachment_state.scope != library::scope(&state) { return; }
                            let files = state.attachment_state.library.iter()
                                .filter(|a| ids.contains(&a.file.id))
                                .map(|a| a.file.clone())
                                .collect::<Vec<_>>();
                            if files.len() != ids.len() { return; }
                            if let Err(error) = attach_saved(&mut state, &attach_target, &files) {
                                drop(state);
                                crate::features::notice::show(app, error);
                                return;
                            }
                            drop(state);
                            selected.write().clear(); selecting.set(false); on_attach.call(());
                        }, "Attach"
                    }
                    Button { r#type: "button", class: "saved-gallery-delete", disabled: count == 0 || deleting(),
                        onclick: move |_| confirming.set(true), "Delete"
                    }
                }
            }
                Button { r#type: "button", class: "saved-gallery-text-button", disabled: deleting(),
                    onclick: move |_| { selecting.toggle(); selected.write().clear(); },
                    if selecting() { "Done" } else { "Select" }
                }
            } else {
                Div { class: "saved-gallery-confirm", role: "group", aria_label: "Confirm file deletion",
                    title: "Deleted files will no longer be available for new messages.",
                    span { "Delete {count} files?" }
                    Button { r#type: "button", autofocus: true, disabled: deleting(), onclick: move |_| confirming.set(false), "Cancel" }
                    Button { r#type: "button", class: "saved-gallery-delete", disabled: deleting(),
                        onclick: move |_| {
                            if deleting() || !delete_target.current(&app.peek()) || !delete_source.authority_current() { return; }
                            let ids = selected.peek().clone();
                            let source = delete_source.clone(); let target = delete_target.clone();
                            let ticket = operation.peek().clone();
                            deleting.set(true);
                            source.clone().spawn(async move {
                                let still_open = || operation.try_peek().is_ok_and(|current| *current == ticket);
                                let scratch_chat = target.project.is_none().then_some(target.chat);
                                let result = async {
                                    let endpoint = source.connection.endpoint.as_ref().map_err(Clone::clone)?;
                                    let directory = target.directory(&app.peek()).ok_or(ClientError::StaleContext)?;
                                    for id in ids {
                                        if !still_open() || !source.authority_current() || !target.current(&app.peek()) {
                                            return Err(ClientError::StaleContext);
                                        }
                                        endpoint.retire_attachment(directory.clone(), id.clone()).await?;
                                        if !source.authority_current() { return Err(ClientError::StaleContext); }
                                        app.with_mut(|state| {
                                            library::retired(state, &directory, &id);
                                            state.attachment_state.previews.retain(|p| p.stored_id.as_deref() != Some(id.as_str()));
                                            retire_from_drafts(state, &directory, scratch_chat, &id);
                                        });
                                        if still_open() && target.current(&app.peek()) {
                                            selected.write().remove(&id);
                                        }
                                    }
                                    Ok::<_, ClientError>(())
                                }.await;
                                if !still_open() { return; }
                                deleting.set(false); confirming.set(false);
                                if source.authority_current() && target.current(&app.peek()) {
                                    if let Err(error) = result { crate::features::notice::show(app, format!("Could not delete every selected file: {error}")); }
                                    if selected.peek().is_empty() { selecting.set(false); }
                                }
                            });
                        }, if deleting() { "Deleting…" } else { "Delete files" }
                    }
                }
            }
            if let Some(on_close) = on_close {
                Button { class: "saved-gallery-close", r#type: "button", aria_label: "Close saved files", autofocus: true, disabled: deleting(), onclick: move |_| on_close.call(()),
                    crate::components::shared::icons::IconClose {}
                }
            }
            }
            Div { class: "saved-gallery-scope",
                span { if app.read().projects.selected_id.is_some() { "Project files" } else { "Chat files" } }
                if let Some(path) = workspace::location(&app.read()) {
                    span { class: "text-xs text-kanto-muted break-all", "Location on this machine: {path}" }
                }
                crate::features::projects::ProjectPicker { app }
            }
            if let Some(error) = workspace::error(&app.read()) {
                p { class: "saved-gallery-empty", role: "alert", "{error}" }
                Button { class: "kanto-button", onclick: move |_| workspace::reload(app), "Retry chat files" }
            }
            if library::scope(&app.read()).is_none() {
                p { class: "saved-gallery-empty", role: "status", "Files you create or attach here are saved with this chat." }
            } else if let Some(error) = app.read().attachment_state.cache.error.clone() {
                p { class: "saved-gallery-empty", role: "alert", "{error}" }
                Button { r#type: "button", onclick: move |_| { app.with_mut(library::invalidate); load_library(app, false); }, "Retry" }
            } else if rows.is_empty() && app.read().attachment_state.cache.loaded {
                p { class: "saved-gallery-empty", "No saved files here" }
            }
            Div { class: "saved-gallery-grid", role: "group", aria_label: "Saved files",
                for a in rows {
                    GalleryTile { key: "{a.file.id}", app, file: a.file, selecting, selected, disabled: confirming() || deleting(), on_attach }
                }
            }
            if advanced {
                Button { r#type: "button", class: "saved-gallery-more", disabled: loading || confirming() || deleting(),
                    onclick: move |_| library::restart(app), "First page"
                }
            }
            if more {
                Button { r#type: "button", class: "saved-gallery-more", disabled: loading || confirming() || deleting(),
                    onclick: move |_| load_library(app, true), "More"
                }
            }
            RetainedDrafts { app }
            crate::features::recovered_drafts::RecoveryEntry { app }
        }
    }
}

fn attach_saved<'a>(
    state: &mut AppState,
    target: &Target,
    files: impl IntoIterator<Item = &'a StoredAttachment>,
) -> Result<(), &'static str> {
    if !target.current(state)
        || state.chat.loading_chat
        || state.chat.conversation_pending
        || state.projects.pending.is_some()
    {
        return Err("The chat changed. Choose the files again.");
    }
    let files = files.into_iter().collect::<Vec<_>>();
    if files.iter().any(|file| file.exceeds_model_image_limit()) {
        return Err(LARGE_IMAGE_SAVED);
    }
    for file in files {
        if !state.chat.attachments.iter().any(|a| a.id == file.id) {
            state.chat.attachments.push(file.clone());
        }
    }
    state.chat.draft_activity.edited();
    Ok(())
}

#[derive(Default)]
struct Hold {
    task: Option<dioxus::core::Task>,
    origin: Option<(i32, f64, f64)>,
    consumed: bool,
}
impl Hold {
    fn cancel(&mut self) {
        if let Some(task) = self.task.take() {
            task.cancel();
        }
        self.origin = None;
    }
}

#[component]
fn GalleryTile(
    mut app: Signal<AppState>,
    file: StoredAttachment,
    mut selecting: Signal<bool>,
    mut selected: Signal<BTreeSet<String>>,
    on_attach: EventHandler<()>,
    disabled: bool,
) -> Element {
    let source = run_view::capture(app);
    let target = Target::capture(&app.peek());
    let mut visible = use_signal(|| false);
    let image_file = file.clone();
    let image_scope = library::scope(&app.peek());
    let image_source = source.clone();
    let image = use_resource(move || {
        let visible = visible();
        let file = image_file.clone();
        let source = image_source.clone();
        let scope = image_scope.clone();
        async move {
            if !visible {
                return None;
            }
            library::thumbnail(app, source, scope, file).await
        }
    });
    let cached_image = library::cached(&app.read(), &file.id);
    let hold = use_hook(|| Rc::new(RefCell::new(Hold::default())));
    let blocked_hold = hold.clone();
    use_effect(use_reactive!(|disabled| {
        if disabled {
            blocked_hold.borrow_mut().cancel();
        }
    }));
    let down = hold.clone();
    let moving = hold.clone();
    let up = hold.clone();
    let cancel = hold.clone();
    let id = file.id.clone();
    let toggle_id = id.clone();
    let down_id = id.clone();
    let context_id = id.clone();
    let attached_file = file.clone();
    let active = selected.read().contains(&id);
    rsx! {
        Div { class: "saved-gallery-cell",
            Button { id: "saved-preview-{id}", r#type: "button", class: "saved-gallery-tile", disabled,
                aria_label: if selecting() { format!("Select {}", file.name) } else { format!("Attach {}", file.name) },
                aria_pressed: selecting().then(|| active.to_string()),
                onvisible: move |event: VisibleEvent| { let next = event.is_intersecting().unwrap_or(false); if next != *visible.peek() { visible.set(next); } },
                oncontextmenu: move |event: MouseEvent| {
                    event.prevent_default();
                    if disabled { return; }
                    selecting.set(true); selected.write().insert(context_id.clone());
                },
                onpointerdown: move |event: PointerEvent| {
                    if disabled || !event.is_primary() || event.trigger_button() != Some(dioxus::html::input_data::MouseButton::Primary) { return; }
                    let p = event.client_coordinates();
                    { let mut hold = down.borrow_mut(); hold.cancel(); hold.consumed = false; hold.origin = Some((event.pointer_id(), p.x, p.y)); }
                    let hold = down.clone(); let id = down_id.clone();
                    let task = spawn(async move {
                        futures_timer::Delay::new(Duration::from_millis(450)).await;
                        hold.borrow_mut().consumed = true;
                        selecting.set(true); selected.write().insert(id);
                    });
                    down.borrow_mut().task = Some(task);
                },
                onpointermove: move |event: PointerEvent| {
                    let p = event.client_coordinates();
                    let cancelled = moving.borrow().origin.is_some_and(|(id, x, y)| id != event.pointer_id() || (p.x-x).hypot(p.y-y) > 10.0);
                    if cancelled { moving.borrow_mut().cancel(); }
                },
                onpointerup: move |_| up.borrow_mut().cancel(),
                onpointercancel: move |_| cancel.borrow_mut().cancel(),
                onclick: move |_| {
                    if disabled || std::mem::take(&mut hold.borrow_mut().consumed) { return; }
                    if !source.authority_current() || !target.current(&app.peek()) { return; }
                    if selecting() {
                        let mut ids = selected.write();
                        if !ids.remove(&toggle_id) { ids.insert(toggle_id.clone()); }
                    } else {
                        let mut state = app.write();
                        if let Err(error) = attach_saved(&mut state, &target, [&attached_file]) {
                            drop(state);
                            crate::features::notice::show(app, error);
                            return;
                        }
                        drop(state); on_attach.call(());
                    }
                },
                if let Some(image) = cached_image.or_else(|| image.read().as_ref().and_then(Clone::clone)) {
                    img { src: "{image}", alt: "", loading: "lazy", draggable: "false" }
                } else if file.is_video() {
                    super::video::Poster {}
                } else {
                    crate::components::shared::icons::MatchIcon { name: if file.is_image() { "image" } else { "file" } }
                }
                if file.is_video() { span { class: "attachment-video-badge", aria_hidden: "true", "▶" } }
                if selecting() { span { class: "saved-gallery-check", if active { crate::components::shared::icons::LineIcon { size: 12, path { d: "M20 6 9 17l-5-5" } } } } }
            }
            if !file.is_image() { span { class: "saved-gallery-filename", title: "{file.name}", "{file.name}" } }
        }
    }
}

#[component]
fn RetainedDrafts(mut app: Signal<AppState>) -> Element {
    let state = app.read();
    let drafts = state
        .attachment_state
        .drafts
        .iter()
        .filter(|d| {
            Some(&d.binding) == state.auth.binding.as_ref()
                && Some(&d.directory) == workspace::directory_id(&state).as_ref()
                && d.chat == state.chat.selected_chat
        })
        .cloned()
        .collect::<Vec<_>>();
    let blocked = !state.chat.input.is_empty()
        || !state.chat.attachments.is_empty()
        || state.chat.draft_activity.composing
        || state.attachment_state.pending > 0;
    rsx! { for draft in drafts {
        Div { class: "saved-gallery-draft",
            Button { r#type: "button", disabled: blocked, onclick: {
                let draft = draft.clone();
                move |_| {
                    let mut s = app.write();
                    if s.chat.conversation_pending || s.projects.pending.is_some() || !s.chat.input.is_empty() || !s.chat.attachments.is_empty() || s.chat.draft_activity.composing || s.attachment_state.pending > 0 || s.auth.binding.as_ref() != Some(&draft.binding) || workspace::directory_id(&s).as_ref() != Some(&draft.directory) || s.chat.selected_chat != draft.chat { return; }
                    if let Some(i) = s.attachment_state.drafts.iter().position(|d| d == &draft) {
                        let draft = s.attachment_state.drafts.remove(i);
                        s.chat.input = draft.input; s.chat.attachments = draft.files; s.chat.draft_activity.edited();
                        if draft.removed_saved_file { s.ui.notice.show(RETIRED_FILE_REMOVED.into()); }
                    }
                }
            }, "Restore draft" }
            Button { r#type: "button", onclick: move |_| app.write().attachment_state.drafts.retain(|d| d != &draft), "Discard draft" }
        }
    } }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn file(id: &str) -> StoredAttachment {
        StoredAttachment {
            id: id.into(),
            name: format!("{id}.mp4"),
            content_type: "video/mp4".into(),
            size: 123,
        }
    }
    #[test]
    fn a_tap_attaches_and_multi_select_deduplicates_without_preview_or_send() {
        let mut state = AppState::default();
        state.chat.input = "keep my draft".into();
        let target = Target::capture(&state);
        let a = file("a");
        let b = file("b");
        assert!(attach_saved(&mut state, &target, [&a]).is_ok());
        assert!(attach_saved(&mut state, &target, [&a, &b, &a]).is_ok());
        assert_eq!(state.chat.attachments, vec![a, b]);
        assert_eq!(state.chat.input, "keep my draft");
        assert!(state.attachment_state.viewing.is_none());
        assert!(state.chat.pending_run_chat_id.is_none());
    }
    #[test]
    fn stale_scope_and_navigation_cannot_attach_a_gallery_selection() {
        let mut state = AppState::default();
        let target = Target::capture(&state);
        state.chat.conversation_pending = true;
        assert!(attach_saved(&mut state, &target, [&file("a")]).is_err());
        state.chat.conversation_pending = false;
        state.projects.selected_id = Some("other".into());
        assert!(attach_saved(&mut state, &target, [&file("a")]).is_err());
        assert!(state.chat.attachments.is_empty());
    }
    #[test]
    fn video_tiles_and_composer_use_static_posters_until_explicit_preview() {
        fn fixture() -> Element {
            let app = use_signal(AppState::default);
            let selecting = use_signal(|| false);
            let selected = use_signal(BTreeSet::<String>::new);
            rsx! {
                GalleryTile { app, file: file("saved-video"), selecting, selected,
                    disabled: false, on_attach: move |_| {} }
                AttachmentStrip { app, attachments: vec![file("attached-video")] }
            }
        }
        let mut dom = VirtualDom::new(fixture);
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        assert_eq!(html.matches("class=\"attachment-video-poster\"").count(), 2);
        assert!(!html.contains("<video"));
        assert!(html.contains("Attach saved-video.mp4"));
        assert!(html.contains("Preview attached-video.mp4"));
    }
    #[test]
    fn desktop_gallery_has_its_own_dialog_and_focused_close_control() {
        fn fixture() -> Element {
            let app = use_signal(|| {
                let mut s = AppState::default();
                s.attachment_state.library_open = true;
                s
            });
            rsx! { SavedFilesHost { app } }
        }
        let mut dom = VirtualDom::new(fixture);
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        assert!(html.contains("saved-files-dialog"));
        assert!(html.contains("aria-label=\"Close saved files\""));
        assert!(html.contains("autofocus"));
        assert!(!html.contains("composer-popover"));
    }
    #[test]
    fn gallery_has_selection_controls_not_administration_rows() {
        fn fixture() -> Element {
            let app = use_signal(AppState::default);
            rsx! { SavedFilesLibrary { app } }
        }
        let mut dom = VirtualDom::new(fixture);
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        assert!(html.contains("saved-gallery-grid"));
        assert!(html.contains("Select"));
        for text in [
            "Private files",
            "first 256",
            "Retire",
            "About file sharing",
            "Reload files",
        ] {
            assert!(!html.contains(text), "{text}");
        }
    }
}
