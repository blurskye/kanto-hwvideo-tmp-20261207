//! Skills: the skills the agent can use. Each is a folder, either global or in the project. The page
//! turns skills on and off, updates them from their source, copies a skill between the two places,
//! removes a copy, and installs new skills from a git URL or a folder after a preview. Project actions
//! use the project chosen above the list. The calls and the labels are the ones the web uses.

use super::layout::{
    add_row, card, chevron, empty, input_box, note, outline_button, row, row_icon, row_text, run,
    section_title, switch,
};
use crate::composer::input::TextInput;
use crate::icons;
use crate::session::Session;
use crate::theme::{px, Theme};
use gpui::{div, prelude::*, ClickEvent, Context, Div, Entity, Render, Task, Window};
use kanto_client::connection::ClientError;
use kanto_client::conversations::ConversationConnection;
use kanto_client::projects::ProjectConnection;
use kanto_client::skills::{list_skill_views, SkillsConnection};
use kanto_contracts::conversations::sessions::StoredProject;
use kanto_contracts::projects::ProjectDirectory;
use kanto_contracts::skills::{
    InstallSkill, SetSkillEnabled, SkillCopy, SkillListingScope, SkillPreview, SkillScope,
    SkillSource, SkillTarget, SkillView, TransferSkill,
};
use kanto_frontend_shared::presentation::skills::skill_scope_label;
use std::future::Future;

/// The saved project a folder belongs to, if it has one.
fn saved_record<'a>(
    records: &'a [StoredProject],
    project: &ProjectDirectory,
) -> Option<&'a StoredProject> {
    records
        .iter()
        .find(|record| Some(record.id) == project.record_id)
}

/// How much of a skill's instructions the preview shows.
const PREVIEW_CHARS: usize = 240;

/// The skills settings page.
pub struct SkillsPage {
    session: Session,
    /// The projects the project actions can use.
    projects: Vec<ProjectDirectory>,
    /// The project the project actions use: the open skill's, or the one the pills show.
    chosen: usize,
    /// Your own skills, as the personal listing reads them.
    personal: Vec<SkillView>,
    /// Each project's listing, in the order of `projects`.
    project_skills: Vec<Vec<SkillView>>,
    /// The project pill picked; None shows every project.
    filter: Option<usize>,
    /// The skill whose page is open: its group (None for yours) and name.
    open: Option<(Option<usize>, String)>,
    /// The Add skill dialog is open.
    adding: bool,
    source: Entity<TextInput>,
    /// The source the open preview came from.
    preview_source: String,
    previews: Vec<SkillPreview>,
    preview_busy: bool,
    installing: Option<(usize, SkillScope)>,
    reload_task: Option<Task<()>>,
    /// A removal waits for a second click on the same copy.
    confirming: Option<(String, SkillScope)>,
    loaded: bool,
    failed: bool,
    message: Option<String>,
}

impl SkillsPage {
    /// Reads the page's daemon data again. The settings window calls this each time the page opens.
    pub fn on_open(&mut self, cx: &mut Context<Self>) {
        self.reload(cx);
    }

    pub fn new(session: Session, cx: &mut Context<Self>) -> Self {
        let source = cx.new(|cx| {
            TextInput::new(
                cx,
                "https://github.com/owner/skills.git or /path/to/folder",
                false,
                false,
            )
            .faint_placeholder()
        });
        Self {
            session,
            projects: Vec::new(),
            chosen: 0,
            personal: Vec::new(),
            project_skills: Vec::new(),
            filter: None,
            open: None,
            adding: false,
            source,
            preview_source: String::new(),
            previews: Vec::new(),
            preview_busy: false,
            installing: None,
            reload_task: None,
            confirming: None,
            loaded: false,
            failed: false,
            message: None,
        }
    }

    /// The chosen project's ID, when the account has a project.
    fn project_id(&self) -> Option<String> {
        self.projects
            .get(self.chosen)
            .map(|project| project.id.clone())
    }

    /// The project a request names for a scope. Personal requests name none; a project request names
    /// the chosen project, and is unavailable when there is none.
    fn project_for(&self, scope: SkillScope) -> Option<Option<String>> {
        match scope {
            SkillScope::Personal => Some(None),
            SkillScope::Project => self.project_id().map(Some),
        }
    }

    /// Reads the projects, your own skills, then each project's.
    fn reload(&mut self, cx: &mut Context<Self>) {
        let connection = self.session.connection.clone();
        let project_id = self.project_id();
        let pending = crate::net::spawn(cx, async move {
            let mut projects = connection.projects().await?;
            // The mock names a project by its saved title and lists them as the Projects page
            // does: yours first, then the ones bots made, each oldest first. Without the saved
            // projects a folder keeps its own label.
            let records = connection.list_projects().await.unwrap_or_default();
            let titles: Vec<Option<String>> = projects
                .iter()
                .map(|project| saved_record(&records, project).map(|record| record.title.clone()))
                .collect();
            for (project, title) in projects.iter_mut().zip(titles) {
                if let Some(title) = title {
                    project.label = title;
                }
            }
            projects.sort_by_key(|project| {
                let saved = saved_record(&records, project);
                (
                    saved.is_none_or(|record| record.made_by.is_some()),
                    saved.map_or(i64::MAX, |record| record.id),
                )
            });
            let chosen = project_id
                .and_then(|id| projects.iter().position(|project| project.id == id))
                .unwrap_or(0);
            let personal = list_skill_views(&connection, SkillListingScope::Personal).await?;
            let mut project_skills = Vec::with_capacity(projects.len());
            for project in &projects {
                project_skills.push(
                    list_skill_views(&connection, SkillListingScope::Project(project.id.clone()))
                        .await?,
                );
            }
            Ok::<_, ClientError>((projects, chosen, personal, project_skills))
        });
        self.reload_task = Some(cx.spawn(async move |this, cx| {
            let result = pending.await;
            let _ = this.update(cx, |page, cx| {
                match result {
                    Ok((projects, chosen, personal, project_skills)) => {
                        if page.filter.is_some_and(|index| index >= projects.len()) {
                            page.filter = None;
                        }
                        page.projects = projects;
                        page.chosen = chosen;
                        page.personal = personal;
                        page.project_skills = project_skills;
                        page.loaded = true;
                        page.failed = false;
                    }
                    Err(_) => page.failed = true,
                }
                cx.notify();
            });
        }));
    }

    pub fn dismiss_dialog(&mut self, cx: &mut Context<Self>) -> bool {
        if self.open.take().is_some() || std::mem::take(&mut self.adding) {
            self.confirming = None;
            cx.notify();
            true
        } else {
            false
        }
    }

    /// The skill whose page is open, from its group's listing.
    fn open_skill(&self) -> Option<&SkillView> {
        let (group, name) = self.open.as_ref()?;
        let list = match group {
            None => &self.personal,
            Some(index) => self.project_skills.get(*index)?,
        };
        list.iter().find(|skill| &skill.name == name)
    }

    /// Picks a project pill, or All. Project actions then use that project.
    fn choose_project(&mut self, filter: Option<usize>, cx: &mut Context<Self>) {
        self.filter = filter;
        if let Some(index) = filter {
            self.chosen = index;
        }
        self.confirming = None;
        cx.notify();
    }

    /// Runs a change and reloads the list if it may have changed.
    fn perform<F>(
        &mut self,
        cx: &mut Context<Self>,
        action: &'static str,
        refresh_on_failure: bool,
        work: F,
    ) where
        F: Future<Output = Result<(), ClientError>> + Send + 'static,
    {
        self.message = None;
        self.confirming = None;
        run(
            cx,
            async move { work.await.map_err(|error| error.to_string()) },
            move |page, result, cx| {
                match result {
                    Ok(()) => page.reload(cx),
                    Err(error) => {
                        let mut message = format!("Couldn't {action}: {error}");
                        if refresh_on_failure {
                            message.push_str(" The copy may already exist.");
                            page.loaded = false;
                            page.reload(cx);
                        }
                        crate::toast::show(message, cx);
                    }
                }
                cx.notify();
            },
        );
    }

    fn no_project(&mut self, cx: &mut Context<Self>) {
        self.message = Some("Choose a project first.".to_owned());
        cx.notify();
    }

    fn set_enabled(&mut self, name: String, enabled: bool, cx: &mut Context<Self>) {
        let connection = self.session.connection.clone();
        self.perform(cx, "change the skill", false, async move {
            connection
                .set_skill_enabled(SetSkillEnabled { name, enabled })
                .await
        });
    }

    fn update_copy(&mut self, name: String, scope: SkillScope, cx: &mut Context<Self>) {
        let Some(project_directory_id) = self.project_for(scope) else {
            return self.no_project(cx);
        };
        let connection = self.session.connection.clone();
        self.perform(cx, "update the skill", false, async move {
            connection
                .update_skill(SkillTarget {
                    name,
                    scope,
                    project_directory_id,
                })
                .await
        });
    }

    /// The first click asks for confirmation; the second removes the copy.
    fn remove_copy(&mut self, name: String, scope: SkillScope, cx: &mut Context<Self>) {
        let key = (name.clone(), scope);
        if self.confirming.as_ref() != Some(&key) {
            self.confirming = Some(key);
            cx.notify();
            return;
        }
        let Some(project_directory_id) = self.project_for(scope) else {
            return self.no_project(cx);
        };
        let connection = self.session.connection.clone();
        self.perform(cx, "remove the skill", false, async move {
            connection
                .remove_skill(SkillTarget {
                    name,
                    scope,
                    project_directory_id,
                })
                .await
        });
    }

    /// Copies a skill from one place to the other, keeping the original.
    fn copy_to(&mut self, name: String, from: SkillScope, to: SkillScope, cx: &mut Context<Self>) {
        self.transfer(name, from, to, false, cx);
    }

    fn transfer(
        &mut self,
        name: String,
        from: SkillScope,
        to: SkillScope,
        remove_original: bool,
        cx: &mut Context<Self>,
    ) {
        let project_directory_id = if from == SkillScope::Project || to == SkillScope::Project {
            match self.project_id() {
                Some(id) => Some(id),
                None => return self.no_project(cx),
            }
        } else {
            None
        };
        let connection = self.session.connection.clone();
        let action = if remove_original {
            "move the skill"
        } else {
            "copy the skill"
        };
        self.perform(cx, action, remove_original, async move {
            connection
                .transfer_skill(TransferSkill {
                    name,
                    from,
                    to,
                    project_directory_id,
                    remove_original,
                })
                .await
        });
    }

    /// Reads what a git URL or folder holds, before anything is installed.
    fn preview(&mut self, cx: &mut Context<Self>) {
        if self.preview_busy || self.installing.is_some() {
            return;
        }
        let source = self.source.read(cx).text().trim().to_owned();
        if source.is_empty() {
            self.message = Some("Enter a git URL or a folder on this computer.".to_owned());
            cx.notify();
            return;
        }
        let connection = self.session.connection.clone();
        self.message = None;
        let request = SkillSource {
            source: source.clone(),
        };
        self.preview_busy = true;
        cx.notify();
        run(
            cx,
            async move {
                connection
                    .preview_skills(request)
                    .await
                    .map_err(|error| error.to_string())
            },
            move |page, result, cx| {
                page.preview_busy = false;
                match result {
                    Ok(previews) if previews.is_empty() => {
                        page.previews.clear();
                        page.message = Some("No skills were found there.".to_owned());
                    }
                    Ok(previews) => {
                        page.previews = previews;
                        page.preview_source = source;
                    }
                    Err(error) => {
                        page.previews.clear();
                        crate::toast::show(format!("Couldn't preview the source: {error}"), cx);
                    }
                }
                cx.notify();
            },
        );
    }

    /// Installs one previewed skill into a place.
    fn install(&mut self, index: usize, scope: SkillScope, cx: &mut Context<Self>) {
        if self.preview_busy || self.installing.is_some() {
            return;
        }
        let Some(preview) = self.previews.get(index) else {
            return;
        };
        let Some(project_directory_id) = self.project_for(scope) else {
            return self.no_project(cx);
        };
        let request = InstallSkill {
            source: self.preview_source.clone(),
            name: preview.name.clone(),
            git_commit: preview.git_commit.clone(),
            scope,
            project_directory_id,
        };
        self.installing = Some((index, scope));
        self.message = None;
        self.confirming = None;
        cx.notify();
        let connection = self.session.connection.clone();
        run(
            cx,
            async move {
                connection
                    .install_skill(request)
                    .await
                    .map_err(|error| error.to_string())
            },
            move |page, result, cx| {
                page.installing = None;
                match result {
                    Ok(()) => {
                        page.previews.remove(index);
                        if page.previews.is_empty() {
                            page.preview_source.clear();
                        }
                        page.reload(cx);
                    }
                    Err(error) => {
                        crate::toast::show(format!("Couldn't install the skill: {error}"), cx);
                    }
                }
                cx.notify();
            },
        );
    }
}

impl Render for SkillsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        // The mock's 32px page gap and 20px section heads.
        let mut page = div().flex().flex_col().gap(px(32.));
        if let Some(message) = &self.message {
            page = page.child(note(message.clone(), theme));
        }
        if self.failed {
            let retry = cx.listener(|this, _: &ClickEvent, _, cx| this.reload(cx));
            return page
                .child(note("Couldn't load the skills.", theme))
                .child(outline_button("skills-retry", "Try again", theme).on_click(retry));
        }
        if !self.loaded {
            return page.child(crate::motion::loading("Loading", theme));
        }
        if !self.projects.is_empty() {
            page = page.child(self.project_pills(cx, theme));
        }
        page = page.child(self.group(None, cx, theme));
        // Every project shows when it has skills; a picked one shows even when it has none.
        for index in 0..self.projects.len() {
            let has_skills = self.project_skills.get(index).is_some_and(|skills| {
                skills.iter().any(|skill| {
                    skill
                        .copies
                        .iter()
                        .any(|copy| copy.scope == SkillScope::Project)
                })
            });
            let shown = match self.filter {
                None => has_skills,
                Some(filter) => filter == index,
            };
            if shown {
                page = page.child(self.group(Some(index), cx, theme));
            }
        }
        if let Some(skill) = self.open_skill().cloned() {
            let body = self.skill_page(&skill, cx, theme);
            page = page.child(super::modal::render(
                &skill.name,
                body,
                div(),
                theme,
                window,
                cx,
                |this, cx| {
                    this.open = None;
                    this.confirming = None;
                    cx.notify();
                },
            ));
        } else if self.adding {
            let body = self.install_section(cx, theme);
            page = page.child(super::modal::render(
                "Add skill",
                body,
                div(),
                theme,
                window,
                cx,
                |this, cx| {
                    this.adding = false;
                    cx.notify();
                },
            ));
        }
        page
    }
}

impl SkillsPage {
    /// All, then one pill per project.
    fn project_pills(&self, cx: &mut Context<Self>, theme: Theme) -> impl IntoElement {
        let mut pills = div().flex().flex_row().flex_wrap().gap(px(6.));
        let choices = std::iter::once((None, "All".to_owned())).chain(
            self.projects
                .iter()
                .enumerate()
                .map(|(index, project)| (Some(index), project.label.clone())),
        );
        for (position, (filter, label)) in choices.enumerate() {
            let on = self.filter == filter;
            pills = pills.child(
                div()
                    .id(("skills-project", position))
                    // The mock's filter chip: the picked one filled and ringed.
                    .h(px(28.))
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .rounded_full()
                    .border_1()
                    .text_size(px(12.5))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .cursor_pointer()
                    .when(on, |pill| {
                        pill.bg(theme.selected)
                            .border_color(theme.line_strong)
                            .text_color(theme.text)
                    })
                    .when(!on, |pill| {
                        pill.bg(theme.raised)
                            .border_color(gpui::transparent_black())
                            .text_color(theme.secondary)
                            .hover(move |pill| pill.bg(theme.hover).text_color(theme.text))
                    })
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.choose_project(filter, cx)
                    }))
                    .child(label),
            );
        }
        pills
    }

    /// One group: yours (with Add skill) or a project's, its count beside the name.
    fn group(&self, group: Option<usize>, cx: &mut Context<Self>, theme: Theme) -> Div {
        let (icon, title, skills): (&'static str, String, Vec<&SkillView>) = match group {
            None => (
                icons::KIT_USER,
                "Yours".to_owned(),
                self.personal
                    .iter()
                    .filter(|skill| {
                        skill
                            .copies
                            .iter()
                            .any(|copy| copy.scope == SkillScope::Personal)
                    })
                    .collect(),
            ),
            Some(index) => (
                icons::KIT_FOLDER,
                self.projects
                    .get(index)
                    .map_or_else(String::new, |project| project.label.clone()),
                self.project_skills
                    .get(index)
                    .into_iter()
                    .flatten()
                    .filter(|skill| {
                        skill
                            .copies
                            .iter()
                            .any(|copy| copy.scope == SkillScope::Project)
                    })
                    .collect(),
            ),
        };
        let head = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .min_h(px(20.))
            .mb(px(8.))
            .child(icons::icon(icon, px(15.), theme.secondary))
            .child(section_title(title, theme))
            .child(
                div()
                    .text_size(px(13.))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme.muted)
                    .child(skills.len().to_string()),
            );
        let mut list = card(theme);
        let count = skills.len();
        if count == 0 && group.is_some() {
            list = list.child(empty("No skills yet", theme).pl(px(40.)));
        }
        for (index, skill) in skills.into_iter().enumerate() {
            let last = group.is_some() && index + 1 == count;
            list = list.child(self.skill_row(group, index, skill, last, cx, theme));
        }
        if group.is_none() {
            list = list.child(
                add_row("skills-add", "Add skill", theme).on_click(cx.listener(
                    |this, _: &ClickEvent, _, cx| {
                        this.adding = true;
                        cx.notify();
                    },
                )),
            );
        }
        div().flex().flex_col().child(head).child(list)
    }

    /// A skill: its book icon, name and description, its switch and the chevron to its page.
    fn skill_row(
        &self,
        group: Option<usize>,
        index: usize,
        skill: &SkillView,
        last: bool,
        cx: &mut Context<Self>,
        theme: Theme,
    ) -> impl IntoElement {
        let id = group.map_or(0, |group| group + 1) * 10_000 + index;
        let name = skill.name.clone();
        let enabled = skill.enabled;
        // A project copy wins over yours, as the mock says beside it.
        let replaces = group.is_some()
            && self.personal.iter().any(|mine| {
                mine.name == skill.name
                    && mine
                        .copies
                        .iter()
                        .any(|copy| copy.scope == SkillScope::Personal)
            });
        let toggle = {
            let name = name.clone();
            switch(("skill-enabled", id), enabled, theme).on_click(cx.listener(
                move |this, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    this.set_enabled(name.clone(), !enabled, cx);
                },
            ))
        };
        row(theme, last)
            .id(("skill-row", id))
            .cursor_pointer()
            .hover(move |row| row.bg(theme.hover))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                if let Some(project) = group {
                    this.chosen = project;
                }
                this.confirming = None;
                this.open = Some((group, name.clone()));
                cx.notify();
            }))
            .child(row_icon(icons::KIT_BOOK, theme))
            .child(row_text(
                skill.name.clone(),
                skill.description.clone(),
                theme,
            ))
            .when(replaces, |row| {
                row.child(
                    div()
                        .flex_none()
                        .text_size(px(12.))
                        .text_color(theme.muted)
                        .child("Replaces your personal skill"),
                )
            })
            .child(toggle)
            .child(chevron(theme))
    }

    /// A skill's page: where it lives and what can be done with each copy.
    fn skill_page(&self, skill: &SkillView, cx: &mut Context<Self>, theme: Theme) -> Div {
        let name = skill.name.clone();
        let project = self.projects.get(self.chosen).map_or_else(
            || "this project".to_owned(),
            |project| project.label.clone(),
        );
        let mut copies = div().flex().flex_col().gap(px(10.));
        for copy in &skill.copies {
            copies = copies.child(self.copy_row(0, &name, copy, cx, theme));
        }
        // A copy can be made in the place the skill is missing from.
        if let Some(from) = skill.copies.first().map(|copy| copy.scope) {
            for to in [SkillScope::Personal, SkillScope::Project] {
                let present = skill.copies.iter().any(|copy| copy.scope == to);
                if present || (to == SkillScope::Project && self.projects.is_empty()) {
                    continue;
                }
                let place = match to {
                    SkillScope::Personal => "yours".to_owned(),
                    SkillScope::Project => project.clone(),
                };
                let copy_name = name.clone();
                let move_name = name.clone();
                copies = copies.child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(
                            outline_button(
                                ("skill-copy", scope_index(to)),
                                &format!("Copy to {place}"),
                                theme,
                            )
                            .on_click(cx.listener(
                                move |this, _: &ClickEvent, _, cx| {
                                    this.copy_to(copy_name.clone(), from, to, cx)
                                },
                            )),
                        )
                        .child(
                            outline_button(
                                ("skill-move", scope_index(to)),
                                &format!("Move to {place}"),
                                theme,
                            )
                            .on_click(cx.listener(
                                move |this, _: &ClickEvent, _, cx| {
                                    this.transfer(move_name.clone(), from, to, true, cx)
                                },
                            )),
                        ),
                );
            }
        }
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .when(!skill.description.is_empty(), |page| {
                page.child(note(skill.description.clone(), theme))
            })
            .child(copies)
    }

    /// One place the skill lives: its label and folder, then its actions.
    fn copy_row(
        &self,
        index: usize,
        name: &str,
        copy: &SkillCopy,
        cx: &mut Context<Self>,
        theme: Theme,
    ) -> Div {
        let scope = copy.scope;
        let id = index * 2 + scope_index(scope);
        let confirming = self.confirming.as_ref() == Some(&(name.to_owned(), scope));
        let mut actions = div().flex().flex_row().gap(px(6.));
        if copy.updatable {
            let name = name.to_owned();
            let update = cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.update_copy(name.clone(), scope, cx)
            });
            actions = actions
                .child(outline_button(("skill-update", id), "Update", theme).on_click(update));
        }
        let name = name.to_owned();
        let remove = cx
            .listener(move |this, _: &ClickEvent, _, cx| this.remove_copy(name.clone(), scope, cx));
        let remove_label = if confirming {
            "Confirm remove"
        } else {
            "Remove"
        };
        actions = actions
            .child(outline_button(("skill-remove", id), remove_label, theme).on_click(remove));
        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(theme.secondary)
                            .child(skill_scope_label(scope)),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(theme.muted)
                            .child(copy.path.clone()),
                    ),
            )
            .child(actions)
    }

    fn install_section(&self, cx: &mut Context<Self>, theme: Theme) -> impl IntoElement {
        let preview = outline_button("skills-preview", "Preview", theme);
        let preview = if self.preview_busy || self.installing.is_some() {
            preview.opacity(0.5)
        } else {
            preview.on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.preview(cx)))
        };
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(note(
                "A git URL, or the full path of a folder on this machine.",
                theme,
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(input_box(self.source.clone(), theme)),
                    )
                    .child(preview),
            );
        for (index, skill) in self.previews.iter().enumerate() {
            body = body.child(self.preview_card(index, skill, cx, theme));
        }
        body
    }

    /// What a previewed skill contains, with the choices to install it.
    fn preview_card(
        &self,
        index: usize,
        skill: &SkillPreview,
        cx: &mut Context<Self>,
        theme: Theme,
    ) -> Div {
        let mut card = div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .py(px(10.))
            .border_b_1()
            .border_color(theme.line)
            .child(
                div()
                    .text_size(px(14.))
                    .text_color(theme.text)
                    .child(skill.name.clone()),
            )
            .child(note(skill.description.clone(), theme))
            .child(note(file_count(skill.files.len()), theme));
        if skill.has_scripts {
            card = card.child(note("This skill includes scripts.", theme));
        }
        card = card.child(note(preview_excerpt(&skill.instructions), theme));
        card = card.child(self.install_button(index, SkillScope::Personal, cx, theme));
        if !self.projects.is_empty() {
            card = card.child(self.install_button(index, SkillScope::Project, cx, theme));
        }
        card
    }

    fn install_button(
        &self,
        index: usize,
        scope: SkillScope,
        cx: &mut Context<Self>,
        theme: Theme,
    ) -> impl IntoElement {
        let (id, label) = match scope {
            SkillScope::Personal => ("skill-install-personal", "Install globally"),
            SkillScope::Project => ("skill-install-project", "Install in the project"),
        };
        let label = if self.installing == Some((index, scope)) {
            "Installing…"
        } else {
            label
        };
        let button = outline_button((id, index), label, theme);
        if self.preview_busy || self.installing.is_some() {
            button.opacity(0.5)
        } else {
            button.on_click(
                cx.listener(move |this, _: &ClickEvent, _, cx| this.install(index, scope, cx)),
            )
        }
    }
}

/// How many files a preview holds, in words.
fn file_count(count: usize) -> String {
    if count == 1 {
        "1 file".to_owned()
    } else {
        format!("{count} files")
    }
}

fn scope_index(scope: SkillScope) -> usize {
    match scope {
        SkillScope::Personal => 0,
        SkillScope::Project => 1,
    }
}

/// The start of a skill's instructions, cut to a short length.
fn preview_excerpt(instructions: &str) -> String {
    let mut text: String = instructions.chars().take(PREVIEW_CHARS).collect();
    if instructions.chars().count() > PREVIEW_CHARS {
        text.push('…');
    }
    text
}
