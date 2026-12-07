//! Root-layer chat actions; opening a menu never selects or mutates a chat.
use crate::components::desktop::sidebar::icons::Icon;
use crate::{
    features::{
        chat_sessions::state::chat_deletion_blocker, conversations::state::SidebarChat,
        draft::Edit, run_view,
    },
    models::AppState,
    primitives::controls::{Button, Div, Input},
};
use dioxus::prelude::*;
use kanto_client::{connection::ClientError, conversations::ConversationConnection};
use kanto_contracts::conversations::{
    edit::{ChatAction, ChatEdit},
    transcript::TranscriptRequest,
};
use std::rc::Rc;
mod placement;

pub(crate) enum Anchor {
    Point(f64, f64),
    Row(Rc<MountedData>),
}

#[derive(Clone, Copy, PartialEq)]
enum Step {
    Options,
    Rename,
    Delete,
    /// The projects a chat can move to.
    Move,
}
#[derive(Clone, Copy, Default)]
struct Inspection {
    attempt: Option<u64>,
    reading: bool,
    last_message: Option<i64>,
}
impl Inspection {
    fn begin(&mut self, update: u64) -> bool {
        if self.reading || self.last_message.is_some() || self.attempt == Some(update) {
            return false;
        }
        self.attempt = Some(update);
        self.reading = true;
        true
    }

    fn finish(&mut self, result: Result<i64, ClientError>) {
        self.reading = false;
        self.last_message = result.ok();
    }
}
#[derive(Clone)]
struct Editor {
    chat: SidebarChat,
    source: run_view::Source,
    ticket: Edit,
    step: Step,
    name: String,
    composing: bool,
    held: bool,
    busy: bool,
    anchor: Option<(f64, f64)>,
    anchor_ready: bool,
    inspection: Inspection,
    /// A bot row's menu (Edit, Delete) in place of a chat's: the bot's id.
    bot: Option<String>,
}
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Menu {
    app: Signal<AppState>,
    editor: Signal<Option<Editor>>,
    inspection_updates: Signal<u64>,
    terminals: Option<Signal<crate::features::terminal::TerminalStore>>,
    /// The bot whose Delete waits for its confirmation: id and name.
    deleting_bot: Signal<Option<(String, String)>>,
}
pub(crate) fn provide(app: Signal<AppState>) {
    use_context_provider(|| Menu {
        app,
        editor: Signal::new(None),
        inspection_updates: Signal::new(0),
        terminals: crate::features::workspace::capture_terminals(),
        deleting_bot: Signal::new(None),
    });
}
impl Menu {
    fn deletion_blocker(&self, id: usize) -> Option<&'static str> {
        let state = self.app.peek();
        if let Some(reason) = chat_deletion_blocker(&state, id) {
            return Some(reason);
        }
        let Some(owner) = state.auth.owner_identity() else {
            return Some("Sign in before deleting this chat.");
        };
        if state
            .workspace
            .chat_has_page_text(&owner.runtime_id, &owner.principal_id, id as i64)
        {
            return Some("Send or discard this chat's browser text before deleting it.");
        }
        if self.terminals.as_ref().is_none_or(|terminals| {
            terminals.try_peek().map_or(true, |store| {
                store.blocks_chat_deletion(&owner.runtime_id, &owner.principal_id, id as i64)
            })
        }) {
            return Some("Close this chat's terminals before deleting it.");
        }
        None
    }
    pub fn open(self, chat: SidebarChat, held: bool, anchor: Anchor) {
        self.open_for(chat, None, held, anchor);
    }
    /// A bot row's menu: Edit and Delete.
    pub fn open_bot(self, id: String, name: String, held: bool, anchor: Anchor) {
        let chat = SidebarChat {
            id: 0,
            title: name,
            project_id: None,
        };
        self.open_for(chat, Some(id), held, anchor);
    }
    fn open_for(mut self, chat: SidebarChat, bot: Option<String>, held: bool, anchor: Anchor) {
        if self.app.peek().chat.conversation_pending || self.editor.peek().is_some() {
            return;
        }
        let source = run_view::capture(self.app);
        let ticket = Edit::default();
        let point = match &anchor {
            Anchor::Point(x, y) => Some((*x, *y)),
            Anchor::Row(_) => None,
        };
        self.editor.set(Some(Editor {
            name: chat.title.clone(),
            chat,
            source: source.clone(),
            ticket: ticket.clone(),
            step: Step::Options,
            composing: false,
            held,
            busy: false,
            anchor: point,
            anchor_ready: point.is_some(),
            inspection: Inspection::default(),
            bot,
        }));
        if let Anchor::Row(node) = anchor {
            spawn(async move {
                let rect = node.get_client_rect().await;
                if !source.current() {
                    return;
                }
                if let Some(editor) = self.editor.write().as_mut().filter(|e| e.ticket == ticket) {
                    editor.anchor = rect.ok().map(|r| {
                        (
                            r.origin.x + r.size.width / 2.0,
                            r.origin.y + r.size.height / 2.0,
                        )
                    });
                    editor.anchor_ready = true;
                }
            });
        }
    }
    pub fn released(mut self) -> bool {
        if !self.editor.peek().as_ref().is_some_and(|e| e.held) {
            return false;
        }
        if let Some(e) = self.editor.write().as_mut() {
            e.held = false;
        }
        true
    }
    fn close(mut self) {
        if !self.editor.peek().as_ref().is_some_and(|e| e.busy) {
            self.editor.set(None);
        }
    }
    fn step(mut self, step: Step) {
        let Some(current) = self.editor.peek().clone().filter(|e| !e.busy && !e.held) else {
            return;
        };
        if !current.source.current() {
            self.close();
            return;
        }
        if step == Step::Delete {
            if let Some(reason) = self.deletion_blocker(current.chat.id) {
                crate::features::notice::show(self.app, reason);
                return;
            }
        }
        if let Some(e) = self.editor.write().as_mut() {
            e.step = step;
        }
    }

    pub(crate) fn refresh_inspection(mut self) {
        self.inspection_updates += 1;
    }

    fn inspect(mut self, mut current: Editor, update: u64) {
        if !current.inspection.begin(update) {
            return;
        }
        if let Some(e) = self.editor.write().as_mut() {
            e.inspection = current.inspection;
        }
        let confirm = crate::features::settings::general_preferences::confirm_delete();
        spawn(async move {
            let result = async {
                let page = current
                    .source
                    .endpoint()?
                    .transcript_page(TranscriptRequest {
                        chat_id: current.chat.id as i64,
                        before: None,
                        through: i64::MAX,
                        limit: 1,
                    })
                    .await?;
                Ok(page.entries.last().map_or(0, |entry| entry.message.id))
            }
            .await;
            if !current.source.current() {
                return;
            }
            let mut inspected = false;
            if let Ok(mut state) = self.editor.try_write() {
                if let Some(e) = state.as_mut().filter(|e| e.ticket == current.ticket) {
                    e.inspection.finish(result);
                    inspected = e.inspection.last_message.is_some();
                }
            }
            // No write has been tried yet. Skipping confirmation still uses
            // the same revision and deletion checks, even after a read retry.
            if inspected && !confirm {
                self.submit();
            }
        });
    }
    fn submit(mut self) {
        let Some(current) = self.editor.peek().clone().filter(|e| !e.busy && !e.held) else {
            return;
        };
        if !current.source.current() || self.app.peek().chat.conversation_pending {
            return;
        }
        if current.composing {
            return;
        }
        let action = match current.step {
            Step::Rename => ChatAction::Rename {
                title: current.name.trim().into(),
            },
            Step::Delete => {
                if let Some(reason) = self.deletion_blocker(current.chat.id) {
                    crate::features::notice::show(self.app, reason);
                    return;
                }
                let Some(last_message_id) = current.inspection.last_message else {
                    return;
                };
                ChatAction::Delete { last_message_id }
            }
            Step::Options | Step::Move => return,
        };
        let request = ChatEdit {
            chat_id: current.chat.id as i64,
            expected_title: current.chat.title.clone(),
            expected_project_id: current.chat.project_id.map(|id| id as i64),
            action: action.clone(),
        };
        if !request.valid() {
            return;
        }
        if let Some(e) = self.editor.write().as_mut() {
            e.busy = true;
        }
        let failure = edit_failure(&action);
        crate::features::notice::withdraw(self.app, failure);
        let binding = self.app.peek().auth.binding.clone();
        self.app.write().chat.conversation_pending = true;
        current.source.clone().spawn(async move {
            let result = async { current.source.endpoint()?.edit_chat(request).await }.await;
            if !current.source.authority_current() {
                return;
            }
            match result {
                Ok(()) => {
                    let scope = binding
                        .as_ref()
                        .map(|b| super::transcript_scope(&b.runtime_id, current.chat.id));
                    self.app.with_mut(|state| {
                        match &action {
                            ChatAction::Rename { title } => {
                                if let Some(row) = state
                                    .projects
                                    .chats
                                    .iter_mut()
                                    .find(|r| r.id == current.chat.id)
                                {
                                    row.title = title.clone();
                                }
                            }
                            ChatAction::Delete { .. } => {
                                state.projects.chats.retain(|r| r.id != current.chat.id);
                                if state.chat.selected_chat == current.chat.id {
                                    // Keep any text/files entered while the request was in flight.
                                    state.chat.selected_chat = 0;
                                    state.chat.messages.clear();
                                    state.chat.context_usage = None;
                                    state.chat.loading_chat = false;
                                    state.chat.runtime_unread = false;
                                    state.chat.runtime_read_failed = false;
                                    state.chat.attachment_epoch =
                                        state.chat.attachment_epoch.wrapping_add(1);
                                    state.chat.draft_activity.edited();
                                }
                            }
                        }
                        crate::features::projects::state::invalidate_chat_list_epoch(state);
                        state.chat.conversation_pending = false;
                    });
                    if self
                        .editor
                        .try_peek()
                        .is_ok_and(|e| e.as_ref().is_some_and(|e| e.ticket == current.ticket))
                    {
                        self.editor.set(None);
                    }
                    if matches!(action, ChatAction::Delete { .. }) {
                        if let Some(scope) = scope {
                            let _ = crate::platform::cache::save(&scope, "null".into()).await;
                        }
                    }
                }
                Err(ClientError::Conflict) if matches!(action, ChatAction::Delete { .. }) => {
                    self.app.with_mut(|state| {
                        state.chat.conversation_pending = false;
                        crate::features::projects::state::invalidate_chat_list_epoch(state);
                    });
                    if self
                        .editor
                        .try_peek()
                        .is_ok_and(|e| e.as_ref().is_some_and(|e| e.ticket == current.ticket))
                    {
                        self.editor.set(None);
                        crate::features::notice::show(
                            self.app,
                            "This chat changed. Try again after the list refreshes.",
                        );
                    }
                }
                Err(_) => {
                    self.app.write().chat.conversation_pending = false;
                    let editing = if let Ok(mut state) = self.editor.try_write() {
                        state
                            .as_mut()
                            .filter(|e| e.ticket == current.ticket)
                            .is_some_and(|e| {
                                e.busy = false;
                                true
                            })
                    } else {
                        false
                    };
                    if editing && current.source.current() {
                        report_edit_failure(self.app, &action);
                    }
                }
            }
        });
    }
}
const DELETE_FAILURE: &str = "Couldn't delete the chat.";

fn edit_failure(action: &ChatAction) -> &'static str {
    match action {
        ChatAction::Rename { .. } => "Couldn't rename the chat.",
        ChatAction::Delete { .. } => DELETE_FAILURE,
    }
}

fn report_edit_failure(app: Signal<AppState>, action: &ChatAction) {
    crate::features::notice::show(app, edit_failure(action));
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn options_are_non_mutating_and_include_both_actions() {
        fn fixture() -> Element {
            let app = use_signal(AppState::default);
            provide(app);
            let menu = use_context::<Menu>();
            use_hook(move || {
                menu.open(
                    SidebarChat {
                        id: 7,
                        title: "Keep this chat".into(),
                        project_id: None,
                    },
                    false,
                    Anchor::Point(100.0, 200.0),
                )
            });
            rsx! { Host {} }
        }
        let mut dom = VirtualDom::new(fixture);
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        for expected in [
            "Chat options",
            "Rename",
            "Delete",
            "chat-actions-popup",
            "aria-modal=\"true\"",
        ] {
            assert!(html.contains(expected), "{expected}");
        }
        for absent in [
            "Keep this chat",
            "Cancel",
            "Delete chat?</h2>",
            "chat-actions-name",
        ] {
            assert!(!html.contains(absent), "{absent}");
        }
    }
    #[test]
    fn failed_inspection_waits_quietly_for_the_next_push() {
        let mut inspection = Inspection::default();
        assert!(inspection.begin(0));
        inspection.finish(Err(ClientError::Offline));
        assert!(inspection.last_message.is_none());
        assert!(!inspection.begin(0));
        assert!(inspection.begin(1));
        inspection.finish(Ok(17));
        assert_eq!(inspection.last_message, Some(17));
        assert!(!inspection.begin(2));
    }

    #[test]
    fn edit_failure_uses_one_toast_and_keeps_project_status() {
        fn root() -> Element {
            let mut app = use_signal(AppState::default);
            app.write().ui.project_load_error = Some("existing project notice".into());
            for (action, message) in [
                (
                    ChatAction::Rename {
                        title: "new name".into(),
                    },
                    "Couldn't rename the chat.",
                ),
                (
                    ChatAction::Delete {
                        last_message_id: 17,
                    },
                    "Couldn't delete the chat.",
                ),
            ] {
                report_edit_failure(app, &action);
                assert_eq!(app.peek().ui.notice.text(), Some(message));
                assert_eq!(
                    app.peek().ui.project_load_error.as_deref(),
                    Some("existing project notice")
                );
                crate::features::notice::withdraw(app, message);
                assert!(app.peek().ui.notice.text().is_none());
            }
            rsx! {}
        }
        VirtualDom::new(root).rebuild_in_place();
    }

    #[test]
    fn deleting_an_inactive_chat_cannot_discard_its_draft() {
        fn root() -> Element {
            let app = use_signal(|| {
                let mut state = AppState::default();
                state.auth.binding = Some(kanto_contracts::identity::SessionBinding {
                    runtime_id: "a".repeat(32),
                    principal_id: "alice".into(),
                    session_id: "b".repeat(64),
                });
                state.chat.selected_chat = 7;
                state.chat.input = "unsent".into();
                crate::features::chat_sessions::state::synchronize(&mut state);
                crate::features::chat_sessions::state::activate(&mut state, 8).unwrap();
                state
            });
            assert_eq!(app.peek().chat.selected_chat, 8);
            assert_eq!(
                chat_deletion_blocker(&app.peek(), 7),
                Some("Couldn't delete the chat while it has an unsent draft.")
            );
            assert!(chat_deletion_blocker(&app.peek(), 8).is_none());
            rsx! {}
        }
        VirtualDom::new(root).rebuild_in_place();
    }

    #[test]
    fn deleting_current_chat_cannot_discard_a_draft_or_upload() {
        fn root() -> Element {
            let relay = crate::features::authority_retirement::provide();
            crate::features::authority_retirement::provide_root_authority(&relay.capture());
            let mut app = use_signal(|| {
                let mut state = AppState::default();
                state.auth.binding = Some(kanto_contracts::identity::SessionBinding {
                    runtime_id: "a".repeat(32),
                    principal_id: "alice".into(),
                    session_id: "b".repeat(64),
                });
                state.chat.selected_chat = 7;
                state.chat.input = "unsent".into();
                state
            });
            provide(app);
            let mut menu = use_context::<Menu>();
            use_hook(move || {
                menu.open(
                    SidebarChat {
                        id: 7,
                        title: "Keep this chat".into(),
                        project_id: None,
                    },
                    false,
                    Anchor::Point(100.0, 200.0),
                );
                menu.step(Step::Delete);
                assert_eq!(
                    app.peek().ui.notice.text(),
                    Some("Couldn't delete the chat while it has an unsent draft.")
                );
                assert!(!app.peek().chat.conversation_pending);
                assert!(chat_deletion_blocker(&app.peek(), 8).is_none());
                app.with_mut(|state| {
                    state.chat.input.clear();
                    state.chat.attachment_uploads = 1;
                });
                // An upload can start after the delete dialog opens.
                menu.editor.write().as_mut().unwrap().step = Step::Delete;
                menu.submit();
                assert_eq!(
                    app.peek().ui.notice.text(),
                    Some("Couldn't delete the chat while a file is uploading.")
                );
                assert!(!app.peek().chat.conversation_pending);
            });
            rsx! { crate::features::notice::NoticeHost { app } }
        }
        let mut dom = VirtualDom::new(root);
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        assert_eq!(html.matches("class=\"kanto-toast\"").count(), 1);
    }
}
#[component]
pub(crate) fn Host() -> Element {
    let menu = use_context::<Menu>();
    use_effect(move || {
        let current = menu.editor.read().clone();
        let update = (menu.inspection_updates)();
        let _ = menu.app.read();
        if let Some(current) = current {
            if !current.source.current() {
                let mut menu = menu;
                menu.editor.set(None);
            } else if current.step == Step::Delete {
                menu.inspect(current, update);
            }
        }
    });
    let open = menu.editor.read().is_some();
    let mut deleting_bot = menu.deleting_bot;
    let connection = try_consume_context::<crate::features::session::Connection>();
    rsx! {
        crate::primitives::motion::Presented { open, Panel { menu } }
        if let Some((id, name)) = deleting_bot() {
            crate::features::dialogs::ConfirmSettingsActionDialog {
                title: format!("Delete {name}?"),
                description: "Its chats stay. It stops answering.",
                action: "Delete",
                on_cancel: move |_| deleting_bot.set(None),
                on_confirm: move |_| {
                    if deleting_bot.peek().is_none() { return; }
                    deleting_bot.set(None);
                    crate::features::bots::remove(menu.app, connection.as_ref(), id.clone(), Default::default());
                },
            }
        }
    }
}
#[component]
fn Panel(mut menu: Menu) -> Element {
    crate::features::back::use_back_handler(move || {
        menu.close();
        true
    });
    // The phone shows the options as a bottom sheet, named for its chat.
    let sheet = !crate::routes::use_wide_layout();
    // Closing clears the editor; keep showing it, in place, while it leaves.
    let current = menu.editor.read().clone();
    let closing = current.is_none();
    let Some(editor) = crate::primitives::motion::use_retained(current) else {
        return rsx! {};
    };
    let blocked = editor.busy || editor.held;
    let popup = matches!(editor.step, Step::Options | Step::Move);
    let mut layer = use_signal(|| None::<Rc<MountedData>>);
    let mut panel = use_signal(|| None::<Rc<MountedData>>);
    let mut resized = use_signal(|| 0u64);
    let appearance = try_consume_context::<crate::features::appearance::Appearance>();
    let position = use_resource(move || async move {
        let layer = layer();
        let panel = panel();
        let _ = resized();
        let (anchor, ready) = menu
            .editor
            .read()
            .as_ref()
            .map_or((None, false), |e| (e.anchor, e.anchor_ready));
        let scale = appearance.map_or(1.0, |a| (a.scale)());
        if !ready {
            return None;
        }
        let (Some(layer), Some(panel)) = (layer, panel) else {
            return None;
        };
        let (Ok(bounds), Ok(size)) =
            futures_util::join!(layer.get_client_rect(), panel.get_client_rect())
        else {
            return Some(Err(()));
        };
        use crate::primitives::motion::Rect;
        let bounds = Rect {
            x: bounds.origin.x,
            y: bounds.origin.y,
            w: bounds.size.width,
            h: bounds.size.height,
        };
        let size = Rect {
            x: size.origin.x,
            y: size.origin.y,
            w: size.size.width,
            h: size.size.height,
        };
        Some(
            placement::fit(anchor, bounds, size, scale)
                .map(|(x, y)| {
                    let (ax, ay) = anchor
                        .filter(|(x, y)| x.is_finite() && y.is_finite())
                        .unwrap_or(bounds.center());
                    (
                        x,
                        y,
                        (ax - bounds.x) / scale - x,
                        (ay - bounds.y) / scale - y,
                    )
                })
                .ok_or(()),
        )
    });
    let last_style = use_hook(|| Rc::new(std::cell::RefCell::new(String::new())));
    let style = if closing {
        last_style.borrow().clone()
    } else if popup {
        match *position.read() {
            Some(Some(Ok((x, y, ox, oy)))) => {
                format!("left:{x}px;top:{y}px;transform:none;--chat-popup-origin:{ox}px {oy}px")
            }
            Some(Some(Err(()))) => "left:50%;top:50%;transform:translate(-50%,-50%)".into(),
            _ => "left:0;top:0;transform:none".into(),
        }
    } else {
        "left:auto;top:auto;transform:none".into()
    };
    if !closing {
        last_style.borrow_mut().clone_from(&style);
    }
    let heading = match editor.step {
        Step::Options if editor.bot.is_some() => "Bot options",
        Step::Options => "Chat options",
        Step::Rename => "Rename chat",
        Step::Delete => "Delete chat?",
        Step::Move => "Move chat",
    };
    // A chat with more than one bot stays where its bots were let in.
    let movable = editor.bot.is_none()
        && menu
            .app
            .read()
            .projects
            .chat_activity
            .get(&editor.chat.id)
            .is_none_or(|activity| activity.bot_ids.len() < 2);
    let projects: Vec<crate::features::projects::state::SidebarItem> = if editor.step == Step::Move
    {
        let state = menu.app.read();
        state
            .projects
            .items
            .iter()
            .filter(|project| project.id > 0)
            .cloned()
            .collect()
    } else {
        Vec::new()
    };
    let no_projects = projects.is_empty();
    let moving = editor.chat.clone();
    let valid = !editor.name.trim().is_empty()
        && editor.name.trim().chars().count() <= 80
        && !editor.name.chars().any(char::is_control);
    let focus = use_hook(crate::primitives::focus::current);
    let ready = !popup
        || closing
        || position
            .read()
            .as_ref()
            .is_some_and(|value| value.is_some());
    let reduced = appearance.is_some_and(|a| a.value().reduce_motion(*a.system.read()));
    use_effect(use_reactive!(|heading, ready| {
        if ready {
            focus.request(if heading == "Rename chat" {
                "Chat name"
            } else {
                heading
            });
        }
    }));
    rsx! {
        Div { class: "chat-actions-overlay", "data-popup": popup.to_string(), "data-sheet": (sheet && popup).then_some("true"), onclick: move |_| menu.close(),
            onmounted: move |e: MountedEvent| layer.set(Some(e.data())),
            onresize: move |_| resized += 1,
            onkeydown: move |e: KeyboardEvent| {
                e.stop_propagation();
                let composing = menu.editor.peek().as_ref().is_some_and(|editor| editor.composing);
                if e.key() == Key::Escape && !e.is_composing() && !composing {
                    e.prevent_default();
                    menu.close();
                }
            },
            Div { class: if popup { "chat-actions-panel chat-actions-popup" } else { "kanto-dialog chat-actions-panel" }, style,
                role: "dialog", aria_modal: "true", aria_label: heading, aria_busy: (editor.busy || editor.inspection.reading).to_string(),
                "data-ready": ready.to_string(), "data-reduced": reduced.to_string(),
                onmounted: move |e: MountedEvent| panel.set(Some(e.data())),
                onresize: move |_| resized += 1,
                onclick: move |e: MouseEvent| e.stop_propagation(),
                onpointerdown: move |e: PointerEvent| e.stop_propagation(),
                Div { class: if popup { "chat-actions-surface" } else { "chat-actions-form" },
                if !popup {
                    h2 { class: "kanto-dialog-title", "{heading}" }
                    p { class: "chat-actions-name", "{editor.chat.title}" }
                }
                if popup && sheet {
                    span { class: "sheet-grabber", aria_hidden: "true" }
                    h2 { if editor.step == Step::Move { "Move {editor.chat.title}" } else { "{editor.chat.title}" } }
                }
                match editor.step {
                    Step::Options if editor.bot.is_some() => {
                        let id = editor.bot.clone().unwrap_or_default();
                        let name = editor.chat.title.clone();
                        let edit = id.clone();
                        rsx! {
                            Button { class: "chat-actions-option", disabled: blocked, autofocus: true,
                                onclick: move |_| {
                                    menu.close();
                                    crate::features::bots::open_settings(dioxus::router::navigator(), Some(&edit));
                                },
                                Icon { name: "edit" }
                                "Edit"
                            }
                            Button { class: "chat-actions-option sidebar-delete text-kanto-danger", disabled: blocked,
                                onclick: move |_| {
                                    menu.close();
                                    menu.deleting_bot.set(Some((id.clone(), name.clone())));
                                },
                                Icon { name: "trash" }
                                "Delete"
                            }
                        }
                    }
                    Step::Options => rsx! {
                        Button { class: "chat-actions-option", disabled: blocked, autofocus: true, onclick: move |_| menu.step(Step::Rename),
                            Icon { name: "edit" }
                            "Rename"
                        }
                        if movable {
                            Button { class: "chat-actions-option", disabled: blocked, onclick: move |_| menu.step(Step::Move),
                                Icon { name: "folder" }
                                "Move"
                            }
                        }
                        Button { class: "chat-actions-option sidebar-delete text-kanto-danger", disabled: blocked, onclick: move |_| menu.step(Step::Delete),
                            Icon { name: "trash" }
                            "Delete"
                        }
                    },
                    Step::Move => rsx! {
                        for project in projects {
                            {
                                let chat = moving.clone();
                                let target = project.id;
                                rsx! {
                                    Button { key: "{project.id}", class: "chat-actions-option", disabled: blocked || chat.project_id == Some(project.id),
                                        onclick: move |_| {
                                            menu.close();
                                            crate::features::conversations::organize::move_to_project(menu.app, chat.clone(), target);
                                        },
                                        Icon { name: "folder" }
                                        span { class: "ellipsis", "{project.title}" }
                                    }
                                }
                            }
                        }
                        if no_projects { p { class: "sidebar-phone-status", "No projects yet" } }
                        Button { class: "chat-actions-option", disabled: blocked, onclick: move |_| menu.step(Step::Options),
                            Icon { name: "back" }
                            "Back"
                        }
                    },
                    Step::Rename => rsx! {
                        Input { class: "kanto-field", aria_label: "Chat name", autofocus: true, value: editor.name, disabled: blocked,
                            oninput: move |e: FormEvent| if let Some(editor) = menu.editor.write().as_mut() { editor.name = e.value(); },
                            oncompositionstart: move |_| if let Some(e) = menu.editor.write().as_mut() { e.composing = true; },
                            oncompositionend: move |_| if let Some(e) = menu.editor.write().as_mut() { e.composing = false; },
                            onkeydown: move |e: KeyboardEvent| {
                                let composing = menu.editor.peek().as_ref().is_some_and(|editor| editor.composing);
                                if !composing && crate::features::draft::submit_key(&e) {
                                    e.prevent_default();
                                    e.stop_propagation();
                                    menu.submit();
                                }
                            },
                        }
                    },
                    Step::Delete => rsx! { p { class: "text-sm text-kanto-secondary", "Delete this chat and its messages? This cannot be undone. Files it saved, including in its working folder, are kept." } },
                }
                if !popup { Div { class: "kanto-dialog-actions",
                    Button { class: "kanto-button min-h-11", disabled: editor.busy, autofocus: editor.step == Step::Delete, onclick: move |_| menu.close(), "Cancel" }
                    if editor.step == Step::Rename {
                        Button { class: "kanto-button min-h-11", disabled: blocked || !valid || editor.composing, onclick: move |_| menu.submit(), "Save name" }
                    } else if editor.step == Step::Delete {
                        Button { class: "kanto-button min-h-11 text-kanto-danger", disabled: blocked || editor.inspection.last_message.is_none(), onclick: move |_| menu.submit(), "Delete chat" }
                    }
                } }
                }
            }
        }
    }
}
