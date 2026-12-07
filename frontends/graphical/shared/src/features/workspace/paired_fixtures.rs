//! Typed disposable mounted-root support; never OS/workspace/provider effects.
use super::*;
use crate::features::{
    authority_retirement::{self, Registration, Relay},
    run_view::{self, Source},
    session::{self, VerifiedPairedOwner},
};

#[derive(Default)]
pub(crate) struct Probe {
    pub app: Option<Signal<AppState>>,
    pub source: Option<Source>,
    pub relay: Option<Relay>,
    pub registration: Option<Registration>,
    pub editor: Option<Signal<EditorStore>>,
    pub terminal: Option<Signal<TerminalStore>>,
    pub scope: Option<EditorScope>,
    pub active: Option<Signal<bool>>,
    pub terminal_view: bool,
    pub device: Option<crate::features::device_preferences::DeviceExperience>,
}
impl PartialEq for Probe {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}

pub(crate) fn root((owner, probe): (VerifiedPairedOwner, Rc<RefCell<Probe>>)) -> Element {
    let relay = authority_retirement::provide();
    let epoch = relay.capture();
    authority_retirement::provide_root_authority(&epoch);
    use_context_provider(|| owner.clone());
    use_context_provider(|| session::Connection {
        endpoint: Ok(owner.endpoint()),
        owner: dioxus::core::current_scope_id(),
        run_observer: Default::default(),
    });
    let app = use_signal(|| {
        let mut state = AppState::default();
        state.auth.set_paired_owner(owner);
        state.chat.selected_chat = 7;
        state.projects.selected_id = Some("project".into());
        state
            .projects
            .registered
            .push(kanto_contracts::projects::ProjectDirectory {
                id: "project".into(),
                label: "Project".into(),
                path: "/fixture/not-opened".into(),
                record_id: None,
            });
        crate::features::chat_sessions::state::synchronize(&mut state);
        state
    });
    use_context_provider(|| app);
    crate::features::conversations::composer::access::provide();
    provide(app);
    let device = crate::features::device_preferences::provide(app);
    let notifications = crate::features::notifications::retained_state_for_test();
    let registration = authority_retirement::register(&epoch, app, notifications, device).unwrap();
    let stores = use_context::<Stores>();
    let active = use_signal(|| true);
    let terminal_view = probe.borrow().terminal_view;
    use_hook(|| {
        *probe.borrow_mut() = Probe {
            app: Some(app),
            source: Some(run_view::capture(app)),
            relay: Some(relay),
            registration: Some(registration),
            editor: Some(stores.editor),
            terminal: Some(stores.terminal),
            scope: EditorScope::capture(&app.peek()),
            active: Some(active),
            terminal_view,
            device: Some(device),
        };
    });
    let scope = EditorScope::capture(&app.read());
    let terminal_scope = Contexts::capture(&app.read(), (stores.epoch)()).terminal;
    rsx! {
        crate::features::projects::editor::EditorPane { app, scope, store: stores.editor, active: active() }
        if terminal_view { if let Some(scope) = terminal_scope { crate::features::terminal::TerminalPane { app, scope, store: stores.terminal, active: active() } } }
    }
}

pub(crate) async fn settle(dom: &mut VirtualDom) {
    for _ in 0..16 {
        dom.render_immediate_to_vec();
        let _ =
            tokio::time::timeout(std::time::Duration::from_millis(5), dom.wait_for_work()).await;
    }
}
