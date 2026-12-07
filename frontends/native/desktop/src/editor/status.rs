//! The status bar under the editor: the branch, the caret, the language and the problem count. The
//! branch opens the list of branches and worktrees. A pick there checks the branch out in this
//! folder.

use super::{panel::PanelTab, EditorTab};
use crate::{
    dropdown::{self, Placement},
    git_picker::{GitPicker, GitPickerEvent},
    net,
    session::Session,
    single_line::SingleLine,
    theme::{px, Theme},
};
use gpui::{
    div, prelude::*, AnyElement, ClickEvent, Context, Entity, IntoElement, MouseDownEvent,
    Subscription, Task,
};
use kanto_client::{
    connection::{ClientSession, ResourceContext},
    projects::git::GitSelection,
};
use kanto_contracts::projects::git::{context::GitHeadState, GitQuery, GitQueryResult, GitScope};
use kanto_frontend_shared::editor::language_id;

/// The status bar's height in pixels.
pub(super) const STATUS_HEIGHT: f32 = 36.;

enum Branch {
    Unknown,
    NoRepository,
    Head(Option<String>),
}

/// What the status bar knows about the project's git repository.
pub struct Git {
    branch: Branch,
    branch_read: Option<Task<()>>,
    /// The branch and worktree list. It reads the repository when it opens.
    pub picker: Entity<GitPicker>,
    /// Whether the list is open.
    pub picker_open: bool,
    /// Keeps the branch label up to date after the picker switches branches.
    _picker_events: Subscription,
}

impl Git {
    pub(super) fn new(picker: Entity<GitPicker>, cx: &mut Context<EditorTab>) -> Self {
        let picker_events = cx
            .subscribe(&picker, |tab: &mut EditorTab, _, _: &GitPickerEvent, cx| {
                tab.load_branch(cx)
            });
        Self {
            branch: Branch::Unknown,
            branch_read: None,
            picker,
            picker_open: false,
            _picker_events: picker_events,
        }
    }
}

impl EditorTab {
    /// Reads the repository's head for the status bar.
    pub fn load_branch(&mut self, cx: &mut Context<Self>) {
        // Cancel the older read before it can update the label.
        drop(self.git.branch_read.take());
        let pending = net::spawn(cx, {
            let client = ClientSession::new(
                self.session.connection.clone(),
                ResourceContext {
                    runtime_id: self.session.runtime_id.clone(),
                    // The context query does not use the principal label.
                    principal_id: String::new(),
                    project_directory_id: Some(self.project.clone()),
                },
            );
            async move {
                let selection = GitSelection::new(None);
                client
                    .query_git(&selection, GitQuery::Context, None)
                    .await
                    .into_current(&client, &selection)
            }
        });
        self.git.branch_read = Some(cx.spawn(async move |this, cx| {
            let branch = match pending.await {
                Ok(GitQueryResult::Context(context)) => Branch::Head(branch_of(&context.head)),
                Ok(GitQueryResult::NoRepository { .. }) => Branch::NoRepository,
                _ => Branch::Unknown,
            };
            this.update(cx, |tab, cx| {
                tab.git.branch = branch;
                cx.notify();
            })
            .ok();
        }));
    }

    /// Opens or closes the list. Opening reads the branches and worktrees again.
    fn toggle_branch_picker(&mut self, cx: &mut Context<Self>) {
        self.git.picker_open = !self.git.picker_open;
        if self.git.picker_open {
            self.load_branch(cx);
            self.git.picker.update(cx, |picker, cx| picker.load(cx));
        }
        cx.notify();
    }

    /// The status bar along the foot of the editor.
    pub(super) fn status_bar(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let mut bar = div()
            .flex_none()
            .h(px(STATUS_HEIGHT))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(14.))
            .px(px(14.))
            .text_size(px(11.))
            .text_color(theme.muted)
            .bg(theme.bg)
            .border_t_1()
            .border_color(theme.line)
            .child(
                div()
                    .min_w_0()
                    .single_line()
                    .child(self.active_file_path().unwrap_or_default()),
            )
            .child(div().flex_1());
        if let Some(caret) = self.caret_text() {
            bar = bar.child(caret);
        }
        if let Some(language) = self.language_name() {
            bar = bar.child(language);
        }
        let count = self.problem_count();
        bar.when(count > 0, |bar| {
            bar.child(self.problems_item(count, theme, cx))
        })
        .when(!self.tree_shown() && self.panel.controls_fit(), |bar| {
            bar.child(self.terminal_toggle(theme, cx))
        })
    }

    pub(super) fn terminal_toggle(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("editor-terminal-toggle")
            .h(px(28.))
            .px(px(9.))
            .rounded(px(6.))
            .flex()
            .items_center()
            .gap(px(7.))
            .cursor_pointer()
            .when(
                self.panel.open && self.panel.tab == PanelTab::Terminal,
                |button| button.bg(theme.selected),
            )
            .hover(move |style| style.bg(theme.hover))
            .child(crate::icons::icon(
                crate::icons::TOOL_COMMAND,
                px(14.),
                theme.secondary,
            ))
            .child("Terminal")
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                if this.panel.open && this.panel.tab == PanelTab::Terminal {
                    this.toggle_panel(window, cx);
                } else {
                    this.show_panel(PanelTab::Terminal, window, cx);
                }
            }))
    }

    /// Closes the branch and worktree list.
    pub(super) fn close_branch_picker(&mut self, cx: &mut Context<Self>) {
        if self.git.picker_open {
            self.git.picker_open = false;
            cx.notify();
        }
    }

    /// The branch item, with the list floating above it while it is open. The list takes no room in
    /// the layout, and a press outside it closes it.
    pub(super) fn branch_menu(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let menu = self.git.picker_open.then(|| {
            dropdown::surface(theme)
                .id("git-picker-menu")
                .w(px(420.))
                .max_h(px(440.))
                .overflow_y_scroll()
                .child(self.git.picker.clone())
                .into_any_element()
        });
        let dismiss = cx.listener(|this, _: &MouseDownEvent, _, cx| this.close_branch_picker(cx));
        dropdown::floating(
            self.branch_item(theme, cx),
            menu,
            Placement::Below { end: true },
            px(6.),
            dismiss,
        )
    }

    /// The branch's name, which opens the branch and worktree list.
    fn branch_item(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let label = match &self.git.branch {
            Branch::Head(Some(branch)) => branch.clone(),
            Branch::Head(None) | Branch::NoRepository => "No branch".to_owned(),
            Branch::Unknown => "Branch".to_owned(),
        };
        div()
            .id("editor-status-branch")
            .min_w_0()
            .h(px(26.))
            .px(px(7.))
            .flex()
            .items_center()
            .gap(px(6.))
            .rounded(px(7.))
            .border_1()
            .border_color(theme.line)
            .child(crate::icons::icon(
                crate::icons::FORK,
                px(13.),
                theme.secondary,
            ))
            .child(div().min_w_0().single_line().child(label))
            .child(crate::icons::icon(
                crate::icons::CHEVRON_DOWN,
                px(11.),
                theme.secondary,
            ))
            .when(
                !matches!(self.git.branch, Branch::NoRepository) || self.git.picker_open,
                |item| {
                    item.cursor_pointer()
                        .hover(move |style| style.text_color(theme.text))
                        .on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.toggle_branch_picker(cx)
                            }),
                        )
                },
            )
            .into_any_element()
    }

    /// The problem count, which opens the Problems tab.
    fn problems_item(&self, count: usize, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let label = match count {
            0 => "No problems".to_owned(),
            1 => "1 problem".to_owned(),
            n => format!("{n} problems"),
        };
        div()
            .id("editor-status-problems")
            .cursor_pointer()
            .hover(move |style| style.text_color(theme.text))
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                this.show_panel(PanelTab::Problems, window, cx)
            }))
            .child(label)
            .into_any_element()
    }

    /// "Ln 3, Col 5" for the primary caret of the active file.
    fn caret_text(&self) -> Option<String> {
        let buffer = self.active_buffer()?;
        let head = buffer.selections().first()?.head;
        let (line, column) = buffer.position(head);
        Some(format!("Ln {}, Col {}", line + 1, column + 1))
    }

    /// The active file's language, by name.
    fn language_name(&self) -> Option<String> {
        let path = self.active_file_path()?;
        let id = language_id(&path);
        if id == "plaintext" {
            return Some("Plain Text".to_owned());
        }
        let mut chars = id.chars();
        let first = chars.next()?;
        Some(first.to_uppercase().chain(chars).collect())
    }
}

/// The git scope of a project. It needs no chat.
pub(super) fn project_scope(session: &Session, project: &str) -> GitScope {
    GitScope {
        runtime_id: session.runtime_id.clone(),
        project_directory_id: project.to_owned(),
        chat_id: None,
    }
}

/// The branch the head names, or what it is when it is not a branch.
fn branch_of(head: &GitHeadState) -> Option<String> {
    match head {
        GitHeadState::Attached { reference, .. } | GitHeadState::Unborn { reference } => Some(
            reference
                .strip_prefix("refs/heads/")
                .unwrap_or(reference)
                .to_owned(),
        ),
        GitHeadState::Detached { object_id } => Some(format!(
            "detached {}",
            object_id.get(..7).unwrap_or(object_id)
        )),
        GitHeadState::Unavailable => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_branch_is_named_without_its_ref_and_a_detached_head_by_its_commit() {
        let attached = GitHeadState::Attached {
            reference: "refs/heads/main".into(),
            object_id: "0123456789abcdef".into(),
        };
        assert_eq!(branch_of(&attached), Some("main".to_owned()));
        let unborn = GitHeadState::Unborn {
            reference: "refs/heads/trunk".into(),
        };
        assert_eq!(branch_of(&unborn), Some("trunk".to_owned()));
        let detached = GitHeadState::Detached {
            object_id: "0123456789abcdef".into(),
        };
        assert_eq!(branch_of(&detached), Some("detached 0123456".to_owned()));
        assert_eq!(branch_of(&GitHeadState::Unavailable), None);
    }
}
