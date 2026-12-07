//! Settings › AI › Prompts: the prompt library, the shared prompts any agent or bot can use,
//! linked or as a copy, or that every agent and bot gets. A search with
//! one "New prompt" action beside it, then every prompt by name as cards: its name, the start of
//! its text, its fill-ins and who uses it. No icons: a prompt is its words. Each one opens as
//! Prompts / <name>. Instructions from extensions come last.

use super::catalog::Page;
use super::detail::Trail;
use super::layout::{
    add_button, alert, card, danger_button, footer, ghost_button, note, primary_button,
    primary_button_off, row, row_icon, row_text, run, search_box, switch, titled,
};
use super::modal;
use crate::composer::input::{InputEvent, TextInput};
use crate::session::Session;
use crate::theme::{px, Theme, MONO, SANS, TEXT_BASE, TEXT_SMALL};
use gpui::{
    div, hsla, prelude::*, AnyElement, App, BoxShadow, ClickEvent, Context, Entity, FocusHandle,
    Focusable, FontWeight, HighlightStyle, Pixels, SharedString, StyledText, Subscription, Task,
    TextRun, Window,
};
use kanto_client::configuration::ConfigurationConnection;
use kanto_client::connection::ClientError;
use kanto_client::extension_settings::ExtensionSettingsConnection;
use kanto_client::prompts::PromptConnection;
use kanto_contracts::configuration::Configuration;
use kanto_contracts::extension_settings::{ExtensionKind, ExtensionView};
use kanto_contracts::prompts::{
    DeletePrompt, LibraryPrompt, LibraryView, PromptKind, PromptUse, PromptUseMode, SavePrompt,
    StackOwner,
};
use kanto_contracts::providers::model_rules::{
    ModelPromptSource, ModelRule, ModelRules, DEFAULT_COMPACTION_PROMPT,
};
use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

#[cfg(test)]
mod tests;

/// The fill-ins Kanto fills in when a prompt is sent, in the order the placeholder names them.
pub(crate) const FILL_INS: [&str; 6] = ["today", "project", "bot", "agent", "budget", "user"];
/// How long typing pauses before a prompt's name and words save.
const AUTOSAVE: Duration = Duration::from_millis(600);
/// How long "Saved" and the copy tick show.
const SAVED_FOR: Duration = Duration::from_millis(1600);
/// A card's height, the web's `.pl-card`.
const CARD_HEIGHT: f32 = 152.;
/// The card text's line pitch, as the mock draws it.
const BODY_LINE: f32 = 20.;

/// Asks Settings to show the Extensions page, where an extension's instructions are turned on.
pub(super) struct OpenExtensions;

impl gpui::EventEmitter<OpenExtensions> for PromptsPage {}

pub struct PromptsPage {
    session: Session,
    trail: Entity<Trail>,
    library: Option<LibraryView>,
    library_read: Option<Task<()>>,
    library_failed: bool,
    search: Entity<TextInput>,
    detail: Option<Detail>,
    /// A prompt an agent's or bot's Instructions asked to open, shown once the library is read.
    opening: Option<String>,
    /// Installed instruction bundles, and the configuration that switches them on.
    extensions: Vec<ExtensionView>,
    extensions_after: Option<String>,
    extensions_read: Option<Task<()>>,
    /// `Some(true)` when a later page failed, `Some(false)` when the first did.
    extensions_failed: Option<bool>,
    configuration: Option<Configuration>,
    configuration_busy: bool,
    /// The width a card's text wraps at, measured while painting, so the excerpt can end its
    /// last whole line with "…".
    excerpt_width: Rc<Cell<Option<Pixels>>>,
    _subscriptions: Vec<Subscription>,
}

/// One prompt opened as its own page, or a new one not added yet.
struct Detail {
    /// The saved prompt's id; `None` until a new prompt is added.
    id: Option<String>,
    name: Entity<TextInput>,
    body: Entity<TextInput>,
    kind: PromptKind,
    everyone: Vec<PromptKind>,
    /// What a new prompt held when it opened, so leaving knows whether it has a draft.
    baseline: Draft,
    pending: Option<Task<()>>,
    saving: bool,
    save_again: bool,
    saved: Option<Task<()>>,
    copied: Option<Task<()>>,
    menu: bool,
    confirm_delete: bool,
    confirm_discard: bool,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

/// A prompt's name (trimmed), words and the parts every agent gets it in.
type Draft = (String, String, Vec<PromptKind>);

impl PromptsPage {
    pub fn new(session: Session, trail: Entity<Trail>, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| TextInput::new(cx, "Search prompts", false, false).tab_stop());
        let typed = cx.subscribe(&search, |_: &mut Self, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Changed) {
                cx.notify();
            }
        });
        Self {
            session,
            trail,
            library: None,
            library_read: None,
            library_failed: false,
            search,
            detail: None,
            opening: None,
            extensions: Vec::new(),
            extensions_after: None,
            extensions_read: None,
            extensions_failed: None,
            configuration: None,
            configuration_busy: false,
            excerpt_width: Rc::new(Cell::new(None)),
            _subscriptions: vec![typed],
        }
    }

    pub fn on_open(&mut self, cx: &mut Context<Self>) {
        self.load_library(cx);
        self.extensions.clear();
        self.extensions_after = None;
        self.extensions_read = None;
        self.load_extensions(cx);
        self.load_configuration(cx);
    }

    /// A new prompt with words in it, which leaving would lose.
    pub(super) fn dirty(&self, cx: &App) -> bool {
        self.detail
            .as_ref()
            .is_some_and(|detail| detail.id.is_none() && detail.draft(cx) != detail.baseline)
    }

    fn load_library(&mut self, cx: &mut Context<Self>) {
        self.library_failed = false;
        let connection = self.session.connection.clone();
        self.library_read = Some(crate::net::run_owned(
            cx,
            async move { connection.list_prompts().await },
            |page, result: Result<LibraryView, ClientError>, cx| {
                page.library_read = None;
                match result {
                    Ok(view) => page.library = Some(view),
                    Err(_) => page.library_failed = true,
                }
                if let Some(id) = page.opening.take() {
                    if page.prompt(&id).is_some() {
                        page.show_detail(Some(id), cx);
                    }
                }
                cx.notify();
            },
        ));
        cx.notify();
    }

    /// The next ten installed extensions; only instruction bundles are kept.
    fn load_extensions(&mut self, cx: &mut Context<Self>) {
        if self.extensions_read.is_some() {
            return;
        }
        let after = self.extensions_after.clone();
        let more = after.is_some();
        let connection = self.session.connection.clone();
        self.extensions_read = Some(crate::net::run_owned(
            cx,
            async move { connection.list_extensions(after).await },
            move |page, result, cx| {
                page.extensions_read = None;
                match result {
                    Ok(listed) => {
                        page.extensions_failed = None;
                        page.extensions.extend(
                            listed
                                .items
                                .into_iter()
                                .filter(|item| item.kind == ExtensionKind::Instructions),
                        );
                        page.extensions_after = listed.next_after;
                    }
                    Err(_) => page.extensions_failed = Some(more),
                }
                cx.notify();
            },
        ));
        cx.notify();
    }

    fn load_configuration(&mut self, cx: &mut Context<Self>) {
        let connection = self.session.connection.clone();
        run(
            cx,
            async move {
                connection
                    .load_configuration()
                    .await
                    .map_err(|error| error.to_string())
            },
            |page, result, cx| {
                if let Ok(configuration) = result {
                    page.configuration = Some(configuration);
                }
                cx.notify();
            },
        );
    }

    /// Turns one extension's instructions on or off for every agent.
    fn set_bundle(&mut self, index: usize, on: bool, cx: &mut Context<Self>) {
        if self.configuration_busy {
            return;
        }
        let (Some(extension), Some(mut configuration)) =
            (self.extensions.get(index), self.configuration.clone())
        else {
            return;
        };
        let reference = extension.reference.clone();
        configuration
            .preferences
            .instruction_bundles
            .retain(|bundle| bundle.id != reference.id);
        if on {
            configuration
                .preferences
                .instruction_bundles
                .push(reference);
        }
        self.configuration_busy = true;
        let connection = self.session.connection.clone();
        run(
            cx,
            async move {
                connection
                    .save_configuration(configuration)
                    .await
                    .map_err(|error| error.to_string())
            },
            |page, result, cx| {
                page.configuration_busy = false;
                match result {
                    Ok(configuration) => page.configuration = Some(configuration),
                    Err(_) => {
                        crate::toast::show("Couldn't save the change.", cx);
                        page.load_configuration(cx);
                    }
                }
                cx.notify();
            },
        );
        cx.notify();
    }

    fn prompt(&self, id: &str) -> Option<&LibraryPrompt> {
        self.library
            .as_ref()?
            .prompts
            .iter()
            .find(|prompt| prompt.id == id)
    }

    /// Opens a saved prompt, or a new one when `id` is `None`, with its name focused.
    /// Opens a library prompt from an agent's or bot's Instructions, after the page reads the
    /// library again.
    pub(super) fn open_prompt(&mut self, id: String) {
        self.opening = Some(id);
    }

    fn open(&mut self, id: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.show_detail(id, cx);
        window.focus(&name.read(cx).focus_handle(cx));
    }

    /// Shows a prompt's page in place of the list or of the prompt open now.
    fn show_detail(&mut self, id: Option<String>, cx: &mut Context<Self>) -> Entity<TextInput> {
        self.flush(cx);
        if self.detail.take().is_some() {
            self.trail
                .update(cx, |trail, cx| trail.close(Page::Prompts, cx));
        }
        let saved = id.as_deref().and_then(|id| self.prompt(id)).cloned();
        let (name, body, kind, everyone) = saved.map_or_else(
            || (String::new(), String::new(), PromptKind::System, Vec::new()),
            |prompt| (prompt.name, prompt.body, prompt.kind, prompt.everyone),
        );
        let name_input = cx.new(|cx| {
            let placeholder = if id.is_some() {
                "Name"
            } else {
                "Name your prompt"
            };
            let mut input = TextInput::new(cx, placeholder, false, false)
                .faint_placeholder()
                .tab_stop();
            input.set_text(&name, cx);
            input
        });
        let body_input = cx.new(|cx| {
            let mut input = TextInput::new(cx, body_placeholder(), true, false)
                .faint_placeholder()
                .tab_stop();
            input.set_text(&body, cx);
            input
        });
        let subscriptions = [&name_input, &body_input]
            .map(|input| {
                cx.subscribe(input, |page: &mut Self, _, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Changed) {
                        page.edited(cx);
                    }
                })
            })
            .into();
        let title = if id.is_some() {
            name.clone()
        } else {
            "New prompt".to_owned()
        };
        self.detail = Some(Detail {
            id,
            name: name_input.clone(),
            body: body_input,
            kind,
            everyone: everyone.clone(),
            baseline: (name, body, everyone),
            pending: None,
            saving: false,
            save_again: false,
            saved: None,
            copied: None,
            menu: false,
            confirm_delete: false,
            confirm_discard: false,
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        });
        self.trail
            .update(cx, |trail, cx| trail.open(Page::Prompts, title, cx));
        cx.notify();
        name_input
    }

    /// The name or the words changed: a saved prompt saves after a pause.
    fn edited(&mut self, cx: &mut Context<Self>) {
        let Some(detail) = &mut self.detail else {
            return;
        };
        if detail.id.is_some() {
            let name = detail.name.read(cx).text().trim().to_owned();
            if !name.is_empty() {
                self.trail
                    .update(cx, |trail, cx| trail.rename(Page::Prompts, name, cx));
            }
            detail.pending = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(AUTOSAVE).await;
                let _ = this.update(cx, |page, cx| page.save(cx));
            }));
        }
        cx.notify();
    }

    /// Saves a pending change now, before the page closes or another prompt opens.
    pub(super) fn flush(&mut self, cx: &mut Context<Self>) {
        if self
            .detail
            .as_mut()
            .is_some_and(|detail| detail.pending.take().is_some())
        {
            self.save(cx);
        }
    }

    /// Saves the open prompt's name, words and every-agent parts. A save asked for while one is
    /// running follows it, so the last words typed are the ones kept.
    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(revision) = self.library.as_ref().map(|view| view.revision) else {
            return;
        };
        let Some(detail) = &mut self.detail else {
            return;
        };
        let Some(id) = detail.id.clone() else {
            return;
        };
        detail.pending = None;
        if detail.saving {
            detail.save_again = true;
            return;
        }
        let (name, body, everyone) = detail.draft(cx);
        if name.is_empty() {
            return;
        }
        detail.saving = true;
        let request = SavePrompt {
            expected_revision: revision,
            id,
            name,
            kind: detail.kind,
            body,
            everyone,
        };
        let connection = self.session.connection.clone();
        crate::net::run_owned(
            cx,
            async move { connection.save_prompt(request).await },
            |page, result, cx| page.saved(result, cx),
        )
        .detach();
    }

    fn saved(&mut self, result: Result<LibraryView, ClientError>, cx: &mut Context<Self>) {
        let Some(detail) = &mut self.detail else {
            if let Ok(view) = result {
                self.library = Some(view);
            }
            cx.notify();
            return;
        };
        detail.saving = false;
        match result {
            Ok(view) => {
                self.library = Some(view);
                detail.saved = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(SAVED_FOR).await;
                    let _ = this.update(cx, |page, cx| {
                        if let Some(detail) = &mut page.detail {
                            detail.saved = None;
                        }
                        cx.notify();
                    });
                }));
                if std::mem::take(&mut detail.save_again) {
                    self.save(cx);
                }
            }
            Err(error) => {
                detail.save_again = false;
                let conflict = matches!(error, ClientError::Conflict);
                crate::toast::show(
                    if conflict {
                        "Couldn't save the prompt. It changed elsewhere."
                    } else {
                        "Couldn't save the prompt."
                    },
                    cx,
                );
                if conflict {
                    self.load_library(cx);
                }
            }
        }
        cx.notify();
    }

    /// Every agent and bot gets it in `part`, or no longer does. A saved prompt saves at once.
    fn set_everyone(&mut self, part: PromptKind, on: bool, cx: &mut Context<Self>) {
        let Some(detail) = &mut self.detail else {
            return;
        };
        detail.everyone = with_part(&detail.everyone, part, on);
        if detail.id.is_some() {
            self.save(cx);
        }
        cx.notify();
    }

    /// Adds the new prompt to the library; the page stays open and saves as you go from now on.
    fn add(&mut self, cx: &mut Context<Self>) {
        let Some(detail) = &self.detail else {
            return;
        };
        let (name, body, everyone) = detail.draft(cx);
        if name.is_empty() || detail.saving || detail.id.is_some() {
            return;
        }
        let kind = detail.kind;
        self.create(name, body, kind, everyone, false, cx);
    }

    /// Adds a copy of the open prompt, named "<name> copy", and opens it.
    fn duplicate(&mut self, cx: &mut Context<Self>) {
        self.flush(cx);
        let Some(detail) = &mut self.detail else {
            return;
        };
        detail.menu = false;
        let Some(original) = detail.id.clone().and_then(|id| self.prompt(&id).cloned()) else {
            return;
        };
        let name = format!("{} copy", original.name);
        self.create(name, original.body, original.kind, Vec::new(), true, cx);
    }

    /// Saves a prompt under a new id. A new prompt's page becomes that prompt's page; a
    /// duplicate opens in place of the original.
    fn create(
        &mut self,
        name: String,
        body: String,
        kind: PromptKind,
        everyone: Vec<PromptKind>,
        duplicate: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(revision) = self.library.as_ref().map(|view| view.revision) else {
            return;
        };
        let Some(detail) = &mut self.detail else {
            return;
        };
        detail.saving = true;
        let id = fresh_id("prompt");
        let request = SavePrompt {
            expected_revision: revision,
            id: id.clone(),
            name,
            kind,
            body,
            everyone,
        };
        let connection = self.session.connection.clone();
        crate::net::run_owned(
            cx,
            async move { connection.save_prompt(request).await },
            move |page, result, cx| {
                if let Some(detail) = &mut page.detail {
                    detail.saving = false;
                }
                match result {
                    Ok(view) => {
                        page.library = Some(view);
                        if duplicate {
                            page.show_detail(Some(id), cx);
                        } else {
                            page.added(id, cx);
                        }
                    }
                    Err(_) => crate::toast::show(
                        if duplicate {
                            "Couldn't duplicate the prompt."
                        } else {
                            "Couldn't add the prompt."
                        },
                        cx,
                    ),
                }
                cx.notify();
            },
        )
        .detach();
        cx.notify();
    }

    /// The new prompt is in the library: its page is now the saved prompt's page.
    fn added(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(prompt) = self.prompt(&id).cloned() else {
            return;
        };
        let Some(detail) = &mut self.detail else {
            return;
        };
        if detail.id.is_some() {
            return;
        }
        detail.id = Some(id);
        detail.everyone = prompt.everyone.clone();
        detail.baseline = (prompt.name.clone(), prompt.body, prompt.everyone);
        detail
            .name
            .update(cx, |input, cx| input.set_placeholder("Name", cx));
        self.trail
            .update(cx, |trail, cx| trail.rename(Page::Prompts, prompt.name, cx));
        // Words typed while it was being added save now.
        if self
            .detail
            .as_ref()
            .is_some_and(|detail| detail.draft(cx) != detail.baseline)
        {
            self.edited(cx);
        }
    }

    fn delete(&mut self, cx: &mut Context<Self>) {
        let Some(revision) = self.library.as_ref().map(|view| view.revision) else {
            return;
        };
        let Some(detail) = &mut self.detail else {
            return;
        };
        let Some(id) = detail.id.clone() else {
            return;
        };
        if detail.saving {
            return;
        }
        detail.pending = None;
        detail.saving = true;
        let connection = self.session.connection.clone();
        crate::net::run_owned(
            cx,
            async move {
                connection
                    .delete_prompt(DeletePrompt {
                        expected_revision: revision,
                        id,
                    })
                    .await
            },
            |page, result, cx| {
                match result {
                    Ok(view) => {
                        page.library = Some(view);
                        page.close(cx);
                    }
                    Err(_) => {
                        if let Some(detail) = &mut page.detail {
                            detail.saving = false;
                            detail.confirm_delete = false;
                        }
                        crate::toast::show("Couldn't delete the prompt.", cx);
                    }
                }
                cx.notify();
            },
        )
        .detach();
        cx.notify();
    }

    /// The crumb, Escape, Cancel or another page: a saved prompt saves what was typed and closes;
    /// a new one with words in it asks first, then goes on to `destination`.
    pub(super) fn request_close(&mut self, destination: Option<Page>, cx: &mut Context<Self>) {
        let Some(detail) = &mut self.detail else {
            self.trail
                .update(cx, |trail, cx| trail.close(Page::Prompts, cx));
            return;
        };
        if detail.id.is_none() && detail.draft(cx) != detail.baseline {
            detail.confirm_discard = true;
            self.trail
                .update(cx, |trail, _| trail.set_discard_destination(destination));
            cx.notify();
            return;
        }
        self.flush(cx);
        self.close(cx);
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.detail = None;
        self.trail
            .update(cx, |trail, cx| trail.close(Page::Prompts, cx));
        cx.notify();
    }

    /// Throws the new prompt away and goes on to where leaving was headed.
    fn discard(&mut self, cx: &mut Context<Self>) {
        self.detail = None;
        self.trail
            .update(cx, |trail, cx| trail.discard(Page::Prompts, cx));
        cx.notify();
    }

    /// Escape inside the page: the menu or a question closes first.
    pub(super) fn dismiss_dialog(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(detail) = &mut self.detail else {
            return false;
        };
        let open = detail.menu || detail.confirm_delete || detail.confirm_discard;
        let discarding = detail.confirm_discard;
        detail.menu = false;
        detail.confirm_delete = false;
        detail.confirm_discard = false;
        if discarding {
            self.trail
                .update(cx, |trail, _| trail.set_discard_destination(None));
        }
        cx.notify();
        open
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        let Some(detail) = &mut self.detail else {
            return;
        };
        let text = detail.body.read(cx).text().to_owned();
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
        detail.copied = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVED_FOR).await;
            let _ = this.update(cx, |page, cx| {
                if let Some(detail) = &mut page.detail {
                    detail.copied = None;
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl Detail {
    fn draft(&self, cx: &App) -> Draft {
        (
            self.name.read(cx).text().trim().to_owned(),
            self.body.read(cx).text().to_owned(),
            self.everyone.clone(),
        )
    }
}

/// The canvas placeholder, naming every fill-in.
pub(crate) fn body_placeholder() -> String {
    let names: Vec<String> = FILL_INS
        .iter()
        .map(|name| format!("{{{{{name}}}}}"))
        .collect();
    format!(
        "Write the prompt. {} are filled in when it's sent.",
        names.join(", ")
    )
}

/// The parts every agent gets a prompt in, with `part` turned on or off, system first.
pub(crate) fn with_part(parts: &[PromptKind], part: PromptKind, on: bool) -> Vec<PromptKind> {
    [PromptKind::System, PromptKind::Reminder]
        .into_iter()
        .filter(|entry| {
            if *entry == part {
                on
            } else {
                parts.contains(entry)
            }
        })
        .collect()
}

/// A stable id for a prompt or block this app adds, such as `prompt-6750c1a20f3a9b12`.
pub(super) fn fresh_id(prefix: &str) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    format!("{prefix}-{:x}{:08x}", now.as_secs(), now.subsec_nanos())
}

/// The fill-ins a prompt's words use, `{{name}}`, once each in the order they first appear.
pub(crate) fn fill_ins(body: &str) -> Vec<String> {
    let mut found = Vec::new();
    for (_, name) in fill_in_spans(body) {
        if !found.contains(&name) {
            found.push(name);
        }
    }
    found
}

/// Each `{{ name }}` in `text`: its byte range and its name in lower case.
fn fill_in_spans(text: &str) -> Vec<(Range<usize>, String)> {
    let mut spans = Vec::new();
    let mut from = 0;
    while let Some(start) = text[from..].find("{{").map(|at| from + at) {
        let Some(end) = text[start + 2..].find("}}").map(|at| start + 2 + at) else {
            break;
        };
        let name = text[start + 2..end].trim();
        if !name.is_empty() && name.chars().all(|c| c.is_ascii_alphabetic() || c == '_') {
            spans.push((start..end + 2, name.to_ascii_lowercase()));
            from = end + 2;
        } else {
            from = start + 2;
        }
    }
    spans
}

/// A card's {{fill-in}} chip pads its braces with this on each side: the mock's 6px, and a figure
/// space never breaks a line.
const CHIP_PAD: &str = "\u{2007}";

/// The excerpt with each {{fill-in}} padded by [`CHIP_PAD`], and its strong ranges moved to match.
fn pad_fill_ins(text: &str, strong: Vec<Range<usize>>) -> (String, Vec<Range<usize>>) {
    let spans = fill_in_spans(text);
    let pad = CHIP_PAD.len();
    // Where a byte of the excerpt lands once every chip before it has its padding.
    let moved = |at: usize| {
        at + spans
            .iter()
            .map(|(range, _)| {
                if range.end <= at {
                    2 * pad
                } else if range.start <= at {
                    pad
                } else {
                    0
                }
            })
            .sum::<usize>()
    };
    let mut padded = String::with_capacity(text.len() + spans.len() * 2 * pad);
    let mut from = 0;
    for (range, _) in &spans {
        padded.push_str(&text[from..range.start]);
        padded.push_str(CHIP_PAD);
        padded.push_str(&text[range.clone()]);
        padded.push_str(CHIP_PAD);
        from = range.end;
    }
    padded.push_str(&text[from..]);
    let strong = strong
        .into_iter()
        .map(|range| moved(range.start)..moved(range.end))
        .collect();
    (padded, strong)
}

/// A prompt's words as a card shows them: blank lines and heading or list markers dropped, and
/// the ranges of **strong** text, which the card draws in the text colour.
pub(crate) fn excerpt(body: &str) -> (String, Vec<Range<usize>>) {
    let mut text = String::new();
    let mut strong = Vec::new();
    for line in body.lines() {
        let line = line.trim().trim_start_matches('#').trim_start();
        let line = ["- ", "* ", "+ "]
            .iter()
            .find_map(|marker| line.strip_prefix(marker))
            .unwrap_or(line);
        if line.is_empty() {
            continue;
        }
        if !text.is_empty() {
            text.push('\n');
        }
        let mut rest = line;
        while let Some(start) = rest.find("**") {
            let Some(len) = rest[start + 2..].find("**") else {
                break;
            };
            text.push_str(&rest[..start]);
            let at = text.len();
            text.push_str(&rest[start + 2..start + 2 + len]);
            if len > 0 {
                strong.push(at..text.len());
            }
            rest = &rest[start + 4 + len..];
        }
        text.push_str(rest);
    }
    (text, strong)
}

/// The excerpt wrapped into at most `max_lines` lines, as `fits` measures a line. Wrap points become
/// line breaks, which keep every byte offset, and a cut excerpt ends with "…" on its last line.
/// Returns the text and how many bytes of the excerpt it keeps.
pub(crate) fn clamp_lines(
    text: &str,
    max_lines: usize,
    fits: impl Fn(&str) -> bool,
) -> (String, usize) {
    // Each line as the byte range of `text` it shows.
    let mut lines: Vec<Range<usize>> = Vec::new();
    let mut offset = 0;
    'paragraphs: for paragraph in text.split('\n') {
        let mut line: Option<Range<usize>> = None;
        let mut at = offset;
        for word in paragraph.split(' ') {
            let word_range = at..at + word.len();
            at = word_range.end + 1;
            line = Some(match line {
                Some(current) if !fits(&text[current.start..word_range.end]) => {
                    lines.push(current);
                    if lines.len() == max_lines {
                        break 'paragraphs;
                    }
                    word_range
                }
                Some(current) => current.start..word_range.end,
                None => word_range,
            });
        }
        if let Some(current) = line {
            lines.push(current);
            if lines.len() == max_lines {
                break;
            }
        }
        offset += paragraph.len() + 1;
    }
    let Some(last) = lines.last().cloned() else {
        return (String::new(), 0);
    };
    let mut end = last.end;
    let cut = end < text.trim_end().len();
    if cut {
        // Drop whole words until the line still fits with its "…".
        while end > last.start && !fits(&format!("{}…", &text[last.start..end])) {
            end = text[last.start..end]
                .rfind(' ')
                .map_or(last.start, |space| last.start + space);
        }
        end = last.start
            + text[last.start..end]
                .trim_end_matches([' ', ',', ';', ':'])
                .len();
    }
    let mut shown: Vec<u8> = text[..end].as_bytes().to_vec();
    for line in &lines[1..] {
        if line.start > 0 && line.start <= end && shown[line.start - 1] == b' ' {
            shown[line.start - 1] = b'\n';
        }
    }
    // Only ASCII spaces were swapped for ASCII newlines, so the bytes are still UTF-8.
    let mut shown = String::from_utf8(shown).unwrap_or_else(|_| text[..end].to_owned());
    if cut {
        shown.push('…');
    }
    (shown, end)
}

fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// Each agent or bot named once, in the order the uses list them.
fn names<'a>(uses: impl Iterator<Item = &'a PromptUse>) -> Vec<&'a str> {
    let mut names: Vec<&str> = Vec::new();
    for entry in uses {
        if !names.contains(&entry.owner_name.as_str()) {
            names.push(&entry.owner_name);
        }
    }
    names
}

/// The model rules that send a prompt, as the mock's `modelUsers` names them: the rules with it
/// switched on in their prompts, then the models that write summaries with it.
fn model_users(rules: &ModelRules, id: &str) -> Vec<String> {
    let model = |key: &str| format!("All {} models", super::model_rule::provider_label(key));
    let sends = |rule: &ModelRule| {
        rule.prompts
            .iter()
            .flatten()
            .any(|block| match &block.source {
                ModelPromptSource::Prompt { prompt_id } => block.on && prompt_id == id,
                ModelPromptSource::Agent => false,
            })
    };
    let mut names: Vec<String> = Vec::new();
    if sends(&rules.all) {
        names.push("Every model".into());
    }
    names.extend(
        rules
            .providers
            .iter()
            .filter(|(_, rule)| sends(rule))
            .map(|(key, _)| model(key)),
    );
    names.extend(
        rules
            .models
            .iter()
            .filter(|(_, rule)| sends(rule))
            .map(|(key, _)| key.clone()),
    );
    // Summaries: the widest rule's prompt (the shipped one unless it picks another), and the
    // narrower rules that pick their own.
    let widest = rules
        .all
        .summary_prompt
        .as_deref()
        .unwrap_or(DEFAULT_COMPACTION_PROMPT)
        == id;
    let picks = |rule: &ModelRule| rule.summary_prompt.as_deref().map(|prompt| prompt == id);
    let summary: Vec<String> = if widest {
        let providers: Vec<String> = rules
            .providers
            .iter()
            .filter(|(_, rule)| picks(rule) == Some(false))
            .map(|(key, _)| format!("{} models", super::model_rule::provider_label(key)))
            .collect();
        let models: Vec<&String> = rules
            .models
            .iter()
            .filter(|(_, rule)| picks(rule) == Some(false))
            .map(|(key, _)| key)
            .collect();
        match (providers.is_empty(), models.len()) {
            (true, 0) => vec!["Every model".into()],
            (true, 1) => vec!["All but 1 model".into()],
            (true, n) => vec![format!("All but {n} models")],
            (false, _) => {
                let left: Vec<String> = providers
                    .into_iter()
                    .chain(models.into_iter().cloned())
                    .collect();
                vec![format!("All but {}", left.join(", "))]
            }
        }
    } else {
        rules
            .providers
            .iter()
            .filter(|(_, rule)| picks(rule) == Some(true))
            .map(|(key, _)| model(key))
            .chain(
                rules
                    .models
                    .iter()
                    .filter(|(_, rule)| picks(rule) == Some(true))
                    .map(|(key, _)| key.clone()),
            )
            .collect()
    };
    for name in summary {
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names
}

/// Who gets a prompt: every agent and bot (but those that turned it off), or the agents and bots
/// whose stacks send it, then the model rules that send it.
pub(crate) fn users(
    prompt: &LibraryPrompt,
    uses: &[PromptUse],
    rules: Option<&ModelRules>,
) -> String {
    let own = || uses.iter().filter(|entry| entry.prompt_id == prompt.id);
    if !prompt.everyone.is_empty() {
        let mut off: Vec<&StackOwner> = Vec::new();
        for entry in own().filter(|entry| entry.mode == PromptUseMode::Inherited && !entry.on) {
            if !off.contains(&&entry.owner) {
                off.push(&entry.owner);
            }
        }
        if off.is_empty() {
            return "Every agent and bot".into();
        }
        let agents = off
            .iter()
            .filter(|owner| matches!(owner, StackOwner::Agent(_)))
            .count();
        let bots = off.len() - agents;
        let parts: Vec<String> = [
            (agents > 0).then(|| count(agents, "agent", "agents")),
            (bots > 0).then(|| count(bots, "bot", "bots")),
        ]
        .into_iter()
        .flatten()
        .collect();
        return format!("Every agent and bot but {}", parts.join(" and "));
    }
    let mut names: Vec<String> =
        names(own().filter(|entry| entry.on && entry.mode != PromptUseMode::Inherited))
            .into_iter()
            .map(str::to_owned)
            .collect();
    if let Some(rules) = rules {
        names.extend(model_users(rules, &prompt.id));
    }
    match names.as_slice() {
        [] => "Not used yet".into(),
        [first, second, rest @ ..] if !rest.is_empty() => {
            format!("Used by {first}, {second} +{}", rest.len())
        }
        _ => format!("Used by {}", names.join(", ")),
    }
}

/// What deleting a prompt takes away, by name.
pub(crate) fn delete_message(prompt: &LibraryPrompt, uses: &[PromptUse]) -> String {
    let names =
        names(uses.iter().filter(|entry| {
            entry.prompt_id == prompt.id && entry.mode != PromptUseMode::Inherited
        }));
    let list = match names.as_slice() {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [first, second, third, rest @ ..] if !rest.is_empty() => {
            format!("{first}, {second}, {third} and {} more", rest.len())
        }
        [init @ .., last] => format!("{} and {last}", init.join(", ")),
    };
    let mut said = Vec::new();
    if !prompt.everyone.is_empty() {
        said.push("Every agent and bot stops getting it.".to_owned());
    }
    if !list.is_empty() {
        said.push(format!("It goes from {list}."));
    }
    if said.is_empty() {
        "It is not used anywhere.".into()
    } else {
        format!("{} Copies stay as written text.", said.join(" "))
    }
}

/// The library's prompts whose name or words hold the query, by name.
pub(crate) fn matching<'a>(prompts: &'a [LibraryPrompt], query: &str) -> Vec<&'a LibraryPrompt> {
    let query = query.trim().to_lowercase();
    let mut rows: Vec<&LibraryPrompt> = prompts
        .iter()
        .filter(|prompt| {
            query.is_empty()
                || prompt.name.to_lowercase().contains(&query)
                || prompt.body.to_lowercase().contains(&query)
        })
        .collect();
    rows.sort_by_key(|prompt| prompt.name.to_lowercase());
    rows
}

fn shadow(alpha: f32, y: f32, blur: f32) -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: hsla(0., 0., 0., alpha),
        offset: gpui::point(px(0.), px(y)),
        blur_radius: px(blur),
        spread_radius: px(0.),
    }]
}

/// A fill-in's chip, as the cards list them: `{{` and `}}` quieter than the name.
fn fill_chip(name: &str, theme: Theme) -> impl IntoElement {
    let brace = theme.text.opacity(0.45);
    div()
        .flex_none()
        .flex()
        .flex_row()
        .h(px(18.))
        .px(px(5.))
        .rounded(px(5.))
        .bg(theme.accent.opacity(0.14))
        .font_family(MONO)
        .text_size(px(11.))
        .line_height(px(18.))
        .text_color(theme.text)
        .child(div().text_color(brace).child("{{"))
        .child(name.to_owned())
        .child(div().text_color(brace).child("}}"))
}

impl PromptsPage {
    fn card(
        &self,
        index: usize,
        prompt: &LibraryPrompt,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let uses = self
            .library
            .as_ref()
            .map_or(&[][..], |view| view.uses.as_slice());
        let fills = fill_ins(&prompt.body);
        let (text, strong) = excerpt(&prompt.body);
        let (text, strong) = pad_fill_ins(&text, strong);
        let spans = fill_in_spans(&text);
        let max_lines = if fills.is_empty() { 3 } else { 2 };
        let (text, kept) = match self.excerpt_width.get() {
            Some(width) => {
                let font = gpui::font(SANS);
                let size = px(12.5);
                // A little slack, since bold words are wider than the plain run measured here.
                let room = width * 0.97;
                let system = window.text_system().clone();
                clamp_lines(&text, max_lines, |line| {
                    let run = TextRun {
                        len: line.len(),
                        font: font.clone(),
                        color: theme.secondary,
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    };
                    system
                        .shape_line(SharedString::from(line.to_owned()), size, &[run], None)
                        .width
                        <= room
                })
            }
            None => {
                let kept = text.len();
                (text, kept)
            }
        };
        let measure = self.excerpt_width.clone();
        let page = cx.entity().downgrade();
        let bold = HighlightStyle {
            font_weight: Some(FontWeight::SEMIBOLD),
            color: Some(theme.text),
            ..Default::default()
        };
        let mut highlights: Vec<(Range<usize>, HighlightStyle)> = strong
            .into_iter()
            .filter(|range| range.start < kept)
            .map(|range| (range.start..range.end.min(kept), bold))
            .collect();
        // A {{fill-in}} in the text reads as the mock's chip: a soft accent ground, faint braces.
        let ground = Some(theme.accent.opacity(0.14));
        for (range, _) in spans.into_iter().filter(|(range, _)| range.end <= kept) {
            let brace = HighlightStyle {
                color: Some(theme.text.opacity(0.45)),
                background_color: ground,
                ..Default::default()
            };
            let name = HighlightStyle {
                color: Some(theme.text),
                background_color: ground,
                ..Default::default()
            };
            // The chip's padding is the figure space on each side of the braces.
            let start = range.start - CHIP_PAD.len();
            let end = (range.end + CHIP_PAD.len()).min(kept);
            highlights.push((start..range.start + 2, brace));
            highlights.push((range.start + 2..range.end - 2, name));
            highlights.push((range.end - 2..end, brace));
        }
        highlights.sort_by_key(|(range, _)| range.start);
        let mut reached = 0;
        highlights.retain(|(range, _)| {
            let keep = range.start >= reached && range.start < range.end;
            if keep {
                reached = range.end;
            }
            keep
        });
        let id = prompt.id.clone();
        div()
            .id(("prompt-card", index))
            .debug_selector(move || format!("prompt-card-{index}"))
            .h(px(CARD_HEIGHT))
            .min_w_0()
            .overflow_hidden()
            .p(px(14.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .border_1()
            .border_color(theme.line)
            .rounded(px(12.))
            .bg(theme.panel)
            .shadow(shadow(0.08, 1., 2.))
            .cursor_pointer()
            .hover(move |style| {
                style
                    .border_color(theme.line_strong)
                    .shadow(shadow(0.12, 4., 14.))
            })
            .child(
                div()
                    .flex_none()
                    // A set height: a truncated line otherwise shrinks to its glyphs and the
                    // body rides up under the name.
                    .h(px(20.))
                    .truncate()
                    .text_size(px(14.))
                    .line_height(px(20.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text)
                    .child(prompt.name.clone()),
            )
            // GPUI's line_clamp counts wraps across the whole text and leaves the last paragraph
            // unwrapped, so a multi-line prompt was clipped mid-word at the right edge. The text
            // wraps freely here and the box shows whole lines only.
            .child(
                div()
                    .relative()
                    .flex_none()
                    .w_full()
                    .h(px(BODY_LINE * max_lines as f32))
                    .overflow_hidden()
                    .text_size(px(12.5))
                    .line_height(px(BODY_LINE))
                    .text_color(theme.secondary)
                    .child(StyledText::new(SharedString::from(text)).with_highlights(highlights))
                    .when(index == 0, |body| {
                        body.child(
                            gpui::canvas(
                                move |bounds, _, cx| {
                                    if measure.get() != Some(bounds.size.width) {
                                        measure.set(Some(bounds.size.width));
                                        // Draw again with the width known; the cut needs it.
                                        cx.defer(move |cx| {
                                            page.update(cx, |_, cx| cx.notify()).ok();
                                        });
                                    }
                                },
                                |_, _, _, _| {},
                            )
                            .absolute()
                            .size_full(),
                        )
                    }),
            )
            .when(!fills.is_empty(), |card| {
                card.child(
                    div()
                        .flex_none()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .gap(px(4.))
                        .max_h(px(18.))
                        .overflow_hidden()
                        .children(fills.iter().map(|fill| fill_chip(fill, theme))),
                )
            })
            .child(
                div()
                    .flex_none()
                    .mt_auto()
                    .pt(px(8.))
                    .border_t_1()
                    .border_color(theme.line)
                    .truncate()
                    .text_size(px(TEXT_SMALL))
                    .text_color(theme.muted)
                    .child(users(
                        prompt,
                        uses,
                        self.configuration
                            .as_ref()
                            .map(|configuration| &configuration.preferences.model_rules),
                    )),
            )
            .on_click(cx.listener(move |page, _: &ClickEvent, window, cx| {
                page.open(Some(id.clone()), window, cx)
            }))
            .into_any_element()
    }

    fn list(&self, theme: Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let query = self.search.read(cx).text().trim().to_owned();
        let search = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(search_box(self.search.clone(), theme)),
            )
            .child(
                add_button("prompt-new", "New prompt", true, theme).on_click(
                    cx.listener(|page, _: &ClickEvent, window, cx| page.open(None, window, cx)),
                ),
            );
        let prompts: AnyElement = match &self.library {
            None if self.library_failed => div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.))
                .child(alert("Couldn't load prompts.".into(), theme))
                .child(
                    ghost_button("prompts-retry", "Try again", theme)
                        .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.load_library(cx))),
                )
                .into_any_element(),
            None => div().into_any_element(),
            Some(view) => {
                let rows: Vec<LibraryPrompt> = matching(&view.prompts, &query)
                    .into_iter()
                    .cloned()
                    .collect();
                if rows.is_empty() {
                    let empty = if query.is_empty() {
                        "No prompts yet"
                    } else {
                        "No prompts match"
                    };
                    note(empty, theme)
                        .text_size(px(TEXT_BASE))
                        .into_any_element()
                } else {
                    div()
                        .grid()
                        .grid_cols(3)
                        .gap(px(12.))
                        .children(
                            rows.iter()
                                .enumerate()
                                .map(|(index, prompt)| self.card(index, prompt, theme, window, cx)),
                        )
                        .into_any_element()
                }
            }
        };
        let mut page = div().flex().flex_col().gap(px(32.)).child(
            div()
                .flex()
                .flex_col()
                .gap(px(32.))
                .child(search)
                .child(prompts),
        );
        if query.is_empty() {
            page = page.children(self.extensions_section(theme, cx));
        }
        page.child(note(
            "A project's AGENTS.md is read from its folder and sent just before memory.md.",
            theme,
        ))
        .into_any_element()
    }

    /// Installed instructions, each switched on for every agent here.
    fn extensions_section(&self, theme: Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.extensions.is_empty() {
            return (self.extensions_failed == Some(false)).then(|| {
                alert("Couldn't load installed instructions.".into(), theme).into_any_element()
            });
        }
        let bundles = self
            .configuration
            .as_ref()
            .map(|configuration| configuration.preferences.instruction_bundles.as_slice())
            .unwrap_or_default();
        let more = self.extensions_after.is_some();
        let ready = self.configuration.is_some() && !self.configuration_busy;
        let mut rows = card(theme);
        for (index, extension) in self.extensions.iter().enumerate() {
            let blocked = !extension.enabled || !extension.instructions_granted;
            let on = !blocked && bundles.contains(&extension.reference);
            let last = index + 1 == self.extensions.len() && !more;
            let meta = if blocked {
                "Turn it on in Extensions first".to_owned()
            } else {
                format!("Version {}", extension.version)
            };
            let control = switch(("prompt-extension-on", index), on, theme)
                .when(blocked, |control| control.opacity(0.45).cursor_default())
                .when(!blocked && ready, |control| {
                    control.on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                        page.set_bundle(index, !on, cx)
                    }))
                });
            let line = row(theme, last)
                .id(("prompt-extension", index))
                .child(row_icon(crate::icons::KIT_BOOK, theme))
                .child(row_text(extension.name.clone(), meta, theme))
                .child(control)
                .when(blocked, |line| {
                    line.cursor_pointer()
                        .hover(move |style| style.bg(theme.hover))
                        .on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(OpenExtensions)))
                });
            rows = rows.child(line);
        }
        if more {
            rows = rows.child(
                row(theme, true)
                    .id("prompt-extensions-more")
                    .cursor_pointer()
                    .hover(move |style| style.bg(theme.hover))
                    .child(row_icon(crate::icons::KIT_DOWN, theme))
                    .child(row_text("Show more", "", theme))
                    .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.load_extensions(cx))),
            );
        }
        let failure = match self.extensions_failed {
            Some(true) => Some("Couldn't load more. Nothing changed."),
            Some(false) => Some("Couldn't load installed instructions."),
            None => None,
        };
        let body = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(rows)
            .children(failure.map(|text| alert(text.into(), theme)));
        Some(titled("From extensions", None::<gpui::Div>, body).into_any_element())
    }

    fn detail_page(&self, theme: Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(detail) = self.detail.as_ref() else {
            return div().into_any_element();
        };
        let editing = detail.id.is_some();
        let name = detail.name.read(cx).text().trim().to_owned();
        let has_words = !detail.body.read(cx).text().trim().is_empty();
        let more = super::layout::icon_button("prompt-menu", crate::icons::MORE, "", theme)
            .border_color(gpui::transparent_black())
            .on_click(cx.listener(|page, _: &ClickEvent, _, cx| {
                if let Some(detail) = &mut page.detail {
                    detail.menu = !detail.menu;
                    cx.notify();
                }
            }));
        let menu = detail.menu.then(|| {
            crate::dropdown::surface(theme)
                .min_w(px(180.))
                .child(
                    crate::dropdown::row("prompt-duplicate", theme)
                        .child(crate::dropdown::row_icon(crate::icons::LU_COPY, theme))
                        .child(crate::dropdown::label("Duplicate", None, theme))
                        .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.duplicate(cx))),
                )
                .child(
                    crate::dropdown::row("prompt-delete", theme)
                        .foreground(theme.danger, theme.danger, theme.danger)
                        .child(crate::icons::icon(
                            crate::icons::KIT_TRASH,
                            px(14.),
                            theme.danger,
                        ))
                        .child(crate::dropdown::label(
                            format!("Delete {name}"),
                            None,
                            theme,
                        ))
                        .on_click(cx.listener(|page, _: &ClickEvent, _, cx| {
                            if let Some(detail) = &mut page.detail {
                                detail.menu = false;
                                detail.confirm_delete = true;
                                cx.notify();
                            }
                        })),
                )
                .into_any_element()
        });
        let saved = detail
            .saved
            .is_some()
            .then(|| super::detail::saved_tick(theme));
        let hero = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(12.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(20.))
                    .line_height(px(28.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(detail.name.clone()),
            )
            .children(saved)
            .when(editing, |hero| {
                hero.child(crate::dropdown::floating(
                    more,
                    menu,
                    crate::dropdown::Placement::Below { end: true },
                    px(4.),
                    cx.listener(|page, _, _, cx| {
                        if let Some(detail) = &mut page.detail {
                            detail.menu = false;
                            cx.notify();
                        }
                    }),
                ))
            });
        let mut parts = card(theme);
        for (part, title) in [
            (PromptKind::System, "In the system prompt"),
            (PromptKind::Reminder, "In the reminder prompt"),
        ] {
            let on = detail.everyone.contains(&part);
            parts = parts.child(
                row(theme, part == PromptKind::Reminder)
                    .child(row_text(title, "", theme))
                    .child(
                        switch(("prompt-everyone", part as usize), on, theme).on_click(
                            cx.listener(move |page, _: &ClickEvent, _, cx| {
                                page.set_everyone(part, !on, cx)
                            }),
                        ),
                    ),
            );
        }
        let every = titled("Every agent and bot", None::<gpui::Div>, parts);
        let copy = has_words.then(|| {
            let icon = if detail.copied.is_some() {
                crate::icons::KIT_CHECK
            } else {
                crate::icons::LU_COPY
            };
            crate::motion::feedback(
                div().id("prompt-copy"),
                gpui::transparent_black(),
                theme.hover,
                theme.hover,
                theme.motion,
            )
            .foreground(theme.muted, theme.text, theme.text)
            .absolute()
            .top(px(12.))
            .right(px(12.))
            .size(px(30.))
            .rounded(px(7.))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .face(1., move |color, _| {
                crate::icons::icon(icon, px(14.), color).into_any_element()
            })
            .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.copy(cx)))
        });
        let writing = detail.body.read(cx).focus_handle(cx).is_focused(window);
        let canvas = div()
            .relative()
            .child(
                div()
                    .min_h(px(320.))
                    .py(px(20.))
                    .pl(px(24.))
                    .pr(px(if has_words { 56. } else { 24. }))
                    .rounded(px(12.))
                    .bg(crate::motion::mix(
                        theme.panel,
                        theme.text,
                        if writing { 0.06 } else { 0.04 },
                    ))
                    .text_size(px(14.))
                    .line_height(px(14. * 1.7))
                    .text_color(theme.text)
                    .child(detail.body.clone()),
            )
            .children(copy);
        let body = div()
            .flex()
            .flex_col()
            .gap(px(24.))
            .child(hero)
            .child(every)
            .child(canvas);
        let footer_bar = (!editing).then(|| {
            let cancel = ghost_button("prompt-cancel", "Cancel", theme)
                .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.request_close(None, cx)));
            let add = if !name.is_empty() && !detail.saving {
                primary_button("prompt-add", "Add prompt", theme)
                    .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.add(cx)))
                    .into_any_element()
            } else {
                primary_button_off("prompt-add", "Add prompt", theme).into_any_element()
            };
            footer().child(cancel).child(add).into_any_element()
        });
        let page = super::detail::view(body, footer_bar, theme)
            .id("prompt-detail")
            .track_focus(&detail.focus);
        let dialog = if detail.confirm_delete {
            let message = detail
                .id
                .as_deref()
                .and_then(|id| self.prompt(id))
                .zip(self.library.as_ref())
                .map(|(prompt, view)| delete_message(prompt, &view.uses))
                .unwrap_or_default();
            let buttons = footer()
                .child(
                    ghost_button("prompt-delete-cancel", "Cancel", theme).on_click(cx.listener(
                        |page, _: &ClickEvent, _, cx| {
                            page.dismiss_dialog(cx);
                        },
                    )),
                )
                .child(
                    danger_button("prompt-delete-confirm", "Delete", theme)
                        .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.delete(cx))),
                );
            Some(modal::render(
                &format!("Delete {name}?"),
                note(message, theme).text_size(px(TEXT_BASE)),
                buttons,
                theme,
                window,
                cx,
                |page, cx| {
                    page.dismiss_dialog(cx);
                },
            ))
        } else if detail.confirm_discard {
            let buttons =
                footer()
                    .child(ghost_button("prompt-keep", "Keep editing", theme).on_click(
                        cx.listener(|page, _: &ClickEvent, _, cx| {
                            page.dismiss_dialog(cx);
                        }),
                    ))
                    .child(
                        danger_button("prompt-discard", "Discard", theme)
                            .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.discard(cx))),
                    );
            Some(modal::render(
                "Discard this prompt?",
                note("It hasn't been added yet.", theme).text_size(px(TEXT_BASE)),
                buttons,
                theme,
                window,
                cx,
                |page, cx| {
                    page.dismiss_dialog(cx);
                },
            ))
        } else {
            None
        };
        div()
            .size_full()
            .child(page)
            .children(dialog)
            .into_any_element()
    }
}

impl gpui::Render for PromptsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        if self.detail.is_some() && self.trail.read(cx).on(Page::Prompts).next().is_some() {
            return self.detail_page(theme, window, cx);
        }
        self.list(theme, window, cx)
    }
}
