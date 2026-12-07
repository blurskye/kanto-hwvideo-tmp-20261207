//! Behavioral tests for the chat workspace; these are not native evidence.
use super::*;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

#[derive(Default)]
struct Probe {
    app: Option<Signal<AppState>>,
    phone: Option<Signal<bool>>,
    active: Option<Signal<bool>>,
    stores: Option<Stores>,
    editor_mounts: Rc<Cell<usize>>,
    sends: Rc<Cell<usize>>,
}
fn fixture(probe: Rc<RefCell<Probe>>) -> Element {
    let app = use_signal(|| {
        let mut state = AppState::default();
        state.auth.binding = Some(kanto_contracts::identity::SessionBinding {
            runtime_id: "a".repeat(32),
            principal_id: "owner".into(),
            session_id: "b".repeat(64),
        });
        state.chat.input = "retained draft".into();
        state
    });
    crate::features::authority_retirement::fixtures::provide(app);
    crate::features::chat_sessions::provide(app);
    let phone = use_signal(|| false);
    let active = use_signal(|| true);
    use_hook(|| {
        probe.borrow_mut().app = Some(app);
        probe.borrow_mut().phone = Some(phone);
        probe.borrow_mut().active = Some(active);
    });
    let mounts = probe.borrow().editor_mounts.clone();
    rsx! {
        Frame { app, phone: phone(), suspended: !active(), on_load_chat: |_| {},
            Toggle { app }
            RetainedEditor { app, mounts }
        }
    }
}
#[component]
fn RetainedEditor(app: Signal<AppState>, mounts: Rc<Cell<usize>>) -> Element {
    use_hook(move || mounts.set(mounts.get() + 1));
    rsx! { crate::primitives::controls::Textarea { aria_label: "Retained test composer", value: app.read().chat.input.clone(), oninput: |_| {} } }
}
fn settle(dom: &mut VirtualDom) {
    for _ in 0..16 {
        dom.render_immediate_to_vec();
    }
    crate::features::authority_retirement::fixtures::settle(dom);
}

#[test]
fn closed_pane_cannot_scroll_the_page_sideways() {
    // The closed pane waits beside the conversation. Only `overflow: clip` stops focus
    // and scrollIntoView from scrolling the clipped workbench.
    let css = include_str!("workspace.css");
    let rule = css
        .split('}')
        .find(|rule| rule.contains(".kanto-chat-workbench {"))
        .unwrap();
    assert!(rule.contains("overflow: clip"));
}

#[test]
fn workspace_has_one_header_toggle_internal_tabs_and_no_admin_or_fake_tools() {
    let probe = Rc::new(RefCell::new(Probe::default()));
    let mut dom = VirtualDom::new_with_props(fixture, probe.clone());
    dom.rebuild_in_place();
    settle(&mut dom);
    let mut app = probe.borrow().app.unwrap();
    let scope = Scope::capture(&app.peek()).unwrap();
    app.write().workspace.toggle(scope.clone());
    settle(&mut dom);
    let html = dioxus::ssr::render(&dom);
    assert_eq!(html.matches("class=\"kanto-workspace-toggle\"").count(), 1);
    // No tabs: the panel lists what a tab can show, and the + is hidden.
    assert_eq!(html.matches("role=\"tab\"").count(), 0);
    assert!(html.contains("class=\"kanto-desktop-surfaces\""));
    assert!(html.contains(">New tab</h2>"));
    assert!(tag(&html, "class=\"kanto-workbench-new-tab\"").contains("hidden"));
    for tool in Tool::ALL {
        assert!(html.contains(&format!(">{}<", tool.label())));
    }
    for glyph in [">+<", "←", "Unrestricted"] {
        assert!(!html.contains(glyph), "{glyph}");
    }
    assert!(!html.contains(">Workflows<"));
    assert!(!html.contains(">Media<"));
    assert!(html.contains("Pick a project first"));
    assert!(!html.contains("class=\"kanto-terminal\""));
    app.write().workspace.add(&scope, Tool::Subagents);
    settle(&mut dom);
    let html = dioxus::ssr::render(&dom);
    assert_eq!(html.matches("role=\"tab\"").count(), 1);
    assert!(!html.contains("class=\"kanto-desktop-surfaces\""));
    assert!(html.contains("No subagents in this chat"));
    assert!(html.contains("aria-label=\"Close Subagents tab\""));
    assert!(!html.contains("New task"));
    assert!(!html.contains("Lead ·"));
    assert!(!html.contains("<form"));
    assert_eq!(html.matches("<textarea").count(), 1);
}

#[test]
fn wide_side_panel_button_sits_in_the_corner_then_at_the_header_end() {
    fn corner(probe: Rc<RefCell<Probe>>) -> Element {
        let app = use_signal(|| {
            let mut state = AppState::default();
            state.auth.binding = Some(kanto_contracts::identity::SessionBinding {
                runtime_id: "a".repeat(32),
                principal_id: "owner".into(),
                session_id: "b".repeat(64),
            });
            state
        });
        crate::features::authority_retirement::fixtures::provide(app);
        crate::features::chat_sessions::provide(app);
        use_hook(|| probe.borrow_mut().app = Some(app));
        rsx! { Frame { app, corner: true, on_load_chat: |_| {} } }
    }
    let probe = Rc::new(RefCell::new(Probe::default()));
    let mut dom = VirtualDom::new_with_props(corner, probe.clone());
    dom.rebuild_in_place();
    settle(&mut dom);
    let html = dioxus::ssr::render(&dom);
    assert_eq!(html.matches("class=\"kanto-workbench-corner\"").count(), 1);
    assert_eq!(html.matches("class=\"kanto-workspace-toggle\"").count(), 1);
    assert!(html.contains("aria-label=\"Show side panel\""));
    assert!(!html.contains("class=\"kanto-workbench-header-end\""));
    let mut app = probe.borrow().app.unwrap();
    let scope = Scope::capture(&app.peek()).unwrap();
    app.write().workspace.toggle(scope);
    settle(&mut dom);
    let html = dioxus::ssr::render(&dom);
    assert!(!html.contains("class=\"kanto-workbench-corner\""));
    assert_eq!(html.matches("class=\"kanto-workspace-toggle\"").count(), 1);
    assert!(html.contains("class=\"kanto-workbench-header-end\""));
    assert!(html.contains("aria-label=\"Hide side panel\""));
}

#[test]
fn desktop_new_tab_follows_the_rendered_tabs() {
    let probe = Rc::new(RefCell::new(Probe::default()));
    let mut dom = VirtualDom::new_with_props(fixture, probe.clone());
    dom.rebuild_in_place();
    let mut app = probe.borrow().app.unwrap();
    let scope = Scope::capture(&app.peek()).unwrap();
    app.write().workspace.toggle(scope.clone());
    // Nothing caps the panel's tabs.
    for count in [0, 1, 5, 24] {
        app.with_mut(|state| {
            let entry = state.workspace.get_mut(&scope).unwrap();
            while entry.tabs.len() < count {
                entry.add(Tool::Terminal).unwrap();
            }
        });
        settle(&mut dom);
        let html = dioxus::ssr::render(&dom);
        let strip = html
            .split("class=\"kanto-workbench-strip\"")
            .nth(1)
            .unwrap();
        let (tabs, after) = strip
            .split_once("class=\"kanto-workspace-new-wrap\"")
            .unwrap();
        assert_eq!(tabs.matches("role=\"tab\"").count(), count);
        assert!(!tabs.contains("kanto-workbench-new-tab"));
        let button = tag(after, "class=\"kanto-workbench-new-tab\"");
        assert_eq!(button.contains("hidden"), count == 0);
        // Lucide plus, never a typed glyph.
        assert!(after.contains("d=\"M12 5v14\""));
        assert!(!after.contains(">+<"));
        assert!(!after.contains("role=\"tab\""));
    }
}

#[test]
fn desktop_browser_tab_uses_session_favicon_or_globe() {
    let probe = Rc::new(RefCell::new(Probe::default()));
    let mut dom = VirtualDom::new_with_props(fixture, probe.clone());
    dom.rebuild_in_place();
    let mut app = probe.borrow().app.unwrap();
    let scope = Scope::capture(&app.peek()).unwrap();
    app.write().workspace.toggle(scope.clone());
    let tab = app.write().workspace.add(&scope, Tool::Browser).unwrap();
    for icon in [
        Some("https://example.com/favicon.ico"),
        Some("http://example.com/favicon.png"),
        Some("data:image/png;base64,AA=="),
        None,
        Some(""),
        Some("javascript:alert(1)"),
        Some("file:///private/icon.png"),
    ] {
        let view = serde_json::from_value(serde_json::json!({
            "profile": "sandbox", "revision": 1, "phase": "running", "detail": null,
            "agent_grant": "read_only", "input_owner": "agent", "input_lease": null,
            "file_chooser": null, "url": "https://example.com/", "title": "Example",
            "viewport_width": 1280, "viewport_height": 800,
            "tabs": [{ "id": 1, "url": "https://example.com/", "title": "Example", "active": true, "icon": icon }]
        })).unwrap();
        {
            let mut app = app.write();
            let entry = app.workspace.get_mut(&scope).unwrap();
            let mut reply: kanto_contracts::browser::BrowserSessionView = view;
            reply.created_tab = Some(1);
            if entry.tab(tab).unwrap().browser.binding.is_none() {
                entry.browser_created(tab, &reply);
            }
            entry.sync_browser(&reply, true);
        }
        settle(&mut dom);
        let html = dioxus::ssr::render(&dom);
        let pane = app.peek().workspace.get(&scope).unwrap().id;
        let marker = format!("id=\"{}\"", tab_id(pane, tab));
        let button = html
            .split(&marker)
            .nth(1)
            .unwrap()
            .split("</button>")
            .next()
            .unwrap();
        let supported = icon.is_some_and(|icon| icon.starts_with("data:image/"));
        assert_eq!(button.contains("<img"), supported, "{button}");
        assert_eq!(button.contains("<svg"), !supported, "{button}");
        if supported {
            assert!(button.contains(&format!("src=\"{}\"", icon.unwrap())));
            assert!(button.contains("alt=\"\""));
        }
    }
}

// Dioxus uses one process-wide converter. Run each custom converter without
// any other test that could replace it during dispatch.
fn isolated_event_test(name: &str) -> bool {
    const CHILD: &str = "KANTO_WORKSPACE_EVENT_TEST";
    if std::env::var(CHILD).as_deref() == Ok(name) {
        return true;
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([name, "--nocapture"])
        .env(CHILD, name)
        .output()
        .unwrap();
    assert!(
        output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    false
}

#[test]
fn broken_tab_favicon_falls_back_and_a_new_url_can_load() {
    if !isolated_event_test("broken_tab_favicon_falls_back_and_a_new_url_can_load") {
        return;
    }
    struct FailedImage;
    impl dioxus::html::HasImageData for FailedImage {
        fn load_error(&self) -> bool {
            true
        }
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
    }
    struct ImageEvents;
    macro_rules! converter {
        (enum Event { $(
            #[convert = $convert:ident] #[events = [$($events:tt)*]]
            $(#[raw = [$($raw:tt)*]])? $group:ident($data:ident),
        )* }) => { impl dioxus::html::HtmlEventConverter for ImageEvents {
            $(fn $convert(&self, _: &dioxus::html::PlatformEventData) -> dioxus::html::$data { converter!(@data $convert) })*
        } };
        (@data convert_image_data) => { dioxus::html::ImageData::new(FailedImage) };
        (@data $other:ident) => { panic!("unexpected fixture event: {}", stringify!($other)) };
    }
    dioxus::html::with_html_event_groups!(converter);
    fn icon(probe: Rc<RefCell<Option<Signal<String>>>>) -> Element {
        let source = use_signal(|| "data:image/png;base64,AA==".to_owned());
        *probe.borrow_mut() = Some(source);
        rsx! { desktop::TabIcon { tool: Tool::Browser, icon: Some(source()) } }
    }
    let probe = Rc::new(RefCell::new(None));
    let mut dom = VirtualDom::new_with_props(icon, probe.clone());
    let mutations = dom.rebuild_to_vec();
    let image = mutations
        .edits
        .iter()
        .find_map(|edit| match edit {
            dioxus::core::Mutation::NewEventListener { name, id } if name == "error" => Some(*id),
            _ => None,
        })
        .unwrap();
    assert!(dioxus::ssr::render(&dom).contains("<img"));
    let _converter = crate::install_test_event_converter(ImageEvents);
    dom.runtime().handle_event(
        "error",
        Event::new(
            Rc::new(dioxus::html::PlatformEventData::new(Box::new(()))),
            false,
        )
        .into_any(),
        image,
    );
    settle(&mut dom);
    let html = dioxus::ssr::render(&dom);
    assert!(!html.contains("<img"));
    assert!(html.contains("<svg"));
    probe
        .borrow()
        .unwrap()
        .set("data:image/png;base64,AQ==".into());
    settle(&mut dom);
    let html = dioxus::ssr::render(&dom);
    assert!(html.contains("src=\"data:image/png;base64,AQ==\""));
    assert!(!html.contains("<svg"));
}

#[test]
fn closing_resizing_and_narrow_navigation_keep_composer_and_inspector_mounted() {
    let probe = Rc::new(RefCell::new(Probe::default()));
    let mut dom = VirtualDom::new_with_props(fixture, probe.clone());
    dom.rebuild_in_place();
    let mut app = probe.borrow().app.unwrap();
    let mut phone = probe.borrow().phone.unwrap();
    let scope = Scope::capture(&app.peek()).unwrap();
    app.write().workspace.toggle(scope.clone());
    app.write().workspace.add(&scope, Tool::Subagents);
    settle(&mut dom);
    let id = app.peek().workspace.get(&scope).unwrap().id;
    for (open, narrow) in [(false, false), (true, true), (false, true), (true, false)] {
        app.with_mut(|state| {
            let entry = state.workspace.get_mut(&scope).unwrap();
            entry.open = open;
            entry.width = Some(712.0);
        });
        phone.set(narrow);
        let changes = dom.render_immediate_to_vec();
        assert!(
            !changes.edits.iter().any(|edit| matches!(edit,
            dioxus::core::Mutation::NewEventListener { name, .. } if name == "input")),
            "retained inputs were remounted"
        );
        settle(&mut dom);
        let html = dioxus::ssr::render(&dom);
        assert!(
            html.contains("aria-label=\"Subagent activity\""),
            "inspector remains mounted when closed"
        );
        assert!(html.contains(&pane_id(id)));
        assert_eq!(html.contains("Back to chat"), narrow);
        assert_eq!(probe.borrow().editor_mounts.get(), 1);
        assert_eq!(app.peek().chat.input, "retained draft");
        assert_eq!(app.peek().workspace.get(&scope).unwrap().width, Some(712.0));
    }
}

#[test]
fn desktop_draws_none_of_the_phone_tools_frame() {
    let probe = Rc::new(RefCell::new(Probe::default()));
    let mut dom = VirtualDom::new_with_props(fixture, probe.clone());
    dom.rebuild_in_place();
    let mut app = probe.borrow().app.unwrap();
    let scope = Scope::capture(&app.peek()).unwrap();
    app.write().workspace.toggle(scope.clone());
    settle(&mut dom);
    for tool in [None, Some(Tool::Subagents), Some(Tool::Browser)] {
        if let Some(tool) = tool {
            app.write().workspace.add(&scope, tool);
        }
        settle(&mut dom);
        let html = dioxus::ssr::render(&dom);
        assert!(html.contains("kanto-workbench-pane"));
        for phone in [
            "phone-tool-",
            "phone-address",
            "phone-work-",
            "phone-surfaces",
            "phone-new-tab",
            "Tools panel",
        ] {
            assert!(!html.contains(phone), "{phone} on desktop");
        }
    }
}

#[test]
fn matching_unsent_acceptance_keeps_the_mounted_pane_identity() {
    assert_materialized_pane(Tool::Browser, None);
    assert_materialized_pane(Tool::Subagents, None);
    assert_materialized_pane(Tool::Subagents, Some("admitted-project"));
}

fn assert_materialized_pane(tool: Tool, project_id: Option<&str>) {
    let probe = Rc::new(RefCell::new(Probe::default()));
    let mut dom = VirtualDom::new_with_props(fixture, probe.clone());
    dom.rebuild_in_place();
    let mut app = probe.borrow().app.unwrap();
    let old = Scope::capture(&app.peek()).unwrap();
    app.write().workspace.toggle(old.clone());
    settle(&mut dom);
    app.write().workspace.add(&old, tool);
    app.write().workspace.get_mut(&old).unwrap().width = Some(712.0);
    settle(&mut dom);
    let before = app.peek().workspace.get(&old).unwrap().clone();
    let id = before.id;
    app.with_mut(|state| {
        let owner = old.owner.unwrap();
        let ticket = crate::features::draft::Edit::default();
        let binding = state.auth.owner_identity().unwrap();
        let retained = crate::features::run_view::RetainedSubmission {
            binding: Some(binding.clone()),
            chat_id: 0,
            project_directory_id: None,
            prompt: "submitted".into(),
            attachments: vec![],
        };
        let started = kanto_contracts::runs::StartedAgentRun {
            run_id: "recorded-run".into(),
            chat_id: 19,
            title: "Accepted chat".into(),
        };
        state.chat.pending_submission = Some(ticket.clone());
        assert!(crate::features::chat_sessions::state::record_admission(
            state, owner, &ticket, &retained, &started
        ));
        state.chat.pending_submission = None;
        assert!(crate::features::chat_sessions::state::materialize(
            state,
            0,
            19,
            "Accepted chat"
        ));
        state.chat.attachment_epoch += 1;
        let project = kanto_contracts::projects::ProjectSelection {
            record: None,
            directory: project_id.map(|id| kanto_contracts::projects::ProjectDirectory {
                id: id.into(),
                label: "Authorized assignment".into(),
                path: "/test/not-opened".into(),
                record_id: None,
            }),
        };
        crate::features::projects::apply_chat_snapshot(state, project.clone());
        assert!(accepted_origin(
            state, &old, &binding, &ticket, &started, &project
        ));
    });
    let changes = dom.render_immediate_to_vec();
    assert!(!changes.edits.iter().any(|edit| matches!(edit,
        dioxus::core::Mutation::NewEventListener { name, .. } if name == "input")));
    settle(&mut dom);
    let new = Scope::capture(&app.peek()).unwrap();
    let after = app.peek().workspace.get(&new).unwrap().clone();
    assert_eq!(after.id, id);
    assert_eq!(after.tabs, before.tabs);
    assert_eq!(after.active, before.active);
    assert_eq!(after.width, before.width);
    assert_eq!(probe.borrow().editor_mounts.get(), 1);
    assert!(is_open(&app.peek()));
    assert_eq!(app.peek().chat.input, "retained draft");
}

#[test]
fn switching_chat_and_back_keeps_scope_entries_and_excludes_other_principals() {
    let probe = Rc::new(RefCell::new(Probe::default()));
    let mut dom = VirtualDom::new_with_props(fixture, probe.clone());
    dom.rebuild_in_place();
    let mut app = probe.borrow().app.unwrap();
    let first = Scope::capture(&app.peek()).unwrap();
    app.write().workspace.toggle(first.clone());
    settle(&mut dom);
    app.with_mut(|state| {
        crate::features::chat_sessions::state::activate(state, 7).unwrap();
    });
    let second = Scope::capture(&app.peek()).unwrap();
    assert!(!is_open(&app.peek()), "new chat does not auto-open");
    app.write().workspace.toggle(second.clone());
    settle(&mut dom);
    let html = dioxus::ssr::render(&dom);
    assert_eq!(html.matches("aria-label=\"Chat workspace\"").count(), 2);
    app.with_mut(|state| {
        crate::features::chat_sessions::state::activate(state, 0).unwrap();
    });
    settle(&mut dom);
    assert!(is_open(&app.peek()));
    assert_eq!(app.peek().workspace.get(&first).unwrap().id, 0);
    assert_eq!(probe.borrow().editor_mounts.get(), 1);
    app.write().auth.binding.as_mut().unwrap().principal_id = "other".into();
    settle(&mut dom);
    assert!(!is_open(&app.peek()));
    assert_eq!(
        app.peek().workspace.entries.len(),
        2,
        "old inspector ownership was retained, not adopted"
    );
}

#[test]
fn settings_suspends_real_inspection_without_disposing_its_pane() {
    let probe = Rc::new(RefCell::new(Probe::default()));
    let mut dom = VirtualDom::new_with_props(fixture, probe.clone());
    dom.rebuild_in_place();
    let mut app = probe.borrow().app.unwrap();
    let mut active = probe.borrow().active.unwrap();
    let scope = Scope::capture(&app.peek()).unwrap();
    app.write().workspace.toggle(scope.clone());
    app.write().workspace.add(&scope, Tool::Subagents);
    settle(&mut dom);
    for shown in [false, true, false, true] {
        active.set(shown);
        let edits = dom.render_immediate_to_vec();
        settle(&mut dom);
        let html = dioxus::ssr::render(&dom);
        let id = html.find(&format!("id=\"{}\"", pane_id(0))).unwrap();
        let start = html[..id].rfind('<').unwrap();
        let end = id + html[id..].find('>').unwrap();
        let panel = &html[start..end];
        assert!(
            panel.contains(&format!("data-reader-active=\"{shown}\"")),
            "{panel}"
        );
        assert!(html.contains("aria-label=\"Subagent activity\""));
        assert!(!edits.edits.iter().any(|e| matches!(e, dioxus::core::Mutation::NewEventListener { name, .. } if name == "input")));
    }
}

#[test]
fn selected_chat_integer_without_session_materialization_is_not_workspace_admission() {
    let probe = Rc::new(RefCell::new(Probe::default()));
    let mut dom = VirtualDom::new_with_props(fixture, probe.clone());
    dom.rebuild_in_place();
    let mut app = probe.borrow().app.unwrap();
    let old = Scope::capture(&app.peek()).unwrap();
    app.write().workspace.toggle(old.clone());
    app.with_mut(|state| {
        state.chat.selected_chat = 19;
        let binding = state.auth.owner_identity().unwrap();
        assert!(!accepted_origin(
            state,
            &old,
            &binding,
            &crate::features::draft::Edit::default(),
            &kanto_contracts::runs::StartedAgentRun {
                run_id: "backend-run".into(),
                chat_id: 19,
                title: "Not materialized".into()
            },
            &kanto_contracts::projects::ProjectSelection {
                record: None,
                directory: None
            }
        ));
    });
    assert!(app.peek().workspace.get(&old).unwrap().open);
}

fn integrated_fixture(probe: Rc<RefCell<Probe>>) -> Element {
    crate::primitives::focus::provide();
    let app = use_signal(|| {
        let mut state = AppState::default();
        state.auth.binding = Some(kanto_contracts::identity::SessionBinding {
            runtime_id: "a".repeat(32),
            principal_id: "owner".into(),
            session_id: "b".repeat(64),
        });
        state.chat.selected_chat = 7;
        state.chat.input = "native composer draft".into();
        state.projects.selected_id = Some("registered-project".into());
        state
            .projects
            .registered
            .push(kanto_contracts::projects::ProjectDirectory {
                id: "registered-project".into(),
                label: "Project".into(),
                path: "/fixture/not-opened".into(),
                record_id: Some(1),
            });
        crate::features::chat_sessions::state::synchronize(&mut state);
        let scope = Scope::capture(&state).unwrap();
        state.workspace.toggle(scope.clone());
        state.workspace.add(&scope, Tool::Subagents);
        state.workspace.add(&scope, Tool::Terminal);
        state
    });
    use_context_provider(|| app);
    use_context_provider(|| crate::features::session::Connection {
        endpoint: Err(kanto_client::connection::ClientError::Unauthorized),
        owner: dioxus::core::current_scope_id(),
        run_observer: Default::default(),
    });
    // Custody is established BEFORE appearance/private draft/workspace IO.
    // SAME root/access/workspace/device/notification owners, no second store.
    crate::features::authority_retirement::fixtures::provide(app);
    crate::features::goal::provide(
        Err(kanto_client::connection::ClientError::Unauthorized),
        String::new(),
    );
    crate::features::conversations::transcript::provide(app);
    crate::platform::clipboard::provide();
    crate::features::chat_sessions::provide(app);
    let phone = use_signal(|| false);
    let active = use_signal(|| true);
    let viewport = use_memo(move || (if phone() { 390.0 } else { 1200.0 }, 844.0));
    use_context_provider(|| crate::Viewport(viewport.into()));
    let stores = use_context::<Stores>();
    use_hook(|| {
        let mut probe = probe.borrow_mut();
        probe.app = Some(app);
        probe.phone = Some(phone);
        probe.active = Some(active);
        probe.stores = Some(stores);
    });
    let sends = probe.borrow().sends.clone();
    rsx! {
        Div { class: "application-chat-surface", inert: (!active()).then_some(""),
            crate::routes::RetainedShell { app, active: active(), compact: phone(), has_messages: !app.read().chat.messages.is_empty(),
                on_send: move |_| sends.set(sends.get() + 1), on_new_chat: |_| false, on_load_chat: |_| false, on_open_modal: |_| {},
                on_close_sidebar: |_| {}, on_toggle_sidebar: |_| {} }
        }
        OperationHost { app, suspended: !active(), phone: phone() }
    }
}

#[test]
fn compact_empty_chat_greeting_has_no_provider_or_model_instructions() {
    use crate::features::provider_catalog::state::{ProviderAccount, ProviderAccountStatus};
    use kanto_contracts::providers::{
        catalog::{CatalogModelView, ModelProtocol},
        operations::ProviderOperation,
    };
    let probe = Rc::new(RefCell::new(Probe::default()));
    let mut dom = VirtualDom::new_with_props(integrated_fixture, probe.clone());
    dom.rebuild_in_place();
    let mut app = probe.borrow().app.unwrap();
    probe.borrow().phone.unwrap().set(true);
    for connected in [false, true] {
        if connected {
            app.with_mut(|s| {
                s.runtime.provider = "custom".into();
                s.runtime.model_override = Some("missing-model".into());
                s.auth.active_account_id = Some("account".into());
                s.auth.accounts.push(ProviderAccount {
                    id: "account".into(),
                    provider_id: "custom".into(),
                    label: "Custom".into(),
                    credential_present: true,
                    status: ProviderAccountStatus::Ready,
                    detail: None,
                    method: String::new(),
                    region: String::new(),
                });
                s.account_catalogs.insert(
                    ("custom".into(), "account".into()),
                    kanto_contracts::providers::catalog::AccountCatalog {
                        provider_id: "custom".into(),
                        account_id: "account".into(),
                        revision: 1,
                        models: vec![CatalogModelView {
                            family: None,
                            id: "available-model".into(),
                            label: "Available model".into(),
                            protocol: ModelProtocol::OpenAiCompatible,
                            speed_variants: vec![],
                            supports_forced_tool_choice: false,
                            operations: vec![ProviderOperation::Conversation],
                            capabilities: Default::default(),
                            selection_notice: None,
                            cached_at: 1,
                        }],
                        usage: None,
                    },
                );
            });
            assert!(!app
                .peek()
                .catalog_for("custom")
                .unwrap()
                .iter()
                .any(|m| m.id == app.peek().effective_model()));
        }
        settle(&mut dom);
        let html = dioxus::ssr::render(&dom);
        let greeting = html
            .split("<section")
            .find(|s| s.starts_with(" class=\"mobile-greeting "))
            .unwrap()
            .split("</section>")
            .next()
            .unwrap();
        let text: String = greeting
            .split('<')
            .filter_map(|s| s.split_once('>').map(|(_, text)| text))
            .collect();
        assert_eq!(text, "What’s on your mind?");
    }
}

#[test]
fn real_platform_shell_retains_composer_editor_terminal_and_one_operation_host() {
    let probe = Rc::new(RefCell::new(Probe::default()));
    let mut dom = VirtualDom::new_with_props(integrated_fixture, probe.clone());
    dom.rebuild_in_place();
    settle(&mut dom);
    let mut app = probe.borrow().app.unwrap();
    let mut compact = probe.borrow().phone.unwrap();
    let mut active = probe.borrow().active.unwrap();
    let scope = Scope::capture(&app.peek()).unwrap();
    let original = probe.borrow().stores.clone().unwrap();
    let html = dioxus::ssr::render(&dom);
    assert_eq!(html.matches("aria-label=\"Chat tabs\"").count(), 1);
    assert_eq!(html.matches("aria-label=\"New chat tab\"").count(), 1);
    let original_draft_owner = crate::features::chat_sessions::active_owner(&app.peek()).unwrap();
    let original_draft_bank = app
        .peek()
        .chat_sessions
        .entries
        .iter()
        .map(|e| e.owner)
        .collect::<Vec<_>>();
    assert_eq!(
        html.matches("data-workspace-operation-host=\"true\"")
            .count(),
        1
    );
    assert_eq!(html.matches("class=\"kanto-terminal\"").count(), 1);
    // The shown terminal starts by itself: no Start button and no full-access dialog.
    assert!(!html.contains("Start</button>"), "{html}");
    assert!(!html.contains("Start again"), "{html}");
    assert!(!html.contains("class=\"kanto-terminal-confirm\""));
    assert!(
        !html.contains("Terminals are not available") && !html.contains("Task acceptance criteria")
    );
    assert!(html.find("Chat tabs").unwrap() < html.find("kanto-chat-workbench\"").unwrap());
    for loading in [true, false] {
        app.write().chat.loading_chat = loading;
        let edits = dom.render_immediate_to_vec();
        settle(&mut dom);
        assert!(!edits.edits.iter().any(|e| matches!(e, dioxus::core::Mutation::NewEventListener { name, .. } if name == "input")), "reload replaced a retained input");
        assert!(dioxus::ssr::render(&dom).contains("<textarea"));
    }
    let tabs = scope.clone();
    let tab = move |tool| {
        let snapshot = app.peek();
        let entry = snapshot.workspace.get(&tabs).unwrap();
        entry.tabs.iter().find(|tab| tab.tool == tool).unwrap().id
    };
    for (narrow, shown, tool) in [
        (true, false, Tool::Subagents),
        (true, true, Tool::Terminal),
        (false, true, Tool::Subagents),
        (false, false, Tool::Terminal),
        (false, true, Tool::Terminal),
    ] {
        compact.set(narrow);
        active.set(shown);
        let id = tab(tool);
        app.write().workspace.select(&scope, id);
        let edits = dom.render_immediate_to_vec();
        settle(&mut dom);
        assert!(!edits.edits.iter().any(|e| matches!(e, dioxus::core::Mutation::NewEventListener { name, .. } if name == "input")), "breakpoint/Settings/tab switch replaced a native input");
        let html = dioxus::ssr::render(&dom);
        let desktop_tabs = !narrow;
        // Chat tabs are desktop only; the phone shows the chat's title instead.
        assert_eq!(
            html.matches("aria-label=\"Chat tabs\"").count(),
            usize::from(desktop_tabs)
        );
        assert_eq!(
            html.matches("aria-label=\"New chat tab\"").count(),
            usize::from(desktop_tabs)
        );
        if !desktop_tabs {
            assert!(!html.contains("class=\"chat-app-tabs\""));
        }
        let phone_family = narrow;
        if phone_family {
            assert!(html.contains("class=\"mobile-composer-wrap"));
            assert!(!html.contains("class=\"composer-stage"));
            assert!(html.contains("mobile-top-bar"));
            let title = html.find("id=\"chat-heading\"").unwrap();
            let workspace = html.find("class=\"kanto-workspace-toggle\"").unwrap();
            assert!(
                title < workspace,
                "approved far-right workspace toggle order"
            );
        } else {
            assert!(html.contains("class=\"composer-stage"));
            assert!(
                !html.contains("class=\"mobile-composer-wrap"),
                "inspect actual phone chrome, not its stylesheet selector"
            );
        }
        assert_eq!(
            crate::features::chat_sessions::active_owner(&app.peek()),
            Some(original_draft_owner)
        );
        assert_eq!(
            app.peek()
                .chat_sessions
                .entries
                .iter()
                .map(|e| e.owner)
                .collect::<Vec<_>>(),
            original_draft_bank
        );
        assert_eq!(
            html.matches("data-workspace-operation-host=\"true\"")
                .count(),
            1
        );
        assert_eq!(html.matches("class=\"kanto-terminal\"").count(), 1);
        let terminal = html
            .split("class=\"kanto-workspace-terminal-slot\"")
            .nth(1)
            .unwrap()
            .split('>')
            .next()
            .unwrap();
        assert!(terminal.contains(&format!(
            "data-reader-active=\"{}\"",
            shown && tool == Tool::Terminal
        )));
        assert_eq!(app.peek().chat.input, "native composer draft");
        let retained = probe.borrow().stores.clone().unwrap();
        assert!(original.editor == retained.editor);
        assert!(original.terminal == retained.terminal);
    }
}

/// The opening tag around the first match of `needle`.
fn tag<'a>(html: &'a str, needle: &str) -> &'a str {
    let at = html
        .find(needle)
        .unwrap_or_else(|| panic!("{needle} was not rendered"));
    let start = html[..at].rfind('<').unwrap();
    &html[start..at + html[at..].find('>').unwrap()]
}

#[test]
fn every_terminal_tab_has_its_own_shell_and_a_running_one_keeps_its_tab() {
    let probe = Rc::new(RefCell::new(Probe::default()));
    let mut dom = VirtualDom::new_with_props(integrated_fixture, probe.clone());
    dom.rebuild_in_place();
    settle(&mut dom);
    let mut app = probe.borrow().app.unwrap();
    let scope = Scope::capture(&app.peek()).unwrap();
    let second = app.write().workspace.add(&scope, Tool::Terminal).unwrap();
    settle(&mut dom);
    let html = dioxus::ssr::render(&dom);
    assert_eq!(html.matches("class=\"kanto-terminal\"").count(), 2);
    assert!(html.contains(">Terminal 2<"));
    assert!(
        tag(&html, "aria-label=\"Close Terminal 2 tab\"").contains("title=\"Close Terminal 2\"")
    );
    // Each Terminal tab starts its own backend session.
    let stores = probe.borrow().stores.clone().unwrap();
    let mut terminal = stores.terminal;
    let context = Contexts::capture(&app.peek(), 0);
    let first = {
        let snapshot = app.peek();
        let entry = snapshot.workspace.get(&scope).unwrap();
        let first = entry.tabs.iter().find(|tab| tab.tool == Tool::Terminal);
        first.unwrap().id
    };
    let (first_shell, shell) = (
        context.terminal(first).unwrap(),
        context.terminal(second).unwrap(),
    );
    let owner = Rc::new(());
    let mut start = |shell: &TerminalScope| {
        let mut store = terminal.write();
        store.activate(shell, owner.clone());
        store.start(shell);
        match store.model(shell).unwrap().session.pending() {
            Some(kanto_frontend_shared::terminal::Call::Start(start)) => start.operation_id.clone(),
            _ => panic!("the shell did not ask to start"),
        }
    };
    assert_ne!(start(&first_shell), start(&shell));
    // A running shell keeps its tab: closing it would leave nothing to stop it.
    terminal.write().activate(&shell, owner.clone());
    let running = kanto_contracts::projects::terminal::TerminalSnapshot {
        scope: shell.target.clone(),
        session_id: "fixture-terminal".into(),
        revision: 1,
        next_sequence: 1,
        screen: None,
        status: kanto_contracts::projects::terminal::TerminalStatus {
            phase: kanto_contracts::projects::terminal::TerminalPhase::Running,
            exit_code: None,
            signal: None,
            cleanup_confirmed: false,
            output_bytes: 0,
            detail: None,
        },
    };
    let start_request = terminal.write().model_mut(&shell).outgoing.take().unwrap();
    terminal
        .write()
        .model_mut(&shell)
        .finish(kanto_frontend_shared::terminal::TerminalReply {
            request: start_request,
            result: Ok(running),
        });
    assert!(terminal.peek().busy(&shell));
    terminal.write().owner = None;
    settle(&mut dom);
    let html = dioxus::ssr::render(&dom);
    let close = tag(&html, "aria-label=\"Close Terminal 2 tab\"");
    assert!(close.contains("Stop the shell to close this tab") && close.contains("disabled"));
    // The real close path refuses it too, and closes a Terminal that never started.
    let third = app.write().workspace.add(&scope, Tool::Terminal).unwrap();
    let third_shell = context.terminal(third).unwrap();
    let mut store = terminal.write();
    store.activate(&third_shell, owner.clone());
    drop(store);
    dom.in_scope(ScopeId::APP, || {
        assert!(!close_visible_tab(app, &scope, &VisibleTab::Tool(second)));
        assert!(close_visible_tab(app, &scope, &VisibleTab::Tool(third)));
    });
    let snapshot = app.peek();
    let entry = snapshot.workspace.get(&scope).unwrap();
    assert!(entry.tab(second).is_some());
    assert!(entry.tab(third).is_none());
    assert!(terminal.peek().model(&third_shell).is_none());
    assert!(terminal.peek().busy(&shell));
}

/// Renderer-facing production mutations, not stand-in or hidden textareas.
/// Physical caret/Undo/IME/scroll acceptance still belongs to the real clients.
mod responsive_retention {
    use super::*;
    use dioxus::core::{AttributeValue, ElementId, Mutation, Mutations};
    use std::collections::{BTreeMap, BTreeSet};

    const EXACT: &str = "先頭 e\u{301} 👩🏽‍💻\r\nsecond\rlast\n";

    #[derive(Default)]
    struct Receivers {
        nodes: BTreeMap<String, ElementId>,
        protected: BTreeSet<ElementId>,
        frozen: bool,
    }
    impl Receivers {
        fn observe(&mut self, changes: Mutations) {
            for edit in changes.edits {
                match edit {
                    Mutation::SetAttribute {
                        name,
                        value: AttributeValue::Text(value),
                        id,
                        ..
                    } => {
                        let label = match name {
                            "data-message-editor-owner" => Some(format!("editor:{value}")),
                            "id" if value == "chat-scroll-7" => Some("scroll".into()),
                            "class" if value == "kanto-chat-workbench" => Some("frame".into()),
                            _ => None,
                        };
                        if let Some(label) = label {
                            if let Some(old) = self.nodes.insert(label, id) {
                                assert_eq!(old, id, "retained receiver changed");
                            }
                        }
                        if self.frozen && self.protected.contains(&id) {
                            assert!(
                                !matches!(
                                    name,
                                    "value"
                                        | "selectionStart"
                                        | "selectionEnd"
                                        | "selectionDirection"
                                ),
                                "layout must not write text/caret/selection into the native owner"
                            );
                        }
                    }
                    Mutation::Remove { id }
                    | Mutation::ReplaceWith { id, .. }
                    | Mutation::PushRoot { id }
                        if self.frozen =>
                    {
                        assert!(
                            !self.protected.contains(&id),
                            "retained content was removed/replaced/reparented"
                        );
                    }
                    Mutation::AssignId { id, .. } | Mutation::LoadTemplate { id, .. }
                        if self.frozen =>
                    {
                        assert!(
                            !self.protected.contains(&id),
                            "a retained ID was reassigned to a new DOM node"
                        );
                    }
                    Mutation::NewEventListener { id, name }
                    | Mutation::RemoveEventListener { id, name }
                        if self.frozen =>
                    {
                        assert!(
                            !self.protected.contains(&id),
                            "retained {name} listener was recreated/removed"
                        );
                    }
                    _ => {}
                }
            }
        }
        fn freeze(&mut self, owner: crate::features::chat_sessions::EditorOwner) -> ElementId {
            let editor = self.nodes[&format!("editor:{owner}")];
            self.protected
                .extend([editor, self.nodes["scroll"], self.nodes["frame"]]);
            self.frozen = true;
            editor
        }
    }
    fn drain(dom: &mut VirtualDom, receivers: &mut Receivers) {
        for _ in 0..16 {
            receivers.observe(dom.render_immediate_to_vec());
        }
        crate::features::authority_retirement::fixtures::settle_with(dom, |changes| {
            receivers.observe(changes)
        });
    }
    fn mount() -> (VirtualDom, Rc<RefCell<Probe>>, Receivers) {
        let probe = Rc::new(RefCell::new(Probe::default()));
        let mut dom = VirtualDom::new_with_props(integrated_fixture, probe.clone());
        let mut receivers = Receivers::default();
        receivers.observe(dom.rebuild_to_vec());
        let mut app = probe.borrow().app.unwrap();
        app.with_mut(|s| {
            s.chat.input = EXACT.into();
            s.chat.draft_activity.edited();
            s.chat
                .messages
                .push(crate::features::conversations::state::ChatMessage {
                    plan_request: false,
                    id: 41,
                    role: crate::features::conversations::state::MessageRole::Assistant,
                    content: "A retained transcript 雪\r\nwith exact received text.".into(),
                    attachments: vec![],
                    tool: None,
                    persisted: true,
                    reminder_names: Vec::new(),
                });
        });
        drain(&mut dom, &mut receivers);
        (dom, probe, receivers)
    }

    #[test]
    fn wide_phone_wide_settings_and_workspace_keep_one_original_editor_reader_and_frame() {
        let (mut dom, probe, mut receivers) = mount();
        let mut app = probe.borrow().app.unwrap();
        let mut phone = probe.borrow().phone.unwrap();
        let mut active = probe.borrow().active.unwrap();
        let owner = crate::features::chat_sessions::active_owner(&app.peek()).unwrap();
        let editor = receivers.freeze(owner);
        let scope = Scope::capture(&app.peek()).unwrap();
        let source = dom.in_scope(ScopeId::APP, || crate::features::run_view::capture(app));
        assert!(
            source.current(),
            "fixture must have the genuine current mounted root"
        );
        let before = app.peek().clone();
        let stores = probe.borrow().stores.clone().unwrap();
        let row_renders = crate::features::conversations::transcript::message_renders();
        for (narrow, shown, open) in [
            (true, true, false),
            (true, false, false),
            (true, true, true),
            (false, true, true),
            (false, false, true),
            (false, true, false),
            (true, true, false),
            (false, true, false),
        ] {
            phone.set(narrow);
            active.set(shown);
            app.with_mut(|s| s.workspace.get_mut(&scope).unwrap().open = open);
            drain(&mut dom, &mut receivers);
            let html = dioxus::ssr::render(&dom);
            assert_eq!(html.matches("data-message-editor-owner=").count(), 1);
            assert_eq!(
                html.split("class=\"")
                    .skip(1)
                    .filter(|attr| {
                        attr.split('"')
                            .next()
                            .unwrap()
                            .split_whitespace()
                            .any(|class| class == "chat-message-editor-bank")
                    })
                    .count(),
                1
            );
            assert_eq!(html.matches("aria-label=\"Conversation\"").count(), 1);
            assert_eq!(html.matches("class=\"kanto-chat-workbench\"").count(), 1);
            assert_eq!(
                html.matches("aria-label=\"Chat tabs\"").count(),
                usize::from(!narrow)
            );
            assert_eq!(
                html.matches("mobile-top-bar relative").count(),
                usize::from(narrow)
            );
            assert_eq!(
                html.matches("mobile-composer-wrap relative").count(),
                usize::from(narrow)
            );
            assert_eq!(
                html.matches("class=\"composer-stage").count(),
                usize::from(!narrow)
            );
            assert!(!html.contains("kanto-mobile-session-tabs"));
            assert_eq!(receivers.nodes[&format!("editor:{owner}")], editor);
            assert_eq!(app.peek().chat.input.as_bytes(), EXACT.as_bytes());
            assert_eq!(app.peek().chat.draft_activity, before.chat.draft_activity);
            assert_eq!(
                app.peek().chat.attachment_epoch,
                before.chat.attachment_epoch
            );
            assert_eq!(app.peek().auth.binding, before.auth.binding);
            assert_eq!(app.peek().auth.selection_epoch, before.auth.selection_epoch);
            assert_eq!(
                app.peek().chat_sessions.authority,
                before.chat_sessions.authority
            );
            assert_eq!(app.peek().preferences, before.preferences);
            assert!(
                source.current(),
                "presentation cannot retire or recapture operational authority"
            );
            let retained = probe.borrow().stores.clone().unwrap();
            assert!(retained.editor == stores.editor);
            assert!(retained.terminal == stores.terminal);
        }
        assert_eq!(
            crate::features::conversations::transcript::message_renders(),
            row_renders,
            "width/chrome changes must not replace or rebuild settled message rows"
        );
    }

    #[test]
    fn empty_web_landing_is_wide_only() {
        let probe = Rc::new(RefCell::new(Probe::default()));
        let mut dom = VirtualDom::new_with_props(integrated_fixture, probe.clone());
        let mut receivers = Receivers::default();
        receivers.observe(dom.rebuild_to_vec());
        let mut app = probe.borrow().app.unwrap();
        let mut phone = probe.borrow().phone.unwrap();
        app.with_mut(|s| {
            s.chat.composer_stick_to_bottom = false;
        });
        drain(&mut dom, &mut receivers);
        let owner = crate::features::chat_sessions::active_owner(&app.peek()).unwrap();
        let editor = receivers.nodes[&format!("editor:{owner}")];
        receivers
            .protected
            .extend([editor, receivers.nodes["frame"]]);
        receivers.frozen = true;
        for narrow in [false, true, false, true] {
            phone.set(narrow);
            drain(&mut dom, &mut receivers);
            let html = dioxus::ssr::render(&dom);
            let phone_family = narrow;
            // Wide setup lives in the runtime slot: above the composer sits only
            // the greeting, and never on a phone.
            if let Some(greeting) = html.split("class=\"composer-greeting").nth(1) {
                assert!(!phone_family);
                let greeting = greeting.split("</div>").next().unwrap();
                assert!(!greeting.contains("<select") && !greeting.contains("runtime-"));
            }
            assert_eq!(
                html.matches("aria-label=\"Chat tabs\"").count(),
                usize::from(!phone_family)
            );
            assert_eq!(html.matches("data-message-editor-owner=").count(), 1);
            assert_eq!(receivers.nodes[&format!("editor:{owner}")], editor);
            if phone_family {
                assert!(html.contains("mobile-composer-wrap relative shrink-0"));
                assert!(!html.contains("class=\"composer-stage"));
                let header = html
                    .split("<header")
                    .skip(1)
                    .find(|h| {
                        h.split('>')
                            .next()
                            .unwrap()
                            .contains("class=\"mobile-top-bar")
                    })
                    .unwrap()
                    .split("</header>")
                    .next()
                    .unwrap();
                assert!(header.contains("mobile-top-bar relative z-50 flex"));
                // The mock's phone header: menu, the chat's title, the tools toggle.
                assert!(header.contains("class=\"mobile-top-center\""), "{header}");
                assert!(!header.contains("aria-label=\"New chat\""), "{header}");
                assert!(
                    header.find("aria-label=\"Open navigation\"").unwrap()
                        < header.find("id=\"chat-heading\"").unwrap()
                );
                assert!(
                    header.find("id=\"chat-heading\"").unwrap()
                        < header.find("class=\"kanto-workspace-toggle\"").unwrap()
                );
            } else {
                assert!(html.contains("desktop-sidebar-motion"));
                assert!(html.contains("Connect a provider"));
                assert!(html.contains("class=\"composer-checkout\""));
            }
        }
    }

    #[derive(Clone)]
    struct NativeText(String);
    impl dioxus::html::HasFileData for NativeText {
        fn files(&self) -> Vec<dioxus::html::FileData> {
            vec![]
        }
    }
    impl dioxus::html::HasFormData for NativeText {
        fn value(&self) -> String {
            self.0.clone()
        }
        fn valid(&self) -> bool {
            true
        }
        fn values(&self) -> Vec<(String, dioxus::html::FormValue)> {
            vec![]
        }
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
    }
    impl dioxus::html::HasCompositionData for NativeText {
        fn data(&self) -> String {
            self.0.clone()
        }
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
    }
    #[derive(Clone, Copy)]
    struct Enter;
    impl ModifiersInteraction for Enter {
        fn modifiers(&self) -> Modifiers {
            Modifiers::empty()
        }
    }
    impl dioxus::html::HasKeyboardData for Enter {
        fn key(&self) -> Key {
            Key::Enter
        }
        fn code(&self) -> Code {
            Code::Enter
        }
        fn location(&self) -> Location {
            Location::Standard
        }
        fn is_auto_repeating(&self) -> bool {
            false
        }
        fn is_composing(&self) -> bool {
            false
        }
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
    }
    struct NativeEvents;
    macro_rules! converter {
        (enum Event { $(
            #[convert = $convert:ident] #[events = [$($events:tt)*]]
            $(#[raw = [$($raw:tt)*]])? $group:ident($data:ident),
        )* }) => { impl dioxus::html::HtmlEventConverter for NativeEvents {
            $(fn $convert(&self, event: &dioxus::html::PlatformEventData) -> dioxus::html::$data { converter!(@data $convert, event) })*
        } };
        (@data convert_form_data, $event:ident) => { dioxus::html::FormData::new($event.downcast::<NativeText>().unwrap().clone()) };
        (@data convert_composition_data, $event:ident) => { dioxus::html::CompositionData::new($event.downcast::<NativeText>().unwrap().clone()) };
        (@data convert_keyboard_data, $event:ident) => { dioxus::html::KeyboardData::new(*$event.downcast::<Enter>().unwrap()) };
        (@data $other:ident, $event:ident) => {{ let _ = $event; panic!("unexpected fixture event: {}", stringify!($other)) }};
    }
    dioxus::html::with_html_event_groups!(converter);
    fn event(dom: &VirtualDom, id: ElementId, name: &str, data: impl std::any::Any) {
        let _converter = crate::install_test_event_converter(NativeEvents);
        let event = Event::new(
            Rc::new(dioxus::html::PlatformEventData::new(Box::new(data))),
            true,
        )
        .into_any();
        dom.runtime().handle_event(name, event, id);
    }

    #[test]
    fn original_ime_settlement_and_aba_source_guards_survive_responsive_presentation() {
        if !super::isolated_event_test(
            "original_ime_settlement_and_aba_source_guards_survive_responsive_presentation",
        ) {
            return;
        }
        let (mut dom, probe, mut receivers) = mount();
        let mut app = probe.borrow().app.unwrap();
        let mut phone = probe.borrow().phone.unwrap();
        let mut active = probe.borrow().active.unwrap();
        let owner = crate::features::chat_sessions::active_owner(&app.peek()).unwrap();
        let editor = receivers.nodes[&format!("editor:{owner}")];
        event(&dom, editor, "compositionstart", NativeText("雪".into()));
        event(&dom, editor, "input", NativeText(EXACT.into()));
        drain(&mut dom, &mut receivers);
        assert!(
            app.peek().chat.draft_activity.composing,
            "exercise the actual receiver, not a flag-only fixture"
        );
        let activity = app.peek().chat.draft_activity.clone();
        receivers.freeze(owner);
        for narrow in [true, false, true] {
            phone.set(narrow);
            drain(&mut dom, &mut receivers);
            assert_eq!(app.peek().chat.draft_activity, activity);
            assert_eq!(app.peek().chat.input.as_bytes(), EXACT.as_bytes());
        }
        active.set(false);
        drain(&mut dom, &mut receivers);
        event(&dom, editor, "keydown", Enter);
        event(&dom, editor, "compositionend", NativeText("雪".into()));
        // Exactly the original receiver's final echo may settle while inactive.
        // Ordinary inactive edits must not acquire fresh authority.
        let committed = format!("{EXACT}確定\r\n");
        event(&dom, editor, "input", NativeText(committed.clone()));
        event(
            &dom,
            editor,
            "input",
            NativeText("inactive edit must not replace selection/text".into()),
        );
        assert_eq!(app.peek().chat.input, committed);
        assert!(!app.peek().chat.draft_activity.composing);
        assert_eq!(probe.borrow().sends.get(), 0);
        // End the no-layout-writes interval: settlement is a genuine local edit.
        receivers.frozen = false;
        active.set(true);
        drain(&mut dom, &mut receivers);
        // Phone workspace correctly covers/inerts the conversation. Explicitly
        // close it through its existing action before exercising active input;
        // presentation must not bypass the retained foreground/focus owner.
        assert!(crate::features::workspace::is_open(&app.peek()));
        dom.in_scope(ScopeId::APP, || crate::features::workspace::toggle(app));
        drain(&mut dom, &mut receivers);
        assert!(!crate::features::workspace::is_open(&app.peek()));
        app.with_mut(|s| {
            crate::features::chat_sessions::state::activate(s, 8).unwrap();
            crate::features::chat_sessions::state::activate(s, 7).unwrap();
        });
        let edit = app.peek().chat.draft_activity.edit.clone();
        event(
            &dom,
            editor,
            "input",
            NativeText("stale A-B-A input".into()),
        );
        event(&dom, editor, "keydown", Enter);
        assert_eq!(app.peek().chat.input, committed);
        assert_eq!(app.peek().chat.draft_activity.edit, edit);
        assert_eq!(probe.borrow().sends.get(), 0);
        drain(&mut dom, &mut receivers);
        assert!(
            dom.in_scope(ScopeId::APP, || crate::features::run_view::capture(app))
                .current(),
            "fresh capture must still observe the actual SAME current root after ABA"
        );
        event(
            &dom,
            editor,
            "input",
            NativeText("/goal retained local dispatch".into()),
        );
        assert_eq!(
            app.peek().chat.input,
            "/goal retained local dispatch",
            "fresh same-owner input must work"
        );
        drain(&mut dom, &mut receivers);
        // The fixture deliberately has no confirmed device send preference or
        // runtime access response. Do not forge either to force a send pass.
        event(&dom, editor, "keydown", Enter);
        assert_eq!(probe.borrow().sends.get(), 0);
        assert!(dom
            .in_scope(ScopeId::APP, || crate::features::run_view::capture(app))
            .current());
        assert_eq!(app.peek().chat.input, "/goal retained local dispatch");
        assert_eq!(receivers.nodes[&format!("editor:{owner}")], editor);
    }
}
