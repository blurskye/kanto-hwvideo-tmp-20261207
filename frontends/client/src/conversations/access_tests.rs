use super::*;
use crate::in_process::{InProcessBody, InProcessConnection};
use std::{cell::RefCell, rc::Rc};

#[tokio::test]
async fn access_uses_only_the_dedicated_typed_envelope_and_propagates_failure() {
    let calls = Rc::new(RefCell::new(Vec::new()));
    let captured = calls.clone();
    let connection = InProcessConnection::from_dispatch(move |path, body, streaming| {
        captured
            .borrow_mut()
            .push((path.to_owned(), body, streaming));
        Box::pin(async { Err(ClientError::Forbidden) })
    });
    assert_eq!(
        connection
            .save_chat_access(0, AccessScope::FullAccess)
            .await,
        Err(ClientError::InvalidRequest)
    );
    assert!(calls.borrow().is_empty());
    assert_eq!(
        connection.save_chat_access(7, AccessScope::ReadOnly).await,
        Err(ClientError::Forbidden)
    );
    assert_eq!(
        *calls.borrow(),
        vec![(
            "/api/conversations/access".into(),
            json!({"request": {"chat_id": 7, "access_scope": "read_only"}}),
            false,
        )]
    );
}

#[tokio::test]
async fn access_requires_an_actual_unit_acknowledgement_and_keeps_session_epoch() {
    let connection = InProcessConnection::from_dispatch(|_, _, _| {
        Box::pin(async { Ok(InProcessBody::from_bytes(b"null".to_vec())) })
    });
    let context = crate::connection::ResourceContext {
        runtime_id: "machine".into(),
        principal_id: "owner".into(),
        project_directory_id: None,
    };
    let captured = crate::connection::ClientSession::new(connection.clone(), context.clone());
    let save = || async {
        captured.reply(
            captured
                .connection()
                .save_chat_access(7, AccessScope::WorkspaceWrite)
                .await,
        )
    };
    assert_eq!(save().await.into_current(&captured), Ok(()));
    let reply = save().await;
    let current = crate::connection::ClientSession::new(connection, context);
    assert_eq!(reply.into_current(&current), Err(ClientError::StaleContext));
    let malformed = InProcessConnection::from_dispatch(|_, _, _| {
        Box::pin(async { Ok(InProcessBody::from_bytes(b"{}".to_vec())) })
    });
    assert_eq!(
        malformed
            .save_chat_access(7, AccessScope::WorkspaceWrite)
            .await,
        Err(ClientError::InvalidResponse)
    );
}
