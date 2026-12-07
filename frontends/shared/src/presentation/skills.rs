//! Where a skill lives, as the graphical skills settings name it.

use kanto_contracts::skills::SkillScope;

/// The name of a skill's folder: the personal folders, or the project's own.
pub fn skill_scope_label(scope: SkillScope) -> &'static str {
    match scope {
        SkillScope::Personal => "Global",
        SkillScope::Project => "This project",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_personal_skill_location_is_labeled_global() {
        assert_eq!(skill_scope_label(SkillScope::Personal), "Global");
        assert_eq!(skill_scope_label(SkillScope::Project), "This project");
    }
}
