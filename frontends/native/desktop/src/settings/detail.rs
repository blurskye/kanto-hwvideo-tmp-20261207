//! One item of a settings list (a bot, a project, a hook...) opened as its own page. It draws
//! over the list below the header, and the header's breadcrumb leads back: the page's crumb,
//! Escape or the page's own Cancel closes it.

use super::catalog::Page;
use crate::theme::{px, Theme, TEXT_BASE, TEXT_SMALL};
use gpui::{
    div, prelude::*, AnyElement, Context, Div, ElementId, EventEmitter, SharedString, Stateful,
};

/// One open detail: the page it belongs to and its title in the breadcrumb.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Crumb {
    pub page: Page,
    pub label: SharedString,
}

/// What the trail asks a page to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrailEvent {
    /// A crumb above this detail was chosen: close the detail at `depth` (1 is the first).
    Close { page: Page, depth: usize },
    /// A detail was discarded to continue to another page.
    Navigate(Page),
}

/// The details open over the current page, outermost first. The settings header draws them.
#[derive(Default)]
pub struct Trail {
    crumbs: Vec<Crumb>,
    discard_destination: Option<Page>,
}

impl EventEmitter<TrailEvent> for Trail {}

impl Trail {
    pub fn crumbs(&self) -> &[Crumb] {
        &self.crumbs
    }

    /// The crumbs open over `page`.
    pub fn on(&self, page: Page) -> impl Iterator<Item = &Crumb> {
        self.crumbs.iter().filter(move |crumb| crumb.page == page)
    }

    /// Opens a detail one step deeper.
    pub fn open(&mut self, page: Page, label: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.crumbs.push(Crumb {
            page,
            label: label.into(),
        });
        cx.notify();
    }

    /// Renames the innermost detail, as its title changes.
    pub fn rename(&mut self, page: Page, label: impl Into<SharedString>, cx: &mut Context<Self>) {
        if let Some(crumb) = self.crumbs.iter_mut().rfind(|crumb| crumb.page == page) {
            crumb.label = label.into();
            cx.notify();
        }
    }

    pub(super) fn set_discard_destination(&mut self, page: Option<Page>) {
        self.discard_destination = page;
    }

    /// The innermost detail closed itself.
    pub fn close(&mut self, page: Page, cx: &mut Context<Self>) {
        self.discard_destination = None;
        if let Some(index) = self.crumbs.iter().rposition(|crumb| crumb.page == page) {
            self.crumbs.remove(index);
            cx.notify();
        }
    }

    pub(super) fn discard(&mut self, owner: Page, cx: &mut Context<Self>) {
        let destination = self.discard_destination.take();
        if self.crumbs.is_empty() {
            return;
        }
        self.close(owner, cx);
        if let Some(page) = destination {
            cx.emit(TrailEvent::Navigate(page));
        }
    }

    /// Keeps the first `depth` details on this page and asks the owners of the others to close.
    pub fn back_to(&mut self, page: Page, depth: usize, cx: &mut Context<Self>) -> bool {
        let open = self.on(page).count();
        if open <= depth {
            return false;
        }
        let mut remaining = open;
        self.crumbs.retain(|crumb| {
            if crumb.page != page {
                return true;
            }
            remaining -= 1;
            remaining >= open - depth
        });
        for depth in (depth + 1..=open).rev() {
            cx.emit(TrailEvent::Close { page, depth });
        }
        cx.notify();
        true
    }
}

/// The detail page: a scrolling column at the reading width, with an optional footer bar.
pub(crate) fn view(body: impl IntoElement, footer: Option<AnyElement>, theme: Theme) -> Div {
    let page = div().size_full().flex().flex_col().bg(theme.bg).child(
        div()
            .id("settings-detail-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .pt(px(20.))
            .px(px(28.))
            .pb(px(32.))
            .child(
                div()
                    .w_full()
                    .max_w(px(super::PAGE))
                    .mx_auto()
                    .flex()
                    .flex_col()
                    .gap(px(32.))
                    .child(body),
            ),
    );
    match footer {
        None => page,
        Some(footer) => page.child(
            div()
                .flex_none()
                .border_t_1()
                .border_color(theme.line)
                .py(px(10.))
                .px(px(28.))
                .child(
                    div()
                        .w_full()
                        .max_w(px(super::PAGE))
                        .mx_auto()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.))
                        .child(footer),
                ),
        ),
    }
}

/// The page's head: its face or icon, its name, then the Saved tick, its chips and its menu.
pub(crate) fn hero(lead: Option<AnyElement>, name: impl IntoElement, end: Vec<AnyElement>) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(14.))
        .min_h(px(48.))
        .children(lead.map(|lead| div().flex_none().child(lead)))
        .child(div().flex_1().min_w_0().child(name))
        .child(
            div()
                .flex_none()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.))
                .children(end),
        )
}

/// The hero's name, edited in place: plain text until hovered or focused.
pub(crate) fn hero_name(input: impl IntoElement, focused: bool, theme: Theme) -> Div {
    div()
        .h(px(30.))
        .ml(px(-6.))
        .px(px(6.))
        .flex()
        .items_center()
        .rounded(px(6.))
        .text_size(px(20.))
        .line_height(px(28.))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(theme.text)
        .border_1()
        .border_color(if focused {
            theme.line_strong
        } else {
            gpui::transparent_black()
        })
        .when(focused, |s| s.bg(theme.hover))
        .when(!focused, |s| s.hover(move |s| s.bg(theme.hover)))
        .child(input)
}

/// "Saved", shown for a moment after a change lands.
pub(crate) fn saved_tick(theme: Theme) -> Div {
    div()
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(4.))
        .text_size(px(TEXT_SMALL))
        .text_color(theme.muted)
        .child(crate::icons::icon(
            crate::icons::KIT_CHECK,
            px(13.),
            theme.muted,
        ))
        .child("Saved")
}

/// The tab row under the hero.
pub(crate) fn tabs(theme: Theme) -> Div {
    div()
        .flex()
        .flex_none()
        .gap(px(4.))
        .px(px(8.))
        .border_b_1()
        .border_color(theme.line)
}

/// One tab: the open one is underlined.
pub(crate) fn tab(id: impl Into<ElementId>, label: &str, on: bool, theme: Theme) -> Stateful<Div> {
    div()
        .id(id)
        .min_h(px(34.))
        .px(px(10.))
        .flex()
        .items_center()
        .border_b_2()
        .border_color(if on {
            theme.text
        } else {
            gpui::transparent_black()
        })
        .text_size(px(TEXT_BASE))
        .text_color(if on { theme.text } else { theme.muted })
        .cursor_pointer()
        .hover(move |s| s.text_color(theme.text))
        .child(label.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn crumbs_close_innermost_first_and_report_their_depth(cx: &mut gpui::TestAppContext) {
        let trail = cx.new(|_| Trail::default());
        let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = events.clone();
        cx.update(|cx| {
            cx.subscribe(&trail, move |_, event: &TrailEvent, _| {
                seen.borrow_mut().push(event.clone())
            })
            .detach()
        });
        trail.update(cx, |trail, cx| {
            trail.open(Page::Bots, "New bot", cx);
            trail.rename(Page::Bots, "Reviewer", cx);
            trail.open(Page::Bots, "Telegram", cx);
            assert_eq!(trail.on(Page::Bots).count(), 2);
            assert_eq!(trail.on(Page::General).count(), 0);
            trail.open(Page::Machines, "kanto", cx);
            assert!(trail.back_to(Page::Bots, 0, cx));
            assert!(!trail.back_to(Page::Bots, 0, cx));
            assert_eq!(trail.on(Page::Machines).count(), 1);
            trail.close(Page::Machines, cx);
            assert!(trail.crumbs().is_empty());
        });
        assert_eq!(
            *events.borrow(),
            [
                TrailEvent::Close {
                    page: Page::Bots,
                    depth: 2
                },
                TrailEvent::Close {
                    page: Page::Bots,
                    depth: 1
                },
            ]
        );
    }

    #[gpui::test]
    fn detail_page_renders_with_and_without_a_footer(cx: &mut gpui::TestAppContext) {
        struct Host(bool);
        impl gpui::Render for Host {
            fn render(
                &mut self,
                window: &mut gpui::Window,
                _: &mut Context<Self>,
            ) -> impl IntoElement {
                let theme = Theme::for_appearance(window.appearance());
                view(
                    div().child("Body"),
                    self.0.then(|| div().child("Save").into_any_element()),
                    theme,
                )
            }
        }
        for footer in [false, true] {
            let window = cx.add_window(|_, _| Host(footer));
            window
                .update(cx, |host, window, cx| {
                    let _ = host.render(window, cx);
                })
                .unwrap();
        }
    }
}
