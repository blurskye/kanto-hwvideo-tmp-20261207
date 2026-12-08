//! Skills and agent files found on disk, shown in Settings.
mod file_agents;
mod page;
mod settings;

pub(crate) use file_agents::FileAgentsSection;
pub(crate) use page::SkillsPage;

fn scope_label(scope: kanto_contracts::skills::SkillScope) -> &'static str {
    use kanto_contracts::skills::SkillScope;
    match scope {
        SkillScope::Personal => "Yours",
        SkillScope::Project => "This project",
    }
}
