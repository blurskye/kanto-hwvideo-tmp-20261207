//! The branch chip under a new chat's card: the branch the chat works on, and "· own worktree"
//! when the chat has a linked worktree that keeps its edits on their own branch. Its menu picks
//! the main checkout or a worktree, even when the selected worktree's branch is unknown. Typing an
//! unused branch name offers a new worktree on that branch.
use super::{place::room_above, Composer, ComposerEvent, Menu};
use crate::{
    dropdown::{self, Placement},
    icons,
    single_line::SingleLine,
    theme::{px, Theme, RADIUS, TEXT_SMALL},
};
use gpui::{
    div, prelude::*, AnyElement, App, ClickEvent, Context, Focusable, MouseDownEvent, SharedString,
    Window,
};

/// The gap between the branch chip and its menu above it.
const MENU_GAP: f32 = 5.;

/// The branch chip: plain, hovered, or selected with an accent outline.
fn chip(id: &'static str, open: bool, theme: Theme) -> crate::motion::Feedback {
    crate::motion::feedback(
        div().id(id).debug_selector(move || id.into()),
        if open {
            theme.selected
        } else {
            gpui::transparent_black()
        },
        if open { theme.selected } else { theme.hover },
        if open { theme.selected } else { theme.hover },
        theme.motion,
    )
    .border_1()
    .border_color(if open {
        theme.accent
    } else {
        gpui::transparent_black()
    })
    .foreground(
        if open { theme.text } else { theme.secondary },
        theme.text,
        theme.text,
    )
    .relative()
    .flex()
    .items_center()
    .gap(px(6.))
    .min_w(px(0.))
    .max_w_full()
    .h(px(24.))
    .px(px(6.))
    .rounded(px(RADIUS))
    .text_size(px(TEXT_SMALL))
    .line_height(px(16.))
    .whitespace_nowrap()
    .cursor_pointer()
}

/// The row that works in the project folder itself.
const MAIN_CHECKOUT: &str = "Main checkout";

/// One row of the worktree list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum WorktreeRow {
    Main,
    Linked {
        path: String,
        branch: Option<String>,
    },
    New(String),
}

/// The name shown for a worktree path: its last folder.
fn worktree_label(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

impl Composer {
    pub(crate) fn worktree_picker_open(&self) -> bool {
        self.menu == Some(Menu::Worktree)
    }

    pub fn choose_worktree(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.state.worktree_ready {
            return;
        }
        self.menu = Some(Menu::Worktree);
        self.reset_highlight();
        self.search.update(cx, |search, cx| {
            search.set_text("", cx);
            search.set_placeholder("Search branches and worktrees", cx);
        });
        window.focus(&self.search.read(cx).focus_handle(cx));
        cx.emit(ComposerEvent::WorktreesOpened);
        cx.notify();
    }

    /// The checkout chip uses the saved path when the worktree's branch isn't known.
    pub(super) fn worktree_control(
        &self,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let label = self
            .state
            .branch
            .as_deref()
            .or(self.state.worktree.as_deref())?
            .to_owned();
        let open = self.menu == Some(Menu::Worktree);
        let ready = self.state.worktree_ready;
        let own = self.state.worktree.is_some();
        let trigger = chip("composer-worktree", open, theme)
            .child(dropdown::measure(self.worktree_bounds.clone()))
            .when(ready, |trigger| trigger.focus_hover())
            .when(!ready, |trigger| trigger.cursor_default())
            .child(icons::icon(
                if own { icons::FORK } else { icons::BRANCH },
                px(13.),
                theme.muted,
            ))
            .child(div().min_w(px(0.)).single_line().child(label))
            .when(own, |trigger| {
                trigger.child(
                    div()
                        .flex_none()
                        .text_color(theme.muted)
                        .child("· own worktree"),
                )
            })
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                if this.menu == Some(Menu::Worktree) {
                    this.close_menu(window, cx);
                } else {
                    this.choose_worktree(window, cx);
                }
            }));
        let motion = self.menu_motion(|menu| menu == Menu::Worktree, crate::motion::POP_RISE);
        let menu = motion.map(|_| {
            let panel = dropdown::surface(theme)
                .w(px(360.))
                .max_h(room_above(&self.worktree_bounds, MENU_GAP))
                .child(dropdown::search(self.search.clone(), theme))
                .child(dropdown::section("Worktrees", theme));
            let mut results = div()
                .id("worktree-results")
                .flex()
                .flex_col()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&self.worktree_scroll);
            for (index, row) in self.worktree_rows(cx).into_iter().enumerate() {
                let (glyph, label, hint): (&str, String, Option<SharedString>) = match &row {
                    WorktreeRow::Main => (
                        icons::FOLDER,
                        MAIN_CHECKOUT.to_owned(),
                        Some(
                            crate::git_picker::checkout_line("Project folder", self.changed(None))
                                .into(),
                        ),
                    ),
                    WorktreeRow::Linked { path, branch } => (
                        icons::FORK,
                        worktree_label(path).to_owned(),
                        branch.as_deref().map(|branch| {
                            crate::git_picker::checkout_line(branch, self.changed(Some(path)))
                                .into()
                        }),
                    ),
                    WorktreeRow::New(branch) => {
                        (icons::PLUS, format!("New worktree “{branch}”"), None)
                    }
                };
                let selected = match &row {
                    WorktreeRow::Main => self.state.worktree.is_none(),
                    WorktreeRow::Linked { path, .. } => self.state.worktree.as_ref() == Some(path),
                    WorktreeRow::New(_) => false,
                };
                results = results.child(
                    dropdown::row(
                        SharedString::from(format!("worktree-choice-{index}")),
                        theme,
                    )
                    .when(index == self.highlighted, |line| line.bg(theme.hover))
                    .child(dropdown::row_icon(glyph, theme))
                    .child(dropdown::label(label, hint, theme))
                    .when(selected, |line| line.child(dropdown::row_check(theme)))
                    .on_click(cx.listener(
                        move |this, _: &ClickEvent, window, cx| {
                            this.close_menu(window, cx);
                            this.emit_worktree(row.clone(), cx);
                        },
                    )),
                );
            }
            panel.child(results).into_any_element()
        });
        Some(dropdown::floating_with(
            trigger,
            menu,
            motion,
            Placement::Above { end: true },
            px(MENU_GAP),
            cx.listener(|this, _: &MouseDownEvent, window, cx| this.close_menu(window, cx)),
        ))
    }

    /// The main checkout, the worktrees that match the search, and a new worktree named by it.
    pub(super) fn worktree_rows(&self, cx: &App) -> Vec<WorktreeRow> {
        let typed = self.search.read(cx).text().trim().to_owned();
        let query = typed.to_lowercase();
        let mut rows = Vec::new();
        if MAIN_CHECKOUT.to_lowercase().contains(&query) || "project folder".contains(&query) {
            rows.push(WorktreeRow::Main);
        }
        let mut saved_is_listed = false;
        let mut taken = false;
        for tree in self
            .state
            .worktrees
            .iter()
            .flatten()
            .filter(|tree| !tree.main)
        {
            saved_is_listed |= self.state.worktree.as_ref() == Some(&tree.id);
            taken |= tree.label == typed;
            if query.is_empty()
                || tree.id.to_lowercase().contains(&query)
                || tree.label.to_lowercase().contains(&query)
            {
                rows.push(WorktreeRow::Linked {
                    path: tree.id.clone(),
                    branch: Some(tree.label.clone()),
                });
            }
        }
        // A saved worktree that isn't listed yet still shows.
        if let Some(saved) = &self.state.worktree {
            if !saved_is_listed && saved.to_lowercase().contains(&query) {
                rows.push(WorktreeRow::Linked {
                    path: saved.clone(),
                    branch: None,
                });
            }
        }
        if self.state.worktree_ready
            && !self.state.creating_worktree
            && !typed.is_empty()
            && !typed.contains(char::is_whitespace)
            && !taken
        {
            rows.push(WorktreeRow::New(typed));
        }
        rows
    }

    /// The changed count of the main checkout (`None`) or of a linked worktree, when counted.
    fn changed(&self, path: Option<&str>) -> Option<u32> {
        self.state
            .worktrees
            .iter()
            .flatten()
            .find(|tree| match path {
                None => tree.main,
                Some(path) => !tree.main && tree.id == path,
            })?
            .changed
    }

    fn emit_worktree(&mut self, row: WorktreeRow, cx: &mut Context<Self>) {
        let path = match row {
            WorktreeRow::Main => None,
            WorktreeRow::Linked { path, .. } => Some(path),
            WorktreeRow::New(branch) => {
                cx.emit(ComposerEvent::NewWorktree(branch));
                return;
            }
        };
        self.state.worktree = path.clone();
        cx.emit(ComposerEvent::Worktree(path));
    }

    pub(super) fn submit_worktree(&mut self, cx: &mut Context<Self>) {
        if let Some(row) = self.worktree_rows(cx).into_iter().nth(self.highlighted) {
            self.menu = None;
            self.focus_input = true;
            self.emit_worktree(row, cx);
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Theme;
    use gpui::{AppContext, TestAppContext};

    #[gpui::test]
    fn the_checkout_chip_keeps_the_main_checkout_reachable(cx: &mut TestAppContext) {
        let composer = cx.new(Composer::new);
        composer.update(cx, |composer, cx| {
            composer.state.worktree_ready = true;
            assert!(composer.worktree_control(Theme::dark(), cx).is_none());
            composer.state.branch = Some("main".into());
            assert!(composer.worktree_control(Theme::dark(), cx).is_some());
            // The project folder is the main checkout; "auto" finds nothing.
            assert_eq!(composer.worktree_rows(cx), vec![WorktreeRow::Main]);
            composer.state.branch = None;
            composer.state.worktree = Some(".kanto/worktrees/missing".into());
            assert!(composer.worktree_control(Theme::dark(), cx).is_some());
            assert_eq!(
                composer.worktree_rows(cx),
                vec![
                    WorktreeRow::Main,
                    WorktreeRow::Linked {
                        path: ".kanto/worktrees/missing".into(),
                        branch: None,
                    },
                ]
            );
            composer
                .search
                .update(cx, |search, cx| search.set_text("auto", cx));
            assert_eq!(
                composer.worktree_rows(cx),
                vec![WorktreeRow::New("auto".into())]
            );
            composer
                .search
                .update(cx, |search, cx| search.set_text("main", cx));
            assert_eq!(composer.worktree_rows(cx)[0], WorktreeRow::Main);
        });
    }
}
