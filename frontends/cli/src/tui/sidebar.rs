//! Left navigation owns only focus, geometry and an existing scoped Palette.
//! Backend catalogs, search tickets and deliberate picks remain Palette-owned.
use super::events::RequestOwner;
use super::palette::{Palette, PaletteStamp, PickerScope};
use super::projection::PickerKind;
use super::tool_copy::ClipboardRequest;
use kanto_contracts::runs::{history::RunPage, RunLifecycleState};
use kanto_contracts::{
    attention::{AttentionFeed, AttentionKind},
    conversations::{
        browse::{ChatCursor, ChatGroup, ChatPageRequest},
        sessions::StoredChatSummary,
    },
};
use kanto_frontend_shared::presentation::row_status::{self, RowStatus, Shown};
use ratatui::layout::Rect;
use std::collections::{HashMap, HashSet};

pub(super) struct ChatMetadata {
    pub summary: StoredChatSummary,
    pub state: Option<RunLifecycleState>,
}

pub(crate) struct BotChat {
    pub chat: kanto_contracts::conversations::sessions::StoredChatSummary,
    pub solo_bot: Option<String>,
    pub active: bool,
    pub status: RowStatus,
}

pub(super) async fn bot_catalog(
    session: &crate::connection::Session,
    after: Option<ChatCursor>,
) -> Result<super::palette::PickerData, ClientError> {
    use kanto_client::{bots::BotConnection, conversations::ConversationConnection};

    let connection = session.connection();
    let (bots, page, runs) = tokio::join!(
        connection.bots(),
        connection.chat_page(ChatPageRequest {
            group: ChatGroup::BotThreads,
            query: String::new(),
            after,
            limit: 100,
        }),
        recent_runs(session),
    );
    let bots = bots?;
    // The bot list still works when chat metadata or group browsing is unavailable.
    let page = page.unwrap_or_default();
    let runs = runs.unwrap_or_default();
    let chats = page
        .chats
        .into_iter()
        .chain(page.solo_threads)
        .filter_map(|chat| {
            let solo_bot = match chat.bot_ids.as_slice() {
                [bot] => Some(bot.clone()),
                [_, _, ..] => None,
                [] => return None,
            };
            let active = chat_state(&runs, chat.id).is_some_and(RunLifecycleState::is_active);
            Some(BotChat {
                chat,
                solo_bot,
                active,
                status: RowStatus::Idle,
            })
        })
        .collect();
    Ok(super::palette::PickerData::SidebarBots(
        bots, chats, page.next,
    ))
}

struct SidebarPush {
    session: crate::connection::Session,
    updates: tokio::sync::mpsc::Receiver<Result<(), ClientError>>,
    _cancel: tokio::sync::oneshot::Sender<()>,
}

async fn recent_runs(session: &crate::connection::Session) -> Result<RunPage, ClientError> {
    use kanto_client::runs::RunHistoryConnection;
    use kanto_contracts::runs::history::{RunListRequest, MAX_PAGE};
    session
        .connection()
        .list_runs(RunListRequest {
            from: 0,
            to: now().saturating_add(1),
            before: None,
            limit: MAX_PAGE,
            active_only: false,
        })
        .await
}

fn chat_state(runs: &RunPage, chat_id: i64) -> Option<RunLifecycleState> {
    let roots = || {
        runs.runs
            .iter()
            .filter(|run| run.chat_id == chat_id && run.parent_run_id.is_none())
    };
    roots()
        .find(|run| run.status.is_active())
        .or_else(|| roots().next())
        .map(|run| run.status)
}

fn status_from(feed: Option<&AttentionFeed>, chat: &StoredChatSummary, running: bool) -> RowStatus {
    let empty = AttentionFeed {
        rows: Vec::new(),
        count: 0,
    };
    // A BotAsk can only come from a bot chat, including in Chats and in its tab.
    row_status::row_status(&row_status::facts_from(
        feed.unwrap_or(&empty),
        chat,
        running,
    ))
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |time| time.as_secs() as i64)
}

pub(super) fn local_date(timestamp: i64, zone: &jiff::tz::TimeZone) -> Option<jiff::civil::Date> {
    Some(
        jiff::Timestamp::from_second(timestamp)
            .ok()?
            .to_zoned(zone.clone())
            .date(),
    )
}

pub(super) const BOT_OPEN_FAILURE: &str = "Couldn't open the chat.";
pub(super) const SECTION_LABELS: [&str; 3] = ["Bots", "Projects", "Chats"];
pub(super) const SECTIONS: [PickerScope; 3] = [
    PickerScope::Bots,
    PickerScope::Picker(PickerKind::Projects),
    PickerScope::Picker(PickerKind::Chats),
];

#[derive(Default)]
struct RowStatuses {
    feed: Option<AttentionFeed>,
    summaries: HashMap<i64, StoredChatSummary>,
    runs: RunPage,
    shown: HashMap<i64, Shown>,
    clock: Option<std::time::Instant>,
    loading: bool,
    dirty: bool,
    seen: Option<SeenChat>,
    seen_through: i64,
    seen_failures: HashSet<String>,
    refused_through: i64,
    refused_failures: HashSet<String>,
    seen_pending: bool,
    seen_retry_at: Option<std::time::Instant>,
    spinner: usize,
    reduced_motion: bool,
}

type SeenChat = (super::TabId, u64, i64);

pub(super) struct SeenReply {
    session: crate::connection::Session,
    chat: SeenChat,
    through: Option<(i64, Result<(), ClientError>)>,
    failures: Vec<(String, Result<(), ClientError>)>,
}

pub(super) struct Sidebar {
    /// Retained open state. A narrow rail is painted only while focused.
    pub visible: bool,
    pub focused: bool,
    pub tabs_focused: bool,
    pub action_focused: Option<usize>,
    pub palette: Palette,
    pub owner: Option<RequestOwner>,
    pub scope: PickerScope,
    pub group: ChatGroup,
    pub group_title: Option<String>,
    pub back: Vec<(PickerScope, ChatGroup, Option<String>)>,
    pub painted: Option<PaintedNavigation>,
    pub pending_bot: Option<RequestOwner>,
    notice: Option<String>,
    pub draw_time: i64,
    pub chats: HashMap<i64, ChatMetadata>,
    pub bot_chats: HashMap<String, i64>,
    statuses: RowStatuses,
    push: Option<SidebarPush>,
    stopped_push: Option<crate::connection::Session>,
    dirty: bool,
    refreshing: bool,
    generation: u64,
}
impl Default for Sidebar {
    fn default() -> Self {
        Self {
            visible: false,
            focused: false,
            tabs_focused: false,
            action_focused: None,
            palette: Palette::default(),
            owner: None,
            // Chats first, like the graphical sidebar.
            scope: PickerScope::Picker(PickerKind::Chats),
            group: ChatGroup::All,
            group_title: None,
            back: Vec::new(),
            painted: None,
            pending_bot: None,
            notice: None,
            draw_time: 0,
            chats: HashMap::new(),
            bot_chats: HashMap::new(),
            statuses: RowStatuses::default(),
            push: None,
            stopped_push: None,
            dirty: false,
            refreshing: false,
            generation: 0,
        }
    }
}
impl Sidebar {
    pub(super) fn status_for(&self, id: i64) -> RowStatus {
        self.statuses
            .shown
            .get(&id)
            .map_or(RowStatus::Idle, |shown| shown.status)
    }

    pub(super) fn glyph(&self, status: RowStatus) -> char {
        if status == RowStatus::Working && !self.statuses.reduced_motion {
            ['◐', '◓', '◑', '◒'][self.statuses.spinner]
        } else {
            status.glyph()
        }
    }

    pub fn geometry(&self, area: Rect) -> NavigationGeometry {
        let geometry = NavigationGeometry::calculate(area, self.visible);
        if geometry.narrow && !self.focused {
            NavigationGeometry::calculate(area, false)
        } else {
            geometry
        }
    }
    pub fn remember(&mut self) {
        if self.back.len() == 32 {
            self.back.remove(0);
        }
        self.back
            .push((self.scope, self.group.clone(), self.group_title.clone()));
    }
    fn day(&self, index: usize, now: i64, zone: &jiff::tz::TimeZone) -> Option<&'static str> {
        use kanto_frontend_shared::presentation::relative_time::parse_timestamp;
        if self.scope != PickerKind::Chats.into() {
            return None;
        }
        let chat = self.chats.get(&self.palette.sidebar_chat_id(index)?)?;
        let timestamp = parse_timestamp(&chat.summary.updated_at)?;
        let today = local_date(now, zone)?;
        let date = local_date(timestamp, zone)?;
        Some(if date >= today {
            "Today"
        } else if date.checked_add(jiff::Span::new().days(1)).ok() == Some(today) {
            "Yesterday"
        } else {
            "Earlier"
        })
    }

    pub(super) fn row_slots(
        &self,
        height: u16,
        now: i64,
    ) -> Vec<(u16, Option<&'static str>, usize)> {
        self.row_slots_in(height, now, &jiff::tz::TimeZone::system())
    }

    pub(super) fn row_slots_in(
        &self,
        height: u16,
        now: i64,
        zone: &jiff::tz::TimeZone,
    ) -> Vec<(u16, Option<&'static str>, usize)> {
        let row_height = if self.scope == PickerScope::Bots {
            2
        } else {
            1
        };
        let mut slots = Vec::new();
        let mut offset = 0;
        let mut previous = None;
        for (index, _) in self.palette.rows().iter().enumerate() {
            let day = self.day(index, now, zone);
            let header = day.filter(|day| Some(*day) != previous);
            if offset + row_height + u16::from(header.is_some()) > height {
                break;
            }
            slots.push((offset, header, index));
            offset += row_height + u16::from(header.is_some());
            previous = day;
        }
        slots
    }
    pub fn status(&self) -> &str {
        if let Some(notice) = &self.notice {
            notice
        } else if self.refreshing || self.pending_bot.is_some() {
            ""
        } else {
            let status = self.palette.sidebar_status();
            if self.stopped_push.is_some() && matches!(status, "" | "Nothing here yet") {
                return "Live updates unavailable. Press F5 to retry.";
            }
            // Empty copy belongs to this scoped list, not the shared picker.
            if status == "Nothing here yet" {
                match self.scope {
                    PickerScope::Bots => "No bots yet.",
                    PickerScope::Picker(PickerKind::Chats) => match self.group {
                        ChatGroup::Project(_) => "No chats in this project yet.",
                        _ => "No chats yet.",
                    },
                    _ => "",
                }
            } else {
                status
            }
        }
    }
}

/// One calculation feeds render, hit testing AND workspace polling. The wide
/// rail reserves cells; a narrow navigation surface covers the underlying body.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct NavigationGeometry {
    pub toggle: Rect,
    pub tabs: Rect,
    pub status: Rect,
    pub remaining: Rect,
    pub rail: Option<Rect>,
    pub narrow: bool,
}
impl NavigationGeometry {
    pub fn calculate(area: Rect, visible: bool) -> Self {
        let area = Rect::new(
            area.x,
            area.y,
            area.width.min(u16::MAX - area.x),
            area.height.min(u16::MAX - area.y),
        );
        if area.is_empty() {
            return Self {
                remaining: area,
                ..Default::default()
            };
        }
        let header = 1;
        let toggle_width = if area.width >= 12 {
            11
        } else {
            2.min(area.width)
        };
        let toggle = Rect::new(area.x, area.y, toggle_width, header);
        let status_height = u16::from(area.height >= 5);
        let status = Rect::new(
            area.x,
            area.bottom() - status_height,
            area.width,
            status_height,
        );
        let body = Rect::new(
            area.x,
            area.y + header,
            area.width,
            area.height - header - status_height,
        );
        let narrow = visible && (area.width < 110 || body.height < 9);
        let rail = visible.then(|| {
            if narrow {
                body
            } else {
                Rect::new(body.x, body.y, (body.width / 4).clamp(26, 32), body.height)
            }
        });
        let tab_x = if narrow {
            toggle.right()
        } else {
            rail.map_or(toggle.right(), |rail| rail.right())
        };
        let tabs = Rect::new(tab_x, area.y, area.right() - tab_x, header);
        let remaining = match rail {
            Some(rail) if !narrow => {
                Rect::new(rail.right(), body.y, body.width - rail.width, body.height)
            }
            _ => body,
        };
        Self {
            toggle,
            tabs,
            status,
            remaining,
            rail,
            narrow,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct RailGeometry {
    pub new_chat: Rect,
    pub sections: [Rect; 3],
    pub search: Rect,
    pub query: Rect,
    pub rows: Rect,
    pub status: Rect,
    pub help: Rect,
    pub back: Rect,
}
impl RailGeometry {
    pub fn calculate(area: Rect) -> Self {
        let area = Rect::new(
            area.x,
            area.y,
            area.width.min(u16::MAX - area.x),
            area.height.min(u16::MAX - area.y),
        );
        // Outer border cells are never hit rows.
        let inner = Rect::new(
            area.x + area.width.min(1),
            area.y + area.height.min(1),
            area.width.saturating_sub(2),
            area.height.saturating_sub(2),
        );
        let row = |offset: u16, height: u16| {
            Rect::new(
                inner.x,
                inner.y.saturating_add(offset.min(inner.height)),
                inner.width,
                height.min(inner.height.saturating_sub(offset)),
            )
        };
        let category = row(3, 1);
        let category_width = category.width.min(30);
        // Size each section to its label and share the spare cells, so a long
        // label ("Projects") never runs into its neighbour.
        let labels = SECTION_LABELS.map(|label| label.len() as u16);
        let spare = category_width.saturating_sub(labels.iter().sum());
        let mut x = category.x;
        let sections = std::array::from_fn(|index| {
            let extra = spare / 3 + u16::from((index as u16) < spare % 3);
            let width = (labels[index] + extra).min(category.right().saturating_sub(x));
            let rect = Rect::new(x, category.y, width, category.height);
            x += width;
            rect
        });
        let search = row(1, 1);
        let offset = search.width.min(2);
        let query = Rect::new(
            search.x + offset,
            search.y,
            search.width - offset,
            search.height,
        );
        let hint_row = inner.height.saturating_sub(1);
        let status_row = hint_row.saturating_sub(3).max(5).min(hint_row);
        let rows = row(5, status_row.saturating_sub(5));
        // Notices and hints line up with row labels, past the "› " marker.
        let indent = |r: Rect| {
            let inset = if r.width >= 12 { 2 } else { 0 };
            Rect::new(r.x + inset, r.y, r.width - inset, r.height)
        };
        let status = indent(row(
            status_row,
            if status_row >= 5 {
                hint_row - status_row
            } else {
                0
            },
        ));
        let help = indent(row(hint_row, u16::from(hint_row >= 5)));
        let back = Rect::new(
            help.x,
            help.y,
            6.min(help.width),
            u16::from(help.width >= 6) * help.height,
        );
        Self {
            new_chat: row(0, 1),
            sections,
            search,
            query,
            rows,
            status,
            help,
            back,
        }
    }
}

pub(super) fn machine_tab(area: Rect, label: &str) -> Option<Rect> {
    use unicode_width::UnicodeWidthStr;
    let width = label.width().min(24) as u16;
    (width > 0 && area.width >= width + 22)
        .then(|| Rect::new(area.right() - width - 1, area.y, width, 1))
}

pub(super) struct PaintedNavigation {
    pub geometry: NavigationGeometry,
    pub owner: RequestOwner,
    pub stamp: Option<PaletteStamp>,
}
pub(super) fn contains(rect: Rect, x: u16, y: u16) -> bool {
    x >= rect.x && x < rect.right() && y >= rect.y && y < rect.bottom()
}

// Root coordination uses the SAME retained-session read ledger, but a distinct
// completion lane and Palette from commands/models/settings/copy overlays.
use super::palette::{CapturedPick, PaletteInput, PickerReply};
use super::{Completion, FocusTarget, PaletteAction, RequestKind, TuiApp, UiIntent};
use crossterm::event::{Event, KeyCode, KeyModifiers, MouseButton, MouseEventKind};
use kanto_client::{bots::BotConnection, connection::ClientError};

impl TuiApp {
    fn sidebar_invalidate_bot(&mut self) {
        self.sidebar.notice = None;
        self.sidebar.generation = self
            .sidebar
            .generation
            .checked_add(1)
            .expect("navigation generation exhausted");
        if let Some(owner) = self.sidebar.pending_bot.take() {
            let _ = self.sessions.finish_request(&owner);
        }
    }
    pub(super) fn sidebar_prompt_focus(&mut self) {
        self.sidebar_invalidate_bot();
        self.sidebar.action_focused = None;
        self.sidebar.focused = false;
        self.selected_mut().transcript.focus = FocusTarget::Composer;
    }
    pub(super) fn close_sidebar(&mut self) {
        self.sidebar_invalidate_bot();
        self.sidebar.visible = false;
        self.sidebar.statuses.dirty = true;
        self.sidebar.action_focused = None;
        self.sidebar.chats.clear();
        self.sidebar.bot_chats.clear();
        self.sidebar.dirty = false;
        self.sidebar.focused = false;
        self.selected_mut().transcript.focus = FocusTarget::Composer;
        self.sidebar.palette.close();
        if let Some(owner) = self.sidebar.owner.take() {
            let _ = self.sessions.finish_request(&owner);
        }
    }
    pub(super) fn refresh_sidebar(&mut self) -> anyhow::Result<()> {
        if !self.sidebar.visible {
            return Ok(());
        }
        if self.independent_attention() {
            self.sidebar.statuses.dirty = true;
        }
        self.sidebar_subscribe();
        self.sidebar.refreshing = false;
        self.sidebar_invalidate_bot();
        self.sidebar.chats.clear();
        self.sidebar.bot_chats.clear();
        self.sidebar.palette.close();
        if let Some(owner) = self.sidebar.owner.take() {
            let _ = self.sessions.finish_request(&owner);
        }
        let owner = self
            .sessions
            .capture_request(self.selected_id(), RequestKind::View)?;
        let mut context = self.picker_context(true);
        context.chat_group = self.sidebar.group.clone();
        let request = self
            .sidebar
            .palette
            .open(self.sidebar.scope, owner.clone(), context);
        self.sidebar.owner = Some(owner);
        self.spawn_sidebar(request);
        Ok(())
    }
    fn spawn_sidebar(&self, request: Option<super::palette::PickerRequest>) {
        if let Some(request) = request {
            let sender = self.sender.clone();
            if let Some(runtime) = self.state.runtime.clone() {
                runtime.spawn(async move {
                    use kanto_client::attention::AttentionConnection;
                    let session = request.ticket.owner.session.clone();
                    let mut reply = request.load().await;
                    if let Ok(super::palette::PickerData::Chats(page)) = reply.result {
                        // One bounded read per catalog refresh, never per row. Missing
                        // history (including an omitted older run) stays unknown.
                        let runs = recent_runs(&session).await.unwrap_or_default();
                        reply.result = Ok(super::palette::PickerData::SidebarChats(page, runs));
                    }
                    let feed = if matches!(
                        &reply.result,
                        Ok(super::palette::PickerData::SidebarBots(..)
                            | super::palette::PickerData::SidebarChats(..))
                    ) {
                        session.connection().attention().await.ok()
                    } else {
                        None
                    };
                    let _ = sender.send(Completion::Sidebar(reply, feed));
                });
            } else {
                let _ = sender.send(Completion::Sidebar(
                    PickerReply {
                        ticket: request.ticket,
                        result: Err(ClientError::Offline),
                    },
                    None,
                ));
            }
        }
    }
    pub(super) fn open_sidebar(&mut self, scope: Option<PickerScope>) -> anyhow::Result<()> {
        if let Some(scope) = scope {
            anyhow::ensure!(
                SECTIONS.contains(&scope),
                "Only Bots, Projects and Chats belong in navigation"
            );
            if self.sidebar.scope != scope {
                self.sidebar.remember();
            }
            self.sidebar.scope = scope;
            self.sidebar.group = ChatGroup::All;
            self.sidebar.group_title = None;
        }
        self.sidebar.visible = true;
        self.sidebar.focused = true;
        self.sidebar.tabs_focused = false;
        self.sidebar.action_focused = None;
        self.refresh_sidebar()
    }
    pub(super) fn toggle_sidebar(&mut self) -> anyhow::Result<()> {
        if self.sidebar.visible {
            self.close_sidebar();
            Ok(())
        } else {
            self.open_sidebar(None)
        }
    }
    pub(super) fn sidebar_completion(
        &mut self,
        mut reply: PickerReply,
        feed: Option<AttentionFeed>,
    ) {
        let owner = reply.ticket.owner.clone();
        if !self.sidebar.visible {
            return;
        }
        let current = self.sessions.with_request(&owner, |chat| {
            (
                chat.id(),
                chat.session().clone(),
                chat.selection_generation(),
                chat.chat_id(),
            )
        });
        if let Some((id, session, generation, chat)) = current {
            if id == self.selected_id() {
                if let Err(error) = &reply.result {
                    if self
                        .sidebar
                        .palette
                        .sidebar_read_failed(&reply.ticket, error)
                    {
                        self.sidebar.refreshing = false;
                        if self.sidebar.palette.rows().is_empty() {
                            self.sidebar.chats.clear();
                            self.sidebar.bot_chats.clear();
                        }
                    }
                    return;
                }
                let mut bot_chats = HashMap::new();
                let metadata = match &mut reply.result {
                    Ok(super::palette::PickerData::SidebarBots(_, chats, _)) => {
                        for chat in chats.iter() {
                            if let Some(bot) = &chat.solo_bot {
                                bot_chats.insert(bot.clone(), chat.chat.id);
                            }
                        }
                        let effective = feed.as_ref().or(self.sidebar.statuses.feed.as_ref());
                        chats
                            .iter_mut()
                            .map(|chat| {
                                chat.status = status_from(effective, &chat.chat, chat.active);
                                (
                                    chat.chat.id,
                                    ChatMetadata {
                                        summary: chat.chat.clone(),
                                        state: chat.active.then_some(RunLifecycleState::Running),
                                    },
                                )
                            })
                            .collect()
                    }
                    Ok(super::palette::PickerData::Chats(page)) => page
                        .chats
                        .iter()
                        .map(|chat| {
                            (
                                chat.id,
                                ChatMetadata {
                                    summary: chat.clone(),
                                    state: None,
                                },
                            )
                        })
                        .collect(),
                    Ok(super::palette::PickerData::SidebarChats(page, runs)) => page
                        .chats
                        .iter()
                        .map(|chat| {
                            (
                                chat.id,
                                ChatMetadata {
                                    summary: chat.clone(),
                                    state: chat_state(runs, chat.id),
                                },
                            )
                        })
                        .collect(),
                    _ => HashMap::new(),
                };
                if self
                    .sidebar
                    .palette
                    .apply(reply, id, &session, generation, chat)
                {
                    self.sidebar.chats = metadata;
                    self.sidebar.bot_chats = bot_chats;
                    if let Some(feed) = feed {
                        self.sidebar.statuses.feed = Some(feed);
                    }
                    self.sidebar.refreshing = false;
                }
            }
        }
    }
    pub(super) fn sidebar_bot_completion(
        &mut self,
        owner: RequestOwner,
        generation: u64,
        result: Result<Option<i64>, ClientError>,
    ) -> anyhow::Result<()> {
        let pending = self.sidebar.pending_bot.as_ref().is_some_and(|pending| {
            pending.tab == owner.tab && pending.request_generation == owner.request_generation
        });
        let current = pending
            && self.sidebar.visible
            && generation == self.sidebar.generation
            && owner.tab == self.selected_id()
            && self.sessions.with_request(&owner, |_| ()).is_some();
        let _ = self.sessions.finish_request(&owner);
        if pending {
            self.sidebar.pending_bot = None;
        }
        if !current {
            return Ok(());
        }
        self.sidebar.notice = None;
        match result {
            Ok(Some(id)) if id > 0 => {
                let narrow = self.sidebar.geometry(self.viewport).narrow;
                self.open_chat(id)?;
                if narrow {
                    self.close_sidebar();
                }
            }
            Ok(_) => self.sidebar_notice("This bot has no chats yet"),
            Err(_) => self.sidebar_notice(BOT_OPEN_FAILURE),
        }
        Ok(())
    }
    fn sidebar_notice(&mut self, message: &str) {
        self.sidebar.notice = Some(message.into());
    }

    pub(super) fn open_bot_chat(&mut self, id: String) -> anyhow::Result<()> {
        self.sidebar_invalidate_bot();
        let Some(runtime) = self.state.runtime.clone() else {
            self.sidebar_notice(BOT_OPEN_FAILURE);
            return Ok(());
        };
        let owner = self
            .sessions
            .capture_request(self.selected_id(), RequestKind::View)?;
        self.sidebar.pending_bot = Some(owner.clone());
        let generation = self.sidebar.generation;
        let sender = self.sender.clone();
        runtime.spawn(async move {
            let result = owner.session.connection().bot_thread(id).await;
            let _ = sender.send(Completion::SidebarBot(owner, generation, result));
        });
        Ok(())
    }
    fn sidebar_input(&mut self, input: PaletteInput) -> anyhow::Result<()> {
        if input.request.is_some() {
            self.sidebar.refreshing = false;
        }
        self.spawn_sidebar(input.request);
        if let Some(pick) = input.pick {
            let chat = self.selected();
            let id = chat.id();
            let session = chat.session().clone();
            let generation = chat.selection_generation();
            let chat_id = chat.chat_id();
            if let Some(pick) = self
                .sidebar
                .palette
                .take_pick(pick, id, &session, generation, chat_id)
            {
                self.apply_sidebar_pick(pick)?;
            }
        } else if input.closed {
            self.close_sidebar();
        }
        Ok(())
    }
    fn apply_sidebar_pick(&mut self, pick: CapturedPick) -> anyhow::Result<()> {
        let narrow = self.sidebar.geometry(self.viewport).narrow;
        match pick.action {
            PaletteAction::BrowseChats(group) => {
                self.sidebar.remember();
                self.sidebar.group_title =
                    matches!(group, ChatGroup::Project(_)).then_some(pick.label);
                self.sidebar.group = group;
                self.sidebar.scope = PickerKind::Chats.into();
                self.refresh_sidebar()?;
            }
            PaletteAction::Intent(UiIntent::OpenChat(id)) => {
                // open_chat refreshes the rail against the NEW exact retained
                // owner, never the captured old tab or dirty composer's project.
                if let Err(error) = self.open_chat(id) {
                    self.refresh_sidebar()?;
                    return Err(error);
                }
                self.selected_mut().set_title(pick.label);
                if narrow {
                    self.close_sidebar();
                }
            }
            PaletteAction::OpenBot(id) => {
                if let Some(chat) = self.sidebar.bot_chats.get(&id).copied() {
                    self.open_chat(chat)?;
                    if narrow {
                        self.close_sidebar();
                    }
                } else {
                    self.open_bot_chat(id)?;
                }
            }
            _ => {
                self.close_sidebar();
                self.status("Not available");
            }
        }
        Ok(())
    }
    fn sidebar_section(&mut self, scope: PickerScope) -> anyhow::Result<()> {
        self.sidebar.action_focused = None;
        if self.sidebar.scope != scope {
            self.sidebar.remember();
            self.sidebar.scope = scope;
            self.sidebar.group = ChatGroup::All;
            self.sidebar.group_title = None;
            self.refresh_sidebar()?;
        }
        self.sidebar.focused = true;
        Ok(())
    }
    fn sidebar_back(&mut self) -> anyhow::Result<()> {
        self.sidebar.tabs_focused = false;
        self.sidebar.action_focused = None;
        if let Some((scope, group, title)) = self.sidebar.back.pop() {
            self.sidebar.scope = scope;
            self.sidebar.group = group;
            self.sidebar.group_title = title;
            self.refresh_sidebar()?;
        } else {
            self.close_sidebar();
        }
        Ok(())
    }
    fn sidebar_subscribe(&mut self) {
        let session = self.selected().session().clone();
        if self
            .sidebar
            .push
            .as_ref()
            .is_some_and(|push| push.session.reply(Ok(())).into_current(&session).is_ok())
        {
            return;
        }
        if self
            .sidebar
            .stopped_push
            .as_ref()
            .is_some_and(|stopped| stopped.reply(Ok(())).into_current(&session).is_ok())
        {
            return;
        }
        self.sidebar.stopped_push = None;
        self.sidebar.push = None;
        self.sidebar.statuses = RowStatuses::default();
        let Some(runtime) = self.state.runtime.clone() else {
            return;
        };
        let (sender, updates) = tokio::sync::mpsc::channel(32);
        let (cancel, mut closed) = tokio::sync::oneshot::channel();
        self.sidebar.statuses.dirty = true;
        let completions = self.sender.clone();
        self.sidebar.push = Some(SidebarPush {
            session: session.clone(),
            updates,
            _cancel: cancel,
        });
        runtime.spawn(async move {
            use kanto_client::events::{self, Update};
            use kanto_contracts::events::{AppEvent, ChangeDomain};
            let connection = session.connection().clone();
            let mut events = events::subscribe(move || Ok(connection.clone()), events::tokio_sleeper());
            tokio::select! {
                _ = &mut closed => {},
                _ = async {
                    while let Some(update) = events.next().await {
                        if let Update::Ended(error) = update {
                            let _ = sender.send(Err(error)).await;
                            break;
                        }
                        match &update {
                            Update::Event(AppEvent::WorkersChanged { chat_id }) => {
                                let _ = completions.send(Completion::WorkersChanged(
                                    session.clone(),
                                    Some(*chat_id),
                                ));
                            }
                            Update::Event(AppEvent::DataChanged { domain: ChangeDomain::All }) => {
                                let _ = completions.send(Completion::WorkersChanged(
                                    session.clone(),
                                    None,
                                ));
                            }
                            Update::Event(AppEvent::RunChanged { chat_id, run_id, .. }) => {
                                let _ = completions.send(Completion::RunChanged(session.clone(), *chat_id, run_id.clone()));
                            }
                            _ => {}
                        }
                        if matches!(update, Update::Event(AppEvent::RunChanged { .. } | AppEvent::RunSettled { .. } | AppEvent::AttentionChanged { .. } | AppEvent::DataChanged { domain: ChangeDomain::Sidebar | ChangeDomain::All }))
                            && sender.send(Ok(())).await.is_err() {
                            break;
                        }
                    }
                } => {},
            }
        });
    }

    pub(super) fn row_status_reply(
        &mut self,
        session: crate::connection::Session,
        chats: Option<Vec<StoredChatSummary>>,
        feed: Option<AttentionFeed>,
        runs: Option<RunPage>,
    ) {
        if session
            .reply(Ok(()))
            .into_current(self.selected().session())
            .is_err()
        {
            return;
        }
        let use_feed = self.independent_attention();
        let statuses = &mut self.sidebar.statuses;
        statuses.loading = false;
        if let Some(chats) = chats {
            statuses.summaries = chats.into_iter().map(|chat| (chat.id, chat)).collect();
        }
        if let Some(runs) = runs {
            statuses.runs = runs;
        }
        if let Some(feed) = feed.filter(|_| use_feed) {
            statuses.feed = Some(feed);
        }
    }

    fn independent_attention(&self) -> bool {
        !self.sidebar.visible || self.sidebar.scope == PickerKind::Projects.into()
    }

    fn update_row_statuses(&mut self, now: std::time::Instant) {
        use kanto_client::attention::AttentionConnection;
        let session = self.selected().session().clone();
        let mounted: HashMap<_, _> = self
            .sessions
            .states()
            .filter(|tab| {
                tab.chat_id() > 0
                    && !tab.is_closed()
                    && tab.session().reply(Ok(())).into_current(&session).is_ok()
            })
            .map(|tab| {
                (
                    tab.chat_id(),
                    (
                        tab.transcript.running || tab.pending().is_some_and(|send| !send.uncertain),
                        tab.transcript.transcript.pending_bot_ask().is_some(),
                        tab.transcript.transcript.pending_question().is_some(),
                    ),
                )
            })
            .collect();
        let selected = self.selected();
        let key = (
            selected.id(),
            selected.selection_generation(),
            selected.chat_id(),
        );
        let last_loaded = selected
            .transcript
            .content
            .last_key_value()
            .map_or(0, |(&id, _)| id);
        let reduced_motion = self.terminal_motion.reduced();
        let load_feed = self.independent_attention();
        let statuses = &mut self.sidebar.statuses;
        statuses.reduced_motion = reduced_motion;
        if statuses.seen != Some(key) {
            statuses.seen = Some(key);
            statuses.seen_through = 0;
            statuses.seen_failures.clear();
            statuses.refused_through = 0;
            statuses.refused_failures.clear();
            statuses.seen_pending = false;
            statuses.seen_retry_at = None;
            statuses.dirty = true;
        }
        if !mounted.is_empty() && statuses.dirty && !statuses.loading {
            if let Some(runtime) = &self.state.runtime {
                statuses.dirty = false;
                statuses.loading = true;
                let sender = self.sender.clone();
                let session = session.clone();
                runtime.spawn(async move {
                    let connection = session.connection();
                    let (chats, feed, runs) = tokio::join!(
                        connection.all_chats(),
                        async {
                            if load_feed {
                                connection.attention().await.ok()
                            } else {
                                None
                            }
                        },
                        recent_runs(&session),
                    );
                    let _ = sender.send(Completion::RowStatuses(
                        session,
                        chats.ok(),
                        feed,
                        runs.ok(),
                    ));
                });
            }
        }
        // Advance only to a message that the accepted transcript has actually loaded.
        if key.2 > 0
            && !statuses.seen_pending
            && statuses
                .seen_retry_at
                .is_none_or(|retry_at| retry_at <= now)
        {
            if let Some(runtime) = &self.state.runtime {
                let through = (last_loaded > statuses.seen_through.max(statuses.refused_through))
                    .then_some(last_loaded);
                let failed: Vec<_> = statuses
                    .feed
                    .iter()
                    .flat_map(|feed| &feed.rows)
                    .filter(|row| {
                        row.chat_id == Some(key.2)
                            && !row.seen
                            && matches!(row.kind, AttentionKind::FailedRun { .. })
                    })
                    .filter(|row| {
                        !statuses.seen_failures.contains(&row.event_id)
                            && !statuses.refused_failures.contains(&row.event_id)
                    })
                    .map(|row| row.event_id.clone())
                    .collect();
                if through.is_some() || !failed.is_empty() {
                    statuses.seen_pending = true;
                    let sender = self.sender.clone();
                    runtime.spawn(async move {
                        let connection = session.connection();
                        let through = if let Some(through) = through {
                            Some((through, connection.mark_read(key.2, through).await))
                        } else {
                            None
                        };
                        let mut failures = Vec::with_capacity(failed.len());
                        for event in failed {
                            let result = connection.dismiss_attention(event.clone()).await;
                            failures.push((event, result));
                        }
                        let _ = sender.send(Completion::Seen(SeenReply {
                            session,
                            chat: key,
                            through,
                            failures,
                        }));
                    });
                }
            }
        }
        let ms = now
            .saturating_duration_since(*statuses.clock.get_or_insert(now))
            .as_millis() as u64;
        statuses.spinner = (ms / 120 % 4) as usize;
        statuses
            .shown
            .retain(|id, _| self.sidebar.chats.contains_key(id) || mounted.contains_key(id));
        let empty = AttentionFeed {
            rows: Vec::new(),
            count: 0,
        };
        let feed = statuses.feed.as_ref().unwrap_or(&empty);
        for id in self.sidebar.chats.keys().chain(mounted.keys()) {
            let row = self.sidebar.chats.get(id);
            let (running, ask, question) = mounted.get(id).copied().unwrap_or_default();
            let state = row.map_or_else(|| chat_state(&statuses.runs, *id), |row| row.state);
            let running = running || state.is_some_and(RunLifecycleState::is_active);
            let summary = row
                .map(|row| &row.summary)
                .or_else(|| statuses.summaries.get(id));
            let mut facts = summary.map_or(
                row_status::StatusFacts {
                    working: running,
                    ..Default::default()
                },
                |chat| row_status::facts_from(feed, chat, running),
            );
            facts.bot_ask |= ask;
            facts.question |= question;
            let raw = row_status::row_status(&facts);
            let shown = row_status::settle(statuses.shown.get(id).copied(), raw, ms);
            statuses.shown.insert(*id, shown);
        }
    }

    pub(super) fn seen_reply(&mut self, reply: SeenReply) {
        let selected = self.selected();
        let chat = (
            selected.id(),
            selected.selection_generation(),
            selected.chat_id(),
        );
        if chat != reply.chat
            || reply
                .session
                .reply(Ok(()))
                .into_current(selected.session())
                .is_err()
        {
            return;
        }
        let statuses = &mut self.sidebar.statuses;
        if statuses.seen != Some(reply.chat) {
            return;
        }
        statuses.seen_pending = false;
        let mut retry = false;
        if let Some((through, result)) = reply.through {
            match result {
                Ok(()) => statuses.seen_through = through,
                Err(error) if error.definitely_rejected() => statuses.refused_through = through,
                Err(_) => retry = true,
            }
        }
        for (event, result) in reply.failures {
            match result {
                Ok(()) => {
                    statuses.seen_failures.insert(event);
                }
                Err(error) if error.definitely_rejected() => {
                    statuses.refused_failures.insert(event);
                }
                Err(_) => retry = true,
            }
        }
        statuses.seen_retry_at =
            retry.then(|| std::time::Instant::now() + std::time::Duration::from_secs(2));
    }

    pub(super) fn prepare_navigation_draw(&mut self, area: Rect) {
        self.sidebar.draw_time = now();
        if self.state.runtime.is_some()
            && (self.sidebar.visible
                || self.selected().chat_id() > 0
                || self.sidebar.push.is_some())
        {
            self.sidebar_subscribe();
        }
        if let Some(push) = &mut self.sidebar.push {
            use tokio::sync::mpsc::error::TryRecvError;
            loop {
                match push.updates.try_recv() {
                    Ok(Ok(())) => {
                        self.sidebar.dirty = self.sidebar.visible;
                        self.sidebar.statuses.dirty = true;
                    }
                    Err(TryRecvError::Empty) => break,
                    result => {
                        if let Ok(Err(error)) = result {
                            log::debug!("{error} (following live updates)");
                        }
                        self.sidebar.stopped_push = Some(push.session.clone());
                        self.sidebar.push = None;
                        break;
                    }
                }
            }
        }
        // Coalesce pushes behind the current catalog read. Existing tickets
        // still reject replies after search, selection or session changes.
        if self.sidebar.visible
            && self.sidebar.dirty
            && !self.sidebar.palette.sidebar_loading()
            && self.sidebar.pending_bot.is_none()
        {
            let request = self.sidebar.palette.sidebar_reload();
            self.sidebar.refreshing = request.is_some();
            self.spawn_sidebar(request);
            self.sidebar.dirty = false;
        }
        self.update_row_statuses(std::time::Instant::now());
        // Resize never steals focus from chat/editor/terminal input.
        if let Some(rail) = self.sidebar.geometry(area).rail {
            let height = if self.sidebar.scope == PickerScope::Bots {
                2
            } else {
                1
            };
            self.sidebar.palette.set_visible_rows(usize::from(
                RailGeometry::calculate(rail).rows.height.saturating_sub(
                    if self.sidebar.scope == PickerKind::Chats.into()
                        && !self.sidebar.chats.is_empty()
                    {
                        3
                    } else {
                        0
                    },
                ) / height,
            ));
        }
    }
    pub(super) fn navigation_painted(&mut self, area: Rect) {
        let chat = self.selected();
        let owner = RequestOwner::capture(
            chat.id(),
            chat.session(),
            chat.selection_generation(),
            0,
            chat.chat_id(),
        );
        self.sidebar.painted = Some(PaintedNavigation {
            geometry: self.sidebar.geometry(area),
            owner,
            stamp: self.sidebar.palette.stamp(),
        });
    }
    fn sidebar_action(&mut self, index: usize) -> anyhow::Result<()> {
        self.sidebar_invalidate_bot();
        self.sidebar.action_focused = None;
        match index {
            0 => {
                let narrow = self.sidebar.geometry(self.viewport).narrow;
                self.dispatch_intent(UiIntent::NewDraft)?;
                if narrow {
                    self.close_sidebar();
                }
            }
            1 => self.open_picker(PickerKind::Machines.into(), false)?,
            _ => unreachable!(),
        }
        Ok(())
    }
    pub(super) fn sidebar_event(&mut self, event: &Event) -> anyhow::Result<bool> {
        if let Event::Mouse(mouse) = event {
            // Only deliberate left-button DOWN activates. Release/drag/wheel
            // cannot replay navigation; modal owners are checked by the root.
            if mouse.kind != MouseEventKind::Down(MouseButton::Left) {
                return Ok(true);
            }
            let Some(paint) = &self.sidebar.painted else {
                return Ok(true);
            };
            let chat = self.selected();
            if paint.owner.source_chat != chat.chat_id()
                || !paint.owner.is_current(
                    chat.id(),
                    chat.session(),
                    chat.selection_generation(),
                    0,
                )
            {
                return Ok(true);
            }
            let geometry = paint.geometry;
            let paint_stamp = paint.stamp.clone();
            if geometry != self.sidebar.geometry(self.viewport) {
                return Ok(true);
            }
            let (x, y) = (mouse.column, mouse.row);
            if contains(geometry.toggle, x, y) {
                self.toggle_sidebar()?;
                return Ok(true);
            }
            let machine = crate::render::display_text(&self.machine_label);
            if machine_tab(geometry.tabs, &machine).is_some_and(|rect| contains(rect, x, y)) {
                self.sidebar_action(1)?;
                return Ok(true);
            }
            // Outside a rail, a click on a folded group opens it, and on a call
            // toggles its body. A narrow rail covers the screen, so it keeps
            // closing instead.
            if !geometry.narrow && !geometry.rail.is_some_and(|rail| contains(rail, x, y)) {
                if let Some(source) = self.selected().transcript.painted_source_at(x, y) {
                    let block = super::transcript::BlockId(source.block);
                    let live = self.selected().transcript.running;
                    if self
                        .selected_mut()
                        .transcript
                        .transcript
                        .toggle_activity(block, live)
                    {
                        self.sidebar_invalidate_bot();
                        self.sidebar.focused = false;
                        let chat = self.selected_mut();
                        chat.transcript.focused_tool = Some(block);
                        chat.transcript.focus = FocusTarget::Transcript;
                        return Ok(true);
                    }
                    if self.clipboard_copy
                        && self
                            .selected()
                            .transcript
                            .painted_copy
                            .iter()
                            .any(|(rect, anchor)| *anchor == source && contains(*rect, x, y))
                    {
                        if let Some(text) = self
                            .selected()
                            .transcript
                            .transcript
                            .fenced_source(source)
                            .filter(|text| text.len() <= 1024 * 1024)
                        {
                            self.clipboard_request = Some(ClipboardRequest {
                                text: text.into(),
                                label: "Copy".into(),
                            });
                            return Ok(true);
                        }
                    }
                    if let Some(target) = self
                        .selected()
                        .transcript
                        .transcript
                        .reasoning_target(block)
                    {
                        self.sidebar_invalidate_bot();
                        self.sidebar.focused = false;
                        let chat = self.selected_mut();
                        chat.transcript.transcript.toggle_thought(&target);
                        chat.transcript.transcript.focus_reasoning(Some(&target));
                        chat.transcript.focused_tool = Some(block);
                        chat.transcript.focus = FocusTarget::Transcript;
                        return Ok(true);
                    }
                    if let Some(target) = self.selected().transcript.transcript.tool_target(block) {
                        self.sidebar_invalidate_bot();
                        self.sidebar.focused = false;
                        let chat = self.selected_mut();
                        chat.transcript.transcript.toggle_tool_expanded(&target);
                        chat.transcript.focused_tool = Some(block);
                        chat.transcript.focus = FocusTarget::Transcript;
                        return Ok(true);
                    }
                }
            }
            if let Some(rail) = geometry.rail {
                if contains(rail, x, y) {
                    let chat = self.selected();
                    let Some(stamp) = paint_stamp else {
                        return Ok(true);
                    };
                    if !self.sidebar.palette.matches_stamp(
                        &stamp,
                        chat.id(),
                        chat.session(),
                        chat.selection_generation(),
                        chat.chat_id(),
                    ) {
                        return Ok(true);
                    }
                    let g = RailGeometry::calculate(rail);
                    if contains(g.new_chat, x, y) {
                        self.sidebar_action(0)?;
                        return Ok(true);
                    }
                    self.sidebar.action_focused = None;
                    if !self.sidebar.back.is_empty() && contains(g.back, x, y) {
                        self.sidebar_back()?;
                        return Ok(true);
                    }
                    if let Some(index) = g.sections.iter().position(|rect| contains(*rect, x, y)) {
                        self.sidebar_section(SECTIONS[index])?;
                        self.sidebar.tabs_focused = true;
                        return Ok(true);
                    }
                    self.sidebar.focused = true;
                    self.sidebar.tabs_focused = false;
                    let row_height = if self.sidebar.scope == PickerScope::Bots {
                        2
                    } else {
                        1
                    };
                    if contains(g.search, x, y) {
                        self.sidebar_invalidate_bot();
                        return Ok(true);
                    }
                    if let Some(index) = self
                        .sidebar
                        .row_slots(g.rows.height, self.sidebar.draw_time)
                        .into_iter()
                        .find_map(|(offset, day, index)| {
                            let start = g.rows.y + offset + u16::from(day.is_some());
                            (contains(g.rows, x, y) && y >= start && y < start + row_height)
                                .then_some(index)
                        })
                    {
                        let chat = self.selected();
                        let id = chat.id();
                        let session = chat.session().clone();
                        let generation = chat.selection_generation();
                        let chat_id = chat.chat_id();
                        let input = self
                            .sidebar
                            .palette
                            .click_row(&stamp, index, id, &session, generation, chat_id);
                        self.sidebar_invalidate_bot();
                        self.sidebar_input(input)?;
                    }
                    return Ok(true);
                }
                if geometry.narrow {
                    self.close_sidebar();
                    return Ok(true);
                }
                self.sidebar_invalidate_bot();
                self.sidebar.focused = false;
                let workspace = self.workbench_geometry(geometry.remaining);
                self.selected_mut().transcript.focus =
                    if workspace.pane.is_some_and(|rect| contains(rect, x, y)) {
                        FocusTarget::Workbench
                    } else {
                        FocusTarget::Composer
                    };
            }
            return Ok(true);
        }
        if let Event::Key(key) = event {
            // A visible wide rail is not an input owner. Escape/F8 belong to
            // the focused editor/terminal; narrow navigation remains modal.
            let workspace_owns = self.selected().transcript.focus == FocusTarget::Workbench
                && !self.sidebar.focused
                && !self.sidebar.geometry(self.viewport).narrow;
            let terminal_owns = workspace_owns
                && self
                    .selected()
                    .workbench
                    .pane
                    .as_ref()
                    .is_some_and(|pane| pane.terminal_focused());
            if workspace_owns && matches!(key.code, KeyCode::Esc | KeyCode::F(8))
                || terminal_owns
                    && key.modifiers == KeyModifiers::CONTROL
                    && key.code == KeyCode::Char('b')
            {
                return Ok(false);
            }
            if key.modifiers == KeyModifiers::CONTROL && key.code == KeyCode::Char('b') {
                self.toggle_sidebar()?;
                return Ok(true);
            }
            if self.sidebar.visible && key.code == KeyCode::Esc {
                self.close_sidebar();
                return Ok(true); // before run stop, even while composing
            }
            if key.code == KeyCode::F(8) {
                if !self.sidebar.visible {
                    self.open_sidebar(None)?;
                } else if self
                    .sidebar
                    .painted
                    .as_ref()
                    .is_some_and(|p| p.geometry.narrow)
                {
                    self.close_sidebar();
                } else {
                    if self.sidebar.focused {
                        self.sidebar_prompt_focus();
                    } else {
                        self.sidebar.focused = true;
                    }
                }
                return Ok(true);
            }
            if !self.sidebar.visible || !self.sidebar.focused {
                return Ok(false);
            }
            if key.modifiers.contains(KeyModifiers::CONTROL)
                && matches!(key.code, KeyCode::PageUp | KeyCode::PageDown)
            {
                return Ok(false); // global retained-tab controls
            }
            if key.modifiers == KeyModifiers::CONTROL
                && matches!(key.code, KeyCode::Char('p' | 'k'))
            {
                self.sidebar_invalidate_bot();
                self.open_picker(PickerKind::Commands.into(), false)?;
                return Ok(true);
            }
            if key.code == KeyCode::BackTab
                && (key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT)
                || key.code == KeyCode::Tab && key.modifiers == KeyModifiers::SHIFT
            {
                self.sidebar_invalidate_bot();
                self.sidebar.action_focused = match self.sidebar.action_focused {
                    Some(0) => Some(1),
                    Some(1) => None,
                    _ if self.sidebar.tabs_focused => Some(0),
                    _ => None,
                };
                self.sidebar.tabs_focused =
                    self.sidebar.action_focused.is_none() && !self.sidebar.tabs_focused;
                return Ok(true);
            }
            if let Some(index) = self.sidebar.action_focused {
                if key.modifiers.is_empty() {
                    match key.code {
                        KeyCode::Enter => self.sidebar_action(index)?,
                        KeyCode::Tab | KeyCode::Down | KeyCode::Right => {
                            self.sidebar.action_focused = (index == 1).then_some(0);
                            self.sidebar.tabs_focused = self.sidebar.action_focused.is_none();
                        }
                        KeyCode::Up | KeyCode::Left => {
                            self.sidebar.action_focused = (index == 0).then_some(1);
                        }
                        _ => {}
                    }
                    return Ok(true);
                }
            }
            if self.sidebar.tabs_focused && key.modifiers.is_empty() {
                let index = SECTIONS
                    .iter()
                    .position(|scope| *scope == self.sidebar.scope)
                    .unwrap_or(0);
                let next = match key.code {
                    KeyCode::Left => Some(index.saturating_sub(1)),
                    KeyCode::Right => Some((index + 1).min(SECTIONS.len() - 1)),
                    KeyCode::Home => Some(0),
                    KeyCode::End => Some(SECTIONS.len() - 1),
                    KeyCode::Enter | KeyCode::Down | KeyCode::Tab => {
                        self.sidebar.tabs_focused = false;
                        return Ok(true);
                    }
                    _ => None,
                };
                if let Some(next) = next {
                    self.sidebar_section(SECTIONS[next])?;
                    return Ok(true);
                }
            }
            if key.code == KeyCode::Tab && key.modifiers.is_empty() {
                if self
                    .sidebar
                    .painted
                    .as_ref()
                    .is_some_and(|p| p.geometry.narrow)
                {
                    self.close_sidebar();
                } else {
                    self.sidebar_prompt_focus();
                }
                return Ok(true);
            }
            if key.code == KeyCode::F(6)
                && (key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT)
            {
                let index = SECTIONS
                    .iter()
                    .position(|scope| *scope == self.sidebar.scope)
                    .unwrap_or(0);
                let step = if key.modifiers == KeyModifiers::SHIFT {
                    SECTIONS.len() - 1
                } else {
                    1
                };
                self.sidebar_section(SECTIONS[(index + step) % SECTIONS.len()])?;
                return Ok(true);
            }
            if key.code == KeyCode::Backspace && key.modifiers == KeyModifiers::CONTROL {
                self.sidebar_back()?;
                return Ok(true);
            }
            if key.code == KeyCode::F(5) {
                self.sidebar.stopped_push = None;
                self.refresh_sidebar()?;
                return Ok(true);
            }
            // Model/agent/help/command shortcuts still open the ordinary TOP
            // surface while navigation owns focus; no second settings store.
            if let Some((name, shift)) = super::terminal_shortcut_key(key) {
                if let Some(action) = super::resolve_shortcut(
                    super::ShortcutSurface::Tui,
                    super::tui_shortcut_platform(),
                    super::ShortcutContext::default(),
                    &name,
                    key.modifiers.contains(KeyModifiers::CONTROL),
                    key.modifiers.contains(KeyModifiers::SUPER),
                    key.modifiers.contains(KeyModifiers::ALT),
                    shift,
                ) {
                    self.handle_shortcut(action)?;
                    return Ok(true);
                }
            }
            if self.sidebar.tabs_focused {
                if key.modifiers == KeyModifiers::CONTROL && key.code == KeyCode::Char('c') {
                    self.close_sidebar();
                }
                return Ok(true);
            }
            if key.code == KeyCode::Enter
                && self
                    .sidebar
                    .geometry(self.viewport)
                    .rail
                    .is_some_and(|rail| {
                        let rows = self.sidebar.palette.rows();
                        self.sidebar
                            .palette
                            .projection(&rows)
                            .is_some_and(|projection| {
                                !rows.is_empty()
                                    && !self
                                        .sidebar
                                        .row_slots(
                                            RailGeometry::calculate(rail).rows.height,
                                            self.sidebar.draw_time,
                                        )
                                        .iter()
                                        .any(|(_, _, index)| *index == projection.selected)
                            })
                    })
            {
                self.status(
                    "Too small to show the sidebar; enlarge the window or close it with Ctrl+B",
                );
                return Ok(true);
            }
        }
        if !self.sidebar.visible || !self.sidebar.focused {
            return Ok(false);
        }
        if self.sidebar.tabs_focused || self.sidebar.action_focused.is_some() {
            return Ok(true);
        }
        // Every user query/selection interaction invalidates an outstanding bot
        // read. A late response cannot navigate after Back/search/category change.
        self.sidebar_invalidate_bot();
        let chat = self.selected();
        let id = chat.id();
        let session = chat.session().clone();
        let generation = chat.selection_generation();
        let chat_id = chat.chat_id();
        let more = matches!(event, Event::Key(key) if key.kind != crossterm::event::KeyEventKind::Release
            && key.modifiers == KeyModifiers::CONTROL && key.code == KeyCode::Down);
        let more_event = Event::Key(crossterm::event::KeyEvent::new(
            KeyCode::Tab,
            KeyModifiers::NONE,
        ));
        let input = self.sidebar.palette.handle_event(
            if more { &more_event } else { event },
            id,
            &session,
            generation,
            chat_id,
        );
        self.sidebar_input(input)?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests;
