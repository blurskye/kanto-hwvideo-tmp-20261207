//! Settings › Browser › Ad blocking: the level for every site, and the Filters page with
//! the lists, your own rules and the sites the address box's shield set apart. Every
//! change saves at once and drives AgentFox's engine; a refused one says why in a toast.
use super::BrowserPage;
use crate::{
    chat::browser::shield::{self, AdblockStore},
    composer::input::{InputEvent, TextInput},
    icons,
    settings::{
        catalog::Page,
        detail,
        layout::{self},
    },
    theme::{px, Theme},
};
use gpui::{
    div, prelude::*, AnyElement, ClickEvent, Context, Entity, Focusable, Subscription, Window,
};
use kanto_contracts::browser::{
    built_in_list, filter_list_error, BrowserAdblock, BrowserAdblockChange, BrowserBlocking,
};

pub(super) const FILTERS: &str = "Filters";

pub(super) struct Filters {
    adding: bool,
    /// A list being added waits for the runtime to download it.
    saving: bool,
    url: Entity<TextInput>,
    problem: Option<&'static str>,
    rules: Entity<TextInput>,
    _subscriptions: Vec<Subscription>,
}

/// "3 lists on".
pub(super) fn lists_meta(settings: &BrowserAdblock) -> String {
    match settings.lists_on() {
        1 => "1 list on".to_owned(),
        count => format!("{count} lists on"),
    }
}

impl BrowserPage {
    pub(super) fn adblock_change(&mut self, change: BrowserAdblockChange, cx: &mut Context<Self>) {
        let page = cx.entity().downgrade();
        shield::change(
            self.session.connection.clone(),
            change,
            cx,
            move |saved, cx| {
                page.update(cx, |page, cx| {
                    if saved {
                        page.show_saved(cx);
                    }
                    cx.notify();
                })
                .ok();
            },
        );
        cx.notify();
    }

    pub(super) fn open_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(settings) = AdblockStore::settings(cx).cloned() else {
            return;
        };
        let url = cx.new(|cx| {
            TextInput::new(cx, "https://example.com/list.txt", false, false)
                .faint_placeholder()
                .tab_stop()
        });
        let rules = cx.new(|cx| {
            let mut input = TextInput::new(cx, "||ads.example.com^", true, false)
                .faint_placeholder()
                .tab_stop();
            input.set_text(&settings.rules, cx);
            input
        });
        let rules_focus = rules.focus_handle(cx);
        let subscriptions = vec![
            cx.subscribe(
                &url,
                |page: &mut Self, _, event: &InputEvent, cx| match event {
                    InputEvent::Changed => {
                        if let Some(filters) = &mut page.filters {
                            filters.problem = None;
                            cx.notify();
                        }
                    }
                    InputEvent::Submit => page.add_list(cx),
                    _ => {}
                },
            ),
            // Your rules save when the field loses the keyboard, as in the mock.
            cx.on_blur(&rules_focus, window, |page, _, cx| page.save_rules(cx)),
        ];
        self.filters = Some(Filters {
            adding: false,
            saving: false,
            url,
            problem: None,
            rules,
            _subscriptions: subscriptions,
        });
        self.agent_menu = false;
        self.trail
            .update(cx, |trail, cx| trail.open(Page::Browser, FILTERS, cx));
        cx.notify();
    }

    /// Leaves the Filters page; typed rules save first.
    pub(super) fn close_filters(&mut self, cx: &mut Context<Self>) {
        self.save_rules(cx);
        if self.filters.take().is_some() {
            self.trail
                .update(cx, |trail, cx| trail.close(Page::Browser, cx));
        }
        cx.notify();
    }

    fn save_rules(&mut self, cx: &mut Context<Self>) {
        let Some(filters) = &self.filters else {
            return;
        };
        let rules = filters.rules.read(cx).text().to_owned();
        if AdblockStore::settings(cx).is_some_and(|settings| settings.rules != rules) {
            self.adblock_change(BrowserAdblockChange::Rules { rules }, cx);
        }
    }

    fn start_adding(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(filters) = &mut self.filters {
            filters.adding = true;
            filters.problem = None;
            window.focus(&filters.url.focus_handle(cx));
            cx.notify();
        }
    }

    /// Escape on the add-list form closes it.
    pub(super) fn cancel_adding(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(filters) = &mut self.filters else {
            return false;
        };
        if !filters.adding || filters.saving {
            return false;
        }
        filters.adding = false;
        filters.problem = None;
        filters.url.update(cx, |input, cx| input.set_text("", cx));
        cx.notify();
        true
    }

    fn add_list(&mut self, cx: &mut Context<Self>) {
        let Some(settings) = AdblockStore::settings(cx).cloned() else {
            return;
        };
        let Some(filters) = &mut self.filters else {
            return;
        };
        if filters.saving {
            return;
        }
        let url = filters.url.read(cx).text().trim().to_owned();
        filters.problem = filter_list_error(&url, &settings.lists);
        if filters.problem.is_some() {
            cx.notify();
            return;
        }
        filters.saving = true;
        let page = cx.entity().downgrade();
        shield::change(
            self.session.connection.clone(),
            BrowserAdblockChange::AddList { url },
            cx,
            move |saved, cx| {
                page.update(cx, |page, cx| {
                    if let Some(filters) = &mut page.filters {
                        filters.saving = false;
                    }
                    if saved {
                        page.cancel_adding(cx);
                        page.show_saved(cx);
                    }
                    cx.notify();
                })
                .ok();
            },
        );
        cx.notify();
    }

    /// The Ad blocking group on the Browser page.
    pub(super) fn adblock_card(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let settings = AdblockStore::settings(cx).cloned();
        let level = settings.as_ref().map(|settings| settings.level);
        let mut choices = layout::segments(theme);
        for (index, choice) in BrowserBlocking::ALL.into_iter().enumerate() {
            choices = choices.child(
                layout::segment(
                    ("browser-adblock-level", index),
                    choice.label(),
                    level == Some(choice),
                    theme,
                )
                .tooltip(crate::tooltip::text(choice.caption()))
                .when(level.is_none(), |button| {
                    button.cursor_default().opacity(0.5)
                })
                .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    if level.is_some_and(|level| level != choice) {
                        page.adblock_change(BrowserAdblockChange::Level { level: choice }, cx);
                    }
                })),
            );
        }
        let meta = settings.as_ref().map(lists_meta).unwrap_or_default();
        layout::card(theme)
            .child(
                layout::row(theme, false)
                    .child(layout::row_icon(icons::SHIELD, theme))
                    .child(layout::row_text("Block ads and trackers", "", theme))
                    .child(choices),
            )
            .child(
                layout::row(theme, true)
                    .id("browser-adblock-filters")
                    .when(settings.is_some(), |row| {
                        row.cursor_pointer()
                            .hover(move |row| row.bg(theme.hover))
                            .on_click(cx.listener(|page, _: &ClickEvent, window, cx| {
                                page.open_filters(window, cx)
                            }))
                    })
                    .child(layout::row_icon(icons::KIT_FILTER, theme))
                    .child(layout::row_text("Filters", meta, theme))
                    .child(layout::chevron(theme)),
            )
    }

    /// Filters: the lists, your rules and the sites set apart.
    pub(super) fn filters_page(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let (Some(filters), Some(settings)) = (&self.filters, AdblockStore::settings(cx).cloned())
        else {
            return div().into_any_element();
        };
        let lead = div()
            .size(px(40.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(10.))
            .bg(theme.raised)
            .child(icons::icon(icons::KIT_FILTER, px(20.), theme.secondary));
        let name = div()
            .flex()
            .flex_col()
            .child(
                div()
                    .text_size(px(20.))
                    .line_height(px(28.))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme.text)
                    .child(FILTERS),
            )
            .child(
                div()
                    .text_size(px(13.))
                    .line_height(px(20.))
                    .text_color(theme.muted)
                    .child("What the ad blocker hides"),
            );
        let mut end = Vec::new();
        if self.saved.is_some() {
            end.push(detail::saved_tick(theme).into_any_element());
        }
        let mut lists = layout::card(theme);
        let count = settings.lists.len();
        for (index, list) in settings.lists.iter().enumerate() {
            let built_in = built_in_list(&list.id);
            let meta = built_in.map_or(list.url.clone(), |built_in| built_in.blocks.to_owned());
            let (id, on) = (list.id.clone(), list.on);
            let remove_id = list.id.clone();
            lists = lists.child(
                layout::row(theme, index + 1 == count && filters.adding)
                    .child(layout::row_text(list.name.clone(), meta, theme))
                    .children(built_in.is_none().then(|| {
                        layout::remove_button(("browser-list-remove", index), theme).on_click(
                            cx.listener(move |page, _: &ClickEvent, _, cx| {
                                cx.stop_propagation();
                                page.adblock_change(
                                    BrowserAdblockChange::RemoveList {
                                        id: remove_id.clone(),
                                    },
                                    cx,
                                );
                            }),
                        )
                    }))
                    .child(layout::switch(("browser-list", index), on, theme).on_click(
                        cx.listener(move |page, _: &ClickEvent, _, cx| {
                            page.adblock_change(
                                BrowserAdblockChange::List {
                                    id: id.clone(),
                                    on: !on,
                                },
                                cx,
                            );
                        }),
                    )),
            );
        }
        if !filters.adding {
            lists = lists.child(
                layout::add_row("browser-list-add", "Add list", theme).on_click(
                    cx.listener(|page, _: &ClickEvent, window, cx| page.start_adding(window, cx)),
                ),
            );
        }
        let add_form = filters.adding.then(|| {
            let cancel = layout::ghost_button("browser-list-cancel", "Cancel", theme).on_click(
                cx.listener(|page, _: &ClickEvent, _, cx| {
                    page.cancel_adding(cx);
                }),
            );
            let add = layout::pending_content(
                "browser-list-add-pending",
                if filters.saving {
                    layout::primary_button_off("browser-list-add-confirm", "Add list", theme)
                        .into_any_element()
                } else {
                    layout::primary_button("browser-list-add-confirm", "Add list", theme)
                        .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.add_list(cx)))
                        .into_any_element()
                },
                filters.saving,
                theme.bg,
                theme,
            );
            div()
                .mt(px(12.))
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(layout::field_label("List address", theme))
                .child(layout::input_box(filters.url.clone(), theme).font_family(theme.mono))
                .children(
                    filters
                        .problem
                        .map(|problem| layout::alert(problem.into(), theme)),
                )
                .child(layout::footer().mt(px(6.)).child(cancel).child(add))
        });
        let rules = div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(layout::field_label("One rule per line", theme))
            .child(layout::tall_box(filters.rules.clone(), theme).font_family(theme.mono));
        let mut sites = layout::card(theme);
        if settings.sites.is_empty() {
            sites = sites.child(layout::empty(
                "Change a site with the shield in its address box",
                theme,
            ));
        }
        let site_count = settings.sites.len();
        for (index, (site, on)) in settings.sites.iter().enumerate() {
            let forget = site.clone();
            sites = sites.child(
                layout::row(theme, index + 1 == site_count)
                    .child(layout::row_icon(icons::KIT_GLOBE, theme))
                    .child(layout::row_text(
                        site.clone(),
                        if *on { "Blocking on" } else { "Blocking off" },
                        theme,
                    ))
                    .child(
                        layout::remove_button(("browser-site-forget", index), theme)
                            .tooltip(crate::tooltip::text("Back to the setting above"))
                            .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                                page.adblock_change(
                                    BrowserAdblockChange::ForgetSite {
                                        site: forget.clone(),
                                    },
                                    cx,
                                );
                            })),
                    ),
            );
        }
        let body = div()
            .flex()
            .flex_col()
            .gap(px(24.))
            .child(detail::hero(Some(lead.into_any_element()), name, end))
            .child(layout::group("Lists", lists).children(add_form))
            .child(layout::group("Your rules", rules))
            .child(layout::group("Sites", sites));
        detail::view(body, None, theme)
            .id("browser-filters")
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_filters_row_counts_the_lists_on() {
        let mut settings = BrowserAdblock::default();
        assert_eq!(lists_meta(&settings), "3 lists on");
        for id in ["easylist", "easyprivacy"] {
            settings
                .apply(&BrowserAdblockChange::List {
                    id: id.into(),
                    on: false,
                })
                .unwrap();
        }
        assert_eq!(lists_meta(&settings), "1 list on");
    }
}
