//! Pending question forms and their compact transcript rows.
use super::*;
use crate::tui::{editor::Editor, projection::QuestionViewport, questions::QuestionAction};
use crossterm::event::{Event, KeyCode, KeyModifiers};
use kanto_contracts::runs::questions::{
    AnswerQuestion, DismissQuestion, PendingQuestion, Question, QuestionKind, QuestionStatus,
};
use kanto_frontend_shared::conversations::questions::AnswerDraft;
use std::time::{Duration, Instant};

const ANSWER_HOLD: Duration = Duration::from_millis(1500);

pub(super) struct QuestionInput {
    id: String,
    draft: AnswerDraft,
    other: Vec<Editor>,
    current: usize,
    option: usize,
    scroll: usize,
    page_rows: usize,
    max_scroll: usize,
    editing_other: bool,
    submitting: bool,
    hold_until: Option<Instant>,
    /// Why the last Enter did not submit, such as text where a number belongs.
    error: Option<&'static str>,
}
/// Whether the person may type their own answer to a choice.
fn has_other(item: &Question) -> bool {
    item.kind == QuestionKind::Choice && item.allow_other
}
/// Text and number fields are always being typed into.
fn types_text(item: &Question) -> bool {
    matches!(item.kind, QuestionKind::Text | QuestionKind::Number)
}
impl QuestionInput {
    fn new(question: &PendingQuestion) -> Self {
        Self {
            id: question.id.clone(),
            draft: AnswerDraft::new(&question.questions),
            other: vec![Editor::default(); question.questions.len()],
            current: 0,
            option: 0,
            scroll: 0,
            page_rows: 1,
            max_scroll: 0,
            editing_other: question.questions.first().is_some_and(types_text),
            submitting: false,
            hold_until: None,
            error: None,
        }
    }
    fn go_to(&mut self, question: &PendingQuestion, index: usize) {
        self.current = index;
        self.option = 0;
        self.scroll = 0;
        self.max_scroll = 0;
        self.editing_other = types_text(&question.questions[index])
            || (has_other(&question.questions[index]) && !self.other[index].is_empty());
    }
    fn choose(&mut self, question: &PendingQuestion) {
        let item = &question.questions[self.current];
        if self.option >= item.options.len() {
            return;
        }
        if item.multi_select
            || self.draft.selected[self.current].as_slice() != [self.option]
            || !self.draft.other[self.current].is_empty()
        {
            self.error = None;
        }
        self.other[self.current].clear();
        self.draft
            .choose(&question.questions, self.current, self.option);
    }

    fn update_text_answer(&mut self) {
        let text = self.other[self.current].text();
        let answer = &mut self.draft.other[self.current];
        if answer.as_str() != text {
            self.error = None;
            *answer = text.into();
        }
    }

    fn event(
        &mut self,
        question: &PendingQuestion,
        event: &Event,
    ) -> (bool, Option<AnswerQuestion>) {
        if let Event::Paste(text) = event {
            if self.editing_other && !self.submitting {
                self.other[self.current].insert(text);
                self.update_text_answer();
            }
            return (true, None);
        }
        let Event::Key(key) = event else {
            return (false, None);
        };
        if matches!(key.code, KeyCode::F(_))
            || key
                .modifiers
                .intersects(KeyModifiers::ALT | KeyModifiers::SUPER)
            || (key.modifiers.contains(KeyModifiers::CONTROL) && key.code != KeyCode::Char('z'))
        {
            return (false, None);
        }
        if self.submitting
            || (key.kind == crossterm::event::KeyEventKind::Repeat
                && !self.editing_other
                && matches!(key.code, KeyCode::Char('1'..='9') | KeyCode::Enter))
        {
            return (true, None);
        }
        let item = &question.questions[self.current];
        let count = question.questions.len();
        let advance = match key.code {
            KeyCode::Tab => {
                if has_other(item) && !self.editing_other {
                    self.editing_other = true;
                } else {
                    self.go_to(question, (self.current + 1) % count);
                }
                false
            }
            KeyCode::BackTab => {
                if has_other(item) && self.editing_other {
                    self.editing_other = false;
                } else if self.current > 0 {
                    self.go_to(question, self.current - 1);
                }
                false
            }
            KeyCode::Enter => {
                if !self.editing_other
                    && item.kind == QuestionKind::Choice
                    && self.option < item.options.len()
                    && (!item.multi_select || self.draft.selected[self.current].is_empty())
                {
                    self.choose(question);
                }
                true
            }
            _ if self.editing_other => {
                let editor = &mut self.other[self.current];
                match key.code {
                    KeyCode::Char('z') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                        editor.undo()
                    }
                    KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                        editor.insert(&c.to_string())
                    }
                    KeyCode::Left => editor.left(),
                    KeyCode::Right => editor.right(),
                    KeyCode::Home => editor.home(),
                    KeyCode::End => editor.end(),
                    KeyCode::Backspace => editor.backspace(),
                    KeyCode::Delete => editor.delete(),
                    _ => {}
                }
                self.update_text_answer();
                false
            }
            KeyCode::Up | KeyCode::Down if !item.options.is_empty() => {
                let choices = item.options.len() + usize::from(has_other(item));
                self.option = if key.code == KeyCode::Down {
                    (self.option + 1) % choices
                } else {
                    (self.option + choices - 1) % choices
                };
                false
            }
            KeyCode::Char(' ') if item.kind == QuestionKind::Checkbox => {
                let checked = self.draft.is_checked(self.current);
                self.draft.set_checked(self.current, !checked);
                self.error = None;
                false
            }
            KeyCode::Char(' ') => {
                self.choose(question);
                false
            }
            KeyCode::Char(c @ '1'..='9') if item.kind == QuestionKind::Choice => {
                let option = usize::from(c as u8 - b'1');
                if option == item.options.len() && has_other(item) {
                    self.editing_other = true;
                    false
                } else if option < item.options.len() {
                    self.option = option;
                    self.choose(question);
                    !item.multi_select
                } else {
                    false
                }
            }
            _ => false,
        };
        if advance {
            self.error = None;
            if item.kind == QuestionKind::Choice
                && self.option == item.options.len()
                && !self.editing_other
                && has_other(item)
            {
                self.editing_other = true;
            } else if self.current + 1 < count {
                self.go_to(question, self.current + 1);
            } else {
                match self.draft.answers(&question.questions) {
                    Ok(answers) => {
                        return (
                            true,
                            Some(AnswerQuestion {
                                question_id: question.id.clone(),
                                answers,
                            }),
                        );
                    }
                    Err(_) => self.error = Some("Check your answers."),
                }
            }
        }
        (true, None)
    }
}

impl Transcript {
    pub(crate) fn pending_question(&self) -> Option<(BlockId, &PendingQuestion)> {
        self.questions()
            .find(|(_, question)| question.status == QuestionStatus::Pending)
    }
    fn questions(&self) -> impl Iterator<Item = (BlockId, &PendingQuestion)> {
        self.blocks.iter().filter_map(|block| {
            let run = self.run.as_ref()?;
            let tool = block.tool.as_ref()?;
            let question = tool.presentation().question.as_ref()?;
            (question.chat_id == run.chat_id
                && question.chat_id == block.chat_id
                && question.run_id == run.run_id
                && block.run_id.as_ref().is_none_or(|id| id == &run.run_id)
                && !tool.call_id.is_empty()
                && question.tool_call_id == tool.call_id)
                .then_some((block.id, question))
        })
    }

    pub(in crate::tui) fn question_hold_until(&self) -> Option<Instant> {
        self.question_input.as_ref()?.hold_until
    }

    pub(super) fn observe_question(&mut self, question: &PendingQuestion) {
        if question.status != QuestionStatus::Pending {
            if let Some(input) = self
                .question_input
                .as_mut()
                .filter(|form| form.id == question.id)
            {
                if question.status == QuestionStatus::Answered && input.submitting {
                    input
                        .hold_until
                        .get_or_insert_with(|| Instant::now() + ANSWER_HOLD);
                } else {
                    self.question_input = None;
                }
            }
        }
    }

    pub(crate) fn question_band(&self, now: Instant) -> Option<Band<'_>> {
        let title = |block| {
            self.blocks[self.index[&block]]
                .tool
                .as_ref()?
                .presentation()
                .piece
                .as_ref()?
                .heading()
        };
        if self.question_hold_until().is_some_and(|until| until > now) {
            let input = self.question_input.as_ref().unwrap();
            if let Some((block, question)) = self.questions().find(|(_, q)| q.id == input.id) {
                return Band::new(question, title(block), Some(input), true);
            }
        }
        let (block, question) = self.pending_question()?;
        Band::new(
            question,
            title(block),
            self.question_input
                .as_ref()
                .filter(|input| input.id == question.id),
            false,
        )
    }

    pub(crate) fn question_event(&mut self, event: &Event) -> (bool, Option<QuestionAction>) {
        let Some(band) = self.question_band(Instant::now()) else {
            return (false, None);
        };
        // These events belong to global navigation, not the field.
        if !matches!(event, Event::Key(_) | Event::Paste(_))
            || matches!(event, Event::Key(key) if
                 matches!(key.code, KeyCode::F(_))
                 || key.modifiers.contains(KeyModifiers::SUPER)
                 || (key.modifiers.contains(KeyModifiers::ALT) && key.code != KeyCode::Enter)
                 || (key.modifiers.contains(KeyModifiers::CONTROL)
                     && !matches!(key.code, KeyCode::Char('c' | 'z' | 'j') | KeyCode::Enter)))
        {
            return (false, None);
        }
        let held = band.held;
        if let Event::Key(key) = event {
            if matches!(key.code, KeyCode::PageUp | KeyCode::PageDown) {
                let scrollable = self
                    .question_input
                    .as_ref()
                    .is_some_and(|input| input.id == band.id && input.max_scroll > 0);
                if held || !scrollable {
                    return (false, None);
                }
                let input = self.question_input.as_mut().unwrap();
                input.scroll = if key.code == KeyCode::PageUp {
                    input.scroll.saturating_sub(input.page_rows)
                } else {
                    (input.scroll + input.page_rows).min(input.max_scroll)
                };
                return (true, None);
            }
        }
        if held {
            return (true, None);
        }
        let question = self.pending_question().unwrap().1.clone();
        if self
            .question_input
            .as_ref()
            .is_none_or(|input| input.id != question.id)
        {
            self.question_input = Some(QuestionInput::new(&question));
        }
        let input = self.question_input.as_mut().unwrap();
        if matches!(event, Event::Key(key) if key.code == KeyCode::Esc) {
            let dismiss = !input.submitting
                && matches!(event, Event::Key(key) if key.kind == crossterm::event::KeyEventKind::Press);
            return (
                true,
                dismiss.then(|| {
                    QuestionAction::Dismiss(DismissQuestion {
                        run_id: question.run_id.clone(),
                        question_id: question.id.clone(),
                    })
                }),
            );
        }
        let (_, answer) = input.event(&question, event);
        (true, answer.map(QuestionAction::Answer))
    }

    pub(in crate::tui) fn question_painted(&mut self, view: Option<QuestionViewport>) {
        if view.is_some_and(|view| view.max_scroll > 0) {
            if let Some((_, question)) = self.pending_question() {
                if self
                    .question_input
                    .as_ref()
                    .is_none_or(|input| input.id != question.id)
                {
                    self.question_input = Some(QuestionInput::new(question));
                }
            }
        }
        if let Some(input) = &mut self.question_input {
            input.max_scroll = view.map_or(0, |view| view.max_scroll);
            if let Some(view) = view {
                input.scroll = view.scroll;
                input.page_rows = view.page_rows.max(1);
            }
        }
    }

    pub(crate) fn question_submitting(
        &mut self,
        id: &str,
        submitting: bool,
        error: Option<&'static str>,
    ) {
        if let Some(input) = self
            .question_input
            .as_mut()
            .filter(|input| input.id == id && input.hold_until.is_none())
        {
            input.submitting = submitting;
            input.error = error;
        }
    }

    pub(crate) fn question_answered(&mut self, question: &PendingQuestion) -> anyhow::Result<()> {
        let Some((block, _)) = self.questions().find(|(_, current)| {
            current.id == question.id
                && current.run_id == question.run_id
                && current.chat_id == question.chat_id
                && current.tool_call_id == question.tool_call_id
                && current.status == QuestionStatus::Pending
        }) else {
            return Ok(());
        };
        let index = self.index[&block];
        let tool = self.blocks[index].tool.as_mut().unwrap();
        let mut presentation = tool.presentation().clone();
        presentation.question = Some(question.clone());
        tool.apply_presentation(&serde_json::to_string(&presentation)?)?;
        self.observe_question(question);
        self.refresh(index);
        Ok(())
    }
}

pub(crate) struct Band<'a> {
    id: &'a str,
    pub item: &'a Question,
    pub title: Option<&'a str>,
    pub step: usize,
    pub count: usize,
    pub option: usize,
    pub scroll: usize,
    pub selected: &'a [usize],
    pub checked: bool,
    pub answer: Option<Option<&'a Editor>>,
    pub held: bool,
    pub error: Option<&'static str>,
}

impl<'a> Band<'a> {
    fn new(
        question: &'a PendingQuestion,
        title: Option<&'a str>,
        input: Option<&'a QuestionInput>,
        held: bool,
    ) -> Option<Self> {
        let step = input.map_or(0, |input| input.current);
        let item = question.questions.get(step)?;
        let typing = input.map_or_else(|| types_text(item), |input| input.editing_other);
        Some(Self {
            id: &question.id,
            item,
            title,
            step,
            count: question.questions.len(),
            option: input.map_or(0, |input| input.option),
            scroll: input.map_or(0, |input| input.scroll),
            selected: input.map_or(&[], |input| input.draft.selected[step].as_slice()),
            checked: input.is_some_and(|input| input.draft.is_checked(step)),
            answer: typing.then(|| input.map(|input| &input.other[step])),
            held,
            error: input.and_then(|input| input.error),
        })
    }
}

pub(super) fn render(
    t: &Transcript,
    b: &Block,
    question: &PendingQuestion,
    title: Option<&str>,
) -> SourceLine {
    let (icon, lead, tone) = match question.status {
        QuestionStatus::Pending => ("◌", "Waiting for your answer", theme::ORANGE),
        QuestionStatus::Answered => ("✓", "Answered", theme::GREEN),
        QuestionStatus::Dismissed => ("×", "Dismissed", theme::MUTED),
        QuestionStatus::Cancelled => ("×", "Not answered, the run stopped", theme::MUTED),
    };
    let mut spans = vec![
        Span::styled(format!("{icon} "), style(tone, t.no_color)),
        Span::styled(lead, style(theme::MUTED, t.no_color)),
    ];
    if question.status != QuestionStatus::Pending {
        let detail = question.answers.as_ref().map(|answers| {
            answers
                .iter()
                .flatten()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join(" · ")
        });
        let detail = detail
            .as_deref()
            .or(title)
            .or_else(|| {
                question
                    .questions
                    .first()
                    .map(|item| item.question.as_str())
            })
            .unwrap_or_default();
        spans.push(Span::styled(
            format!(
                "  {}",
                display_text(&detail.split_whitespace().collect::<Vec<_>>().join(" "))
            ),
            style(theme::SECONDARY, t.no_color),
        ));
    }
    SourceLine {
        anchor: SourceAnchor {
            block: b.id.0,
            line: usize::MAX,
            byte: 0,
        },
        line: Line::from(spans),
        layout: SourceLayout::ToolHeader {
            trailing: Line::default(),
            gap: 2,
            inset: false,
        },
    }
}

#[cfg(test)]
mod tests;
