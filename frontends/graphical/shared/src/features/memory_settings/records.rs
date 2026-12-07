//! What the memory agent knows: a search, like a small composer, by keywords
//! or by meaning (each match forgettable), or a question the memory agent
//! answers when sent. The tree itself is never listed.
use super::*;
use crate::components::shared::dropdown::{Dropdown, DropdownOption};
use crate::features::settings::kit::{SkCard, SkIcon, SkRow};
use kanto_contracts::memory::{MemoryLifecycle, MemoryScope, MAX_QUERY_BYTES};

/// How What it knows is searched.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum How {
    Keywords,
    Meaning,
    /// Its model walks the tree when the question is sent.
    Agent,
}

impl How {
    fn value(self) -> &'static str {
        match self {
            Self::Keywords => "words",
            Self::Meaning => "meaning",
            Self::Agent => "agent",
        }
    }
    fn parse(value: &str) -> Self {
        match value {
            "meaning" => Self::Meaning,
            "agent" => Self::Agent,
            _ => Self::Keywords,
        }
    }
}

/// The memory agent's answer to the question sent last.
#[derive(Clone, PartialEq, Debug)]
pub(super) enum Asked {
    Nothing,
    Asking,
    /// What it said, and the notes it cited, each forgettable.
    Answer(String, Vec<kanto_contracts::memory::MemoryAgentMatch>),
    Failed(&'static str),
}

#[component]
pub(super) fn Known(editor: MemoryEditor, chat_id: i64, embeddings: bool) -> Element {
    let MemoryEditor {
        owner,
        records,
        query,
        query_generation,
        records_generation,
        known,
        ..
    } = editor;
    // A forget's own one-line problem, under the matches.
    let error = use_signal(|| None::<String>);
    // Agent matches being forgotten, by id.
    let forgetting = use_signal(Vec::<String>::new);
    let app = use_context::<Signal<AppState>>();
    let mut picked = use_signal(|| None::<How>);
    let asked_agent = use_signal(|| Asked::Nothing);
    // A forget or a question that failed says so in the notice; the list keeps its Check buttons.
    use_effect(move || {
        if let Some(message) = error() {
            crate::features::notice::show(app, message);
        }
    });
    use_effect(move || {
        if let Asked::Failed(message) = asked_agent() {
            crate::features::notice::show(app, message);
        }
    });
    let ask_generation = use_signal(|| 0u64);
    // Meaning when embeddings are on and Keywords when not, until one is
    // picked; Meaning goes when embeddings do.
    let how = match picked() {
        Some(How::Meaning) if !embeddings => How::Keywords,
        Some(how) => how,
        None if embeddings => How::Meaning,
        None => How::Keywords,
    };
    let count = known();
    // Memories are read for the chat the editor was opened from.
    let view = owner
        .peek()
        .as_ref()
        .filter(|o| o.chat == chat_id)
        .map(|o| o.view.clone());
    let forget_owner = view.clone();
    let ask_owner = view.clone();
    let run = move |text: String, how: How| {
        let Some(view) = view.clone() else {
            return;
        };
        let (mut query, mut query_generation) = (query, query_generation);
        let (mut ask_generation, mut asked_agent) = (ask_generation, asked_agent);
        let empty = text.trim().is_empty();
        query.set(text);
        query_generation += 1;
        // A new question, or another way to search, drops the agent's answer to the last one.
        ask_generation += 1;
        asked_agent.set(Asked::Nothing);
        if empty {
            return;
        }
        match how {
            How::Keywords => search_records(
                view,
                chat_id,
                query,
                query_generation,
                records,
                records_generation,
                false,
            ),
            How::Meaning => search_by_meaning(
                view,
                chat_id,
                query,
                query_generation,
                records,
                records_generation,
            ),
            // Sent, not searched as you type.
            How::Agent => {}
        }
    };
    let mut options = vec![DropdownOption {
        value: How::Keywords.value().into(),
        label: "Keywords".into(),
    }];
    if embeddings {
        options.push(DropdownOption {
            value: How::Meaning.value().into(),
            label: "Meaning".into(),
        });
    }
    options.push(DropdownOption {
        value: How::Agent.value().into(),
        label: "Memory agent".into(),
    });
    let agent = how == How::Agent;
    let send = move |question: String| {
        if let Some(owner) = ask_owner.clone() {
            ask(owner, chat_id, question, ask_generation, asked_agent);
        }
    };
    let text = query();
    let asked = !text.trim().is_empty();
    let pages = records();
    // Only matches for what is asked now; an older answer is dropped.
    let found = pages
        .page
        .as_ref()
        .filter(|_| asked && !agent && pages.query == text)
        .map(|page| page.records.clone());
    let answer = asked_agent();
    let asking = answer == Asked::Asking;
    let (label, send_label, send_icon) = if agent {
        ("Ask the memory agent", "Ask", "send")
    } else {
        ("Search what it knows", "Search", "search")
    };
    let now = crate::platform::clock::now_seconds();
    let state = app.read();
    let rows: Vec<(StoredMemory, Signal<RecordEditor>, String)> = found
        .iter()
        .flatten()
        .filter(|m| m.lifecycle != MemoryLifecycle::Deleted)
        .filter_map(|m| {
            let retained = pages.retained.iter().find(|r| r.observed.id == m.id)?;
            let bot = (m.scope == MemoryScope::Bot)
                .then(|| state.bots.by_id(&m.owner_id).map(|b| b.name.clone()))
                .map(|name| name.unwrap_or_else(|| "A removed bot".to_owned()));
            Some((
                m.clone(),
                retained.editor,
                where_and_when(m, bot.as_deref(), now),
            ))
        })
        .collect();
    drop(state);
    let run_typed = run.clone();
    let run_how = run.clone();
    let run_sent = run;
    rsx! {
        section { aria_label: "What it knows",
            div { class: "sk-section-head",
                h2 { "What it knows" if let Some(n) = count.filter(|n| *n > 0) { span { class: "sk-count", "{n}" } } }
            }
            match count {
                Some(0) => rsx! { p { class: "sk-empty-line", "Nothing learned yet" } },
                None => rsx! {},
                Some(_) => rsx! {
                    Form { class: "mem-composer",
                        onsubmit: move |event: FormEvent| {
                            event.prevent_default();
                            // Keywords and Meaning already show their matches.
                            if agent { send(query.peek().clone()) } else { run_sent(query.peek().clone(), how) }
                        },
                        Input { class: "mem-composer-input", r#type: "search", aria_label: label, placeholder: label,
                            autocomplete: "off", spellcheck: "false", enterkeyhint: if agent { "send" } else { "search" }, value: text.clone(),
                            oninput: move |e: FormEvent| run_typed(e.value(), how) }
                        div { class: "mem-composer-how",
                            Dropdown { aria_label: "How to search", value: how.value().to_owned(), options,
                                on_change: move |value: String| {
                                    let next = How::parse(&value);
                                    picked.set(Some(next));
                                    run_how(query.peek().clone(), next);
                                } }
                        }
                        Button { r#type: "submit", class: "mem-composer-send", aria_label: send_label, title: send_label, disabled: !asked || asking,
                            SkIcon { name: send_icon, size: 15 } }
                    }
                    if let Some(message) = pages.error.as_ref().filter(|_| asked && !agent) {
                        p { role: "alert", class: "sk-alert", "{message}" }
                    }
                    if agent {
                        match answer.clone() {
                            Asked::Asking => rsx! { p { class: "sk-empty-line mem-searching", SkIcon { name: "loader", size: 14 } "Asking the memory agent" } },
                            Asked::Answer(text, matches) => rsx! {
                                div { class: "sk-card mem-answer", aria_label: "Answer", p { "{text}" } }
                                if !matches.is_empty() {
                                    div { class: "sk-card mem-facts", aria_label: "Found",
                                        for cited in matches {
                                            {let owner = forget_owner.clone(); let id = cited.id.clone(); rsx! {
                                            SkRow { key: "{cited.id}", title: cited.text.clone(),
                                                end: rsx! {
                                                    Button { r#type: "button", class: "sk-icon-btn", aria_label: "Forget", title: "Forget",
                                                        disabled: forgetting().contains(&id),
                                                        onclick: { let cited = cited.clone(); move |_| if let Some(owner) = owner.clone() {
                                                            forget_match(owner, chat_id, cited.clone(), asked_agent, forgetting, known, error)
                                                        } },
                                                        SkIcon { name: "x", size: 14 } }
                                                } }
                                            }}
                                        }
                                    }
                                }
                            },
                            Asked::Failed(_) | Asked::Nothing => rsx! {},
                        }
                    }
                    if !rows.is_empty() {
                        div { class: "sk-card mem-facts", aria_label: "Found",
                            for (memory, row, meta) in rows {
                                {let owner = forget_owner.clone(); rsx! {
                                SkRow { key: "{memory.id}", title: memory.title.clone(), meta,
                                    end: rsx! {
                                        Button { r#type: "button", class: "sk-icon-btn", aria_label: "Forget", title: "Forget",
                                            disabled: row.read().flight.is_some(),
                                            onclick: move |_| if let Some(owner) = owner.clone() { forget(owner, row, chat_id, records, records_generation, error) },
                                            SkIcon { name: "x", size: 14 } }
                                    } }
                                }}
                            }
                        }
                    } else if found.is_some() {
                        p { class: "sk-empty-line", "No matches" }
                    }
                    if error().is_some() {
                        div { class: "sk-context-alert",
                            for record in pages.retained.iter().filter(|r| r.editor.peek().flight.is_some()) {
                                Button { key: "{record.observed.id}", r#type: "button", class: "sk-btn", disabled: record.editor.peek().checking,
                                    onclick: { let editor = record.editor; move |_| original::check_record(editor, records, error) }, "Check" }
                            }
                        }
                    }
                },
            }
        }
    }
}

/// Sends the question to the memory agent. A newer question or another way to
/// search drops the answer.
pub(super) fn ask(
    owner: RequestOwner,
    chat: i64,
    question: String,
    mut generation: Signal<u64>,
    mut asked: Signal<Asked>,
) {
    let question = question.trim().to_owned();
    if !owner.current() || question.is_empty() || *asked.peek() == Asked::Asking {
        return;
    }
    if question.len() > MAX_QUERY_BYTES {
        asked.set(Asked::Failed("The question is too long."));
        return;
    }
    generation += 1;
    let mine = *generation.peek();
    asked.set(Asked::Asking);
    spawn(async move {
        let current = || owner.current() && *generation.peek() == mine;
        let result = requests::ask(&owner, current, chat, question).await;
        if current() {
            asked.set(match result {
                Ok(reply) => Asked::Answer(reply.answer, reply.matches),
                Err(_) => Asked::Failed("Couldn't ask the memory agent."),
            });
        } else if *generation.peek() == mine {
            asked.set(Asked::Nothing);
        }
    });
}

/// Forgets a note the memory agent cited, at the version it saw, so a newer
/// edit is never forgotten by accident. Once confirmed it leaves the answer.
pub(super) fn forget_match(
    owner: RequestOwner,
    chat: i64,
    cited: kanto_contracts::memory::MemoryAgentMatch,
    mut asked: Signal<Asked>,
    mut forgetting: Signal<Vec<String>>,
    mut known: Signal<Option<u64>>,
    mut error: Signal<Option<String>>,
) {
    if !owner.current() || forgetting.peek().contains(&cited.id) {
        return;
    }
    let captured = original::operation_id().and_then(|mutation_id| {
        original::capture(MemoryOperationIntent::Delete(DeleteMemory {
            chat_id: chat,
            id: cited.id.clone(),
            expected_version: cited.version,
            mutation_id,
            confirmed: true,
        }))
    });
    let Ok(captured) = captured else {
        error.set(Some("Nothing was forgotten.".into()));
        return;
    };
    forgetting.write().push(cited.id.clone());
    error.set(None);
    owner.clone().spawn(async move {
        let response = requests::submit(&owner, || true, captured.submitted).await;
        forgetting.write().retain(|id| id != &cited.id);
        match response {
            requests::Attempt::Received(Ok(status))
                if matches!(status.outcome, MemoryOperationOutcome::ConfirmedMemory(_)) =>
            {
                if let Asked::Answer(_, matches) = &mut *asked.write() {
                    matches.retain(|entry| entry.id != cited.id);
                }
                let left = *known.peek();
                if let Some(count) = left.filter(|count| *count > 0) {
                    known.set(Some(count - 1));
                }
            }
            requests::Attempt::NotDispatched(_) => error.set(Some("Nothing was forgotten.".into())),
            requests::Attempt::Received(Ok(status))
                if matches!(status.outcome, MemoryOperationOutcome::Refused(_)) =>
            {
                error.set(Some("Couldn't forget it.".into()))
            }
            _ => error.set(Some("Couldn't confirm that it was forgotten.".into())),
        }
    });
}

/// "About you › Study › Ethics · 3d": whose it is, its branch, its age.
pub(super) fn where_and_when(memory: &StoredMemory, bot: Option<&str>, now: i64) -> String {
    let whose = match memory.scope {
        MemoryScope::User => "About you",
        MemoryScope::Bot => bot.unwrap_or("A removed bot"),
        MemoryScope::Project => "This project",
        MemoryScope::Session => "This chat",
    };
    let mut parts = vec![whose.to_owned()];
    parts.extend(
        memory
            .folder
            .split('/')
            .filter(|part| !part.is_empty())
            .map(|part| {
                let mut chars = part.chars();
                chars
                    .next()
                    .map(|first| first.to_uppercase().chain(chars).collect())
                    .unwrap_or_default()
            }),
    );
    let place = parts.join(" › ");
    let at =
        kanto_frontend_shared::presentation::relative_time::parse_timestamp(&memory.updated_at);
    match at {
        Some(at) if now.saturating_sub(at) < 60 => format!("{place} · now"),
        Some(at) => format!(
            "{place} · {}",
            kanto_frontend_shared::presentation::relative_time::relative_time(Some(at), now)
        ),
        None => place,
    }
}

/// Forgets one memory: a confirmed delete, sent at once.
pub(super) fn forget(
    owner: RequestOwner,
    editor: Signal<RecordEditor>,
    chat: i64,
    records: Signal<RecordPages>,
    generation: Signal<u64>,
    error: Signal<Option<String>>,
) {
    let d = editor.peek().clone();
    if d.flight.is_some() || !owner.current() {
        return;
    }
    let Ok(mutation) = original::operation_id() else {
        return;
    };
    mutate_record(
        editor,
        RecordFlight {
            identity: Default::default(),
            owner,
            request: RecordRequest::Delete {
                chat,
                id: d.base.id.clone(),
                version: d.base.version,
                mutation,
            },
            edit: d.edit,
        },
        records,
        generation,
        error,
    );
}

pub(super) fn search_records(
    owner: RequestOwner,
    chat: i64,
    query: Signal<String>,
    query_generation: Signal<u64>,
    mut records: Signal<RecordPages>,
    mut generation: Signal<u64>,
    append: bool,
) {
    if !owner.current() {
        return;
    }
    let q = query.peek().clone();
    if append && !records.peek().can_append(&q) {
        return;
    }
    let edit = query_generation();
    let after = if append {
        records.peek().after.clone()
    } else {
        None
    };
    let records_scope = records.origin_scope();
    generation += 1;
    let expected = generation();
    if q.len() > MAX_QUERY_BYTES {
        records.write().error = Some("The search text is too long.".into());
        return;
    }
    records.write().error = None;
    spawn(async move {
        let fence = || owner.current() && generation() == expected && query_generation() == edit;
        let result = retry_read(fence, || {
            requests::records(&owner, fence, chat, q.clone(), after.clone())
        })
        .await;
        if fence() {
            publish_search(records, q, append, records_scope, result);
        }
    });
}
/// Searches by meaning. The answer is ranked, so it is one page; when no
/// model is ready the machine searches by words instead.
pub(super) fn search_by_meaning(
    owner: RequestOwner,
    chat: i64,
    query: Signal<String>,
    query_generation: Signal<u64>,
    mut records: Signal<RecordPages>,
    mut generation: Signal<u64>,
) {
    if !owner.current() {
        return;
    }
    let q = query.peek().clone();
    let edit = query_generation();
    let records_scope = records.origin_scope();
    generation += 1;
    let expected = generation();
    if q.len() > MAX_QUERY_BYTES {
        records.write().error = Some("The search text is too long.".into());
        return;
    }
    records.write().error = None;
    if q.trim().is_empty() {
        return;
    }
    spawn(async move {
        let fence = || owner.current() && generation() == expected && query_generation() == edit;
        let result = retry_read(fence, || requests::meaning(&owner, fence, chat, q.clone())).await;
        if fence() {
            let page = result.map(|matches| MemoryPage {
                records: matches.records,
                more: false,
            });
            publish_search(records, q, false, records_scope, page);
        }
    });
}
pub(super) fn publish_search(
    mut records: Signal<RecordPages>,
    query: String,
    append: bool,
    scope: ScopeId,
    result: Result<MemoryPage, ClientError>,
) {
    records.with_mut(|pages| match result {
        Ok(page) => {
            pages.query = query;
            pages.publish(page, append, scope);
        }
        Err(_) => {
            pages.error = Some(if append {
                "Couldn't load more memories.".into()
            } else {
                "Couldn't search memories.".into()
            });
        }
    });
}

pub(super) fn mutate_record(
    mut editor: Signal<RecordEditor>,
    flight: RecordFlight,
    records: Signal<RecordPages>,
    mut generation: Signal<u64>,
    mut error: Signal<Option<String>>,
) {
    if !flight.owner.current()
        || editor.peek().flight.is_some()
        || editor.peek().edit != flight.edit
        || editor.peek().composing
        || editor.peek().base.id != flight.request.id()
        || editor.peek().base.version != flight.request.version()
        || editor.peek().base.lifecycle == MemoryLifecycle::Deleted
    {
        return;
    }
    let intent = match &flight.request {
        RecordRequest::Correct(r) => MemoryOperationIntent::Correct(r.clone()),
        RecordRequest::Delete {
            chat,
            id,
            version,
            mutation,
        } => MemoryOperationIntent::Delete(DeleteMemory {
            chat_id: *chat,
            id: id.clone(),
            expected_version: *version,
            mutation_id: mutation.clone(),
            confirmed: true,
        }),
    };
    let Ok(original) = original::capture(intent) else {
        return;
    };
    editor.with_mut(|e| {
        e.flight = Some(flight.clone());
        e.original = Some(original.clone());
        e.receipt = None;
        e.checking = false;
    });
    generation += 1;
    let expected = generation();
    flight.owner.clone().spawn(async move {
        let fence =
            || generation() == expected && editor.try_peek().is_ok_and(|e| e.current(&flight));
        let response = requests::submit(&flight.owner, fence, original.submitted.clone()).await;
        if !editor.peek().owns(&flight) {
            return;
        }
        match response {
            requests::Attempt::NotDispatched(_) => {
                editor.write().flight = None;
                error.set(Some("Nothing was forgotten.".into()));
            }
            requests::Attempt::Received(Ok(status))
                if original::settle_record(editor, &flight, &original, status.clone(), records) =>
            {
                error.set(
                    if matches!(status.outcome, MemoryOperationOutcome::Refused(_)) {
                        Some("Couldn't forget it.".into())
                    } else {
                        None
                    },
                );
            }
            _ => error.set(Some("Couldn't confirm that it was forgotten.".into())),
        }
    });
}
