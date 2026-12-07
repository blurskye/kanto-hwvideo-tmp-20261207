//! The chat search palette the sidebar's search opens: a field near the top of the window,
//! and every chat, newest first, narrowed as the user types (the mock's `SearchSurface`).

use crate::avatar::{self, Look};
use crate::navigation::SEARCH_ROW_RADIUS;
use crate::single_line::SingleLine;
use crate::theme::{px, RADIUS, ROW, TEXT_BASE};
use crate::{
    composer::input::{InputEvent, InputTooLarge, TextInput},
    icons, net,
    session::Session,
    sidebar::display_title,
    theme::Theme,
};
use gpui::{
    div, hsla, point, prelude::*, rgba, BoxShadow, ClickEvent, Context, Entity, EventEmitter,
    FocusHandle, Focusable, IntoElement, KeyDownEvent, MouseButton, Render, ScrollHandle,
    ScrollWheelEvent, SharedString, Task, Window,
};
use kanto_client::{connection::ClientError, conversations::ConversationConnection};
use kanto_contracts::bots::Bot;
use kanto_contracts::conversations::browse::{
    ChatCursor, ChatGroup, ChatPageRequest, MAX_CHAT_QUERY_BYTES,
};
use kanto_contracts::conversations::sessions::{StoredChatSummary, StoredProject};
use std::collections::HashMap;
use std::time::Duration;

/// Chats load fifty at a time; the next fifty load as the list scrolls near its end.
const PAGE: u16 = 50;
/// How close to the end of the list (or how many rows from the last) the next page loads.
const MORE_AHEAD: f32 = 160.;
const MORE_ROWS_AHEAD: usize = 5;
const QUIET_RETRIES: u32 = 2;
const RECONNECT_DELAY: Duration = Duration::from_secs(30);
/// The mock's palette sits 72px under the window's top edge.
const TOP: f32 = 72.;
const WIDTH: f32 = 560.;
/// The list scrolls past this height (the mock's `min(480px, 100dvh - 120px)`).
const LIST_MAX: f32 = 480.;

fn loading_rows(pending: bool) -> &'static [f32] {
    if pending {
        &[0.68, 0.47, 0.58]
    } else {
        &[]
    }
}

fn retry_delay(error: &ClientError, failures: u32) -> Option<Duration> {
    net::is_transient(error).then(|| {
        if failures <= QUIET_RETRIES {
            Duration::from_secs(u64::from(failures))
        } else {
            RECONNECT_DELAY
        }
    })
}

pub enum SearchEvent {
    Open(i64, String),
    Close,
}

/// The names a row shows beside its title, from the sidebar's lists.
#[derive(Clone, Default)]
pub struct Names {
    pub projects: HashMap<i64, String>,
    pub bots: Vec<Bot>,
}

impl Names {
    pub fn new(projects: &[StoredProject], bots: &[Bot]) -> Self {
        Self {
            projects: projects
                .iter()
                .map(|project| (project.id, project.title.clone()))
                .collect(),
            bots: bots.to_vec(),
        }
    }

    fn look(&self, id: &str) -> Look {
        self.bots
            .iter()
            .find(|bot| bot.id == id)
            .map_or_else(|| Look::face(id.to_owned()), Look::of)
    }

    /// The chat's faces (the bot that started it, or the bots it is with) and where it
    /// lives: its project, or the one bot of a bot's own chat. A group chat names neither.
    fn hit(&self, chat: StoredChatSummary) -> Hit {
        let looks = match &chat.started_by {
            Some(starter) => vec![self.look(starter)],
            None => chat.bot_ids.iter().map(|id| self.look(id)).collect(),
        };
        let source = match (chat.project_id, chat.bot_ids.as_slice()) {
            (Some(project), _) => self.projects.get(&project).cloned(),
            (None, [bot]) => self
                .bots
                .iter()
                .find(|known| &known.id == bot)
                .map(|known| known.name.clone()),
            _ => None,
        };
        Hit {
            id: chat.id,
            title: display_title(&chat.title),
            looks,
            source,
        }
    }
}

#[derive(Clone)]
struct Hit {
    id: i64,
    title: String,
    looks: Vec<Look>,
    source: Option<String>,
}

pub struct Search {
    session: Session,
    names: Names,
    input: Entity<TextInput>,
    focus: FocusHandle,
    refresh_focus: FocusHandle,
    query: String,
    results: Vec<Hit>,
    next: Option<ChatCursor>,
    error: Option<&'static str>,
    input_too_long: bool,
    _search: Option<Task<()>>,
    /// The first page of this query is loading.
    pending: bool,
    /// A later page of this query is loading.
    more: bool,
    highlight: usize,
    scroll: ScrollHandle,
    /// The initial render starts the first load and focuses the field.
    opened: bool,
    focus_pending: bool,
}

impl EventEmitter<SearchEvent> for Search {}

impl Search {
    pub fn new(session: Session, names: Names, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| {
            TextInput::new(cx, "Search chats", false, false)
                .max_bytes(MAX_CHAT_QUERY_BYTES)
                .tab_stop()
        });
        cx.subscribe(&input, |this: &mut Self, _, _: &InputTooLarge, cx| {
            this.input_too_long = true;
            cx.notify();
        })
        .detach();
        cx.subscribe(
            &input,
            |this: &mut Self, _input, event: &InputEvent, cx| match event {
                InputEvent::Changed => {
                    this.query = this.input.read(cx).text().to_owned();
                    this.input_too_long = false;
                    this.search(cx);
                }
                InputEvent::Submit => {
                    if !this.input_too_long {
                        if let Some(hit) = this.results.get(this.highlight) {
                            cx.emit(SearchEvent::Open(hit.id, hit.title.clone()));
                        }
                    }
                }
                InputEvent::Up => this.move_highlight(-1, cx),
                InputEvent::Down => this.move_highlight(1, cx),
            },
        )
        .detach();
        Self {
            session,
            names,
            input,
            focus: cx.focus_handle(),
            refresh_focus: cx.focus_handle(),
            query: String::new(),
            results: Vec::new(),
            next: None,
            error: None,
            input_too_long: false,
            _search: None,
            pending: false,
            more: false,
            highlight: 0,
            scroll: ScrollHandle::new(),
            opened: true,
            focus_pending: false,
        }
    }

    /// The query's first page. A new query cancels the read in flight.
    fn search(&mut self, cx: &mut Context<Self>) {
        self.results.clear();
        self.next = None;
        self.highlight = 0;
        self.error = None;
        self.pending = true;
        self.more = false;
        self.scroll.set_offset(point(px(0.), px(0.)));
        self.read(None, cx);
    }

    /// The page after the last one shown, when the list nears its end.
    fn load_more(&mut self, cx: &mut Context<Self>) {
        if self.pending || self.more || self.error.is_some() {
            return;
        }
        if let Some(after) = self.next.clone() {
            self.more = true;
            self.read(Some(after), cx);
        }
    }

    fn near_end(&self) -> bool {
        let left = self.scroll.max_offset().height + self.scroll.offset().y;
        left < px(MORE_AHEAD)
    }

    /// One view-owned read answers a page of the current query. A replacement cancels it.
    fn read(&mut self, after: Option<ChatCursor>, cx: &mut Context<Self>) {
        let request = ChatPageRequest {
            group: ChatGroup::All,
            query: self.query.clone(),
            after: after.clone(),
            limit: PAGE,
        };
        let appending = after.is_some();
        let connection = self.session.connection.clone();
        self._search = Some(cx.spawn(async move |this, cx| {
            let mut failures = 0_u32;
            loop {
                let connection = connection.clone();
                let request = request.clone();
                let Ok(read) = this.update(cx, |_, cx| {
                    net::spawn(cx, async move { connection.chat_page(request).await })
                }) else {
                    return;
                };
                let result = read.await;
                let delay = match &result {
                    Ok(_) => None,
                    Err(error) => {
                        failures = failures.saturating_add(1);
                        retry_delay(error, failures)
                    }
                };
                if this
                    .update(cx, |search, cx| match result {
                        Ok(page) => {
                            search.pending = false;
                            search.more = false;
                            search.error = None;
                            search.next = page.next;
                            let names = &search.names;
                            let hits = page.chats.into_iter().map(|chat| names.hit(chat));
                            if !appending {
                                search.results.clear();
                            }
                            search.results.extend(hits.collect::<Vec<_>>());
                            cx.notify();
                        }
                        Err(ClientError::Conflict) if appending => {
                            // The sidebar order changed and invalidated this cursor.
                            search.search(cx);
                        }
                        Err(_) if failures > QUIET_RETRIES || delay.is_none() => {
                            search.pending = false;
                            search.more = false;
                            search.error = Some(if delay.is_some() {
                                "Can't reach Kanto."
                            } else {
                                "Could not load chats."
                            });
                            cx.notify();
                        }
                        Err(_) => {}
                    })
                    .is_err()
                {
                    return;
                }
                let Some(delay) = delay else { return };
                cx.background_executor().timer(delay).await;
            }
        }));
        cx.notify();
    }

    fn move_highlight(&mut self, delta: isize, cx: &mut Context<Self>) {
        let len = self.results.len() as isize;
        if self.pending || len == 0 {
            return;
        }
        self.highlight = (self.highlight as isize + delta).clamp(0, len - 1) as usize;
        // The heading is the list's first child.
        self.scroll.scroll_to_item(self.highlight + 1);
        if self.highlight + MORE_ROWS_AHEAD >= self.results.len() {
            self.load_more(cx);
        }
        cx.notify();
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "escape" => {
                cx.stop_propagation();
                cx.emit(SearchEvent::Close);
            }
            "tab" => {
                cx.stop_propagation();
                let mut first_outside = None;
                loop {
                    if event.keystroke.modifiers.shift {
                        window.focus_prev();
                    } else {
                        window.focus_next();
                    }
                    if self.focus.contains_focused(window, cx) {
                        break;
                    }
                    let focused = window.focused(cx);
                    if focused.is_none() || focused == first_outside {
                        window.focus(&self.input.read(cx).focus_handle(cx));
                        break;
                    }
                    if first_outside.is_none() {
                        first_outside = focused;
                    }
                }
            }
            _ => {}
        }
    }

    /// One result: the chat's faces (or the chat icon), its title, and its project or bot
    /// at the right in the quiet 12px.
    fn row(
        &self,
        index: usize,
        hit: Hit,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let Hit {
            id,
            title,
            looks,
            source,
        } = hit;
        let active = index == self.highlight;
        let focus = window
            .use_keyed_state(
                SharedString::from(format!("search-focus-{id}")),
                cx,
                |_, cx| cx.focus_handle(),
            )
            .read(cx)
            .clone();
        let focused = focus.is_focused(window);
        let keyboard_title = title.clone();
        let lead = match looks.as_slice() {
            [] => icons::icon(icons::MESSAGE_SQUARE, px(16.), theme.muted).into_any_element(),
            [look] => {
                avatar::avatar(("search-face", index), look.clone(), 16., theme).into_any_element()
            }
            looks => avatar::cluster(looks, 16., theme, None),
        };
        crate::motion::feedback(
            div().id(SharedString::from(format!("search-row-{id}"))),
            if active {
                theme.hover
            } else {
                gpui::transparent_black()
            },
            theme.hover,
            theme.hover,
            theme.motion,
        )
        .foreground(
            if active { theme.text } else { theme.secondary },
            theme.text,
            theme.text,
        )
        .w_full()
        .h(px(ROW))
        .flex_none()
        .px(px(8.))
        .rounded(px(SEARCH_ROW_RADIUS))
        .relative()
        .track_focus(&focus)
        .on_mouse_down(MouseButton::Left, move |_, window, _| window.focus(&focus))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.))
        .text_size(px(TEXT_BASE))
        .line_height(px(19.5))
        .text_color(if active { theme.text } else { theme.secondary })
        .cursor_pointer()
        .on_mouse_move(cx.listener(move |this, _, _, cx| {
            if this.highlight != index {
                this.highlight = index;
                cx.notify();
            }
        }))
        .child(
            div()
                .flex_none()
                .size(px(20.))
                .flex()
                .items_center()
                .justify_center()
                .child(lead),
        )
        .child(div().flex_1().min_w_0().single_line().child(title.clone()))
        .when_some(source, |row, source| {
            row.child(
                div()
                    .flex_none()
                    .max_w(px(110.))
                    .single_line()
                    .text_size(px(12.))
                    .text_color(theme.muted)
                    .child(source),
            )
        })
        .child(
            div()
                .absolute()
                .inset_0()
                .rounded(px(SEARCH_ROW_RADIUS))
                .when(focused, |ring| {
                    ring.border_2().border_color(theme.secondary)
                }),
        )
        .on_key_down(cx.listener(move |_, event: &KeyDownEvent, _, cx| {
            if event.keystroke.key == "enter" || event.keystroke.key == "space" {
                cx.stop_propagation();
                cx.emit(SearchEvent::Open(id, keyboard_title.clone()));
            }
        }))
        .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
            cx.emit(SearchEvent::Open(id, title.clone()))
        }))
        .into_any_element()
    }
}

impl Render for Search {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        if std::mem::take(&mut self.opened) {
            self.focus_pending = true;
            self.search(cx);
        }
        if std::mem::take(&mut self.focus_pending)
            || (self.error.is_none() && self.refresh_focus.is_focused(window))
        {
            window.focus(&self.input.read(cx).focus_handle(cx));
        }
        // A list shorter than the palette, or one scrolled near its end, reads the next page.
        if self.next.is_some() && self.near_end() {
            self.load_more(cx);
        }
        let matches = self.results.clone();
        let heading = if self.query.trim().is_empty() {
            "Recent chats"
        } else {
            "Chats"
        };
        let mut results = div()
            .id("search-results")
            .track_scroll(&self.scroll)
            .overflow_y_scroll()
            .max_h(px(LIST_MAX))
            .flex()
            .flex_col()
            .px(px(4.))
            .pb(px(10.))
            .on_scroll_wheel(cx.listener(|this, _: &ScrollWheelEvent, _, cx| {
                if this.near_end() {
                    this.load_more(cx);
                }
            }));
        if !matches.is_empty() {
            results = results.child(
                div()
                    .flex_none()
                    .mt(px(10.))
                    .mb(px(4.))
                    .mx(px(8.))
                    .text_size(px(12.))
                    .line_height(px(20.))
                    .text_color(theme.muted)
                    .child(heading),
            );
        }
        for (index, hit) in matches.into_iter().enumerate() {
            let row = self.row(index, hit, theme, window, cx);
            results = results.child(row);
        }
        if self.pending {
            let mut skeleton = div().flex().flex_col().p(px(12.));
            for width in loading_rows(self.pending) {
                skeleton = skeleton.child(
                    div()
                        .h(px(36.))
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(
                            div()
                                .size(px(16.))
                                .flex_none()
                                .rounded(px(4.))
                                .bg(theme.raised),
                        )
                        .child(
                            div()
                                .h(px(8.))
                                .w(gpui::relative(*width))
                                .rounded(px(4.))
                                .bg(theme.raised),
                        ),
                );
            }
            results = results.child(skeleton);
        } else if let Some(error) = self.error {
            results = results.child(
                div()
                    .px(px(8.))
                    .py(px(4.))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(12.))
                    .line_height(px(20.))
                    .text_color(theme.muted)
                    .child(error)
                    .child(
                        search_button("search-refresh", "Refresh", theme)
                            .track_focus(&self.refresh_focus)
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.focus_pending = true;
                                this.search(cx);
                            })),
                    ),
            );
        } else if self.results.is_empty() {
            let empty = if self.query.trim().is_empty() {
                "No recent chats.".to_owned()
            } else {
                format!("No results for \u{201c}{}\u{201d}.", self.query)
            };
            results = results.child(
                div()
                    .px(px(12.))
                    .py(px(24.))
                    .text_size(px(13.))
                    .line_height(px(20.))
                    .text_color(theme.muted)
                    .child(empty),
            );
        }
        // The mock's SearchField in its palette form: a 32px box with a hairline border
        // (the focus colour while typing), a 14px glyph 12px in, over the row's hairline.
        let field_focused = self.input.read(cx).focus_handle(cx).is_focused(window);
        let field = div()
            .flex_none()
            .pt(px(0.))
            .border_b_1()
            .border_color(theme.line)
            .child(
                div()
                    .h(px(32.))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.))
                    .pl(px(12.))
                    .pr(px(8.))
                    .mb(px(4.))
                    .rounded(px(RADIUS))
                    .border_1()
                    .border_color(if field_focused {
                        theme.secondary
                    } else {
                        theme.line_strong
                    })
                    .child(icons::icon(icons::SEARCH, px(14.), theme.muted))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(TEXT_BASE))
                            .line_height(px(20.))
                            .text_color(theme.text)
                            .child(self.input.clone()),
                    ),
            );
        let card = div()
            .w(px(WIDTH))
            .max_w(window.viewport_size().width - px(24.))
            .flex()
            .flex_col()
            .rounded(px(8.))
            .border_1()
            .border_color(theme.line)
            .bg(theme.raised)
            .overflow_hidden()
            .shadow(vec![
                BoxShadow {
                    color: hsla(0., 0., 0., 0.12),
                    offset: point(px(0.), px(1.)),
                    blur_radius: px(2.),
                    spread_radius: px(0.),
                },
                BoxShadow {
                    color: hsla(0., 0., 0., 0.18),
                    offset: point(px(0.), px(8.)),
                    blur_radius: px(24.),
                    spread_radius: px(0.),
                },
            ])
            // A press inside the card is not a press on the scrim behind it.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(field)
            .when(self.input_too_long, |card| {
                card.child(
                    div()
                        .px(px(12.))
                        .text_size(px(12.))
                        .text_color(theme.danger)
                        .child("Search text is too long. Shorten it and try again."),
                )
            })
            .child(results);
        div()
            .id("search-scrim")
            .track_focus(&self.focus)
            .tab_group()
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .w_full()
            .h_full()
            .flex()
            .flex_col()
            .items_center()
            .pt(px(TOP))
            .bg(rgba(0x00000066))
            .on_key_down(cx.listener(Self::on_key_down))
            .on_click(cx.listener(|_, event: &ClickEvent, _, cx| {
                if !matches!(event, ClickEvent::Keyboard(_)) {
                    cx.emit(SearchEvent::Close);
                }
            }))
            .child(card)
    }
}

fn search_button(id: &'static str, label: &'static str, theme: Theme) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .tab_index(0)
        .focus(move |style| style.border_color(theme.secondary))
        .border_1()
        .border_color(gpui::transparent_black())
        .px(px(8.))
        .py(px(4.))
        .rounded(px(4.))
        .text_size(px(12.))
        .text_color(theme.text)
        .hover(|style| style.underline())
        .cursor_pointer()
        .child(label)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temporary_search_failures_back_off_after_quiet_retries() {
        for error in [
            ClientError::Offline,
            ClientError::Rejected(408),
            ClientError::Rejected(429),
            ClientError::Rejected(503),
        ] {
            assert!(retry_delay(&error, 1).is_some());
            assert_eq!(
                retry_delay(&error, QUIET_RETRIES + 1),
                Some(RECONNECT_DELAY)
            );
            assert_eq!(retry_delay(&error, 100), Some(RECONNECT_DELAY));
        }
    }

    #[test]
    fn permanent_search_failures_do_not_retry() {
        assert_eq!(retry_delay(&ClientError::Forbidden, 1), None);
        assert_eq!(retry_delay(&ClientError::InvalidRequest, 1), None);
    }

    #[test]
    fn three_still_loading_rows_only_while_pending() {
        assert_eq!(loading_rows(true), &[0.68, 0.47, 0.58]);
        assert!(loading_rows(false).is_empty());
    }
}
