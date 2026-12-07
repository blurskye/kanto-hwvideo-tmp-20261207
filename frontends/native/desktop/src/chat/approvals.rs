//! Tool approvals in this chat where the mock draws them: at the end of the transcript, as the
//! newest line (transcript/RunNotice.svelte), or as a card in a bot chat and in a project chat a
//! bot started (botchat/BotApproval.svelte, GrantRequest.svelte). They come from the attention
//! feed and are answered in place with Deny and Allow; the answer takes the buttons' place until
//! the request leaves the feed. The same feed gives the latest failed turn its reason.
//!
//! A project a bot asks for is the one request its run waits on. Its card sits where the run
//! asked, from the run's own events, and keeps what you chose once it is answered.
use super::*;
use crate::live::Live;
use gpui::{App, Div, SharedString};
use kanto_contracts::attention::{AttentionFeed, AttentionKind};
use kanto_contracts::bots::{BotAsk, BotAskAnswer, BotScope};
use kanto_contracts::projects::ProjectDirectory;
use kanto_frontend_shared::conversations::run_projection::ToolCall;
use kanto_frontend_shared::presentation::tool_views;
use std::collections::HashSet;

const ANSWER_FAILURE: &str = "Couldn't answer. Try again.";
/// The other answer landed first, here or on another device.
const ANSWERED_ELSEWHERE: &str = "Already answered.";
/// A project request's head (grants/sentence.ts).
const PROJECT_WANTS: &str = "Wants to use this project";
/// A request that doesn't stop the bot says so beside its buttons (grants/sentence.ts).
const MEANWHILE: &str = "Carrying on meanwhile";

/// How a request is drawn: a line in your own chat, a card in a bot chat, or the request card
/// that names the bot in a project chat it started.
#[derive(Clone, Copy)]
enum Style {
    Line,
    Bot,
    Request,
}

#[derive(Default)]
pub(super) struct Approvals {
    live: Option<Entity<Live>>,
    _watch: Option<Subscription>,
    /// What the feed last said for this chat; a feed change that leaves it alone draws nothing.
    seen: FeedView,
    /// Answers given here, by ask id: whether it was allowed.
    settled: HashMap<String, bool>,
    /// The ask being answered.
    busy: Option<String>,
    /// The projects were read once for a request's project name.
    names_asked: bool,
}

/// What became of a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Answered {
    Allowed,
    Denied,
    /// The run stopped before anyone answered.
    Stopped,
}

impl From<BotAskAnswer> for Answered {
    fn from(answer: BotAskAnswer) -> Self {
        match answer {
            BotAskAnswer::Allowed => Self::Allowed,
            BotAskAnswer::DeniedByYou => Self::Denied,
            BotAskAnswer::Stopped => Self::Stopped,
        }
    }
}

impl Answered {
    /// The word that takes the buttons' place.
    fn word(self) -> &'static str {
        match self {
            Self::Allowed => "Allowed",
            Self::Denied => "Denied",
            Self::Stopped => "Not answered",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
struct FeedView {
    asks: Vec<Ask>,
    reason: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Ask {
    id: String,
    /// "Ada wants to run", "The agent wants to read a secret".
    words: String,
    /// The command, with an ellipsis when the feed cut it.
    code: Option<String>,
    /// A card's head: "Wants to run", "Wants to use this token".
    what: String,
    /// The thing a card names under its head.
    thing: Option<Thing>,
    /// The bot carries on while it waits (all but a project it asks for).
    carries_on: bool,
    /// The project it asks for, by directory id.
    project: Option<String>,
    /// The answer the run's events carry; a feed request has none.
    answered: Option<Answered>,
}

#[derive(Clone, Debug, PartialEq)]
struct Thing {
    icon: &'static str,
    text: String,
    mono: bool,
    detail: Option<String>,
}

/// A project a request names: its folder and its name, the id while the name isn't known.
fn project_thing(id: &str, projects: Option<&[ProjectDirectory]>) -> Thing {
    let name = projects
        .and_then(|projects| projects.iter().find(|project| project.id == id))
        .map_or(id, |project| project.label.as_str());
    Thing {
        icon: icons::KIT_FOLDER,
        text: name.to_owned(),
        mono: false,
        detail: None,
    }
}

/// The project ask a run's tool row holds, newest state: the run waits where it asked.
fn asked_project(tool: &ToolCall) -> Option<BotAsk> {
    if tool.name != "bot_ask" {
        return None;
    }
    let ask = tool_views::presentation(tool)?.bot_asks.pop()?;
    matches!(ask.scope, BotScope::Project(_)).then_some(ask)
}

/// The chat's open requests, oldest first, as the feed lists them.
fn open_asks(
    feed: &AttentionFeed,
    chat_id: i64,
    projects: Option<&[ProjectDirectory]>,
) -> Vec<Ask> {
    feed.rows
        .iter()
        .filter(|row| row.chat_id == Some(chat_id))
        .filter_map(|row| {
            let AttentionKind::BotAsk {
                ask_id,
                bot_name,
                action,
                command,
                command_truncated,
                scope,
                ..
            } = &row.kind
            else {
                return None;
            };
            let who = match bot_name.trim() {
                "" => "The agent",
                name => name,
            };
            let command = command
                .as_deref()
                .map(str::trim)
                .filter(|command| !command.is_empty());
            let doing = action.trim().to_lowercase();
            let code = command.map(|command| match command_truncated {
                Some(true) => format!("{command}\u{2026}"),
                _ => command.to_owned(),
            });
            let what = match (&code, scope) {
                (Some(_), _) => "Wants to run".to_owned(),
                (None, BotScope::Secret(_) | BotScope::SecretUse(_)) => {
                    "Wants to use this token".to_owned()
                }
                (None, BotScope::Project(_)) => PROJECT_WANTS.to_owned(),
                (None, _) => format!("Wants to {doing}"),
            };
            let thing = match (&code, scope) {
                (Some(code), _) => Some(Thing {
                    icon: icons::LU_TERMINAL,
                    text: code.clone(),
                    mono: true,
                    detail: None,
                }),
                (None, BotScope::Secret(name)) => Some(Thing {
                    icon: icons::KIT_KEY,
                    text: name.clone(),
                    mono: true,
                    detail: Some("Token".into()),
                }),
                (None, BotScope::Project(id)) => Some(project_thing(id, projects)),
                _ => None,
            };
            Some(Ask {
                id: ask_id.clone(),
                words: match command {
                    Some(_) => format!("{who} wants to run"),
                    None => format!("{who} wants to {doing}"),
                },
                code,
                what,
                thing,
                carries_on: !matches!(scope, BotScope::Project(_) | BotScope::AllProjects),
                project: match scope {
                    BotScope::Project(id) => Some(id.clone()),
                    _ => None,
                },
                answered: None,
            })
        })
        .collect()
}

/// The reason the feed gives for this run, first line only. The transcript keeps the raw error
/// out, so there is no other source.
fn failure_reason(feed: &AttentionFeed, run_id: &str) -> Option<String> {
    feed.rows.iter().find_map(|row| match &row.kind {
        AttentionKind::FailedRun {
            run_id: id,
            message,
            ..
        } if id == run_id => message
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .map(str::to_owned),
        _ => None,
    })
}

impl ChatView {
    /// Follow the machines' attention feeds for this chat's requests and failure reasons.
    pub(crate) fn watch_live(&mut self, live: Entity<Live>, cx: &mut Context<Self>) {
        self.approvals._watch = Some(cx.observe(&live, |this, _, cx| this.feed_changed(cx)));
        self.approvals.live = Some(live);
        self.feed_changed(cx);
    }

    fn feed_view(&self, cx: &App) -> FeedView {
        let Some(live) = self.approvals.live.as_ref() else {
            return FeedView::default();
        };
        let live = live.read(cx);
        let Some(feed) = live.key_for(&self.session).and_then(|key| live.feed(key)) else {
            return FeedView::default();
        };
        FeedView {
            asks: self
                .chat_id
                .map(|chat| open_asks(feed, chat, self.projects.as_deref()))
                .unwrap_or_default(),
            reason: self
                .retry_source_run()
                .and_then(|run| failure_reason(feed, run)),
        }
    }

    pub(super) fn feed_changed(&mut self, cx: &mut Context<Self>) {
        let view = self.feed_view(cx);
        let asks = &view.asks;
        let placed = self.placed_asks();
        // An answer given here stays until the run's events carry it.
        self.approvals
            .settled
            .retain(|id, _| placed.contains(id) || asks.iter().any(|ask| &ask.id == id));
        let named = asks.iter().any(|ask| ask.project.is_some()) || !placed.is_empty();
        if named && self.projects.is_none() && !self.approvals.names_asked {
            self.approvals.names_asked = true;
            self.load_projects(cx);
        }
        if view != self.approvals.seen {
            if view.asks != self.approvals.seen.asks {
                self.remeasure_tail();
            }
            // The failed row is measured with its reason; a new reason measures it again.
            if view.reason != self.approvals.seen.reason
                && matches!(self.rows.last(), Some(Row::Failed(_)))
            {
                let index = self.rows.len() - 1;
                self.list.splice(index..index + 1, 1);
            }
            self.approvals.seen = view;
            cx.notify();
        }
        self.sync_place(cx);
    }

    /// The side panel's bot place: the bot that started this project chat, or the chat's own
    /// bots, the one that replied last first. Any other chat has none.
    pub(super) fn sync_place(&mut self, cx: &mut Context<Self>) {
        let (Some(side), Some(live)) = (self.sidebar.clone(), self.approvals.live.clone()) else {
            return;
        };
        let bots = match (&self.started_by, &self.pending_bot) {
            (Some(id), _) => vec![id.clone()],
            (None, Some(bot)) => vec![bot.id.clone()],
            (None, None) if !self.bot_ids.is_empty() => self.bot_ids.clone(),
            (None, None) => {
                let machines = live.read(cx);
                match (self.chat_id, machines.key_for(&self.session)) {
                    (Some(chat), Some(key)) => machines.chat_bots(key, chat),
                    _ => Vec::new(),
                }
            }
        };
        let started = self.started_by.is_some();
        let lead = self
            .stamps
            .iter()
            .rev()
            .find_map(|stamp| stamp.bot.clone())
            .filter(|bot| bots.contains(bot));
        side.update(cx, |side, cx| side.set_place(live, bots, started, lead, cx));
    }

    /// The latest failed turn's reason, while its Retry shows.
    pub(super) fn failure_reason(&self, cx: &App) -> Option<String> {
        self.feed_view(cx).reason
    }

    /// The project asks the transcript holds, by id: their cards sit where the run asked.
    fn placed_asks(&self) -> HashSet<String> {
        self.rows
            .iter()
            .filter_map(|row| match row {
                Row::Tool(tool) => asked_project(tool),
                _ => None,
            })
            .map(|ask| ask.id)
            .collect()
    }

    /// What became of a request: the run's answer, else the one given here.
    fn answered(&self, ask: &Ask) -> Option<Answered> {
        ask.answered.or_else(|| {
            self.approvals.settled.get(&ask.id).map(|allowed| {
                if *allowed {
                    Answered::Allowed
                } else {
                    Answered::Denied
                }
            })
        })
    }

    /// A project the bot asked for, where its run waits (GrantRequest.svelte): "Wants to use this
    /// project", the project, then Deny and Allow, or what was chosen once it is answered.
    pub(super) fn asked_project_card(
        &self,
        tool: &ToolCall,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let ask = asked_project(tool)?;
        let BotScope::Project(project) = &ask.scope else {
            return None;
        };
        let view = Ask {
            id: ask.id.clone(),
            words: String::new(),
            code: None,
            what: PROJECT_WANTS.to_owned(),
            thing: Some(project_thing(project, self.projects.as_deref())),
            carries_on: false,
            project: Some(project.clone()),
            answered: ask.answer.map(Answered::from),
        };
        Some(self.request_card(&view, self.started_by.is_some(), theme, cx))
    }

    fn answer_ask(&mut self, id: String, allow: bool, cx: &mut Context<Self>) {
        if self.approvals.busy.is_some() || self.approvals.settled.contains_key(&id) {
            return;
        }
        self.approvals.busy = Some(id.clone());
        let connection = self.session.connection.clone();
        let ask = id.clone();
        net::run_owned(
            cx,
            async move { connection.answer_bot_ask(ask, allow).await },
            move |this, result, cx| {
                this.approvals.busy = None;
                match result {
                    Ok(()) => {
                        this.approvals.settled.insert(id, allow);
                        this.remeasure_tail();
                    }
                    Err(ClientError::Conflict) => crate::toast::show(ANSWERED_ELSEWHERE, cx),
                    Err(_) => crate::toast::show(ANSWER_FAILURE, cx),
                }
                cx.notify();
            },
        )
        .detach();
        cx.notify();
    }

    /// A bot chat: it was started with a bot, a bot replied in it, or the chat lists its bots.
    fn bot_chat(&self, cx: &App) -> bool {
        if self.pending_bot.is_some()
            || !self.bot_ids.is_empty()
            || self.stamps.iter().any(|stamp| stamp.bot.is_some())
        {
            return true;
        }
        let (Some(live), Some(chat)) = (self.approvals.live.as_ref(), self.chat_id) else {
            return false;
        };
        let live = live.read(cx);
        live.key_for(&self.session)
            .is_some_and(|key| !live.chat_bots(key, chat).is_empty())
    }

    /// The list's last item is measured with the requests under it; a change measures it again.
    fn remeasure_tail(&mut self) {
        let count = self.list.item_count();
        if count > 0 {
            self.list.splice(count - 1..count, 1);
        }
    }

    /// The chat's open requests at the end of the transcript, where the mock draws a run's
    /// notice (transcript/RunNotice.svelte): one line each in your own chats, the run card in a
    /// bot chat (botchat/BotApproval.svelte, GrantRequest.svelte), and the request card with the
    /// bot's face in a project chat a bot started.
    pub(super) fn transcript_approvals(
        &self,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.chat_id?;
        let placed = self.placed_asks();
        let mut asks = self.approvals.seen.asks.clone();
        // A project ask's card sits where its run asked, not here too.
        asks.retain(|ask| !placed.contains(&ask.id));
        if asks.is_empty() {
            return None;
        }
        let style = if self.started_by.is_some() {
            Style::Request
        } else if self.bot_chat(cx) {
            Style::Bot
        } else {
            Style::Line
        };
        let items = asks.into_iter().map(|ask| {
            let item = match style {
                Style::Line => self.approval_line(&ask, theme, cx),
                Style::Bot if ask.code.is_some() => self.run_card(&ask, theme, cx),
                Style::Bot => self.request_card(&ask, false, theme, cx),
                Style::Request => self.request_card(&ask, true, theme, cx),
            };
            div().pb(px(20.)).child(item)
        });
        Some(div().flex().flex_col().children(items).into_any_element())
    }

    /// Your own chat: "Ada wants to run `cargo test`" with Deny and Allow, one quiet line.
    fn approval_line(&self, ask: &Ask, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let waiting = self.approvals.busy.is_some();
        let mut body = div()
            .child(
                div()
                    .min_w_0()
                    .text_color(theme.text)
                    .child(ask.words.clone()),
            )
            .children(ask.code.clone().map(|code| {
                div()
                    .min_w_0()
                    .font_family(theme.mono)
                    .text_size(px(crate::theme::TEXT_SMALL))
                    .text_color(theme.secondary)
                    .child(code)
            }));
        body = match self.answered(ask) {
            Some(answer) => body.child(transcript::notice_meta(answer.word(), theme)),
            None => {
                let button = |label: &'static str, allow: bool| {
                    let id = ask.id.clone();
                    transcript::notice_action(
                        SharedString::from(format!("ask-{label}-{}", ask.id)),
                        label,
                        waiting,
                        theme,
                    )
                    .when(!waiting, |button| {
                        button.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.answer_ask(id.clone(), allow, cx)
                        }))
                    })
                };
                body.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(button("Deny", false))
                        .child(button("Allow", true)),
                )
            }
        };
        transcript::run_notice_line(icons::SHIELD, theme.accent, body, theme).into_any_element()
    }

    /// A card in the flow: 16px corners, the first one joined to the bot's side in a bot chat.
    fn card_frame(width: f32, joined: bool, theme: Theme) -> Div {
        div()
            .w(px(width))
            .max_w_full()
            .px(px(14.))
            .py(px(12.))
            .border_1()
            .border_color(theme.line)
            .rounded(px(16.))
            .when(joined, |card| card.rounded_tl(px(5.)))
            .bg(theme.content)
    }

    /// The card's buttons, or what you chose in their place. A request that doesn't stop the
    /// bot says so, quietly, left of its buttons.
    fn card_actions(&self, ask: &Ask, theme: Theme, cx: &mut Context<Self>) -> Div {
        let row = div()
            .flex()
            .justify_end()
            .items_center()
            .gap(px(6.))
            .min_h(px(32.))
            .mt(px(10.));
        if let Some(answer) = self.answered(ask) {
            let allowed = answer == Answered::Allowed;
            return row.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .px(px(4.))
                    .text_size(px(12.5))
                    .text_color(if allowed {
                        theme.secondary
                    } else {
                        theme.muted
                    })
                    .when(allowed, |settled| {
                        settled.child(icons::icon(icons::KIT_CHECK, px(14.), theme.success))
                    })
                    .child(answer.word()),
            );
        }
        let waiting = self.approvals.busy.is_some();
        let button = |label: &'static str, allow: bool| {
            let id = ask.id.clone();
            crate::settings::layout::outline_button(
                SharedString::from(format!("ask-card-{label}-{}", ask.id)),
                label,
                theme,
            )
            .when(waiting, |button| button.opacity(0.45))
            .when(!waiting, |button| {
                button.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.answer_ask(id.clone(), allow, cx)
                }))
            })
        };
        row.when(ask.carries_on, |row| {
            row.child(
                div()
                    .mr_auto()
                    .text_size(px(12.))
                    .text_color(theme.muted)
                    .whitespace_nowrap()
                    .child(MEANWHILE),
            )
        })
        .child(button("Deny", false))
        .child(button("Allow", true))
    }

    /// A bot chat's command waiting for your OK (botchat/BotApproval.svelte): "Wants to run",
    /// the command in its own block, then Deny and Allow.
    fn run_card(&self, ask: &Ask, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        Self::card_frame(520., true, theme)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .mb(px(8.))
                    .text_size(px(12.))
                    .text_color(theme.secondary)
                    .child(icons::icon(icons::SHIELD, px(14.), theme.accent))
                    .child(ask.what.clone()),
            )
            .child(
                div()
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(px(8.))
                    .bg(theme.text.opacity(0.07))
                    .font_family(theme.mono)
                    .text_size(px(12.))
                    .line_height(px(18.))
                    .child(ask.code.clone().unwrap_or_default()),
            )
            .child(self.card_actions(ask, theme, cx))
            .into_any_element()
    }

    /// A request (botchat/GrantRequest.svelte): what it wants, the thing it names, then the
    /// buttons. In a project chat a bot started no face sits beside it, so its head says who
    /// asks, with the bot's face that opens its page.
    fn request_card(
        &self,
        ask: &Ask,
        transcript: bool,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let asker = self.starter.as_ref().filter(|_| transcript);
        let mut title = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .mb(px(8.))
            .text_size(px(12.))
            .text_color(theme.secondary);
        title = match asker {
            Some(bot) => {
                let id = bot.id.clone();
                title
                    .child(
                        div()
                            .id(SharedString::from(format!("ask-face-{}", ask.id)))
                            .flex_none()
                            .rounded_full()
                            .cursor_pointer()
                            .tooltip(crate::tooltip::text(bot.name.clone()))
                            .child(crate::avatar::avatar(
                                SharedString::from(format!("ask-face-look-{}", ask.id)),
                                crate::avatar::Look::of(bot),
                                16.,
                                theme,
                            ))
                            .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                                cx.emit(ChatEvent::EditBot(id.clone()))
                            })),
                    )
                    .child(
                        div()
                            .text_color(theme.text)
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(bot.name.clone()),
                    )
                    .child("·")
            }
            None => title.child(icons::icon(icons::SHIELD, px(14.), theme.accent)),
        };
        title = title.child(ask.what.clone());
        let thing = ask.thing.clone().map(|thing| {
            div()
                .flex()
                .items_start()
                .gap(px(8.))
                .min_w_0()
                .text_size(px(13.5))
                .line_height(px(20.))
                .child(
                    div()
                        .flex_none()
                        .w(px(16.))
                        .h(px(20.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icons::icon(thing.icon, px(14.), theme.muted)),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_baseline()
                        .gap_x(px(8.))
                        .min_w_0()
                        .child(
                            div()
                                .min_w_0()
                                .text_color(theme.text)
                                .when(thing.mono, |name| {
                                    name.font_family(theme.mono)
                                        .text_size(px(12.5))
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                })
                                .when(!thing.mono, |name| {
                                    name.font_weight(gpui::FontWeight::SEMIBOLD).truncate()
                                })
                                .child(thing.text.clone()),
                        )
                        .children(thing.detail.clone().map(|detail| {
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.))
                                .text_color(theme.muted)
                                .child(detail)
                        })),
                )
        });
        Self::card_frame(360., !transcript, theme)
            .child(title)
            .children(thing)
            .child(self.card_actions(ask, theme, cx))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_contracts::attention::AttentionRow;

    fn row(chat: i64, kind: AttentionKind) -> AttentionRow {
        AttentionRow {
            event_id: "e".into(),
            kind,
            bot_id: None,
            project_id: None,
            chat_id: Some(chat),
            since: 0,
            seen: false,
        }
    }

    fn ask(name: &str, command: Option<&str>, cut: bool) -> AttentionKind {
        AttentionKind::BotAsk {
            ask_id: format!("ask-{name}"),
            run_id: "run".into(),
            bot_name: name.into(),
            action: "Read a secret".into(),
            command: command.map(str::to_owned),
            command_truncated: Some(cut),
            scope: kanto_contracts::bots::BotScope::Commands,
        }
    }

    #[test]
    fn only_this_chats_asks_show_and_say_who_wants_what() {
        let failed = AttentionKind::FailedRun {
            run_id: "failed".into(),
            title: "t".into(),
            message: "\n  The provider timed out\nstack".into(),
            settled_at: 0,
        };
        let feed = AttentionFeed {
            rows: vec![
                row(1, ask("Ada", Some("cargo test"), true)),
                row(2, ask("Bo", Some("ls"), false)),
                row(1, ask(" ", None, false)),
                row(1, failed),
            ],
            count: 4,
        };
        let asks = open_asks(&feed, 1, None);
        assert_eq!(asks.len(), 2);
        assert_eq!(asks[0].words, "Ada wants to run");
        assert_eq!(asks[0].code.as_deref(), Some("cargo test\u{2026}"));
        assert_eq!(asks[1].words, "The agent wants to read a secret");
        assert_eq!(asks[1].code, None);
        assert_eq!(asks[0].what, "Wants to run");
        assert!(asks[0].carries_on);
        assert_eq!(asks[1].what, "Wants to read a secret");
        assert_eq!(asks[1].thing, None);
        assert_eq!(
            failure_reason(&feed, "failed").as_deref(),
            Some("The provider timed out")
        );
        assert_eq!(failure_reason(&feed, "missing"), None);
    }

    #[test]
    fn a_project_request_names_the_project_and_the_bot_waits() {
        let projects = vec![ProjectDirectory {
            id: "dir".into(),
            label: "Home".into(),
            path: "/home/h".into(),
            record_id: None,
        }];
        let asking = AttentionKind::BotAsk {
            ask_id: "p".into(),
            run_id: "run".into(),
            bot_name: "Juno".into(),
            action: "use this project".into(),
            command: None,
            command_truncated: None,
            scope: BotScope::Project("dir".into()),
        };
        let feed = AttentionFeed {
            rows: vec![row(1, asking)],
            count: 1,
        };
        let asks = open_asks(&feed, 1, Some(&projects));
        assert_eq!(asks[0].what, "Wants to use this project");
        assert_eq!(
            asks[0].thing.as_ref().map(|thing| thing.text.as_str()),
            Some("Home")
        );
        assert!(!asks[0].carries_on);
        assert_eq!(asks[0].project.as_deref(), Some("dir"));
        assert_eq!(asks[0].answered, None);
        // Before the names are read, the project goes by its id.
        assert_eq!(
            open_asks(&feed, 1, None)[0].thing.as_ref().unwrap().text,
            "dir"
        );
        assert_eq!(Answered::from(BotAskAnswer::Allowed).word(), "Allowed");
        assert_eq!(Answered::from(BotAskAnswer::DeniedByYou).word(), "Denied");
    }
}
