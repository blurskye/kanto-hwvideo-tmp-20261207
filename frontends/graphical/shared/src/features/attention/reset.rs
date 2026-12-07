//! The usage accounts the attention owner reads once for every page that shows
//! them, and how a reset already asked for is checked again.
use crate::{
    features::run_view::{self, Source},
    models::AppState,
};
use dioxus::prelude::*;
use kanto_client::{connection::ClientError, providers::usage_reporting::UsageReportingConnection};
use kanto_contracts::providers::usage::reporting::*;
use kanto_frontend_shared::presentation::resets::is_final;

#[derive(Clone)]
struct Loaded {
    accounts: Vec<AccountUsage>,
    source: Source,
}
#[derive(Clone, Copy)]
pub(crate) struct Owner {
    loaded: Resource<Option<Loaded>>,
}

pub(super) fn provide(app: Signal<AppState>, refresh: Signal<u64>) -> Owner {
    let key = use_memo(move || {
        let state = app.read();
        (
            state.auth.owner_identity(),
            state.auth.selection_epoch.clone(),
            state.runtime.selection_epoch.clone(),
        )
    });
    let loaded = use_resource(move || {
        let _ = (key(), refresh());
        let source = run_view::capture(app);
        async move {
            source.revalidate_runtime().await.ok()?;
            let accounts = source
                .retained_endpoint()
                .ok()?
                .usage_accounts()
                .await
                .ok()?;
            source
                .runtime_current()
                .then_some(Loaded { accounts, source })
        }
    });
    Owner { loaded }
}

impl Owner {
    /// The accounts as last read, while they belong to the current runtime;
    /// `None` until read or when the read failed.
    pub(crate) fn accounts(self) -> Option<Vec<AccountUsage>> {
        let loaded = self.loaded.read();
        let loaded = loaded.as_ref()?.as_ref()?;
        loaded
            .source
            .runtime_current()
            .then(|| loaded.accounts.clone())
    }
}

pub(crate) async fn reconcile(
    connection: &impl UsageReportingConnection,
    request: &RedeemReset,
) -> Result<ResetOperation, ClientError> {
    let mut operation = connection
        .inspect_reset(request.operation_id.clone())
        .await?
        .ok_or(ClientError::Conflict)?;
    let matches = |r: &ResetOperation| {
        r.provider_id == request.provider_id
            && r.account_id == request.account_id
            && r.operation_id == request.operation_id
            && r.quota_revision == request.expected_quota_revision
    };
    if !matches(&operation) {
        return Err(ClientError::InvalidResponse);
    }
    if !is_final(operation.state) {
        operation = connection.check_reset(request.operation_id.clone()).await?;
    }
    if !matches(&operation) {
        return Err(ClientError::InvalidResponse);
    }
    Ok(operation)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn unresolved_reentry_checks_the_same_operation_without_another_spend() {
        use kanto_client::in_process::{InProcessBody, InProcessConnection};
        use std::{cell::RefCell, rc::Rc};
        let calls = Rc::new(RefCell::new(Vec::new()));
        let trace = calls.clone();
        let connection = InProcessConnection::from_dispatch(move |path, body, _| {
            assert!(matches!(
                path,
                "/api/provider/reset/inspect" | "/api/provider/reset/check"
            ));
            trace.borrow_mut().push(body["operation_id"].clone());
            Box::pin(async {
                Ok(InProcessBody::from_bytes(
                    serde_json::to_vec(&ResetOperation {
                        provider_id: "openai".into(),
                        account_id: "exact".into(),
                        operation_id: "one".into(),
                        quota_revision: 7,
                        state: ResetState::CheckingOutcome,
                        revision: 1,
                        updated_at: 20,
                    })
                    .unwrap(),
                ))
            })
        });
        let request = RedeemReset {
            provider_id: "openai".into(),
            account_id: "exact".into(),
            operation_id: "one".into(),
            expected_quota_revision: 7,
        };
        for _ in 0..2 {
            let outcome = reconcile(&connection, &request).await.unwrap();
            assert!(!is_final(outcome.state));
        }
        assert_eq!(*calls.borrow(), vec![serde_json::json!("one"); 4]);
    }
}
