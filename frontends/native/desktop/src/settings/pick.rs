//! A searchable list in a dialog, like the mock's PickDialog: Add project and Add secret. It
//! always leads with search, since a machine can have hundreds of projects. Picking a row closes
//! the dialog; a row it already has stays in the list, greyed. The rows are a menu's rows: inset
//! from the dialog's edge with a rounded hover, and no chevron, since a pick opens nothing.

use super::{
    layout::{empty, row_text, search_box, section_title},
    modal,
};
use crate::{
    composer::input::{InputEvent, TextInput},
    icons,
    theme::{px, Theme},
};
use gpui::{
    div, prelude::*, ClickEvent, Context, Entity, EventEmitter, Focusable, Render, Subscription,
    Window,
};

/// One row to pick. `search` holds more words it is found by.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PickItem {
    pub(super) value: String,
    pub(super) label: String,
    pub(super) meta: String,
    pub(super) icon: Option<&'static str>,
    pub(super) search: String,
    pub(super) disabled: bool,
}

impl PickItem {
    pub(super) fn new(value: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            label: label.into(),
            meta: String::new(),
            icon: None,
            search: String::new(),
            disabled: false,
        }
    }

    pub(super) fn meta(mut self, meta: impl Into<String>) -> Self {
        self.meta = meta.into();
        self
    }

    pub(super) fn icon(mut self, icon: &'static str) -> Self {
        self.icon = Some(icon);
        self
    }

    pub(super) fn search(mut self, words: impl Into<String>) -> Self {
        self.search = words.into();
        self
    }

    pub(super) fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PickSection {
    pub(super) title: String,
    pub(super) items: Vec<PickItem>,
}

impl PickSection {
    pub(super) fn new(title: impl Into<String>, items: Vec<PickItem>) -> Self {
        Self {
            title: title.into(),
            items,
        }
    }
}

/// The sections the query finds, without empty ones. A row is found by its own words or its
/// section's ("acme" lists everything in Acme).
pub(super) fn found<'a>(
    sections: &'a [PickSection],
    query: &str,
) -> Vec<(&'a str, Vec<&'a PickItem>)> {
    let asked = query.trim().to_lowercase();
    sections
        .iter()
        .map(|section| {
            let items = section
                .items
                .iter()
                .filter(|item| {
                    asked.is_empty()
                        || [&item.label, &item.meta, &item.search, &section.title]
                            .iter()
                            .any(|words| words.to_lowercase().contains(&asked))
                })
                .collect::<Vec<_>>();
            (section.title.as_str(), items)
        })
        .filter(|(_, items)| !items.is_empty())
        .collect()
}

pub(super) enum PickEvent {
    Picked(String),
    Closed,
}

pub(super) struct PickDialog {
    title: String,
    /// Shown when there is nothing to pick at all.
    empty: String,
    sections: Vec<PickSection>,
    query: Entity<TextInput>,
    /// The row the arrow keys are on, counted over the rows that can be picked.
    highlight: usize,
    _changes: Subscription,
}

impl EventEmitter<PickEvent> for PickDialog {}

impl PickDialog {
    pub(super) fn new(
        title: impl Into<String>,
        placeholder: &'static str,
        empty: impl Into<String>,
        sections: Vec<PickSection>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let query = cx.new(|cx| TextInput::new(cx, placeholder, false, false).tab_stop());
        let changes = cx.subscribe(&query, |dialog: &mut Self, _, event: &InputEvent, cx| {
            match event {
                InputEvent::Changed => dialog.highlight = 0,
                InputEvent::Down => dialog.step(1, cx),
                InputEvent::Up => dialog.step(-1, cx),
                InputEvent::Submit => {
                    if let Some(value) = dialog.highlighted(cx) {
                        return dialog.pick(value, cx);
                    }
                }
            }
            cx.notify();
        });
        window.focus(&query.read(cx).focus_handle(cx));
        Self {
            title: title.into(),
            empty: empty.into(),
            sections,
            query,
            highlight: 0,
            _changes: changes,
        }
    }

    /// The rows that can be picked, in the order they show.
    fn pickable(&self, cx: &gpui::App) -> Vec<String> {
        found(&self.sections, self.query.read(cx).text())
            .into_iter()
            .flat_map(|(_, items)| items)
            .filter(|item| !item.disabled)
            .map(|item| item.value.clone())
            .collect()
    }

    fn highlighted(&self, cx: &gpui::App) -> Option<String> {
        let rows = self.pickable(cx);
        rows.get(self.highlight.min(rows.len().saturating_sub(1)))
            .cloned()
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let count = self.pickable(cx).len();
        if count == 0 {
            return;
        }
        let at = self.highlight.min(count - 1) as isize + by;
        self.highlight = at.rem_euclid(count as isize) as usize;
    }

    fn pick(&mut self, value: String, cx: &mut Context<Self>) {
        cx.emit(PickEvent::Picked(value));
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        cx.emit(PickEvent::Closed);
    }
}

impl Render for PickDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        let query = self.query.read(cx).text().to_owned();
        let shown = found(&self.sections, &query);
        // Section heads only when more than one section has rows.
        let headed = self
            .sections
            .iter()
            .filter(|section| !section.items.is_empty())
            .count()
            > 1;
        let highlighted = self.highlighted(cx);
        let mut body = div()
            .flex()
            .flex_col()
            .child(search_box(self.query.clone(), theme));
        if shown.is_empty() {
            let text = if query.trim().is_empty() {
                self.empty.as_str()
            } else {
                "Nothing matches"
            };
            body = body.child(empty(text, theme).mt(px(12.)));
        }
        let mut index = 0usize;
        for (title, items) in shown {
            let mut list = div().flex().flex_col().gap(px(2.)).mx(px(-10.));
            for item in items {
                let on = !item.disabled && highlighted.as_deref() == Some(item.value.as_str());
                let value = item.value.clone();
                let disabled = item.disabled;
                list = list.child(
                    div()
                        .id(("pick-row", index))
                        .min_h(px(48.))
                        .px(px(10.))
                        .py(px(6.))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(12.))
                        .rounded(px(8.))
                        .when(on, |s| s.bg(theme.hover))
                        .when(disabled, |s| s.opacity(0.5))
                        .when(!disabled, |s| {
                            s.cursor_pointer()
                                .hover(move |s| s.bg(theme.hover))
                                .on_click(cx.listener(move |dialog, _: &ClickEvent, _, cx| {
                                    dialog.pick(value.clone(), cx)
                                }))
                        })
                        .children(item.icon.map(|icon| {
                            div()
                                .w(px(20.))
                                .flex_none()
                                .flex()
                                .justify_center()
                                .child(icons::icon(icon, px(16.), theme.secondary))
                        }))
                        .child(row_text(item.label.clone(), item.meta.clone(), theme)),
                );
                index += 1;
            }
            let mut section = div().mt(px(12.)).flex().flex_col();
            if headed {
                section = section.child(section_title(title.to_owned(), theme).mb(px(6.)));
            }
            body = body.child(section.child(list));
        }
        modal::body_only(&self.title, body, theme, window, cx, Self::close)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_is_found_by_its_words_or_its_sections_and_empty_sections_go() {
        let sections = vec![
            PickSection::new(
                "Acme",
                vec![
                    PickItem::new("a", "DEPLOY_KEY").meta("SSH key"),
                    PickItem::new("b", "All of Acme").search("TOKEN"),
                ],
            ),
            PickSection::new("This machine", vec![PickItem::new("c", "GITHUB_TOKEN")]),
        ];
        let names = |query: &str| -> Vec<Vec<&str>> {
            found(&sections, query)
                .into_iter()
                .map(|(_, items)| items.into_iter().map(|item| item.value.as_str()).collect())
                .collect()
        };
        assert_eq!(names(""), [vec!["a", "b"], vec!["c"]]);
        assert_eq!(names("acme"), [vec!["a", "b"]]);
        assert_eq!(names("ssh"), [vec!["a"]]);
        assert_eq!(names("token"), [vec!["b"], vec!["c"]]);
        assert!(names("nothing").is_empty());
    }
}
