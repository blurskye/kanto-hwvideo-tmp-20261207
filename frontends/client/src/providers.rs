//! Feature-owned provider account operations, shared by native and web clients.
pub mod pools;
pub mod usage_reporting;

use crate::connection::ClientError;
use kanto_contracts::providers::{accounts::*, usage::ProviderUsageView};
use std::future::Future;

pub trait ProviderCatalogConnection {
    fn list_provider_models(
        &self,
        provider: String,
        account: String,
    ) -> impl Future<Output = Result<kanto_contracts::providers::catalog::AccountCatalog, ClientError>>;
}

/// A refresh refusal that needs no lookup of the original operation.
pub fn refresh_was_rejected(error: &ClientError) -> bool {
    error.definitely_rejected() || matches!(error, ClientError::Conflict)
}

pub trait ProviderAccountsConnection {
    fn exported_tools(
        &self,
    ) -> impl Future<
        Output = Result<
            Vec<kanto_contracts::providers::tools::ExportedToolBindingView>,
            ClientError,
        >,
    >;
    fn update_exported_tool(
        &self,
        request: kanto_contracts::providers::tools::UpdateExportedToolBindingRequest,
    ) -> impl Future<
        Output = Result<kanto_contracts::providers::tools::ExportedToolBindingView, ClientError>,
    >;
    fn claim_provider_account(
        &self,
        provider: String,
        account: String,
    ) -> impl Future<Output = Result<(), ClientError>>;
    fn list_provider_accounts(
        &self,
        provider: String,
    ) -> impl Future<Output = Result<Vec<ProviderAccountView>, ClientError>>;
    fn connect_provider_account(
        &self,
        request: ConnectProviderAccountRequest,
    ) -> impl Future<Output = Result<ProviderAccountView, ClientError>>;
    fn update_provider_account(
        &self,
        request: UpdateProviderAccountRequest,
    ) -> impl Future<Output = Result<ProviderAccountView, ClientError>>;
    fn provider_account_delete_impact(
        &self,
        provider: String,
        account: String,
    ) -> impl Future<Output = Result<AccountRemoval, ClientError>>;
    fn delete_provider_account(
        &self,
        provider: String,
        account: String,
    ) -> impl Future<Output = Result<AccountRemoval, ClientError>>;
    fn refresh_provider_account(
        &self,
        request: RefreshProviderAccountRequest,
    ) -> impl Future<Output = Result<AccountRefreshView, ClientError>>;
    fn provider_account_operation_status(
        &self,
        id: String,
    ) -> impl Future<Output = Result<AccountOperationView, ClientError>>;
    fn pending_provider_account_operations(
        &self,
    ) -> impl Future<Output = Result<AccountOperationPage, ClientError>>;
    fn load_provider_usage(
        &self,
        provider: String,
        account: String,
    ) -> impl Future<Output = Result<ProviderUsageView, ClientError>>;
    fn start_provider_oauth(
        &self,
        request: OAuthStartIntent,
    ) -> impl Future<Output = Result<OAuthAttemptView, ClientError>>;
    fn provider_oauth_status(
        &self,
        attempt: String,
    ) -> impl Future<Output = Result<OAuthAttemptView, ClientError>>;
    fn submit_provider_oauth_redirect(
        &self,
        attempt: String,
        redirect: String,
    ) -> impl Future<Output = Result<(), ClientError>>;
}
