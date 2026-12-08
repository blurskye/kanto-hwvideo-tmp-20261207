use super::*;

fn row(state: &AppState, key: u64) -> Preview {
    Preview {
        key,
        target: Target::capture(state),
        file: StoredAttachment {
            id: String::new(),
            name: format!("photo-{key}.png"),
            content_type: "image/png".into(),
            size: 100,
        },
        stored_id: None,
        image: Some(Rc::new(selection::Image(
            "data:image/png;base64,cHJldmlldw==".into(),
        ))),
        video: None,
        selected: true,
        busy: true,
        progress: Some((42, 100)),
        error: None,
    }
}

#[test]
fn model_changes_do_not_move_files_but_navigation_and_authority_changes_do() {
    fn fixture() -> Element {
        let mut app = use_signal(|| {
            let mut state = AppState::default();
            state.auth.binding = Some(kanto_contracts::identity::SessionBinding {
                runtime_id: "a".repeat(32),
                principal_id: "owner".into(),
                session_id: "b".repeat(64),
            });
            state
        });
        crate::features::authority_retirement::fixtures::provide(app);
        use_hook(move || {
            let source = run_view::capture(app);
            let target = Target::capture(&app.peek());
            assert!(source.current());
            assert!(target.current(&app.peek()));
            app.write()
                .runtime
                .set_model_override("provider", "new-model".into());
            assert!(!source.current(), "Run intent must still be invalidated");
            assert!(source.authority_current());
            assert!(
                target.current(&app.peek()),
                "The image still belongs to this draft"
            );
            app.write().chat.input = "Continue typing while uploading".into();
            assert!(target.current(&app.peek()));
            app.write().chat.clear_attachments();
            assert!(
                !target.current(&app.peek()),
                "New chat must not receive an earlier image"
            );
            let target = Target::capture(&app.peek());
            app.write().projects.selected_id = Some("another-project".into());
            assert!(!target.current(&app.peek()));
            let target = Target::capture(&app.peek());
            app.write().auth.binding = Some(kanto_contracts::identity::SessionBinding {
                runtime_id: "a".repeat(32),
                principal_id: "another-user".into(),
                session_id: "b".repeat(64),
            });
            assert!(!target.current(&app.peek()));
        });
        rsx! {}
    }
    VirtualDom::new(fixture).rebuild_in_place();
}

#[test]
fn removing_a_pending_tile_unblocks_the_draft_immediately_without_retiring_files() {
    fn fixture() -> Element {
        let mut app = use_signal(AppState::default);
        use_hook(move || {
            let preview = row(&app.peek(), 1);
            app.with_mut(|s| {
                s.chat.input = "Keep typing".into();
                s.attachment_state.previews.push(preview);
                s.attachment_state.pending = 1;
                sync_uploads(s);
            });
            assert!(blocks_send(&app.peek()));
            assert_eq!(app.peek().chat.attachment_uploads, 1);
            dismiss(app, 1);
            assert!(!blocks_send(&app.peek()));
            assert_eq!(app.peek().chat.attachment_uploads, 0);
            assert_eq!(app.peek().chat.input, "Keep typing");
            assert_eq!(
                app.peek().attachment_state.pending,
                1,
                "Transport cleanup is independent of draft UI"
            );
            let mut failed = row(&app.peek(), 2);
            failed.busy = false;
            failed.error = Some("Upload interrupted".into());
            app.write().attachment_state.previews.push(failed);
            assert!(
                blocks_send(&app.peek()),
                "An error must not silently omit a selected file"
            );
            dismiss(app, 2);
            assert!(!blocks_send(&app.peek()));
        });
        rsx! {}
    }
    VirtualDom::new(fixture).rebuild_in_place();
}

#[test]
fn sent_attachments_reuse_preview_tiles_without_draft_removal_controls() {
    fn fixture() -> Element {
        let app = use_signal(|| {
            let mut state = AppState::default();
            let mut preview = row(&state, 1);
            preview.file.id = "sent-photo".into();
            preview.stored_id = Some(preview.file.id.clone());
            preview.busy = false;
            preview.progress = None;
            state.attachment_state.previews.push(preview);
            state
        });
        let files = app
            .read()
            .attachment_state
            .previews
            .iter()
            .map(|p| p.file.clone())
            .collect();
        rsx! { MessageAttachments {app, message_id:7, attachments:files} }
    }
    let mut dom = VirtualDom::new(fixture);
    dom.rebuild_in_place();
    let html = dioxus::ssr::render(&dom);
    assert!(html.contains("composer-attachment-strip message-attachment-strip"));
    assert!(html.contains("Sent attachments"));
    assert!(html.contains("Preview photo-1.png"));
    assert!(html.contains("<img "));
    assert!(html.contains("attachment-preview-message-7-"));
    assert!(!html.contains("Remove photo-1.png"));
    assert!(!html.contains("attachment-progress"));
}

#[test]
fn unselected_picker_never_renders_a_placeholder_or_changes_the_strip() {
    fn fixture() -> Element {
        let app = use_signal(|| {
            let mut state = AppState::default();
            let mut picking = row(&state, 1);
            picking.selected = false;
            picking.image = None;
            picking.file.content_type.clear();
            picking.file.name = "Selected file".into();
            state.attachment_state.previews.push(picking);
            state
        });
        rsx! { AttachmentStrip { app, attachments: vec![] } }
    }
    let mut dom = VirtualDom::new(fixture);
    dom.rebuild_in_place();
    let html = dioxus::ssr::render(&dom);
    // The zero-height presence owner stays mounted; no card/picker placeholder does.
    assert!(html.contains("data-open=\"false\""));
    assert!(!html.contains("composer-attachment-card"));
    assert!(!html.contains("Selected file"));
    assert!(!html.contains("attachment-progress"));
}

#[test]
fn thumbnails_progress_and_removal_keep_selection_order_without_warning_paragraphs() {
    fn fixture() -> Element {
        let app = use_signal(|| {
            let mut state = AppState::default();
            let pending = row(&state, 1);
            let mut ready = row(&state, 2);
            ready.file.id = "stored-image".into();
            ready.stored_id = Some(ready.file.id.clone());
            ready.busy = false;
            state.chat.attachments.push(ready.file.clone());
            let mut failed = row(&state, 3);
            failed.busy = false;
            failed.error = Some("Upload interrupted".into());
            state.attachment_state.previews = vec![pending, ready, failed];
            state
        });
        rsx! { AttachmentStrip { app, attachments: app.read().chat.attachments.clone() } }
    }
    let mut dom = VirtualDom::new(fixture);
    dom.rebuild_in_place();
    let html = dioxus::ssr::render(&dom);
    assert_eq!(html.matches("<img ").count(), 3);
    assert!(html.contains("Uploading 42%"));
    assert!(html.contains("Upload interrupted"));
    for key in 1..=3 {
        assert!(html.contains(&format!("Remove photo-{key}.png")));
    }
    assert!(html.find("photo-1.png") < html.find("photo-2.png"));
    assert!(html.find("photo-2.png") < html.find("photo-3.png"));
    assert!(!html.contains("25 MiB"));
    assert!(!html.contains("16 files"));
    assert!(!html.contains("Files stay in"));
}
