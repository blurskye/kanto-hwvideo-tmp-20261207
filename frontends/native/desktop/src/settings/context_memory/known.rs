//! What the memory agent knows in one layer (yours, a bot's or a project's): a search like a
//! small composer, by keywords or, with embeddings on, by meaning, both as you type; or a
//! question sent to the memory agent, which answers only when you send it. Every match can be
//! forgotten. The tree itself is never listed, and layers are never mixed: Settings › Memory
//! shows yours, and a bot's opens from its page. None of it needs a chat.

use crate::composer::input::{InputEvent, TextInput};
use crate::icons;
use crate::session::Session;
use crate::settings::layout::{
    alert, card, note, remove_button, row, run, section_title, select_with_hint, SelectMenu,
};
use crate::settings::models::retry_read;
use crate::theme::{px, Theme, TEXT_BASE, TEXT_SMALL};
use gpui::{
    div, prelude::*, AnyElement, ClickEvent, Context, Div, Entity, FocusHandle, Focusable, Render,
    SharedString, Subscription, Task, Window,
};
use kanto_client::connection::ClientError;
use kanto_contracts::memory::{ForgetMemoryResult, MemoryFact, ScopedMemoryMatch, MAX_QUERY_BYTES};
use kanto_frontend_shared::presentation::relative_time::relative_time;
use std::collections::HashSet;
use std::time::{SystemTime, UNIX_EPOCH};

const SEARCH_FAILED: &str = "Couldn't search memories.";
const TOO_LONG: &str = "The search text is too long.";
const FORGET_FAILED: &str = "Couldn't forget it.";
/// Your own layer, as the daemon names it.
pub(crate) const YOURS: &str = "you";
/// The most pages read to count what it knows: past them the count stops growing.
const COUNT_PAGES: usize = 40;
const ASK_FAILED: &str = "Couldn't ask the memory agent.";
const ASKING: &str = "Asking the memory agent";
const SEARCH_HINT: &str = "Search what it knows";
const ASK_HINT: &str = "Ask the memory agent";
/// The width of the How to search menu, as the mock's.
const HOW_WIDTH: f32 = 136.;

/// The count under "What it knows", as the mock words it.
pub(crate) fn memories(count: Option<u64>) -> String {
    match count {
        None => String::new(),
        Some(0) => "Nothing learned yet".to_owned(),
        Some(1) => "1 memory".to_owned(),
        Some(count) => format!("{count} memories"),
    }
}

/// How What it knows is searched.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum How {
    Keywords,
    Meaning,
    /// The memory agent's model reads what it knows and answers; it runs only when sent.
    Agent,
}

impl How {
    fn label(self) -> &'static str {
        match self {
            Self::Keywords => "Keywords",
            Self::Meaning => "Meaning",
            Self::Agent => "Memory agent",
        }
    }
}

/// A match as listed: what it says, where it sits and when it changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Fact {
    pub(crate) id: String,
    pub(crate) scope: String,
    pub(crate) text: String,
    pub(crate) path: Vec<String>,
    pub(crate) at: i64,
}

impl From<MemoryFact> for Fact {
    fn from(fact: MemoryFact) -> Self {
        Self {
            id: fact.id,
            scope: fact.scope,
            text: fact.text,
            path: fact.path,
            at: fact.at,
        }
    }
}

/// Where a memory sits in its tree, then when it changed: "Personal › Health · 4m". The layer
/// is the page's, so whose it is goes unsaid.
pub(crate) fn place_and_when(path: &[String], at: i64, now: i64) -> String {
    let parts: Vec<String> = path
        .iter()
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            chars
                .next()
                .map(|first| first.to_uppercase().chain(chars).collect())
                .unwrap_or_default()
        })
        .collect();
    let place = parts.join(" › ");
    let when = if now.saturating_sub(at) < 60 {
        "now".to_owned()
    } else {
        relative_time(Some(at), now)
    };
    if place.is_empty() {
        when
    } else {
        format!("{place} · {when}")
    }
}

/// The memory agent's answer to a question, with the notes it cited, each forgettable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Answer {
    pub(crate) question: String,
    pub(crate) text: String,
    pub(crate) matches: Vec<ScopedMemoryMatch>,
}

pub(crate) struct Known {
    session: Session,
    /// `you`, `bot:<id>` or `project:<id>`: the one layer this searches and forgets from.
    scope: String,
    /// Settings › Memory heads it with "What it knows" and the count; a dialog has its own title.
    titled: bool,
    /// Outside Settings › Memory, whether embeddings are on is read with the count.
    reads_settings: bool,
    /// How many memories the layer holds, once read.
    pub(crate) count: Option<u64>,
    /// Meaning can be picked while embeddings are on.
    embeddings: bool,
    pub(crate) picked: Option<How>,
    menu: bool,
    pub(crate) input: Entity<TextInput>,
    _input_changes: Subscription,
    /// The question the matches answer, and the matches.
    pub(crate) found: Option<(String, Vec<Fact>)>,
    /// The question sent to the memory agent and its answer.
    pub(crate) answer: Option<Answer>,
    pub(crate) asking: bool,
    pub(crate) search_error: Option<&'static str>,
    search: Option<Task<()>>,
    /// The memories whose Forget is on its way.
    pub(crate) forgetting: HashSet<String>,
}

impl Known {
    /// Yours, under Settings › Memory, which tells it whether embeddings are on.
    pub(crate) fn yours(session: Session, cx: &mut Context<Self>) -> Self {
        Self::new(session, YOURS.to_owned(), true, false, cx)
    }

    /// A bot's or a project's, in the dialog its page opens.
    pub(crate) fn of(session: Session, scope: String, cx: &mut Context<Self>) -> Self {
        Self::new(session, scope, false, true, cx)
    }

    fn new(
        session: Session,
        scope: String,
        titled: bool,
        reads_settings: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| TextInput::new(cx, SEARCH_HINT, false, false).tab_stop());
        let changes = cx.subscribe(&input, |known: &mut Self, _, event: &InputEvent, cx| {
            match event {
                // A new question drops the memory agent's answer to the last one.
                InputEvent::Changed => known.search(cx),
                InputEvent::Submit if known.how() == How::Agent => known.ask(cx),
                InputEvent::Submit => known.search(cx),
                _ => {}
            }
        });
        Self {
            session,
            scope,
            titled,
            reads_settings,
            count: None,
            embeddings: false,
            picked: None,
            menu: false,
            input,
            _input_changes: changes,
            found: None,
            answer: None,
            asking: false,
            search_error: None,
            search: None,
            forgetting: HashSet::new(),
        }
    }

    /// Meaning when embeddings are on and Keywords when not, until one is picked; Meaning
    /// goes when embeddings do.
    pub(crate) fn how(&self) -> How {
        match self.picked {
            Some(How::Meaning) if !self.embeddings => How::Keywords,
            Some(how) => how,
            None if self.embeddings => How::Meaning,
            None => How::Keywords,
        }
    }

    /// The ways to search offered now, in the menu's order.
    fn hows(&self) -> Vec<How> {
        let mut hows = vec![How::Keywords];
        if self.embeddings {
            hows.push(How::Meaning);
        }
        hows.push(How::Agent);
        hows
    }

    pub(crate) fn set_embeddings(&mut self, embeddings: bool, cx: &mut Context<Self>) {
        if self.embeddings != embeddings {
            let before = self.how();
            self.embeddings = embeddings;
            if self.how() != before {
                self.search(cx);
            }
            cx.notify();
        }
    }

    pub(crate) fn close_menu(&mut self, cx: &mut Context<Self>) -> bool {
        let open = std::mem::take(&mut self.menu);
        if open {
            cx.notify();
        }
        open
    }

    /// Reads the count again, and the matches shown.
    pub(crate) fn reload(&mut self, cx: &mut Context<Self>) {
        let connection = self.session.connection.clone();
        let scope = self.scope.clone();
        run(
            cx,
            async move {
                // This layer only, counted page by page.
                let mut count = 0;
                let mut after = None;
                for _ in 0..COUNT_PAGES {
                    let Ok(page) = retry_read(|| {
                        connection.search_memory_facts(
                            Some(scope.clone()),
                            String::new(),
                            after.clone(),
                        )
                    })
                    .await
                    else {
                        return Ok(None);
                    };
                    count += page.facts.iter().filter(|fact| fact.scope == scope).count() as u64;
                    if page.next_after.is_none() || page.next_after == after {
                        break;
                    }
                    after = page.next_after;
                }
                Ok(Some(count))
            },
            |known, count, cx| {
                if let Ok(Some(count)) = count {
                    known.count = Some(count);
                }
                cx.notify();
            },
        );
        if self.reads_settings {
            let connection = self.session.connection.clone();
            run(
                cx,
                async move {
                    retry_read(|| connection.context_memory_settings())
                        .await
                        .map_err(|error| error.to_string())
                },
                |known, snapshot, cx| {
                    // Quiet on failure: Keywords and the memory agent still work.
                    if let Ok(snapshot) = snapshot {
                        let on = snapshot.settings.embedding_descriptor.is_some();
                        known.set_embeddings(on, cx);
                    }
                },
            );
        }
        self.search(cx);
    }

    /// Searches as the question is typed. A newer question drops the answer to an older one;
    /// the memory agent waits until the question is sent.
    pub(crate) fn search(&mut self, cx: &mut Context<Self>) {
        let query = self.input.read(cx).text().trim().to_owned();
        self.search_error = None;
        self.search = None;
        self.answer = None;
        self.asking = false;
        let how = self.how();
        if how == How::Agent || query.is_empty() {
            self.found = None;
            return cx.notify();
        }
        if query.len() > MAX_QUERY_BYTES {
            self.search_error = Some(TOO_LONG);
            return cx.notify();
        }
        let connection = self.session.connection.clone();
        let scope = self.scope.clone();
        let asked = query.clone();
        self.search = Some(crate::net::run_owned(
            cx,
            async move {
                retry_read(|| {
                    let (connection, scope, asked) =
                        (connection.clone(), Some(scope.clone()), asked.clone());
                    async move {
                        if how == How::Meaning {
                            connection
                                .search_memory_by_meaning(scope, asked, None)
                                .await
                        } else {
                            connection.search_memory_facts(scope, asked, None).await
                        }
                    }
                })
                .await
            },
            move |known, result, cx| {
                known.search = None;
                match result {
                    Ok(page) => known.found(query, page.facts),
                    Err(_) => known.search_error = Some(SEARCH_FAILED),
                }
                cx.notify();
            },
        ));
        cx.notify();
    }

    /// Sends the question to the memory agent. It is an explicit request, never sent while typing,
    /// and never sent again on its own.
    pub(crate) fn ask(&mut self, cx: &mut Context<Self>) {
        if self.how() != How::Agent || self.asking {
            return;
        }
        let question = self.input.read(cx).text().trim().to_owned();
        if question.is_empty() {
            return;
        }
        self.search_error = None;
        self.answer = None;
        if question.len() > MAX_QUERY_BYTES {
            self.search_error = Some(TOO_LONG);
            return cx.notify();
        }
        self.asking = true;
        let connection = self.session.connection.clone();
        let scope = self.scope.clone();
        let asked = question.clone();
        self.search = Some(crate::net::run_owned(
            cx,
            async move { connection.ask_scoped_memory_agent(Some(scope), asked).await },
            move |known, result, cx| {
                known.search = None;
                known.asking = false;
                match result {
                    Ok(answer) => {
                        let scope = known.scope.clone();
                        known.answer = Some(Answer {
                            question,
                            text: answer.answer.trim().to_owned(),
                            matches: answer
                                .matches
                                .into_iter()
                                .filter(|cited| cited.scope == scope)
                                .collect(),
                        })
                    }
                    Err(_) => crate::toast::show(ASK_FAILED, cx),
                }
                cx.notify();
            },
        ));
        cx.notify();
    }

    /// The memory agent's answer to the question in the field now.
    fn answered(&self, cx: &Context<Self>) -> Option<&Answer> {
        let query = self.input.read(cx).text().trim();
        self.answer
            .as_ref()
            .filter(|answer| answer.question == query)
    }

    /// Matches for the question, this layer's only.
    pub(crate) fn found(&mut self, query: String, facts: Vec<MemoryFact>) {
        let facts = facts
            .into_iter()
            .filter(|fact| fact.scope == self.scope)
            .map(Fact::from)
            .collect();
        self.found = Some((query, facts));
    }

    /// The matches for the question asked now.
    fn matches(&self, cx: &Context<Self>) -> Option<&[Fact]> {
        let query = self.input.read(cx).text().trim();
        self.found
            .as_ref()
            .filter(|(asked, _)| asked == query)
            .map(|(_, records)| records.as_slice())
    }

    /// Forgets a match, or a note the memory agent cited, by its id in its own layer.
    pub(crate) fn forget(&mut self, id: &str, cx: &mut Context<Self>) {
        if !self.forgetting.insert(id.to_owned()) {
            return;
        }
        let found = self
            .found
            .iter()
            .flat_map(|(_, facts)| facts)
            .find(|fact| fact.id == id)
            .map(|fact| fact.scope.clone());
        let cited = self
            .answer
            .iter()
            .flat_map(|answer| &answer.matches)
            .find(|cited| cited.id == id)
            .map(|cited| cited.scope.clone());
        let scope = found.or(cited).unwrap_or_else(|| self.scope.clone());
        let connection = self.session.connection.clone();
        let sent = id.to_owned();
        let id = id.to_owned();
        crate::net::run_owned(
            cx,
            async move { connection.forget_scoped_memory(scope, sent).await },
            move |known, result, cx| known.forgotten(&id, result, cx),
        )
        .detach();
        cx.notify();
    }

    /// A forget's answer. Either way it is gone from the list: forgotten now, or already gone.
    pub(crate) fn forgotten(
        &mut self,
        id: &str,
        result: Result<ForgetMemoryResult, ClientError>,
        cx: &mut Context<Self>,
    ) {
        self.forgetting.remove(id);
        match result {
            Ok(done) => {
                if let Some((_, facts)) = &mut self.found {
                    facts.retain(|fact| fact.id != id);
                }
                if let Some(answer) = &mut self.answer {
                    answer.matches.retain(|cited| cited.id != id);
                }
                if done.forgotten {
                    self.count = self.count.map(|count| count.saturating_sub(1));
                }
            }
            Err(_) => crate::toast::show(FORGET_FAILED, cx),
        }
        cx.notify();
    }

    fn composer(&self, focus: &FocusHandle, window: &Window, cx: &mut Context<Self>) -> Div {
        let theme = Theme::for_appearance(window.appearance());
        let how = self.how();
        let hows = self.hows();
        let labels: Vec<SharedString> = hows.iter().map(|how| how.label().into()).collect();
        let selected = hows.iter().position(|option| *option == how);
        let picker = select_with_hint(
            "memory-how",
            HOW_WIDTH,
            &labels,
            selected,
            self.menu,
            false,
            "",
            None,
            SelectMenu::Floating,
            theme,
            cx,
            |known, open, cx| {
                known.menu = open;
                cx.notify();
            },
            move |known, index, cx| {
                known.menu = false;
                if let Some(next) = hows.get(index).copied() {
                    known.picked = Some(next);
                    let hint = if next == How::Agent {
                        ASK_HINT
                    } else {
                        SEARCH_HINT
                    };
                    known
                        .input
                        .update(cx, |input, cx| input.set_placeholder(hint, cx));
                    known.search(cx);
                }
                cx.notify();
            },
        );
        let asked = !self.input.read(cx).text().trim().is_empty() && !self.asking;
        let agent = how == How::Agent;
        let send = div()
            .id("memory-search")
            .flex_none()
            .size(px(30.))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .bg(theme.text)
            .when(!asked, |send| send.opacity(0.35))
            .when(asked, |send| {
                send.cursor_pointer()
                    .on_click(cx.listener(move |known, _: &ClickEvent, _, cx| {
                        if agent {
                            known.ask(cx)
                        } else {
                            known.search(cx)
                        }
                    }))
            })
            .child(icons::icon(
                if agent {
                    icons::SEND
                } else {
                    icons::KIT_SEARCH
                },
                px(15.),
                theme.bg,
            ));
        let focused = focus.is_focused(window);
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .min_h(px(44.))
            .mb(px(10.))
            .pl(px(14.))
            .pr(px(6.))
            .py(px(6.))
            .border_1()
            .border_color(if focused { theme.secondary } else { theme.line })
            .rounded(px(12.))
            .bg(theme.input)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h(px(30.))
                    .flex()
                    .items_center()
                    // The mock's 14px loses to Settings' `font: inherit` on inputs, so it reads
                    // at the 13px base.
                    .text_size(px(TEXT_BASE))
                    .child(self.input.clone()),
            )
            .child(div().flex_none().w(px(HOW_WIDTH)).child(picker))
            .child(send)
    }

    fn results(&self, theme: Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut parts = Vec::new();
        if let Some(message) = self.search_error {
            parts.push(alert(message.into(), theme).mb(px(8.)).into_any_element());
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |time| time.as_secs() as i64);
        if self.asking {
            parts.push(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(crate::motion::spinner(
                        "memory-asking",
                        theme.muted,
                        theme.motion,
                    ))
                    .child(note(ASKING, theme))
                    .into_any_element(),
            );
        } else if let Some(answer) = self.answered(cx) {
            if answer.text.is_empty() && answer.matches.is_empty() {
                parts.push(note("Nothing about that", theme).into_any_element());
            } else {
                let cited = answer.matches.len();
                let mut answered = card(theme);
                if !answer.text.is_empty() {
                    answered = answered.child(
                        row(theme, cited == 0).child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(TEXT_BASE))
                                .line_height(px(20.))
                                .text_color(theme.text)
                                .child(answer.text.clone()),
                        ),
                    );
                }
                // What it found, each with Forget, like a search's matches.
                for (index, note) in answer.matches.iter().enumerate() {
                    let id = note.id.clone();
                    answered = answered.child(
                        row(theme, index + 1 == cited)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(TEXT_BASE))
                                    .line_height(px(20.))
                                    .text_color(theme.secondary)
                                    .child(note.text.clone()),
                            )
                            .child(
                                remove_button(("memory-agent-forget", index), theme).on_click(
                                    cx.listener(move |known, _: &ClickEvent, _, cx| {
                                        known.forget(&id, cx)
                                    }),
                                ),
                            ),
                    );
                }
                parts.push(answered.into_any_element());
            }
        }
        match self.matches(cx) {
            Some([]) => parts.push(note("No matches", theme).into_any_element()),
            Some(found) => {
                let last = found.len() - 1;
                let rows = found.iter().enumerate().map(|(index, memory)| {
                    let id = memory.id.clone();
                    row(theme, index == last)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .text_size(px(TEXT_BASE))
                                        .line_height(px(20.))
                                        .text_color(theme.text)
                                        .child(memory.text.clone()),
                                )
                                .child(
                                    div()
                                        .text_size(px(TEXT_SMALL))
                                        .line_height(px(16.))
                                        .text_color(theme.muted)
                                        .child(place_and_when(&memory.path, memory.at, now)),
                                ),
                        )
                        .child(remove_button(("memory-forget", index), theme).on_click(
                            cx.listener(move |known, _: &ClickEvent, _, cx| known.forget(&id, cx)),
                        ))
                });
                parts.push(card(theme).children(rows).into_any_element());
            }
            None => {}
        }
        parts
    }
}

impl Render for Known {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        let body = match self.count {
            None => None,
            Some(0) => Some(div().child(note("Nothing learned yet", theme))),
            Some(_) => {
                let focus = self.input.focus_handle(cx);
                let composer = self.composer(&focus, window, cx);
                Some(div().child(composer).children(self.results(theme, cx)))
            }
        };
        if !self.titled {
            return div().flex().flex_col().children(body);
        }
        let head = div()
            .min_h(px(20.))
            .mb(px(8.))
            .flex()
            .items_center()
            .gap(px(8.))
            .child(section_title("What it knows", theme))
            .children(self.count.filter(|count| *count > 0).map(|count| {
                div()
                    .text_size(px(13.))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme.muted)
                    .child(count.to_string())
            }));
        div()
            .mt(px(32.))
            .flex()
            .flex_col()
            .child(head)
            .children(body)
    }
}
