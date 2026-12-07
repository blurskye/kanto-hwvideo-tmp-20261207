//! Captured context response validation. Observation is never write authority.
use super::GitScope;
use kanto_contracts::projects::git::context::{
    GitHeadState, GitMetadataIdentity, GitObjectFormat, GitRepositoryContext, GitRepositoryLayout,
};

fn identity_valid(identity: &GitMetadataIdentity) -> bool {
    !identity.id.is_empty() && !identity.id.chars().any(char::is_control)
}

pub(super) fn valid_reply(scope: &GitScope, view: &GitRepositoryContext) -> bool {
    if &view.scope != scope
        || view.state.len() != 64
        || !view
            .state
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        || !identity_valid(&view.git_directory)
        || !identity_valid(&view.common_directory)
        || !identity_valid(&view.index)
        || (view.layout == GitRepositoryLayout::Bare) != view.worktree.is_none()
        || view
            .worktree
            .as_ref()
            .is_some_and(|identity| !identity_valid(identity))
    {
        return false;
    }
    match &view.head {
        GitHeadState::Attached { object_id, .. } | GitHeadState::Detached { object_id } => {
            let width = view.facts.as_ref().map(|facts| match facts.object_format {
                GitObjectFormat::Sha1 => 40,
                GitObjectFormat::Sha256 => 64,
            });
            width.is_none_or(|width| object_id.len() == width)
                && matches!(object_id.len(), 40 | 64)
                && object_id
                    .bytes()
                    .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        }
        GitHeadState::Unborn { reference } => {
            reference.starts_with("refs/heads/") && reference.len() > "refs/heads/".len()
        }
        GitHeadState::Unavailable => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_contracts::projects::git::context::{GitRepositoryFacts, GitVersionPolicy};

    fn context() -> GitRepositoryContext {
        let identity = |id: &str| GitMetadataIdentity {
            id: id.into(),
            display_path: "/display-only".into(),
        };
        GitRepositoryContext {
            scope: GitScope {
                runtime_id: "runtime".into(),
                project_directory_id: "project".into(),
                chat_id: Some(7),
            },
            state: "a".repeat(64),
            layout: GitRepositoryLayout::Ordinary,
            worktree: Some(identity("worktree")),
            git_directory: identity("git"),
            common_directory: identity("common"),
            index: identity("index"),
            installed_git: "git version 2.54.0".into(),
            version_policy: GitVersionPolicy::Git254OrNewer,
            head: GitHeadState::Unborn {
                reference: "refs/heads/main".into(),
            },
            local_branches: Some(vec![]),
            facts: Some(GitRepositoryFacts {
                object_format: GitObjectFormat::Sha1,
                shallow: false,
                promisor_remotes: vec![],
                promisor_packs: false,
                sparse_checkout: false,
                sparse_cone: None,
                sparse_index: false,
                worktree_config: false,
                has_linked_worktrees: false,
            }),
            active_operations: vec![],
            capabilities: vec![],
            notices: vec![],
        }
    }

    #[test]
    fn context_reply_requires_exact_scope_observation_and_metadata_identity() {
        let original = context();
        let scope = original.scope.clone();
        assert!(valid_reply(&scope, &original));
        let mut view = original.clone();
        view.scope.runtime_id = "foreign".into();
        assert!(!valid_reply(&scope, &view));
        let mut view = original.clone();
        view.state = "A".repeat(64);
        assert!(!valid_reply(&scope, &view));
        let mut view = original.clone();
        view.common_directory.id.clear();
        assert!(!valid_reply(&scope, &view));
        let mut view = original.clone();
        view.index.id.push('\0');
        assert!(!valid_reply(&scope, &view));
        let mut view = original.clone();
        view.worktree = None;
        assert!(!valid_reply(&scope, &view));
        let mut view = original;
        view.layout = GitRepositoryLayout::Bare;
        assert!(!valid_reply(&scope, &view));
        view.worktree = None;
        assert!(valid_reply(&scope, &view));
    }

    #[test]
    fn head_object_identity_keeps_observed_format_and_unavailable_distinct() {
        let mut view = context();
        let scope = view.scope.clone();
        view.head = GitHeadState::Detached {
            object_id: "b".repeat(40),
        };
        assert!(valid_reply(&scope, &view));
        view.head = GitHeadState::Detached {
            object_id: "b".repeat(64),
        };
        assert!(!valid_reply(&scope, &view));
        view.facts.as_mut().unwrap().object_format = GitObjectFormat::Sha256;
        assert!(valid_reply(&scope, &view));
        view.head = GitHeadState::Detached {
            object_id: "B".repeat(64),
        };
        assert!(!valid_reply(&scope, &view));
        view.head = GitHeadState::Unavailable;
        view.facts = None;
        assert!(valid_reply(&scope, &view));
    }
}
