//! The hover and completion popups of the code area. Each sits where the text it is about is, in
//! the code area's own coordinates.

use super::EditorTab;
use crate::chat::markdown::{self, LinkOpener};
use crate::single_line::SingleLine;
use crate::theme::{px, Theme};
use gpui::{
    div, hsla, point, prelude::*, AnyElement, App, BoxShadow, ClickEvent, Context, Div,
    MouseButton, SharedString, Window,
};
use std::rc::Rc;

/// How many completion rows fit in the list at its largest.
const ROWS: usize = 8;

/// The gap between the anchor line and its popup.
const GAP: f32 = 2.;

fn fit(
    card: Div,
    geometry: super::text_area::Geometry,
    x: gpui::Pixels,
    line_top: gpui::Pixels,
    width: gpui::Pixels,
    wanted_height: gpui::Pixels,
) -> Option<Div> {
    let bounds = geometry.bounds;
    let width = width.min(bounds.size.width);
    let top = line_top - bounds.top();
    let gap = px(GAP);
    let below_top = (top + geometry.line_height + gap).max(gpui::px(0.));
    let below = bounds.size.height - below_top;
    let above = top - gap;
    let use_below = below >= wanted_height || below >= above;
    let height = wanted_height.min(if use_below { below } else { above });
    if height <= gpui::px(0.) || width <= gpui::px(0.) {
        return None;
    }
    let card = card
        .left((x - bounds.left()).clamp(gpui::px(0.), bounds.size.width - width))
        .w(width)
        .max_h(height);
    let card = if use_below {
        card.top(below_top)
    } else {
        card.bottom(bounds.size.height - above)
    };
    Some(card)
}

impl EditorTab {
    /// The hover text, right under the line it is about, or above that line when it does not fit
    /// below it.
    pub(super) fn hover_popup(&self, theme: Theme) -> Option<AnyElement> {
        let hover = self.active_language()?.hover.as_ref()?;
        let anchor = self.hover_anchor?;
        let geometry = self.geometry.get()?;
        let buffer = self.active_buffer()?;
        // The hovered line's edges from the top of the code area, as its text is painted.
        let line = buffer.position(hover.at).0;
        let first = buffer.view.top_line;
        if line < first || line >= first + geometry.rows {
            return None;
        }
        let line_top = geometry.bounds.top() + geometry.line_height * (line - first) as f32
            - geometry.line_height * buffer.view.top_fraction as f32;
        let card = fit(
            card(theme),
            geometry,
            anchor.x,
            line_top,
            px(440.),
            px(280.),
        )?;
        let body = hover.contents.join("\n\n");
        // The popup does not follow links, so they keep their text only.
        let no_links: LinkOpener = Rc::new(|_, _: &mut Window, _: &mut App| {});
        Some(
            card.id("editor-hover-popup")
                .overflow_y_scroll()
                .child(markdown::render(&body, theme, theme.text, no_links))
                .into_any_element(),
        )
    }

    /// The completion list, under the caret. A click on a row inserts that completion.
    pub(super) fn completion_popup(
        &self,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let completion = self.active_language()?.completion.as_ref()?;
        let caret = self.caret.get()?;
        let geometry = self.geometry.get()?;
        if caret.top() < geometry.bounds.top() || caret.top() >= geometry.bounds.bottom() {
            return None;
        }
        let row_height = px(22.);
        let wanted_height = row_height * completion.items.len().min(ROWS) as f32 + px(8.);
        let mut list = fit(
            card(theme),
            geometry,
            caret.left(),
            caret.top(),
            px(320.),
            wanted_height,
        )?
        .id("editor-completion-popup")
        .track_scroll(&self.completion_scroll)
        .py(px(4.))
        .overflow_y_scroll();
        for (index, item) in completion.items.iter().enumerate() {
            let selected = index == completion.selected;
            let row = div()
                .id(SharedString::from(format!("editor-completion-{index}")))
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .h(row_height)
                .px(px(8.))
                .cursor_pointer()
                .when(selected, |row| row.bg(theme.selected))
                .hover(move |style| style.bg(theme.hover))
                .child(div().min_w_0().single_line().child(item.label.clone()))
                .child(
                    div()
                        .min_w_0()
                        .single_line()
                        .text_size(px(11.))
                        .text_color(theme.muted)
                        .child(item.detail.clone().unwrap_or_default()),
                )
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.choose_completion(index, cx)
                }));
            list = list.child(row);
        }
        Some(list.into_any_element())
    }
}

/// A popup card: raised, bordered and shadowed, as the search card is.
fn card(theme: Theme) -> Div {
    div()
        .absolute()
        // A press on the popup is not a press on the text behind it.
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_move(|_, _, cx| cx.stop_propagation())
        .p(px(8.))
        .rounded(px(6.))
        .border_1()
        .border_color(theme.line)
        .bg(theme.raised)
        .text_size(px(12.))
        .text_color(theme.text)
        .shadow(vec![BoxShadow {
            color: hsla(0., 0., 0., 0.18),
            offset: point(px(0.), px(8.)),
            blur_radius: px(24.),
            spread_radius: px(0.),
        }])
}
