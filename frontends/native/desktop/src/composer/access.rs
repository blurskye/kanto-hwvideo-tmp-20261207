//! The access levels the project | access panel's Access column lists, with their names and
//! the scope each one gives runs in this chat.

use kanto_contracts::runs::access::AccessScope;

pub(super) const LEVELS: [AccessScope; 4] = [
    AccessScope::ReadOnly,
    AccessScope::WorkspaceWrite,
    AccessScope::AutoReview,
    AccessScope::FullAccess,
];

pub(super) fn access_label(scope: AccessScope) -> &'static str {
    match scope {
        AccessScope::ReadOnly => "Read only",
        AccessScope::WorkspaceWrite => "Workspace write",
        AccessScope::AutoReview => "Auto-review",
        AccessScope::FullAccess => "Full access",
    }
}

/// The pill's name for a level: the project already says where, so Workspace write is Write.
pub(super) fn pill_label(scope: AccessScope) -> &'static str {
    match scope {
        AccessScope::WorkspaceWrite => "Write",
        scope => access_label(scope),
    }
}

pub(super) fn hint(scope: AccessScope) -> &'static str {
    match scope {
        AccessScope::ReadOnly => "Changes nothing",
        AccessScope::WorkspaceWrite => "Only inside the project",
        AccessScope::AutoReview => "A reviewer blocks risky steps",
        AccessScope::FullAccess => "No limits",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pill_says_write_and_the_panel_the_full_name() {
        assert_eq!(pill_label(AccessScope::WorkspaceWrite), "Write");
        assert_eq!(access_label(AccessScope::WorkspaceWrite), "Workspace write");
        assert_eq!(pill_label(AccessScope::ReadOnly), "Read only");
        assert_eq!(pill_label(AccessScope::AutoReview), "Auto-review");
        assert_eq!(pill_label(AccessScope::FullAccess), "Full access");
    }
}
