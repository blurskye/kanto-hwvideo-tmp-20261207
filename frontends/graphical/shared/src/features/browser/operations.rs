//! Typed browser requests for one viewer. A reply settles only when its client session
//! is still the live one, so a replaced machine, principal or workspace identity cannot
//! receive an old answer. The pane also checks its run generation before applying it.
use crate::{
    features::{
        draft::Edit,
        session::{Endpoint, OwnerIdentity},
        workspace::Scope,
    },
    models::AppState,
};
use kanto_client::{
    browser_sessions::BrowserSessionConnection,
    connection::{ClientError, ClientSession, Reply, ResourceContext},
};
use kanto_contracts::browser::{
    BrowserGrant, BrowserResult, BrowserSessionAction, BrowserSessionRequest, BrowserSessionView,
    BrowserVideoAnswer, BrowserVideoRequest,
};
use std::{cell::RefCell, rc::Rc};

pub(super) type Client = ClientSession<Endpoint>;
/// `Err` is a transport or identity failure. `Ok(Err(..))` is a refusal from the runtime.
pub(super) type Outcome<T> = Result<BrowserResult<T>, ClientError>;

/// Who the browser client speaks for. The browser belongs to the owner, not to a chat, so
/// only a machine, account or sign-in change starts a new client session. Chat-level
/// changes such as sending a message keep the stream, and with it the person's control.
#[derive(Clone, PartialEq)]
pub(super) struct Identity {
    binding: Option<OwnerIdentity>,
    account: Edit,
    runtime: Edit,
}

impl Identity {
    pub(super) fn capture(app: &AppState) -> Self {
        Self {
            binding: app.auth.owner_identity(),
            account: app.auth.selection_epoch.clone(),
            runtime: app.runtime.selection_epoch.clone(),
        }
    }
}

/// The client session for one identity. A new identity creates a new session, so replies
/// from the previous one never match.
#[derive(Default)]
pub(super) struct Sessions(RefCell<Option<(Identity, Rc<Client>)>>);

impl Sessions {
    pub(super) fn client(
        &self,
        endpoint: &Result<Endpoint, ClientError>,
        scope: &Scope,
        identity: &Identity,
    ) -> Result<Rc<Client>, ClientError> {
        let mut slot = self.0.borrow_mut();
        if let Some((known, client)) = slot.as_ref() {
            if known == identity {
                return Ok(client.clone());
            }
        }
        let client = Rc::new(ClientSession::new(
            endpoint.clone()?,
            ResourceContext {
                runtime_id: scope.runtime_id.clone(),
                principal_id: scope.principal_id.clone(),
                project_directory_id: None,
            },
        ));
        *slot = Some((identity.clone(), client.clone()));
        Ok(client)
    }
}

/// The identity one request was issued under.
#[derive(Clone)]
pub(super) struct Ticket {
    pub client: Rc<Client>,
    pub generation: u64,
}

impl Ticket {
    fn settle<T>(&self, reply: Reply<T>) -> Result<T, ClientError> {
        reply.into_current(&self.client)
    }
}

pub(super) async fn session(
    ticket: &Ticket,
    profile: String,
    action: BrowserSessionAction,
) -> Outcome<BrowserSessionView> {
    ticket.settle(
        ticket
            .client
            .browser_session(BrowserSessionRequest { profile, action })
            .await,
    )
}

pub(super) async fn grant(
    ticket: &Ticket,
    profile: String,
    grant: BrowserGrant,
) -> Outcome<BrowserGrant> {
    ticket.settle(ticket.client.set_browser_grant(profile, grant).await)
}

/// The picture and event stream for a running profile. Dropping it stops reading only.
pub(super) async fn events(
    ticket: &Ticket,
    profile: String,
) -> Result<<Endpoint as BrowserSessionConnection>::Events, ClientError> {
    ticket.settle(ticket.client.browser_session_stream(profile).await)
}

/// The runtime's answer to a live video offer for a running profile.
pub(super) async fn video(
    ticket: &Ticket,
    request: BrowserVideoRequest,
) -> Outcome<BrowserVideoAnswer> {
    ticket.settle(ticket.client.browser_session_video(request).await)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hiding_keeps_the_scope_but_project_machine_and_sign_out_end_it() {
        let mut app = AppState::default();
        app.auth.binding = Some(kanto_contracts::identity::SessionBinding {
            runtime_id: "a".repeat(32),
            principal_id: "owner".into(),
            session_id: "b".repeat(64),
        });
        let scope = Scope::capture(&app).unwrap();
        app.workspace.toggle(scope.clone());
        app.workspace.toggle(scope.clone());
        assert!(
            scope.current(&app),
            "panel visibility does not end the connection"
        );
        app.projects.selected_id = Some("other-project".into());
        assert!(!scope.current(&app));
        app.projects.selected_id = None;
        assert!(scope.current(&app));
        app.auth.binding.as_mut().unwrap().runtime_id = "c".repeat(32);
        assert!(!scope.current(&app));
        app.auth.binding = None;
        assert!(!scope.current(&app));
    }

    #[test]
    fn sending_in_a_chat_keeps_the_browser_client() {
        let mut app = AppState::default();
        let before = Identity::capture(&app);
        app.chat.attachment_epoch += 1;
        app.chat.selected_chat = 7;
        app.projects.selected_id = Some("project".into());
        assert!(Identity::capture(&app) == before);
        app.auth.selection_epoch = Edit::default();
        assert!(Identity::capture(&app) != before);
    }
}
