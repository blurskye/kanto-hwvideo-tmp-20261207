use super::*;

#[test]
fn paired_status_cannot_be_a_cookie_profile_or_anonymous_identity() {
    let runtime = "a".repeat(32);
    let mut status = AuthStatus {
        has_password: false,
        setup_required: false,
        authenticated: true,
        runtime_id: runtime.clone(),
        principal_id: Some("actual-principal".into()),
        username: Some("profile-name-is-not-proof".into()),
        binding: None,
    };
    assert_eq!(
        verified_paired_status(&status, &runtime, "actual-principal"),
        Ok(())
    );
    assert_eq!(
        verified_paired_status(&status, &"c".repeat(32), "actual-principal"),
        Err(ClientError::StaleContext)
    );
    assert_eq!(
        verified_paired_status(&status, &runtime, "profile-id"),
        Err(ClientError::StaleContext)
    );
    status.authenticated = false;
    assert_eq!(
        verified_paired_status(&status, &runtime, "actual-principal"),
        Err(ClientError::Unauthorized)
    );
    status.authenticated = true;
    status.binding = Some(SessionBinding {
        runtime_id: runtime.clone(),
        principal_id: "actual-principal".into(),
        session_id: "b".repeat(64),
    });
    assert_eq!(
        verified_paired_status(&status, &runtime, "actual-principal"),
        Err(ClientError::InvalidResponse)
    );
}

#[cfg(all(target_os = "linux", not(target_arch = "wasm32")))]
#[tokio::test]
async fn typed_verified_owner_keeps_exact_client_session_and_fresh_device_checks() {
    use crate::features::session::fixtures;
    use std::cell::RefCell;
    let runtime = "a".repeat(32);
    let status = Rc::new(RefCell::new(fixtures::paired_status(
        &runtime,
        "actual-principal",
    )));
    let calls = Rc::new(RefCell::new(Vec::new()));
    let session = fixtures::session(
        fixtures::endpoint(status.clone(), calls.clone()),
        &runtime,
        "actual-principal",
    );
    let owner = verify_paired_owner(session.clone()).await.unwrap();
    assert!(owner.matches_session(&session));
    let same = verify_paired_owner(session.clone()).await.unwrap();
    assert!(owner == same);
    let other = fixtures::session(session.connection().clone(), &runtime, "actual-principal");
    assert!(!owner.matches_session(&other));
    let different = verify_paired_owner(other).await.unwrap();
    assert!(
        owner != different,
        "equal runtime/principal/endpoint labels cannot revive another mount"
    );
    let identity: OwnerIdentity = owner.into();
    assert!(identity.cookie().is_none());
    let cookie = OwnerIdentity::from(SessionBinding {
        runtime_id: runtime.clone(),
        principal_id: "actual-principal".into(),
        session_id: "b".repeat(64),
    });
    assert!(identity != cookie);
    assert!(!format!("{cookie:?}").contains(&"b".repeat(64)));
    status.borrow_mut().setup_required = true;
    assert!(matches!(
        verify_paired_owner(session.clone()).await,
        Err(ClientError::Unauthorized)
    ));
    status.borrow_mut().setup_required = false;
    status.borrow_mut().runtime_id = "c".repeat(32);
    assert!(matches!(
        verify_paired_owner(session.clone()).await,
        Err(ClientError::StaleContext)
    ));
    status.borrow_mut().runtime_id = runtime;
    status.borrow_mut().principal_id = Some("different-principal".into());
    assert!(matches!(
        verify_paired_owner(session).await,
        Err(ClientError::StaleContext)
    ));
    assert!(calls.borrow().iter().all(|path| path == "/api/auth/status"));
}
