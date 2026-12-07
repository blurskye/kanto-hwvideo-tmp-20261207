//! A chat with a bot, or a group of bots, reads like messaging: bubbles by who
//! said them, the bot's face opening its run, typing dots while it starts, and
//! its requests to run something answered in place. A plain chat keeps the
//! transcript. The work a bot did on the way stays the transcript's one folded
//! line. Design: the mock's `lib/botchat`.
use crate::components::shared::avatar::BotAvatar;
use crate::models::AppState;
use crate::primitives::controls::{Button, Div};
use dioxus::prelude::*;
use kanto_client::bots::BotConnection;
use kanto_client::connection::ClientError;
use kanto_contracts::attention::{AttentionKind, AttentionRow};
use kanto_contracts::bots::{BotAsk, BotAskAnswer, BotScope};
use kanto_contracts::conversations::transcript::{MessageSender, TranscriptMessage};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const STYLE: &str = include_str!("botchat.css");

/// The bots of the selected chat, in order: the first one speaks when a line
/// doesn't say who wrote it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct BotChat {
    pub ids: Vec<String>,
}

impl BotChat {
    pub(crate) fn speaker(&self) -> &str {
        &self.ids[0]
    }
    pub(crate) fn multi(&self) -> bool {
        self.ids.len() > 1
    }
}

/// The selected chat as a bot chat, or `None` for a plain one. A chat not yet
/// created belongs to the bot it was started for.
pub(crate) fn of(state: &AppState) -> Option<BotChat> {
    let chat = state.chat.selected_chat;
    let ids: Vec<String> = if chat == 0 {
        state.bots.pending_chat_bot.clone().into_iter().collect()
    } else {
        state
            .projects
            .chat_activity
            .get(&chat)
            .map(|activity| activity.bot_ids.clone())
            .unwrap_or_default()
    };
    (!ids.is_empty()).then_some(BotChat { ids })
}

/// Who the message box writes to when the chat is a bot's: its bot, the group,
/// or the bot that started it. Such a chat's box is a messenger's, + and send
/// only: the bot's model and access are its own.
/// Where the bot that started this chat works, said quietly under the
/// composer (mock `botPlace`). A project the bot was given is always its own
/// copy; a project it made is just the project.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Place {
    /// The phone line: the copy alone, since its header names the project.
    pub(crate) copy: Option<String>,
    /// The wide line: the project, then the copy.
    pub(crate) line: String,
    pub(crate) title: String,
}

/// `None` for a chat you started and for a bot's own chat, whose composer is
/// the messenger box already.
pub(crate) fn place(state: &AppState) -> Option<Place> {
    if of(state).is_some() {
        return None;
    }
    let history = &state.chat.history;
    let bot_id = (state.chat.selected_chat != 0 && history.chat == state.chat.selected_chat as i64)
        .then(|| history.started_by.clone())
        .flatten()?;
    let bot = state
        .bots
        .by_id(&bot_id)
        .map_or_else(|| bot_id.clone(), |bot| bot.name.clone());
    let value = crate::features::projects::selected_value(state);
    let project = (!value.is_empty())
        .then(|| {
            crate::features::projects::catalog(state)
                .into_iter()
                .find(|p| crate::features::projects::key(p) == value)
        })
        .flatten();
    Some(place_line(
        &bot_id,
        &bot,
        project
            .as_ref()
            .map(|p| (p.title.as_str(), p.made_by.as_deref())),
    ))
}

pub(crate) fn place_line(bot_id: &str, bot: &str, project: Option<(&str, Option<&str>)>) -> Place {
    let copy = project
        .filter(|(_, made_by)| *made_by != Some(bot_id))
        .map(|_| format!("{bot}\u{2019}s copy"));
    let name = project.map(|(title, _)| title).unwrap_or_default();
    let line = match (&copy, name.is_empty()) {
        (Some(copy), false) => format!("{name}, {copy}"),
        (Some(copy), true) => copy.clone(),
        (None, _) => name.to_owned(),
    };
    let title = match &copy {
        Some(_) => format!(
            "Works in {bot}\u{2019}s copy of {}",
            if name.is_empty() { "the project" } else { name }
        ),
        None => format!(
            "Works in {}",
            if name.is_empty() { "its project" } else { name }
        ),
    };
    Place { copy, line, title }
}

pub(crate) fn write_to(state: &AppState) -> Option<String> {
    let name = |id: &str| {
        state
            .bots
            .by_id(id)
            .map_or_else(|| id.to_owned(), |bot| bot.name.clone())
    };
    if let Some(chat) = of(state) {
        let title = state
            .projects
            .chat_activity
            .get(&state.chat.selected_chat)
            .and_then(|activity| activity.summary.as_ref())
            .map(|summary| summary.title.clone())
            .filter(|title| !title.trim().is_empty());
        return Some(match title {
            Some(title) if chat.multi() => title,
            _ => name(chat.speaker()),
        });
    }
    let history = &state.chat.history;
    (state.chat.selected_chat != 0 && history.chat == state.chat.selected_chat as i64)
        .then(|| history.started_by.as_deref().map(name))
        .flatten()
}

/// The bot a stored line came from, when one wrote it.
pub(crate) fn sender(message: &TranscriptMessage) -> Option<String> {
    match &message.sender {
        Some(MessageSender::Bot { bot_id }) => Some(bot_id.clone()),
        Some(_) => None,
        None => message.bot_id.clone(),
    }
}

/// How a row takes part in the flow.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Kind {
    /// Something said: a bubble.
    Said,
    /// Thinking or a tool on the way to a reply: the folded work line.
    Work,
    /// A card, a notice or a plan: in the run, but no bubble.
    Card,
}

/// One row's place in the flow.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Bubble {
    /// The bot it belongs to; `None` is you.
    pub bot: Option<String>,
    /// It opens its run: the bot's face (and, in a group, its name) goes first.
    pub head: bool,
    /// A bubble sits right above or below in the same run, so the corners join.
    pub up: bool,
    pub down: bool,
    /// When it was said (carried from the row before when it has no time).
    pub at: Option<i64>,
    /// A day line goes above it, for this time: a new day or, in a 1:1 chat, a
    /// pause of an hour or more.
    pub day: Option<i64>,
}

impl Bubble {
    pub(crate) fn class(&self) -> &'static str {
        match (self.up, self.down, self.head && self.bot.is_some()) {
            (true, true, _) => "bc-bubble up down",
            (true, false, _) => "bc-bubble up",
            (false, true, true) => "bc-bubble lead down",
            (false, true, false) => "bc-bubble down",
            (false, false, true) => "bc-bubble lead",
            (false, false, false) => "bc-bubble",
        }
    }
    /// The row's side: `them` for a bot, `you` for you.
    pub(crate) fn side(&self) -> &'static str {
        if self.bot.is_some() {
            "them"
        } else {
            "you"
        }
    }
}

/// What follows the saved rows while a bot is on it: who it is, whether its
/// run starts there, and whether to show it typing.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Tail {
    pub bot: String,
    pub head: bool,
    pub up: bool,
    pub typing: bool,
}

/// One row as `layout` reads it: what it is, whether you wrote it, the bot that
/// wrote it when one did, and when it was said (UTC seconds) when that is known.
pub(crate) struct Line<'a> {
    pub kind: Kind,
    pub yours: bool,
    pub bot: Option<&'a str>,
    pub at: Option<i64>,
}

/// A run breaks after a pause longer than this.
pub(crate) const GROUP_GAP: i64 = 10 * 60;
/// In a 1:1 chat a pause this long gets its own time line, even on the same day.
pub(crate) const TIME_GAP: i64 = 60 * 60;

/// The flow's runs. Work belongs to the bot that did it when it says so, else to
/// whoever speaks next; at the end (still running) it is the chat's bot. A run
/// breaks where its author changes, at the "New" line (`new_at`, an index), at a
/// day line and after a pause of more than ten minutes. A day line goes where
/// the day changes and, with `pauses` (a 1:1 chat), after an hour's pause.
/// Back-to-back work is one folded line, so only its first row counts.
/// `offset` is the viewer's UTC offset in minutes at a time.
pub(crate) fn layout(
    lines: &[Line<'_>],
    speaker: &str,
    new_at: Option<usize>,
    pauses: bool,
    offset: impl Fn(i64) -> i32,
) -> Vec<Bubble> {
    let mut authors = vec![None::<String>; lines.len()];
    let mut next = speaker.to_owned();
    for (index, line) in lines.iter().enumerate().rev() {
        authors[index] = if line.yours && line.bot.is_none() {
            next = speaker.to_owned();
            None
        } else if line.kind == Kind::Work {
            Some(line.bot.map_or_else(|| next.clone(), str::to_owned))
        } else {
            next = line.bot.unwrap_or(speaker).to_owned();
            if line.yours {
                let author = next.clone();
                next = speaker.to_owned();
                Some(author)
            } else {
                Some(next.clone())
            }
        };
    }
    let mut times = vec![None::<i64>; lines.len()];
    let mut days = vec![None::<i64>; lines.len()];
    let mut paused = vec![false; lines.len()];
    let (mut carried, mut day, mut last) = (None::<i64>, None::<i64>, None::<i64>);
    for (index, line) in lines.iter().enumerate() {
        let at = line.at.or(carried);
        carried = at;
        times[index] = at;
        let folded = index > 0
            && line.kind == Kind::Work
            && lines[index - 1].kind == Kind::Work
            && authors[index] == authors[index - 1];
        let Some(at) = at.filter(|_| !folded) else {
            continue;
        };
        let today = crate::features::attention::needs::day_start(at, offset(at));
        if day != Some(today) || (pauses && last.is_some_and(|last| at - last >= TIME_GAP)) {
            days[index] = Some(at);
            day = Some(today);
        }
        paused[index] = last.is_some_and(|last| at - last > GROUP_GAP);
        last = Some(at);
    }
    let starts = |index: usize| {
        index == 0
            || Some(index) == new_at
            || authors[index] != authors[index - 1]
            || days[index].is_some()
            || paused[index]
    };
    let said = |index: usize| lines.get(index).is_some_and(|line| line.kind == Kind::Said);
    (0..lines.len())
        .map(|index| {
            let head = starts(index);
            let ends = index + 1 == lines.len() || starts(index + 1);
            Bubble {
                bot: authors[index].clone(),
                head,
                up: said(index) && !head && said(index - 1),
                down: said(index) && !ends && said(index + 1),
                at: times[index],
                day: days[index],
            }
        })
        .collect()
}

/// A reply that holds a table, code, headings or a lot of text takes the whole
/// column, like a document.
pub(crate) fn wide(text: &str) -> bool {
    text.chars().count() > 900
        || text.lines().any(|line| {
            let line = line.trim();
            (line.len() > 1 && line.starts_with('|') && line.ends_with('|'))
                || line.starts_with("```")
                || line.starts_with("~~~")
        })
        || text.lines().any(|line| {
            let hashes = line.bytes().take_while(|byte| *byte == b'#').count();
            (1..=4).contains(&hashes) && line[hashes..].starts_with(' ')
        })
}

/// A day line: "Today 9:05", "Yesterday 18:30", a weekday in the last week
/// ("Tuesday 9:05"), else "Nov 18 9:05", with the year when it isn't this one.
pub(crate) fn day_line(at: i64, now: i64, offset_minutes: i32) -> String {
    use crate::features::attention::needs::{clock, day_start};
    const DAY: i64 = 86_400;
    use crate::features::formatting::{month_day, weekday, year};
    let days = (day_start(now, offset_minutes) - day_start(at, offset_minutes)).div_euclid(DAY);
    let day = match days {
        0 => "Today".to_owned(),
        1 => "Yesterday".to_owned(),
        2..=6 => weekday(at, offset_minutes).to_owned(),
        _ if year(at, offset_minutes) != year(now, offset_minutes) => {
            format!(
                "{}, {}",
                month_day(at, offset_minutes),
                year(at, offset_minutes)
            )
        }
        _ => month_day(at, offset_minutes),
    };
    format!("{day} {}", clock(at, offset_minutes))
}

/// The day line above a row.
#[component]
pub(crate) fn DayLine(at: i64) -> Element {
    let now = crate::platform::clock::now_seconds();
    let label = day_line(at, now, crate::platform::clock::utc_offset_minutes(at));
    rsx! {
        div { class: "bc-day", role: "separator", span { "{label}" } }
    }
}

/// When a bubble was said, beside it on hover: "9:05".
pub(crate) fn clock_at(at: i64) -> String {
    crate::features::attention::needs::clock(at, crate::platform::clock::utc_offset_minutes(at))
}

fn bot_name(app: Signal<AppState>, id: &str) -> String {
    app.read()
        .bots
        .by_id(id)
        .map_or_else(|| id.to_owned(), |bot| bot.name.clone())
}

/// The bot's page: Settings on the wide layout, its sheet on the phone.
pub(crate) fn open_bot(app: Signal<AppState>, id: &str, phone: bool) {
    if !phone {
        crate::features::bots::open_settings(dioxus::router::navigator(), Some(id));
        return;
    }
    let bot = app.peek().bots.by_id(id).cloned();
    if let Some(bot) = bot {
        crate::features::bots::open_edit(app, &bot);
    }
}

/// What opens a bot's run. Wide: its face beside the first bubble and, in a
/// group, its name above. Phone: its face (and name, in a group) on a line of
/// their own, with the run's time. The face opens the bot's page.
#[component]
pub(crate) fn RunHead(
    app: Signal<AppState>,
    bot: String,
    multi: bool,
    phone: bool,
    #[props(default)] at: Option<i64>,
) -> Element {
    let name = bot_name(app, &bot);
    let id = bot.clone();
    let run_at = at.filter(|_| phone).map(clock_at);
    rsx! {
        Div { class: if phone { "bc-head phone" } else if multi { "bc-head named" } else { "bc-head" },
            "data-avatar-host": "",
            Button { class: "bc-face", r#type: "button", aria_label: "Open {name}’s page",
                onclick: move |_| open_bot(app, &id, phone),
                BotAvatar { id: bot.clone(), size: if phone { 26 } else { 28 }, row: true, badge: false }
                if phone && multi { b { "{name}" } }
            }
            if !phone && multi { b { class: "bc-name", "{name}" } }
            if let Some(said) = run_at { time { "{said}" } }
        }
    }
}

/// The bot is on it and has said nothing yet.
#[component]
pub(crate) fn Typing(#[props(default)] up: bool) -> Element {
    rsx! {
        Div { class: "bc-row", "data-bc": "them",
            Div { class: if up { "bc-bubble bc-typing up" } else { "bc-bubble bc-typing lead" }, role: "status", aria_label: "Typing",
                i {} i {} i {}
            }
        }
    }
}

/// A bot's reply as a bubble. Wide: Copy and Fork beside it on hover. Phone: hold
/// it for them.
#[component]
pub(crate) fn Reply(
    app: Signal<AppState>,
    bubble: Bubble,
    message_id: usize,
    display: String,
    content: String,
    page: Option<(u64, bool)>,
    epoch: u64,
    offset: u32,
    selected_chat: i64,
    fork_pending: bool,
    actions: bool,
) -> Element {
    let phone = !crate::routes::use_wide_layout_when(true);
    let mut sheet = use_signal(|| None::<bool>);
    let hold = crate::primitives::hold::use_hold(
        use_callback(move |point: crate::primitives::hold::HoldPoint| sheet.set(Some(point.held))),
        use_callback(move |()| {
            if sheet.peek().is_some() {
                sheet.set(Some(false));
            }
        }),
    );
    let fork_disabled = fork_pending || selected_chat == 0 || page.is_none();
    // The time shows once the reply has settled (it has a saved row).
    let said_at = bubble.at.filter(|_| page.is_some()).map(clock_at);
    let class = bubble.class();
    let held = phone && actions;
    rsx! {
        Div { class: if wide(&content) { "bc-row wide" } else { "bc-row" }, "data-bc": "them",
            "data-answer-text": "true", role: "article",
            onpointerdown: move |event| if held { hold.down(event) },
            onpointermove: move |event| if held { hold.moved(event) },
            onpointerup: move |event| if held { hold.up(event) },
            onpointercancel: move |event| if held { hold.up(event) },
            oncontextmenu: move |event| if held { hold.menu(event) },
            onclick: move |event| if held { let _ = hold.swallowed(&event); },
            Div { class,
                super::transcript::Markdown { content: display, class: "transcript-markdown text-kanto-primary" }
            }
            if !phone && (actions || said_at.is_some()) {
                span { class: "bc-side", aria_label: if actions { "Message actions" },
                    if let Some(said) = said_at.clone() { time { "{said}" } }
                    if actions {
                        crate::features::conversations::history::MessageCopy {
                            key: "{selected_chat}-{epoch}-copy-response", app, message_id, content: content.clone(), metadata: page,
                            epoch, offset, label: "Copy",
                        }
                        Button { class: "bc-fork", r#type: "button", title: "Fork", aria_label: "Fork from this reply",
                            disabled: fork_disabled,
                            onclick: move |_| crate::features::conversations::fork(app, message_id as i64),
                            IconBranch {}
                        }
                    }
                }
            }
        }
        if let Some(held) = sheet() {
            ReplySheet { app, held, message_id, content, page, epoch, offset, fork_disabled,
                on_close: move |_| sheet.set(None),
                on_release: move |_| sheet.set(Some(false)),
            }
        }
    }
}

#[component]
fn ReplySheet(
    app: Signal<AppState>,
    held: bool,
    message_id: usize,
    content: String,
    page: Option<(u64, bool)>,
    epoch: u64,
    offset: u32,
    fork_disabled: bool,
    on_close: EventHandler<()>,
    on_release: EventHandler<()>,
) -> Element {
    use crate::components::mobile::sheet::{use_sheet_gate, Sheet};
    let gate = use_sheet_gate();
    let clipboard = use_context::<crate::platform::clipboard::Clipboard>();
    rsx! {
        Sheet { label: "Reply", gate, held, on_close, on_release,
            Button { class: "chat-actions-option", r#type: "button", disabled: held, autofocus: !held,
                onclick: move |_| {
                    if gate.swallowed() { return; }
                    on_close.call(());
                    let source = crate::features::run_view::capture(app);
                    let content = content.clone();
                    let clipboard = clipboard.clone();
                    spawn(async move {
                        let copied = crate::features::conversations::history::copy_message(&source, message_id, content, page, epoch, offset, &clipboard).await;
                        if let Err(failure) = copied {
                            if source.transcript_current() {
                                crate::features::notice::show(app, &failure);
                            }
                        }
                    });
                },
                IconCopy {}
                "Copy"
            }
            Button { class: "chat-actions-option", r#type: "button", disabled: held || fork_disabled,
                onclick: move |_| {
                    if gate.swallowed() { return; }
                    on_close.call(());
                    crate::features::conversations::fork(app, message_id as i64);
                },
                IconBranch {}
                "Fork from here"
            }
        }
    }
}

/// A bot's request: to run something, or for a project or secret it needs.
#[derive(Clone, Debug, PartialEq)]
struct Ask {
    id: String,
    bot: String,
    title: String,
    command: Option<String>,
    cut: bool,
    /// The project or secret it is about, when it isn't a command.
    thing: String,
    /// The thing's icon: a folder for a project, a key for a secret.
    icon: Option<&'static str>,
    /// The bot keeps going while this one step waits; a project ask stops it.
    carries_on: bool,
}

impl Ask {
    fn new(
        id: &str,
        bot: &str,
        action: &str,
        command: Option<&String>,
        truncated: Option<bool>,
        scope: &BotScope,
        project: impl Fn(&str) -> String,
    ) -> Self {
        let command = command
            .cloned()
            .filter(|command| !command.trim().is_empty());
        Self {
            id: id.to_owned(),
            bot: bot.to_owned(),
            title: if action == "run a command" {
                "Wants to run".into()
            } else {
                format!("Wants to {}", action.to_lowercase())
            },
            cut: command.is_some() && truncated == Some(true),
            command,
            thing: match scope {
                BotScope::Project(id) => project(id),
                BotScope::Secret(name) => name.clone(),
                _ => String::new(),
            },
            icon: match scope {
                BotScope::Project(_) => Some("folder"),
                BotScope::Secret(_) => Some("key"),
                _ => None,
            },
            carries_on: !matches!(scope, BotScope::Project(_) | BotScope::AllProjects),
        }
    }

    fn from_row(row: &AttentionRow, project: impl Fn(&str) -> String) -> Option<Self> {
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
        Some(Self::new(
            ask_id,
            bot_name,
            action,
            command.as_ref(),
            *command_truncated,
            scope,
            project,
        ))
    }

    fn from_saved(ask: &BotAsk, bot: &str, project: impl Fn(&str) -> String) -> Self {
        Self::new(
            &ask.id,
            bot,
            &ask.action,
            ask.command.as_ref(),
            ask.command_truncated,
            &ask.scope,
            project,
        )
    }
}

/// How a request ended: the word that takes the buttons' place.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Settled {
    Allowed,
    Denied,
    /// The run stopped before anyone answered.
    Unanswered,
}

impl Settled {
    fn of(answer: BotAskAnswer) -> Self {
        match answer {
            BotAskAnswer::Allowed => Self::Allowed,
            BotAskAnswer::DeniedByYou => Self::Denied,
            BotAskAnswer::Stopped => Self::Unanswered,
        }
    }

    fn chosen(allow: bool) -> Self {
        if allow {
            Self::Allowed
        } else {
            Self::Denied
        }
    }

    fn word(self) -> &'static str {
        match self {
            Self::Allowed => "Allowed",
            Self::Denied => "Denied",
            Self::Unanswered => "Not answered",
        }
    }
}

/// A registered project's name, else its id.
fn project_label(state: &AppState, id: &str) -> String {
    state
        .projects
        .registered
        .iter()
        .find(|directory| directory.id == id)
        .map_or_else(|| id.to_owned(), |directory| directory.label.clone())
}

/// The one toast for an answer that didn't go through.
pub(crate) fn ask_failure(error: &ClientError) -> &'static str {
    match error {
        ClientError::Conflict => "It was already answered.",
        ClientError::Forbidden => "That project is no longer there.",
        _ => "Couldn't send the answer.",
    }
}

/// The ids of the requests the open chat's transcript holds, on their own row
/// or on the call that asked; those draw in place, never in the strip too.
pub(crate) fn in_transcript(state: &AppState) -> BTreeSet<String> {
    state
        .chat
        .messages
        .iter()
        .filter_map(|message| message.tool.as_ref())
        .filter_map(crate::features::tool_message::parse_tool_presentation)
        .flat_map(|presentation| presentation.bot_asks.into_iter().map(|ask| ask.id))
        .collect()
}

/// Sends the answer; on success the attention list reads again. A refusal
/// (answered elsewhere, or the project gone) is one toast and the list reads
/// again too, since that request is closed.
fn answer(
    app: Signal<AppState>,
    live: crate::features::attention::Live,
    mut busy: Signal<Option<String>>,
    id: String,
    allow: bool,
    done: impl FnOnce() + 'static,
) {
    if busy.peek().is_some() {
        return;
    }
    busy.set(Some(id.clone()));
    let source = crate::features::run_view::capture(app);
    spawn(async move {
        let result = async {
            source.revalidate_retained().await?;
            source.retained_endpoint()?.answer_bot_ask(id, allow).await
        }
        .await;
        busy.set(None);
        if !source.authority_current() {
            return;
        }
        match result {
            Ok(()) => {
                done();
                live.reload();
            }
            Err(error) => {
                crate::features::notice::show(app, ask_failure(&error));
                if matches!(error, ClientError::Conflict | ClientError::Forbidden) {
                    live.reload();
                }
            }
        }
    });
}

/// One request as the mock draws it: a card in a bot chat (what it wants, the
/// thing it names, then Deny and Allow, or the word your answer left), or the
/// one quiet run-notice line in your own chat.
#[component]
fn AskCard(
    ask: Ask,
    settled: Option<Settled>,
    line: bool,
    waiting: bool,
    on_answer: EventHandler<bool>,
) -> Element {
    use crate::features::settings::kit::SkIcon;
    if line {
        let who = if ask.bot.trim().is_empty() {
            "The agent".to_owned()
        } else {
            ask.bot.clone()
        };
        let wants = ask.title.to_lowercase();
        return rsx! {
            div { class: "run-notice", "data-type": "approval", role: "group", aria_label: "{who} needs your OK",
                span { class: "run-notice-icon", crate::components::shared::icons::IconShield {} }
                span { class: "run-notice-body",
                    span { class: "run-notice-text",
                        "{who} {wants} "
                        if let Some(command) = ask.command.as_deref() {
                            code { "{command}" if ask.cut { "…" } }
                        } else if !ask.thing.is_empty() {
                            code { "{ask.thing}" }
                        }
                    }
                    match settled {
                        Some(settled) => rsx! { span { class: "run-notice-meta", role: "status", "{settled.word()}" } },
                        None => rsx! {
                            span { class: "run-notice-actions",
                                Button { class: "run-notice-action", r#type: "button", disabled: waiting, onclick: move |_| on_answer.call(false), "Deny" }
                                Button { class: "run-notice-action", r#type: "button", disabled: waiting, onclick: move |_| on_answer.call(true), "Allow" }
                            }
                        },
                    }
                }
            }
        };
    }
    let label = if settled.is_none() && !ask.thing.is_empty() {
        format!("{} · {} · {}", ask.bot, ask.thing, ask.title)
    } else {
        ask.title.clone()
    };
    rsx! {
        Div { class: "bc-row card", "data-bc": "them",
            Div { class: "bc-card bc-request", role: "group", aria_label: label,
                p { class: "bc-card-title", crate::components::shared::icons::IconShield {} "{ask.title}" }
                if let Some(command) = ask.command.as_deref() {
                    code { class: "bc-command", "{command}" if ask.cut { "…" } }
                } else if !ask.thing.is_empty() {
                    p { class: "bc-request-thing",
                        if let Some(icon) = ask.icon {
                            span { class: "bc-request-icon", SkIcon { name: icon, size: 14 } }
                        }
                        span { class: "bc-request-text",
                            span { class: if ask.icon == Some("key") { "bc-request-where mono" } else { "bc-request-where" }, title: ask.thing.clone(), "{ask.thing}" }
                        }
                    }
                }
                Div { class: "bc-card-actions",
                    match settled {
                        Some(settled) => rsx! {
                            span { class: if settled == Settled::Allowed { "bc-settled" } else { "bc-settled denied" }, role: "status",
                                if settled == Settled::Allowed { IconCheck {} }
                                "{settled.word()}"
                            }
                        },
                        None => rsx! {
                            if ask.carries_on { span { class: "bc-meanwhile", "Carrying on meanwhile" } }
                            Button { class: "sk-btn", r#type: "button", disabled: waiting, onclick: move |_| on_answer.call(false), "Deny" }
                            Button { class: "sk-btn", r#type: "button", disabled: waiting, onclick: move |_| on_answer.call(true), "Allow" }
                        },
                    }
                }
            }
        }
    }
}

/// The chat's open requests from the attention list that its transcript
/// doesn't hold, answered in place with the dashboard's Deny and Allow. Your
/// choice takes the buttons' place. A bot chat shows each as a card; your own
/// chat as one quiet line (`line`), as the mock's run notice.
#[component]
pub(crate) fn Approvals(
    app: Signal<AppState>,
    chat_id: i64,
    #[props(default)] line: bool,
) -> Element {
    let live = crate::features::attention::use_live(app);
    let mut answered = use_signal(Vec::<(Ask, bool)>::new);
    let busy = use_signal(|| None::<String>);
    let feed = live.feed.read();
    let state = app.read();
    let held = in_transcript(&state);
    let open: Vec<Ask> = feed
        .as_ref()
        .map(|feed| {
            feed.rows
                .iter()
                .filter(|row| row.chat_id == Some(chat_id))
                .filter_map(|row| Ask::from_row(row, |id| project_label(&state, id)))
                .filter(|ask| !held.contains(&ask.id))
                .filter(|ask| answered.read().iter().all(|(done, _)| done.id != ask.id))
                .collect()
        })
        .unwrap_or_default();
    drop(feed);
    drop(state);
    let cards: Vec<(Ask, Option<Settled>)> = answered
        .read()
        .iter()
        .filter(|(ask, _)| !held.contains(&ask.id))
        .map(|(ask, allowed)| (ask.clone(), Some(Settled::chosen(*allowed))))
        .chain(open.into_iter().map(|ask| (ask, None)))
        .collect();
    rsx! {
        for (ask, settled) in cards {
            AskCard { key: "{ask.id}", ask: ask.clone(), settled, line, waiting: busy().is_some(),
                on_answer: move |allow: bool| {
                    let done = ask.clone();
                    answer(app, live, busy, ask.id.clone(), allow, move || answered.write().push((done, allow)));
                } }
        }
    }
}

/// The requests a run saved in the transcript (its `bot_ask` call), drawn where
/// they were asked: open ones with Deny and Allow, answered ones with the word
/// the answer left. They settle when the run reports the answer.
#[component]
pub(crate) fn SavedAsks(app: Signal<AppState>, asks: Vec<BotAsk>) -> Element {
    let live = crate::features::attention::use_live(app);
    let mut answered = use_signal(BTreeMap::<String, bool>::new);
    let busy = use_signal(|| None::<String>);
    let state = app.read();
    let line = of(&state).is_none();
    let cards: Vec<(Ask, Option<Settled>)> = asks
        .iter()
        .map(|ask| {
            let bot = state
                .bots
                .by_id(&ask.bot_id)
                .map(|bot| bot.name.clone())
                .unwrap_or_default();
            let settled = ask
                .answer
                .map(Settled::of)
                .or_else(|| answered.read().get(&ask.id).copied().map(Settled::chosen));
            (
                Ask::from_saved(ask, &bot, |id| project_label(&state, id)),
                settled,
            )
        })
        .collect();
    drop(state);
    rsx! {
        for (ask, settled) in cards {
            AskCard { key: "{ask.id}", ask: ask.clone(), settled, line, waiting: busy().is_some(),
                on_answer: move |allow: bool| {
                    let id = ask.id.clone();
                    answer(app, live, busy, ask.id.clone(), allow, move || { answered.write().insert(id, allow); });
                } }
        }
    }
}

/// The requests a tool call made (a bot wanting a project for it). They draw
/// under the call, where they were asked; a "bot_ask" row draws its own.
pub(crate) fn call_asks(
    tool: &crate::features::conversations::state::ToolCallDisplay,
) -> Vec<BotAsk> {
    if tool.name == "bot_ask" {
        return Vec::new();
    }
    crate::features::tool_message::parse_tool_presentation(tool)
        .map(|presentation| presentation.bot_asks)
        .unwrap_or_default()
}

const STARTERS: [&str; 3] = [
    "What can you do for me?",
    "What do you know about me?",
    "Check in with me every morning",
];

/// A bot's own chat with nothing in it yet: its face, name and what it does,
/// then a few ways to start. `None` when the chat isn't one bot's own.
pub(crate) fn intro_bot(state: &AppState) -> Option<String> {
    of(state)
        .filter(|chat| !chat.multi())
        .map(|chat| chat.speaker().to_owned())
        .filter(|id| state.bots.by_id(id).is_some())
}

#[component]
pub(crate) fn Intro(app: Signal<AppState>, bot: String) -> Element {
    let (name, tagline) = app
        .read()
        .bots
        .by_id(&bot)
        .map_or_else(Default::default, |bot| {
            let tagline = bot
                .tag
                .as_deref()
                .map(str::trim)
                .filter(|tag| !tag.is_empty())
                .or_else(|| {
                    bot.instructions
                        .lines()
                        .map(str::trim)
                        .find(|line| !line.is_empty())
                })
                .unwrap_or("Your bot")
                .to_owned();
            (bot.name.clone(), tagline)
        });
    rsx! {
        style { dangerous_inner_html: STYLE }
        Div { class: "bot-empty",
            BotAvatar { id: bot.clone(), size: 64 }
            h1 { "{name}" }
            p { "{tagline}" }
            Div { class: "bot-empty-starters",
                for text in STARTERS {
                    Button { key: "{text}", class: "bot-empty-starter", r#type: "button",
                        onclick: move |_| start(app, text),
                        "{text}"
                    }
                }
            }
        }
    }
}

/// Puts a starter in the message box, as an ordinary edit there.
fn start(app: Signal<AppState>, text: &'static str) {
    let Some(owner) = crate::features::chat_sessions::active_owner(&app.peek()) else {
        return;
    };
    let focus = crate::primitives::focus::current();
    let dom_id = format!("chat-message-editor-{owner}");
    spawn(async move {
        let added = async {
            if !crate::platform::input::insertion::supported() {
                return Err(());
            }
            let editor = focus.focus_editor(&dom_id).await.map_err(|_| ())?;
            if crate::features::chat_sessions::active_owner(&app.peek()) != Some(owner) {
                return Err(());
            }
            let expected = app.peek().chat.input.clone();
            crate::platform::input::insertion::insert(editor, dom_id, expected, text.to_owned())
                .await
                .map_err(|_| ())
        }
        .await;
        if added.is_err()
            && crate::features::chat_sessions::active_owner(&app.peek()) == Some(owner)
        {
            crate::features::notice::show(app, "Couldn’t add that to your message.");
        }
    });
}

#[component]
fn IconBranch() -> Element {
    rsx! {
        svg { style: crate::components::shared::icons::OUTLINE_ICON_STYLE, view_box: "0 0 24 24", "aria-hidden": "true",
            circle { cx: "6", cy: "5", r: "2" }
            circle { cx: "18", cy: "5", r: "2" }
            circle { cx: "12", cy: "19", r: "2" }
            path { d: "M6 7v2c0 3 2 5 6 5s6-2 6-5V7M12 14v3" }
        }
    }
}

#[component]
fn IconCopy() -> Element {
    rsx! {
        svg { style: crate::components::shared::icons::OUTLINE_ICON_STYLE, view_box: "0 0 24 24", "aria-hidden": "true",
            rect { x: "8", y: "8", width: "11", height: "11", rx: "2" }
            path { d: "M16 8V6a2 2 0 0 0-2-2H6a2 2 0 0 0-2 2v8a2 2 0 0 0 2 2h2" }
        }
    }
}

#[component]
fn IconCheck() -> Element {
    rsx! {
        svg { style: crate::components::shared::icons::OUTLINE_ICON_STYLE, view_box: "0 0 24 24", "aria-hidden": "true",
            path { d: "m5 12 4 4L19 6" }
        }
    }
}

pub(crate) mod asked;

#[cfg(test)]
mod tests;
