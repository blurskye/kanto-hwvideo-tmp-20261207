//! The sidebar, as the mock's crisp desktop sidebar: New chat, Search and Scheduled; the
//! Bots | Projects | Chats switcher with its sliding panes; and the footer with the machine
//! switcher, Dashboard (with how many things need you), Usage and Settings. Lists are read on open, when
//! the view changes, and when the machine's event stream says a run started or ended.

mod project;
use project::ProjectAdd;

use crate::live::{Live, LiveEvent, MachineKey};
use crate::settings::layout::{danger_button, outline_button};
use crate::single_line::SingleLine;
use crate::theme::{px, RADIUS};
use crate::{avatar, dropdown, icons, net, session::Session, theme::Theme};
use gpui::{
    div, hsla, point, prelude::*, AnyElement, BoxShadow, ClickEvent, Context, Entity, EventEmitter,
    FocusHandle, Focusable, FontWeight, IntoElement, ListAlignment, ListState, Render,
    SharedString, Subscription, Task, Window,
};
use kanto_client::bots::BotConnection;
use kanto_client::connection::ClientError;
use kanto_client::conversations::ConversationConnection;
use kanto_client::native::NativeConnection;
use kanto_contracts::bots::{Bot, BotBelongings};
use kanto_contracts::conversations::browse::{
    ChatCursor, ChatGroup, ChatPage, ChatPageRequest, ChatPlacement,
};
use kanto_contracts::conversations::sessions::{StoredChatSummary, StoredProject};
use kanto_contracts::conversations::transcript::{
    MessageSender, TranscriptEntry, TranscriptRequest, PAGE_SIZE,
};
use kanto_frontend_shared::commands::shortcuts::ShortcutAction;
use kanto_frontend_shared::presentation::{
    relative_time::{parse_timestamp, relative_time},
    row_status::RowStatus,
};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    rc::Rc,
    time::Duration,
};

/// Width of the sidebar column, which the workspace places.
pub const SIDEBAR_WIDTH: f32 = crate::theme::RAIL;
/// The aside's padding: 16px top, 12px at the sides, 8px bottom.
const PAD_LEFT: f32 = 12.;
const PAD_RIGHT: f32 = 12.;
/// The width the rows share inside the aside's padding.
const CONTENT: f32 = SIDEBAR_WIDTH - PAD_LEFT - PAD_RIGHT;
/// Sidebar rows only (`--sb-row`, `--sb-text`, `--sb-pad`); menus keep the shared 28px row.
const ROW: f32 = 32.;
const ROW_GAP: f32 = 1.;
/// Project tree leaves: row height, rail x, and the elbow drawn from each leaf's top.
const TREE_LEAF: f32 = 32.;
const TREE_RAIL_X: f32 = 18.;
/// Where a leaf row starts: 12px right of the rail.
const TREE_INDENT: f32 = 30.;
const TREE_ELBOW_HEIGHT: f32 = 16.;
const TREE_ELBOW_RADIUS: f32 = 7.;
const TEXT: f32 = 14.;
const ROW_PAD: f32 = 10.;
/// The relative times move on this clock. It reads nothing from the machine.
const CLOCK: Duration = Duration::from_secs(30);
/// How many of a project's newest chats sit under it.
const PROJECT_LEAVES: usize = 3;
// The extra row is a sentinel for Show all, not part of the visible tree.
const PREVIEW: u16 = 4;
const CHAT_PAGE: u16 = 100;
/// Leave most of the paired transport's unary slots free for user actions.
const PREVIEW_READS: usize = 4;

/// The three views the switcher slides between.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Mode {
    Bots,
    #[default]
    Projects,
    Chats,
}

impl Mode {
    const ALL: [Mode; 3] = [Mode::Bots, Mode::Projects, Mode::Chats];

    fn tab_key(self, key: &str) -> Option<Self> {
        let at = self.index() as usize;
        Some(match key {
            "right" => Self::ALL[(at + 1).min(Self::ALL.len() - 1)],
            "left" => Self::ALL[at.saturating_sub(1)],
            "home" => Self::Bots,
            "end" => Self::Chats,
            "enter" | "space" => self,
            _ => return None,
        })
    }

    fn label(self) -> &'static str {
        match self {
            Mode::Bots => "Bots",
            Mode::Projects => "Projects",
            Mode::Chats => "Chats",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Mode::Bots => icons::KIT_BOT,
            Mode::Projects => icons::SB_FOLDER,
            Mode::Chats => icons::MESSAGE_SQUARE,
        }
    }

    fn index(self) -> f32 {
        match self {
            Mode::Bots => 0.,
            Mode::Projects => 1.,
            Mode::Chats => 2.,
        }
    }
}

/// Where a chat row sits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Place {
    /// One of a project's newest chats, under its name in the overview.
    ProjectPreview,
    /// The Chats tab: chats outside any project.
    Chats,
}

impl Place {
    fn nested(self) -> bool {
        self == Place::ProjectPreview
    }

    fn key(self) -> &'static str {
        match self {
            Place::ProjectPreview => "preview",
            Place::Chats => "chats",
        }
    }
}

fn move_plan(page: &ChatPage, chat_id: i64, down: bool) -> Option<ChatPlacement> {
    let index = page.chats.iter().position(|chat| chat.id == chat_id)?;
    let next = if down {
        index.checked_add(1)?
    } else {
        index.checked_sub(1)?
    };
    Some(ChatPlacement {
        chat_id,
        anchor_id: page.chats.get(next)?.id,
        after: down,
        revision: page.revision,
    })
}

/// A chat the Chats tab lists: one outside any project that is not a bot's. Project chats sit
/// under their project, bot chats in the Bots tab.
fn loose(chat: &StoredChatSummary) -> bool {
    chat.project_id.is_none() && chat.bot_ids.is_empty()
}

/// The label a chat shows in lists: its title, or a placeholder when it has none.
pub fn display_title(title: &str) -> String {
    if title.trim().is_empty() {
        "Untitled chat".to_owned()
    } else {
        title.to_owned()
    }
}

/// Collapse whitespace without altering literal punctuation.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The newest message you or a bot wrote, ignoring tools, thinking and errors: the bot that
/// wrote it (`None` when you did) and its words on one line.
fn last_said(entries: &[TranscriptEntry]) -> Option<(Option<String>, String)> {
    entries
        .iter()
        .rev()
        .map(|entry| &entry.message)
        .filter(|message| matches!(message.role.as_str(), "user" | "assistant"))
        .map(|message| {
            let by =
                (message.role == "assistant").then(|| message.bot_id.clone().unwrap_or_default());
            (by, one_line(&message.content))
        })
        .find(|(_, text)| !text.is_empty())
}

/// The first sentence of a line (the mock's `previewLine`): up to the first `.`, `!` or `?`
/// that ends a word. A line with none reads whole.
fn first_sentence(text: &str) -> &str {
    for (index, mark) in text.char_indices().skip(1) {
        if matches!(mark, '.' | '!' | '?') {
            let end = index + mark.len_utf8();
            if text[end..].chars().next().is_none_or(char::is_whitespace) {
                return &text[..end];
            }
        }
    }
    text
}

/// When you last wrote in a chat, by its newest page (the mock's `lastAsked`): your newest
/// message's time. A prompt a schedule sent isn't yours.
fn last_asked(entries: &[TranscriptEntry]) -> Option<i64> {
    entries
        .iter()
        .rev()
        .map(|entry| &entry.message)
        .filter(|message| message.role == "user")
        .filter(|message| !matches!(message.sender, Some(MessageSender::Schedule { .. })))
        .find_map(|message| message.created_at)
}

/// A bot or group row's last words: the first sentence of what was said last. A group names
/// who said it ("Orion: Will do.", "You: …"), as the mock's `chatLatest` does.
fn row_preview(
    entries: &[TranscriptEntry],
    names: &HashMap<String, String>,
    group: bool,
) -> String {
    let Some((by, text)) = last_said(entries) else {
        return String::new();
    };
    let text = first_sentence(&text);
    let speaker = match by {
        None => Some("You"),
        Some(bot) => names.get(&bot).map(String::as_str),
    };
    match speaker.filter(|_| group) {
        Some(speaker) => format!("{speaker}: {text}"),
        None => text.to_owned(),
    }
}

/// What a bot row's unread pill says: the count, capped at 99+.
fn unread_label(count: u32) -> String {
    if count > 99 {
        "99+".to_owned()
    } else {
        count.to_string()
    }
}

/// The unread count at the end of a bot row's second line, in the accent colour. It fades in
/// whenever its number changes; reduced motion shows it plainly.
fn unread_pill(row: &SharedString, count: u32, theme: Theme) -> AnyElement {
    let label = unread_label(count);
    crate::motion::fade(
        SharedString::from(format!("{row}-unread-{label}")),
        crate::motion::SLOW,
        div()
            .flex_none()
            .h(px(18.))
            .min_w(px(18.))
            .px(px(5.))
            .ml(px(6.))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme.accent)
            .text_color(gpui::white())
            .text_size(px(11.))
            .line_height(px(18.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(label),
    )
}

/// A bot row's second line: what it is running ("Running · Morning price check", "Queued · …"
/// while that run waits to start), else the last thing said in its chat.
fn bot_detail(preview: Option<&str>, no_thread: bool, running: Option<String>) -> Option<String> {
    if running.is_some() {
        running
    } else if no_thread {
        Some("No chats yet".to_owned())
    } else {
        preview.filter(|text| !text.is_empty()).map(str::to_owned)
    }
}

/// Chats with more than one bot, newest first.
fn groups(chats: &[StoredChatSummary]) -> Vec<&StoredChatSummary> {
    let mut groups: Vec<_> = chats.iter().filter(|chat| chat.bot_ids.len() > 1).collect();
    groups.sort_by_key(|chat| {
        std::cmp::Reverse((parse_timestamp(&chat.updated_at).unwrap_or(0), chat.id))
    });
    groups
}

fn now_seconds() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|value| value.as_secs() as i64)
        .unwrap_or(0)
}

fn append_rows(
    chats: &mut Vec<StoredChatSummary>,
    rows: impl IntoIterator<Item = StoredChatSummary>,
) {
    let mut ids: HashSet<_> = chats.iter().map(|chat| chat.id).collect();
    chats.extend(rows.into_iter().filter(|chat| ids.insert(chat.id)));
}

async fn chat_page(
    connection: &NativeConnection,
    group: ChatGroup,
    after: Option<ChatCursor>,
    limit: u16,
) -> Result<ChatPage, ClientError> {
    connection
        .chat_page(ChatPageRequest {
            group,
            query: String::new(),
            after,
            limit,
        })
        .await
}

/// Re-read at most the number of pages the user already loaded (or the first page).
async fn chat_range(
    connection: &NativeConnection,
    group: ChatGroup,
    limit: u16,
    count: usize,
    revision: Option<i64>,
) -> Result<ChatPage, ClientError> {
    let mut page = chat_page(connection, group.clone(), None, limit).await?;
    if revision.is_some_and(|revision| page.revision < revision) {
        return Err(ClientError::StaleContext);
    }
    for _ in 1..count.div_ceil(usize::from(limit)) {
        let Some(after) = page.next.take() else {
            break;
        };
        let next = chat_page(connection, group.clone(), Some(after), limit).await?;
        append_rows(&mut page.chats, next.chats);
        page.next = next.next;
    }
    Ok(page)
}

#[derive(Clone, Default)]
struct Listing {
    projects: Vec<StoredProject>,
    chats: ChatPage,
    bots: Vec<Bot>,
}

pub enum SidebarEvent {
    Open(i64),
    NewChat,
    NewBot,
    EditBot(String),
    Search,
    NewProject,
    NewChatInProject(i64),
    /// Add project's pick: opens in this chat while it is empty, otherwise in a new one.
    OpenProject(kanto_contracts::projects::ProjectTarget),
    /// A bot with no thread yet: a new chat that shows its intro and is made with it.
    NewChatWithBot(Bot),
    Settings,
    Dashboard,
    Chat,
    Scheduled,
    Usage,
    Machines,
    Machine(MachineKey),
}

struct RemoveConfirmation {
    bot: Rc<str>,
    name: String,
    session: Session,
    cancel: FocusHandle,
    remove: FocusHandle,
    sending: bool,
    /// What goes with it; read when the confirmation opens.
    goes: Option<BotBelongings>,
}

pub struct Sidebar {
    session: Session,
    machine: MachineKey,
    live: Entity<Live>,
    mode: Mode,
    hovered_mode: Option<Mode>,
    mode_focus: Option<[gpui::FocusHandle; 3]>,
    mode_slide: crate::motion::Transition,
    mode_colors: [crate::motion::ColorTransition; 3],
    projects: Vec<StoredProject>,
    chats: ChatPage,
    chat_list: ListState,
    chat_more_focus: FocusHandle,
    project_chats: HashMap<i64, ChatPage>,
    collapsed_projects: HashSet<i64>,
    /// Projects folding open or shut: open or not, and which fold.
    folding: HashMap<i64, (bool, usize)>,
    /// Show all's extra chats growing in, or Show less's folding away.
    extra_folds: HashMap<i64, ExtraFold>,
    /// The open heights of project trees (no chat) and of each chat past the first few, as
    /// last drawn.
    fold_heights: RefCell<HashMap<(i64, Option<i64>), Rc<std::cell::Cell<f32>>>>,
    folds: usize,
    /// The bot list's order as last drawn, and the rows sliding to their new places.
    bot_rise: RefCell<BotRise>,
    missing_project_previews: HashSet<i64>,
    project_previews_again: bool,
    _project_previews: Option<Task<()>>,
    tab_chats: HashSet<i64>,
    extra_chats: HashMap<i64, StoredChatSummary>,
    summaries_again: bool,
    _summaries: Option<Task<()>>,
    bots: Vec<Bot>,
    /// No entry means the lookup hasn't succeeded; a null reply means no thread exists.
    threads: HashMap<String, Option<i64>>,
    previews: HashMap<i64, String>,
    /// When you last wrote to each bot (the backend's `bot_activity`) and in each group chat:
    /// the Bots list puts the one you last wrote to first.
    asked: HashMap<String, i64>,
    group_asked: HashMap<i64, i64>,
    groups: Vec<StoredChatSummary>,
    loaded: bool,
    load_failed: bool,
    load_again: bool,
    previews_again: bool,
    expanded_projects: HashMap<i64, ExpandedProject>,
    more_chats_failed: bool,
    more_chats_after_refresh: bool,
    chat_focus: RefCell<HashMap<(Place, i64), FocusHandle>>,
    chat_scroll: gpui::ScrollHandle,
    placing: bool,
    move_unverified: Option<(Place, Option<i64>)>,
    move_revision: i64,
    reveal: Option<(Place, i64)>,
    _place: Option<Task<()>>,
    selected: Option<i64>,
    scheduled: bool,
    dashboard: bool,
    machine_menu: bool,
    removing: Option<RemoveConfirmation>,
    remove_return_focus: Option<FocusHandle>,
    adding: Option<ProjectAdd>,
    project_return_focus: Option<gpui::FocusHandle>,
    /// Counts the bot opens and the sidebar's own navigation, so a bot reply that they
    /// overtook is dropped.
    bot_request: u64,
    now: i64,
    _load: Option<Task<()>>,
    _previews: Option<Task<()>>,
    _more_chats: Option<Task<()>>,
    _clock: Task<()>,
    _subscriptions: Vec<Subscription>,
}

/// Show all or Show less under a project, while its extra chats fold.
struct ExtraFold {
    open: bool,
    fold: usize,
    /// Show less: the chats folding away, which the preview no longer lists.
    rows: Vec<StoredChatSummary>,
}

/// One bot row's height and the space under it: a moved row slides by whole rows.
const BOT_PITCH: f32 = 66.;
/// The bot list's rise (mock sidebar/rise.ts): 200ms, cubicOut.
const RISE: Duration = Duration::from_millis(200);

/// The bot list's order as last drawn, and the rows sliding from their old places.
#[derive(Default)]
struct BotRise {
    order: Vec<SharedString>,
    /// By row: how far it starts from its place, and which move it is.
    moving: HashMap<SharedString, (f32, usize)>,
    moves: usize,
}

impl BotRise {
    /// Notes the order drawn now; a row that changed place slides from its old one. The first
    /// draw and reduced motion place every row at once.
    fn place(&mut self, order: Vec<SharedString>, animate: bool) {
        if !animate {
            self.moving.clear();
        } else if !self.order.is_empty() && order != self.order {
            self.moves += 1;
            for (now, key) in order.iter().enumerate() {
                let before = self.order.iter().position(|old| old == key);
                if let Some(before) = before.filter(|before| *before != now) {
                    let offset = (before as f32 - now as f32) * BOT_PITCH;
                    self.moving.insert(key.clone(), (offset, self.moves));
                }
            }
        }
        self.moving.retain(|key, _| order.contains(key));
        self.order = order;
    }
}

/// A bot row in its rise: drawn from its old place, sliding to its new one. A row moving up
/// slides over the rows it passes, on the sidebar's fill (mock rise.ts and its rising class).
fn rise_row(
    rising: Option<(SharedString, (f32, usize))>,
    fill: gpui::Hsla,
    row: AnyElement,
) -> AnyElement {
    use gpui::AnimationExt;
    let Some((key, (offset, moved))) = rising else {
        return row;
    };
    let up = offset > 0.;
    let moving = div()
        .relative()
        .flex_none()
        .w_full()
        .flex()
        .flex_col()
        .when(up, |moving| moving.rounded(px(8.)).bg(fill))
        .child(row)
        .with_animation(
            SharedString::from(format!("{key}-rise-{moved}")),
            gpui::Animation::new(RISE).with_easing(crate::motion::cubic_out),
            move |row, progress| row.top(px(offset * (1. - progress))),
        );
    if up {
        crate::motion::over(moving).into_any_element()
    } else {
        moving.into_any_element()
    }
}

#[derive(Default)]
struct ExpandedProject {
    page: Option<ChatPage>,
    task: Option<Task<()>>,
    refresh_again: bool,
    /// On failure, whether to retry the next page instead of refreshing.
    failed: Option<bool>,
}

impl EventEmitter<SidebarEvent> for Sidebar {}

impl Sidebar {
    pub(crate) fn close_menu(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.machine_menu {
            return false;
        }
        self.machine_menu = false;
        cx.notify();
        true
    }

    pub fn new(session: Session, live: Entity<Live>, cx: &mut Context<Self>) -> Self {
        let clock = cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(CLOCK).await;
            let ticked = this.update(cx, |sidebar, cx| {
                sidebar.now = now_seconds();
                cx.notify();
            });
            if ticked.is_err() {
                break;
            }
        });
        let subscriptions = vec![
            cx.observe(&live, |_, _, cx| cx.notify()),
            cx.subscribe(&live, |sidebar: &mut Self, _, event: &LiveEvent, cx| {
                let LiveEvent::Lists(machine) = event else {
                    return;
                };
                if *machine == sidebar.machine {
                    sidebar.reload(cx);
                }
            }),
        ];
        let mut sidebar = Self {
            session,
            machine: None,
            live,
            mode: Mode::default(),
            hovered_mode: None,
            mode_focus: None,
            mode_slide: crate::motion::Transition::new(
                Mode::default().index(),
                crate::motion::SIDEBAR,
            ),
            mode_colors: std::array::from_fn(|_| {
                crate::motion::ColorTransition::new(crate::motion::SLOW, crate::motion::ease)
            }),
            projects: Vec::new(),
            chats: ChatPage::default(),
            chat_list: ListState::new(0, ListAlignment::Top, px(72.)),
            chat_more_focus: cx.focus_handle().tab_index(0),
            project_chats: HashMap::new(),
            collapsed_projects: HashSet::new(),
            folding: HashMap::new(),
            extra_folds: HashMap::new(),
            fold_heights: RefCell::default(),
            folds: 0,
            bot_rise: RefCell::default(),
            missing_project_previews: HashSet::new(),
            project_previews_again: false,
            _project_previews: None,
            tab_chats: HashSet::new(),
            extra_chats: HashMap::new(),
            summaries_again: false,
            _summaries: None,
            bots: Vec::new(),
            threads: HashMap::new(),
            previews: HashMap::new(),
            asked: HashMap::new(),
            group_asked: HashMap::new(),
            groups: Vec::new(),
            loaded: false,
            load_failed: false,
            load_again: false,
            previews_again: false,
            expanded_projects: HashMap::new(),
            more_chats_failed: false,
            more_chats_after_refresh: false,
            chat_focus: RefCell::default(),
            chat_scroll: gpui::ScrollHandle::new(),
            placing: false,
            move_unverified: None,
            move_revision: 0,
            reveal: None,
            _place: None,
            selected: None,
            scheduled: false,
            dashboard: false,
            machine_menu: false,
            removing: None,
            remove_return_focus: None,
            adding: None,
            project_return_focus: None,
            bot_request: 0,
            now: now_seconds(),
            _load: None,
            _previews: None,
            _more_chats: None,
            _clock: clock,
            _subscriptions: subscriptions,
        };
        sidebar.reload(cx);
        sidebar
    }

    /// The machines this app knows, with whether each is reachable.
    pub fn live(&self) -> Entity<Live> {
        self.live.clone()
    }

    /// Show another machine's lists. Its old lists go at once, so nothing from the last machine
    /// is shown under the new name.
    pub fn set_machine(&mut self, session: Session, cx: &mut Context<Self>) {
        self.adding = None;
        self.project_return_focus = None;
        self.removing = None;
        self.remove_return_focus = None;
        self.bot_request += 1;
        self.session = session;
        self.machine = self.session.machine.clone();
        self.projects.clear();
        self.chats = ChatPage::default();
        self.chat_list.reset(0);
        self.chat_scroll = gpui::ScrollHandle::new();
        self.chat_focus.get_mut().clear();
        self._place = None;
        self._load = None;
        self._previews = None;
        self._more_chats = None;
        self.placing = false;
        self.move_unverified = None;
        self.move_revision = 0;
        self.reveal = None;
        self.project_chats.clear();
        self.collapsed_projects.clear();
        self.missing_project_previews.clear();
        self.project_previews_again = false;
        self._project_previews = None;
        self.tab_chats.clear();
        self.extra_chats.clear();
        self.summaries_again = false;
        self._summaries = None;
        self.bots.clear();
        self.threads.clear();
        self.previews.clear();
        self.asked.clear();
        self.group_asked.clear();
        self.groups.clear();
        self.loaded = false;
        self.load_failed = false;
        self.load_again = false;
        self.previews_again = false;
        self.more_chats_failed = false;
        self.more_chats_after_refresh = false;
        self.expanded_projects.clear();
        self.selected = None;
        self.reload(cx);
    }

    /// Let the active read publish, then pick up any changes that arrived during it.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        for project in self.expanded_projects.keys().copied().collect::<Vec<_>>() {
            self.read_expanded_project(project, false, cx);
        }
        self.reload_lists(cx);
    }

    fn reload_lists(&mut self, cx: &mut Context<Self>) {
        if self._load.is_some() || self._more_chats.is_some() || self.placing {
            self.load_again = true;
            return;
        }
        self.load_again = false;
        let connection = self.session.connection.clone();
        let count = self.chats.chats.len();
        let revision = self.move_revision;
        let request = net::spawn(cx, async move {
            let load = || async {
                let (projects, chats, bots) = futures_util::try_join!(
                    connection.list_projects(),
                    chat_range(
                        &connection,
                        ChatGroup::All,
                        CHAT_PAGE,
                        count,
                        Some(revision)
                    ),
                    connection.bots(),
                )?;
                Ok(Listing {
                    projects,
                    chats,
                    bots,
                })
            };
            match load().await {
                Err(ClientError::Offline | ClientError::Conflict | ClientError::StaleContext)
                | Err(ClientError::Rejected(408 | 429 | 500..=599))
                | Err(ClientError::Refused {
                    status: 408 | 429 | 500..=599,
                    ..
                }) => load().await,
                result => result,
            }
        });
        self._load = Some(cx.spawn(async move |this, cx| {
            let result = request.await;
            let _ = this.update(cx, |sidebar, cx| {
                sidebar._load = None;
                sidebar.on_loaded(result, cx);
                if std::mem::take(&mut sidebar.more_chats_after_refresh) {
                    sidebar.load_more_chats(cx);
                }
                if sidebar.load_again {
                    sidebar.reload_lists(cx);
                }
            });
        }));
    }

    fn on_loaded(&mut self, result: Result<Listing, ClientError>, cx: &mut Context<Self>) {
        self.load_failed = result.is_err() && (!self.loaded || self.move_unverified.is_some());
        if let Ok(listing) = result {
            self.projects = listing.projects;
            self.bots = listing.bots;
            self.replace_chats(listing.chats, cx);
            self.loaded = true;
            match self.move_unverified {
                Some((Place::Chats, _)) => self.move_unverified = None,
                Some((Place::ProjectPreview, Some(id)))
                    if !self.projects.iter().any(|project| project.id == id) =>
                {
                    self.move_unverified = None;
                }
                _ => {}
            }
            self.refresh_chat_rows(cx);
            self.read_previews(cx);
        }
        cx.notify();
    }

    fn retain_previews(&mut self) {
        let bots: HashSet<_> = self.bots.iter().map(|bot| bot.id.as_str()).collect();
        self.threads.retain(|id, _| bots.contains(id.as_str()));
        let chats: HashSet<_> = self
            .threads
            .values()
            .filter_map(|chat| *chat)
            .chain(self.groups.iter().map(|chat| chat.id))
            .collect();
        self.previews.retain(|id, _| chats.contains(id));
        self.group_asked.retain(|id, _| chats.contains(id));
    }

    fn read_previews(&mut self, cx: &mut Context<Self>) {
        if self.mode != Mode::Bots {
            return;
        }
        if self._previews.is_some() {
            self.previews_again = true;
            return;
        }
        self.previews_again = false;
        if self.bots.is_empty() && self.groups.is_empty() {
            return;
        }
        use futures_util::{stream, StreamExt as _};

        let bots: Vec<_> = self.bots.iter().map(|bot| bot.id.clone()).collect();
        let groups: Vec<_> = self.groups.iter().map(|chat| chat.id).collect();
        let group_ids: HashSet<i64> = groups.iter().copied().collect();
        let names: HashMap<String, String> = self
            .bots
            .iter()
            .map(|bot| (bot.id.clone(), bot.name.clone()))
            .collect();
        let connection = self.session.connection.clone();
        let request = net::spawn(cx, async move {
            let threads: Vec<_> = stream::iter(bots)
                .map(|id| {
                    let connection = &connection;
                    async move {
                        connection
                            .bot_thread(id.clone())
                            .await
                            .ok()
                            .map(|chat| (id, chat))
                    }
                })
                .buffer_unordered(PREVIEW_READS)
                .filter_map(std::future::ready)
                .collect()
                .await;
            let chats: HashSet<_> = groups
                .into_iter()
                .chain(threads.iter().filter_map(|(_, chat)| *chat))
                .collect();
            let previews = stream::iter(chats)
                .map(|chat_id| {
                    let (connection, names) = (&connection, &names);
                    let group = group_ids.contains(&chat_id);
                    async move {
                        let page = connection
                            .transcript_page(TranscriptRequest {
                                chat_id,
                                before: None,
                                through: i64::MAX,
                                limit: PAGE_SIZE,
                            })
                            .await;
                        let asked = page
                            .as_ref()
                            .ok()
                            .filter(|_| group)
                            .and_then(|page| last_asked(&page.entries));
                        let preview = page
                            .map(|page| row_preview(&page.entries, names, group))
                            .unwrap_or_default();
                        (chat_id, (preview, asked))
                    }
                })
                .buffer_unordered(PREVIEW_READS)
                .collect::<Vec<_>>()
                .await;
            // A failed read keeps the order the list had.
            let activity = connection.bot_activity().await.ok();
            (threads, previews, activity)
        });
        self._previews = Some(cx.spawn(async move |this, cx| {
            let (threads, read, activity) = request.await;
            let _ = this.update(cx, |sidebar, cx| {
                sidebar._previews = None;
                sidebar.threads.extend(threads);
                sidebar.group_asked = read
                    .iter()
                    .filter_map(|(chat_id, (_, asked))| asked.map(|at| (*chat_id, at)))
                    .collect();
                sidebar.previews = read
                    .into_iter()
                    .map(|(chat_id, (preview, _))| (chat_id, preview))
                    .collect();
                if let Some(activity) = activity {
                    sidebar.asked = activity
                        .into_iter()
                        .map(|bot| (bot.bot_id, bot.last_user_message_at))
                        .collect();
                }
                sidebar.retain_previews();
                sidebar.read_chat_summaries(cx);
                if sidebar.previews_again {
                    sidebar.read_previews(cx);
                }
                cx.notify();
            });
        }));
    }

    fn refresh_chat_rows(&mut self, cx: &mut Context<Self>) {
        self.groups = groups(&self.chats.chats).into_iter().cloned().collect();
        self.retain_previews();
        let mut prefix = HashMap::<i64, Vec<_>>::new();
        for chat in &self.chats.chats {
            if let Some(id) = chat.project_id {
                let rows = prefix.entry(id).or_default();
                if rows.len() < usize::from(PREVIEW) {
                    rows.push(chat.clone());
                }
            }
        }
        let projects: HashSet<_> = self.projects.iter().map(|project| project.id).collect();
        self.project_chats.retain(|id, _| projects.contains(id));
        self.expanded_projects.retain(|id, _| projects.contains(id));
        self.missing_project_previews.clear();
        for id in projects {
            let rows = prefix.remove(&id).unwrap_or_default();
            let covered = rows.len() == usize::from(PREVIEW) || self.chats.next.is_none();
            if !covered {
                self.missing_project_previews.insert(id);
            }
            if covered {
                self.confirm_project_preview(id, self.chats.revision);
            }
            if covered || !rows.is_empty() {
                let page = self.project_chats.entry(id).or_default();
                if self.chats.revision >= page.revision && (covered || page.chats.is_empty()) {
                    *page = ChatPage {
                        chats: rows,
                        revision: self.chats.revision,
                        ..Default::default()
                    };
                }
            }
        }
        self.sync_focus_rows();
        self.read_project_previews(cx);
        self.read_chat_summaries(cx);
    }

    fn confirm_project_preview(&mut self, project: i64, revision: i64) {
        if self.move_unverified == Some((Place::ProjectPreview, Some(project)))
            && !self.expanded_projects.contains_key(&project)
            && revision >= self.move_revision
        {
            self.move_unverified = None;
        }
    }

    fn read_project_previews(&mut self, cx: &mut Context<Self>) {
        if self.placing {
            return;
        }
        let overview = self.mode == Mode::Projects;
        let recovery = match self.move_unverified {
            Some((Place::ProjectPreview, project)) => project,
            _ => None,
        };
        if !overview && recovery.is_none() {
            return;
        }
        if self._project_previews.is_some() {
            self.project_previews_again = true;
            return;
        }
        self.project_previews_again = false;
        let projects: Vec<_> = self
            .projects
            .iter()
            .map(|project| project.id)
            .filter(|id| {
                self.missing_project_previews.contains(id) && (overview || recovery == Some(*id))
            })
            .collect();
        if projects.is_empty() {
            return;
        }
        use futures_util::{stream, StreamExt as _};

        let connection = self.session.connection.clone();
        let request = net::spawn(cx, async move {
            stream::iter(projects)
                .map(|id| {
                    let connection = &connection;
                    async move {
                        chat_page(connection, ChatGroup::Project(id), None, PREVIEW)
                            .await
                            .ok()
                            .map(|page| (id, page))
                    }
                })
                .buffer_unordered(PREVIEW_READS)
                .filter_map(std::future::ready)
                .collect::<Vec<_>>()
                .await
        });
        self._project_previews = Some(cx.spawn(async move |this, cx| {
            let pages = request.await;
            let _ = this.update(cx, |sidebar, cx| {
                sidebar._project_previews = None;
                for (id, page) in pages {
                    if sidebar.missing_project_previews.contains(&id)
                        && page.revision >= sidebar.chats.revision.max(sidebar.move_revision)
                        && sidebar
                            .project_chats
                            .get(&id)
                            .is_none_or(|prior| page.revision >= prior.revision)
                    {
                        sidebar.confirm_project_preview(id, page.revision);
                        sidebar.project_chats.insert(id, page);
                    }
                }
                sidebar.sync_focus_rows();
                sidebar.read_chat_summaries(cx);
                if sidebar.project_previews_again {
                    sidebar.read_project_previews(cx);
                }
                cx.notify();
            });
        }));
    }

    fn replace_chats(&mut self, page: ChatPage, cx: &mut Context<Self>) {
        let old = std::mem::replace(&mut self.chats, page);
        self.sync_chat_list(&old, cx);
    }

    fn sync_chat_list(&mut self, old: &ChatPage, cx: &mut Context<Self>) {
        let old_loose: Vec<i64> = old
            .chats
            .iter()
            .filter(|chat| loose(chat))
            .map(|chat| chat.id)
            .collect();
        if old.next.is_some() == self.chats.next.is_some()
            && old_loose
                .iter()
                .copied()
                .eq(self.loose_chats().map(|chat| chat.id))
        {
            return;
        }
        let mut top = self.chat_list.logical_scroll_top();
        if top.item_ix != 0 || top.offset_in_item != px(0.) {
            if let Some(anchor) = old_loose.get(top.item_ix) {
                if let Some(index) = self.loose_chats().position(|chat| chat.id == *anchor) {
                    top.item_ix = index;
                }
            }
        }
        let handles = self.chat_focus.get_mut();
        let rows = self
            .chats
            .chats
            .iter()
            .filter(|chat| loose(chat))
            .map(|chat| {
                Some(
                    handles
                        .entry((Place::Chats, chat.id))
                        .or_insert_with(|| cx.focus_handle().tab_index(0))
                        .clone(),
                )
            });
        let more = self
            .chats
            .next
            .is_some()
            .then(|| Some(self.chat_more_focus.clone()));
        self.chat_list
            .splice_focusable(0..self.chat_list.item_count(), rows.chain(more));
        self.chat_list.scroll_to(top);
    }

    fn sync_focus_rows(&mut self) {
        let mut rows = HashSet::new();
        rows.extend(self.loose_chats().map(|chat| (Place::Chats, chat.id)));
        for page in self.project_chats.values() {
            rows.extend(
                page.chats
                    .iter()
                    .map(|chat| (Place::ProjectPreview, chat.id)),
            );
        }
        for page in self
            .expanded_projects
            .values()
            .filter_map(|entry| entry.page.as_ref())
        {
            rows.extend(
                page.chats
                    .iter()
                    .map(|chat| (Place::ProjectPreview, chat.id)),
            );
        }
        self.chat_focus
            .get_mut()
            .retain(|key, _| rows.contains(key));
    }

    /// The Chats tab's rows: the listed chats outside any project. Project chats live under
    /// their project in the Projects tab.
    fn loose_chats(&self) -> impl Iterator<Item = &StoredChatSummary> {
        self.chats.chats.iter().filter(|chat| loose(chat))
    }

    fn listed_chats(&self) -> impl Iterator<Item = &StoredChatSummary> {
        self.chats
            .chats
            .iter()
            .chain(
                self.expanded_projects
                    .values()
                    .filter_map(|entry| entry.page.as_ref())
                    .flat_map(|page| &page.chats),
            )
            .chain(self.project_chats.values().flat_map(|page| &page.chats))
    }

    fn update_live_chats(&self, cx: &mut Context<Self>) {
        let mut ids = HashSet::new();
        let chats: Vec<_> = self
            .listed_chats()
            .chain(self.extra_chats.values())
            .filter(|chat| ids.insert(chat.id))
            .cloned()
            .collect();
        self.live.update(cx, |live, cx| {
            live.update_chats(&self.machine, &chats, cx);
        });
    }

    pub(crate) fn set_tab_chats(&mut self, ids: HashSet<i64>, cx: &mut Context<Self>) {
        if ids != self.tab_chats {
            self.tab_chats = ids;
            self.read_chat_summaries(cx);
        }
    }

    fn read_chat_summaries(&mut self, cx: &mut Context<Self>) {
        let known: HashSet<_> = self
            .tab_chats
            .iter()
            .copied()
            .chain(self.threads.values().filter_map(|chat| *chat))
            .collect();
        self.extra_chats.retain(|id, _| known.contains(id));
        let in_lists: HashMap<_, _> = self
            .listed_chats()
            .filter(|chat| known.contains(&chat.id))
            .map(|chat| (chat.id, chat.clone()))
            .collect();
        let missing: Vec<_> = known
            .iter()
            .filter(|id| !in_lists.contains_key(*id))
            .copied()
            .collect();
        self.extra_chats.extend(in_lists);
        self.update_live_chats(cx);
        if self._summaries.is_some() {
            self.summaries_again = true;
            return;
        }
        self.summaries_again = false;
        if missing.is_empty() {
            return;
        }
        let connection = self.session.connection.clone();
        let request = net::spawn(cx, async move {
            let mut batches = Vec::new();
            for ids in missing.chunks(100) {
                if let Ok(chats) = connection.chat_summaries(ids).await {
                    batches.push((ids.to_vec(), chats));
                }
            }
            batches
        });
        self._summaries = Some(cx.spawn(async move |this, cx| {
            let batches = request.await;
            let _ = this.update(cx, |sidebar, cx| {
                sidebar._summaries = None;
                for (ids, chats) in batches {
                    for id in ids {
                        sidebar.extra_chats.remove(&id);
                    }
                    for chat in chats {
                        if sidebar.tab_chats.contains(&chat.id)
                            || sidebar.threads.values().any(|id| *id == Some(chat.id))
                        {
                            sidebar.extra_chats.insert(chat.id, chat);
                        }
                    }
                }
                sidebar.update_live_chats(cx);
                if sidebar.summaries_again {
                    sidebar.read_chat_summaries(cx);
                }
                cx.notify();
            });
        }));
    }

    fn load_more_chats(&mut self, cx: &mut Context<Self>) {
        if self.placing || self._more_chats.is_some() {
            return;
        }
        if self._load.is_some() {
            self.more_chats_after_refresh = true;
            return;
        }
        let Some(after) = self.chats.next.clone() else {
            return;
        };
        self.more_chats_failed = false;
        let connection = self.session.connection.clone();
        let request = net::spawn(cx, async move {
            chat_page(&connection, ChatGroup::All, Some(after), CHAT_PAGE).await
        });
        self._more_chats = Some(cx.spawn(async move |this, cx| {
            let result = request.await;
            let _ = this.update(cx, |sidebar, cx| {
                sidebar._more_chats = None;
                match result {
                    Ok(next) => {
                        let mut page = sidebar.chats.clone();
                        append_rows(&mut page.chats, next.chats);
                        page.next = next.next;
                        sidebar.replace_chats(page, cx);
                        sidebar.refresh_chat_rows(cx);
                        sidebar.read_previews(cx);
                    }
                    Err(ClientError::Conflict | ClientError::StaleContext) => {
                        sidebar.more_chats_failed = true;
                        sidebar.load_again = true;
                    }
                    Err(_) => sidebar.more_chats_failed = true,
                }
                if sidebar.load_again {
                    sidebar.reload_lists(cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn toggle_project_expanded(&mut self, project: i64, cx: &mut Context<Self>) {
        if let Some(entry) = self.expanded_projects.remove(&project) {
            // The chats past the preview fold away instead of vanishing.
            let rows = entry
                .page
                .map(|page| page.chats.into_iter().skip(PROJECT_LEAVES).collect())
                .unwrap_or_default();
            self.start_extra_fold(project, false, rows, cx);
            self.sync_focus_rows();
            self.read_project_previews(cx);
        } else {
            self.extra_folds.remove(&project);
            self.expanded_projects
                .insert(project, ExpandedProject::default());
            self.read_expanded_project(project, false, cx);
        }
        cx.notify();
    }

    fn next_fold(&mut self) -> Option<usize> {
        if crate::settings::prefs::reduces_motion() {
            return None;
        }
        self.folds += 1;
        Some(self.folds)
    }

    /// A project folds its chats open or shut: the mock's slide, 200ms cubicOut.
    fn start_fold(&mut self, project: i64, open: bool, cx: &mut Context<Self>) {
        let Some(fold) = self.next_fold() else {
            self.folding.remove(&project);
            return;
        };
        self.folding.insert(project, (open, fold));
        self.after_fold(cx, move |sidebar| {
            if sidebar
                .folding
                .get(&project)
                .is_some_and(|(_, current)| *current == fold)
            {
                sidebar.folding.remove(&project);
            }
        });
    }

    /// Show all or Show less: the chats past the first few grow in or fold away (fold-rows.ts).
    fn start_extra_fold(
        &mut self,
        project: i64,
        open: bool,
        rows: Vec<StoredChatSummary>,
        cx: &mut Context<Self>,
    ) {
        let Some(fold) = self.next_fold() else {
            self.extra_folds.remove(&project);
            return;
        };
        self.extra_folds
            .insert(project, ExtraFold { open, fold, rows });
        self.after_fold(cx, move |sidebar| {
            if sidebar
                .extra_folds
                .get(&project)
                .is_some_and(|extra| extra.fold == fold)
            {
                sidebar.extra_folds.remove(&project);
            }
        });
    }

    fn after_fold(&mut self, cx: &mut Context<Self>, settle: impl FnOnce(&mut Self) + 'static) {
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(crate::motion::FOLD + Duration::from_millis(40))
                .await;
            this.update(cx, |sidebar, cx| {
                settle(sidebar);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The open height of a project's chats (no chat) or of one chat past the first few.
    fn fold_height(&self, project: i64, chat: Option<i64>) -> Rc<std::cell::Cell<f32>> {
        self.fold_heights
            .borrow_mut()
            .entry((project, chat))
            .or_default()
            .clone()
    }

    fn read_expanded_project(&mut self, project: i64, more: bool, cx: &mut Context<Self>) {
        let Some(entry) = self.expanded_projects.get_mut(&project) else {
            return;
        };
        if entry.task.is_some() || self.placing {
            entry.refresh_again |= !more;
            return;
        }
        let after = if more {
            let Some(cursor) = entry.page.as_ref().and_then(|page| page.next.clone()) else {
                return;
            };
            Some(cursor)
        } else {
            None
        };
        entry.refresh_again = false;
        let retrying = entry.failed.take().is_some();
        let connection = self.session.connection.clone();
        let count = entry.page.as_ref().map_or(0, |page| page.chats.len());
        let revision = self.move_revision;
        let request = net::spawn(cx, async move {
            let group = ChatGroup::Project(project);
            if after.is_some() {
                chat_page(&connection, group, after, CHAT_PAGE).await
            } else {
                chat_range(&connection, group, CHAT_PAGE, count, Some(revision)).await
            }
        });
        entry.task = Some(cx.spawn(async move |this, cx| {
            let result = request.await;
            let _ = this.update(cx, |sidebar, cx| {
                let Some(entry) = sidebar.expanded_projects.get_mut(&project) else {
                    return;
                };
                entry.task = None;
                let unverified =
                    sidebar.move_unverified == Some((Place::ProjectPreview, Some(project)));
                // Show all's first page: the chats past the preview grow in.
                let mut grew = false;
                match result {
                    Ok(page) => {
                        if more {
                            if let Some(list) = &mut entry.page {
                                append_rows(&mut list.chats, page.chats);
                                list.next = page.next;
                            }
                        } else {
                            grew = entry.page.is_none() && page.chats.len() > PROJECT_LEAVES;
                            entry.page = Some(page);
                            if unverified {
                                sidebar.move_unverified = None;
                            }
                        }
                    }
                    Err(ClientError::Conflict | ClientError::StaleContext) if more => {
                        entry.failed = Some(false);
                        entry.refresh_again = true;
                    }
                    Err(_) if more || retrying || entry.page.is_none() || unverified => {
                        entry.failed = Some(more);
                    }
                    Err(_) => {}
                }
                let again = entry.refresh_again;
                if grew {
                    sidebar.start_extra_fold(project, true, Vec::new(), cx);
                }
                sidebar.sync_focus_rows();
                sidebar.read_chat_summaries(cx);
                if again {
                    sidebar.read_expanded_project(project, false, cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub fn set_scheduled(&mut self, scheduled: bool, cx: &mut Context<Self>) {
        self.scheduled = scheduled;
        self.dashboard = false;
        cx.notify();
    }

    pub fn set_dashboard(&mut self, cx: &mut Context<Self>) {
        self.dashboard = true;
        self.scheduled = false;
        cx.notify();
    }

    pub fn set_selected(&mut self, chat_id: Option<i64>, cx: &mut Context<Self>) {
        self.dashboard = false;
        self.scheduled = false;
        self.selected = chat_id;
        cx.notify();
    }

    /// The saved title of a chat, for the tab strip and the top bar.
    pub fn title_of(&self, chat_id: i64) -> Option<String> {
        self.chat_summary(chat_id).map(|chat| chat.title.clone())
    }

    fn chat_summary(&self, chat_id: i64) -> Option<&StoredChatSummary> {
        self.listed_chats()
            .find(|chat| chat.id == chat_id)
            .or_else(|| self.extra_chats.get(&chat_id))
    }

    /// Bots belong to the runtime whose lists are currently shown.
    pub fn bots_on(&self, key: Option<&str>) -> Option<&[Bot]> {
        (self.machine.as_deref() == key).then_some(self.bots.as_slice())
    }

    /// A project a bot made holds the bot's chats, which live in its Bots row; it shows under
    /// Projects once a chat of yours is in it, or the open chat is (the mock's `shownProjects`).
    fn shows_bot_project(&self, id: i64) -> bool {
        let yours = |chat: &StoredChatSummary| {
            chat.project_id == Some(id) && chat.started_by.is_none() && chat.bot_ids.is_empty()
        };
        self.chats.chats.iter().any(yours)
            || self
                .project_chats
                .get(&id)
                .is_some_and(|page| page.chats.iter().any(yours))
            || self
                .selected
                .and_then(|chat| self.chat_summary(chat))
                .is_some_and(|chat| chat.project_id == Some(id))
    }

    /// The project and bot names the chat search shows beside each result.
    pub fn search_names(&self) -> crate::search::Names {
        crate::search::Names::new(&self.projects, &self.bots)
    }

    /// The looks of the bots in a chat, in order; empty for a plain chat.
    pub fn faces_of(&self, chat_id: i64) -> Vec<avatar::Look> {
        let Some(chat) = self.chat_summary(chat_id) else {
            return Vec::new();
        };
        chat.bot_ids
            .iter()
            .map(|id| {
                self.bots
                    .iter()
                    .find(|bot| &bot.id == id)
                    .map_or_else(|| avatar::Look::face(id.clone()), avatar::Look::of)
            })
            .collect()
    }

    fn set_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        if self.mode != mode {
            self.mode = mode;
            self.read_project_previews(cx);
            // A view shows what is there now: bots or projects made elsewhere appear.
            self.reload(cx);
        }
        cx.notify();
    }

    /// A bot opens its thread. A bot with no thread yet opens a new chat with it. A reply that
    /// a later click, or another navigation from the sidebar, has overtaken is dropped.
    fn open_bot(&mut self, bot_id: String, cx: &mut Context<Self>) {
        self.bot_request += 1;
        let request_id = self.bot_request;
        let connection = self.session.connection.clone();
        let asked = bot_id.clone();
        let request = net::spawn(cx, async move {
            connection
                .bot_thread(asked)
                .await
                .map_err(|error| error.to_string())
        });
        cx.spawn(async move |this, cx| {
            if let Ok(thread) = request.await {
                this.update(cx, |sidebar, cx| {
                    if sidebar.bot_request != request_id {
                        return;
                    }
                    match thread {
                        Some(chat_id) => cx.emit(SidebarEvent::Open(chat_id)),
                        None => match sidebar.bots.iter().find(|bot| bot.id == bot_id) {
                            Some(bot) => cx.emit(SidebarEvent::NewChatWithBot(bot.clone())),
                            None => cx.emit(SidebarEvent::NewChat),
                        },
                    }
                })
                .ok();
            }
        })
        .detach();
    }

    fn open_chat(&mut self, chat_id: i64, cx: &mut Context<Self>) {
        self.bot_request += 1;
        cx.emit(SidebarEvent::Open(chat_id));
    }

    /// Lists one project holding these chats, as a successful refresh would.
    #[cfg(test)]
    pub(crate) fn show_project_chats(&mut self, ids: &[i64], cx: &mut Context<Self>) {
        let chats = ids
            .iter()
            .map(|&id| StoredChatSummary {
                started_by: None,
                unread: 0,
                order: None,
                id,
                title: format!("Chat {id}"),
                updated_at: String::new(),
                seen_through: None,
                last_message_id: None,
                project_id: Some(1),
                bot_ids: Vec::new(),
                limited: false,
                resets_at: None,
                stop: None,
                running_since: None,
                queued: false,
            })
            .collect();
        let listing = Listing {
            projects: vec![StoredProject {
                made_by: None,
                id: 1,
                title: "Research lab".into(),
                location: None,
            }],
            chats: ChatPage {
                chats,
                ..Default::default()
            },
            bots: Vec::new(),
        };
        self.on_loaded(Ok(listing), cx);
    }

    /// The focus handle of a project chat's row.
    #[cfg(test)]
    pub(crate) fn project_row_focus(&self, chat_id: i64) -> Option<FocusHandle> {
        self.chat_focus
            .borrow()
            .get(&(Place::ProjectPreview, chat_id))
            .cloned()
    }

    /// Rebuilds a project chat's row under a new focus handle while it stays listed, as a list
    /// refresh can.
    #[cfg(test)]
    pub(crate) fn rebuild_project_row(&mut self, chat_id: i64, cx: &mut Context<Self>) {
        self.chat_focus
            .get_mut()
            .remove(&(Place::ProjectPreview, chat_id));
        cx.notify();
    }

    pub(crate) fn has_dialog(&self) -> bool {
        self.removing.is_some() || self.adding.is_some()
    }

    pub(crate) fn dismiss_dialog(&mut self, cx: &mut Context<Self>) {
        if self.adding.is_some() {
            self.close_project(cx);
        } else {
            self.close_remove(cx);
        }
    }

    fn close_remove(&mut self, cx: &mut Context<Self>) {
        self.removing = None;
        cx.notify();
    }

    /// Reads what goes with the bot, for the confirmation's line.
    fn read_belongings(&mut self, token: Rc<str>, cx: &mut Context<Self>) {
        let Some(confirm) = &self.removing else {
            return;
        };
        let id = token.to_string();
        let connection = confirm.session.connection.clone();
        net::run_owned(
            cx,
            async move { connection.bot_belongings(id).await },
            move |sidebar, result, cx| {
                if let (Some(confirm), Ok(goes)) = (&mut sidebar.removing, result) {
                    if Rc::ptr_eq(&confirm.bot, &token) {
                        confirm.goes = Some(goes);
                        cx.notify();
                    }
                }
            },
        )
        .detach();
    }

    /// Delete the bot on the session that supplied the confirmation.
    fn remove_bot(&mut self, cx: &mut Context<Self>) {
        let Some(confirm) = self.removing.as_mut().filter(|confirm| !confirm.sending) else {
            return;
        };
        confirm.sending = true;
        let token = confirm.bot.clone();
        let id = token.to_string();
        let connection = confirm.session.connection.clone();
        let runtime_id = confirm.session.runtime_id.clone();
        net::run(
            cx,
            async move {
                connection
                    .delete_bot(id)
                    .await
                    .map_err(|error| error.to_string())
            },
            move |sidebar, result, cx| sidebar.finish_remove(&runtime_id, &token, result, cx),
        );
    }

    fn finish_remove(
        &mut self,
        runtime_id: &str,
        token: &Rc<str>,
        result: Result<(), String>,
        cx: &mut Context<Self>,
    ) {
        if runtime_id != self.session.runtime_id {
            return;
        }
        if let Some(confirm) = self
            .removing
            .as_mut()
            .filter(|confirm| Rc::ptr_eq(&confirm.bot, token))
        {
            if result.is_ok() {
                self.close_remove(cx);
            } else {
                confirm.sending = false;
                crate::toast::show("Couldn't delete the bot.", cx);
                cx.notify();
            }
        }
        if result.is_ok() {
            self.reload(cx);
        }
    }

    /// New chat, Search with its shortcut, and Scheduled.
    fn nav(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(2.))
            .mb(px(8.))
            .px(px(2.))
            .child(
                nav_row("sidebar-new-chat", theme)
                    .text_color(theme.text)
                    .colored_child(
                        theme.secondary,
                        theme.secondary,
                        theme.secondary,
                        move |color| icons::icon(icons::SB_EDIT, px(16.), color).into_any_element(),
                    )
                    .child("New chat")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.bot_request += 1;
                        cx.emit(SidebarEvent::NewChat);
                    })),
            )
            .child(
                nav_row("sidebar-search", theme)
                    .colored_child(
                        theme.muted,
                        theme.secondary,
                        theme.secondary,
                        move |color| {
                            icons::icon(icons::SB_SEARCH, px(16.), color).into_any_element()
                        },
                    )
                    .child(div().flex_1().min_w_0().single_line().child("Search chats"))
                    .children(
                        crate::settings::shortcut_label(ShortcutAction::SearchChats)
                            .map(|keys| kbd(keys, theme)),
                    )
                    .on_click(
                        cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(SidebarEvent::Search)),
                    ),
            )
            .child({
                let active = self.scheduled;
                lit_row("sidebar-scheduled", active, theme)
                    .colored_child(
                        if active { theme.secondary } else { theme.muted },
                        theme.secondary,
                        theme.secondary,
                        move |color| {
                            icons::icon(icons::SB_CALENDAR, px(16.), color).into_any_element()
                        },
                    )
                    .child("Scheduled")
                    .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                        cx.emit(if active {
                            SidebarEvent::Chat
                        } else {
                            SidebarEvent::Scheduled
                        })
                    }))
            })
    }

    /// The hairline-edged strip with the raised card that slides under the chosen view.
    fn segments(
        &mut self,
        position: f32,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        if self.mode_focus.is_none() {
            let handles = std::array::from_fn(|_| cx.focus_handle().tab_index(0));
            for handle in &handles {
                self._subscriptions
                    .push(cx.on_focus_in(handle, window, |_, _, cx| cx.notify()));
                self._subscriptions
                    .push(cx.on_focus_out(handle, window, |_, _, _, cx| cx.notify()));
            }
            self.mode_focus = Some(handles);
        }
        let handles = self.mode_focus.as_ref().unwrap().clone();
        // 1px border and 4px padding on each side.
        let segment = (CONTENT - 10.) / 3.;
        let mut track = div()
            .id("sidebar-segments")
            .relative()
            .flex_none()
            .h(px(ROW + 10.))
            .mb(px(4.))
            .p(px(4.))
            .flex()
            .flex_row()
            .border_1()
            .border_color(theme.line)
            .rounded(px(12.))
            .bg(theme.chrome)
            .child(
                div()
                    .absolute()
                    .top(px(4.))
                    .bottom(px(4.))
                    .left(px(4. + segment * position))
                    .w(px(segment))
                    .rounded(px(8.))
                    .bg(theme.row_card)
                    .shadow(card_edge(theme)),
            );
        for (index, mode) in Mode::ALL.into_iter().enumerate() {
            let selected = mode == self.mode;
            let focus = handles[index].clone().tab_stop(selected);
            let focused = focus.is_focused(window);
            let lit = selected || focused || self.hovered_mode == Some(mode);
            let color = self.mode_colors[index].draw(
                if lit { theme.text } else { theme.muted },
                theme.motion,
                window,
            );
            track = track.child(
                div()
                    .id(SharedString::from(format!("sidebar-tab-{}", mode.label())))
                    .track_focus(&focus)
                    .when(focused && !selected, |tab| tab.bg(theme.hover))
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .px(px(4.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(7.))
                    .rounded(px(8.))
                    .text_size(px(TEXT))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(color)
                    .cursor_pointer()
                    .on_hover(cx.listener(move |this, hovered, _, cx| {
                        if *hovered {
                            this.hovered_mode = Some(mode);
                        } else if this.hovered_mode == Some(mode) {
                            this.hovered_mode = None;
                        }
                        cx.notify();
                    }))
                    .child(icons::icon(mode.icon(), px(16.), color))
                    .child(mode.label())
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.set_mode(mode, cx);
                        this.mode_focus.as_ref().unwrap()[index].focus(window);
                    }))
                    .on_key_down(cx.listener(
                        move |this, event: &gpui::KeyDownEvent, window, cx| {
                            if event.is_held {
                                return;
                            }
                            if let Some(next) = mode.tab_key(&event.keystroke.key) {
                                cx.stop_propagation();
                                this.set_mode(next, cx);
                                this.mode_focus.as_ref().unwrap()[next.index() as usize]
                                    .focus(window);
                            }
                        },
                    )),
            );
        }
        track
    }

    /// Moves a chat one place up or down within the list it shows in.
    fn reorder_chat(
        &mut self,
        chat_id: i64,
        place: Place,
        project_id: Option<i64>,
        down: bool,
        cx: &mut Context<Self>,
    ) {
        if self.placing || self.move_unverified.is_some() {
            return;
        }
        // The Chats tab moves a chat among the chats outside any project, in the full listing.
        let loose = ChatPage {
            chats: self.loose_chats().cloned().collect(),
            ..self.chats.clone()
        };
        let (page, project, group, limit) = match place {
            Place::Chats => (&loose, None, ChatGroup::All, CHAT_PAGE),
            Place::ProjectPreview => {
                let Some(project) = project_id else {
                    return;
                };
                let expanded = self.expanded_projects.get(&project);
                let (page, limit) = match expanded.and_then(|entry| entry.page.as_ref()) {
                    Some(page) => (page, CHAT_PAGE),
                    None => {
                        let Some(page) = self.project_chats.get(&project) else {
                            return;
                        };
                        (page, PREVIEW)
                    }
                };
                (page, Some(project), ChatGroup::Project(project), limit)
            }
        };
        let count = if place == Place::Chats {
            self.chats.chats.len()
        } else {
            page.chats.len()
        };
        let Some(plan) = move_plan(page, chat_id, down) else {
            return;
        };
        if plan.revision < self.move_revision {
            self.reload(cx);
            return;
        }
        let prior_revision = plan.revision;
        self.placing = true;
        // Reads started before the write cannot confirm its order.
        self._load = None;
        self._more_chats = None;
        for entry in self.expanded_projects.values_mut() {
            entry.task = None;
        }
        self._project_previews = None;
        let connection = self.session.connection.clone();
        let request = net::spawn(cx, async move {
            let placement = connection.place_chat(plan).await.ok();
            let min_revision = placement.unwrap_or(prior_revision);
            let page = chat_range(&connection, group, limit, count, Some(min_revision)).await;
            (placement, page)
        });
        self._place = Some(cx.spawn(async move |this, cx| {
            let (placement, page) = request.await;
            let _ = this.update(cx, |sidebar, cx| {
                sidebar.placing = false;
                sidebar._place = None;
                // The ordering revision is shared by all groups on this runtime.
                sidebar.move_revision = page
                    .as_ref()
                    .map_or(placement.unwrap_or(prior_revision), |page| page.revision);
                sidebar.finish_move(
                    place,
                    project,
                    limit,
                    chat_id,
                    placement.is_some(),
                    page,
                    cx,
                );
                sidebar.reload(cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn finish_move(
        &mut self,
        place: Place,
        project: Option<i64>,
        limit: u16,
        chat_id: i64,
        moved: bool,
        page: Result<ChatPage, ClientError>,
        cx: &mut Context<Self>,
    ) {
        if !moved || page.is_err() {
            crate::toast::show("Couldn't move the chat.", cx);
        }
        let Ok(page) = page else {
            self.move_unverified = Some((place, project));
            return;
        };
        self.move_unverified = None;
        match place {
            Place::Chats => self.replace_chats(page, cx),
            Place::ProjectPreview => {
                if let Some(project) = project {
                    if limit == CHAT_PAGE {
                        if let Some(entry) = self.expanded_projects.get_mut(&project) {
                            entry.page = Some(page);
                        }
                    } else {
                        self.project_chats.insert(project, page);
                    }
                }
            }
        }
        self.refresh_chat_rows(cx);
        if moved {
            if place == Place::Chats {
                if let Some(index) = self.loose_chats().position(|chat| chat.id == chat_id) {
                    self.reveal_chat_at(index);
                }
            } else {
                self.reveal = Some((place, chat_id));
            }
        }
    }

    fn reveal_chat_at(&self, index: usize) {
        let viewport = self.chat_list.viewport_bounds();
        let visible = self
            .chat_list
            .bounds_for_item(index)
            .is_some_and(|row| row.top() >= viewport.top() && row.bottom() <= viewport.bottom());
        if !visible {
            self.chat_list.scroll_to(gpui::ListOffset {
                item_ix: index,
                offset_in_item: px(0.),
            });
        }
    }

    fn step_chat_focus(
        &self,
        mut index: usize,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = &event.keystroke;
        if self.mode != Mode::Chats
            || key.key != "tab"
            || key.modifiers.alt
            || key.modifiers.control
            || key.modifiers.platform
        {
            return;
        }
        if key.modifiers.shift {
            let Some(previous) = index.checked_sub(1) else {
                return;
            };
            index = previous;
        } else {
            index += 1;
        }
        let focus = if let Some(chat) = self.loose_chats().nth(index) {
            self.chat_focus
                .borrow()
                .get(&(Place::Chats, chat.id))
                .cloned()
        } else if index == self.loose_chats().count() && self.chats.next.is_some() {
            Some(self.chat_more_focus.clone())
        } else {
            None
        };
        if let Some(focus) = focus {
            self.reveal_chat_at(index);
            focus.focus(window);
            cx.stop_propagation();
        }
    }

    fn chat_row(
        &self,
        chat: &StoredChatSummary,
        place: Place,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let chat_id = chat.id;
        let project_id = chat.project_id;
        let selected = self.selected == Some(chat_id);
        let visible = match place {
            Place::Chats => self.mode == Mode::Chats,
            _ => self.mode == Mode::Projects,
        };
        let focus = self
            .chat_focus
            .borrow_mut()
            .entry((place, chat_id))
            .or_insert_with(|| cx.focus_handle().tab_index(0))
            .clone()
            .tab_stop(visible);
        let clicked_focus = focus.clone();
        let reveal = self.reveal == Some((place, chat_id));
        let scroll = self.chat_scroll.clone();
        let entity = cx.entity().downgrade();
        let when = relative_time(parse_timestamp(&chat.updated_at), self.now);
        let when = (!when.is_empty()).then_some(when);
        let status = self.live.read(cx).status(&self.machine, chat_id);
        let failed = matches!(status, Some(RowStatus::Failed));
        let glyph = status_glyph(status, theme, format!("{}-{chat_id}", place.key()));
        // One mark at the end: needs you, working or a limit, else an unread dot, else the quiet
        // time. A failed chat keeps its time beside the mark.
        let unread = glyph.is_none() && chat.unread > 0 && !selected;
        let when = when.filter(|_| (glyph.is_none() && !unread) || failed);
        let (rest, hover) = if selected {
            (theme.row_card, theme.row_card)
        } else {
            (gpui::transparent_black(), theme.hover)
        };
        crate::motion::feedback(
            div().id(SharedString::from(format!(
                "sidebar-chat-{}-{chat_id}",
                place.key()
            ))),
            rest,
            hover,
            hover,
            theme.motion,
        )
        .when(selected, |row| row.shadow(card_edge(theme)))
        .timing(std::time::Duration::from_millis(140), |progress| {
            crate::motion::bezier(progress, 0., 0.58, 0., 1.)
        })
        .flex_none()
        .w_full()
        .h(px(if place.nested() { TREE_LEAF } else { ROW }))
        .pl(px(if place.nested() { 6. } else { 8. }))
        .pr(px(8.))
        .flex()
        .flex_row()
        .items_center()
        .rounded(px(8.))
        .text_size(px(TEXT))
        .text_color(if selected {
            theme.text
        } else {
            theme.secondary
        })
        .hover(move |style| {
            if selected {
                style
            } else {
                style.text_color(theme.text)
            }
        })
        .cursor_pointer()
        .track_focus(&focus)
        .debug_selector(move || format!("sidebar-chat-{}-{chat_id}", place.key()))
        .focus(move |style| {
            if selected {
                style
            } else {
                style.bg(theme.hover).text_color(theme.text)
            }
        })
        .relative()
        .when(reveal, |row| {
            row.child(
                gpui::canvas(
                    move |bounds, window, cx| {
                        let viewport = scroll.bounds();
                        let delta = if bounds.top() < viewport.top() {
                            viewport.top() - bounds.top()
                        } else if bounds.bottom() > viewport.bottom() {
                            viewport.bottom() - bounds.bottom()
                        } else {
                            px(0.)
                        };
                        let mut offset = scroll.offset();
                        offset.y += delta;
                        scroll.set_offset(offset);
                        entity
                            .update(cx, |sidebar, cx| {
                                sidebar.reveal = None;
                                cx.notify();
                            })
                            .ok();
                        window.refresh();
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
        })
        .on_key_down(
            cx.listener(move |this, event: &gpui::KeyDownEvent, window, cx| {
                if !visible || event.is_held {
                    return;
                }
                let key = &event.keystroke;
                if place == Place::Chats && key.key == "tab" {
                    if let Some(index) = this.loose_chats().position(|chat| chat.id == chat_id) {
                        this.step_chat_focus(index, event, window, cx);
                    }
                } else if key.modifiers.alt
                    && !key.modifiers.control
                    && !key.modifiers.platform
                    && matches!(key.key.as_str(), "up" | "down")
                {
                    cx.stop_propagation();
                    this.reorder_chat(chat_id, place, project_id, key.key == "down", cx);
                } else if key.modifiers == gpui::Modifiers::default()
                    && matches!(key.key.as_str(), "enter" | "space")
                {
                    cx.stop_propagation();
                    this.open_chat(chat_id, cx);
                }
            }),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .single_line()
                        .child(display_title(&chat.title)),
                )
                .children(glyph)
                .when(unread, |row| {
                    row.child(
                        div()
                            .flex_none()
                            .size(px(6.))
                            .mr(px(4.))
                            .rounded_full()
                            .bg(theme.accent),
                    )
                })
                .children(when.map(|when| {
                    div()
                        .flex_none()
                        .text_size(px(12.))
                        .text_color(theme.muted)
                        .child(when)
                })),
        )
        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
            clicked_focus.focus(window);
            this.open_chat(chat_id, cx);
        }))
        .into_any_element()
    }

    /// One 60px bot or group row: the face slot, the name (with the glowing dot when it needs
    /// you) and when it last moved, then what it is doing or last said. A bot's row removes it
    /// on hover.
    #[allow(clippy::too_many_arguments)]
    fn bot_row(
        &self,
        id: SharedString,
        host: avatar::Host,
        face: AnyElement,
        name: String,
        target: Option<i64>,
        no_thread: bool,
        attention: bool,
        running: bool,
        remove: Option<(String, String)>,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = target.is_some() && self.selected == target;
        let when = target
            .and_then(|id| self.chat_summary(id))
            .map(|chat| relative_time(parse_timestamp(&chat.updated_at), self.now))
            .filter(|when| !when.is_empty());
        let preview = target
            .and_then(|id| self.previews.get(&id))
            .map(String::as_str);
        let running_line = running.then(|| {
            remove
                .as_ref()
                .and_then(|(bot, _)| self.live.read(cx).bot_running_line(&self.machine, bot))
                .or_else(|| {
                    target
                        .and_then(|id| self.chat_summary(id))
                        .map(|chat| crate::live::run_line(&display_title(&chat.title), chat.queued))
                })
                .unwrap_or_else(|| "Running".to_owned())
        });
        let detail = bot_detail(preview, no_thread, running_line);
        // The open chat counts as read.
        let unread = target
            .filter(|_| !selected)
            .and_then(|id| self.chat_summary(id))
            .map_or(0, |chat| chat.unread);
        let group = SharedString::from(format!("{id}-row"));
        let bot_id = remove.as_ref().map(|(id, _)| id.clone());
        let mut row = div()
            .id(id.clone())
            .group(group.clone())
            .relative()
            .flex_none()
            .w_full()
            .h(px(64.))
            .mb(px(2.))
            .rounded(px(8.))
            .flex()
            .flex_row()
            .items_center()
            .when(selected, |row| {
                row.bg(theme.row_card).shadow(card_edge(theme))
            })
            .when(!selected, |row| {
                row.hover(move |style| style.bg(theme.hover))
            })
            .child(host.layer())
            .child(
                div()
                    .id(SharedString::from(format!("{id}-open")))
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .p(px(10.))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(12.))
                    .cursor_pointer()
                    .child(face)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(6.))
                                    .min_w_0()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            // Without flex_1 the clamped name measured no
                                            // width and the row lost its name line.
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .single_line()
                                                    .text_size(px(TEXT))
                                                    .line_height(px(20.))
                                                    .font_weight(if unread > 0 {
                                                        FontWeight(650.)
                                                    } else {
                                                        FontWeight(550.)
                                                    })
                                                    .text_color(theme.text)
                                                    .child(name),
                                            )
                                            .when(attention, |line| {
                                                line.child(row_needs_dot(theme))
                                            }),
                                    )
                                    .children(when.map(|when| {
                                        div()
                                            .flex_none()
                                            .text_size(px(12.))
                                            .text_color(if unread > 0 {
                                                theme.accent
                                            } else {
                                                theme.muted
                                            })
                                            .group_hover(group.clone(), |style| style.opacity(0.))
                                            .child(when)
                                    })),
                            )
                            .when(detail.is_some() || unread > 0, |text| {
                                text.child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .min_w_0()
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .single_line()
                                                .text_size(px(13.))
                                                .line_height(px(18.))
                                                .text_color(if unread > 0 {
                                                    theme.text
                                                } else {
                                                    theme.secondary
                                                })
                                                .children(detail),
                                        )
                                        .children(
                                            (unread > 0).then(|| unread_pill(&id, unread, theme)),
                                        ),
                                )
                            }),
                    )
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        match (&bot_id, target) {
                            (Some(bot), _) => this.open_bot(bot.clone(), cx),
                            (None, Some(chat)) => this.open_chat(chat, cx),
                            (None, None) => {}
                        }
                    })),
            );
        if let Some((bot, name)) = remove {
            let edit_bot = bot.clone();
            let session = self.session.clone();
            let machine = self.machine.clone();
            row = row.child(
                div()
                    .absolute()
                    .top(px(8.))
                    .right(px(6.))
                    .flex()
                    .flex_row()
                    .gap(px(0.))
                    .child(
                        crate::motion::feedback(
                            div().id(SharedString::from(format!("{id}-edit"))),
                            gpui::transparent_black(),
                            theme.hover,
                            theme.hover,
                            theme.motion,
                        )
                        .focus_hover()
                        .size(px(22.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(4.))
                        .cursor_pointer()
                        .opacity(0.)
                        .focus(|style| style.opacity(1.))
                        .group_hover(group.clone(), |style| style.opacity(1.))
                        .colored_child(theme.muted, theme.text, theme.text, move |color| {
                            icons::icon(icons::SB_SETTINGS, px(14.), color).into_any_element()
                        })
                        .tooltip(|_, cx| {
                            cx.new(|_| crate::chat::transcript::CopyTooltip("Edit bot"))
                                .into()
                        })
                        .on_click(cx.listener(
                            move |_, _: &ClickEvent, _, cx| {
                                cx.stop_propagation();
                                cx.emit(SidebarEvent::EditBot(edit_bot.clone()));
                            },
                        )),
                    )
                    .child(
                        crate::motion::feedback(
                            div().id(SharedString::from(format!("{id}-remove"))),
                            gpui::transparent_black(),
                            theme.hover,
                            theme.hover,
                            theme.motion,
                        )
                        .size(px(22.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .focus_hover()
                        .group(SharedString::from(format!("{id}-remove")))
                        .rounded(px(4.))
                        .cursor_pointer()
                        .opacity(0.)
                        .focus(|style| style.opacity(1.))
                        .group_hover(group.clone(), |style| style.opacity(1.))
                        .colored_child(theme.muted, theme.text, theme.text, move |color| {
                            icons::icon(icons::SB_X, px(14.), color).into_any_element()
                        })
                        .on_click(cx.listener(
                            move |this, _: &ClickEvent, window, cx| {
                                cx.stop_propagation();
                                if this.has_dialog()
                                    || this.machine != machine
                                    || this.session.runtime_id != session.runtime_id
                                {
                                    return;
                                }
                                let cancel = cx.focus_handle().tab_index(0);
                                this.remove_return_focus = window.focused(cx);
                                window.focus(&cancel);
                                let token: Rc<str> = Rc::from(bot.as_str());
                                this.removing = Some(RemoveConfirmation {
                                    bot: token.clone(),
                                    name: name.clone(),
                                    session: session.clone(),
                                    cancel,
                                    remove: cx.focus_handle().tab_index(0),
                                    sending: false,
                                    goes: None,
                                });
                                this.read_belongings(token, cx);
                                cx.notify();
                            },
                        )),
                    ),
            );
        }
        row.into_any_element()
    }

    /// The Bots view, like a chat app's: bots and group chats in one list, the one you last
    /// wrote to first and bots with no chat last (the mock's `botList`). What a bot does on its
    /// own never moves its row. "Keep bots in place" keeps the bots in their Settings order, the
    /// groups after them.
    fn bots_view(&self, theme: Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        enum Entry<'a> {
            Bot {
                bot: &'a Bot,
                chat: Option<i64>,
                no_thread: bool,
                running: bool,
                attention: bool,
            },
            Group(&'a StoredChatSummary),
        }
        let live = self.live.read(cx);
        let mut rows: Vec<AnyElement> = Vec::new();
        if self.loaded && self.bots.is_empty() {
            rows.push(empty("No bots yet.".into(), theme));
        }
        let mut entries: Vec<Entry> = self
            .bots
            .iter()
            .map(|bot| {
                let thread = self.threads.get(&bot.id).copied();
                let chat = thread.flatten();
                // Running in its own chat, or in a project chat it started.
                let running = chat.is_some_and(|id| live.running(&self.machine, id))
                    || live.bot_running_line(&self.machine, &bot.id).is_some();
                let (_, attention) = live.bot_status(&self.machine, &bot.id, chat);
                Entry::Bot {
                    bot,
                    chat,
                    no_thread: thread == Some(None),
                    running,
                    attention,
                }
            })
            .chain(self.groups.iter().map(Entry::Group))
            .collect();
        // A stable sort: ties keep the Settings order, the groups after the bots.
        let in_place = crate::settings::prefs::current().bots_in_place;
        entries.sort_by_key(|entry| {
            let (chat, asked) = match entry {
                Entry::Bot { bot, chat, .. } => (*chat, self.asked.get(&bot.id).copied()),
                Entry::Group(group) => (Some(group.id), self.group_asked.get(&group.id).copied()),
            };
            let asked = if in_place { 0 } else { asked.unwrap_or(0) };
            (chat.is_none(), std::cmp::Reverse(asked))
        });
        let order = entries
            .iter()
            .map(|entry| match entry {
                Entry::Bot { bot, .. } => SharedString::from(format!("sidebar-bot-{}", bot.id)),
                Entry::Group(chat) => SharedString::from(format!("sidebar-group-{}", chat.id)),
            })
            .collect();
        self.bot_rise.borrow_mut().place(order, theme.motion);
        let rising = self.bot_rise.borrow().moving.clone();
        let rise_of = |id: &SharedString| rising.get(id).map(|motion| (id.clone(), *motion));
        for entry in entries {
            match entry {
                Entry::Bot {
                    bot,
                    chat,
                    no_thread,
                    running,
                    attention,
                } => {
                    let id = SharedString::from(format!("sidebar-bot-{}", bot.id));
                    let host =
                        avatar::Host::new(SharedString::from(format!("{id}-gaze")), window, cx);
                    // The row says it is running; the face only glances, with no typing badge.
                    let face = avatar::avatar("face", avatar::Look::of(bot), 44., theme)
                        .working(running)
                        .badge(false)
                        .attention(attention)
                        .host(&host)
                        .into_any_element();
                    let rise = rise_of(&id);
                    rows.push(rise_row(
                        rise,
                        theme.chrome,
                        self.bot_row(
                            id,
                            host,
                            face,
                            bot.name.clone(),
                            chat,
                            no_thread,
                            attention,
                            running,
                            Some((bot.id.clone(), bot.name.clone())),
                            theme,
                            cx,
                        ),
                    ));
                }
                Entry::Group(chat) => {
                    let status = self.live.read(cx).status(&self.machine, chat.id);
                    let attention = matches!(status, Some(RowStatus::Ask | RowStatus::Question));
                    let running = self.live.read(cx).running(&self.machine, chat.id);
                    let looks = self.faces_of(chat.id);
                    let id = SharedString::from(format!("sidebar-group-{}", chat.id));
                    let host =
                        avatar::Host::new(SharedString::from(format!("{id}-gaze")), window, cx);
                    let face = avatar::cluster(&looks, 44., theme, Some(&host));
                    let rise = rise_of(&id);
                    rows.push(rise_row(
                        rise,
                        theme.chrome,
                        self.bot_row(
                            id,
                            host,
                            face,
                            display_title(&chat.title),
                            Some(chat.id),
                            false,
                            attention,
                            running,
                            None,
                            theme,
                            cx,
                        ),
                    ));
                }
            }
        }
        if self.chats.next.is_some() {
            rows.push(self.more_chats_row("sidebar-bots-more", theme, cx));
        }
        rows.push(
            nav_row("sidebar-new-bot", theme)
                .focus_hover()
                .mt(px(4.))
                .text_color(theme.muted)
                .child(icon_slot(
                    "sidebar-new-bot",
                    icons::SB_PLUS,
                    16.,
                    theme.muted,
                    theme.secondary,
                ))
                .child("New bot")
                .on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(SidebarEvent::NewBot)))
                .into_any_element(),
        );
        pane_scroll("sidebar-bots")
            .children(rows)
            .into_any_element()
    }

    /// Compact project branches, followed by chats with no project.
    fn projects_view(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let mut list = pane_scroll("sidebar-projects").track_scroll(&self.chat_scroll);
        for project in &self.projects {
            let id = project.id;
            if project.made_by.is_some() && !self.shows_bot_project(id) {
                continue;
            }
            let group = SharedString::from(format!("sidebar-project-{id}"));
            let closed = self.collapsed_projects.contains(&id);
            let fold = self.folding.get(&id).copied();
            let page = self.project_chats.get(&id);
            let expanded = self.expanded_projects.get(&id);
            let count = self
                .chats
                .next
                .is_none()
                .then(|| {
                    self.chats
                        .chats
                        .iter()
                        .filter(|chat| chat.project_id == Some(id))
                        .count()
                })
                .or_else(|| {
                    page.filter(|page| {
                        page.next.is_none() && page.chats.len() < usize::from(PREVIEW)
                    })
                    .map(|page| page.chats.len())
                });
            let mut branch = div()
                .flex_none()
                .w_full()
                .mb(px(2.))
                .flex()
                .flex_col()
                .child(
                    div()
                        .id(group.clone())
                        .group(group.clone())
                        .relative()
                        .flex_none()
                        .w_full()
                        .h(px(ROW))
                        .flex()
                        .items_center()
                        .rounded(px(8.))
                        .hover(move |style| style.bg(theme.hover))
                        .child(
                            div()
                                .id(("sidebar-project-toggle", id as usize))
                                .flex_1()
                                .min_w_0()
                                .h_full()
                                .pl(px(ROW_PAD))
                                .pr(px(8.))
                                .gap(px(10.))
                                .flex()
                                .items_center()
                                .cursor_pointer()
                                .child(icons::icon(icons::SB_FOLDER, px(16.), theme.secondary))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .single_line()
                                        .text_size(px(TEXT))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.text)
                                        .child(project.title.clone()),
                                )
                                .children(count.filter(|&n| closed && n > 0).map(|n| {
                                    div()
                                        .text_size(px(12.))
                                        .text_color(theme.muted)
                                        .group_hover(group.clone(), |style| style.invisible())
                                        .child(n.to_string())
                                }))
                                // The + takes the chevron's place on hover.
                                .child(
                                    div()
                                        .flex_none()
                                        .flex()
                                        .group_hover(group.clone(), |style| style.invisible())
                                        .child(icons::icon(
                                            if closed {
                                                icons::CHEVRON_RIGHT
                                            } else {
                                                icons::CHEVRON_DOWN
                                            },
                                            px(14.),
                                            theme.muted,
                                        )),
                                )
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    let opening = this.collapsed_projects.remove(&id);
                                    if !opening {
                                        this.collapsed_projects.insert(id);
                                    }
                                    this.start_fold(id, opening, cx);
                                    cx.notify();
                                })),
                        )
                        .child(
                            div()
                                .id(("sidebar-project-chat", id as usize))
                                .absolute()
                                .top(px(4.))
                                .right(px(3.))
                                .invisible()
                                .group_hover(group, |style| style.visible())
                                .flex()
                                .size(px(24.))
                                .items_center()
                                .justify_center()
                                .rounded(px(7.))
                                .hover(move |style| style.bg(theme.selected))
                                .cursor_pointer()
                                .child(icons::icon(icons::SB_PLUS, px(14.), theme.muted))
                                .tooltip(|_, cx| {
                                    cx.new(|_| {
                                        crate::chat::transcript::CopyTooltip("New chat in project")
                                    })
                                    .into()
                                })
                                .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                                    cx.emit(SidebarEvent::NewChatInProject(id))
                                })),
                        ),
                );
            // A project folding shut keeps its chats drawn until the fold ends.
            let folding_shut = fold.is_some_and(|(open, _)| !open);
            if let Some(page) = page.filter(|_| !closed || folding_shut) {
                let full = expanded.and_then(|entry| entry.page.as_ref());
                let extra_fold = self.extra_folds.get(&id);
                // Show all's chats past the first few sit in their own fold, so they grow in and,
                // after Show less, fold away.
                let (visible, extra): (&[StoredChatSummary], &[StoredChatSummary]) = match full {
                    Some(full) => full.chats.split_at(full.chats.len().min(PROJECT_LEAVES)),
                    None => (
                        &page.chats[..page.chats.len().min(PROJECT_LEAVES)],
                        extra_fold.map_or(&[][..], |extra| extra.rows.as_slice()),
                    ),
                };
                let show_toggle =
                    expanded.is_some() || page.chats.len() > PROJECT_LEAVES || page.next.is_some();
                let more = full.is_some_and(|page| page.next.is_some())
                    && self.move_unverified != Some((Place::ProjectPreview, Some(id)));
                // Live refreshes re-read expanded pages; keep the rows still while they do.
                let action = expanded.and_then(|entry| match entry.failed {
                    Some(retry_more) => Some(("Couldn't load chats", retry_more)),
                    None => more.then_some(("Load more", true)),
                });
                // One opaque rail (muted mixed into the sidebar) so the rail and
                // elbows never stack into darker patches. It stops where the last
                // elbow starts to curve, leaving a clean rounded end.
                let rail = crate::motion::mix(theme.chrome, theme.muted, 0.38);
                let leaf = |row: AnyElement| {
                    // A flex column, like the branch, so the row spans the width and its time
                    // sits at the right edge.
                    div()
                        .relative()
                        .flex_none()
                        .w_full()
                        .flex()
                        .flex_col()
                        .pl(px(TREE_INDENT))
                        .child(row)
                        .child(
                            div()
                                .absolute()
                                .left(px(TREE_RAIL_X))
                                .top_0()
                                .h(px(TREE_ELBOW_HEIGHT))
                                .w(px(10.))
                                .border_l_1()
                                .border_b_1()
                                .border_color(rail)
                                .rounded_bl(px(TREE_ELBOW_RADIUS)),
                        )
                };
                let tree = chat_list()
                    .children(
                        visible.iter().map(|chat| {
                            leaf(self.chat_row(chat, Place::ProjectPreview, theme, cx))
                        }),
                    )
                    // Each chat past the first few folds on its own, with its share of the
                    // list's gap, so the rows below land where they end up (fold-rows.ts).
                    .children(extra.iter().map(|chat| {
                        let row = leaf(self.chat_row(chat, Place::ProjectPreview, theme, cx));
                        let height = self.fold_height(id, Some(chat.id));
                        match extra_fold.filter(|_| theme.motion) {
                            Some(folding) => crate::motion::fold(
                                SharedString::from(format!(
                                    "sidebar-extra-{}-{}",
                                    chat.id, folding.fold
                                )),
                                folding.open,
                                &height,
                                crate::motion::ease_out,
                                crate::motion::FoldWords::Rows,
                                ROW_GAP,
                                row,
                            ),
                            None => crate::motion::folded(&height, row),
                        }
                    }))
                    .children(action.map(|(label, read_more)| {
                        leaf(
                            div()
                                .id(("sidebar-project-page-action", id as usize))
                                .h(px(TREE_LEAF))
                                .pl(px(6.))
                                .flex()
                                .items_center()
                                .rounded(px(RADIUS))
                                .text_size(px(12.))
                                .text_color(theme.muted)
                                .hover(move |style| style.bg(theme.hover).text_color(theme.text))
                                .cursor_pointer()
                                .child(label)
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    this.read_expanded_project(id, read_more, cx)
                                }))
                                .into_any_element(),
                        )
                    }))
                    .children(show_toggle.then(|| {
                        leaf(
                            div()
                                .id(("sidebar-project-more", id as usize))
                                .h(px(TREE_LEAF))
                                .pl(px(6.))
                                .flex()
                                .items_center()
                                .rounded(px(RADIUS))
                                .text_size(px(12.))
                                .text_color(theme.muted)
                                .hover(move |style| style.bg(theme.hover).text_color(theme.text))
                                .cursor_pointer()
                                .child(if expanded.is_some() {
                                    "Show less".to_owned()
                                } else {
                                    count.map_or_else(
                                        || "Show all".to_owned(),
                                        |n| format!("Show all {n}"),
                                    )
                                })
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    this.toggle_project_expanded(id, cx)
                                }))
                                .into_any_element(),
                        )
                    }));
                // Painted after the rows, like the elbows, so row fills never hide it.
                let block = div()
                    .relative()
                    .flex_none()
                    .w_full()
                    .flex()
                    .flex_col()
                    .mb(px(6.))
                    .child(tree)
                    .child(
                        div()
                            .absolute()
                            .left(px(TREE_RAIL_X))
                            .top_0()
                            .bottom(px(TREE_LEAF - (TREE_ELBOW_HEIGHT - TREE_ELBOW_RADIUS)))
                            .w(px(1.))
                            .bg(rail),
                    );
                let height = self.fold_height(id, None);
                branch = branch.child(match fold.filter(|_| theme.motion) {
                    Some((open, fold)) => crate::motion::fold(
                        SharedString::from(format!("sidebar-fold-{id}-{fold}")),
                        open,
                        &height,
                        crate::motion::cubic_out,
                        crate::motion::FoldWords::Slide,
                        0.,
                        block,
                    ),
                    None => crate::motion::folded(&height, block),
                });
            }
            list = list.child(branch);
        }
        list = list.child(
            nav_row("sidebar-new-project", theme)
                .focus_hover()
                .foreground(theme.muted, theme.text, theme.text)
                .child(icon_slot(
                    "sidebar-new-project",
                    icons::SB_PLUS,
                    16.,
                    theme.muted,
                    theme.secondary,
                ))
                .child("New project")
                .on_click(
                    cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(SidebarEvent::NewProject)),
                ),
        );
        div()
            .size_full()
            .flex()
            .flex_col()
            .when(
                matches!(self.move_unverified, Some((Place::ProjectPreview, _))),
                |pane| {
                    pane.child(
                        nav_row("sidebar-preview-retry", theme)
                            .focus_hover()
                            .child("Try again")
                            .on_click(cx.listener(|sidebar, _: &ClickEvent, _, cx| {
                                sidebar.reload(cx);
                            })),
                    )
                },
            )
            .child(list)
            .into_any_element()
    }

    fn more_chats_row(&self, id: &'static str, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let busy = !self.more_chats_failed && self._more_chats.is_some();
        let label = if self.more_chats_failed {
            "Try again"
        } else {
            "Load more chats"
        };
        nav_row(id, theme)
            .focus_hover()
            .when(id == "sidebar-chats-more", |row| {
                let visible = self.mode == Mode::Chats;
                row.track_focus(&self.chat_more_focus.clone().tab_stop(visible))
                    .on_key_down(cx.listener(
                        move |sidebar, event: &gpui::KeyDownEvent, window, cx| {
                            if !visible {
                                return;
                            }
                            let key = &event.keystroke;
                            if key.key == "tab" {
                                sidebar.step_chat_focus(
                                    sidebar.chats.chats.len(),
                                    event,
                                    window,
                                    cx,
                                );
                            } else if !event.is_held
                                && key.modifiers == gpui::Modifiers::default()
                                && matches!(key.key.as_str(), "enter" | "space")
                            {
                                cx.stop_propagation();
                                sidebar.load_more_chats(cx);
                            }
                        },
                    ))
            })
            .child(crate::settings::layout::pending_content(
                "sidebar-more-chats-busy",
                label.to_owned(),
                busy,
                theme.secondary,
                theme,
            ))
            .on_click(cx.listener(|sidebar, _: &ClickEvent, _, cx| {
                sidebar.load_more_chats(cx);
            }))
            .into_any_element()
    }

    fn chats_view(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let sidebar = cx.entity().downgrade();
        let rows = gpui::list(self.chat_list.clone(), move |index, _, cx| {
            sidebar
                .update(cx, |sidebar, cx| {
                    if let Some(chat) = sidebar.loose_chats().nth(index) {
                        div()
                            .pb(px(ROW_GAP))
                            .child(sidebar.chat_row(chat, Place::Chats, theme, cx))
                            .into_any_element()
                    } else {
                        sidebar.more_chats_row("sidebar-chats-more", theme, cx)
                    }
                })
                .unwrap_or_else(|_| div().into_any_element())
        })
        .size_full();
        div()
            .flex_1()
            .min_h_0()
            .px(px(2.))
            .pb(px(8.))
            .flex()
            .flex_col()
            .when(self.loaded && self.loose_chats().next().is_none(), |pane| {
                pane.child(empty("No chats yet.".into(), theme))
            })
            .child(div().flex_1().min_h_0().child(rows))
            .into_any_element()
    }

    /// The machine switcher fills the row; the remaining controls are square icon buttons.
    fn footer(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let live = self.live.read(cx);
        let label = live
            .machines()
            .iter()
            .find(|machine| machine.key == self.machine)
            .map(|machine| machine.label.clone())
            .unwrap_or_else(|| crate::live::machine_label(""));
        let open = self.machine_menu;
        let offline = live.offline(&self.machine);
        let count = live.count().filter(|count| *count > 0);
        let trigger = crate::motion::feedback(
            div()
                .id("sidebar-machine")
                .debug_selector(|| "sidebar-machine".into()),
            if open {
                theme.hover
            } else {
                gpui::transparent_black()
            },
            theme.hover,
            theme.selected,
            theme.motion,
        )
        .relative()
        .w_full()
        .min_w_0()
        .h(px(34.))
        .pl(px(10.))
        .pr(px(8.))
        .flex()
        .items_center()
        .gap(px(10.))
        .rounded(px(9.))
        .cursor_pointer()
        .focus_outline(theme.secondary)
        .foreground(theme.secondary, theme.text, theme.text)
        .text_size(px(14.))
        .colored_child(theme.secondary, theme.text, theme.text, |ink| {
            icons::icon(icons::SB_LAPTOP, px(16.), ink).into_any_element()
        })
        .when(offline, |button| {
            button.child(
                div()
                    .absolute()
                    .left(px(17.))
                    .top(px(9.))
                    .size(px(7.))
                    .rounded_full()
                    .bg(theme.muted)
                    .shadow(vec![BoxShadow {
                        color: theme.chrome,
                        offset: point(px(0.), px(0.)),
                        blur_radius: px(0.),
                        spread_radius: px(2.),
                    }]),
            )
        })
        .child(div().flex_1().min_w_0().single_line().child(label))
        .child(icons::icon(icons::SB_UPDOWN, px(14.), theme.muted))
        .tooltip(|_, cx| {
            cx.new(|_| crate::chat::transcript::CopyTooltip("Machines"))
                .into()
        })
        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
            this.machine_menu = !this.machine_menu;
            if this.machine_menu {
                this.live.update(cx, |live, cx| live.refresh_machines(cx));
            }
            cx.notify();
        }));
        let dashboard = tool_button(
            "sidebar-dashboard",
            icons::SB_DASHBOARD,
            "Dashboard",
            self.dashboard,
            theme,
        )
        .children(count.map(|_| needs_dot(theme)))
        .on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(SidebarEvent::Dashboard)));
        let menu = open.then(|| self.machine_menu_surface(theme, cx));
        let dismiss = cx.listener(|this, _: &gpui::MouseDownEvent, _, cx| {
            this.machine_menu = false;
            cx.notify();
        });
        div()
            .flex_none()
            .min_w_0()
            .mt(px(8.))
            .pt(px(8.))
            .px(px(2.))
            .flex()
            .items_center()
            .gap(px(2.))
            .child(div().flex_1().min_w_0().child(dropdown::floating(
                trigger,
                menu,
                dropdown::Placement::Above { end: false },
                px(4.),
                dismiss,
            )))
            .child(dashboard)
            .child(
                tool_button("sidebar-usage", icons::SB_USAGE, "Usage", false, theme)
                    .on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(SidebarEvent::Usage))),
            )
            .child(
                tool_button(
                    "sidebar-settings",
                    icons::SB_SETTINGS,
                    "Settings",
                    false,
                    theme,
                )
                .on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(SidebarEvent::Settings))),
            )
    }

    /// Every machine, the one shown checked, followed by Add machine.
    /// Background reachability reads never add a status label.
    fn machine_menu_surface(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let live = self.live.read(cx);
        let mut menu = dropdown::surface(theme).w(px(CONTENT)).ml(px(-2.));
        if live.machines_unavailable {
            menu = menu.child(
                dropdown::item(theme)
                    .text_color(theme.muted)
                    .child("Couldn't load saved machines."),
            );
        }
        let machines: Vec<(MachineKey, String, bool)> = live
            .machines()
            .iter()
            .map(|machine| {
                (
                    machine.key.clone(),
                    machine.label.clone(),
                    live.offline(&machine.key),
                )
            })
            .collect();
        for (index, (key, label, offline)) in machines.into_iter().enumerate() {
            let current = key == self.machine;
            let icon = if key.is_none() {
                icons::SB_LAPTOP
            } else {
                icons::SB_MONITOR
            };
            let mut row = dropdown::row(SharedString::from(format!("machine-{index}")), theme)
                .child(dropdown::row_icon(icon, theme))
                .child(dropdown::label(
                    label,
                    offline.then(|| SharedString::from("Offline")),
                    theme,
                ));
            // An offline machine offers Reconnect where the check would be; picking it tries again.
            row = if offline {
                row.child(
                    div()
                        .flex_none()
                        .ml_auto()
                        .text_size(px(12.))
                        .text_color(theme.secondary)
                        .child("Reconnect"),
                )
            } else if current {
                row.child(dropdown::row_check(theme))
            } else {
                row
            };
            menu = menu.child(
                row.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.machine_menu = false;
                    cx.emit(SidebarEvent::Machine(key.clone()));
                    cx.notify();
                })),
            );
        }
        menu.child(dropdown::separator(theme))
            .child(
                dropdown::row("machine-add", theme)
                    .child(dropdown::row_icon(icons::SB_PLUS, theme))
                    .child("Add machine")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.machine_menu = false;
                        cx.emit(SidebarEvent::Machines);
                        cx.notify();
                    })),
            )
            .into_any_element()
    }

    /// "Delete {name}?": its chats stay, and what goes with it.
    fn remove_dialog(
        &self,
        confirm: &RemoveConfirmation,
        theme: Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let body = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .text_size(px(13.))
            .text_color(theme.secondary)
            .child(match &confirm.goes {
                Some(goes) => crate::settings::bots::removal_text(goes),
                None => "Its chats stay.".to_owned(),
            });
        let footer = div()
            .id("sidebar-remove-buttons")
            .flex()
            .flex_row()
            .justify_end()
            .gap(px(8.))
            .child(
                outline_button("sidebar-remove-cancel", "Cancel", theme)
                    .track_focus(&confirm.cancel)
                    .focus(move |style| style.bg(theme.hover))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.close_remove(cx))),
            )
            .child(
                danger_button("sidebar-remove-confirm", "Delete", theme)
                    .track_focus(&confirm.remove)
                    .focus(move |style| style.bg(theme.hover))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.remove_bot(cx))),
            );
        let cancel = confirm.cancel.clone();
        let remove = confirm.remove.clone();
        let footer = footer.on_key_down(cx.listener(
            move |this, event: &gpui::KeyDownEvent, window, cx| {
                match event.keystroke.key.as_str() {
                    "tab" if cancel.is_focused(window) => window.focus(&remove),
                    "tab" => window.focus(&cancel),
                    "enter" | "space" if cancel.is_focused(window) => this.close_remove(cx),
                    "enter" | "space" if remove.is_focused(window) => this.remove_bot(cx),
                    _ => return,
                }
                cx.stop_propagation();
            },
        ));
        crate::settings::modal::render(
            &format!("Delete {}?", confirm.name),
            body,
            footer,
            theme,
            window,
            cx,
            Self::close_remove,
        )
    }
}

/// A 32px sidebar row: 10px in, a 16px icon, 14px text; the hover wash lights it.
fn nav_row(id: &'static str, theme: Theme) -> crate::motion::Feedback {
    lit_row(id, false, theme)
}

/// A sidebar row that is the page you are on wears the raised card with its edge.
fn lit_row(id: &'static str, active: bool, theme: Theme) -> crate::motion::Feedback {
    let (rest, hover) = if active {
        (theme.row_card, theme.row_card)
    } else {
        (gpui::transparent_black(), theme.hover)
    };
    crate::motion::feedback(div().id(id), rest, hover, hover, theme.motion)
        .when(active, |row| row.shadow(card_edge(theme)))
        .foreground(
            if active { theme.text } else { theme.secondary },
            theme.text,
            theme.text,
        )
        .group(id)
        .flex_none()
        .w_full()
        .h(px(ROW))
        .px(px(ROW_PAD))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(10.))
        .rounded(px(8.))
        .text_size(px(TEXT))
        .cursor_pointer()
}

/// The current row's raised card edge (`--row-card-edge`): a hairline ring and a soft drop.
fn card_edge(theme: Theme) -> Vec<BoxShadow> {
    let dark = theme.bg.l < 0.5;
    vec![
        BoxShadow {
            color: if dark {
                hsla(0., 0., 1., 0.1)
            } else {
                hsla(0., 0., 0., 0.08)
            },
            offset: point(px(0.), px(0.)),
            blur_radius: px(0.),
            spread_radius: px(1.),
        },
        BoxShadow {
            color: hsla(0., 0., 0., if dark { 0.5 } else { 0.06 }),
            offset: point(px(0.), px(1.)),
            blur_radius: px(2.),
            spread_radius: px(0.),
        },
    ]
}

/// An icon that takes another colour while its row, the `group`, is hovered.
fn icon_slot(
    group: &str,
    path: &'static str,
    size: f32,
    color: gpui::Hsla,
    hover: gpui::Hsla,
) -> impl IntoElement {
    gpui::svg()
        .path(path)
        .flex_none()
        .size(px(size))
        .text_color(color)
        .group_hover(SharedString::from(group.to_owned()), move |style| {
            style.text_color(hover)
        })
}

/// A shortcut at the row's end, in the quiet mono face. The label before it takes the room
/// between, as the mock's `margin-left: auto`.
/// A row's shortcut, in the row's own font like the mock's sidebar kbd.
fn kbd(keys: String, theme: Theme) -> impl IntoElement {
    div()
        .flex_none()
        .text_size(px(12.))
        .text_color(theme.muted)
        .child(keys)
}

/// A pane's scrolling column: 2px in at the sides, 8px of room at the end.
fn pane_scroll(id: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .px(px(2.))
        .pb(px(8.))
}

fn chat_list() -> gpui::Div {
    div()
        .flex_none()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(ROW_GAP))
}

/// A quiet line where a list has nothing to show.
fn empty(text: String, theme: Theme) -> AnyElement {
    div()
        .flex_none()
        .py(px(8.))
        .px(px(ROW_PAD))
        .text_size(px(13.))
        .text_color(theme.muted)
        .child(text)
        .into_any_element()
}

/// The three 34px icon buttons to the right of the machine switcher.
fn tool_button(
    id: &'static str,
    path: &'static str,
    label: &'static str,
    active: bool,
    theme: Theme,
) -> crate::motion::Feedback {
    crate::motion::feedback(
        div().id(id).debug_selector(move || id.into()),
        if active {
            theme.row_card
        } else {
            gpui::transparent_black()
        },
        if active { theme.row_card } else { theme.hover },
        if active {
            theme.row_card
        } else {
            theme.selected
        },
        theme.motion,
    )
    .when(active, |tool| tool.shadow(card_edge(theme)))
    .relative()
    .flex_none()
    .size(px(32.))
    .flex()
    .items_center()
    .justify_center()
    .rounded(px(9.))
    .cursor_pointer()
    .focus_outline(theme.secondary)
    .colored_child(
        if active { theme.text } else { theme.muted },
        if active { theme.text } else { theme.secondary },
        theme.text,
        move |color| icons::icon(path, px(16.), color).into_any_element(),
    )
    .tooltip(move |_, cx| {
        cx.new(|_| crate::chat::transcript::CopyTooltip(label))
            .into()
    })
}

/// A bot or group that needs you: the glowing blue dot after its name (the mock's
/// `sidebar-bot-needs`).
pub(crate) fn row_needs_dot(theme: Theme) -> impl IntoElement {
    div()
        .flex_none()
        .size(px(8.))
        .ml(px(6.))
        .rounded_full()
        .bg(theme.accent)
        .shadow(vec![BoxShadow {
            color: theme.accent.opacity(0.55),
            offset: point(px(0.), px(0.)),
            blur_radius: px(6.),
            spread_radius: px(0.),
        }])
}

/// Something needs you: one glowing blue dot at the Dashboard icon's corner, never a count.
fn needs_dot(theme: Theme) -> impl IntoElement {
    div()
        .debug_selector(|| "sidebar-dashboard-badge".into())
        .absolute()
        .top(px(5.))
        .right(px(5.))
        .size(px(7.))
        .rounded_full()
        .bg(theme.accent)
        .shadow(vec![
            BoxShadow {
                color: theme.chrome,
                offset: point(px(0.), px(0.)),
                blur_radius: px(0.),
                spread_radius: px(2.),
            },
            BoxShadow {
                color: theme.accent.opacity(0.55),
                offset: point(px(0.), px(0.)),
                blur_radius: px(6.),
                spread_radius: px(0.),
            },
        ])
}

/// The mock's status glyphs in a 14px box: the turning ring while running, a small square
/// when a run failed, a dot when something waits on you.
pub(crate) fn status_glyph(
    status: Option<RowStatus>,
    theme: Theme,
    key: String,
) -> Option<AnyElement> {
    let status = status?;
    // Exception-only marks: needs you, working, failed or a usage limit. A chat that is fine
    // shows nothing.
    let mark = match status {
        RowStatus::Idle | RowStatus::Done => return None,
        RowStatus::Working => crate::workspace::status_running(theme, &key),
        RowStatus::Limited => {
            icons::icon(icons::MARK_LIMIT, px(12.), theme.muted).into_any_element()
        }
        RowStatus::Failed => icons::icon(icons::LU_ALERT, px(12.), theme.danger).into_any_element(),
        RowStatus::Ask | RowStatus::Question => div()
            .size(px(6.))
            .rounded_full()
            .bg(theme.accent)
            .shadow(vec![BoxShadow {
                color: theme.accent.opacity(0.55),
                offset: point(px(0.), px(0.)),
                blur_radius: px(6.),
                spread_radius: px(0.),
            }])
            .into_any_element(),
    };
    Some(
        div()
            .id(SharedString::from(format!("status-{key}")))
            .flex_none()
            .size(px(12.))
            .flex()
            .items_center()
            .justify_center()
            .child(mark)
            .tooltip(move |_, cx| {
                cx.new(|_| crate::chat::transcript::CopyTooltip(status.label()))
                    .into()
            })
            .into_any_element(),
    )
}

impl Render for Sidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.removing.is_none() {
            if let Some(focus) = self.remove_return_focus.take() {
                window.focus(&focus);
            }
        }
        let theme = Theme::for_appearance(window.appearance());
        let position = self
            .mode_slide
            .draw(self.mode.index(), theme.motion, window);
        // The panes slide in a viewport 2px wider on each side, so a row's pill never clips.
        let pane = CONTENT + 4.;
        let panes = Mode::ALL.map(|mode| {
            if (mode.index() - position).abs() >= 1. {
                return None;
            }
            Some(match mode {
                Mode::Bots => self.bots_view(theme, window, cx),
                Mode::Projects => self.projects_view(theme, cx),
                Mode::Chats => self.chats_view(theme, cx),
            })
        });
        let track = div()
            .relative()
            .left(px(-pane * position))
            .w(px(pane * 3.))
            .h_full()
            .flex()
            .flex_row()
            .children(panes.map(|body| {
                div()
                    .w(px(pane))
                    .h_full()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .children(body)
            }));
        let segments = self.segments(position, theme, window, cx);
        let project_dialog = self.project_dialog(theme, window, cx);
        let dialog = self
            .removing
            .as_ref()
            .map(|confirm| self.remove_dialog(confirm, theme, window, cx));
        div()
            .w(px(SIDEBAR_WIDTH))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .bg(theme.chrome)
            .pt(px(16.))
            .pr(px(PAD_RIGHT))
            .pb(px(8.))
            .pl(px(PAD_LEFT))
            .font_family(theme.sans)
            .child(self.nav(theme, cx))
            .child(segments)
            .when(self.load_failed, |sidebar| {
                sidebar.child(
                    nav_row("sidebar-retry", theme)
                        .focus_hover()
                        .child("Couldn't load lists. Try again")
                        .on_click(cx.listener(|sidebar, _: &ClickEvent, _, cx| sidebar.reload(cx))),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .mx(px(-2.))
                    .overflow_hidden()
                    .child(track),
            )
            .child(self.footer(theme, cx))
            .children(dialog)
            .children(project_dialog)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_contracts::conversations::transcript::TranscriptMessage;

    #[gpui::test]
    fn failed_refresh_keeps_lists_and_previews_until_a_success(cx: &mut gpui::TestAppContext) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        cx.update(|cx| cx.set_global(net::Runtime(runtime.handle().clone())));
        let session = Session {
            machine: None,
            connection: kanto_client::http::HttpConnection::new("http://127.0.0.1:9", "test")
                .unwrap()
                .into(),
            runtime_id: "test".into(),
        };
        let live = cx.new(|cx| Live::new(session.clone(), || Some(Vec::new()), cx));
        let sidebar = cx.new(|cx| Sidebar::new(session, live, cx));
        sidebar.update(cx, |sidebar, cx| {
            let mut bot_chat = chat(1, "", &["bot"]);
            bot_chat.project_id = Some(1);
            let group_chat = chat(2, "", &["bot", "other"]);
            let page = ChatPage {
                chats: vec![bot_chat.clone(), group_chat.clone()],
                ..Default::default()
            };
            let listing = Listing {
                projects: vec![StoredProject {
                    made_by: None,
                    id: 1,
                    title: "Project".into(),
                    location: None,
                }],
                bots: vec![serde_json::from_value(serde_json::json!({
                    "id": "bot", "name": "Bot", "icon": "", "instructions": "",
                    "agent_id": "", "provider": "", "model": "",
                    "thinking_variant": "", "created_at": 0
                }))
                .unwrap()],
                chats: page.clone(),
            };
            sidebar.on_loaded(Err(ClientError::Offline), cx);
            assert!(!sidebar.loaded);
            assert!(sidebar.load_failed);

            sidebar.on_loaded(Ok(listing.clone()), cx);
            assert!(sidebar.loaded);
            assert!(!sidebar.load_failed);
            assert!(sidebar.previews.is_empty(), "lists publish before previews");
            sidebar.threads.insert("bot".into(), Some(1));
            sidebar.previews.insert(1, "Last words".into());
            sidebar.previews.insert(2, "Group preview".into());
            sidebar.selected = Some(1);

            sidebar.on_loaded(Err(ClientError::Offline), cx);
            assert_eq!(sidebar.projects, listing.projects);
            assert_eq!(sidebar.bots, listing.bots);
            assert_eq!(sidebar.chats, listing.chats);
            assert_eq!(sidebar.project_chats[&1].chats, [bot_chat]);
            assert_eq!(sidebar.threads["bot"], Some(1));
            assert_eq!(sidebar.previews[&1], "Last words");
            assert_eq!(sidebar.previews[&2], "Group preview");
            assert_eq!(sidebar.groups, [group_chat]);
            assert_eq!(sidebar.selected, Some(1));

            sidebar.on_loaded(Ok(Listing::default()), cx);
            assert!(sidebar.projects.is_empty() && sidebar.bots.is_empty());
            assert!(sidebar.chats.chats.is_empty() && sidebar.project_chats.is_empty());
            assert!(sidebar.threads.is_empty() && sidebar.groups.is_empty());
            assert!(sidebar.previews.is_empty());
            assert!(sidebar.loaded);
        });
    }

    #[gpui::test]
    fn rejected_removal_keeps_the_bot_and_chats(cx: &mut gpui::TestAppContext) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        cx.update(|cx| {
            cx.set_global(net::Runtime(runtime.handle().clone()));
            crate::toast::install(cx);
        });
        let session = Session {
            machine: None,
            connection: kanto_client::http::HttpConnection::new("http://127.0.0.1:9", "test")
                .unwrap()
                .into(),
            runtime_id: "test".into(),
        };
        let live = cx.new(|cx| Live::new(session.clone(), || Some(Vec::new()), cx));
        let sidebar = cx.new(|cx| Sidebar::new(session, live, cx));
        sidebar.update(cx, |sidebar, cx| {
            let bot: Bot = serde_json::from_value(serde_json::json!({
                "id": "bot", "name": "Bot", "icon": "", "instructions": "",
                "agent_id": "", "provider": "", "model": "",
                "thinking_variant": "", "created_at": 0
            }))
            .unwrap();
            let saved = chat(1, "", &["bot"]);
            sidebar.bots.push(bot.clone());
            sidebar.chats.chats.push(saved.clone());
            let token: Rc<str> = Rc::from(bot.id.as_str());
            sidebar.removing = Some(RemoveConfirmation {
                bot: token.clone(),
                name: bot.name.clone(),
                session: sidebar.session.clone(),
                cancel: cx.focus_handle(),
                remove: cx.focus_handle(),
                sending: true,
                goes: None,
            });
            sidebar.finish_remove(
                "test",
                &token,
                Err("distinctive raw delete rejection".into()),
                cx,
            );
            assert_eq!(sidebar.bots, [bot]);
            assert_eq!(sidebar.chats.chats, [saved]);
            let confirm = sidebar.removing.as_ref().unwrap();
            assert!(!confirm.sending);
            assert_eq!(
                crate::toast::shown(cx).as_deref(),
                Some("Couldn't delete the bot.")
            );
            sidebar.close_remove(cx);
            sidebar.finish_remove("test", &token, Err("late rejection".into()), cx);
            assert!(sidebar.removing.is_none());
        });
    }

    #[gpui::test]
    fn switching_machines_drops_the_old_bot_confirmation(cx: &mut gpui::TestAppContext) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        cx.update(|cx| cx.set_global(net::Runtime(runtime.handle().clone())));
        let session = |id: &str| Session {
            connection: kanto_client::http::HttpConnection::new("http://127.0.0.1:9", "test")
                .unwrap()
                .into(),
            runtime_id: id.into(),
            machine: Some(id.into()),
        };
        let live = cx.new(|cx| Live::new(session("a"), || None, cx));
        let sidebar = cx.new(|cx| Sidebar::new(session("a"), live, cx));
        sidebar.update(cx, |sidebar, cx| {
            sidebar.removing = Some(RemoveConfirmation {
                bot: Rc::from("shared-id"),
                name: "Bot".into(),
                session: session("a"),
                cancel: cx.focus_handle(),
                remove: cx.focus_handle(),
                sending: false,
                goes: None,
            });
            sidebar.set_machine(session("b"), cx);
            assert!(sidebar.removing.is_none());
        });
    }

    #[test]
    fn sidebar_tab_keys_clamp_and_jump_to_the_ends() {
        assert_eq!(Mode::Chats.tab_key("right"), Some(Mode::Chats));
        assert_eq!(Mode::Bots.tab_key("left"), Some(Mode::Bots));
        assert_eq!(Mode::Projects.tab_key("home"), Some(Mode::Bots));
        assert_eq!(Mode::Projects.tab_key("end"), Some(Mode::Chats));
        assert_eq!(Mode::Bots.tab_key("right"), Some(Mode::Projects));
        assert_eq!(Mode::Chats.tab_key("left"), Some(Mode::Projects));
        assert_eq!(Mode::Projects.tab_key("enter"), Some(Mode::Projects));
        assert_eq!(Mode::Projects.tab_key("space"), Some(Mode::Projects));
    }

    #[test]
    fn chat_move_uses_the_visible_neighbour_and_revision() {
        let page = ChatPage {
            project_count: None,
            solo_threads: Vec::new(),
            chats: vec![chat(1, "", &[]), chat(2, "", &[]), chat(3, "", &[])],
            revision: 7,
            next: None,
        };
        assert_eq!(
            move_plan(&page, 2, false),
            Some(ChatPlacement {
                chat_id: 2,
                anchor_id: 1,
                after: false,
                revision: 7
            })
        );
        assert_eq!(
            move_plan(&page, 2, true),
            Some(ChatPlacement {
                chat_id: 2,
                anchor_id: 3,
                after: true,
                revision: 7
            })
        );
        assert_eq!(move_plan(&page, 1, false), None);
        assert_eq!(move_plan(&page, 3, true), None);
    }

    #[test]
    fn add_project_reads_names_paths_and_links_as_the_mock() {
        assert_eq!(project::folder_name("  My New App! "), "my-new-app");
        assert_eq!(project::folder_name("***"), "");
        assert_eq!(project::typed_path("~/dev/"), Some("~/dev".into()));
        assert_eq!(project::typed_path("/srv"), Some("/srv".into()));
        assert_eq!(project::typed_path("~/a/../b"), None);
        assert_eq!(project::typed_path("notes"), None);
        assert_eq!(project::parent_path("~/dev/kanto"), Some("~/dev".into()));
        assert_eq!(project::parent_path("~/dev"), Some("~".into()));
        assert_eq!(project::parent_path("/srv"), Some("/".into()));
        assert_eq!(project::parent_path("~"), None);
        assert_eq!(
            project::repository_from_url("https://github.com/owner/repo.git"),
            Some("repo".into())
        );
        assert_eq!(
            project::repository_from_url("git@github.com:owner/tool"),
            Some("tool".into())
        );
        assert_eq!(
            project::repository_from_url("https://github.com/repo"),
            None
        );
        assert_eq!(project::repository_from_url("not a link"), None);
        assert_eq!(
            project::owner_repo(" owner/repo "),
            Some("owner/repo".into())
        );
        assert_eq!(project::owner_repo("owner"), None);
        assert_eq!(project::tilde(Some("/home/me"), "/home/me/dev/"), "~/dev");
        assert_eq!(project::tilde(Some("/home/me"), "/home/me"), "~");
        assert_eq!(project::tilde(Some("/home/me"), "/home/meow"), "/home/meow");
    }

    fn entry(role: &str, content: &str) -> TranscriptEntry {
        TranscriptEntry {
            signed_out: None,
            message: TranscriptMessage {
                created_at: None,
                reminder_prompt_names: Vec::new(),
                sender: None,
                steered: false,
                attachments: Vec::new(),
                id: 1,
                chat_id: 1,
                role: role.into(),
                content: content.into(),
                tool_name: None,
                tool_title: None,
                tool_target: None,
                tool_success: None,
                tool_presentation_json: None,
                bot_id: None,
            },
            content_chars: content.chars().count() as u64,
            tool_call_id: None,
            presentation_deferred: false,
            usage_limit: None,
            failed_run: None,
        }
    }

    fn chat(id: i64, at: &str, bots: &[&str]) -> StoredChatSummary {
        StoredChatSummary {
            started_by: None,
            running_since: None,
            queued: false,
            unread: 0,
            order: None,
            id,
            title: format!("Chat {id}"),
            updated_at: at.into(),
            seen_through: None,
            last_message_id: None,
            project_id: None,
            bot_ids: bots.iter().map(|bot| (*bot).into()).collect(),
            limited: false,
            resets_at: None,
            stop: None,
        }
    }

    #[test]
    fn sidebar_bot_row_shows_the_last_thing_said_on_one_line() {
        let entries = [
            entry("user", "Check the **tests**"),
            entry(
                "assistant",
                "## Done\n\nC#   and `src/foo_bar.rs` pass arr[1] > 0.",
            ),
            entry("tool", "ls -la"),
            entry("assistant", "  "),
        ];
        assert_eq!(
            last_said(&entries).map(|(_, text)| text).as_deref(),
            Some("## Done C# and `src/foo_bar.rs` pass arr[1] > 0.")
        );
        assert_eq!(last_said(&entries[2..]), None);
    }

    #[test]
    fn a_group_is_ordered_by_your_last_message_not_a_schedules() {
        let mut yours = entry("user", "Compare the plans");
        yours.message.created_at = Some(100);
        let mut answer = entry("assistant", "Done.");
        answer.message.created_at = Some(200);
        let mut scheduled = entry("user", "Morning price check");
        scheduled.message.created_at = Some(300);
        scheduled.message.sender = Some(MessageSender::Schedule {
            schedule_id: "morning".into(),
        });
        assert_eq!(last_asked(&[yours, answer.clone(), scheduled]), Some(100));
        assert_eq!(last_asked(&[answer]), None);
    }

    #[test]
    fn sidebar_group_row_names_who_said_the_first_sentence() {
        let mut said = entry("assistant", "Will do. I'll post it here by 20:00.");
        said.message.bot_id = Some("orion".into());
        let names = HashMap::from([("orion".to_owned(), "Orion".to_owned())]);
        let entries = [entry("user", "Who takes the post?"), said];
        assert_eq!(row_preview(&entries, &names, true), "Orion: Will do.");
        assert_eq!(row_preview(&entries, &names, false), "Will do.");
        assert_eq!(
            row_preview(&entries[..1], &names, true),
            "You: Who takes the post?"
        );
        assert_eq!(first_sentence("v1.2 ships"), "v1.2 ships");
        assert_eq!(first_sentence("Done! Next"), "Done!");
    }

    #[test]
    fn sidebar_bot_unread_pill_caps_at_ninety_nine() {
        assert_eq!(unread_label(1), "1");
        assert_eq!(unread_label(99), "99");
        assert_eq!(unread_label(100), "99+");
    }

    #[test]
    fn sidebar_bot_detail_says_working_then_last_words_then_none() {
        assert_eq!(
            bot_detail(
                Some("Done."),
                false,
                Some(crate::live::run_line("Morning price check", false))
            )
            .as_deref(),
            Some("Running · Morning price check")
        );
        assert_eq!(
            bot_detail(
                None,
                false,
                Some(crate::live::run_line("Weekly check", true))
            )
            .as_deref(),
            Some("Queued · Weekly check")
        );
        assert_eq!(
            bot_detail(Some("Done."), false, None).as_deref(),
            Some("Done.")
        );
        assert_eq!(bot_detail(Some(""), false, None), None);
        assert_eq!(bot_detail(None, false, None), None);
        assert_eq!(
            bot_detail(None, true, None).as_deref(),
            Some("No chats yet")
        );
    }

    #[test]
    fn sidebar_groups_are_chats_with_several_bots_newest_first() {
        let chats = [
            chat(1, "2026-11-14 10:00:00", &["a", "b"]),
            chat(2, "2026-11-14 11:00:00", &["a"]),
            chat(3, "2026-11-14 12:00:00", &["b", "c", "a"]),
            chat(4, "2026-11-14 13:00:00", &[]),
        ];
        let ids: Vec<i64> = groups(&chats).iter().map(|chat| chat.id).collect();
        assert_eq!(ids, [3, 1]);
    }

    #[test]
    fn only_project_rows_are_nested() {
        assert!(Place::ProjectPreview.nested());
        assert!(!Place::Chats.nested());
    }

    #[test]
    fn sidebar_untitled_chats_get_a_placeholder() {
        assert_eq!(display_title("  "), "Untitled chat");
        assert_eq!(display_title("Plan"), "Plan");
    }
}
