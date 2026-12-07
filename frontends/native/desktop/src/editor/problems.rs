//! The Problems list: the diagnostics of the open files. A click opens the file at the problem.

use super::{EditorTab, FileState};
use crate::theme::{px, Theme};
use gpui::{div, prelude::*, AnyElement, ClickEvent, Context};
use kanto_frontend_shared::editor::Selection;

/// The most problems the list shows. More are still counted.
const MAX_SHOWN: usize = 200;

/// One diagnostic of an open file.
pub struct Problem {
    /// The file's open number, which finds its tab.
    pub number: u64,
    pub path: String,
    /// Where the problem starts, as a byte offset in the file.
    pub start: usize,
    /// Line and column, both from 1. The column counts characters.
    pub line: usize,
    pub column: usize,
    /// The language server's severity: 1 is an error, 2 a warning, 3 information and 4 a hint.
    pub severity: Option<u8>,
    pub message: String,
}

impl EditorTab {
    pub(super) fn problem_count(&self) -> usize {
        self.files
            .iter()
            .enumerate()
            .filter(|(_, (_, state))| matches!(state, FileState::Ready(_)))
            .filter_map(|(index, _)| self.files.number(index))
            .filter_map(|number| self.languages.get(&number))
            .map(|language| language.diagnostics.len())
            .sum()
    }

    /// Every diagnostic of the open files, in path order and then by position.
    fn problems(&self) -> Vec<Problem> {
        let mut problems = Vec::new();
        for (index, (key, state)) in self.files.iter().enumerate() {
            let FileState::Ready(buffer) = state else {
                continue;
            };
            let Some(number) = self.files.number(index) else {
                continue;
            };
            let Some(language) = self.languages.get(&number) else {
                continue;
            };
            for diagnostic in &language.diagnostics {
                let start = diagnostic.range.start as usize;
                let (line, column) = buffer.position(start);
                problems.push(Problem {
                    number,
                    path: key.path.clone(),
                    start,
                    line: line + 1,
                    column: column + 1,
                    severity: diagnostic.severity,
                    message: diagnostic.message.clone(),
                });
            }
        }
        problems.sort_by(|a, b| (a.path.as_str(), a.start).cmp(&(b.path.as_str(), b.start)));
        problems
    }

    /// The Problems tab: a row per problem, or a line saying there are none.
    pub(super) fn problems_view(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let problems = self.problems();
        if problems.is_empty() {
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(12.))
                .text_color(theme.muted)
                .child("No problems in the open files.")
                .into_any_element();
        }
        let mut list = div().size_full().flex().flex_col().overflow_hidden();
        for (index, problem) in problems.into_iter().take(MAX_SHOWN).enumerate() {
            let number = problem.number;
            let start = problem.start;
            let color = match problem.severity {
                Some(1) | None => theme.danger,
                _ => theme.muted,
            };
            list = list.child(
                div()
                    .id(("editor-problem", index))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.))
                    .h(px(24.))
                    .px(px(12.))
                    .text_size(px(12.))
                    .cursor_pointer()
                    .hover(move |style| style.bg(theme.hover))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.go_to_problem(number, start, cx)
                    }))
                    .child(
                        div()
                            .flex_none()
                            .w(px(7.))
                            .h(px(7.))
                            .rounded(px(4.))
                            .bg(color),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .child(problem.message),
                    )
                    .child(div().flex_none().text_color(theme.muted).child(format!(
                        "{}:{}:{}",
                        problem.path, problem.line, problem.column
                    ))),
            );
        }
        list.into_any_element()
    }

    /// Shows the problem's file and puts the caret at the problem.
    fn go_to_problem(&mut self, number: u64, start: usize, cx: &mut Context<Self>) {
        let Some(index) = self.files.index_of(number) else {
            return;
        };
        self.activate_file(index, cx);
        self.apply(|buffer| buffer.select(vec![Selection::caret(start)]), cx);
    }
}
