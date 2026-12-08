//! Requested restrictions on an already-authorized run, never new grants.
//! WorkspaceWrite adds project edits and commands to ReadOnly. AutoReview and
//! FullAccess allow unconfined tools; AutoReview reviews non-allowlisted commands.
use serde::{Deserialize, Serialize};

#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AccessScope {
    ReadOnly,
    #[default]
    WorkspaceWrite,
    AutoReview,
    FullAccess,
}

/// Column-only chat preference mutation; contains no runtime/model or admitted
/// authority snapshot. Ingress establishes the principal and owning machine.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ChatAccessChoice {
    pub chat_id: i64,
    pub access_scope: AccessScope,
}

impl AccessScope {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "read_only",
            Self::WorkspaceWrite => "workspace_write",
            Self::AutoReview => "auto_review",
            Self::FullAccess => "full_access",
        }
    }

    pub const fn permits_unconfined_tools(self) -> bool {
        matches!(self, Self::AutoReview | Self::FullAccess)
    }

    /// Delegation can retain or narrow restrictions, never remove them.
    pub const fn permits_child(self, child: Self) -> bool {
        match self {
            Self::ReadOnly => matches!(child, Self::ReadOnly),
            Self::WorkspaceWrite => matches!(child, Self::ReadOnly | Self::WorkspaceWrite),
            Self::AutoReview => !matches!(child, Self::FullAccess),
            Self::FullAccess => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_values_and_default_are_restrictions_not_unknown_grants() {
        assert_eq!(AccessScope::default(), AccessScope::WorkspaceWrite);
        for scope in [
            AccessScope::ReadOnly,
            AccessScope::WorkspaceWrite,
            AccessScope::AutoReview,
            AccessScope::FullAccess,
        ] {
            let encoded = serde_json::to_string(&scope).unwrap();
            assert_eq!(encoded, format!("\"{}\"", scope.as_str()));
            assert_eq!(
                serde_json::from_str::<AccessScope>(&encoded).unwrap(),
                scope
            );
        }
        assert!(serde_json::from_str::<AccessScope>("\"project_only\"").is_err());
        assert!(serde_json::from_str::<AccessScope>("\"auto\"").is_err());
        assert!(serde_json::from_str::<AccessScope>("\"admin\"").is_err());
    }

    #[test]
    fn preference_mutation_is_explicit_and_cannot_carry_backend_or_model_fields() {
        assert!(
            serde_json::from_value::<ChatAccessChoice>(serde_json::json!({"chat_id":1})).is_err()
        );
        for field in [
            "execution_principal",
            "model_id",
            "configuration",
            "instructions",
        ] {
            let mut value = serde_json::json!({"chat_id":1,"access_scope":"workspace_write"});
            value[field] = serde_json::json!("forged");
            assert!(serde_json::from_value::<ChatAccessChoice>(value).is_err());
        }
    }

    #[test]
    fn every_child_scope_is_equal_or_narrower() {
        use AccessScope::*;
        for (parent, allowed) in [
            (ReadOnly, vec![ReadOnly]),
            (WorkspaceWrite, vec![ReadOnly, WorkspaceWrite]),
            (AutoReview, vec![ReadOnly, WorkspaceWrite, AutoReview]),
            (
                FullAccess,
                vec![ReadOnly, WorkspaceWrite, AutoReview, FullAccess],
            ),
        ] {
            for child in [ReadOnly, WorkspaceWrite, AutoReview, FullAccess] {
                assert_eq!(parent.permits_child(child), allowed.contains(&child));
            }
        }
    }
}
