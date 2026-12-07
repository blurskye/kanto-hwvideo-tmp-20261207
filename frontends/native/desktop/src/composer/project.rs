//! The project rows of the project | access panel, from the directory identities the runtime
//! returns, with Chat (no project: the chat's scratch folder) first.
use super::{Composer, ComposerEvent, Menu};
use gpui::{App, Context};
use kanto_contracts::projects::ProjectTarget;

/// A chat without a project works in its own scratch folder, a temp folder named Chat.
pub(super) const CHAT: &str = "Chat";

/// The pill's project label: the project's name, or Chat.
pub(super) fn project_label(project: Option<&str>) -> &str {
    project.unwrap_or(CHAT)
}

impl Composer {
    pub(super) fn project_choices(&self, cx: &App) -> Vec<ProjectChoice> {
        if self.state.project_loading {
            return Vec::new();
        }
        let query = self.search.read(cx).text().trim().to_lowercase();
        // Chat: the chat's own scratch folder, where a chat without a project works.
        let mut rows = vec![ProjectChoice {
            name: CHAT.to_owned(),
            hint: self.state.scratch.as_deref().map(home_relative),
            record: None,
            target: ProjectTarget::Default,
        }];
        rows.extend(
            self.state
                .projects
                .iter()
                .flatten()
                .map(|project| ProjectChoice {
                    name: project.label.clone(),
                    hint: Some(home_relative(&project.path)),
                    record: project.record_id,
                    target: ProjectTarget::Registered(project.id.clone()),
                }),
        );
        rows.into_iter()
            .filter(|row| {
                row.name.to_lowercase().contains(&query)
                    || row
                        .hint
                        .as_deref()
                        .is_some_and(|hint| hint.to_lowercase().contains(&query))
            })
            .collect()
    }

    /// The chat's own project's row, or Chat for a chat without one.
    pub(super) fn is_current_project(&self, choice: &ProjectChoice) -> bool {
        match choice.target {
            ProjectTarget::Default => self.state.project_id.is_none(),
            _ => choice.record.is_some() && choice.record == self.state.project_id,
        }
    }

    /// Enter in the search: the highlighted project, or Add project… after the last one.
    pub(super) fn submit_project(&mut self, cx: &mut Context<Self>) {
        if self.state.project_load_failed {
            cx.emit(ComposerEvent::ProjectsOpened);
            return;
        }
        let choices = self.project_choices(cx);
        if self.highlighted == choices.len() {
            self.add_project(cx);
        } else if let Some(choice) = choices.into_iter().nth(self.highlighted) {
            let current = self.is_current_project(&choice);
            self.pick_place(choice.target, current, cx);
        }
    }

    pub(crate) fn project_selected(&mut self, cx: &mut Context<Self>) {
        if self.menu == Some(Menu::Project) {
            self.menu = None;
            self.focus_input = true;
            cx.notify();
        }
    }
}

/// One row of the project picker: the name, the folder as a quieter hint, and what picking it
/// asks the runtime for.
pub(super) struct ProjectChoice {
    pub name: String,
    pub hint: Option<String>,
    /// The saved project this folder belongs to, if any.
    pub record: Option<i64>,
    pub target: ProjectTarget,
}

/// Shows a path under a home folder as `~/…`, as the web picker does. The app has no home path
/// from the machine, so it reads this computer's home folder and the usual home roots.
pub(crate) fn home_relative(path: &str) -> String {
    let home = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .unwrap_or_default();
    let home = home.trim_end_matches(['/', '\\']);
    if !home.is_empty() {
        if let Some(rest) = path
            .strip_prefix(home)
            .and_then(|rest| rest.strip_prefix('/').or_else(|| rest.strip_prefix('\\')))
            .filter(|rest| !rest.is_empty())
        {
            return format!("~/{}", rest.replace('\\', "/"));
        }
    }
    if let Some(rest) = path.strip_prefix("/root/") {
        return format!("~/{rest}");
    }
    for root in ["/home/", "/Users/"] {
        if let Some((user, rest)) = path
            .strip_prefix(root)
            .and_then(|tail| tail.split_once('/'))
        {
            if !user.is_empty() {
                return format!("~/{rest}");
            }
        }
    }
    path.to_owned()
}

#[cfg(test)]
mod tests {
    use super::{home_relative, project_label};

    #[test]
    fn the_pill_names_the_project_or_says_there_is_none() {
        assert_eq!(project_label(Some("kanto")), "kanto");
        assert_eq!(project_label(None), "Chat");
    }

    #[test]
    fn home_paths_read_as_tilde() {
        assert_eq!(home_relative("/home/me/dev/kanto"), "~/dev/kanto");
        assert_eq!(home_relative("/Users/me/kanto"), "~/kanto");
        assert_eq!(home_relative("/root/work"), "~/work");
        assert_eq!(home_relative("/srv/kanto"), "/srv/kanto");
        assert_eq!(home_relative("/home/me"), "/home/me");
    }
}
