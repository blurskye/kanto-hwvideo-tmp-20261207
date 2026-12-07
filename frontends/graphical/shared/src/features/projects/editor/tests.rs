use super::*;
use super::{buffer::Buffer, store::Document};
use kanto_contracts::{
    identity::SessionBinding,
    projects::editor::{FileRevision, FileSnapshot, FileTarget},
};
fn fixture() -> Element {
    let app = use_signal(|| {
        let mut state = AppState::default();
        state.auth.binding = Some(SessionBinding {
            runtime_id: "ab".repeat(16),
            principal_id: "owner".into(),
            session_id: "cd".repeat(32),
        });
        state.projects.selected_id = Some("grant".into());
        state
    });
    let scope = EditorScope::capture(&app.peek()).unwrap();
    let seed_scope = scope.clone();
    let store = use_signal(move || {
        let mut state = EditorStore::default();
        state.documents.push(Document {
            resource: seed_scope.resource(),
            buffer: Buffer::open(FileSnapshot {
                target: FileTarget {
                    project_directory_id: "grant".into(),
                    path: "src/main.rs".into(),
                },
                revision: FileRevision("ab".repeat(32)),
                content: "fn main() {}\n日本語\n".into(),
            })
            .unwrap(),
            language: Default::default(),
            closed: false,
            pending_save: None,
            pending_inspect: None,
            observed: None,
            save_conflict: false,
            custody: None,
        });
        state.reopen(&seed_scope, 0);
        state.workspace(&seed_scope).selected = Some(0);
        state
    });
    rsx! { EditorPane { app, scope: Some(scope), store, active: true } }
}
#[test]
fn unverified_labels_do_not_expose_retained_source_including_hidden_dom() {
    let mut dom = VirtualDom::new(fixture);
    dom.rebuild_in_place();
    let html = dioxus::ssr::render(&dom);
    assert!(html.contains("class=\"kanto-editor-visible-lines\""));
    // The stylesheet names glyphs even when NONE exist. Inspect actual nodes,
    // and separately forbid every seeded source/path/preedit byte in the DOM.
    assert!(!html.contains("class=\"kanto-editor-glyph\""));
    assert!(!html.contains("fn main") && !html.contains("日本語"));
    assert!(!html.contains("src/main.rs"));
    assert!(!html.contains("UTF-8 · revision 0"));
    assert!(html.contains("Editor contents are hidden"));
    let receiver = html
        .split("<textarea")
        .nth(1)
        .unwrap()
        .split("</textarea>")
        .next()
        .unwrap();
    assert!(receiver.contains("Source text input"));
    assert!(!receiver.contains("fn main"));
    assert!(!receiver.contains("日本"));
    assert!(!html.contains("Syntax ready"));
}
#[test]
fn the_editor_is_laid_out_like_the_mock_with_no_panel_of_its_own() {
    let mut dom = VirtualDom::new(fixture);
    dom.rebuild_in_place();
    let html = dioxus::ssr::render(&dom);
    // File tabs on top with the Files toggle, the side panel on the right with
    // History and Explorer, and the status row under the code.
    assert!(html.contains("aria-label=\"Open files\""));
    assert!(html.contains("class=\"kanto-editor-icon kanto-editor-files-toggle\""));
    let side = html.split("aria-label=\"Explorer\"").nth(1).unwrap();
    let segmented = side.split("aria-label=\"Side panel\"").nth(1).unwrap();
    assert!(segmented.contains(">History<") && segmented.contains(">Explorer<"));
    assert!(html.contains("class=\"kanto-editor-status\""));
    // The workspace owns the terminal below; no bottom panel, activity bar,
    // Refresh or typed glyph icons are left here.
    for gone in [
        "TERMINAL",
        "PROBLEMS",
        "Refresh",
        "kanto-editor-panel",
        "kanto-ide-activity",
        "New file",
        "×",
        "▾",
        "▸",
    ] {
        assert!(!html.contains(gone), "{gone}");
    }
}

#[test]
fn the_phone_editor_has_its_own_top_bar() {
    fn phone() -> Element {
        let app = use_signal(|| {
            let mut state = AppState::default();
            state.auth.binding = Some(SessionBinding {
                runtime_id: "ab".repeat(16),
                principal_id: "owner".into(),
                session_id: "cd".repeat(32),
            });
            state.projects.selected_id = Some("grant".into());
            state
        });
        let store = use_signal(EditorStore::default);
        let scope = EditorScope::capture(&app.peek()).unwrap();
        rsx! { EditorPane { app, scope: Some(scope), store, active: true, phone: true, on_back: |_| {} } }
    }
    let mut dom = VirtualDom::new(phone);
    dom.rebuild_in_place();
    let html = dioxus::ssr::render(&dom);
    let bar = html
        .split("class=\"phone-tool-top kanto-editor-phonebar\"")
        .nth(1)
        .unwrap()
        .split("</header>")
        .next()
        .unwrap();
    assert!(bar.contains("aria-label=\"Back to chat\""));
    assert!(bar.contains("<h2"));
    assert!(bar.contains("aria-label=\"Files\""));
    assert!(
        !html.contains("aria-label=\"Open files\""),
        "the phone lists files in a sheet"
    );
}

#[test]
fn a_link_selects_the_exact_registered_directory() {
    let mut state = crate::models::AppState::default();
    state.projects.registered = vec![
        kanto_contracts::projects::ProjectDirectory {
            id: "d1".into(),
            label: "Saved".into(),
            path: "/a".into(),
            record_id: Some(3),
        },
        kanto_contracts::projects::ProjectDirectory {
            id: "d2".into(),
            label: "Loose".into(),
            path: "/b".into(),
            record_id: None,
        },
    ];
    assert_eq!(super::project_value(&state, "d1").as_deref(), Some("d:d1"));
    assert_eq!(super::project_value(&state, "d2").as_deref(), Some("d:d2"));
    assert_eq!(super::project_value(&state, "missing"), None);
}
