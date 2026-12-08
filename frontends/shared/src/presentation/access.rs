//! Shared names and descriptions for the four chat access levels.

use kanto_contracts::runs::access::AccessScope;

pub const ACCESS_ORDER: [AccessScope; 4] = [
    AccessScope::ReadOnly,
    AccessScope::WorkspaceWrite,
    AccessScope::AutoReview,
    AccessScope::FullAccess,
];

pub const fn title(scope: AccessScope) -> &'static str {
    match scope {
        AccessScope::ReadOnly => "Read only",
        AccessScope::WorkspaceWrite => "Workspace write",
        AccessScope::AutoReview => "Auto-review",
        AccessScope::FullAccess => "Full access",
    }
}

pub const fn hint(scope: AccessScope) -> &'static str {
    match scope {
        AccessScope::ReadOnly => "Reads the project. Can’t change anything.",
        AccessScope::WorkspaceWrite => "Edits project files. Approved network access is separate.",
        AccessScope::AutoReview => {
            "Works anywhere on this computer. A reviewer agent blocks risky commands."
        }
        AccessScope::FullAccess => "Works anywhere on this computer. Nothing is checked.",
    }
}

pub const fn short(scope: AccessScope) -> &'static str {
    match scope {
        AccessScope::ReadOnly => "Read only",
        AccessScope::WorkspaceWrite => "Project edits",
        AccessScope::AutoReview => "Reviewed",
        AccessScope::FullAccess => "Anywhere",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn access_levels_have_the_mock_words_in_menu_order() {
        assert_eq!(
            ACCESS_ORDER.map(|scope| (scope, title(scope), hint(scope), short(scope))),
            [
                (
                    AccessScope::ReadOnly,
                    "Read only",
                    "Reads the project. Can’t change anything.",
                    "Read only",
                ),
                (
                    AccessScope::WorkspaceWrite,
                    "Workspace write",
                    "Edits project files. Approved network access is separate.",
                    "Project edits",
                ),
                (
                    AccessScope::AutoReview,
                    "Auto-review",
                    "Works anywhere on this computer. A reviewer agent blocks risky commands.",
                    "Reviewed",
                ),
                (
                    AccessScope::FullAccess,
                    "Full access",
                    "Works anywhere on this computer. Nothing is checked.",
                    "Anywhere",
                ),
            ]
        );
    }
}
