//! Skills in the terminal: the installed list, and install from a git URL or a
//! folder after a preview. Nothing is edited here, so the only thing that can
//! be unfinished is a request the machine has not answered yet.
use super::{
    request::{Action as PanelAction, Reply, Request},
    ResourceBlockers,
};
use crate::connection::Session;
use crate::tui::{editor::Editor, events::RequestOwner};
use crossterm::event::{Event, KeyCode, KeyModifiers};
use kanto_client::{
    connection::ClientError, projects::ProjectConnection, skills::SkillsConnection,
};
use kanto_contracts::projects::ProjectDirectory;
use kanto_contracts::skills::*;
use kanto_frontend_shared::presentation::skills::skill_scope_label;
use std::collections::{HashMap, HashSet};

mod mount;
mod render;
#[cfg(test)]
mod tests;
pub(super) use render::draw;
#[cfg(test)]
pub(super) use tests::dump_scene;

#[derive(Default)]
pub(in crate::tui) struct Owner {
    pub(super) visible: bool,
    project: Option<String>,
    requested_project: Option<String>,
    next_cursor: Option<String>,
    visited_cursors: HashSet<String>,
    retry_more: bool,
    instruction_scroll: Option<usize>,
    projects: Vec<ProjectDirectory>,
    pending: Option<Pending>,
    loaded: bool,
    reread_before_change: bool,
    skills: Vec<SkillView>,
    all_projects: Vec<(String, Vec<SkillView>)>,
    selected: usize,
    mode: Mode,
    status: String,
}
#[derive(Default)]
enum Mode {
    #[default]
    List,
    Filter {
        project: Option<String>,
    },
    Detail(SkillTarget),
    /// Typing the git URL or folder to install from.
    Source(Editor),
    /// The skills found in a source and the chosen install destination.
    Choose {
        source: String,
        found: Vec<SkillPreview>,
        index: usize,
        destination: Option<String>,
    },
    Confirm(Operation),
}
type Pending = Request<Operation>;
type Action = PanelAction<Operation>;
#[derive(Clone)]
pub(in crate::tui) enum Operation {
    Load(Option<String>),
    More(Option<String>, String, HashSet<String>),
    Preview(String),
    Enable(SetSkillEnabled),
    Install(InstallSkill),
    Update(SkillTarget),
    Remove(SkillTarget),
    Transfer(TransferSkill),
}
pub(in crate::tui) type Job = Request<Operation>;
pub(in crate::tui) type Outcome = Reply<Data>;
pub(in crate::tui) enum Data {
    List(
        Vec<ProjectDirectory>,
        Vec<SkillView>,
        Vec<(String, Vec<SkillView>)>,
        Option<String>,
        HashSet<String>,
    ),
    Previews(String, Vec<SkillPreview>),
    Changed,
}
impl Operation {
    fn read(&self) -> bool {
        self.list_project().is_some() || matches!(self, Self::Preview(_))
    }

    fn list_project(&self) -> Option<&Option<String>> {
        match self {
            Self::Load(project) | Self::More(project, ..) => Some(project),
            _ => None,
        }
    }

    fn failure(&self) -> &'static str {
        match self {
            Self::Load(_) | Self::More(..) => "",
            Self::Preview(_) => "Couldn't open that source.",
            _ => "Couldn't change the skill.",
        }
    }
}

// All projects may return one short or empty page per checkout. Bound the
// requests as well as the entries and leave the continuation for F6.
const PAGES_PER_VIEW: usize = 8;

async fn list_page(
    connection: &impl SkillsConnection,
    mut request: SkillListingRequest,
    visited: &mut HashSet<String>,
) -> Result<SkillListingPage, ClientError> {
    let mut entries = Vec::new();
    for _ in 0..PAGES_PER_VIEW {
        let page = connection.list_skills(request.clone()).await?;
        entries.extend(page.entries);
        request.cursor = page.next_cursor;
        match &request.cursor {
            Some(cursor) if !visited.insert(cursor.clone()) => {
                // This continuation cannot make progress. F5 starts a new list.
                return Err(ClientError::Conflict);
            }
            None => break,
            _ => {}
        }
    }
    Ok(SkillListingPage {
        entries,
        next_cursor: request.cursor,
    })
}

fn group_all(
    page: SkillListingPage,
    projects: Vec<ProjectDirectory>,
    visited: HashSet<String>,
) -> Result<Data, ClientError> {
    let mut personal = Vec::new();
    let mut groups = HashMap::<String, Vec<_>>::new();
    for entry in page.entries {
        match (&entry.target.project_directory_id, entry.target.scope) {
            (None, SkillScope::Personal) => personal.push(entry),
            (Some(project), SkillScope::Project) => {
                groups.entry(project.clone()).or_default().push(entry);
            }
            _ => return Err(ClientError::InvalidResponse),
        }
    }
    let views = |entries| {
        SkillListingPage {
            entries,
            next_cursor: None,
        }
        .into_skill_views()
    };
    let personal = views(personal);
    let groups = projects
        .iter()
        .filter_map(|project| {
            let entries = groups.remove(&project.id)?;
            Some((project.id.clone(), views(entries)))
        })
        .collect();
    Ok(Data::List(
        projects,
        personal,
        groups,
        page.next_cursor,
        visited,
    ))
}

impl Job {
    async fn read_or_change(&self) -> Result<Data, ClientError> {
        let connection = self.owner.session.connection();
        match self.operation.clone() {
            operation @ (Operation::Load(_) | Operation::More(..)) => {
                let project = operation.list_project().and_then(Option::as_ref).cloned();
                let projects = connection.projects().await?;
                if project
                    .as_ref()
                    .is_some_and(|id| !projects.iter().any(|p| &p.id == id))
                {
                    return Err(ClientError::Forbidden);
                }
                let mut request = project
                    .clone()
                    .map_or(SkillListingScope::AllProjects, SkillListingScope::Project)
                    .first_page();
                let mut visited = HashSet::new();
                if let Operation::More(_, cursor, previous) = operation {
                    request.cursor = Some(cursor);
                    visited = previous;
                }
                let page = list_page(connection, request, &mut visited).await?;
                if project.is_some() {
                    let next = page.next_cursor.clone();
                    Ok(Data::List(
                        projects,
                        page.into_skill_views(),
                        Vec::new(),
                        next,
                        visited,
                    ))
                } else {
                    group_all(page, projects, visited)
                }
            }
            Operation::Preview(source) => connection
                .preview_skills(SkillSource {
                    source: source.clone(),
                })
                .await
                .map(|found| Data::Previews(source, found)),
            Operation::Enable(request) => connection
                .set_skill_enabled(request)
                .await
                .map(|()| Data::Changed),
            Operation::Install(request) => connection
                .install_skill(request)
                .await
                .map(|()| Data::Changed),
            Operation::Update(target) => connection
                .update_skill(target)
                .await
                .map(|()| Data::Changed),
            Operation::Remove(target) => connection
                .remove_skill(target)
                .await
                .map(|()| Data::Changed),
            Operation::Transfer(request) => connection
                .transfer_skill(request)
                .await
                .map(|()| Data::Changed),
        }
    }
    async fn execute(self) -> Outcome {
        let mut result = self.read_or_change().await;
        if self.operation.list_project().is_some()
            && result.as_ref().is_err_and(|error| !super::refused(error))
        {
            tokio::time::sleep(std::time::Duration::from_millis(150)).await;
            result = self.read_or_change().await;
        }
        Outcome {
            owner: self.owner,
            result,
        }
    }
}
fn other(scope: SkillScope) -> SkillScope {
    match scope {
        SkillScope::Personal => SkillScope::Project,
        SkillScope::Project => SkillScope::Personal,
    }
}
impl Owner {
    pub(in crate::tui) fn blockers(&self) -> ResourceBlockers {
        ResourceBlockers {
            dirty: false,
            live: false,
            pending_effect: self
                .pending
                .as_ref()
                .is_some_and(|pending| !pending.operation.read()),
        }
    }
    pub(super) fn search_on_slash(&self) -> bool {
        matches!(self.mode, Mode::List | Mode::Detail(_))
    }

    pub(super) fn find(&mut self, query: &str) {
        if !query.is_empty() && matches!(self.mode, Mode::List) {
            if let Some(row) = self.rows().iter().position(|(skill, _, _)| {
                skill.name.to_lowercase().contains(query)
                    || skill.description.to_lowercase().contains(query)
            }) {
                self.selected = row;
                self.status.clear();
            }
        }
    }

    pub(super) fn chrome(&self) -> (usize, usize) {
        let count = match &self.mode {
            Mode::Source(_) => 1,
            Mode::Choose { found, .. } => found.len(),
            Mode::Filter { .. } => self.projects.len() + 1,
            Mode::Detail(target) => self
                .detail_skill(target)
                .map_or(0, |skill| skill.copies.len() + 1),
            _ => self.rows().len() + 1,
        };
        (count, 0)
    }

    fn filter_label(&self) -> &str {
        self.project
            .as_deref()
            .map_or("All projects", |project| self.project_label(project))
    }
    fn project(&self) -> Option<String> {
        self.requested_project.clone()
    }
    fn more(&self) -> Option<Operation> {
        Some(Operation::More(
            self.project(),
            self.next_cursor.clone()?,
            self.visited_cursors.clone(),
        ))
    }
    fn notice(&self) -> &str {
        if self.reread_before_change && self.pending.is_none() {
            "Couldn't load skills. Press F5 to retry."
        } else {
            &self.status
        }
    }
    fn filter_index(projects: &[ProjectDirectory], project: Option<&str>) -> usize {
        projects
            .iter()
            .position(|p| Some(p.id.as_str()) == project)
            .map_or(0, |index| index + 1)
    }
    fn begin(&mut self, owner: RequestOwner, operation: Operation) -> Result<Job, ClientError> {
        if self.pending.is_some() || (self.reread_before_change && !operation.read()) {
            return Err(ClientError::StaleContext);
        }
        self.pending = Some(Pending {
            owner: owner.clone(),
            operation: operation.clone(),
        });
        if matches!(operation, Operation::Load(_)) {
            self.retry_more = false;
            self.next_cursor = None;
            self.visited_cursors.clear();
        }
        if let Some(project) = operation.list_project() {
            self.requested_project.clone_from(project);
            self.reread_before_change = true;
            if matches!(self.mode, Mode::Confirm(_)) {
                self.mode = Mode::List;
                self.status.clear();
            }
        } else {
            self.status.clear();
        }
        Ok(Job { owner, operation })
    }
    /// A read is valid only for the navigation that asked for it.
    pub(in crate::tui) fn invalidate_read(&mut self, session: &Session, selection: u64) {
        let expired = self
            .pending
            .as_ref()
            .is_some_and(|pending| pending.operation.read() && pending.expired(session, selection));
        if expired {
            self.pending = None;
        }
    }
    /// Returns true when the list should be read again.
    fn accept(&mut self, outcome: Outcome) -> bool {
        let Some(pending) = self.pending.take_if(|p| p.matches(&outcome.owner)) else {
            return false;
        };
        match outcome.result {
            Ok(Data::List(projects, skills, groups, next_cursor, visited)) => {
                let Some(project) = pending.operation.list_project() else {
                    return false;
                };
                if matches!(pending.operation, Operation::More(..)) {
                    self.selected = 0;
                }
                self.install_list(project.clone(), projects, skills, groups);
                self.next_cursor = next_cursor;
                self.visited_cursors = visited;
                self.retry_more = false;
            }
            Ok(Data::Previews(source, found)) => {
                self.status.clear();
                self.instruction_scroll = None;
                self.mode = Mode::Choose {
                    source,
                    found,
                    index: 0,
                    destination: None,
                };
            }
            Ok(Data::Changed) => {
                self.status.clear();
                self.mode = Mode::List;
                self.reread_before_change = true;
                return true;
            }
            Err(error) if matches!(pending.operation, Operation::More(..)) => {
                self.retry_more = !super::refused(&error) && error != ClientError::StaleContext;
            }
            Err(_) if pending.operation.list_project().is_some() => {}
            Err(error) if !pending.operation.read() && !super::refused(&error) => {
                self.reread_before_change = true;
                return true;
            }
            Err(_) => {
                self.status = pending.operation.failure().into();
                return !pending.operation.read() && self.reread_before_change;
            }
        }
        false
    }
    fn install_list(
        &mut self,
        project: Option<String>,
        projects: Vec<ProjectDirectory>,
        skills: Vec<SkillView>,
        groups: Vec<(String, Vec<SkillView>)>,
    ) {
        if self.project != project {
            self.selected = 0;
        }
        self.loaded = true;
        self.reread_before_change = false;
        self.requested_project.clone_from(&project);
        self.project = project;
        self.projects = projects;
        self.skills = skills;
        self.all_projects = groups;
        if let Mode::Filter { project } = &mut self.mode {
            if Self::filter_index(&self.projects, project.as_deref()) == 0 {
                *project = None;
            }
        }
        if let Mode::Detail(target) = &self.mode {
            if self.detail_skill(target).is_none() {
                self.mode = Mode::List;
            } else if let Some(index) = self.target_row(target) {
                self.selected = index;
            }
        }
        self.selected = self.selected.min(self.rows().len().saturating_sub(1));
    }

    fn project_label(&self, project: &str) -> &str {
        self.projects
            .iter()
            .find(|p| p.id == project)
            .map_or("", |p| p.label.as_str())
    }

    fn place_label(&self, scope: SkillScope) -> &str {
        match scope {
            SkillScope::Personal => skill_scope_label(scope),
            SkillScope::Project => self
                .action_project()
                .map_or("", |id| self.project_label(id)),
        }
    }

    // A project's listing includes the personal copies for that project; display them
    // only once. Retain those views so a project's detail still has both copies.
    fn rows(&self) -> Vec<(&SkillView, SkillScope, Option<&str>)> {
        let project = self.project.as_deref();
        let mut rows = Vec::new();
        for scope in [SkillScope::Personal, SkillScope::Project] {
            rows.extend(
                self.skills
                    .iter()
                    .filter(|skill| skill.copies.iter().any(|copy| copy.scope == scope))
                    .map(|skill| (skill, scope, project)),
            );
        }
        for (project, skills) in &self.all_projects {
            rows.extend(
                skills
                    .iter()
                    .filter(|skill| {
                        skill
                            .copies
                            .iter()
                            .any(|copy| copy.scope == SkillScope::Project)
                    })
                    .map(|skill| (skill, SkillScope::Project, Some(project.as_str()))),
            );
        }
        rows
    }

    fn target_row(&self, target: &SkillTarget) -> Option<usize> {
        self.rows().iter().position(|(skill, scope, project)| {
            skill.name == target.name
                && *scope == target.scope
                && *project == target.project_directory_id.as_deref()
        })
    }

    fn detail_skill(&self, target: &SkillTarget) -> Option<&SkillView> {
        self.rows().into_iter().find_map(|(skill, _, project)| {
            (skill.name == target.name
                && project == target.project_directory_id.as_deref()
                && skill.copies.iter().any(|copy| copy.scope == target.scope))
            .then_some(skill)
        })
    }

    fn selected_copy(&self) -> Option<(&SkillView, SkillTarget)> {
        if let Mode::Detail(target) = &self.mode {
            return Some((self.detail_skill(target)?, target.clone()));
        }
        let (skill, scope, project) = *self.rows().get(self.selected)?;
        Some((
            skill,
            SkillTarget {
                name: skill.name.clone(),
                scope,
                project_directory_id: project.map(str::to_owned),
            },
        ))
    }

    fn action_project(&self) -> Option<&str> {
        if let Mode::Detail(target) = &self.mode {
            target.project_directory_id.as_deref()
        } else {
            self.rows().get(self.selected)?.2
        }
    }

    fn instructions(&self) -> Option<&str> {
        let Mode::Choose { found, index, .. } = &self.mode else {
            return None;
        };
        Some(found.get(*index)?.instructions.as_str())
    }

    fn input(&mut self, event: &Event) -> Option<Action> {
        let Event::Key(key) = event else {
            if let (Event::Paste(text), Mode::Source(editor)) = (event, &mut self.mode) {
                if editor.text().len() + text.len() <= 4096 {
                    editor.insert(text);
                }
            }
            return None;
        };
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && key.code == KeyCode::Char('q') {
            return Some(Action::Quit);
        }
        if self.pending.is_some() {
            return (key.code == KeyCode::Esc).then(|| {
                self.visible = false;
                Action::Closed
            });
        }
        if key.code == KeyCode::F(5) {
            let operation = if self.retry_more { self.more() } else { None };
            return Some(Action::Request(
                operation.unwrap_or_else(|| Operation::Load(self.project())),
            ));
        }
        if let Some(scroll) = &mut self.instruction_scroll {
            match key.code {
                KeyCode::Esc | KeyCode::Enter => self.instruction_scroll = None,
                KeyCode::Up => *scroll = scroll.saturating_sub(1),
                KeyCode::Down => *scroll = scroll.saturating_add(1),
                KeyCode::Home => *scroll = 0,
                _ => {}
            }
            return None;
        }
        if matches!(key.code, KeyCode::Up | KeyCode::Down | KeyCode::Esc)
            && !matches!(self.mode, Mode::Confirm(_))
        {
            self.status.clear();
        }
        match &mut self.mode {
            Mode::Confirm(_) => {
                let Mode::Confirm(operation) = std::mem::take(&mut self.mode) else {
                    return None;
                };
                match key.code {
                    KeyCode::Char('y') => return Some(Action::Request(operation)),
                    KeyCode::Char('n') | KeyCode::Esc => self.status.clear(),
                    _ => self.mode = Mode::Confirm(operation),
                }
                None
            }
            Mode::Source(editor) => {
                self.status.clear();
                match key.code {
                    KeyCode::Esc => self.mode = Mode::List,
                    KeyCode::Enter if !editor.text().trim().is_empty() => {
                        return Some(Action::Request(Operation::Preview(
                            editor.text().trim().to_owned(),
                        )))
                    }
                    KeyCode::Char('u') if ctrl => editor.clear(),
                    _ => super::input::edit_key(editor, key, 4096),
                }
                None
            }
            Mode::Choose {
                source,
                found,
                index,
                destination,
            } => {
                match key.code {
                    KeyCode::Esc => {
                        self.mode = Mode::List;
                        return None;
                    }
                    KeyCode::Up => {
                        *index = index.saturating_sub(1);
                        return None;
                    }
                    KeyCode::Down => {
                        *index = (*index + 1).min(found.len().saturating_sub(1));
                        return None;
                    }
                    KeyCode::Char('g') if key.modifiers.is_empty() => {
                        *destination = None;
                        self.status.clear();
                        return None;
                    }
                    KeyCode::Left | KeyCode::Right if !self.projects.is_empty() => {
                        let count = self.projects.len() + 1;
                        let current = self
                            .projects
                            .iter()
                            .position(|project| Some(&project.id) == destination.as_ref())
                            .map_or(0, |index| index + 1);
                        let step = if key.code == KeyCode::Left {
                            count - 1
                        } else {
                            1
                        };
                        let next = (current + step) % count;
                        *destination = next.checked_sub(1).map(|i| self.projects[i].id.clone());
                        self.status.clear();
                        return None;
                    }
                    KeyCode::Char('v') if found.get(*index).is_some() => {
                        self.instruction_scroll = Some(0);
                        return None;
                    }
                    KeyCode::Enter if !self.reread_before_change => {}
                    _ => return None,
                }
                if destination
                    .as_ref()
                    .is_some_and(|id| !self.projects.iter().any(|project| &project.id == id))
                {
                    self.status = "Choose another destination.".into();
                    return None;
                }
                let project_directory_id = destination.clone();
                let preview = found.get(*index)?;
                let request = InstallSkill {
                    source: source.clone(),
                    name: preview.name.clone(),
                    git_commit: preview.git_commit.clone(),
                    scope: if project_directory_id.is_some() {
                        SkillScope::Project
                    } else {
                        SkillScope::Personal
                    },
                    project_directory_id,
                };
                Some(Action::Request(Operation::Install(request)))
            }
            Mode::Filter { project } => {
                match key.code {
                    KeyCode::Up | KeyCode::Down => {
                        let index = Self::filter_index(&self.projects, project.as_deref());
                        let next = if key.code == KeyCode::Up {
                            index.saturating_sub(1)
                        } else {
                            (index + 1).min(self.projects.len())
                        };
                        *project = next
                            .checked_sub(1)
                            .and_then(|i| self.projects.get(i))
                            .map(|p| p.id.clone());
                    }
                    KeyCode::Esc => self.mode = Mode::List,
                    KeyCode::Enter => {
                        let selected = if let Some(id) = project {
                            let index = self.projects.iter().position(|p| p.id == *id)?;
                            Some(self.projects.get(index)?.id.clone())
                        } else {
                            None
                        };
                        self.mode = Mode::List;
                        return Some(Action::Request(Operation::Load(selected)));
                    }
                    _ => {}
                }
                None
            }
            Mode::Detail(target) => {
                match key.code {
                    KeyCode::Esc => self.mode = Mode::List,
                    KeyCode::Up | KeyCode::Down => {
                        let mut next = target.clone();
                        next.scope = other(next.scope);
                        if self.detail_skill(&next).is_some() {
                            if let Some(index) = self.target_row(&next) {
                                self.selected = index;
                            }
                            self.mode = Mode::Detail(next);
                        }
                    }
                    KeyCode::Enter => {}
                    _ => return self.list_key(key.code),
                }
                None
            }
            Mode::List => self.list_key(key.code),
        }
    }
    fn list_key(&mut self, code: KeyCode) -> Option<Action> {
        match code {
            KeyCode::Esc => {
                self.visible = false;
                return Some(Action::Closed);
            }
            KeyCode::Up => self.selected = self.selected.saturating_sub(1),
            KeyCode::Down => {
                self.selected = (self.selected + 1).min(self.rows().len().saturating_sub(1))
            }
            KeyCode::Char('f') => {
                self.mode = Mode::Filter {
                    project: self.project.clone(),
                };
            }
            KeyCode::Enter => {
                let (_, target) = self.selected_copy()?;
                self.mode = Mode::Detail(target);
            }
            KeyCode::Char('i') => {
                self.mode = Mode::Source(Editor::default());
                self.status = String::new();
            }
            KeyCode::F(6) if matches!(self.mode, Mode::List) && !self.reread_before_change => {
                return self.more().map(Action::Request);
            }
            KeyCode::Char(key @ ('e' | 'u' | 'm' | 'c' | 'd')) if !self.reread_before_change => {
                let (skill, target) = self.selected_copy()?;
                let scope = target.scope;
                let operation = match key {
                    'e' => Operation::Enable(SetSkillEnabled {
                        name: skill.name.clone(),
                        enabled: !skill.enabled,
                    }),
                    'u' => {
                        if !skill.copies.iter().any(|c| c.scope == scope && c.updatable) {
                            self.status = "That copy was not installed from a source.".into();
                            return None;
                        }
                        Operation::Update(target)
                    }
                    'd' => {
                        self.status = format!(
                            "Remove the {} copy of {}?",
                            self.place_label(scope),
                            skill.name
                        );
                        self.mode = Mode::Confirm(Operation::Remove(target));
                        return None;
                    }
                    _ => {
                        let to = other(scope);
                        if skill.copies.iter().any(|c| c.scope == to) {
                            self.status = "Both places already have this skill.".into();
                            return None;
                        }
                        if to == SkillScope::Project && target.project_directory_id.is_none() {
                            self.status = "Open a project first.".into();
                            return None;
                        }
                        Operation::Transfer(TransferSkill {
                            name: skill.name.clone(),
                            from: scope,
                            to,
                            project_directory_id: target.project_directory_id,
                            remove_original: key == 'm',
                        })
                    }
                };
                return Some(Action::Request(operation));
            }
            _ => {}
        }
        None
    }
}
