//! Provider tool settings retain saved pins separately from current eligibility.
#[cfg(feature = "server")]
use dioxus::prelude::dioxus_server;
use dioxus::prelude::{dioxus_fullstack, post, ServerFnError};
pub use kanto_contracts::providers::tools::*;
#[cfg(feature = "server")]
use kanto_runtime::{providers::adapter::ProviderAdapter, storage::installed::ProviderToolBinding};

#[post("/api/provider/exported-tools/list", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn list_exported_tool_bindings() -> Result<Vec<ExportedToolBindingView>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        return list_bindings_inner(principal.user_id())
            .await
            .map(|views| views.into_iter().map(|(view, _)| view).collect())
            .map_err(server_error);
    }
    #[cfg(not(feature = "server"))]
    unreachable!("the generated client invokes the backend")
}

#[post("/api/provider/exported-tools/update", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn update_exported_tool_binding(
    request: UpdateExportedToolBindingRequest,
) -> Result<ExportedToolBindingView, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let principal = caller.principal();
        let views = list_bindings_inner(principal.user_id())
            .await
            .map_err(server_error)?;
        let (view, eligible) = views
            .into_iter()
            .find(|(row, _)| row.name == request.tool_name)
            .ok_or_else(|| ServerFnError::new("Provider tool is not registered."))?;
        validate_selection(&view, &request).map_err(server_error)?;
        let store = crate::resources::store().await.map_err(server_error)?;
        let _operation = store
            .provider_operations
            .try_lock()
            .map_err(|_| ServerFnError::new("A provider operation is pending."))?;
        let binding = kanto_runtime::providers::accounts::scoped::tool_binding(
            &store.database,
            &request.tool_name,
        )
        .await
        .map_err(server_error)?;
        validate_snapshot(binding.as_ref(), &request).map_err(server_error)?;
        if let Some(binding) = binding {
            kanto_runtime::providers::accounts::scoped::own_account(
                &store.database,
                principal.user_id(),
                &binding.provider_id,
                &binding.account_id,
            )
            .await
            .map_err(server_error)?;
        }
        let account = kanto_runtime::providers::accounts::scoped::own_account(
            &store.database,
            principal.user_id(),
            &view.provider_id,
            request.account_id.trim(),
        )
        .await
        .map_err(server_error)?;
        if request.enabled || view.account_id.as_deref() != Some(account.id.as_str()) {
            let adapter = kanto_runtime::providers::adapters::all_provider_adapters()
                .into_iter()
                .find(|adapter| adapter.spec().id == view.provider_id)
                .ok_or_else(|| ServerFnError::new("Provider tool is not registered."))?;
            if !account.enabled || (!account.credential_present && adapter.requires_credential()) {
                return Err(ServerFnError::new(
                    "Enabled provider account was not found.",
                ));
            }
        }
        let discovery_revision =
            if !request.enabled && view.account_id.as_deref() == Some(account.id.as_str()) {
                None
            } else {
                eligible
                    .iter()
                    .find(|(id, _)| id == &account.id)
                    .and_then(|(_, revision)| *revision)
            };
        kanto_runtime::providers::accounts::scoped::set_tool_binding(
            &caller,
            &ProviderToolBinding {
                tool_name: request.tool_name,
                provider_id: view.provider_id.clone(),
                account_id: account.id.clone(),
                enabled: request.enabled,
                authorization_policy: "account_enabled".into(),
            },
            discovery_revision,
            unix_now(),
        )
        .await
        .map_err(|error| {
            if error.is::<kanto_runtime::identity::caller::CallerRevoked>() {
                ServerFnError::ServerError {
                    code: 403,
                    message: error.to_string(),
                    details: None,
                }
            } else {
                server_error(error)
            }
        })?;
        // Return the view used for validation; a second discovery must not turn
        // an already committed save into a failed response.
        return Ok(ExportedToolBindingView {
            account_id: Some(account.id),
            enabled: request.enabled,
            ..view
        });
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = request;
        unreachable!("the generated client invokes the backend")
    }
}

#[cfg(feature = "server")]
fn validate_snapshot(
    binding: Option<&ProviderToolBinding>,
    request: &UpdateExportedToolBindingRequest,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        binding.map(|binding| binding.account_id.as_str())
            == request.expected_account_id.as_deref()
            && binding.is_some_and(|binding| binding.enabled) == request.expected_enabled,
        "Provider tool settings changed. Refresh before saving."
    );
    Ok(())
}

#[cfg(feature = "server")]
fn validate_selection(
    view: &ExportedToolBindingView,
    request: &UpdateExportedToolBindingRequest,
) -> anyhow::Result<()> {
    let disabling_saved =
        !request.enabled && view.account_id.as_deref() == Some(request.account_id.trim());
    anyhow::ensure!(
        disabling_saved
            || view
                .accounts
                .iter()
                .any(|a| a.id == request.account_id.trim()),
        "This account does not currently offer this provider tool."
    );
    Ok(())
}

#[cfg(feature = "server")]
async fn list_bindings_inner(
    principal: &str,
) -> anyhow::Result<Vec<(ExportedToolBindingView, Vec<(String, Option<i64>)>)>> {
    let store = crate::resources::store().await?;
    let credentials = crate::resources::credentials()?;
    let catalog = kanto_runtime::tools::exported::catalog_accounts(
        &store.database,
        &credentials,
        &store.provider_operations,
        principal,
    )
    .await?;
    let bindings =
        kanto_runtime::tools::exported::owned_bindings(&store.database, principal).await?;
    let mut views = Vec::new();
    for (adapter, tool, eligible) in catalog {
        let binding = bindings
            .iter()
            .find(|binding| binding.tool_name == tool.definition.name);
        let accounts = kanto_runtime::providers::accounts::scoped::owned_accounts(
            &store.database,
            principal,
            adapter.spec().id,
        )
        .await?
        .into_iter()
        .filter(|a| eligible.iter().any(|(id, _)| id == &a.id))
        .map(|a| ExportedToolAccountView {
            id: a.id,
            label: a.label,
        })
        .collect();
        let view = ExportedToolBindingView {
            name: tool.definition.name,
            label: tool.label,
            description: tool.definition.description,
            provider_id: adapter.spec().id.into(),
            provider_label: adapter.spec().label.into(),
            experimental: tool.experimental,
            enabled: binding.is_some_and(|b| b.enabled),
            account_id: binding.map(|b| b.account_id.clone()),
            authorization_policy: binding
                .map(|b| b.authorization_policy.clone())
                .unwrap_or_else(|| "account_enabled".into()),
            accounts,
        };
        views.push((view, eligible));
    }
    // Dynamic discovery can be temporarily unavailable. A saved setting still
    // needs a control for disabling it; it does not grant execution eligibility.
    for binding in bindings {
        if views.iter().any(|(v, _)| v.name == binding.tool_name) {
            continue;
        }
        let Some(adapter) = kanto_runtime::providers::adapters::all_provider_adapters()
            .into_iter()
            .find(|a| a.spec().id == binding.provider_id)
        else {
            continue;
        };
        let view = ExportedToolBindingView {
            label: binding.tool_name.clone(),
            name: binding.tool_name,
            description: "Tool discovery is unavailable. Refresh to check compatible accounts, or disable the saved binding.".into(),
            provider_id: binding.provider_id,
            provider_label: adapter.spec().label.into(),
            experimental: true,
            enabled: binding.enabled,
            account_id: Some(binding.account_id),
            authorization_policy: binding.authorization_policy,
            accounts: Vec::new(),
        };
        views.push((view, Vec::new()));
    }
    Ok(views)
}

#[cfg(feature = "server")]
fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}
#[cfg(feature = "server")]
fn server_error(error: impl std::fmt::Display) -> ServerFnError {
    ServerFnError::new(error.to_string())
}

#[cfg(all(test, feature = "server"))]
mod tests {
    use super::*;
    #[test]
    fn stale_account_changes_and_toggles_cannot_overwrite_another_client() {
        let mut binding = ProviderToolBinding {
            tool_name: "tool".into(),
            provider_id: "provider".into(),
            account_id: "a".into(),
            enabled: true,
            authorization_policy: "account_enabled".into(),
        };
        let mut request = UpdateExportedToolBindingRequest {
            tool_name: "tool".into(),
            expected_account_id: Some("a".into()),
            expected_enabled: true,
            account_id: "b".into(),
            enabled: true,
        };
        assert!(validate_snapshot(Some(&binding), &request).is_ok());
        binding.enabled = false;
        assert!(validate_snapshot(Some(&binding), &request).is_err());
        binding.enabled = true;
        binding.account_id = "b".into();
        request.enabled = false;
        request.account_id = "a".into();
        assert!(validate_snapshot(Some(&binding), &request).is_err());
        request.expected_account_id = Some("b".into());
        assert!(validate_snapshot(Some(&binding), &request).is_ok());
    }

    #[test]
    fn unavailable_saved_binding_can_be_disabled_but_not_enabled_or_replaced_by_unsupported_account(
    ) {
        let view = ExportedToolBindingView {
            name: "tool".into(),
            label: "Tool".into(),
            description: String::new(),
            provider_id: "provider".into(),
            provider_label: "Provider".into(),
            experimental: false,
            enabled: true,
            account_id: Some("paused".into()),
            authorization_policy: "account_enabled".into(),
            accounts: vec![ExportedToolAccountView {
                id: "eligible".into(),
                label: "Eligible".into(),
            }],
        };
        for (account, enabled, allowed) in [
            ("paused", false, true),
            ("paused", true, false),
            ("unsupported", false, false),
            ("unsupported", true, false),
            ("eligible", true, true),
        ] {
            let request = UpdateExportedToolBindingRequest {
                tool_name: "tool".into(),
                expected_account_id: view.account_id.clone(),
                expected_enabled: view.enabled,
                account_id: account.into(),
                enabled,
            };
            assert_eq!(validate_selection(&view, &request).is_ok(), allowed);
        }
    }
}
