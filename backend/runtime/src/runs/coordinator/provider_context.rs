//! Owned capture for the existing provider cleanup task, not fresh admission.
//! Preserve every original dependency and the same physical run-owner claim
//! while moving the borrowed attempt into its ONE lifecycle-owned pump.
use super::{CredentialStore, Database, RunContext, RunOwner};
use std::{path::PathBuf, sync::Arc};

pub(crate) struct ProviderContext {
    database: Database,
    data_dir: PathBuf,
    credential_store: CredentialStore,
    credentials: crate::credentials::CredentialCustody,
    handles: crate::resources::RuntimeHandles,
    run_owner: Option<Arc<RunOwner>>,
    chat_budget_policy: Option<crate::runs::admission::ChatBudgetPolicy>,
    admission_caller: Option<crate::identity::caller::AuthenticatedCaller>,
    engine_caller: Option<crate::identity::caller::AuthenticatedCaller>,
    dispatched: bool,
    delegating_skills: Option<(String, crate::instructions::ProjectContext)>,
    accepted_connector:
        Option<Arc<crate::runs::admission::delegated_connectors::AcceptedConnectorRun>>,
    hook_runtime: Option<(
        crate::resources::RuntimeResources,
        crate::hooks::HookInstallation,
    )>,
    hook_attempts:
        Arc<std::sync::Mutex<std::collections::HashMap<String, crate::hooks::native::NativeHooks>>>,
    web_fetch_addresses: fn(std::net::IpAddr) -> bool,
}
impl RunContext<'_> {
    pub(crate) fn capture_provider_context(&self) -> ProviderContext {
        ProviderContext {
            database: self.database.clone(),
            data_dir: self.data_dir.clone(),
            credential_store: self.credential_store.clone(),
            credentials: self.credentials.clone(),
            handles: self.handles.clone(),
            run_owner: self.run_owner.clone(),
            chat_budget_policy: self.chat_budget_policy.clone(),
            admission_caller: self.admission_caller.clone(),
            engine_caller: self.engine_caller.clone(),
            dispatched: self.dispatched,
            delegating_skills: self.delegating_skills.clone(),
            accepted_connector: self.accepted_connector.clone(),
            hook_runtime: self.hook_runtime.clone(),
            hook_attempts: self.hook_attempts.clone(),
            web_fetch_addresses: self.web_fetch_addresses,
        }
    }
}
impl ProviderContext {
    pub(crate) fn borrowed(&self) -> RunContext<'_> {
        RunContext {
            database: &self.database,
            data_dir: self.data_dir.clone(),
            credential_store: self.credential_store.clone(),
            credentials: self.credentials.clone(),
            handles: self.handles.clone(),
            run_owner: self.run_owner.clone(),
            chat_budget_policy: self.chat_budget_policy.clone(),
            admission_caller: self.admission_caller.clone(),
            engine_caller: self.engine_caller.clone(),
            dispatched: self.dispatched,
            delegating_skills: self.delegating_skills.clone(),
            accepted_connector: self.accepted_connector.clone(),
            hook_runtime: self.hook_runtime.clone(),
            hook_attempts: self.hook_attempts.clone(),
            web_fetch_addresses: self.web_fetch_addresses,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn owned_provider_capture_keeps_original_writer_lifecycle_hooks_and_physical_claim() {
        let fixture = crate::storage::db::test_support::Fixture::sqlite().await;
        let credential_store = CredentialStore::open_in(&fixture.root).unwrap();
        let store = crate::storage::installed::DurableStore::from_test_database(
            fixture.database.clone(),
            fixture.root.clone(),
        );
        let resources = crate::resources::RuntimeResources::from_store_and_credential_store(
            store,
            credential_store.clone(),
            &fixture.root,
        )
        .unwrap();
        let installation = crate::hooks::HookInstallation {
            events: crate::hooks::NATIVE_EVENTS.to_vec(),
            ..Default::default()
        };
        let owner = crate::runs::coordinator::try_acquire_run_owner(&fixture.root, "capture-132")
            .unwrap()
            .unwrap();
        let context = RunContext::new(
            &fixture.database,
            &fixture.root,
            &credential_store,
            &resources.credentials,
            resources.handles.clone(),
        )
        .with_hooks(resources.clone(), installation)
        .with_run_owner(Some(Arc::clone(&owner)));
        let capture = context.capture_provider_context();
        let borrowed = capture.borrowed();
        assert!(borrowed.database.same_instance(&fixture.database));
        assert!(Arc::ptr_eq(
            &borrowed.handles.lifecycle,
            &context.handles.lifecycle
        ));
        assert!(Arc::ptr_eq(borrowed.run_owner.as_ref().unwrap(), &owner));
        assert!(Arc::ptr_eq(&borrowed.hook_attempts, &context.hook_attempts));
        assert!(borrowed.admission_hook_installation().unwrap().is_some());
        drop(borrowed);
        drop(context);
        drop(owner);
        assert!(
            crate::runs::coordinator::try_acquire_run_owner(&fixture.root, "capture-132")
                .unwrap()
                .is_none(),
            "the same physical claim outlives the borrowed consumer"
        );
        drop(capture);
        assert!(
            crate::runs::coordinator::try_acquire_run_owner(&fixture.root, "capture-132")
                .unwrap()
                .is_some()
        );
        std::fs::remove_dir_all(&fixture.root).unwrap();
    }
}
