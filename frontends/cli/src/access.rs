//! Terminal next-send choices, not backend grants or admitted authority.
use crate::connection::Session;
use kanto_client::{connection::ClientError, conversations::ConversationConnection};
use kanto_contracts::runs::access::AccessScope;

pub(crate) const HELP: &str = "Read only: no edits or commands. Workspace write: edit files, run commands and use the web. Auto-review: a reviewer checks risky commands. Full access: anything on this machine.";

pub(crate) fn parse(value: &str) -> Result<AccessScope, String> {
    match value {
        "readonly" => Ok(AccessScope::ReadOnly),
        "workspace-write" => Ok(AccessScope::WorkspaceWrite),
        "auto-review" => Ok(AccessScope::AutoReview),
        "full-access" => Ok(AccessScope::FullAccess),
        _ => Err("Access must be readonly, workspace-write, auto-review or full-access.".into()),
    }
}

pub(crate) fn label(scope: AccessScope) -> &'static str {
    match scope {
        AccessScope::ReadOnly => "readonly",
        AccessScope::WorkspaceWrite => "workspace-write",
        AccessScope::AutoReview => "auto-review",
        AccessScope::FullAccess => "full-access",
    }
}

/// Captured before awaits. A missing explicit pin means read the target chat's
/// saved choice, not silently replace it with the new-chat default. This value
/// is retained with uncertain submissions and never changed by selector edits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct NextRunAccess {
    pub chat_id: i64,
    pub requested: Option<AccessScope>,
}

impl NextRunAccess {
    pub fn resolve(self, saved: Option<AccessScope>) -> AccessScope {
        self.requested.or(saved).unwrap_or_default()
    }

    /// Admission saves the captured access with the accepted model. Preparation
    /// only reads inherited preferences; a failed read has no write to reconcile.
    pub async fn prepare(self, session: &Session) -> Result<AccessScope, ClientError> {
        if self.chat_id < 0 {
            return Err(ClientError::InvalidRequest);
        }
        if let Some(scope) = self.requested {
            return Ok(scope);
        }
        let saved = if self.chat_id > 0 {
            let result = session.connection().load_chat_runtime(self.chat_id).await;
            session
                .reply(result)
                .into_current(session)?
                .and_then(|row| row.access_scope)
        } else {
            None
        };
        Ok(self.resolve(saved))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn access_default_saved_and_explicit_choices_are_distinct() {
        let inherited = NextRunAccess {
            chat_id: 7,
            requested: None,
        };
        assert_eq!(inherited.resolve(None), AccessScope::WorkspaceWrite);
        assert_eq!(
            inherited.resolve(Some(AccessScope::ReadOnly)),
            AccessScope::ReadOnly
        );
        assert_eq!(
            inherited.resolve(Some(AccessScope::FullAccess)),
            AccessScope::FullAccess
        );
        for scope in [
            AccessScope::ReadOnly,
            AccessScope::WorkspaceWrite,
            AccessScope::FullAccess,
        ] {
            assert_eq!(
                NextRunAccess {
                    requested: Some(scope),
                    ..inherited
                }
                .resolve(Some(AccessScope::ReadOnly)),
                scope
            );
        }
    }

    #[test]
    fn access_capture_does_not_follow_later_selector_edits() {
        let mut selected = Some(AccessScope::ReadOnly);
        let captured = NextRunAccess {
            chat_id: 7,
            requested: selected,
        };
        selected = Some(AccessScope::FullAccess);
        assert_eq!(
            captured.resolve(Some(AccessScope::WorkspaceWrite)),
            AccessScope::ReadOnly
        );
        assert_eq!(selected, Some(AccessScope::FullAccess));
    }
}
