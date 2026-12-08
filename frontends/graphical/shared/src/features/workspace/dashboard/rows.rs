//! Needs you on the wide dashboard, after the mock's NeedsList and NeedsRow:
//! one card of rows, most urgent first, each with the buttons that settle it.
//! Acting on a row does it at once; the row shows the word for what you chose,
//! holds a moment, then slides shut. A refused action brings the row back and
//! says so once in the app's toast. Also the kit pieces the page's lists share:
//! the one Row, "Show all N", and the fold every row and section opens and
//! shuts with.
use super::{Ctx, Glyph};
use crate::features::attention::{
    requests::{Kind, Request, Settle},
    Live,
};
use crate::features::run_view::Source;
use crate::primitives::controls::{Button, Div, Form, Input};
use dioxus::prelude::*;
use kanto_client::{
    attention::AttentionConnection, bots::BotConnection, connection::ClientError,
    connectors::ConnectorConnection, schedules::SchedulesConnection,
};
use kanto_contracts::{
    bots::BotChangeTarget,
    connectors::{ConnectorLifecycle, LifecycleAction},
    runs::{
        questions::AnswerQuestion,
        submissions::{RetryOutcome, RetryRequest},
    },
    schedules::{DecideScheduleOccurrence, ScheduleDecision, ScheduleMutation},
};
use std::{collections::BTreeSet, time::Duration};

/// How long a settled row shows its word before it slides shut.
const HOLD: Duration = Duration::from_millis(520);
/// How long a row or a section takes to slide open or shut.
pub(crate) const FOLD: Duration = Duration::from_millis(220);

/// Rows settled here: held on screen with their word, then kept out of the
/// list until the machine's list drops them too.
#[derive(Clone, Copy)]
pub(crate) struct Hold {
    /// Settled rows still on screen, and the place each had in the list.
    held: Signal<Vec<(Request, usize)>>,
    /// Held rows sliding shut.
    closing: Signal<BTreeSet<String>>,
    pub(crate) gone: Signal<BTreeSet<String>>,
}

pub(crate) fn use_hold() -> Hold {
    Hold {
        held: use_signal(Vec::new),
        closing: use_signal(BTreeSet::new),
        gone: use_signal(BTreeSet::new),
    }
}

impl Hold {
    /// Holds a settled row where it sat, then lets it slide out. The timers run
    /// on the connection's scope, so a row or a page that closes meanwhile
    /// leaves nothing behind.
    fn keep(mut self, need: Request, at: usize, reduced: bool, source: &Source) {
        let id = need.id.clone();
        if self.held.peek().iter().any(|(row, _)| row.id == id) {
            return;
        }
        if let Ok(mut gone) = self.gone.try_write() {
            gone.insert(id.clone());
        }
        if let Ok(mut held) = self.held.try_write() {
            held.push((need, at));
        }
        source.spawn(async move {
            if !reduced {
                futures_timer::Delay::new(HOLD).await;
            }
            match self.closing.try_write() {
                Ok(mut closing) => closing.insert(id.clone()),
                Err(_) => return,
            };
            if !reduced {
                futures_timer::Delay::new(FOLD).await;
            }
            self.release(&id);
        });
    }
    fn release(mut self, id: &str) {
        if let Ok(mut held) = self.held.try_write() {
            held.retain(|(row, _)| row.id != id);
        }
        if let Ok(mut closing) = self.closing.try_write() {
            closing.remove(id);
        }
    }
    /// The machine refused: the row comes back as it was.
    fn restore(mut self, id: &str) {
        self.release(id);
        if let Ok(mut gone) = self.gone.try_write() {
            gone.remove(id);
        }
    }
    /// Forgets rows the machine no longer lists.
    pub(crate) fn prune(mut self, listed: &BTreeSet<&str>) {
        let stale = self
            .gone
            .peek()
            .iter()
            .any(|id| !listed.contains(id.as_str()));
        if stale {
            if let Ok(mut gone) = self.gone.try_write() {
                gone.retain(|id| listed.contains(id.as_str()));
            }
        }
    }
}

/// Slides its content open when it appears and shut before it goes, as the
/// mock's `slide` with cubicOut over 220 ms. `intro` makes a fold that is open
/// when it first renders slide open too; without it only later openings move.
/// The motion is CSS (grid rows 1fr ⇄ 0fr), off under reduced motion.
#[component]
pub(crate) fn Fold(
    open: bool,
    #[props(default)] intro: bool,
    #[props(default)] class: String,
    children: Element,
) -> Element {
    let mut last = use_signal(move || open && !intro);
    let mut opening = use_signal(|| 0_u32);
    let mut entered = use_signal(|| None::<u32>);
    let mut drawn = use_signal(move || open);
    use_effect(use_reactive!(|open| {
        let was = *last.peek();
        if open == was {
            return;
        }
        last.set(open);
        if open {
            drawn.set(true);
            let next = *opening.peek() + 1;
            opening.set(next);
            entered.set(Some(next));
        } else {
            let reduced = crate::features::appearance::motion_reduced();
            spawn(async move {
                if !reduced {
                    futures_timer::Delay::new(FOLD).await;
                }
                if !*last.peek() {
                    drawn.set(false);
                }
            });
        }
    }));
    if !open && !drawn() {
        return VNode::empty();
    }
    // A fresh opening is a fresh element, so its slide plays from closed.
    let entering = open && !*last.peek();
    let key = if entering {
        *opening.peek() + 1
    } else {
        *opening.peek()
    };
    let state = if !open {
        "shut"
    } else if entering || *entered.peek() == Some(key) {
        "enter"
    } else {
        "open"
    };
    rsx! {
        Div { key: "{key}", class: "dash-fold {class}", "data-fold": state,
            Div { class: "dash-fold-body", {children} }
        }
    }
}

/// The one list row, as the mock's Row: an icon or face, a title and a muted
/// line, an end slot, and a chevron when the row opens something.
#[component]
pub(crate) fn KitRow(
    title: String,
    #[props(default)] meta: String,
    #[props(default)] onclick: Option<EventHandler<MouseEvent>>,
    #[props(default)] leading: Option<Element>,
    #[props(default)] end: Option<Element>,
) -> Element {
    let body = rsx! {
        {leading}
        span { class: "sk-row-text",
            span { class: "sk-row-title", "{title}" }
            if !meta.is_empty() { span { class: "sk-row-meta", "{meta}" } }
        }
    };
    rsx! {
        Div { class: if onclick.is_some() { "sk-row clickable" } else { "sk-row" },
            if let Some(onclick) = onclick {
                Button { r#type: "button", class: "sk-row-main", onclick: move |event| onclick.call(event), {body} }
            } else {
                Div { class: "sk-row-main", {body} }
            }
            if let Some(end) = end { Div { class: "sk-row-end", {end} } }
            if onclick.is_some() { span { class: "sk-chevron", aria_hidden: "true", Glyph { name: "right", size: 15 } } }
        }
    }
}

/// "Show all N": the card's last row, muted, its label on the rows' title column.
#[component]
pub(crate) fn MoreRow(count: usize, onclick: EventHandler<()>) -> Element {
    rsx! {
        Button { r#type: "button", class: "sk-more-row", aria_expanded: "false", onclick: move |_| onclick.call(()),
            span { "Show all {count}" }
            span { class: "sk-more-chevron", aria_hidden: "true", Glyph { name: "chevron", size: 13 } }
        }
    }
}

/// The Needs you card. Past `limit` the rest fold under "Show all N" and open
/// in place; the fold comes back once the list fits again. A settled row keeps
/// its place while it shows its word, and the next folded row takes the place
/// once it has gone.
#[component]
pub(crate) fn NeedsList(rows: Vec<Request>, now: i64, limit: usize) -> Element {
    let ctx = use_context::<Ctx>();
    let mut all = use_signal(|| false);
    // Rows that appear after the list was first drawn slide in.
    let mut ready = use_signal(|| false);
    use_effect(move || ready.set(true));
    let fits = rows.len() <= limit;
    use_effect(use_reactive!(|fits| if fits && *all.peek() {
        all.set(false);
    }));
    let held = ctx.hold.held.read().clone();
    let closing = ctx.hold.closing.read().clone();
    let room = if all() {
        rows.len()
    } else {
        limit.saturating_sub(held.len()).min(rows.len())
    };
    let more = rows.len() - room;
    let mut shown: Vec<Request> = rows[..room].to_vec();
    let mut places = held;
    places.sort_by_key(|(_, at)| *at);
    for (need, at) in places {
        let at = at.min(shown.len());
        shown.insert(at, need);
    }
    if shown.is_empty() {
        return VNode::empty();
    }
    let intro = *ready.peek();
    rsx! {
        Div { class: "needs-list", role: "list", aria_label: "Needs you",
            for (index, need) in shown.into_iter().enumerate() {
                Fold { key: "{need.id}", class: "need-item", open: !closing.contains(&need.id), intro,
                    Div { role: "listitem", NeedsRow { need, now, index } }
                }
            }
            Fold { class: "needs-all", open: more > 0, MoreRow { count: rows.len(), onclick: move |_| all.set(true) } }
        }
    }
}

/// One request: who is asking and where, what it wants, how long ago, and its buttons.
#[component]
fn NeedsRow(need: Request, now: i64, index: usize) -> Element {
    let ctx = use_context::<Ctx>();
    let phone = ctx.phone.is_some();
    let mut settled = use_signal(|| None::<&'static str>);
    let mut answering = use_signal(|| false);
    let mut signing = use_signal(|| false);
    let mut reply = use_signal(String::new);
    // Allow in place only when the whole command shows; cut off, Allow… opens the chat at it.
    let mut measured = use_signal(|| false);
    let mut command = use_signal(|| None::<std::rc::Rc<MountedData>>);
    let measure = move || {
        let Some(element) = command.peek().clone() else {
            return;
        };
        spawn(async move {
            if let (Ok(scroll), Ok(rect)) = (
                element.get_scroll_size().await,
                element.get_client_rect().await,
            ) {
                let over = scroll.width > rect.width() + 1.0;
                if *measured.peek() != over {
                    measured.set(over);
                }
            }
        });
    };
    let row = need.clone();
    // Do it now; only the word lingers, while the list holds the row.
    let settle = use_callback(move |(word, call): (&'static str, Call)| {
        if settled.peek().is_some() {
            return;
        }
        let source = crate::features::run_view::capture(ctx.app);
        settled.set(Some(word));
        answering.set(false);
        let hold = ctx.hold;
        hold.keep(
            row.clone(),
            index,
            crate::features::appearance::motion_reduced(),
            &source,
        );
        let failure = call.failure();
        let ask = matches!(call, Call::BotAsk { .. });
        let id = row.id.clone();
        let (app, live) = (ctx.app, ctx.live);
        source.clone().spawn(async move {
            let result = perform(&source, live, call).await;
            if !source.authority_current() {
                return;
            }
            // A request answered elsewhere, or for a project now gone, is closed: say so once and read again.
            let closed =
                ask && matches!(&result, Err(ClientError::Conflict | ClientError::Forbidden));
            let failure = match &result {
                Err(error) if ask => crate::features::conversations::botchat::ask_failure(error),
                _ => failure,
            };
            action_feedback(app, &result, failure);
            if closed {
                live.reload();
            } else if result.is_err() {
                hold.restore(&id);
                if let Ok(mut word) = settled.try_write() {
                    *word = None;
                }
            } else {
                live.reload();
            }
        });
    });
    let opens = match need.kind {
        Kind::SignIn => false,
        Kind::Connector => need.bot_id.is_some(),
        Kind::Blocked => true,
        _ => need.chat_id.is_some(),
    };
    let open = {
        let (kind, bot, chat) = (need.kind, need.bot_id.clone(), need.chat_id);
        move |_: MouseEvent| match kind {
            Kind::Connector => {
                if let Some(bot) = &bot {
                    ctx.open_bot(bot);
                }
            }
            Kind::Blocked => ctx.open_scheduled(),
            _ => ctx.open_chat(chat),
        }
    };
    let send = {
        let settle = settle;
        let question = match &need.settle {
            Settle::Answer { question_id, .. } => Some(question_id.clone()),
            _ => None,
        };
        move |text: String| {
            let answer = text.trim().to_owned();
            let Some(question_id) = question.clone() else {
                return;
            };
            if answer.is_empty() {
                return;
            }
            settle.call((
                "Sent",
                Call::Answer {
                    question_id,
                    answer,
                },
            ));
        }
    };
    let buttons = match (settled(), need.settle.clone()) {
        (Some(word), _) => rsx! {
            span { class: "need-settled", role: "status", Glyph { name: "check", size: 14 } "{word}" }
        },
        (None, Settle::Decide { ask_id }) => {
            let deny = ask_id.clone();
            let cut = (need.cut || measured()) && need.chat_id.is_some();
            rsx! {
                Button { r#type: "button", class: "sk-btn",
                    onclick: move |_| settle.call(("Denied", Call::BotAsk { ask_id: deny.clone(), allow: false })), "Deny" }
                if cut {
                    Button { r#type: "button", class: "sk-btn primary", title: "See the whole command first", onclick: open.clone(), "Allow…" }
                } else {
                    Button { r#type: "button", class: "sk-btn primary",
                        onclick: move |_| settle.call(("Allowed", Call::BotAsk { ask_id: ask_id.clone(), allow: true })), "Allow" }
                }
            }
        }
        (None, Settle::Answer { .. }) => rsx! {
            Button { r#type: "button", class: "sk-btn", aria_expanded: answering().to_string(), aria_haspopup: phone.then_some("dialog"),
                onclick: move |_| { let open = *answering.peek(); if !open { reply.set(String::new()); } answering.set(!open); }, "Answer" }
        },
        (None, Settle::OpenChat) => rsx! {
            Button { r#type: "button", class: "sk-btn", onclick: open.clone(), "Answer" }
        },
        (None, Settle::Failed { event_id, run_id }) => {
            let chat = need.chat_id;
            rsx! {
                Button { r#type: "button", class: "sk-btn",
                    onclick: move |_| settle.call(("Dismissed", Call::Dismiss(event_id.clone()))), "Dismiss" }
                if let Some(chat_id) = chat {
                    Button { r#type: "button", class: "sk-btn primary",
                        onclick: move |_| settle.call(("Retrying", Call::Retry { run_id: run_id.clone(), chat_id })), "Retry" }
                }
            }
        }
        (None, Settle::Reconnect { connection_id }) => rsx! {
            Button { r#type: "button", class: "sk-btn",
                onclick: move |_| settle.call(("Reconnected", Call::Reconnect(connection_id.clone()))), "Reconnect" }
        },
        (None, Settle::Fix) => rsx! {
            Button { r#type: "button", class: "sk-btn", onclick: move |_| ctx.open_scheduled(), "Fix" }
        },
        (
            None,
            Settle::SignIn {
                account_id,
                service,
            },
        ) => {
            let row = need.clone();
            rsx! {
                Button { r#type: "button", class: "sk-btn", aria_haspopup: "dialog", aria_expanded: signing().to_string(),
                    onclick: move |_| signing.set(true), "Sign in" }
                if signing() {
                    crate::features::provider_settings::SignInDialog { service, account_id, compact: phone,
                        on_close: move |_| signing.set(false),
                        on_done: move |_| {
                            signing.set(false);
                            if settled.peek().is_some() {
                                return;
                            }
                            settled.set(Some("Signed in"));
                            let source = crate::features::run_view::capture(ctx.app);
                            ctx.hold.keep(row.clone(), index, crate::features::appearance::motion_reduced(), &source);
                            ctx.live.reload();
                        } }
                }
            }
        }
        (None, Settle::Changes { target }) => rsx! {
            Button { r#type: "button", class: "sk-btn",
                onclick: move |_| settle.call(("Discarded", Call::Discard(target.clone()))), "Discard" }
            if need.chat_id.is_some() { Button { r#type: "button", class: "sk-btn primary", onclick: open.clone(), "Review" } }
        },
        (None, Settle::Review) => rsx! {
            if need.chat_id.is_some() { Button { r#type: "button", class: "sk-btn primary", onclick: open.clone(), "Review" } }
        },
        (None, Settle::Open) => rsx! {
            if need.chat_id.is_some() { Button { r#type: "button", class: "sk-btn", onclick: open.clone(), "Open" } }
        },
        (
            None,
            Settle::Confirm {
                schedule_id,
                revision,
                occurrence_id,
            },
        ) => {
            let skip = (schedule_id.clone(), occurrence_id.clone());
            rsx! {
                Button { r#type: "button", class: "sk-btn",
                    onclick: move |_| settle.call(("Skipped", Call::Occurrence { schedule_id: skip.0.clone(), revision, occurrence_id: skip.1.clone(), run: false })), "Skip" }
                Button { r#type: "button", class: "sk-btn primary",
                    onclick: move |_| settle.call(("Started", Call::Occurrence { schedule_id: schedule_id.clone(), revision, occurrence_id: occurrence_id.clone(), run: true })), "Run" }
            }
        }
    };
    let lead = if let Some(id) = need
        .bot_id
        .as_ref()
        .filter(|id| crate::components::shared::avatar::bot_picture(id).is_some())
    {
        rsx! { crate::components::shared::avatar::BotAvatar { id: id.clone(), size: if phone { 25 } else { 20 } } }
    } else if let Some(logo) = need.logo {
        rsx! { crate::features::provider_settings::ProviderLogo { logo_svg: logo } }
    } else {
        rsx! { Glyph { name: need.kind.icon(), size: 16 } }
    };
    let options = match &need.settle {
        Settle::Answer { options, .. } => options.clone(),
        _ => Vec::new(),
    };
    let sheet_options = options.clone();
    let placeholder = if options.is_empty() {
        "Your answer"
    } else {
        "Or write your own"
    };
    let send_typed = send.clone();
    let send_sheet = send.clone();
    let mut classes = vec!["need-row"];
    if answering() && !phone {
        classes.push("answering");
    }
    if settled().is_some() {
        classes.push("settled");
    }
    let classes = classes.join(" ");
    let kind = format!("{:?}", need.kind).to_lowercase();
    rsx! {
        Div { class: "{classes}", "data-kind": "{kind}",
            span { class: if need.kind == Kind::Failed { "need-lead bad" } else { "need-lead" }, aria_hidden: "true", {lead} }
            Div { class: "need-head",
                if opens {
                    Button { r#type: "button", class: "need-who", onclick: open.clone(), "{need.who}" }
                } else {
                    strong { class: "need-who", "{need.who}" }
                }
                if !need.place.is_empty() { span { class: "need-where", "{need.place}" } }
            }
            time { class: "need-ago", {crate::features::attention::needs::age(need.at, now)} }
            Div { class: "need-text",
                if let Some(text) = need.command.clone() {
                    span { class: "need-what", "{need.text}" }
                    code { title: "{text}",
                        onmounted: move |event: MountedEvent| { command.set(Some(event.data())); measure(); },
                        onresize: move |_| measure(),
                        "{text}" }
                } else {
                    span { "{need.text}" }
                }
            }
            Div { class: "need-buttons", {buttons} }
            if answering() && !phone {
                Form { class: "need-answer",
                    onsubmit: move |event: FormEvent| { event.prevent_default(); send(reply.peek().clone()); },
                    for option in options {
                        Button { key: "{option}", r#type: "button", class: "sk-btn",
                            onclick: { let send = send_typed.clone(); let option = option.clone(); move |_| send(option.clone()) },
                            "{option}" }
                    }
                    Input { class: "sk-input", autofocus: true, aria_label: "Answer {need.who}", placeholder, value: reply(),
                        oninput: move |event: FormEvent| reply.set(event.value()),
                        onkeydown: move |event: KeyboardEvent| {
                            if event.key() == Key::Escape && !event.is_composing() {
                                event.stop_propagation();
                                answering.set(false);
                            }
                        } }
                    Button { r#type: "submit", class: "sk-btn primary", disabled: reply().trim().is_empty(), "Send" }
                }
            }
        }
        if answering() && phone {
            PhoneAnswer { who: need.who.clone(), place: need.place.clone(), question: need.text.clone(), options: sheet_options,
                placeholder, on_close: move |_| answering.set(false), on_send: move |text: String| send_sheet(text) }
        }
    }
}

/// The phone's answer: a sheet with each choice as a row and a field for your own.
#[component]
fn PhoneAnswer(
    who: String,
    place: String,
    question: String,
    options: Vec<String>,
    placeholder: &'static str,
    on_close: EventHandler<()>,
    on_send: EventHandler<String>,
) -> Element {
    use crate::components::mobile::sheet::{use_sheet_gate, Sheet};
    let gate = use_sheet_gate();
    let mut reply = use_signal(String::new);
    let mut picked = use_signal(String::new);
    let heading = [who.as_str(), place.as_str()]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    rsx! {
        Sheet { label: "{who} asked", gate, variant: "dashboard", on_close,
            p { class: "need-sheet-who", "{heading}" }
            h2 { class: "pd-sheet-title", "{question}" }
            if !options.is_empty() {
                Div { class: "need-choices", role: "radiogroup", aria_label: "{question}",
                    for option in options {
                        Button { key: "{option}", r#type: "button", role: "radio",
                            class: if picked() == option { "need-choice on" } else { "need-choice" },
                            aria_checked: (picked() == option).to_string(),
                            onclick: {
                                let option = option.clone();
                                move |_| {
                                    if gate.swallowed() || !picked.peek().is_empty() {
                                        return;
                                    }
                                    // The circle fills for a beat, then the row settles.
                                    picked.set(option.clone());
                                    let option = option.clone();
                                    let wait = if crate::features::appearance::motion_reduced() { 0 } else { 180 };
                                    spawn(async move {
                                        futures_timer::Delay::new(std::time::Duration::from_millis(wait)).await;
                                        on_send.call(option);
                                    });
                                }
                            },
                            span { class: "need-radio", aria_hidden: "true" }
                            span { "{option}" }
                        }
                    }
                }
            }
            Form { class: "need-sheet-answer",
                onsubmit: move |event: FormEvent| { event.prevent_default(); on_send.call(reply.peek().clone()); },
                Input { class: "sk-input", aria_label: "Answer {who}", placeholder, value: reply(), enterkeyhint: "send",
                    oninput: move |event: FormEvent| reply.set(event.value()) }
                Button { r#type: "submit", class: "sk-btn primary", disabled: reply().trim().is_empty(), "Send" }
            }
        }
    }
}

/// A call one row's action makes.
enum Call {
    Dismiss(String),
    BotAsk {
        ask_id: String,
        allow: bool,
    },
    Answer {
        question_id: String,
        answer: String,
    },
    Reconnect(String),
    Discard(BotChangeTarget),
    /// Run the failed run again, in its chat.
    Retry {
        run_id: String,
        chat_id: i64,
    },
    /// Run or skip a scheduled occurrence that waited for your OK.
    Occurrence {
        schedule_id: String,
        revision: i64,
        occurrence_id: String,
        run: bool,
    },
}

async fn perform(source: &Source, live: Live, call: Call) -> Result<(), ClientError> {
    source.revalidate_retained().await?;
    let endpoint = source.retained_endpoint()?;
    match call {
        Call::BotAsk { ask_id, allow } => endpoint.answer_bot_ask(ask_id, allow).await?,
        Call::Dismiss(event_id) => {
            endpoint.dismiss_attention(event_id.clone()).await?;
            if source.authority_current() {
                live.dismissed(&event_id);
            }
        }
        Call::Answer {
            question_id,
            answer,
        } => {
            endpoint
                .answer_question(AnswerQuestion {
                    question_id,
                    answers: vec![vec![answer]],
                })
                .await?;
        }
        Call::Reconnect(id) => {
            let views = endpoint.connectors().await?;
            let view = views
                .into_iter()
                .find(|view| view.definition.id == id)
                .ok_or(ClientError::Conflict)?;
            endpoint
                .connector_lifecycle(ConnectorLifecycle {
                    id,
                    expected_revision: view.definition.revision,
                    action: LifecycleAction::Reconnect,
                })
                .await?;
        }
        Call::Discard(target) => endpoint.discard_bot_changes(target, None).await?,
        Call::Occurrence {
            schedule_id,
            revision,
            occurrence_id,
            run,
        } => {
            endpoint
                .decide_schedule_occurrence(DecideScheduleOccurrence {
                    target: ScheduleMutation {
                        id: schedule_id,
                        expected_revision: revision,
                    },
                    occurrence_id,
                    decision: if run {
                        ScheduleDecision::Confirm
                    } else {
                        ScheduleDecision::Skip
                    },
                })
                .await?;
        }
        Call::Retry { run_id, chat_id } => {
            let runtime = &source
                .identity()
                .ok_or(ClientError::Unauthorized)?
                .runtime_id;
            let reference = crate::platform::submission_identity::new_reference(runtime)
                .map_err(|_| ClientError::InvalidRequest)?;
            let request = RetryRequest {
                runtime_id: reference.runtime_id,
                operation_id: reference.nonce,
                chat_id,
                source_run_id: run_id,
            };
            // The failed row leaves on its own once the new attempt starts.
            match source.owner_endpoint()?.retry_run(&request).await? {
                RetryOutcome::Accepted(_) => {}
                RetryOutcome::NotObserved | RetryOutcome::Ineligible | RetryOutcome::Conflict => {
                    return Err(ClientError::Conflict)
                }
            }
        }
    }
    Ok(())
}

impl Call {
    fn failure(&self) -> &'static str {
        match self {
            Self::Dismiss(_) => "Couldn't dismiss the item.",
            Self::BotAsk { .. } | Self::Answer { .. } => "Couldn't send the answer.",
            Self::Reconnect(_) => "Couldn't restore the connection.",
            Self::Discard(_) => "Couldn't discard the changes.",
            Self::Retry { .. } => "Couldn't retry the run.",
            Self::Occurrence { run: true, .. } => "Couldn't start the run.",
            Self::Occurrence { run: false, .. } => "Couldn't skip the run.",
        }
    }
}

/// A refused action says so in the toast; one that went through clears its earlier refusal.
fn action_feedback(
    mut app: Signal<crate::models::AppState>,
    result: &Result<(), ClientError>,
    failure: &'static str,
) {
    if result.is_ok() {
        crate::features::notice::withdraw(app, failure);
        return;
    }
    crate::features::notice::show(app, failure);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::AppState;

    fn request(id: &str, kind: Kind, settle: Settle) -> Request {
        Request {
            id: id.into(),
            kind,
            who: format!("Who {id}"),
            place: "Kanto".into(),
            text: "Wants to run".into(),
            command: None,
            cut: false,
            bot_id: None,
            logo: None,
            chat_id: Some(4),
            at: 0,
            urgency: 1,
            settle,
        }
    }

    #[derive(Clone)]
    struct Case(std::rc::Rc<dyn Fn() -> Element>);

    /// Renders `case` with what the rows share, wide or as the phone dashboard.
    fn mount(phone: bool, case: impl Fn() -> Element + 'static) -> String {
        let mut dom = VirtualDom::new_with_props(
            |(phone, case): (bool, Case)| {
                let app = use_context_provider(|| Signal::new(AppState::default()));
                let live = crate::features::attention::provide(app);
                let notice = use_signal(|| None::<String>);
                let hold = use_hold();
                use_context_provider(|| Ctx {
                    app,
                    live,
                    on_load_chat: EventHandler::new(|_| {}),
                    notice,
                    hold,
                    phone: phone.then(|| super::super::Phone {
                        on_close: EventHandler::new(|_| {}),
                        on_scheduled: EventHandler::new(|_| {}),
                    }),
                });
                (case.0)()
            },
            (phone, Case(std::rc::Rc::new(case))),
        );
        dom.rebuild_in_place();
        dioxus::ssr::render(&dom)
    }

    fn render(rows: Vec<Request>) -> String {
        mount(
            false,
            move || rsx! { NeedsList { rows: rows.clone(), now: 600, limit: 3 } },
        )
    }

    fn question(id: &str) -> Request {
        request(
            id,
            Kind::Question,
            Settle::Answer {
                question_id: format!("q-{id}"),
                options: vec!["main".into(), "dev".into()],
                other: true,
            },
        )
    }

    #[test]
    fn phone_needs_answer_in_a_sheet_past_the_fold() {
        let rows: Vec<_> = (0..5).map(|index| question(&format!("r{index}"))).collect();
        let html = mount(
            true,
            move || rsx! { NeedsList { rows: rows.clone(), now: 600, limit: 3 } },
        );
        assert_eq!(html.matches("class=\"need-row\"").count(), 3, "{html}");
        assert!(html.contains("Show all 5"), "{html}");
        assert!(
            html.contains("aria-haspopup=\"dialog\""),
            "Answer opens a sheet on the phone: {html}"
        );
        let wide = render(vec![question("w")]);
        assert!(
            !wide.contains("aria-haspopup"),
            "the wide row answers in place: {wide}"
        );
    }

    #[test]
    fn phone_answer_sheet_lists_choices_and_a_field() {
        let html = mount(true, || {
            rsx! {
                PhoneAnswer { who: "Scout".to_string(), place: "Kanto".to_string(), question: "Which branch?".to_string(),
                    options: vec!["main".to_string(), "dev".to_string()], placeholder: "Or write your own",
                    on_close: |_| {}, on_send: |_| {} }
            }
        });
        assert!(html.contains("data-variant=\"dashboard\""), "{html}");
        assert!(html.contains("aria-label=\"Scout asked\""), "{html}");
        assert!(
            html.contains("<p class=\"need-sheet-who\">Scout · Kanto</p>"),
            "{html}"
        );
        assert!(
            html.contains("<h2 class=\"pd-sheet-title\">Which branch?</h2>"),
            "{html}"
        );
        assert_eq!(html.matches("role=\"radio\"").count(), 2, "{html}");
        assert!(html.contains("placeholder=\"Or write your own\""), "{html}");
        assert!(html.contains(">Send</button>"), "{html}");
    }

    #[test]
    fn dashboard_needs_rows_carry_their_buttons() {
        let mut ask = request("a", Kind::Approval, Settle::Decide { ask_id: "q".into() });
        ask.command = Some("git push origin main".into());
        let mut cut = ask.clone();
        cut.id = "cut".into();
        cut.cut = true;
        let html = render(vec![
            ask,
            cut,
            request(
                "b",
                Kind::Failed,
                Settle::Failed {
                    event_id: "e".into(),
                    run_id: "r".into(),
                },
            ),
        ]);
        assert!(
            html.contains("<code"),
            "an approval shows its command: {html}"
        );
        assert!(
            html.contains(">Deny<") && html.contains(">Allow<"),
            "{html}"
        );
        assert!(
            html.contains("Allow…"),
            "a command the machine cut opens the chat first"
        );
        assert!(html.contains(">Dismiss<") && html.contains(">Retry<"));
        assert!(html.contains(">10m<"), "how long it has waited");
        assert!(html.contains("need-lead bad"), "a failure's mark is red");
        assert!(!html.contains("Show all"), "three rows never fold");
    }

    #[test]
    fn dashboard_needs_fold_past_three_under_show_all() {
        let many: Vec<_> = (0..5)
            .map(|index| request(&format!("r{index}"), Kind::Blocked, Settle::Fix))
            .collect();
        let html = render(many);
        assert!(html.contains("Show all 5"), "{html}");
        assert_eq!(html.matches("class=\"need-row\"").count(), 3);
        assert!(html.contains(">Fix<"));
    }
}
