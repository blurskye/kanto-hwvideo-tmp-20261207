//! Disposable typed transport fixtures. No provider, installation or OS access.
use super::*;
use kanto_client::{
    connection::{ClientSession, ResourceContext},
    in_process::{InProcessBody, InProcessConnection},
};
use kanto_contracts::identity::AuthStatus;
use std::{cell::RefCell, rc::Rc};

pub(crate) fn paired_status(runtime: &str, principal: &str) -> AuthStatus {
    AuthStatus {
        has_password: false,
        setup_required: false,
        authenticated: true,
        principal_id: Some(principal.into()),
        username: None,
        runtime_id: runtime.into(),
        binding: None,
    }
}
pub(crate) fn endpoint(
    status: Rc<RefCell<AuthStatus>>,
    calls: Rc<RefCell<Vec<String>>>,
) -> Endpoint {
    InProcessConnection::from_dispatch(move |path, _, streaming| {
        assert!(!streaming);
        calls.borrow_mut().push(path.into());
        let result = if path == "/api/auth/status" {
            Ok(serde_json::to_vec(&*status.borrow()).unwrap())
        } else {
            Err(ClientError::Incompatible)
        };
        Box::pin(async move { result.map(InProcessBody::from_bytes) })
    })
}
pub(crate) fn session(
    endpoint: Endpoint,
    runtime: &str,
    principal: &str,
) -> Rc<ClientSession<Endpoint>> {
    Rc::new(ClientSession::new(
        endpoint,
        ResourceContext {
            runtime_id: runtime.into(),
            principal_id: principal.into(),
            project_directory_id: None,
        },
    ))
}
