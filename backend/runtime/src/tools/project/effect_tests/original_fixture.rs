//! Actual owner/session and queued acceptance on this fixture's SAME database.
//! No synthetic Principal, snapshot insertion, generation or replacement runtime.
use super::accepted_fixture;
use crate::{
    identity::caller::AuthenticatedCaller, resources::RuntimeResources,
    runs::context::AdmittedRunRequest, storage::db::test_support::Fixture,
};
use kanto_contracts::runs::{access::AccessScope, AgentChatIntent};
use serde_json::json;

pub(super) struct Original {
    pub resources: RuntimeResources,
    pub caller: AuthenticatedCaller,
    pub token: String,
}

impl Original {
    pub(super) async fn new(fixture: &Fixture) -> Self {
        let store = crate::storage::installed::DurableStore::from_test_database(
            fixture.database.clone(),
            fixture.root.clone(),
        );
        let identity = store.identity();
        let hash = identity
            .hash_password("disposable access fixture password")
            .await
            .unwrap();
        identity
            .create_initial_admin("owner", "owner", &hash, 1)
            .await
            .unwrap();
        let resources = RuntimeResources::from_store(store, &fixture.root).unwrap();
        let session = resources
            .store
            .identity()
            .issue_session("owner", crate::storage::unix_timestamp().unwrap() as i64)
            .await
            .unwrap();
        let token = session.token.clone();
        let caller = AuthenticatedCaller::from_session(resources.clone(), session.token)
            .await
            .unwrap();
        assert!(caller.runtime_matches(&resources));
        accepted_fixture::connect_file_account(&resources, &caller).await;
        accepted_fixture::consent(&resources, &caller, 3, 8, 60).await;
        Self {
            resources,
            caller,
            token,
        }
    }

    pub(super) async fn running(&self, scope: AccessScope, run: &str) -> AdmittedRunRequest {
        let intent: AgentChatIntent = serde_json::from_value(json!({
            "chat_id":1, "prompt":"Inspect then edit only if allowed", "access_scope":scope,
            "preferred_provider_id":"custom", "preferred_model_id":"fixture", "preferred_account_id":"fixture"
        })).unwrap();
        let request = accepted_fixture::queue(&self.resources, &self.caller, intent, run).await;
        assert_eq!(request.access_scope(), Some(scope));
        assert_eq!(request.preferred_provider_id.as_deref(), Some("custom"));
        assert_eq!(request.preferred_model_id.as_deref(), Some("fixture"));
        assert_eq!(request.preferred_account_id.as_deref(), Some("fixture"));
        assert!(
            crate::runs::lifecycle::mark_running(&self.resources.store.database, run)
                .await
                .unwrap()
        );
        crate::runs::service::require_current_authority(&self.resources.store.database, run)
            .await
            .unwrap();
        request
    }
}
