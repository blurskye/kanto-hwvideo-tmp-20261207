//! Chat-local tool tabs. Editors and terminals retain their state while another tab is shown.

use super::{
    browser::{BrowserEvent, BrowserView, Controls},
    command_output::CommandOutput,
    desktop::DesktopTab,
    ChatView,
};
use crate::{
    editor::{terminal::TerminalView, EditorTab},
    icons,
    live::Live,
    net,
    session::Session,
    settings::bot_place::{BotPlace, PlaceEvent, PlaceKind},
    single_line::SingleLine,
    theme::{px, Theme},
};
use gpui::{
    div, prelude::*, AnyElement, ClickEvent, Context, CursorStyle, Entity, EventEmitter,
    FocusHandle, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Render, SharedString, Subscription, Task, Window,
};
use kanto_client::{bots::BotConnection, connection::RuntimeConnection};
use kanto_contracts::{
    bots::Bot,
    browser::BrowserSessionView,
    runs::{workers::Worker, RunLifecycleState, RunPhase},
};
use std::{
    collections::HashMap,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const NO_SUBAGENTS: &str = "No subagents in this chat";
/// A terminal and a desktop belong to the chat, which exists once its first message is sent.
const FIRST_MESSAGE: &str = "Starts after your first message";

pub enum SidebarEvent {
    Close,
    Quote(String),
    /// The face of the bot that started this project chat: its page.
    EditBot(String),
    /// A row of a bot's place list: the chat, schedule or project it names.
    Place(PlaceEvent),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SidebarTab {
    Browser,
    Terminal,
    Editor,
    Desktop,
    Subagents,
    /// A background command's output. The agent bar opens it; the picker never lists it.
    Command,
    /// A bot chat's place lists (mock workbench/bot/PlaceLists.svelte): its chats, its projects
    /// and its schedules. Only a bot chat's picker offers them, after the tools.
    Chats,
    Projects,
    Activity,
}

impl SidebarTab {
    const ALL: [Self; 5] = [
        Self::Browser,
        Self::Terminal,
        Self::Editor,
        Self::Desktop,
        Self::Subagents,
    ];

    const PLACES: [Self; 3] = [Self::Chats, Self::Projects, Self::Activity];

    /// The place list a tab shows; none for a tool.
    fn place(self) -> Option<PlaceKind> {
        match self {
            Self::Chats => Some(PlaceKind::Chats),
            Self::Projects => Some(PlaceKind::Projects),
            Self::Activity => Some(PlaceKind::Activity),
            _ => None,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Browser => "Browser",
            Self::Terminal => "Terminal",
            Self::Editor => "Editor",
            Self::Desktop => "Desktop",
            Self::Subagents => "Subagents",
            Self::Command => "Terminal",
            Self::Chats => "Chats",
            Self::Projects => "Projects",
            Self::Activity => "Activity",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Browser => icons::TOOL_FETCH,
            Self::Terminal => icons::TOOL_COMMAND,
            Self::Editor => icons::CODE,
            Self::Desktop => icons::MONITOR,
            Self::Subagents => icons::SET_USERS,
            Self::Command => icons::TOOL_COMMAND,
            Self::Chats => icons::KIT_CHAT,
            Self::Projects => icons::KIT_FOLDER,
            Self::Activity => icons::KIT_ACTIVITY,
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Browser => "B",
            Self::Terminal => "T",
            Self::Editor => "E",
            Self::Desktop => "D",
            Self::Subagents => "S",
            Self::Command => "",
            Self::Chats => "C",
            Self::Projects => "P",
            Self::Activity => "A",
        }
    }
}

struct Tab {
    focus: FocusHandle,
    pointer_focus: bool,
    kind: SidebarTab,
    editor: Option<Entity<EditorTab>>,
    browser: Option<Entity<BrowserView>>,
    terminal: Option<Entity<TerminalView>>,
    command: Option<Entity<CommandOutput>>,
    desktop: Option<Entity<DesktopTab>>,
    close_requested: bool,
}

impl Tab {
    fn feedback(
        &self,
        index: usize,
        active: bool,
        theme: Theme,
        window: &Window,
    ) -> crate::motion::Feedback {
        let keyboard_focus = self.focus.is_focused(window) && !self.pointer_focus;
        let normal = if keyboard_focus {
            theme.hover
        } else if active {
            theme.selected
        } else {
            gpui::transparent_black()
        };
        let hover = if active && !keyboard_focus {
            theme.selected
        } else {
            theme.hover
        };
        crate::motion::feedback(
            div()
                .id(("surface-tab", index))
                .group("workbench-tab")
                .track_focus(&self.focus),
            normal,
            hover,
            hover,
            false, // The mock's tab container has no transition.
        )
    }
}

pub struct ChatSidebar {
    session: Session,
    browser_controls: Controls,
    browser_seen: HashMap<String, (u64, u64, Vec<u32>)>,
    browser_deferred: HashMap<String, BrowserSessionView>,
    chat_id: Option<i64>,
    folder: Option<String>,
    tabs: Vec<Tab>,
    editors: HashMap<(Option<i64>, Option<String>), Vec<Tab>>,
    stopping_tabs: HashMap<(Option<i64>, Option<String>), Vec<Tab>>,
    visible: bool,
    active: Option<usize>,
    menu: bool,
    menu_cursor: usize,
    subagents: Option<Vec<Worker>>,
    worker_clock: Option<Task<()>>,
    detail_read: Option<Task<()>>,
    detail: Option<Entity<ChatView>>,
    detail_title: Option<String>,
    worker_read: Option<Task<()>>,
    worker_read_pending: bool,
    width: Option<f32>,
    drag: Option<(f32, f32)>,
    focus: FocusHandle,
    separator_focus: FocusHandle,
    new_focus: FocusHandle,
    picker_focus: [FocusHandle; 8],
    menu_return: Option<FocusHandle>,
    max_width: f32,
    focus_on_render: bool,
    /// A bot chat's bots: the one that started this project chat, or the chat's own. Empty for
    /// any other chat.
    place_bots: Vec<String>,
    /// The bot started this project chat: its face opens its page.
    place_started: bool,
    /// Whose place shows; a group's faces pick it.
    who: Option<String>,
    /// The bots, for the faces and the place lists.
    bots: Vec<Bot>,
    bots_read: Option<Task<()>>,
    place: Option<(Entity<BotPlace>, [Subscription; 2])>,
    place_live: Option<Entity<Live>>,
    /// The checked face of a group, the one stop the faces take in Tab order.
    who_focus: FocusHandle,
}

impl EventEmitter<SidebarEvent> for ChatSidebar {}

impl ChatSidebar {
    pub fn new(session: Session, cx: &mut Context<Self>) -> Self {
        Self {
            session,
            browser_controls: Controls::default(),
            browser_seen: HashMap::new(),
            browser_deferred: HashMap::new(),
            chat_id: None,
            folder: None,
            tabs: Vec::new(),
            editors: HashMap::new(),
            stopping_tabs: HashMap::new(),
            visible: true,
            active: None,
            menu: false,
            menu_cursor: 0,
            subagents: None,
            worker_clock: None,
            detail_read: None,
            detail: None,
            detail_title: None,
            worker_read: None,
            worker_read_pending: false,
            width: None,
            drag: None,
            focus: cx.focus_handle(),
            separator_focus: cx.focus_handle(),
            new_focus: cx.focus_handle(),
            picker_focus: std::array::from_fn(|_| cx.focus_handle()),
            menu_return: None,
            max_width: 360.,
            focus_on_render: true,
            place_bots: Vec::new(),
            place_started: false,
            who: None,
            bots: Vec::new(),
            bots_read: None,
            place: None,
            place_live: None,
            who_focus: cx.focus_handle(),
        }
    }

    /// A bot chat's bots, as the chat says: the one that started this project chat (`started`),
    /// or the chat's own; empty for any other chat. `lead` shows first in a group.
    pub(crate) fn set_place(
        &mut self,
        live: Entity<Live>,
        bots: Vec<String>,
        started: bool,
        lead: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.place_live = Some(live);
        if self.place_bots == bots && self.place_started == started {
            return;
        }
        self.place_bots = bots;
        self.place_started = started;
        if self.place_bots.is_empty() {
            self.who = None;
            self.place = None;
            self.drop_place_tabs(cx);
            cx.notify();
            return;
        }
        let who = self
            .who
            .clone()
            .filter(|who| self.place_bots.contains(who))
            .or(lead.filter(|lead| self.place_bots.contains(lead)))
            .unwrap_or_else(|| self.place_bots[0].clone());
        self.show_who(who, cx);
        if self
            .place_bots
            .iter()
            .any(|id| !self.bots.iter().any(|bot| &bot.id == id))
        {
            self.read_bots(cx);
        }
    }

    /// The bots' names and looks. Quiet on failure: no faces and no lists until the chat's bots
    /// change.
    fn read_bots(&mut self, cx: &mut Context<Self>) {
        let connection = self.session.connection.clone();
        self.bots_read = Some(net::run_owned(
            cx,
            async move { connection.bots().await },
            |this: &mut Self, result, cx| {
                this.bots_read = None;
                let Ok(bots) = result else {
                    return;
                };
                this.bots = bots;
                match this.who.clone() {
                    // A bot removed since: its place is gone, and its tabs with it.
                    Some(who) if !this.bots.iter().any(|bot| bot.id == who) => {
                        this.place = None;
                        this.drop_place_tabs(cx);
                    }
                    Some(who) => this.make_place(&who, cx),
                    None => {}
                }
                cx.notify();
            },
        ));
    }

    /// Shows this member's place; Terminal and Editor stay in the chat's project.
    fn show_who(&mut self, who: String, cx: &mut Context<Self>) {
        self.make_place(&who, cx);
        self.who = Some(who);
        cx.notify();
    }

    fn make_place(&mut self, who: &str, cx: &mut Context<Self>) {
        if self
            .place
            .as_ref()
            .is_some_and(|(place, _)| place.read(cx).bot_id() == who)
        {
            return;
        }
        let bot = self.bots.iter().find(|bot| bot.id == who).cloned();
        let (Some(bot), Some(live)) = (bot, self.place_live.clone()) else {
            self.place = None;
            return;
        };
        let session = self.session.clone();
        let place = cx.new(|cx| BotPlace::new(session, live, bot, cx));
        let subscriptions = [
            cx.observe(&place, |_, _, cx| cx.notify()),
            cx.subscribe(&place, |_, _, event: &PlaceEvent, cx| {
                cx.emit(SidebarEvent::Place(event.clone()))
            }),
        ];
        self.place = Some((place, subscriptions));
    }

    /// Without a bot place, its tabs would show nothing.
    fn drop_place_tabs(&mut self, cx: &mut Context<Self>) {
        for index in (0..self.tabs.len()).rev() {
            if self.tabs[index].kind.place().is_some() {
                self.remove_tab(index, cx);
            }
        }
    }

    /// The kinds the picker offers: a bot chat's place lists come after the tools.
    fn kinds(&self) -> Vec<SidebarTab> {
        let mut kinds = SidebarTab::ALL.to_vec();
        if !self.place_bots.is_empty() {
            kinds.extend(SidebarTab::PLACES);
        }
        kinds
    }

    /// A group's arrows move whose place shows, and keep focus on the checked face.
    fn who_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.place_bots.len();
        let step = match event.keystroke.key.as_str() {
            "right" | "down" => 1,
            "left" | "up" => count - 1,
            _ => return,
        };
        let Some(at) = self
            .who
            .as_ref()
            .and_then(|who| self.place_bots.iter().position(|id| id == who))
        else {
            return;
        };
        let next = self.place_bots[(at + step) % count].clone();
        self.show_who(next, cx);
        window.focus(&self.who_focus);
        cx.stop_propagation();
    }

    /// A group's faces at the start of the tab row pick whose place shows; the face of the bot
    /// that started a project chat opens its page. Bots only: an agent has no face.
    fn faces(&self, theme: Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let who = self.who.clone()?;
        let group = self.place_bots.len() > 1;
        if !group && !self.place_started {
            return None;
        }
        let mut row = div()
            .flex()
            .items_center()
            .gap(px(2.))
            .flex_none()
            .h_full()
            .pl(px(10.))
            .pr(px(4.));
        for (index, id) in self.place_bots.iter().enumerate() {
            let Some(bot) = self.bots.iter().find(|bot| &bot.id == id) else {
                continue;
            };
            let checked = group && *id == who;
            let id = id.clone();
            // Group faces say whose they are; the one face says where it leads.
            let tip = if group {
                bot.name.clone()
            } else {
                format!("Open {}'s page", bot.name)
            };
            let mut face = div()
                .id(("panel-face", index))
                .size(px(28.))
                .flex_none()
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .when(checked, |face| face.shadow(ring(theme.text)))
                .when(!checked, |face| {
                    face.hover(move |style| style.shadow(ring(theme.line)))
                })
                .tooltip(crate::tooltip::text(tip))
                .child(crate::avatar::avatar(
                    ("panel-face-look", index),
                    crate::avatar::Look::of(bot),
                    22.,
                    theme,
                ));
            if group {
                face = face
                    .when(checked, |face| {
                        face.track_focus(&self.who_focus)
                            .focus(move |style| style.shadow(ring(theme.accent)))
                    })
                    .on_click(
                        cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.show_who(id.clone(), cx)
                        }),
                    )
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                        this.who_key(event, window, cx)
                    }));
            } else {
                face = face.on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                    cx.emit(SidebarEvent::EditBot(id.clone()))
                }));
            }
            row = row.child(face);
        }
        Some(row.into_any_element())
    }

    /// A place tab's list, from whose place shows.
    fn place_list(&self, kind: SidebarTab, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        match (&self.place, kind.place()) {
            (Some((place, _)), Some(kind)) => {
                place.update(cx, |place, cx| place.list(kind, theme, cx))
            }
            _ => div().into_any_element(),
        }
    }

    pub fn set_chat(
        &mut self,
        chat_id: Option<i64>,
        folder: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.chat_id == chat_id && self.folder == folder {
            return;
        }
        self.stop_terminal(cx);
        let previous = (self.chat_id, self.folder.clone());
        for tab in self.tabs.drain(..) {
            if let Some(browser) = &tab.browser {
                browser.update(cx, |view, _| view.deactivate());
            }
            let stopping = tab
                .browser
                .as_ref()
                .is_some_and(|browser| browser.read(cx).closing())
                || tab
                    .terminal
                    .as_ref()
                    .is_some_and(|terminal| !terminal.read(cx).stopped());
            if stopping {
                self.stopping_tabs
                    .entry(previous.clone())
                    .or_default()
                    .push(tab);
            } else if tab.editor.is_some() {
                self.editors.entry(previous.clone()).or_default().push(tab);
            }
        }
        self.chat_id = chat_id;
        self.folder = folder;
        self.browser_seen.clear();
        self.browser_deferred.clear();
        self.tabs = self
            .stopping_tabs
            .remove(&(self.chat_id, self.folder.clone()))
            .unwrap_or_default();
        self.active = (!self.tabs.is_empty()).then_some(0);
        self.detail = None;
        self.detail_title = None;
        self.subagents = None;
        self.cancel_worker_reads();
        self.sync_surface(cx);
    }

    pub(crate) fn request_focus(&mut self) {
        self.focus_on_render = true;
    }

    pub(crate) fn focus_address(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(index) = self
            .tabs
            .iter()
            .position(|tab| tab.kind == SidebarTab::Browser)
        {
            self.select(index, cx);
        } else {
            self.open(SidebarTab::Browser, cx);
        }
        if let Some(browser) = self.active.and_then(|i| self.tabs[i].browser.as_ref()) {
            browser.update(cx, |view, cx| view.focus_address(window, cx));
        }
    }

    pub(super) fn open_subagents(&mut self, cx: &mut Context<Self>) {
        self.detail = None;
        self.detail_title = None;
        self.detail_read = None;
        match self
            .tabs
            .iter()
            .position(|tab| tab.kind == SidebarTab::Subagents)
        {
            Some(index) => self.select(index, cx),
            None => self.open(SidebarTab::Subagents, cx),
        }
    }

    /// Shows a background command's output in its own Terminal tab, one tab per command.
    pub(super) fn open_command(
        &mut self,
        job: kanto_contracts::tools::project::BackgroundJob,
        cx: &mut Context<Self>,
    ) {
        let open = self.tabs.iter().position(|tab| {
            tab.command
                .as_ref()
                .is_some_and(|command| command.read(cx).job.id == job.id)
        });
        if let Some(index) = open {
            self.select(index, cx);
        } else {
            self.pause_surface(cx);
            let session = self.session.clone();
            let command = cx.new(|cx| CommandOutput::new(session, job, cx));
            self.tabs.push(Tab {
                focus: cx.focus_handle(),
                pointer_focus: false,
                kind: SidebarTab::Command,
                editor: None,
                browser: None,
                terminal: None,
                command: Some(command),
                desktop: None,
                close_requested: false,
            });
            self.active = Some(self.tabs.len() - 1);
            self.menu = false;
            self.sync_surface(cx);
        }
        self.focus_on_render = true;
    }

    /// Show the conversation of the agent a transcript row spawned, in the Subagents tab.
    /// Nothing opens unless exactly one worker run matches the row.
    pub(crate) fn open_subagent(&mut self, run_id: String, cx: &mut Context<Self>) {
        let Some(chat) = self.chat_id else { return };
        match self
            .tabs
            .iter()
            .position(|tab| tab.kind == SidebarTab::Subagents)
        {
            Some(index) => self.select(index, cx),
            None => self.open(SidebarTab::Subagents, cx),
        }
        let connection = self.session.connection.clone();
        let request = net::spawn(cx, async move {
            connection.workers(chat).await.map(|tree| tree.workers)
        });
        self.detail_read = Some(cx.spawn(async move |this, cx| {
            let result = request.await;
            let _ = this.update(cx, |sidebar, cx| {
                sidebar.detail_read = None;
                if sidebar.chat_id != Some(chat) || !sidebar.subagents_visible() {
                    return;
                }
                let workers = match result {
                    Ok(workers) => workers,
                    Err(_) => {
                        sidebar.refresh_subagents(cx);
                        sidebar.subagents.clone().unwrap_or_default()
                    }
                };
                let matches: Vec<_> = workers
                    .iter()
                    .filter(|worker| worker.parent_run_id.is_some() && worker.run_id == run_id)
                    .collect();
                let [worker] = matches.as_slice() else { return };
                sidebar.show_worker(worker.chat_id, worker.name.clone(), cx);
            });
        }));
    }

    fn show_worker(&mut self, chat: i64, title: String, cx: &mut Context<Self>) {
        self.detail_read = None;
        let session = self.session.clone();
        let view = cx.new(|cx| ChatView::new(session, cx));
        view.update(cx, |view, cx| view.open(chat, cx));
        self.detail = Some(view);
        self.detail_title = Some(title);
        self.sync_worker_clock(cx);
        cx.notify();
    }

    fn dismiss_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = false;
        if let Some(focus) = self.menu_return.take() {
            window.focus(&focus);
        } else {
            window.focus(&self.new_focus);
        }
        cx.notify();
    }

    fn show_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // With no tabs the panel's own list takes the shortcut instead of a second copy of it.
        if self.tabs.is_empty() {
            self.focus_surface(window, cx);
            return;
        }
        self.menu_return = window.focused(cx);
        self.menu = true;
        self.menu_cursor = 0;
        window.focus(&self.focus);
        self.refresh_subagents(cx);
        cx.notify();
    }

    fn selected(&self) -> Option<SidebarTab> {
        self.active
            .and_then(|index| self.tabs.get(index))
            .map(|tab| tab.kind)
    }

    /// The tab on screen; none while the new-tab picker shows.
    pub(super) fn shown(&self) -> Option<SidebarTab> {
        if self.menu {
            None
        } else {
            self.selected()
        }
    }

    /// The leader's Website and Editor keys, on the tab on screen.
    pub(super) fn page_command(
        &mut self,
        command: crate::navigation::Command,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::navigation::Command;
        if self.menu {
            return;
        }
        let Some(tab) = self.active.and_then(|index| self.tabs.get(index)) else {
            return;
        };
        match command {
            Command::PageBack | Command::PageForward | Command::PageReload => {
                let key = match command {
                    Command::PageBack => "Alt+ArrowLeft",
                    Command::PageForward => "Alt+ArrowRight",
                    _ => "F5",
                };
                if let Some(browser) = tab.browser.clone() {
                    browser.update(cx, |view, cx| view.press_toolbar(key, cx));
                }
            }
            _ => {
                if let Some(editor) = tab.editor.clone() {
                    editor.update(cx, |editor, cx| editor.leader_command(command, window, cx));
                }
            }
        }
    }

    /// The shown tab goes out of sight: its browser pauses and its desktop stops being read.
    pub(super) fn pause_surface(&self, cx: &mut Context<Self>) {
        let tab = self.active.and_then(|index| self.tabs.get(index));
        if let Some(browser) = tab.and_then(|tab| tab.browser.as_ref()) {
            browser.update(cx, |view, _| view.deactivate());
        }
        if let Some(desktop) = tab.and_then(|tab| tab.desktop.as_ref()) {
            desktop.update(cx, |view, cx| view.set_shown(false, cx));
        }
    }

    pub(super) fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.visible == visible {
            return;
        }
        if !visible {
            self.pause_surface(cx);
        }
        self.visible = visible;
        self.sync_surface(cx);
    }

    fn subagents_visible(&self) -> bool {
        self.visible && self.selected() == Some(SidebarTab::Subagents)
    }

    /// The workers are read while the Subagents tab shows, and while a picker asks whether
    /// Subagents can open.
    fn workers_wanted(&self) -> bool {
        self.visible && (self.menu || self.active.is_none()) || self.subagents_visible()
    }

    fn cancel_worker_reads(&mut self) {
        self.worker_read = None;
        self.worker_read_pending = false;
        self.detail_read = None;
        self.worker_clock = None;
    }

    fn sync_surface(&mut self, cx: &mut Context<Self>) {
        if self.visible {
            let tab = self.active.and_then(|index| self.tabs.get(index));
            if let Some(browser) = tab.and_then(|tab| tab.browser.as_ref()) {
                browser.update(cx, |view, cx| view.activate(cx));
            }
            if let Some(desktop) = tab.and_then(|tab| tab.desktop.as_ref()) {
                desktop.update(cx, |view, cx| view.set_shown(true, cx));
            }
        }
        let subagents_visible = self.subagents_visible();
        if self.workers_wanted() {
            self.refresh_subagents(cx);
            self.sync_worker_clock(cx);
        } else {
            self.cancel_worker_reads();
        }
        if let Some(detail) = &self.detail {
            detail.update(cx, |view, cx| {
                view.set_transcript_visible(subagents_visible, cx)
            });
        }
        cx.notify();
    }

    fn open(&mut self, kind: SidebarTab, cx: &mut Context<Self>) {
        // Desktop and Subagents have one tab each, which picking again goes to; a stopped
        // desktop starts again.
        let single =
            matches!(kind, SidebarTab::Desktop | SidebarTab::Subagents) || kind.place().is_some();
        if let Some(index) = self.tabs.iter().position(|tab| single && tab.kind == kind) {
            self.select(index, cx);
            if let Some(desktop) = &self.tabs[index].desktop {
                desktop.update(cx, |view, cx| view.start(cx));
            }
            return;
        }
        self.pause_surface(cx);
        if kind == SidebarTab::Editor {
            let key = (self.chat_id, self.folder.clone());
            if let Some(saved) = self.editors.get_mut(&key) {
                let tab = saved.pop();
                if saved.is_empty() {
                    self.editors.remove(&key);
                }
                if let Some(tab) = tab {
                    self.tabs.push(tab);
                    self.active = Some(self.tabs.len() - 1);
                    self.menu = false;
                    self.sync_surface(cx);
                    return;
                }
            }
        }
        let editor = if kind == SidebarTab::Editor {
            self.folder.clone().map(|folder| {
                let session = self.session.clone();
                let chat = self.chat_id;
                cx.new(|cx| EditorTab::for_chat(session, folder, chat, cx))
            })
        } else {
            None
        };
        let terminal = if kind == SidebarTab::Terminal {
            self.folder.clone().zip(self.chat_id).map(|(folder, chat)| {
                let session = self.session.clone();
                let terminal = cx.new(|cx| {
                    TerminalView::new(
                        session,
                        folder,
                        Some(chat),
                        "Send a message first; the terminal needs a saved chat.",
                        cx,
                    )
                });
                cx.observe(&terminal, |sidebar, terminal, cx| {
                    let view = terminal.read(cx);
                    let stopped = view.stopped();
                    let closing = view.closing();
                    if let Some(index) = sidebar.tabs.iter().position(|tab| {
                        tab.close_requested && tab.terminal.as_ref() == Some(&terminal)
                    }) {
                        if stopped {
                            let active = sidebar.active == Some(index);
                            sidebar.remove_tab(index, cx);
                            sidebar.focus_on_render |= active && sidebar.visible;
                        } else if !closing {
                            sidebar.tabs[index].close_requested = false;
                        }
                    } else if stopped {
                        sidebar.stopping_tabs.retain(|_, tabs| {
                            tabs.retain(|tab| tab.terminal.as_ref() != Some(&terminal));
                            !tabs.is_empty()
                        });
                    }
                })
                .detach();
                terminal
            })
        } else {
            None
        };
        let browser = (kind == SidebarTab::Browser).then(|| self.browser(String::new(), cx));
        let desktop = self
            .chat_id
            .filter(|_| kind == SidebarTab::Desktop)
            .map(|chat| self.desktop(chat, cx));
        self.tabs.push(Tab {
            focus: cx.focus_handle(),
            pointer_focus: false,
            kind,
            editor,
            terminal,
            browser,
            command: None,
            desktop,
            close_requested: false,
        });
        self.active = Some(self.tabs.len() - 1);
        self.menu = false;
        self.sync_surface(cx);
    }

    /// The chat's own desktop, started as its tab opens.
    fn desktop(&self, chat: i64, cx: &mut Context<Self>) -> Entity<DesktopTab> {
        let session = self.session.clone();
        let desktop = cx.new(|cx| DesktopTab::new(session, chat, cx));
        desktop.update(cx, |view, cx| view.start(cx));
        desktop
    }

    fn browser(&self, profile: String, cx: &mut Context<Self>) -> Entity<BrowserView> {
        let session = self.session.clone();
        let controls = self.browser_controls.clone();
        let browser = cx.new(|cx| BrowserView::with_profile(session, profile, controls, cx));
        cx.observe(&browser, |this, browser, cx| {
            let profile = browser.read(cx).binding().0.to_owned();
            this.finish_browser_binding(&profile, cx);
            cx.notify();
        })
        .detach();
        cx.subscribe(&browser, |this, browser, event, cx| match event {
            BrowserEvent::Profile(profile) if this.visible => {
                this.pause_surface(cx);
                let browser = this.browser(profile.clone(), cx);
                this.tabs.push(Tab {
                    focus: cx.focus_handle(),
                    pointer_focus: false,
                    kind: SidebarTab::Browser,
                    editor: None,
                    terminal: None,
                    browser: Some(browser),
                    command: None,
                    desktop: None,
                    close_requested: false,
                });
                this.active = Some(this.tabs.len() - 1);
                this.focus_on_render = true;
                this.sync_surface(cx);
            }
            BrowserEvent::Profile(_) => {}
            BrowserEvent::View(view)
                if this
                    .tabs
                    .iter()
                    .any(|tab| tab.browser.as_ref() == Some(&browser)) =>
            {
                this.sync_browser(view, cx);
            }
            BrowserEvent::View(_) => {}
            BrowserEvent::Closed => {
                if let Some(index) = this
                    .tabs
                    .iter()
                    .position(|tab| tab.browser.as_ref() == Some(&browser))
                {
                    let active = this.active == Some(index);
                    this.remove_tab(index, cx);
                    this.focus_on_render |= active && this.visible;
                } else {
                    this.stopping_tabs.retain(|_, tabs| {
                        tabs.retain(|tab| tab.browser.as_ref() != Some(&browser));
                        !tabs.is_empty()
                    });
                }
            }
            BrowserEvent::CloseRefused => {
                if this.visible {
                    if let Some(index) = this
                        .tabs
                        .iter()
                        .position(|tab| tab.browser.as_ref() == Some(&browser))
                    {
                        this.select(index, cx);
                    }
                }
            }
            BrowserEvent::Quote(text) => {
                if this
                    .active
                    .and_then(|index| this.tabs.get(index))
                    .and_then(|tab| tab.browser.as_ref())
                    == Some(&browser)
                {
                    cx.emit(SidebarEvent::Quote(text.clone()));
                }
            }
        })
        .detach();
        browser
    }

    fn browser_binding_pending(&self, profile: &str, cx: &gpui::App) -> bool {
        self.tabs
            .iter()
            .filter_map(|tab| tab.browser.as_ref())
            .any(|browser| browser.read(cx).binding_pending(profile))
    }

    fn finish_browser_binding(&mut self, profile: &str, cx: &mut Context<Self>) {
        if self.browser_deferred.contains_key(profile) && !self.browser_binding_pending(profile, cx)
        {
            if let Some(view) = self.browser_deferred.remove(profile) {
                self.sync_browser(&view, cx);
            }
        }
    }

    fn sync_browser(&mut self, view: &BrowserSessionView, cx: &mut Context<Self>) {
        let pending = self.browser_binding_pending(&view.profile, cx);
        let deferred = self.browser_deferred.remove(&view.profile);
        let view = deferred
            .as_ref()
            .filter(|saved| saved.session == view.session && saved.revision > view.revision)
            .unwrap_or(view);
        let previous = self
            .browser_seen
            .get(&view.profile)
            .filter(|(session, _, _)| *session == view.session);
        if previous.is_some_and(|(_, revision, _)| *revision > view.revision) {
            return;
        }
        let previous = previous.map(|(_, _, ids)| ids.clone());
        let selected = self
            .active
            .and_then(|index| self.tabs.get(index))
            .and_then(|tab| tab.browser.as_ref())
            .and_then(|browser| {
                let (profile, id) = browser.read(cx).binding();
                (profile == view.profile).then_some(id).flatten()
            });
        // The first view is a baseline, not permission to adopt another window's pages.
        if pending && previous.is_some() {
            self.browser_deferred
                .insert(view.profile.clone(), view.clone());
        }
        if let Some(seen) = &previous {
            if !pending {
                for remote in &view.tabs {
                    let bound =
                        self.tabs
                            .iter()
                            .filter_map(|tab| tab.browser.as_ref())
                            .any(|browser| {
                                browser.read(cx).binding()
                                    == (view.profile.as_str(), Some(remote.id))
                            });
                    if seen.contains(&remote.id) || bound {
                        continue;
                    }
                    let browser = self.browser(view.profile.clone(), cx);
                    browser.update(cx, |browser, cx| browser.bind(view.clone(), remote.id, cx));
                    self.tabs.push(Tab {
                        focus: cx.focus_handle(),
                        pointer_focus: false,
                        kind: SidebarTab::Browser,
                        browser: Some(browser),
                        editor: None,
                        terminal: None,
                        command: None,
                        desktop: None,
                        close_requested: false,
                    });
                    if self.visible && remote.opener.is_some() && remote.opener == selected {
                        self.select(self.tabs.len() - 1, cx);
                        self.focus_on_render = true;
                    }
                }
            }
        }
        if previous.is_none() || !pending {
            self.browser_seen.insert(
                view.profile.clone(),
                (
                    view.session,
                    view.revision,
                    view.tabs.iter().map(|tab| tab.id).collect(),
                ),
            );
        }
        for tab in &self.tabs {
            if let Some(browser) = &tab.browser {
                if browser.read(cx).binding().0 == view.profile {
                    browser.update(cx, |browser, cx| browser.apply_view(view.clone(), cx));
                }
            }
        }
        cx.notify();
    }

    pub(super) fn add_browser_selection(&self, window: &Window, cx: &mut Context<Self>) -> bool {
        self.active
            .and_then(|index| self.tabs.get(index))
            .and_then(|tab| tab.browser.as_ref())
            .is_some_and(|browser| {
                browser.update(cx, |browser, cx| browser.quote_with_shortcut(window, cx))
            })
    }

    pub(super) fn selection_for_chat(
        &self,
        window: &Window,
        cx: &gpui::App,
    ) -> Option<kanto_frontend_shared::conversations::chips::ChipKind> {
        let tab = self.tabs.get(self.active?)?;
        if let Some(editor) = &tab.editor {
            editor.read(cx).selection_for_chat(window, cx)
        } else {
            tab.terminal.as_ref()?.read(cx).selection_for_chat(window)
        }
    }

    pub(crate) fn contains_focus(&self, window: &Window, cx: &gpui::App) -> bool {
        self.focus.contains_focused(window, cx)
    }

    pub(crate) fn tab_command(
        &mut self,
        command: crate::navigation::Command,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::navigation::Command;
        match command {
            Command::NewTab => self.show_menu(window, cx),
            Command::CloseTab => {
                if let Some(index) = self.active {
                    self.close(index, cx);
                }
                self.focus_surface(window, cx);
            }
            Command::PreviousTab | Command::NextTab => {
                if !self.tabs.is_empty() {
                    let index = self.active.unwrap_or(0);
                    let step = if command == Command::PreviousTab {
                        self.tabs.len() - 1
                    } else {
                        1
                    };
                    self.select((index + step) % self.tabs.len(), cx);
                    self.focus_surface(window, cx);
                }
            }
            _ => {}
        }
    }

    pub(super) fn resume_browser(&self, cx: &mut Context<Self>) {
        if let Some(browser) = self
            .active
            .and_then(|index| self.tabs.get(index))
            .and_then(|tab| tab.browser.as_ref())
        {
            browser.update(cx, |view, cx| view.activate(cx));
        }
    }

    fn select(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.active != Some(index) {
            self.pause_surface(cx);
            self.active = Some(index);
        }
        self.menu = false;
        self.sync_surface(cx);
    }

    fn close(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(terminal) = self.tabs[index].terminal.clone() {
            if !terminal.read(cx).stopped() {
                self.tabs[index].close_requested = true;
                terminal.update(cx, |view, cx| view.stop(cx));
                return;
            }
        }
        if let Some(browser) = self.tabs[index].browser.clone() {
            if !browser.update(cx, |view, cx| view.close(cx)) {
                return;
            }
        }
        self.remove_tab(index, cx);
    }

    fn remove_tab(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.active == Some(index) {
            self.pause_surface(cx);
        }
        let tab = self.tabs.remove(index);
        let browser_profile = tab
            .browser
            .as_ref()
            .map(|browser| browser.read(cx).binding().0.to_owned());
        if let Some(editor) = &tab.editor {
            editor.update(cx, |view, cx| view.stop_terminal(cx));
            self.editors
                .entry((self.chat_id, self.folder.clone()))
                .or_default()
                .push(tab);
        } else if tab.kind == SidebarTab::Subagents {
            self.detail_read = None;
        }
        self.active = self.active.and_then(|active| {
            if self.tabs.is_empty() {
                None
            } else if index < active {
                Some(active - 1)
            } else {
                Some(active.min(self.tabs.len() - 1))
            }
        });
        self.sync_surface(cx);
        if let Some(profile) = browser_profile {
            self.finish_browser_binding(&profile, cx);
        }
    }

    fn refresh_subagents(&mut self, cx: &mut Context<Self>) {
        if !self.workers_wanted() {
            return;
        }
        let Some(chat) = self.chat_id else {
            self.subagents = Some(Vec::new());
            return;
        };
        if self.worker_read.is_some() {
            self.worker_read_pending = true;
            return;
        }
        let connection = self.session.connection.clone();
        self.worker_read = Some(cx.spawn(async move |this, cx| {
            let mut delay = Duration::from_secs(1);
            loop {
                let connection = connection.clone();
                let Ok(request) = this.update(cx, |_, cx| {
                    net::spawn(cx, async move {
                        connection.workers(chat).await.map(|tree| tree.workers)
                    })
                }) else {
                    return;
                };
                let result = request.await;
                let Ok(retry_delay) = this.update(cx, |sidebar, cx| {
                    if !apply_worker_read(&mut sidebar.subagents, result) {
                        return Some(delay);
                    }
                    sidebar.sync_worker_clock(cx);
                    cx.notify();
                    if std::mem::take(&mut sidebar.worker_read_pending) {
                        return Some(Duration::ZERO);
                    }
                    sidebar.worker_read = None;
                    None
                }) else {
                    return;
                };
                match retry_delay {
                    None => return,
                    Some(wait) if !wait.is_zero() => {
                        cx.background_executor().timer(wait).await;
                        delay = (delay * 2).min(Duration::from_secs(30));
                    }
                    Some(_) => delay = Duration::from_secs(1),
                }
            }
        }));
    }

    pub(super) fn workers_changed(&mut self, cx: &mut Context<Self>) {
        self.refresh_subagents(cx);
    }

    fn sync_worker_clock(&mut self, cx: &mut Context<Self>) {
        let ticking = self.subagents_visible()
            && self.detail.is_none()
            && self.workers().iter().any(|worker| {
                worker.parent_run_id.is_some()
                    && worker.created_at.is_some()
                    && worker.ended_at.is_none()
                    && worker.status.is_active()
            });
        if !ticking {
            self.worker_clock = None;
        } else if self.worker_clock.is_none() {
            self.worker_clock = Some(cx.spawn(async move |this, cx| loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }));
        }
    }

    pub(crate) fn stop_terminal(&self, cx: &mut Context<Self>) {
        for tab in &self.tabs {
            if let Some(terminal) = &tab.terminal {
                terminal.update(cx, |terminal, cx| terminal.stop(cx));
            }
            if let Some(editor) = &tab.editor {
                editor.update(cx, |editor, cx| editor.stop_terminal(cx));
            }
        }
    }

    pub(crate) fn drag_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if event.pressed_button != Some(MouseButton::Left) {
            self.drag = None;
            return;
        }
        if let Some((start, original)) = self.drag {
            self.width = Some(
                (original
                    + (start - f32::from(event.position.x))
                        / crate::settings::prefs::scale_factor())
                .clamp(360., self.max_width),
            );
            cx.notify();
        }
    }

    fn maximum_width(&self, window: &Window) -> f32 {
        (f32::from(window.viewport_size().width) / crate::settings::prefs::scale_factor()
            - crate::sidebar::SIDEBAR_WIDTH
            - 360.)
            .max(360.)
    }

    pub(crate) fn pane_width(&self, window: &Window) -> f32 {
        // The mock's 54% is of the inset content panel inside its 8px right margin and hairlines,
        // so a 1440px window gives a 599px pane, which shows the file tree only on request.
        let total = f32::from(window.viewport_size().width)
            / crate::settings::prefs::scale_factor()
            - crate::sidebar::SIDEBAR_WIDTH
            - 10.;
        self.width
            .unwrap_or(total * 0.54)
            .clamp(360., self.maximum_width(window))
    }

    pub(crate) fn end_drag(&mut self) {
        self.drag = None;
    }

    /// Why a kind can't open in this chat, in the words the picker shows in its row.
    fn unavailable(&self, kind: SidebarTab) -> Option<&'static str> {
        match kind {
            SidebarTab::Browser
            | SidebarTab::Command
            | SidebarTab::Chats
            | SidebarTab::Projects
            | SidebarTab::Activity => None,
            SidebarTab::Subagents => (!self.has_subagents()).then_some(NO_SUBAGENTS),
            SidebarTab::Desktop => self.chat_id.is_none().then_some(FIRST_MESSAGE),
            _ if self.folder.is_none() => Some("Pick a project first"),
            SidebarTab::Terminal if self.chat_id.is_none() => Some(FIRST_MESSAGE),
            _ => None,
        }
    }

    fn available(&self, kind: SidebarTab) -> bool {
        self.unavailable(kind).is_none()
    }

    /// Subagents is never an empty tab: it opens once the chat has started one.
    fn has_subagents(&self) -> bool {
        self.workers()
            .iter()
            .any(|worker| worker.parent_run_id.is_some())
    }

    fn picker(&self, theme: Theme, menu: bool, cx: &mut Context<Self>) -> AnyElement {
        let mut list = div().flex().flex_col().gap(px(0.)).text_size(px(11.7));
        if !menu {
            list = list.child(
                div()
                    .w_full()
                    .mb(px(9.))
                    .line_height(px(18.))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_center()
                    .child("New tab"),
            );
        }
        let kinds = self.kinds();
        let cursor = kinds.get(self.menu_cursor).copied();
        for (index, kind) in kinds.into_iter().enumerate() {
            let reason = self.unavailable(kind);
            let enabled = reason.is_none();
            let color = if enabled { theme.text } else { theme.muted };
            // The bot's lists follow the tools after a rule, as in the mock's new-tab list.
            if kind == SidebarTab::Chats {
                list = list.child(
                    div()
                        .flex_none()
                        .h(px(1.))
                        .mx(px(6.))
                        .my(px(4.))
                        .bg(theme.line),
                );
            }
            list = list.child(
                crate::motion::feedback(
                    div().id(SharedString::from(format!(
                        "surface-{}-{menu}",
                        kind.label()
                    ))),
                    if menu && cursor == Some(kind) {
                        theme.selected
                    } else {
                        gpui::transparent_black()
                    },
                    if enabled {
                        theme.hover
                    } else {
                        gpui::transparent_black()
                    },
                    if enabled {
                        theme.selected
                    } else {
                        gpui::transparent_black()
                    },
                    theme.motion,
                )
                .h(px(if menu { 30. } else { 32.4 }))
                .flex_none()
                .px(px(if menu { 8. } else { 9. }))
                .rounded(px(if menu { 6. } else { 8. }))
                .flex()
                .items_center()
                .gap(px(if menu { 10. } else { 9. }))
                .text_color(color)
                .when(!menu && enabled, |row| {
                    row.track_focus(&self.picker_focus[index])
                        .focus(move |s| s.border_color(theme.accent))
                })
                .when(menu && cursor == Some(kind), |row| row.bg(theme.selected))
                .when(menu && !enabled, |row| row.opacity(0.45))
                .child(icons::icon(kind.icon(), px(15.), color))
                .child(div().flex_1().child(kind.label()))
                .children(reason.map(|reason| {
                    // A kind that can't open says why in place of its key.
                    div()
                        .flex_none()
                        .ml(px(if menu { 12. } else { 0. }))
                        .text_size(px(10.8))
                        .text_color(theme.muted)
                        .child(reason)
                }))
                .when(enabled, |row| {
                    row.cursor_pointer()
                        .child(
                            div()
                                .text_size(px(if menu { 11. } else { 9. }))
                                .line_height(px(if menu { 18. } else { 14. }))
                                .text_color(theme.muted)
                                .min_w(px(18.))
                                .px(px(4.))
                                .py(px(if menu { 0. } else { 1. }))
                                .text_center()
                                .when(!menu, |key| {
                                    key.border_1().border_color(theme.line).rounded(px(5.))
                                })
                                .child(kind.key()),
                        )
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.open(kind, cx);
                            this.focus_surface(window, cx);
                        }))
                }),
            );
        }
        if menu {
            list.min_w(px(190.))
                .max_w(px(320.))
                .p(px(5.))
                .border_1()
                .border_color(theme.line)
                .rounded(px(10.))
                .bg(theme.raised)
                .into_any_element()
        } else {
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(list.w(px(288.)))
                .into_any_element()
        }
    }

    fn header(&self, theme: Theme, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let mut tabs = div()
            .id("surface-strip")
            .overflow_x_scroll()
            .flex_shrink()
            .min_w_0()
            .h_full()
            .flex()
            .items_end()
            .px(px(10.))
            .gap(px(2.));
        for (index, tab) in self.tabs.iter().enumerate() {
            let active = self.active == Some(index);
            let color = if active || (tab.focus.is_focused(window) && !tab.pointer_focus) {
                theme.text
            } else {
                theme.secondary
            };
            let icon = tab
                .browser
                .as_ref()
                .and_then(|browser| browser.read(cx).icon());
            // As in a browser, a loading page's tab turns its site icon into the spinner.
            let loading = tab
                .browser
                .as_ref()
                .is_some_and(|browser| browser.read(cx).loading());
            let title = tab
                .browser
                .as_ref()
                .map(|browser| browser.read(cx).title().to_owned())
                .unwrap_or_else(|| tab_title(&self.tabs[..index], tab.kind));
            let kind = tab.kind;
            let select = cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.select(index, cx);
                this.focus_surface(window, cx);
            });
            tabs = tabs.child(
                tab.feedback(index, active, theme, window)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.tabs[index].pointer_focus = true;
                            cx.notify();
                        }),
                    )
                    .cursor_pointer()
                    .foreground(color, theme.text, theme.text)
                    .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                        this.tabs[index].pointer_focus = false;
                        cx.notify();
                        if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                            this.select(index, cx);
                            this.focus_surface(window, cx);
                            cx.stop_propagation();
                        }
                    }))
                    .flex()
                    .flex_row()
                    .w(px(180.))
                    .flex_shrink()
                    .max_w(px(180.))
                    .min_w(px(80.))
                    .h(px(40.))
                    .items_center()
                    .rounded_t(px(10.))
                    .border_t_1()
                    .border_l_1()
                    .border_r_1()
                    .border_color(if active {
                        theme.line
                    } else {
                        gpui::transparent_black()
                    })
                    .colored_child(color, theme.text, theme.text, move |color| {
                        div()
                            .id(("surface-tab-main", index))
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .items_center()
                            .pl(px(11.))
                            .pb(px(8.))
                            .gap(px(8.))
                            .cursor_pointer()
                            .text_color(color)
                            .child(if loading {
                                div()
                                    .size(px(14.))
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(crate::workspace::status_running(
                                        theme,
                                        format!("browser-tab-{index}"),
                                    ))
                                    .into_any_element()
                            } else if let Some(icon) = icon {
                                gpui::img(icon)
                                    .size(px(14.))
                                    .flex_none()
                                    .object_fit(gpui::ObjectFit::Contain)
                                    .into_any_element()
                            } else {
                                icons::icon(kind.icon(), px(14.), color).into_any_element()
                            })
                            .child(div().single_line().child(title))
                            .on_click(select)
                            .into_any_element()
                    })
                    .child(
                        crate::motion::feedback(
                            div().id(("surface-close", index)),
                            gpui::transparent_black(),
                            theme.hover,
                            theme.hover,
                            theme.motion,
                        )
                        .foreground(theme.muted, theme.text, theme.text)
                        .when(!active, |close| {
                            close
                                .invisible()
                                .group_hover("workbench-tab", |s| s.visible())
                        })
                        .w(px(18.))
                        .h(px(18.))
                        .mb(px(8.))
                        .mr(px(7.))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .colored_child(theme.muted, theme.text, theme.text, move |color| {
                            icons::icon(icons::CLOSE, px(10.), color).into_any_element()
                        })
                        .on_click(cx.listener(
                            move |this, _: &ClickEvent, window, cx| {
                                this.close(index, cx);
                                this.focus_surface(window, cx);
                            },
                        )),
                    ),
            );
        }
        let plus = div()
            .id("surface-new")
            .track_focus(&self.new_focus)
            .focus(move |s| s.bg(theme.selected))
            .flex_none()
            .w(px(29.))
            .h(px(29.))
            .rounded(px(8.))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(move |s| s.bg(theme.hover))
            .child(icons::icon(icons::PLUS, px(14.), theme.secondary))
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                if this.menu {
                    this.dismiss_menu(window, cx);
                } else {
                    this.show_menu(window, cx);
                }
            }));
        let header = div()
            .relative()
            .flex_none()
            .h(px(47.))
            .flex()
            .items_center()
            .pr(px(42.))
            .text_size(px(10.8))
            .border_b_1()
            .border_color(theme.line)
            .children(self.faces(theme, cx))
            .child(tabs)
            // An empty panel lists the kinds itself, so + would only repeat them.
            .when(!self.tabs.is_empty(), |header| {
                header.child(crate::dropdown::floating(
                    plus,
                    self.menu.then(|| self.picker(theme, true, cx)),
                    crate::dropdown::Placement::Below { end: true },
                    px(6.),
                    cx.listener(|this, _, window, cx| {
                        this.dismiss_menu(window, cx);
                    }),
                ))
            });
        header.into_any_element()
    }

    pub(super) fn workers(&self) -> &[Worker] {
        self.subagents.as_deref().unwrap_or_default()
    }

    fn subagents_view(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        if let Some(detail) = &self.detail {
            return div()
                .size_full()
                .flex()
                .flex_col()
                .child(
                    div()
                        .id("subagent-back")
                        .h(px(34.))
                        .px(px(16.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .cursor_pointer()
                        .text_color(theme.secondary)
                        .child("← Subagents")
                        .child(self.detail_title.clone().unwrap_or_default())
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.detail = None;
                            this.detail_title = None;
                            this.detail_read = None;
                            this.sync_worker_clock(cx);
                            cx.notify();
                        })),
                )
                .child(div().flex_1().min_h_0().child(detail.clone()))
                .into_any_element();
        }
        let Some(workers) = &self.subagents else {
            return div().into_any_element();
        };
        let mut list = div()
            .id("subagents-list")
            .size_full()
            .overflow_y_scroll()
            .px(px(10.))
            .py(px(8.));
        let mut count = 0;
        for worker in workers
            .iter()
            .filter(|worker| worker.parent_run_id.is_some())
        {
            count += 1;
            let worker = worker.clone();
            let chat = worker.chat_id;
            let title = worker.name.clone();
            let phase =
                worker_phase(worker.status, worker.phase).unwrap_or_else(|| status(worker.status));
            let elapsed = worker.created_at.and_then(|start| {
                worker_elapsed(
                    start,
                    worker
                        .ended_at
                        .or_else(|| worker.status.is_active().then(unix_seconds)),
                )
            });
            // The state, then the time, side by side (the mock's row keeps the time at the end).
            let label = div()
                .flex()
                .gap(px(8.))
                .child(phase)
                .children(elapsed.map(|time| div().text_color(theme.muted).child(time)));
            list = list.child(
                crate::motion::feedback(
                    div().id(SharedString::from(format!("worker-{}", worker.run_id))),
                    gpui::transparent_black(),
                    theme.hover,
                    theme.hover,
                    false, // The mock changes row colour immediately.
                )
                .flex_none()
                .min_h(px(56.))
                .px(px(10.))
                .py(px(8.))
                .flex()
                .items_center()
                .gap(px(12.))
                .rounded(px(10.))
                .cursor_pointer()
                .child(div().flex_none().w(px(16.)).flex().justify_center().child(
                    crate::workspace::work_mark(
                        theme,
                        format!("worker-{}", worker.run_id),
                        work_end(worker.status),
                    ),
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .text_size(px(13.))
                                .text_color(theme.text)
                                .single_line()
                                .child(crate::avatar::agent::label(
                                    &worker.name,
                                    &worker.assignment,
                                )),
                        )
                        .children(worker.model_id.map(|model| {
                            div()
                                .text_size(px(11.))
                                .text_color(theme.muted)
                                .single_line()
                                .child(model)
                        })),
                )
                .child(
                    div()
                        .flex_none()
                        .text_size(px(12.))
                        .text_color(if worker.status == RunLifecycleState::Failed {
                            theme.danger
                        } else {
                            theme.muted
                        })
                        .child(label),
                )
                .child(icons::icon(icons::CHEVRON_RIGHT, px(13.), theme.muted))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.show_worker(chat, title.clone(), cx);
                })),
            );
        }
        if count == 0 {
            return note(NO_SUBAGENTS, theme);
        }
        list.into_any_element()
    }

    fn focus_surface(&self, window: &mut Window, cx: &mut Context<Self>) {
        let tab = self.active.and_then(|index| self.tabs.get(index));
        if let Some(browser) = tab.and_then(|tab| tab.browser.as_ref()) {
            browser.read(cx).focus_page(window, cx);
        } else if let Some(terminal) = tab.and_then(|tab| tab.terminal.as_ref()) {
            terminal.read(cx).focus(window);
        } else if let Some(editor) = tab.and_then(|tab| tab.editor.as_ref()) {
            editor.read(cx).focus(window);
        } else if let Some(command) = tab.and_then(|tab| tab.command.as_ref()) {
            command.read(cx).focus(window);
        } else if let Some(desktop) = tab.and_then(|tab| tab.desktop.as_ref()) {
            desktop.read(cx).focus(window);
        } else if tab.is_none() {
            window.focus(&self.picker_focus[0]);
        } else {
            window.focus(&self.focus);
        }
    }

    pub(crate) fn shortcut(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = &event.keystroke;
        if key.modifiers.control && !key.modifiers.alt && !key.modifiers.platform {
            match key.key.as_str() {
                "t" if !key.modifiers.shift => {
                    self.show_menu(window, cx);
                }
                "w" => {
                    if let Some(index) = self.active {
                        self.close(index, cx);
                    }
                    self.focus_surface(window, cx);
                }
                "tab" | "pageup" | "pagedown" => {
                    if !self.tabs.is_empty() {
                        let backward = key.modifiers.shift || key.key == "pageup";
                        let index = self.active.unwrap_or(0);
                        let next = if backward {
                            (index + self.tabs.len() - 1) % self.tabs.len()
                        } else {
                            (index + 1) % self.tabs.len()
                        };
                        self.select(next, cx);
                        self.focus_surface(window, cx);
                    }
                }
                "`" | "backquote" => {
                    if self.folder.is_none() || self.chat_id.is_none() {
                        return false;
                    }
                    if !key.modifiers.shift {
                        if let Some(index) = self
                            .tabs
                            .iter()
                            .rposition(|tab| tab.kind == SidebarTab::Terminal)
                        {
                            self.select(index, cx);
                        } else {
                            self.open(SidebarTab::Terminal, cx);
                        }
                    } else {
                        self.open(SidebarTab::Terminal, cx);
                    }
                    self.focus_surface(window, cx);
                }
                _ => return false,
            }
            cx.notify();
            return true;
        }
        false
    }

    pub(super) fn key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = &event.keystroke;
        if key.key == "escape" {
            if self.menu {
                self.dismiss_menu(window, cx);
            } else {
                cx.emit(SidebarEvent::Close);
            }
            cx.notify();
            cx.stop_propagation();
        } else if self.menu
            && matches!(
                key.key.as_str(),
                "down" | "up" | "j" | "k" | "enter" | "space" | "tab"
            )
        {
            if key.key == "tab" {
                self.dismiss_menu(window, cx);
                cx.stop_propagation();
                return;
            }
            let kinds = self.kinds();
            if matches!(key.key.as_str(), "enter" | "space") {
                if let Some(kind) = kinds.get(self.menu_cursor).copied() {
                    self.open(kind, cx);
                }
                self.focus_surface(window, cx);
            } else {
                let step = if matches!(key.key.as_str(), "up" | "k") {
                    kinds.len() - 1
                } else {
                    1
                };
                loop {
                    self.menu_cursor = (self.menu_cursor + step) % kinds.len();
                    if self.available(kinds[self.menu_cursor]) {
                        break;
                    }
                }
                cx.notify();
            }
            cx.stop_propagation();
        } else if !self.menu && key.key == "tab" {
            let mut stops = vec![self.separator_focus.clone()];
            if self.place_bots.len() > 1 && self.who.is_some() {
                stops.push(self.who_focus.clone());
            }
            if self.active.is_some() {
                stops.push(self.focus.clone());
            }
            stops.extend(self.tabs.iter().map(|tab| tab.focus.clone()));
            if !self.tabs.is_empty() {
                stops.push(self.new_focus.clone());
            }
            if self.active.is_none() {
                stops.extend(self.kinds().iter().enumerate().filter_map(|(i, kind)| {
                    self.available(*kind).then(|| self.picker_focus[i].clone())
                }));
            }
            if let Some(index) = stops.iter().position(|focus| focus.is_focused(window)) {
                let next = if key.modifiers.shift {
                    (index + stops.len() - 1) % stops.len()
                } else {
                    (index + 1) % stops.len()
                };
                for tab in &mut self.tabs {
                    if tab.focus == stops[next] {
                        tab.pointer_focus = false;
                    }
                }
                window.focus(&stops[next]);
                cx.notify();
                cx.stop_propagation();
            }
        } else if !self.menu && matches!(key.key.as_str(), "enter" | "space") {
            if self.new_focus.is_focused(window) {
                self.show_menu(window, cx);
            } else if self.active.is_none() {
                let kinds = self.kinds();
                if let Some(kind) = self
                    .picker_focus
                    .iter()
                    .position(|f| f.is_focused(window))
                    .and_then(|index| kinds.get(index).copied())
                {
                    self.open(kind, cx);
                    self.focus_surface(window, cx);
                }
            } else {
                self.focus_surface(window, cx);
            }
            cx.stop_propagation();
        } else if !self.menu
            && !self.tabs.is_empty()
            && matches!(
                key.key.as_str(),
                "left" | "right" | "home" | "end" | "delete"
            )
        {
            let active = self.active.unwrap_or(0);
            match key.key.as_str() {
                "delete" => self.close(active, cx),
                "home" => self.select(0, cx),
                "end" => self.select(self.tabs.len() - 1, cx),
                "left" => self.select((active + self.tabs.len() - 1) % self.tabs.len(), cx),
                "right" => self.select((active + 1) % self.tabs.len(), cx),
                _ => {}
            }
        } else if self.active.is_none() || self.menu {
            if !key.modifiers.control && !key.modifiers.alt && !key.modifiers.platform {
                let kind = match key.key.as_str() {
                    "b" => Some(SidebarTab::Browser),
                    "t" => Some(SidebarTab::Terminal),
                    "e" => Some(SidebarTab::Editor),
                    "d" => Some(SidebarTab::Desktop),
                    "s" => Some(SidebarTab::Subagents),
                    _ => None,
                };
                if let Some(kind) = kind {
                    if self.available(kind) {
                        self.open(kind, cx);
                        self.focus_surface(window, cx);
                        cx.stop_propagation();
                    }
                }
            }
        }
    }
}

impl Render for ChatSidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        let width = self.pane_width(window);
        let max = self.maximum_width(window);
        self.max_width = max;
        if self.focus_on_render {
            self.focus_on_render = false;
            self.focus_surface(window, cx);
        }
        let body = match self.active.and_then(|index| self.tabs.get(index)) {
            None => self.picker(theme, false, cx),
            Some(tab) if tab.kind.place().is_some() => {
                let kind = tab.kind;
                self.place_list(kind, theme, cx)
            }
            Some(Tab {
                kind: SidebarTab::Browser,
                browser: Some(browser),
                ..
            }) => browser.clone().into_any_element(),
            Some(Tab {
                kind: SidebarTab::Editor,
                editor: Some(editor),
                ..
            }) => editor.clone().into_any_element(),
            Some(Tab {
                kind: SidebarTab::Terminal,
                terminal: Some(terminal),
                ..
            }) => terminal.clone().into_any_element(),
            Some(Tab {
                kind: SidebarTab::Subagents,
                ..
            }) => self.subagents_view(theme, cx),
            Some(Tab {
                kind: SidebarTab::Command,
                command: Some(command),
                ..
            }) => command.clone().into_any_element(),
            Some(Tab {
                kind: SidebarTab::Desktop,
                desktop: Some(desktop),
                ..
            }) => desktop.clone().into_any_element(),
            _ => note("Send a message first to open this surface.", theme),
        };
        let separator = div()
            .id("workspace-separator")
            .track_focus(&self.separator_focus)
            .absolute()
            .left(px(-5.))
            .top_0()
            .bottom_0()
            .w(px(10.))
            .cursor(CursorStyle::ResizeLeftRight)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, _| {
                    this.drag = Some((f32::from(event.position.x), width));
                    window.focus(&this.separator_focus);
                }),
            )
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                let step = if event.keystroke.modifiers.shift {
                    48.
                } else {
                    16.
                };
                let next = match event.keystroke.key.as_str() {
                    "left" => width + step,
                    "right" => width - step,
                    "home" => 360.,
                    "end" => max,
                    "escape" => {
                        if let Some((_, original)) = this.drag.take() {
                            this.width = Some(original);
                        } else {
                            cx.emit(SidebarEvent::Close);
                        }
                        cx.notify();
                        return;
                    }
                    "enter" => {
                        cx.emit(SidebarEvent::Close);
                        return;
                    }
                    _ => return,
                };
                this.width = Some(next.clamp(360., max));
                cx.notify();
            }));
        div()
            .id("chat-workspace")
            .track_focus(&self.focus)
            .key_context("ChatWorkspace")
            .relative()
            .w(px(width))
            .h_full()
            .flex()
            .flex_col()
            .text_color(theme.text)
            .text_size(px(13.))
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "tab" && this.separator_focus.is_focused(window) {
                    this.key(event, window, cx);
                } else if this.shortcut(event, window, cx) {
                    cx.stop_propagation();
                }
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if this.focus.is_focused(window)
                    || this.new_focus.is_focused(window)
                    || this.who_focus.is_focused(window)
                    || this.tabs.iter().any(|tab| tab.focus.is_focused(window))
                    || this
                        .picker_focus
                        .iter()
                        .any(|focus| focus.is_focused(window))
                {
                    this.key(event, window, cx);
                }
            }))
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                this.drag_move(event, cx);
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, _| {
                    this.drag = None;
                }),
            )
            .child(self.header(theme, window, cx))
            .child(div().flex_1().min_h_0().flex().flex_col().child(body))
            .child(separator)
    }
}

/// The mock's face ring: a 1.5px line around the face, drawn as a shadow so the face keeps its
/// size.
fn ring(color: gpui::Hsla) -> Vec<gpui::BoxShadow> {
    vec![gpui::BoxShadow {
        color,
        offset: gpui::point(px(0.), px(0.)),
        blur_radius: px(0.),
        spread_radius: px(1.5),
    }]
}

/// A tab's name: its kind's, with a number from the second terminal on (Terminal, Terminal 2).
fn tab_title(before: &[Tab], kind: SidebarTab) -> String {
    let earlier = before
        .iter()
        .filter(|tab| tab.kind == SidebarTab::Terminal)
        .count();
    if kind == SidebarTab::Terminal && earlier > 0 {
        format!("Terminal {}", earlier + 1)
    } else {
        kind.label().to_owned()
    }
}

fn note(text: &'static str, theme: Theme) -> AnyElement {
    div()
        .p(px(16.))
        .text_size(px(13.))
        .text_color(theme.muted)
        .child(text)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Keystroke, TestAppContext};
    use kanto_client::http::HttpConnection;

    fn key(value: &str) -> KeyDownEvent {
        KeyDownEvent {
            keystroke: Keystroke::parse(value).unwrap(),
            is_held: false,
        }
    }

    fn sidebar(_: &mut Window, cx: &mut Context<ChatSidebar>) -> ChatSidebar {
        ChatSidebar::new(
            Session {
                machine: None,
                connection: HttpConnection::new("http://localhost:9", "test-token")
                    .unwrap()
                    .into(),
                runtime_id: "test-runtime".into(),
            },
            cx,
        )
    }

    fn worker(parent: Option<&str>) -> Worker {
        Worker {
            run_id: "run".into(),
            root_run_id: parent.unwrap_or("run").into(),
            chat_id: 2,
            parent_run_id: parent.map(str::to_owned),
            depth: i64::from(parent.is_some()),
            agent_id: None,
            name: "Reviewer".into(),
            bot_id: None,
            provider_id: None,
            model_id: None,
            status: RunLifecycleState::Running,
            phase: RunPhase::Provider,
            created_at: None,
            started_at: None,
            ended_at: None,
            assignment: "Review the diff".into(),
            assignment_truncated: false,
            error: None,
        }
    }

    #[gpui::test]
    fn picker_says_why_a_kind_cannot_open(cx: &mut TestAppContext) {
        let window = cx.add_window(sidebar);
        window
            .update(cx, |sidebar, _, _| {
                let why =
                    |sidebar: &ChatSidebar| SidebarTab::ALL.map(|kind| sidebar.unavailable(kind));
                let project = Some("Pick a project first");
                let none = Some("No subagents in this chat");
                let first = Some("Starts after your first message");
                assert_eq!(why(sidebar), [None, project, project, first, none]);
                sidebar.folder = Some("project".into());
                assert_eq!(why(sidebar), [None, first, None, first, none]);
                sidebar.chat_id = Some(1);
                sidebar.subagents = Some(vec![worker(None)]);
                assert_eq!(why(sidebar), [None, None, None, None, none]);
                sidebar.subagents = Some(vec![worker(None), worker(Some("root"))]);
                assert_eq!(why(sidebar), [None; 5]);
            })
            .unwrap();
    }

    #[gpui::test]
    fn picker_traversal_skips_kinds_that_cannot_open(cx: &mut TestAppContext) {
        let window = cx.add_window(sidebar);
        window
            .update(cx, |sidebar, window, cx| {
                sidebar.folder = Some("project".into());
                sidebar.focus_surface(window, cx);
                assert!(sidebar.picker_focus[0].is_focused(window));
                sidebar.key(&key("tab"), window, cx);
                assert!(sidebar.picker_focus[2].is_focused(window));
                sidebar.key(&key("tab"), window, cx);
                assert!(sidebar.separator_focus.is_focused(window));
                sidebar.key(&key("shift-tab"), window, cx);
                assert!(sidebar.picker_focus[2].is_focused(window));
                // With no tabs there is no + menu: the shortcut goes to the panel's own list.
                sidebar.tab_command(crate::navigation::Command::NewTab, window, cx);
                assert!(!sidebar.menu);
                assert!(sidebar.picker_focus[0].is_focused(window));
            })
            .unwrap();
    }

    #[gpui::test]
    fn menu_cursor_skips_kinds_that_cannot_open_and_escape_restores_focus(cx: &mut TestAppContext) {
        static RUNTIME: std::sync::LazyLock<tokio::runtime::Runtime> =
            std::sync::LazyLock::new(|| tokio::runtime::Runtime::new().unwrap());
        cx.update(|cx| cx.set_global(crate::net::Runtime(RUNTIME.handle().clone())));
        let (sidebar, cx) = cx.add_window_view(sidebar);
        sidebar.update_in(cx, |sidebar, window, cx| {
            sidebar.folder = Some("project".into());
            sidebar.open(SidebarTab::Browser, cx);
            window.focus(&sidebar.new_focus);
            sidebar.show_menu(window, cx);
            assert!(sidebar.menu);
            sidebar.key(&key("down"), window, cx);
            assert_eq!(SidebarTab::ALL[sidebar.menu_cursor], SidebarTab::Editor);
            sidebar.key(&key("up"), window, cx);
            assert_eq!(SidebarTab::ALL[sidebar.menu_cursor], SidebarTab::Browser);
            sidebar.key(&key("escape"), window, cx);
            assert!(!sidebar.menu);
            assert!(sidebar.new_focus.is_focused(window));
        });
    }

    #[gpui::test]
    fn a_bot_chat_offers_its_place_lists_once_each(cx: &mut TestAppContext) {
        static RUNTIME: std::sync::LazyLock<tokio::runtime::Runtime> =
            std::sync::LazyLock::new(|| tokio::runtime::Runtime::new().unwrap());
        cx.update(|cx| cx.set_global(crate::net::Runtime(RUNTIME.handle().clone())));
        let window = cx.add_window(sidebar);
        window
            .update(cx, |sidebar, _, cx| {
                assert_eq!(sidebar.kinds(), SidebarTab::ALL);
                sidebar.place_bots = vec!["scout".into()];
                let kinds = sidebar.kinds();
                assert_eq!(kinds[SidebarTab::ALL.len()..], SidebarTab::PLACES);
                assert!(SidebarTab::PLACES
                    .iter()
                    .all(|kind| sidebar.available(*kind)));
                sidebar.open(SidebarTab::Chats, cx);
                sidebar.open(SidebarTab::Activity, cx);
                sidebar.open(SidebarTab::Chats, cx);
                let open: Vec<_> = sidebar.tabs.iter().map(|tab| tab.kind).collect();
                assert_eq!(open, [SidebarTab::Chats, SidebarTab::Activity]);
                assert_eq!(sidebar.selected(), Some(SidebarTab::Chats));
                // With its place gone, the tabs would show nothing.
                sidebar.drop_place_tabs(cx);
                assert!(sidebar.tabs.is_empty());
            })
            .unwrap();
    }

    #[gpui::test]
    fn desktop_has_one_tab_that_picking_again_goes_to(cx: &mut TestAppContext) {
        static RUNTIME: std::sync::LazyLock<tokio::runtime::Runtime> =
            std::sync::LazyLock::new(|| tokio::runtime::Runtime::new().unwrap());
        cx.update(|cx| cx.set_global(crate::net::Runtime(RUNTIME.handle().clone())));
        let (sidebar, cx) = cx.add_window_view(sidebar);
        sidebar.update_in(cx, |sidebar, _, cx| {
            sidebar.chat_id = Some(1);
            sidebar.open(SidebarTab::Desktop, cx);
            sidebar.open(SidebarTab::Browser, cx);
            sidebar.open(SidebarTab::Desktop, cx);
            let kinds: Vec<_> = sidebar.tabs.iter().map(|tab| tab.kind).collect();
            assert_eq!(kinds, [SidebarTab::Desktop, SidebarTab::Browser]);
            assert_eq!(sidebar.active, Some(0));
            assert!(sidebar.tabs[0].desktop.is_some());
            assert_eq!(
                tab_title(&sidebar.tabs[..0], SidebarTab::Desktop),
                "Desktop"
            );
        });
    }

    #[gpui::test]
    fn tab_traversal_reaches_each_workbench_tab_in_both_directions(cx: &mut TestAppContext) {
        static RUNTIME: std::sync::LazyLock<tokio::runtime::Runtime> =
            std::sync::LazyLock::new(|| tokio::runtime::Runtime::new().unwrap());
        cx.update(|cx| cx.set_global(crate::net::Runtime(RUNTIME.handle().clone())));
        let (sidebar, cx) = cx.add_window_view(sidebar);
        sidebar.update_in(cx, |sidebar, _, cx| {
            sidebar.open(SidebarTab::Browser, cx);
            sidebar.open(SidebarTab::Browser, cx);
        });
        cx.run_until_parked();
        sidebar.update_in(cx, |sidebar, window, _| {
            window.focus(&sidebar.new_focus);
        });
        for (keys, index) in [("shift-tab", 1), ("shift-tab", 0), ("tab", 1)] {
            cx.simulate_keystrokes(keys);
            sidebar.update_in(cx, |sidebar, window, _| {
                assert!(sidebar.tabs[index].focus.is_focused(window));
                assert!(!sidebar.tabs[index].pointer_focus);
            });
        }
        cx.simulate_keystrokes("tab");
        sidebar.update_in(cx, |sidebar, window, _| {
            assert!(sidebar.new_focus.is_focused(window))
        });
    }

    #[gpui::test]
    fn active_tab_keeps_selected_fill_for_pointer_but_not_keyboard_focus(cx: &mut TestAppContext) {
        static RUNTIME: std::sync::LazyLock<tokio::runtime::Runtime> =
            std::sync::LazyLock::new(|| tokio::runtime::Runtime::new().unwrap());
        cx.update(|cx| cx.set_global(crate::net::Runtime(RUNTIME.handle().clone())));
        let window = cx.add_window(sidebar);
        window
            .update(cx, |sidebar, window, cx| {
                sidebar.open(SidebarTab::Browser, cx);
                let theme = Theme::for_appearance(window.appearance());
                let tab = &mut sidebar.tabs[0];
                let button = tab.feedback(0, true, theme, window);
                assert_eq!(button.background_target(true, false, false), theme.selected);
                assert_eq!(button.background_target(true, true, false), theme.selected);
                window.focus(&tab.focus);
                assert_eq!(
                    tab.feedback(0, true, theme, window)
                        .background_target(false, false, true),
                    theme.hover
                );
                tab.pointer_focus = true;
                assert_eq!(
                    tab.feedback(0, true, theme, window)
                        .background_target(true, true, false),
                    theme.selected
                );
            })
            .unwrap();
    }

    #[gpui::test]
    fn closing_the_last_surface_returns_to_the_picker(cx: &mut TestAppContext) {
        let window = cx.add_window(sidebar);
        window
            .update(cx, |sidebar, window, cx| {
                sidebar.open(SidebarTab::Browser, cx);
                sidebar.focus_surface(window, cx);
                assert_eq!(sidebar.selected(), Some(SidebarTab::Browser));
                assert!(sidebar.shortcut(&key("ctrl-w"), window, cx));
                assert_eq!(sidebar.selected(), None);
                assert!(sidebar.picker_focus[0].is_focused(window));
                sidebar.request_focus();
                assert!(sidebar.focus_on_render);
            })
            .unwrap();
    }
}

pub(super) fn unix_seconds() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

pub(super) fn worker_elapsed(start: i64, end: Option<i64>) -> Option<String> {
    let seconds = end?.saturating_sub(start);
    if seconds <= 0 {
        return None;
    }
    Some(if seconds >= 3600 {
        format!(
            "{}:{:02}:{:02}",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60
        )
    } else {
        format!("{}:{:02}", seconds / 60, seconds % 60)
    })
}

fn apply_worker_read<T, E>(rows: &mut Option<Vec<T>>, read: Result<Vec<T>, E>) -> bool {
    if let Ok(workers) = read {
        *rows = Some(workers);
        true
    } else {
        false
    }
}

fn worker_phase(status: RunLifecycleState, phase: RunPhase) -> Option<&'static str> {
    if !status.is_active() {
        return None;
    }
    if status == RunLifecycleState::Cancelling {
        return Some("Running");
    }
    match phase {
        RunPhase::Queued => Some("Queued"),
        RunPhase::Provider
        | RunPhase::Tool
        | RunPhase::Checks
        | RunPhase::Compaction
        | RunPhase::Settling
        | RunPhase::Cancelling => Some("Running"),
        RunPhase::Terminal => None,
    }
}

/// How a worker's run ended; `None` while it is still going.
fn work_end(state: RunLifecycleState) -> Option<crate::workspace::WorkEnd> {
    use crate::workspace::WorkEnd;
    match state {
        RunLifecycleState::Queued | RunLifecycleState::Running | RunLifecycleState::Cancelling => {
            None
        }
        RunLifecycleState::Completed => Some(WorkEnd::Done),
        RunLifecycleState::Failed => Some(WorkEnd::Failed),
        RunLifecycleState::Cancelled | RunLifecycleState::Interrupted => Some(WorkEnd::Stopped),
    }
}

fn status(state: RunLifecycleState) -> &'static str {
    match state {
        RunLifecycleState::Queued => "Queued",
        RunLifecycleState::Running => "Running",
        RunLifecycleState::Cancelling => "Running",
        RunLifecycleState::Completed => "Done",
        RunLifecycleState::Cancelled => "Stopped",
        RunLifecycleState::Failed => "Failed",
        RunLifecycleState::Interrupted => "Interrupted",
    }
}

#[cfg(test)]
mod worker_tests {
    use super::*;

    #[test]
    fn an_unsuccessful_worker_read_keeps_the_last_rows_until_the_retry() {
        let mut rows = Some(vec!["Atlas"]);
        assert!(!apply_worker_read(&mut rows, Err("read refused")));
        assert_eq!(rows, Some(vec!["Atlas"]));
        assert!(apply_worker_read(
            &mut rows,
            Ok::<_, ()>(vec!["Atlas", "Sol"])
        ));
        assert_eq!(rows, Some(vec!["Atlas", "Sol"]));
    }

    #[test]
    fn worker_elapsed_omits_unknown_time_and_keeps_known_time() {
        assert_eq!(worker_elapsed(42, None), None);
        assert_eq!(worker_elapsed(42, Some(42)), None);
        assert_eq!(worker_elapsed(42, Some(108)).as_deref(), Some("1:06"));
    }

    #[test]
    fn worker_phases_are_plain_and_finished_workers_only_show_the_result() {
        let phases = RunPhase::ALL.map(|phase| worker_phase(RunLifecycleState::Running, phase));
        assert_eq!(
            phases,
            [
                Some("Queued"),
                Some("Running"),
                Some("Running"),
                Some("Running"),
                Some("Running"),
                Some("Running"),
                Some("Running"),
                None
            ]
        );
        assert_eq!(
            worker_phase(RunLifecycleState::Cancelling, RunPhase::Tool),
            Some("Running")
        );
        assert_eq!(
            worker_phase(RunLifecycleState::Completed, RunPhase::Settling),
            None
        );
        assert_eq!(status(RunLifecycleState::Completed), "Done");
    }
}
