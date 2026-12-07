use super::*;
use crate::providers::accounts::{ConnectionAttempt, ProviderAccount};

#[tokio::test]
async fn account_and_oauth_requests_recheck_original_session_after_transport_wait() {
    for oauth in [false, true] {
        let (_root, resources, caller, token) =
            super::super::late_authorization_tests::fixture().await;
        let database = &resources.store.database;
        let adapter = crate::providers::adapters::find_adapter("custom", "").unwrap();
        queries::reserve_account(
            database,
            "owner",
            &ProviderAccount {
                region: String::new(),
                method: String::new(),
                id: "account".into(),
                provider_id: "custom".into(),
                label: "Fixture".into(),
                enabled: true,
                credential_present: false,
            },
            1,
        )
        .await
        .unwrap();
        super::super::account_effects::accept(
            database,
            "owner",
            &ConnectionAttempt {
                method: String::new(),
                id: "attempt".into(),
                provider_id: "custom".into(),
                account_id: if oauth { None } else { Some("account".into()) },
                auth_kind: if oauth { "oauth" } else { "credential_edit" }.into(),
                status: "outcome_unknown".into(),
                verification_uri: None,
                user_code: None,
                expires_at: None,
                error: None,
            },
            super::super::now(),
            &caller,
        )
        .await
        .unwrap();
        let guard: Arc<dyn HttpDispatchGuard> = if oauth {
            Arc::new(OAuthDispatch {
                database: database.clone(),
                principal: "owner".into(),
                attempt: queries::connection_attempt(database, "attempt")
                    .await
                    .unwrap()
                    .unwrap(),
                caller: caller.clone(),
            })
        } else {
            Arc::new(AccountDispatch {
                database: database.clone(),
                principal: "owner".into(),
                provider: "custom".into(),
                account: "account".into(),
                attempt: "attempt".into(),
                revision: 0,
                caller: caller.clone(),
            })
        };
        let capture = account(
            database,
            &resources.credentials,
            "owner",
            adapter,
            "account",
        )
        .await
        .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let mut initially_authorized = false;
        let result = capture
            .post(url)
            .guarded(guard)
            .send_with_guard(|| async {
                initially_authorized = true;
                resources.store.identity().revoke_session(&token).await?;
                Ok(())
            })
            .await;
        assert!(initially_authorized);
        assert!(result.is_err());
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(100), listener.accept())
                .await
                .is_err()
        );
        assert!(resources
            .handles
            .lifecycle
            .shutdown(std::time::Duration::from_secs(1))
            .await
            .clean());
        drop(caller);
        drop(capture);
        drop(resources);
    }
}
