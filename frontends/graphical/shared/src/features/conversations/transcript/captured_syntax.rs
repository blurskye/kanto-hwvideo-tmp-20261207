//! View-scoped captured evidence readers and pure UTF-8 span painting.
use crate::{
    features::{draft::Edit, run_view},
    models::AppState,
};
use dioxus::prelude::*;
use kanto_client::captured_syntax::CapturedSyntaxConnection;
use kanto_contracts::{
    conversations::captured_syntax::*,
    identity::SessionBinding,
    projects::language::{ByteRange, SyntaxSpan, SyntaxSupport},
};
use std::{collections::BTreeSet, rc::Rc};

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct EvidenceContext {
    pub message_id: i64,
    pub history_epoch: u64,
}
#[derive(Clone, Debug, PartialEq)]
struct Identity {
    binding: SessionBinding,
    account: Edit,
    runtime: Edit,
    project: Option<String>,
    chat_epoch: u64,
    history_epoch: u64,
    evidence: CapturedEvidence,
}
impl Identity {
    fn capture(
        app: &AppState,
        context: &EvidenceContext,
        evidence: CapturedEvidence,
    ) -> Option<Self> {
        if !evidence.valid()
            || evidence.message_id != context.message_id
            || evidence.chat_id != app.chat.selected_chat as i64
            || app.chat.history.chat != evidence.chat_id
            || app.chat.history.epoch != context.history_epoch
            || !app
                .chat
                .history
                .entries
                .contains_key(&(context.message_id as usize))
            || app.chat.loading_chat
        {
            return None;
        }
        Some(Self {
            binding: app.auth.binding.clone()?,
            account: app.auth.selection_epoch.clone(),
            runtime: app.runtime.selection_epoch.clone(),
            project: app.projects.selected_id.clone(),
            chat_epoch: app.chat.attachment_epoch,
            history_epoch: context.history_epoch,
            evidence,
        })
    }
}
#[derive(Clone)]
struct Ticket {
    identity: Identity,
    text: String,
    generation: u64,
    request: CapturedSyntaxRequest,
}
#[derive(Default)]
struct Reader {
    identity: Option<Identity>,
    text: String,
    active: bool,
    generation: u64,
    attempted: bool,
    paint: Option<Rc<SyntaxPaint>>,
    error: bool,
}
impl Reader {
    fn select(&mut self, identity: Option<Identity>, text: String, active: bool) {
        if self.identity != identity || self.text != text || self.active != active {
            self.generation = self.generation.wrapping_add(1);
            self.identity = identity;
            self.text = text;
            self.active = active;
            self.attempted = false;
            self.paint = None;
            self.error = false;
        }
    }
    fn plan(&mut self) -> Option<Ticket> {
        if !self.active || self.attempted {
            return None;
        }
        let identity = self.identity.clone()?;
        if self.text.len() != identity.evidence.source_bytes as usize
            || self.text.len() > MAX_SOURCE_BYTES as usize
            || kanto_client::captured_syntax::source_digest(&self.text)
                != identity.evidence.source_digest
        {
            self.attempted = true;
            self.error = true;
            return None;
        }
        let mut end = self.text.len().min(MAX_QUERY_BYTES as usize);
        while !self.text.is_char_boundary(end) {
            end -= 1;
        }
        let request = CapturedSyntaxRequest {
            runtime_id: identity.binding.runtime_id.clone(),
            client_epoch: format!(
                "{}-{}-{}",
                identity.chat_epoch, identity.history_epoch, self.generation
            ),
            evidence: identity.evidence.clone(),
            range: ByteRange {
                start: 0,
                end: end as u32,
            },
        };
        self.attempted = true;
        Some(Ticket {
            identity,
            text: self.text.clone(),
            generation: self.generation,
            request,
        })
    }
    fn owns(&self, ticket: &Ticket) -> bool {
        self.active
            && self.generation == ticket.generation
            && self.identity.as_ref() == Some(&ticket.identity)
            && self.text == ticket.text
    }
    fn accept(&mut self, ticket: &Ticket, view: CapturedSyntaxView) -> bool {
        if !self.owns(ticket)
            || !view.valid_for(&ticket.request)
            || ticket
                .text
                .get(ticket.request.range.start as usize..ticket.request.range.end as usize)
                != Some(view.queried_text.as_str())
        {
            return false;
        }
        self.paint = Some(Rc::new(SyntaxPaint::new(view, &ticket.text)));
        true
    }
}
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SyntaxPaint {
    pub view: CapturedSyntaxView,
    lines: Vec<usize>,
    line_spans: Vec<Rc<[usize]>>,
}
impl SyntaxPaint {
    fn new(view: CapturedSyntaxView, text: &str) -> Self {
        let mut lines = vec![0];
        lines.extend(
            text.bytes()
                .take(view.request.range.end as usize)
                .enumerate()
                .filter_map(|(i, b)| (b == b'\n').then_some(i + 1)),
        );
        let mut ordered: Vec<_> = (0..view.highlights.len()).collect();
        ordered.sort_unstable_by_key(|&i| view.highlights[i].range.start);
        let mut next = 0;
        let mut active = BTreeSet::new();
        let empty: Rc<[usize]> = Rc::from([]);
        let mut captures = empty.clone();
        let mut line_spans = Vec::with_capacity(lines.len());
        for (line, &start) in lines.iter().enumerate() {
            let limit = lines
                .get(line + 1)
                .copied()
                .unwrap_or(view.request.range.end as usize);
            let body = &text[start..limit];
            let end = start
                + body
                    .strip_suffix('\n')
                    .map_or(body, |line| line.strip_suffix('\r').unwrap_or(line))
                    .len();
            if start == end {
                line_spans.push(empty.clone());
                continue;
            }
            let mut changed = false;
            while let Some(&i) = ordered.get(next) {
                let span = view.highlights[i].range;
                if span.start as usize >= end {
                    break;
                }
                if span.end as usize > start {
                    active.insert((span.end, i));
                    changed = true;
                }
                next += 1;
            }
            while active
                .first()
                .is_some_and(|(end, _)| *end as usize <= start)
            {
                active.pop_first();
                changed = true;
            }
            if changed {
                // Share the index between consecutive lines with the same captures.
                captures = if !active.is_empty() && active.len() <= MAX_LINE_SPANS {
                    active.iter().map(|(_, i)| *i).collect::<Vec<_>>().into()
                } else {
                    empty.clone()
                };
            }
            line_spans.push(captures.clone());
        }
        Self {
            view,
            lines,
            line_spans,
        }
    }
    fn offset(&self, line: usize) -> Option<usize> {
        self.lines.get(line.checked_sub(1)?).copied()
    }
}

pub(crate) fn metadata(
    tool: &crate::features::conversations::state::ToolCallDisplay,
) -> Vec<CapturedEvidence> {
    let metadata = tool
        .presentation_json
        .as_deref()
        .and_then(|s| serde_json::from_str::<CapturedMetadata>(s).ok())
        .unwrap_or_default();
    if metadata.captured_evidence.len() > MAX_EVIDENCE {
        return vec![];
    }
    metadata
        .captured_evidence
        .into_iter()
        .filter(CapturedEvidence::valid)
        .collect()
}
pub(crate) fn for_file(evidence: &[CapturedEvidence], file: EvidenceFile) -> Vec<CapturedEvidence> {
    evidence
        .iter()
        .filter(|e| e.file == file)
        .cloned()
        .collect()
}

/// Called once per side in the retained evidence component. Hidden/collapsed
/// readers never issue requests. Initial SSR/hydration output is plain text.
pub(crate) fn use_syntax(
    text: String,
    evidence: Option<CapturedEvidence>,
    context: Option<EvidenceContext>,
    visible: bool,
) -> (Option<Rc<SyntaxPaint>>, bool) {
    let app = try_consume_context::<Signal<AppState>>();
    let router = use_hook(|| try_consume_context::<dioxus::router::RouterContext>());
    let route_active = router.is_none_or(|r| {
        matches!(
            r.current::<crate::routes::AppRoute>(),
            crate::routes::AppRoute::Chat {}
        )
    });
    let identity = app.and_then(|a| {
        context.as_ref().and_then(|c| {
            evidence
                .clone()
                .and_then(|e| Identity::capture(&a.read(), c, e))
        })
    });
    let active = visible && route_active && identity.is_some();
    let source = app.map(run_view::capture);
    let mut reader = use_signal(Reader::default);
    use_effect(use_reactive(
        (&identity, &text, &active),
        move |(identity, text, active)| {
            let ticket = {
                let mut state = reader.write();
                state.select(identity, text, active);
                state.plan()
            };
            let (Some(ticket), Some(source)) = (ticket, source.clone()) else {
                return;
            };
            spawn(async move {
                let result = match source.connection.endpoint.clone() {
                    Ok(endpoint) => endpoint.captured_tool_syntax(ticket.request.clone()).await,
                    Err(error) => Err(error),
                };
                if !source.current()
                    || !source.app.try_peek().is_ok_and(|s| {
                        s.chat.history.epoch == ticket.identity.history_epoch
                            && s.chat.history.chat == ticket.identity.evidence.chat_id
                            && s.chat
                                .history
                                .entries
                                .contains_key(&(ticket.identity.evidence.message_id as usize))
                    })
                {
                    return;
                }
                // Recheck route/reader generation after await, including A→B→A.
                if router.is_some_and(|r| {
                    !matches!(
                        r.current::<crate::routes::AppRoute>(),
                        crate::routes::AppRoute::Chat {}
                    )
                }) {
                    return;
                }
                if let Ok(mut state) = reader.try_write() {
                    match result {
                        Ok(view) => {
                            if state.owns(&ticket) && !state.accept(&ticket, view) {
                                state.error = true;
                            }
                        }
                        Err(_) => {
                            if state.owns(&ticket) {
                                state.error = true;
                            }
                        }
                    }
                }
            });
        },
    ));
    let state = reader.read();
    if active && state.identity == identity && state.text == text && state.active {
        (state.paint.clone(), state.error)
    } else {
        (None, false)
    }
}

const MAX_LINE_SPANS: usize = 256;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Part {
    pub text: String,
    pub class: &'static str,
    pub changed: bool,
}
/// Intersect whole-source captures with a displayed line, then independently
/// intersect the existing word-change range. Narrowest overlapping capture wins,
/// matching editor presentation; no tokenization or source reconstruction.
fn parts<'a>(
    text: &str,
    offset: usize,
    spans: impl IntoIterator<Item = &'a SyntaxSpan>,
    changed: Option<std::ops::Range<usize>>,
) -> Vec<Part> {
    let cuts = changed.iter().flat_map(|range| [range.start, range.end]);
    kanto_frontend_shared::presentation::syntax::captured_parts(text, offset, spans, cuts)
        .into_iter()
        .map(|(range, capture)| Part {
            text: text[range.clone()].into(),
            class: capture.map_or("", theme_class),
            changed: changed
                .as_ref()
                .is_some_and(|c| c.start <= range.start && c.end >= range.end),
        })
        .collect()
}
fn theme_class(capture: &str) -> &'static str {
    match capture.split('.').next().unwrap_or("") {
        "comment" => "text-kanto-muted",
        "string" | "character" => "text-kanto-success",
        "number" | "constant" | "boolean" => "text-kanto-warning",
        "keyword" | "operator" => "text-kanto-accent",
        "type" | "constructor" | "function" => "text-kanto-accent",
        _ => "",
    }
}
#[component]
pub(crate) fn PaintedLine(
    text: String,
    line: usize,
    #[props(default)] syntax: Option<Rc<SyntaxPaint>>,
    #[props(default)] changed: Option<std::ops::Range<usize>>,
) -> Element {
    let offset = syntax.as_ref().and_then(|p| p.offset(line));
    let spans = syntax
        .as_ref()
        .filter(|p| {
            offset.is_some_and(|start| {
                let range = p.view.request.range;
                start >= range.start as usize
                    && start + text.len() <= range.end as usize
                    && p.view.queried_text.get(
                        start - range.start as usize..start - range.start as usize + text.len(),
                    ) == Some(text.as_str())
            })
        })
        .into_iter()
        .flat_map(|p| {
            p.line_spans[line - 1]
                .iter()
                .map(move |&i| &p.view.highlights[i])
        });
    let parts = parts(&text, offset.unwrap_or(0), spans, changed);
    rsx! {
        for part in parts {
            if part.changed { mark { class: "rounded-sm bg-kanto-primary/12 px-0 text-inherit", span { class: part.class, "{part.text}" } } }
            else if part.class.is_empty() { "{part.text}" }
            else { span { class: part.class, "{part.text}" } }
        }
    }
}
#[component]
pub(crate) fn SyntaxNote(
    before: Option<Rc<SyntaxPaint>>,
    after: Option<Rc<SyntaxPaint>>,
    failed: bool,
) -> Element {
    // Highlighted source needs no note; only say when some text is plain.
    let view = after.as_ref().or(before.as_ref()).map(|p| &p.view);
    let label = match view {
        Some(view) if view.support == SyntaxSupport::TreeSitter => {
            if view.request.range.end < view.request.evidence.source_bytes {
                "The rest of the file is shown as plain text"
            } else if failed {
                "The other side is shown as plain text"
            } else {
                return rsx! {};
            }
        }
        Some(_) => "Plain text (language not supported)",
        None if failed => "Plain text (highlighting unavailable)",
        None => return rsx! {},
    };
    rsx! { p { class: "m-0 px-3 py-1 text-[11px] text-kanto-muted", "{label}" } }
}
#[cfg(test)]
mod tests;
