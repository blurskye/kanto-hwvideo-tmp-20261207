//! Pending next-send access preparation retains its original chat/session.
use crate::access::NextRunAccess;
use crate::connection::Session;
use crate::tui::events::{RequestOwner, TabId};
use kanto_client::connection::ClientError;
use kanto_contracts::runs::access::AccessScope;

pub(crate) struct AccessRequest {
    pub owner: RequestOwner,
    pub choice: NextRunAccess,
    generation: u64,
}
pub(crate) struct AccessReply {
    pub owner: RequestOwner,
    pub choice: NextRunAccess,
    generation: u64,
    pub result: Result<AccessScope, ClientError>,
}
impl AccessRequest {
    /// Explicit send preparation only. Selector opening/selection must not call
    /// this. Dedicated saved-choice writes and new-chat admission stay unchanged.
    pub(crate) async fn save(self) -> AccessReply {
        let result = self.choice.prepare(&self.owner.session).await;
        AccessReply {
            owner: self.owner,
            choice: self.choice,
            generation: self.generation,
            result,
        }
    }
}

#[derive(Default)]
pub(crate) struct AccessSelection {
    pending: Option<(RequestOwner, NextRunAccess, u64)>,
    generation: u64,
    prepared: Option<(RequestOwner, AccessScope)>,
    error: Option<ClientError>,
}
impl AccessSelection {
    pub(crate) fn pending(&self) -> bool {
        self.pending.is_some()
    }
    pub(crate) fn prepared(&self) -> Option<AccessScope> {
        self.prepared.as_ref().map(|(_, scope)| *scope)
    }
    pub(crate) fn error(&self) -> Option<&ClientError> {
        self.error.as_ref()
    }
    pub(crate) fn can_send(&self) -> bool {
        !self.pending() && self.error.is_none() && self.prepared.is_some()
    }

    /// One matching send receipt consumes preparation exactly once. This is not
    /// authority: start_run still goes through backend admission/revalidation.
    pub(crate) fn take_prepared(
        &mut self,
        tab: TabId,
        current: &Session,
        selection_generation: u64,
        chat_id: i64,
    ) -> Option<AccessScope> {
        let (owner, _) = self.prepared.as_ref()?;
        if owner.source_chat != chat_id
            || !owner.is_current(tab, current, selection_generation, owner.request_generation)
        {
            return None;
        }
        self.prepared.take().map(|(_, scope)| scope)
    }

    /// Captures before awaits. No pin change here and no optimistic success.
    /// Existing/newer draft selections must remain separate from this receipt.
    pub(crate) fn begin(
        &mut self,
        choice: NextRunAccess,
        owner: RequestOwner,
    ) -> Result<AccessRequest, ClientError> {
        if self.pending() {
            return Err(ClientError::Conflict);
        }
        if choice.chat_id < 0 || choice.chat_id != owner.source_chat {
            return Err(ClientError::InvalidRequest);
        }
        self.generation = self
            .generation
            .checked_add(1)
            .ok_or(ClientError::InvalidRequest)?;
        self.prepared = None;
        self.error = None;
        self.pending = Some((owner.clone(), choice, self.generation));
        Ok(AccessRequest {
            owner,
            choice,
            generation: self.generation,
        })
    }

    pub(crate) fn apply(
        &mut self,
        reply: AccessReply,
        tab: TabId,
        current: &Session,
        selection_generation: u64,
        chat_id: i64,
    ) -> bool {
        let Some((owner, choice, generation)) = &self.pending else {
            return false;
        };
        if reply.generation != *generation
            || reply.choice != *choice
            || reply.owner.source_chat != chat_id
            || reply.choice.chat_id != chat_id
            || !reply
                .owner
                .is_current(tab, current, selection_generation, owner.request_generation)
            || !owner.is_current(
                tab,
                current,
                selection_generation,
                reply.owner.request_generation,
            )
        {
            return false;
        }
        self.pending = None;
        match reply.result {
            Ok(scope)
                if reply
                    .choice
                    .requested
                    .is_none_or(|requested| requested == scope) =>
            {
                self.prepared = Some((reply.owner, scope));
                self.error = None;
            }
            Ok(_) => {
                self.prepared = None;
                self.error = Some(ClientError::InvalidResponse);
            }
            Err(error) => {
                self.prepared = None;
                self.error = Some(error);
            }
        }
        true
    }

    /// Explicit owner invalidation; a previously dispatched save may still have
    /// applied at its captured origin. Never promise rollback or auto-retry.
    pub(crate) fn invalidate(&mut self) {
        self.pending = None;
        self.prepared = None;
        self.error = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_client::{connection::ResourceContext, http::HttpConnection};
    fn session() -> Session {
        Session::new(
            HttpConnection::new("http://localhost:8192", "fixture-token")
                .unwrap()
                .into(),
            ResourceContext {
                runtime_id: "fixture".into(),
                principal_id: "fixture".into(),
                project_directory_id: None,
            },
        )
    }
    fn owner(session: &Session) -> RequestOwner {
        RequestOwner::capture(TabId(1), session, 7, 3, 22)
    }
    fn reply(request: AccessRequest, result: Result<AccessScope, ClientError>) -> AccessReply {
        AccessReply {
            owner: request.owner,
            choice: request.choice,
            generation: request.generation,
            result,
        }
    }
    #[test]
    fn pending_failed_access_never_becomes_full_access_or_allows_send() {
        let session = session();
        let mut selection = AccessSelection::default();
        let choice = NextRunAccess {
            chat_id: 22,
            requested: Some(AccessScope::FullAccess),
        };
        let request = selection.begin(choice, owner(&session)).unwrap();
        assert!(selection.pending());
        assert!(!selection.can_send());
        assert!(matches!(
            selection.begin(choice, owner(&session)),
            Err(ClientError::Conflict)
        ));
        assert!(selection.apply(
            reply(request, Err(ClientError::Offline)),
            TabId(1),
            &session,
            7,
            22
        ));
        assert_eq!(selection.prepared(), None);
        assert_eq!(selection.error(), Some(&ClientError::Offline));
        assert!(!selection.can_send());
    }
    #[test]
    fn access_result_is_captured_and_rejects_new_session_chat_tab_and_generation() {
        for mismatch in 0..4 {
            let session = session();
            let fresh = Session::new(session.connection().clone(), session.context().clone());
            let mut selection = AccessSelection::default();
            let choice = NextRunAccess {
                chat_id: 22,
                requested: Some(AccessScope::ReadOnly),
            };
            let request = selection.begin(choice, owner(&session)).unwrap();
            assert!(!selection.apply(
                reply(request, Ok(AccessScope::ReadOnly)),
                if mismatch == 1 { TabId(2) } else { TabId(1) },
                if mismatch == 0 { &fresh } else { &session },
                if mismatch == 2 { 8 } else { 7 },
                if mismatch == 3 { 23 } else { 22 }
            ));
            assert!(selection.pending());
            assert!(!selection.can_send());
        }
    }
    #[test]
    fn invalidated_reopened_access_cannot_accept_old_success_or_invalid_broader_result() {
        let session = session();
        let mut selection = AccessSelection::default();
        let choice = NextRunAccess {
            chat_id: 22,
            requested: Some(AccessScope::ReadOnly),
        };
        let old = selection.begin(choice, owner(&session)).unwrap();
        selection.invalidate();
        let current = selection.begin(choice, owner(&session)).unwrap();
        assert!(!selection.apply(
            reply(old, Ok(AccessScope::ReadOnly)),
            TabId(1),
            &session,
            7,
            22
        ));
        assert!(selection.apply(
            reply(current, Ok(AccessScope::FullAccess)),
            TabId(1),
            &session,
            7,
            22
        ));
        assert_eq!(selection.prepared(), None);
        assert_eq!(selection.error(), Some(&ClientError::InvalidResponse));
    }
    #[test]
    fn matching_access_preparation_allows_only_the_captured_next_send() {
        let session = session();
        let mut selection = AccessSelection::default();
        let request = selection
            .begin(
                NextRunAccess {
                    chat_id: 22,
                    requested: Some(AccessScope::WorkspaceWrite),
                },
                owner(&session),
            )
            .unwrap();
        assert!(selection.apply(
            reply(request, Ok(AccessScope::WorkspaceWrite)),
            TabId(1),
            &session,
            7,
            22
        ));
        assert_eq!(selection.prepared(), Some(AccessScope::WorkspaceWrite));
        assert!(selection.can_send());
        assert_eq!(selection.take_prepared(TabId(2), &session, 7, 22), None);
        assert_eq!(
            selection.take_prepared(TabId(1), &session, 7, 22),
            Some(AccessScope::WorkspaceWrite)
        );
        assert_eq!(selection.take_prepared(TabId(1), &session, 7, 22), None);
        assert!(!selection.can_send());
    }
}
