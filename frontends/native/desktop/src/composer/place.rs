//! The project | access pill right after +, and its one panel. The pill looks like agent | model:
//! the project's name, a muted bar, the access level and a chevron, one button that takes the
//! hover fill and the selected fill while open. The panel is built like the model panel: the
//! projects on the left (search, the rows, Add project…) and an Access column on the right. A chat
//! that has messages keeps its project, so picking another one there opens a new chat in it.
use super::{
    access::{self, LEVELS},
    project::{project_label, ProjectChoice},
    runtime::{
        group_name, search_field, EFFORT_WIDTH, PANEL_HEIGHT, PANEL_WIDTH_WITH_EFFORT, RUNTIME_RISE,
    },
    Composer, ComposerEvent, Menu,
};
use crate::{
    dropdown::{self, Placement, MENU_ROW_RADIUS},
    icons,
    single_line::SingleLine,
    theme::{px, Theme, ROW, TEXT_BASE, TEXT_SMALL},
};
use gpui::{
    div, prelude::*, AnyElement, Bounds, ClickEvent, Context, Focusable, MouseDownEvent, Pixels,
    SharedString, Window,
};
use kanto_contracts::{projects::ProjectTarget, runs::access::AccessScope};
use std::cell::Cell;

/// The pill's height, as the agent | model pill's.
const HEIGHT: f32 = 30.;
/// The gap between the pill and the panel above it.
const GAP: f32 = 6.;
/// Room the panel keeps from the window's right edge and top.
const EDGE: f32 = 12.;
/// The project's name ends in "…" past this width.
pub(super) const PROJECT_LABEL_MAX: f32 = 160.;
/// While a run is going the access levels wait.
pub(super) const ACCESS_WAITS: &str = "Available when this run finishes";

/// The pill's width: 10px in at each side, a 5px gap between its parts and a 12px chevron. With
/// its names (the project's stops at 160px), or with the folder and the shield standing in for
/// them in a narrow toolbar. `bar` is the separator's width.
pub(super) fn place_width(bar: Pixels, labels: Option<(Pixels, Pixels)>) -> Pixels {
    let (project, level) = labels.map_or((px(14.), px(14.)), |(project, level)| {
        (project.min(px(PROJECT_LABEL_MAX)), level)
    });
    px(10. + 5. + 12. + 10.) + project + px(5. + 5.) + bar + level
}

/// The panel's size: 568 by 392 (the projects and the Access column), less when the window has
/// no room to the right of the pill or above it.
pub(super) fn place_panel_size(
    pill: Option<Bounds<Pixels>>,
    viewport: gpui::Size<Pixels>,
) -> (Pixels, Pixels) {
    let (left, top) = pill.map_or((px(0.), viewport.height), |pill| (pill.left(), pill.top()));
    (
        (viewport.width - left - px(EDGE))
            .max(px(0.))
            .min(px(PANEL_WIDTH_WITH_EFFORT)),
        (top - px(GAP + EDGE)).max(px(0.)).min(px(PANEL_HEIGHT)),
    )
}

/// What picking a project row does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PlacePick {
    /// The chat's own project: the panel closes.
    Close,
    /// A chat with messages keeps its project: the pick opens a new chat in it.
    NewChat,
    /// A new chat moves into the project.
    Select,
    /// The project can't change now (a run, attachments): nothing happens.
    Wait,
}

pub(super) fn place_pick(current: bool, started: bool, locked: bool) -> PlacePick {
    if current {
        PlacePick::Close
    } else if started {
        PlacePick::NewChat
    } else if locked {
        PlacePick::Wait
    } else {
        PlacePick::Select
    }
}

impl Composer {
    /// The pill, and while it is open, the panel above it anchored to its left edge.
    pub(super) fn place_control(
        &self,
        icons_only: bool,
        theme: Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pill = self.place_pill(icons_only, theme, cx);
        let motion = self.menu_motion(|menu| menu == Menu::Project, RUNTIME_RISE);
        let menu = motion.map(|_| self.place_panel(theme, window, cx));
        // The backdrop takes presses on the pill too: a press there closes the panel.
        dropdown::floating_with(
            pill,
            menu,
            motion,
            Placement::Above { end: false },
            px(GAP),
            cx.listener(|this, _: &MouseDownEvent, window, cx| this.close_menu(window, cx)),
        )
    }

    pub(super) fn place_pill(
        &self,
        icons_only: bool,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> crate::motion::Feedback {
        let open = self.menu == Some(Menu::Project);
        let (fill, hover) = if open {
            (theme.selected, theme.selected)
        } else {
            (theme.raised, theme.hover)
        };
        let level = access::pill_label(self.state.access);
        let project = project_label(self.state.project.as_deref()).to_owned();
        crate::motion::feedback(
            div()
                .id("composer-place")
                .debug_selector(|| "composer-place".into()),
            fill,
            hover,
            hover,
            theme.motion,
        )
        .focus_outline(theme.accent)
        .focus_outline_style(2., -2., 15.)
        .relative()
        .flex()
        .flex_row()
        .flex_none()
        .items_center()
        .gap(px(5.))
        .h(px(HEIGHT))
        .px(px(10.))
        .rounded_full()
        .text_size(px(TEXT_BASE))
        .line_height(px(18.))
        .text_color(theme.text)
        .whitespace_nowrap()
        .cursor_pointer()
        .tooltip(crate::tooltip::text("Project and access"))
        .child(dropdown::measure(self.place_bounds.clone()))
        .when(icons_only, |pill| {
            pill.child(icons::icon(icons::FOLDER, px(14.), theme.muted))
        })
        .when(!icons_only, |pill| {
            pill.child(
                div()
                    .flex_none()
                    .max_w(px(PROJECT_LABEL_MAX))
                    .single_line()
                    .child(project),
            )
        })
        .child(div().flex_none().text_color(theme.muted).child("|"))
        .when(icons_only, |pill| {
            pill.child(icons::icon(icons::SHIELD, px(14.), theme.muted))
        })
        .when(!icons_only, |pill| {
            pill.child(div().flex_none().child(level))
        })
        .child(icons::icon(icons::CHEVRON_DOWN, px(12.), theme.muted))
        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
            if this.menu == Some(Menu::Project) {
                this.close_menu(window, cx);
            } else {
                this.open_place(window, cx);
            }
        }))
    }

    fn place_panel(&self, theme: Theme, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let (width, height) = place_panel_size(self.place_bounds.get(), window.viewport_size());
        dropdown::surface(theme)
            .id("place-panel")
            .debug_selector(|| "place-panel".into())
            .p_0()
            .w(width)
            .h(height)
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_1()
                    .min_h_0()
                    .child(self.project_column(theme, cx))
                    .child(self.access_column(theme, cx)),
            )
            .into_any_element()
    }

    /// The left column: search, "Project", the rows, and Add project… under a divider.
    fn project_column(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let mut column = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .p(px(4.))
            .child(search_field(&self.search, theme))
            .child(group_name("Project".to_owned(), theme));
        if self.state.project_load_failed {
            column = column.child(
                dropdown::row("project-load-retry", theme)
                    .child("Couldn't load the chat. Retry")
                    .on_click(cx.listener(|_, _: &ClickEvent, _, cx| {
                        cx.emit(ComposerEvent::ProjectsOpened);
                    })),
            );
        } else if self.state.project_loading {
            column = column.child(crate::motion::loading("Loading chat", theme));
        } else if self.state.projects_failed {
            column = column.child(
                dropdown::row("project-retry", theme)
                    .child("Couldn't load projects. Retry")
                    .on_click(cx.listener(|_, _: &ClickEvent, _, cx| {
                        cx.emit(ComposerEvent::ProjectsOpened);
                    })),
            );
        }
        let locked = !self.state.started && self.state.project_locked;
        let reason = if !locked {
            None
        } else if self.state.busy {
            Some("Stop the chat first")
        } else if !self.state.attachments.is_empty() {
            Some("Remove attachments first")
        } else {
            None
        };
        let choices = self.project_choices(cx);
        let count = choices.len();
        let mut rows = div()
            .id("project-results")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.project_scroll);
        for (index, choice) in choices.into_iter().enumerate() {
            let current = self.is_current_project(&choice);
            let tooltip = reason
                .or_else(|| (self.state.started && !current).then_some("Opens a new chat here"));
            let ProjectChoice {
                name, hint, target, ..
            } = choice;
            rows = rows.child(
                place_row(
                    SharedString::from(format!("project-choice-{index}")),
                    index == self.highlighted,
                    locked,
                    theme,
                )
                .when_some(tooltip, |row, tooltip| {
                    row.tooltip(crate::tooltip::text(tooltip))
                })
                .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    if *hovered {
                        this.highlight(index, cx);
                    }
                }))
                .child(div().flex_1().min_w_0().single_line().child(name))
                .children(hint.map(|path| {
                    div()
                        .flex_none()
                        .max_w(gpui::relative(0.55))
                        .single_line()
                        .text_size(px(TEXT_SMALL))
                        .text_color(theme.muted)
                        .child(path)
                }))
                .child(check_slot(current, theme))
                .when(!locked, |row| {
                    row.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.pick_place(target.clone(), current, cx);
                    }))
                }),
            );
        }
        if count == 0 && !self.state.project_loading {
            rows = rows.child(
                div()
                    .px(px(8.))
                    .py(px(6.))
                    .text_size(px(13.))
                    .text_color(theme.muted)
                    .child("No results found."),
            );
        }
        let add = place_row("place-add".into(), self.highlighted == count, false, theme)
            .mt(px(4.))
            .border_t_1()
            .border_color(theme.line)
            .rounded_t(px(0.))
            .text_color(theme.secondary)
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                if *hovered {
                    this.highlight(count, cx);
                }
            }))
            .child(icons::icon(icons::PLUS, px(13.), theme.muted))
            .child(div().flex_1().min_w_0().single_line().child("Add project…"))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.add_project(cx)));
        column.child(rows).child(add)
    }

    /// The right column: a head saying Access, then the levels with their scope as a tooltip.
    fn access_column(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let waits = self.state.busy;
        let mut rows = div()
            .id("place-access-levels")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll();
        for scope in LEVELS {
            let chosen = self.state.access == scope;
            rows = rows.child(
                place_row(
                    SharedString::from(format!("access-{}", scope.as_str())),
                    false,
                    waits,
                    theme,
                )
                .tooltip(crate::tooltip::text(if waits {
                    ACCESS_WAITS
                } else {
                    access::hint(scope)
                }))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .single_line()
                        .child(access::access_label(scope)),
                )
                .child(check_slot(chosen, theme))
                .when(!waits, |row| {
                    row.on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.pick_access(scope, window, cx)
                    }))
                }),
            );
        }
        div()
            .debug_selector(|| "place-access".into())
            .flex()
            .flex_col()
            .flex_none()
            .w(px(EFFORT_WIDTH))
            .min_h_0()
            .p(px(4.))
            .border_l_1()
            .border_color(theme.line)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(px(32.))
                    .mb(px(4.))
                    .px(px(8.))
                    .text_size(px(TEXT_SMALL))
                    .text_color(theme.secondary)
                    .child("Access"),
            )
            .child(rows)
    }

    /// Opens the panel with the search cleared and focused and the chat's project highlighted.
    pub fn open_place(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = Some(Menu::Project);
        self.reset_highlight();
        self.highlighted = self
            .project_choices(cx)
            .iter()
            .position(|choice| self.is_current_project(choice))
            .unwrap_or(0);
        self.project_scroll.scroll_to_item(self.highlighted);
        self.search.update(cx, |search, cx| {
            search.set_text("", cx);
            search.set_placeholder("Search projects…", cx);
        });
        window.focus(&self.search.read(cx).focus_handle(cx));
        cx.emit(ComposerEvent::ProjectsOpened);
        cx.notify();
    }

    /// A project row: the chat's own closes the panel; in a chat with messages another opens a
    /// new chat there (Chat a plain one); in a new chat the chat moves into it.
    pub(super) fn pick_place(
        &mut self,
        target: ProjectTarget,
        current: bool,
        cx: &mut Context<Self>,
    ) {
        let locked = self.state.project_locked;
        match place_pick(current, self.state.started, locked) {
            PlacePick::Close => self.close_place(cx),
            PlacePick::NewChat => {
                self.close_place(cx);
                cx.emit(ComposerEvent::NewChatIn(target));
            }
            PlacePick::Select => {
                // The panel closes once the chat has moved (project_selected).
                cx.emit(ComposerEvent::Project(target));
                cx.notify();
            }
            PlacePick::Wait => {}
        }
    }

    pub(super) fn add_project(&mut self, cx: &mut Context<Self>) {
        self.close_place(cx);
        cx.emit(ComposerEvent::AddProject);
    }

    /// Closes the panel from a pick; the text takes the focus back on the next render.
    fn close_place(&mut self, cx: &mut Context<Self>) {
        self.menu = None;
        self.focus_input = true;
        cx.notify();
    }

    fn pick_access(&mut self, scope: AccessScope, window: &mut Window, cx: &mut Context<Self>) {
        if self.state.busy {
            return;
        }
        self.state.access = scope;
        cx.emit(ComposerEvent::Access(scope));
        self.close_menu(window, cx);
    }
}

/// One row of the panel, as the model panel's: the hover fill on the row under the pointer or
/// the keyboard, none on a row that can't be picked, which is dimmed.
fn place_row(
    id: SharedString,
    highlighted: bool,
    disabled: bool,
    theme: Theme,
) -> crate::motion::Feedback {
    let clear = gpui::transparent_black();
    let (normal, hover) = match (disabled, highlighted) {
        (true, _) => (clear, clear),
        (false, true) => (theme.hover, theme.hover),
        (false, false) => (clear, theme.hover),
    };
    crate::motion::feedback(div().id(id), normal, hover, hover, theme.motion)
        .foreground(theme.text, theme.text, theme.text)
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.))
        .min_h(px(ROW))
        .px(px(8.))
        .py(px(5.))
        .rounded(px(MENU_ROW_RADIUS))
        .text_size(px(13.))
        .line_height(px(18.))
        .text_color(theme.text)
        .when(disabled, |row| row.opacity(0.5).cursor_default())
        .when(!disabled, |row| row.cursor_pointer())
}

/// The 16px slot at a row's end with the check on the chosen row.
fn check_slot(chosen: bool, theme: Theme) -> impl IntoElement {
    div()
        .flex_none()
        .w(px(16.))
        .flex()
        .justify_center()
        .when(chosen, |slot| {
            slot.child(icons::icon(icons::CHECK, px(13.), theme.secondary))
        })
}

/// The room above a trigger for a menu that opens upward from it, at most 480px.
pub(super) fn room_above(cell: &Cell<Option<Bounds<Pixels>>>, gap: f32) -> Pixels {
    cell.get().map_or(px(480.), |bounds| {
        (bounds.top() - px(gap * 2.)).clamp(px(0.), px(480.))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::composer::ComposerState;
    use gpui::{point, size, TestAppContext};

    #[test]
    fn the_pill_keeps_its_names_and_a_narrow_one_shows_folder_and_shield() {
        let bar = px(4.);
        assert_eq!(place_width(bar, None), px(47. + 14. + 4. + 14.));
        assert_eq!(
            place_width(bar, Some((px(80.), px(100.)))),
            px(47. + 80. + 4. + 100.)
        );
        // The project's name stops at 160px.
        assert_eq!(
            place_width(bar, Some((px(400.), px(100.)))),
            px(47. + PROJECT_LABEL_MAX + 4. + 100.)
        );
    }

    #[test]
    fn the_panel_is_568_by_392_unless_the_window_has_less_room() {
        let window = size(px(1400.), px(900.));
        let pill = Bounds::new(point(px(200.), px(700.)), size(px(200.), px(30.)));
        assert_eq!(place_panel_size(Some(pill), window), (px(568.), px(392.)));
        let low = Bounds::new(point(px(200.), px(300.)), size(px(200.), px(30.)));
        assert_eq!(place_panel_size(Some(low), window).1, px(300. - 18.));
        let narrow = size(px(600.), px(900.));
        assert_eq!(
            place_panel_size(Some(pill), narrow).0,
            px(600. - 200. - 12.)
        );
    }

    #[test]
    fn a_started_chat_opens_a_new_chat_instead_of_moving() {
        assert_eq!(place_pick(true, true, false), PlacePick::Close);
        assert_eq!(place_pick(true, false, true), PlacePick::Close);
        assert_eq!(place_pick(false, true, false), PlacePick::NewChat);
        // A started chat's run never blocks opening another chat.
        assert_eq!(place_pick(false, true, true), PlacePick::NewChat);
        assert_eq!(place_pick(false, false, false), PlacePick::Select);
        assert_eq!(place_pick(false, false, true), PlacePick::Wait);
    }

    #[test]
    fn a_chat_without_a_project_is_chat() {
        assert_eq!(project_label(None), "Chat");
        assert_eq!(project_label(Some("Research lab")), "Research lab");
    }

    #[test]
    fn menus_above_a_trigger_get_the_room_over_it() {
        let cell = Cell::new(None);
        assert_eq!(room_above(&cell, 5.), px(480.));
        cell.set(Some(Bounds::new(
            point(px(0.), px(300.)),
            size(px(10.), px(30.)),
        )));
        assert_eq!(room_above(&cell, 5.), px(290.));
    }

    #[gpui::test]
    fn the_pill_is_one_button_filled_while_open(cx: &mut TestAppContext) {
        use gpui::AppContext;
        let composer = cx.new(Composer::new);
        composer.update(cx, |composer, cx| {
            let theme = Theme::dark();
            let pill = composer.place_pill(false, theme, cx);
            assert_eq!(pill.background_target(false, false, false), theme.raised);
            assert_eq!(pill.background_target(true, false, false), theme.hover);
            composer.menu = Some(Menu::Project);
            let pill = composer.place_pill(false, theme, cx);
            assert_eq!(pill.background_target(false, false, false), theme.selected);
            assert_eq!(pill.background_target(true, false, false), theme.selected);
        });
    }

    #[gpui::test]
    fn the_pill_sits_after_plus_and_opens_projects_and_access(cx: &mut TestAppContext) {
        let (composer, cx) = cx.add_window_view(|_, cx| Composer::new(cx));
        composer.update(cx, |composer, cx| {
            composer.set_state(
                ComposerState {
                    checkout: true,
                    ..Default::default()
                },
                cx,
            )
        });
        cx.run_until_parked();
        let card = cx.debug_bounds("composer-card").expect("the card is drawn");
        let pill = cx
            .debug_bounds("composer-place")
            .expect("the pill is drawn");
        let runtime = cx
            .debug_bounds("composer-runtime")
            .expect("the runtime pill is drawn");
        assert!(pill.bottom() <= card.bottom());
        assert_eq!(pill.size.height, px(HEIGHT));
        assert!(pill.right() <= runtime.left());
        assert!(cx.debug_bounds("place-panel").is_none());
        // A chat with messages still gets the whole panel.
        composer.update_in(cx, |composer, window, cx| {
            composer.set_state(
                ComposerState {
                    project: Some("kanto".into()),
                    started: true,
                    ..Default::default()
                },
                cx,
            );
            composer.open_place(window, cx);
            assert_eq!(composer.menu, Some(Menu::Project));
        });
        cx.run_until_parked();
        let panel = cx.debug_bounds("place-panel").expect("the panel is drawn");
        let access = cx
            .debug_bounds("place-access")
            .expect("the access column is drawn");
        assert!(panel.bottom() <= pill.top());
        // Anchored to the pill's left edge.
        assert!(panel.left() >= pill.left() - px(1.) && panel.left() <= pill.left() + px(1.));
        assert_eq!(access.size.width, px(EFFORT_WIDTH));
        assert!(access.right() <= panel.right());
    }

    #[gpui::test]
    fn access_waits_while_a_run_goes(cx: &mut TestAppContext) {
        let (composer, cx) = cx.add_window_view(|_, cx| Composer::new(cx));
        composer.update_in(cx, |composer, window, cx| {
            composer.set_state(
                ComposerState {
                    busy: true,
                    access: AccessScope::ReadOnly,
                    ..Default::default()
                },
                cx,
            );
            composer.open_place(window, cx);
            composer.pick_access(AccessScope::FullAccess, window, cx);
            assert_eq!(composer.state.access, AccessScope::ReadOnly);
            assert_eq!(composer.menu, Some(Menu::Project));
        });
    }

    #[gpui::test]
    fn chat_names_its_access_like_any_project(cx: &mut TestAppContext) {
        use gpui::VisualTestContext;
        let (composer, cx) = cx.add_window_view(|_, cx| Composer::new(cx));
        let width = |access: AccessScope, project: Option<&str>, cx: &mut VisualTestContext| {
            composer.update(cx, |composer, cx| {
                composer.set_state(
                    ComposerState {
                        checkout: true,
                        access,
                        project: project.map(str::to_owned),
                        ..Default::default()
                    },
                    cx,
                )
            });
            cx.run_until_parked();
            cx.debug_bounds("composer-place")
                .expect("the pill is drawn")
                .size
                .width
        };
        let chat = width(AccessScope::WorkspaceWrite, None, cx);
        let full = width(AccessScope::FullAccess, None, cx);
        let project = width(AccessScope::WorkspaceWrite, Some("Chat"), cx);
        // "Chat | Write" like any project, then "Chat | Full access".
        assert!(chat < full);
        assert_eq!(chat, project);
    }

    #[gpui::test]
    fn chat_comes_first_with_its_temp_folder(cx: &mut TestAppContext) {
        use gpui::AppContext;
        let composer = cx.new(Composer::new);
        composer.update(cx, |composer, cx| {
            composer.set_state(
                ComposerState {
                    scratch: Some("/tmp/kanto".into()),
                    ..Default::default()
                },
                cx,
            );
            let choices = composer.project_choices(cx);
            assert_eq!(choices[0].name, "Chat");
            assert_eq!(choices[0].hint.as_deref(), Some("/tmp/kanto"));
            assert_eq!(choices[0].target, ProjectTarget::Default);
            assert!(composer.is_current_project(&choices[0]));
        });
    }

    #[gpui::test]
    fn a_bot_chat_has_no_pill(cx: &mut TestAppContext) {
        let (composer, cx) = cx.add_window_view(|_, cx| Composer::new(cx));
        composer.update(cx, |composer, cx| {
            composer.set_state(
                ComposerState {
                    messenger: true,
                    ..Default::default()
                },
                cx,
            )
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("composer-place").is_none());
    }
}
